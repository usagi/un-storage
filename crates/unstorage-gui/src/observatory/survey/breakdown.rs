//! File counts and allocated space, grouped before any display limit is applied.
use super::super::i18n::{self, Msg};
use super::draw::{Palette, ROW, TOP, draw_button, draw_step_button, fit_path_middle, signed, text};
use super::*;

pub(super) fn descendants(t: &ArenaTree, root: Id) -> impl Iterator<Item = Id> + '_ {
	let mut linear = 1..t.len();
	let mut stack = Vec::new();
	if root != Id(0) {
		stack.push(t.children_of(root));
	}
	std::iter::from_fn(move || {
		if root == Id(0) {
			return linear.next().and_then(|i| u32::try_from(i).ok()).map(Id);
		}
		while let Some(children) = stack.last_mut() {
			if let Some(n) = children.next() {
				if t.first_child[n.0 as usize].is_some() {
					stack.push(t.children_of(n));
				}
				return Some(n);
			}
			stack.pop();
		}
		None
	})
}

pub(super) fn is_file(d: &Data, n: Id) -> bool {
	let i = n.0 as usize;
	!d.hidden[i]
		&& !d.t.flags[i].contains(Flags::IS_DIR)
		&& !d.t.first_child[i].is_some()
		&& !d.t.flags[i].contains(Flags::IS_HARDLINK_DEDUPED)
		&& !State::is_vhdx_slack_node(d, n)
}

pub(super) fn extension(name: &str) -> &str {
	name.rsplit_once('.')
		.filter(|(stem, _)| !stem.is_empty())
		.map_or("", |(_, ext)| ext)
}

pub(super) fn kind(ext: &str) -> Msg {
	match ext {
		"" => Msg::NoExt,
		"mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "wmv" | "ts" | "mpg" | "mpeg" => Msg::FilterVideo,
		"jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "avif" | "heic" | "tiff" | "tif" | "psd" | "svg" | "exr" => Msg::KindImage,
		"wav" | "flac" | "mp3" | "m4a" | "aac" | "opus" | "ogg" | "aiff" => Msg::KindAudio,
		"zip" | "gz" | "bz2" | "rar" | "7z" | "tar" | "xz" | "zst" => Msg::FilterTypes,
		"vhdx" | "vmdk" | "vhd" | "iso" | "img" | "qcow2" | "vdi" => Msg::KindDisk,
		"doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx" | "pdf" | "txt" | "md" | "csv" | "odt" => Msg::KindDocs,
		"exe" | "dll" | "so" | "rlib" | "pdb" | "obj" | "lib" | "o" | "a" | "msi" => Msg::KindBuild,
		_ => Msg::KindOther,
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Ord, PartialOrd)]
enum Group {
	Extension(String),
	Kind(Msg),
}
impl Group {
	fn new(ext: &str, by_kind: bool) -> Self {
		if by_kind {
			Self::Kind(kind(ext))
		} else {
			Self::Extension(ext.to_owned())
		}
	}
	fn label(&self) -> String {
		match self {
			Self::Kind(msg) => i18n::msg(*msg).to_owned(),
			Self::Extension(ext) if ext.is_empty() => i18n::msg(Msg::NoExt).to_owned(),
			Self::Extension(ext) => format!(".{ext}"),
		}
	}
}

/// Remember only aggregate sizes for deleted subtrees. Never retain a second scan tree.
pub(super) fn record_removed(
	out: &mut HashMap<(Id, String), u64>,
	old: &ArenaTree,
	bytes: &[u64],
	parent: Id,
	n: Id,
	m: &Meter,
) -> Result<(), String> {
	let mut stack = vec![n];
	while let Some(id) = stack.pop() {
		let i = id.0 as usize;
		if i.is_multiple_of(8192) {
			m.check()?;
		}
		let f = old.flags[i];
		if f.contains(Flags::IS_SENSITIVE_DIR) || f.contains(Flags::IS_HARDLINK_DEDUPED) {
			continue;
		}
		if old.first_child[i].is_some() {
			stack.extend(old.children_of(id));
		} else if !f.contains(Flags::IS_DIR) && bytes[i] > 0 && old.node_name(id) != "[vhdx-unreclaimed-slack]" {
			let total = out.entry((parent, extension(old.node_name(id)).to_lowercase())).or_default();
			*total = total.saturating_add(bytes[i]);
		}
	}
	Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Scope {
	pub root: Id,
	group: Option<Group>,
}
impl Default for Scope {
	fn default() -> Self {
		Self::folder(Id(0))
	}
}
impl Scope {
	pub fn folder(root: Id) -> Self {
		Self { root, group: None }
	}
	pub fn grouped(&self) -> bool {
		self.group.is_some()
	}
	pub fn accepts_name(&self, name: &str) -> bool {
		self.group.as_ref().is_none_or(|g| {
			let ext = extension(name).to_lowercase();
			match g {
				Group::Kind(k) => kind(&ext) == *k,
				Group::Extension(e) => *e == ext,
			}
		})
	}
	pub fn label(&self, d: &Data) -> String {
		let path = d.path(self.root);
		self.group
			.as_ref()
			.map_or_else(|| path.clone(), |g| format!("{}   ·   {path}", g.label()))
	}
}

#[derive(Default, Debug)]
struct Amount {
	files: usize,
	bytes: u64,
	change: i128,
}
pub(super) struct Summary {
	root: Id,
	by_kind: bool,
	rows: Vec<(Group, Amount)>,
	column: usize,
	descending: bool,
	pub offset: usize,
	compared: bool,
	total: u64,
}
impl Default for Summary {
	fn default() -> Self {
		Self {
			root: Id(0),
			by_kind: false,
			rows: Vec::new(),
			column: 2,
			descending: false,
			offset: 0,
			compared: false,
			total: 0,
		}
	}
}
impl Summary {
	pub fn build(d: &Data, root: Id, by_kind: bool, m: &Meter) -> Result<Self, String> {
		let mut groups = HashMap::<Group, Amount>::new();
		let mut total = 0_u64;
		m.phase(3, d.t.descendant_count[root.0 as usize] as usize);
		let mut ext = String::new();
		for (step, n) in descendants(&d.t, root).enumerate() {
			if step % 8192 == 0 {
				m.done.store(step, Relaxed);
				m.check()?;
			}
			if !is_file(d, n) {
				continue;
			}
			ext.clear();
			ext.extend(extension(d.name(n)).chars().flat_map(char::to_lowercase));
			let amount = groups.entry(Group::new(&ext, by_kind)).or_default();
			let bytes = d.t.allocated_bytes[n.0 as usize];
			total = total.saturating_add(bytes);
			amount.files += 1;
			amount.bytes = amount.bytes.saturating_add(bytes);
			if d.earlier.is_some() {
				amount.change += d.delta(n);
			}
		}
		for (step, ((parent, ext), bytes)) in d.removed.iter().enumerate() {
			if step % 8192 == 0 {
				m.check()?;
			}
			if root == Id(0) || d.t.is_ancestor(root, *parent, true) {
				groups.entry(Group::new(ext, by_kind)).or_default().change -= i128::from(*bytes);
			}
		}
		let mut result = Self {
			root,
			by_kind,
			rows: groups.into_iter().collect(),
			compared: d.earlier.is_some(),
			total,
			..Self::default()
		};
		result.sort(2);
		m.check()?;
		Ok(result)
	}
	pub fn len(&self) -> usize {
		self.rows.len()
	}
	pub fn sort(&mut self, col: usize) {
		self.descending = if self.column == col { !self.descending } else { col != 0 };
		self.column = col;
		self.rows.sort_unstable_by(|(ka, a), (kb, b)| {
			let order = match col {
				0 => ka.cmp(kb),
				1 => a.files.cmp(&b.files),
				3 => a.change.cmp(&b.change),
				_ => a.bytes.cmp(&b.bytes),
			};
			(if self.descending { order.reverse() } else { order }).then_with(|| ka.cmp(kb))
		});
	}
	pub fn scope(&self, index: usize) -> Option<Scope> {
		let (g, a) = self.rows.get(index)?;
		(a.files > 0).then(|| Scope {
			root: self.root,
			group: Some(g.clone()),
		})
	}
}

impl State {
	pub(super) fn current_scope(&self) -> Scope {
		if self.active_tab == WorkspaceTab::Explorer {
			match self.listing {
				Listing::Library => return Scope::folder(self.files.root()),
				Listing::Search => return self.search_scope.clone(),
				Listing::FilesIn(n) => return Scope::folder(n),
				Listing::Groups => return Scope::folder(self.summary.root),
				_ => {}
			}
		}
		Scope::default()
	}
	pub(super) fn search_in(&mut self, bus: &EventLoopProxy<Answer>, scope: Scope, q: String, col: usize, desc: bool) {
		if let Some(d) = self.growth_data().or_else(|| self.data.clone()) {
			let label = if q.is_empty() {
				scope.label(&d)
			} else {
				i18n::fmt(Msg::NavSearchFmt, &[("q", &q)])
			};
			self.start(bus, label, move |m| {
				Ok(Output::Rows(d.search_in(&q, col, desc, m, &scope)?, q, col, desc, scope))
			});
		}
	}
	pub(super) fn draw_groups(&mut self, c: &mut Canvas<'_>, panel: Bounds, card: Bounds, d: &Data, p: Palette) {
		let root = self.summary.root;
		let by_kind = self.summary.by_kind;
		let left = panel.x + 14.;
		let right = panel.right() - 24.;
		let mut x = left;
		for (label, action, on) in [
			(Msg::ScopeBack, Action::DiscList(root), false),
			(Msg::ExtGroup, Action::Breakdown(root, false), !by_kind),
			(Msg::KindGroup, Action::Breakdown(root, true), by_kind),
		] {
			draw_step_button(self, c, area(x, panel.y + 6., 122., 28.), action, i18n::msg(label), on, p);
			x += 128.;
		}
		if root != Id(0) {
			draw_button(
				self,
				c,
				area(x, panel.y + 6., 136., 28.),
				Action::Breakdown(Id(0), by_kind),
				i18n::msg(Msg::ScopeEntireScan),
				false,
				p,
			);
			x += 144.;
		}
		let path = fit_path_middle(c, &d.path(root), 12., right - x);
		text(c, x, panel.y + 11., right - x, 12., p.dim, path, 1.);
		let s = &self.summary;
		let headings = [
			if by_kind { Msg::KindGroup } else { Msg::ExtGroup },
			Msg::TypeCount,
			Msg::ColAllocated,
			Msg::TypeChange,
		];
		let columns = [(left, 200.), (right - 402., 112.), (right - 278., 128.), (right - 140., 132.)];
		for (col, (x, w)) in columns.into_iter().enumerate() {
			if col == 3 && !s.compared {
				continue;
			}
			let action = Action::SortGroups(col);
			let arrow = if col != s.column {
				""
			} else if s.descending {
				" ↓"
			} else {
				" ↑"
			};
			text(
				c,
				x,
				TOP - 28.,
				w,
				12.,
				if col == s.column { p.accent } else { p.dim },
				format!("{}{arrow}", i18n::msg(headings[col])),
				if col == 0 { 0. } else { 1. },
			);
			self.hits.push((area(x, TOP - 31., w, 28.), action));
		}
		for (j, (group, amount)) in s.rows.iter().skip(self.offset).take(self.page).enumerate() {
			let y = TOP + ROW * j as f32;
			let row = area(left - 4., y, right - left + 4., ROW - 1.);
			let action = Action::GroupFiles(self.offset + j);
			if amount.files > 0 {
				self.hits.push((row, action));
				if self.hover == Some(action) {
					c.rect(row, 6., p.sel, 0.);
				}
			}
			let bar = area(left + 210., y + 11., right - left - 630., 7.);
			c.rect(bar, 3., p.raised, 0.);
			let w = bar.w * amount.bytes as f32 / s.total.max(1) as f32;
			if w > 0. {
				c.rect(area(bar.x, bar.y, w.max(2.), bar.h), 3., p.accent, 0.);
			}
			text(
				c,
				left,
				y + 4.,
				198.,
				13.,
				if amount.files > 0 { p.ink } else { p.dim },
				group.label(),
				0.,
			);
			for (col, value) in [
				(1, disc::grouped(amount.files)),
				(2, size(amount.bytes)),
				(3, signed(amount.change)),
			] {
				if col == 3 && !s.compared {
					continue;
				}
				let (x, w) = columns[col];
				text(
					c,
					x,
					y + 4.,
					w,
					13.,
					if col == 3 && amount.change > 0 { p.rose } else { p.ink },
					value,
					1.,
				);
			}
		}
		c.rect(card, 10., p.panel, 0.);
		text(
			c,
			left,
			card.y + 13.,
			card.w - 44.,
			15.,
			p.ink,
			i18n::fmt(Msg::TypesTotal, &[("n", &disc::grouped(s.len())), ("size", &size(s.total))]),
			0.,
		);
		text(c, left, card.y + 46., card.w - 44., 12., p.dim, i18n::msg(Msg::TypesHint), 0.);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn totals_cover_every_file_and_changes_include_removed_subtrees() {
		let mut tree = ArenaTree::with_capacity(1100);
		tree.root_path = "C:/workspace".into();
		let root = tree.add_node(Id::NONE, "workspace", 0, 0, 10, Flags::IS_DIR);
		let folder = tree.add_node(root, "media", 0, 0, 10, Flags::IS_DIR);
		tree.add_node(folder, ".env", 1, 1, 10, Flags::default());
		let hidden = tree.add_node(folder, "hidden", 0, 0, 10, Flags::IS_DIR.union(Flags::IS_SENSITIVE_DIR));
		tree.add_node(hidden, "private.jpg", 5000, 5000, 10, Flags::default());
		tree.add_node(folder, "duplicate.jpg", 100, 0, 10, Flags::IS_HARDLINK_DEDUPED);
		tree.add_node(folder, "[vhdx-unreclaimed-slack]", 200, 200, 10, Flags::default());
		let mut old = tree.clone();
		let missing = old.add_node(folder, "old", 0, 0, 10, Flags::IS_DIR);
		old.add_node(missing, "small.jpg", 8, 8, 10, Flags::default());
		old.add_node(missing, "gone.dat", 32, 32, 10, Flags::default());
		old.rollup_subtree_sizes();
		for i in 0..1050 {
			tree.add_node(folder, &format!("image{i}.JPG"), 4, 4, 10, Flags::default());
		}
		tree.add_node(root, "outside.jpg", 55, 55, 10, Flags::default());
		tree.rollup_subtree_sizes();
		let m = Meter::default();
		let d = Data::new(Arc::new(tree), Some(&old), &m).unwrap();
		for by_kind in [true, false] {
			let summary = Summary::build(&d, folder, by_kind, &m).unwrap();
			assert_eq!(summary.total, 4201);
			assert_eq!(summary.len(), 3);
			let amount = &summary.rows[0].1;
			assert_eq!((amount.files, amount.bytes, amount.change), (1050, 4200, 4192));
			assert_eq!(summary.rows[2].1.change, -32);
			assert!(summary.scope(2).is_none());
			let rows = d.search_in("", 1, true, &m, &summary.scope(0).unwrap()).unwrap();
			assert_eq!(rows.len(), 1050);
		}
		m.scan.cancelled.store(true, Relaxed);
		assert!(Summary::build(&d, root, true, &m).is_err());
	}
}
