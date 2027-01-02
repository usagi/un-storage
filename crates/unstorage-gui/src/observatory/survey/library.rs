//! File views operate on node IDs. Only visible rows need formatted paths and dates.
mod advice;
pub(super) mod bench;
mod daily;
mod duplicates;
mod environments;
pub(super) mod packed;
pub(super) use duplicates::Checks;
pub(super) mod journal;
mod media;
mod organize;
mod periods;
mod photos;
mod video;
pub(super) use media::Loaded;
pub(super) mod routines;
mod rules;
use rules::Recipe;
mod presentation;
use super::*;
use organize::{check_folder, undo_rows};
use periods::Basis;
pub(super) use photos::Photos;

use std::fs;

use unstorage_scan::organize::{FileMark, plain_folder};

pub(super) fn tr(ja: &'static str, en: &'static str) -> &'static str {
	if i18n::is_ja() { ja } else { en }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Mode {
	#[default]
	Folder,
	All,
	Duplicates,
	Media(media::Lens),
	Environments,
	Arrange,
	Period(Basis),
	Undo,
}

#[derive(Clone, Debug)]
pub(super) struct View {
	pub root: Id,
	pub mode: Mode,
	pub query: String,
	batch: Vec<String>,
	rule: rules::Rule,
	source_identity: Option<(u64, u64)>,
	reference: Option<PathBuf>,
	idle: bool,
	shared: bool,
	by_owner: bool,
	sort: Vec<(usize, bool)>,
	offset: usize,
	selected: Option<Id>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Cmd {
	Open(Id, Mode),
	Plot,
	Pin,
	Tab(usize),
	Older,
	Dismiss,
	Pair(isize),
	Tree(usize),
	Group(isize),
	Page(isize),
	Scale,
	Inspect,
	Zoom,
	Focus(usize),
	ShiftPeriod(isize),
	Recent,
	Kind(usize),
	Prev,
	Next,
	Up,
	Refresh,
	Columns,
	Width(usize, i8),
	Visible(usize),
	Order(usize, bool),
	History,
	Recall(usize),
	SaveQuery,
	Forget(usize),
	Preview,
	Compare,
	Keep(u8),
	Ignore(Id),
	Idle,
	Shared,
	Projects,
	Policies,
	Recipe(Recipe),
	Named,
	Routines,
	SaveRoutine(usize),
	TryRoutine(usize),
	RemoveRoutine(usize),
	Reasons(usize),
	RecallRule(usize),
	ForgetRule(usize),
	Reference,
	Zip,
	ZipPage(usize),
	NumberRows,
	Bench(bench::Op),
	SaveDraft,
	Apply,
	Undo,
	Exclude(Id),
	Move,
	Close,
}

#[derive(Clone, Debug)]
struct Transfer {
	from: PathBuf,
	to: PathBuf,
	mark: FileMark,
}

#[derive(Default)]
pub(super) struct Table {
	view: View,
	pub rows: Vec<Id>,
	has_history: bool,
	environments: HashMap<Id, environments::Entry>,
	advice: advice::Advice,
	periods: periods::Periods,
	gallery: photos::Gallery,
	board: media::Board,
	copies: HashMap<Id, usize>,
	same_folders: HashSet<Id>,
	overlap: Option<String>,
	linked: usize,
	checked: Vec<Arc<duplicates::Group>>,
	moves: HashMap<Id, Transfer>,
	deferred: HashSet<Id>,
	impact: String,
	branches: Vec<Id>,
	conflicts: HashMap<Id, Option<bool>>,
	skipped: usize,
	reasons: Vec<(Id, &'static str)>,
	changes: HashMap<Id, &'static str>,
}
pub(super) struct Files {
	zip: packed::Report,
	routines: Vec<routines::Routine>,
	board_plan: bench::Board,
	board_page: usize,
	board_confirm: Option<bench::Op>,
	current: Table,
	pub(super) checks: duplicates::Checks,
	loading: bool,
	token: Arc<()>,
	tabs: Vec<View>,
	back: Vec<View>,
	forward: Vec<View>,
	preferred_sort: Vec<(usize, bool)>,
	widths: [f32; 7],
	visible: [bool; 7],
	pub panel: Option<Cmd>,
	pub(super) compare_on_open: bool,
	saved: Vec<String>,
	recipes: Vec<String>,
	pub(super) ignored: HashSet<PathBuf>,
	pub(super) exclusion_error: Option<String>,
	history: Vec<String>,

	excluded: HashSet<Id>,

	loaded: bool,
}

impl Default for Files {
	fn default() -> Self {
		Self {
			zip: packed::Report::default(),
			routines: vec![],
			board_plan: bench::Board::default(),
			board_page: 0,
			board_confirm: None,
			current: Table::default(),
			checks: duplicates::Checks::default(),
			loading: false,
			token: Arc::new(()),
			tabs: vec![],
			back: vec![],
			forward: vec![],
			preferred_sort: vec![],
			widths: [225., 108., 96., 150., 82., 200., 96.],
			visible: [true; 7],
			panel: None,
			compare_on_open: false,
			saved: vec![],
			recipes: vec![],
			ignored: HashSet::new(),
			exclusion_error: None,
			history: vec![],

			excluded: HashSet::new(),
			loaded: false,
		}
	}
}
impl Files {
	pub(super) fn table_top(&self) -> f32 {
		if self.current.advice.visible() || matches!(self.current.view.mode, Mode::Period(_)) {
			218.
		} else if !self.current.gallery.active() {
			166.
		} else {
			300.
		}
	}

	pub fn preview(&self) -> bool {
		matches!(self.current.view.mode, Mode::Arrange | Mode::Period(_) | Mode::Undo)
	}
	pub fn root(&self) -> Id {
		self.current.view.root
	}
	pub fn query(&self) -> String {
		self.current.view.query.clone()
	}
	pub(super) fn remap_tabs(&self, old: &Data, new: &Data) -> Vec<View> {
		self.tabs
			.iter()
			.filter_map(|v| {
				let root = new.t.resolve_subpath(&old.path(v.root))?;
				if !new.dir(root) || new.hidden[root.0 as usize] {
					return None;
				}
				let mut next = v.clone();
				next.root = root;
				next.selected = v.selected.and_then(|n| new.t.resolve_subpath(&old.path(n)));
				Some(next)
			})
			.collect()
	}
	pub(super) fn restore_tabs(&mut self, tabs: Vec<View>) {
		self.tabs = tabs;
	}
	pub fn reset(&mut self) {
		self.current = Table::default();
		self.tabs.clear();
		self.back.clear();
		self.forward.clear();
		self.panel = None;
		self.excluded.clear();
	}
	pub(super) fn load(&mut self) {
		if self.loaded {
			return;
		}
		self.loaded = true;
		let Some(path) = super::super::persistence::app_config_dir().map(|p| p.join("file-view.json")) else {
			return;
		};
		match read_exclusions(&path.with_file_name("excluded-projects.json")) {
			Ok(set) => self.ignored = set,
			Err(e) => {
				self.exclusion_error = Some(format!(
					"{} {e}",
					tr(
						"除外設定を読み取れません。一括整理を停止しました。",
						"Cannot read exclusions. Bulk plans disabled."
					)
				));
			}
		}
		if let Ok(bytes) = fs::read(path.with_file_name("file-order.json"))
			&& let Ok(order) = serde_json::from_slice::<Vec<(usize, bool)>>(&bytes)
			&& order.len() <= 7
			&& order.iter().all(|(col, _)| *col < 7)
		{
			self.preferred_sort = order;
		}
		if let Ok(bytes) = fs::read(path.with_file_name("organizer-rules.json"))
			&& let Ok(rules) = serde_json::from_slice::<Vec<String>>(&bytes)
		{
			self.recipes = rules.into_iter().filter(|r| r.len() <= 4096).take(4).collect();
		}
		if let Ok(bytes) = fs::read(path)
			&& let Ok((saved, widths, visible)) = serde_json::from_slice::<(Vec<String>, [f32; 7], [bool; 7])>(&bytes)
		{
			self.saved = saved.into_iter().filter(|s| s.len() <= 4096).take(12).collect();
			self.widths = widths.map(|w| w.clamp(70., 500.));
			self.visible = visible;
			self.visible[0] = true;
		}
	}
	fn save(&self) -> Result<(), String> {
		let base =
			super::super::persistence::app_config_dir().ok_or_else(|| tr("設定を保存できません", "Settings unavailable").to_string())?;
		fs::create_dir_all(&base).map_err(|e| e.to_string())?;
		fs::write(
			base.join("organizer-rules.json"),
			serde_json::to_vec(&self.recipes).map_err(|e| e.to_string())?,
		)
		.map_err(|e| e.to_string())?;
		fs::write(
			base.join("file-view.json"),
			serde_json::to_vec(&(&self.saved, self.widths, self.visible)).map_err(|e| e.to_string())?,
		)
		.map_err(|e| e.to_string())
	}
}

fn ext(d: &Data, n: Id) -> &str {
	breakdown::extension(d.name(n))
}
const KINDS: [(&str, &str, &str); 5] = [
	("書類", "Documents", "pdf,doc,docx,ppt,pptx,xls,xlsx,txt,md,csv,odt"),
	("写真・画像", "Pictures", "jpg,jpeg,png,gif,bmp,webp,avif,heic,tiff,tif,psd,svg,exr"),
	("動画", "Videos", "mp4,mkv,avi,mov,webm,m4v,wmv,ts,mpg,mpeg"),
	("音楽", "Music", "wav,flac,mp3,m4a,aac,opus,ogg,aiff"),
	("圧縮ファイル", "Archives", "zip,gz,bz2,rar,7z,tar,xz,zst"),
];
fn query_label(query: &str) -> &str {
	query
		.strip_prefix("ext:")
		.and_then(|list| KINDS.iter().find(|kind| kind.2 == list))
		.map_or(query, |&(ja, en, _)| tr(ja, en))
}
fn category(d: &Data, n: Id) -> Option<&'static str> {
	match breakdown::kind(&ext(d, n).to_ascii_lowercase()) {
		Msg::KindImage => Some("Pictures"),
		Msg::KindDocs => Some("Documents"),
		Msg::FilterVideo => Some("Videos"),
		Msg::KindAudio => Some("Music"),
		Msg::FilterTypes => Some("Archives"),
		_ => None,
	}
}
fn parent(d: &Data, n: Id) -> Id {
	d.t.parent[n.0 as usize]
}
fn compare(d: &Data, a: Id, b: Id, col: usize, places: &[usize]) -> std::cmp::Ordering {
	let (i, j) = (a.0 as usize, b.0 as usize);

	match col {
		0 => d
			.name(a)
			.chars()
			.flat_map(char::to_lowercase)
			.cmp(d.name(b).chars().flat_map(char::to_lowercase)),
		1 => d.t.allocated_bytes[i].cmp(&d.t.allocated_bytes[j]),
		2 => d.t.logical_bytes[i].cmp(&d.t.logical_bytes[j]),
		3 => d.t.mtime_unix_secs[i].cmp(&d.t.mtime_unix_secs[j]),
		4 => ext(d, a)
			.chars()
			.flat_map(char::to_lowercase)
			.cmp(ext(d, b).chars().flat_map(char::to_lowercase)),
		5 => places[parent(d, a).0 as usize].cmp(&places[parent(d, b).0 as usize]),
		_ => d.delta(a).cmp(&d.delta(b)),
	}
}

fn order(d: &Data, view: &View, ids: &mut [Id], m: &Meter) -> Result<(), String> {
	// Resolve each parent once, even when millions of files share a handful of folders.
	let mut places = Vec::new();
	if view.sort.iter().any(|s| s.0 == 5) {
		places.resize(d.t.len(), 0);
		let mut parents = Vec::new();
		for (i, &id) in ids.iter().enumerate() {
			if i % 8192 == 0 {
				m.check()?;
			}
			let folder = parent(d, id);
			if places[folder.0 as usize] == 0 {
				places[folder.0 as usize] = 1;
				parents.push((d.path(folder), folder));
			}
		}
		parents.sort_unstable_by(|a, b| a.0.cmp(&b.0));
		for (i, (_, folder)) in parents.into_iter().enumerate() {
			places[folder.0 as usize] = i;
		}
	}
	// Repeated names in large results need only one case-insensitive comparison per symbol pair.
	let mut names = Vec::new();
	let count = d.t.segments.len();
	if count <= 250_000 && ids.len() >= count.saturating_mul(4) && view.sort.iter().any(|s| s.0 == 0) {
		let mut sorted: Vec<_> = d.t.segments.iter().collect();
		let cmp = |a: &str, b: &str| a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase));
		sorted.sort_unstable_by(|a, b| cmp(a.1, b.1));
		names.resize(count, 0u32);
		for (rank, group) in (0u32..).zip(sorted.chunk_by(|a, b| cmp(a.1, b.1).is_eq())) {
			for (id, _) in group {
				names[id.0 as usize] = rank;
			}
		}
	}
	let rank = |n: Id| names[d.t.name[n.0 as usize].0 as usize];
	data::sort_checked(ids, m, |&a, &b| {
		if view.mode == Mode::Folder {
			let c = d.dir(b).cmp(&d.dir(a));
			if !c.is_eq() {
				return c;
			}
		}
		for &(col, desc) in &view.sort {
			let cmp = if col == 0 && !names.is_empty() {
				rank(a).cmp(&rank(b))
			} else {
				compare(d, a, b, col, &places)
			};
			if !cmp.is_eq() {
				return if desc { cmp.reverse() } else { cmp };
			}
		}
		a.0.cmp(&b.0)
	})
}

pub(super) fn record_results(d: &Data, query: String, m: &Meter) -> Result<Table, String> {
	build(
		d,
		View {
			mode: Mode::All,
			query,
			..View::default()
		},
		&[],
		m,
	)
}
fn build(d: &Data, view: View, undo: &[Transfer], m: &Meter) -> Result<Table, String> {
	let mut t = Table { view, ..Table::default() };
	let root = t.view.root;
	let mode = t.view.mode;
	t.has_history = journal::exists(Path::new(&d.path(root)));
	if mode == Mode::Environments {
		environments::collect(d, &mut t, m)?;
		return Ok(t);
	}
	if mode == Mode::Undo {
		undo_rows(d, &mut t, undo, m)?;
		return Ok(t);
	}
	if matches!(mode, Mode::Arrange | Mode::Period(_)) {
		let dir = PathBuf::from(d.path(root));
		plain_folder(&dir)?;
		routines::check_scope(&dir, t.view.source_identity)?;
		organize::check_project(&dir)?;
		check_folder(d, root)?;
		if mode == Mode::Arrange && t.view.rule.recipe == Recipe::Draft {
			journal::open_draft(d, &mut t, m)?;
			return Ok(t);
		}
		let destination = Path::new(&t.view.rule.name);
		if mode == Mode::Arrange && destination.is_absolute() {
			plain_folder(destination)?;
			organize::check_project(destination)?;
			let folder =
				d.t.resolve_subpath(&t.view.rule.name)
					.filter(|&id| id != root && d.dir(id) && same_root(&d.path(id), &t.view.rule.name))
					.ok_or_else(|| tr("走査内の別フォルダーを指定してください", "Choose another folder in this scan").to_owned())?;
			check_folder(d, folder)?;
		}
	}
	let filters = filters::Filters::parse(&t.view.query)?;
	let it: Box<dyn Iterator<Item = Id> + '_> = if matches!(mode, Mode::Folder | Mode::Arrange | Mode::Period(_)) {
		Box::new(d.t.children_of(root))
	} else {
		Box::new(breakdown::descendants(&d.t, root))
	};
	let count = d.t.descendant_count[root.0 as usize] as usize;
	if matches!(mode, Mode::All | Mode::Duplicates) && t.view.query.is_empty() {
		t.rows.reserve_exact(count.min(d.t.len()));
	}
	let matches_name = |s: &str| filters.matches_name(&s.to_lowercase());
	let hits = if t.view.query.is_empty() {
		m.phase(3, count);
		vec![]
	} else {
		d.matching_symbols(count, m, matches_name)?
	};
	let mut used = HashSet::new();
	for (i, n) in it.enumerate() {
		if i % 8192 == 0 {
			m.check()?;
			m.done.store(i + hits.len(), Relaxed);
		}
		let j = n.0 as usize;
		if d.hidden[j] || State::is_vhdx_slack_node(d, n) || (mode != Mode::Folder && d.dir(n)) {
			continue;
		}
		if !(t.view.query.is_empty()
			|| (hits.get(d.t.name[j].0 as usize).copied().unwrap_or_else(|| matches_name(d.name(n))) && filters.accepts(d, n)))
		{
			continue;
		}
		if let Mode::Media(lens) = mode
			&& (!media::media(d, n)
				|| matches!(lens, media::Lens::Videos | media::Lens::Sessions | media::Lens::Long) && !media::movie(d, n)
				|| lens == media::Lens::Burst && media::movie(d, n))
		{
			continue;
		}
		if mode == Mode::Arrange && !t.view.rule.recipe.daily() {
			let Some(item) = rules::plan_rule(d, n, &t.view.rule, &mut used) else {
				if t.view.source_identity.is_some() {
					t.reasons.push((n, routines::reason(d, n, &t.view.rule.name)));
				}
				t.skipped += 1;
				continue;
			};
			if t.view.rule.recipe == Recipe::Numbered && item.from.file_name() != item.to.file_name() {
				t.conflicts.insert(n, duplicates::compare_existing(d, n, &item, m));
			}
			t.moves.insert(n, item);
		}
		t.rows.push(n);
	}
	if mode == Mode::Arrange && t.view.rule.recipe.daily() {
		daily::propose(d, &mut t, m)?;
		return Ok(t);
	}
	if let Mode::Period(basis) = mode {
		periods::build_periods(d, &mut t, basis, m)?;
		return Ok(t);
	}
	if let Mode::Media(lens) = mode {
		media::build(d, &mut t, lens, m)?;
		return Ok(t);
	}
	if mode == Mode::Duplicates {
		duplicates::find(d, &mut t, m)?;
		return Ok(t);
	} else if mode == Mode::Folder {
		t.advice = advice::Advice::inspect(d, root, &t.rows, m)?;
	}
	m.check()?;
	m.phase(4, t.rows.len());
	order(d, &t.view, &mut t.rows, m)?;
	m.check()?;
	Ok(t)
}

impl Default for View {
	fn default() -> Self {
		Self {
			root: Id(0),
			mode: Mode::Folder,
			query: String::new(),
			batch: vec![],
			rule: rules::Rule::default(),
			source_identity: None,
			reference: None,
			idle: false,
			shared: false,
			by_owner: false,
			sort: vec![(0, false)],
			offset: 0,
			selected: None,
		}
	}
}

fn merge(old: &ArenaTree, root: Id, branch: &ArenaTree, m: &Meter) -> Result<(ArenaTree, Vec<Id>), String> {
	merge_branches(old, &[(root, branch)], m)
}

// Disjoint replacements share one pass over the old arena and one rollup.
pub(super) fn merge_branches(old: &ArenaTree, branches: &[(Id, &ArenaTree)], m: &Meter) -> Result<(ArenaTree, Vec<Id>), String> {
	let mut slots = vec![0_u8; old.len()];
	let mut capacity = old.len();
	for (index, &(root, branch)) in branches.iter().enumerate() {
		let i = root.0 as usize;
		slots[i] = u8::try_from(index + 1).map_err(|e| e.to_string())?;
		capacity = capacity
			.saturating_sub(old.descendant_count[i] as usize)
			.saturating_add(branch.len());
	}
	let mut tree = ArenaTree::with_capacity(capacity);
	let branch = branches.last().ok_or("empty refresh")?.1;
	let measured = branches.iter().all(|(_, tree)| tree.measured_sizes);
	tree.root_path.clone_from(&old.root_path);
	// Keep the older cutoff for unrefreshed siblings. Never publish a mixed scan as a historical record.
	tree.scanned_at_unix_secs = old.scanned_at_unix_secs;
	// A subtree walk can only estimate allocation on a volume previously scanned via its file table.
	let estimate = (old.measured_sizes && !measured).then(|| old.estimated_allocated_bytes());
	let old_bytes = estimate.as_ref().unwrap_or(&old.allocated_bytes);
	tree.measured_sizes = old.measured_sizes && measured;
	tree.volume_total_bytes = branch.volume_total_bytes;
	tree.volume_free_bytes = branch.volume_free_bytes;
	let mut map = vec![Id::NONE; old.len()];
	// Reuse classification for repeated names. Bound the temporary index on large, mostly unique trees.
	let mut symbols = vec![None; old.segments.len().min(262_144)];

	for i in 0..old.len() {
		if i % 16384 == 0 {
			m.check()?;
		}
		let n = Id(u32::try_from(i).unwrap());
		let p = old.parent[i];
		let par = if p.is_some() { map[p.0 as usize] } else { Id::NONE };
		if p.is_some() && (!par.is_some() || slots[p.0 as usize] != 0) {
			continue;
		}
		let at_root = slots[i] != 0;
		let branch = if at_root { branches[usize::from(slots[i]) - 1].1 } else { branch };
		let mut classify = || {
			let name = old.node_name(n);
			(tree.segments.intern(name), unstorage_core::NameKind::of(name))
		};
		let (symbol, kind) = if let Some(slot) = symbols.get_mut(old.name[i].0 as usize) {
			*slot.get_or_insert_with(classify)
		} else {
			classify()
		};
		let id = tree.add_symbol(
			par,
			symbol,
			kind,
			if at_root { 0 } else { old.logical_bytes[i] },
			if at_root { 0 } else { old_bytes[i] },
			if at_root {
				branch.mtime_unix_secs[0]
			} else {
				old.mtime_unix_secs[i]
			},
			if at_root {
				branch.flags[0].union(old.flags[i])
			} else {
				old.flags[i]
			},
		);
		let j = id.0 as usize;
		tree.stamp[j] = if at_root { branch.stamp[0] } else { old.stamp[i] };
		tree.category[j] = old.category[i];
		tree.evidence[j] = old.evidence[i];
		map[i] = id;
	}
	drop(symbols);
	drop(slots);
	let bases: Vec<_> = branches.iter().map(|(root, _)| map[root.0 as usize]).collect();
	if bases.iter().any(|id| !id.is_some()) {
		return Err("overlapping scan branches".into());
	}
	// Unchanged nodes are emitted in old index order. Preserve their correspondence
	// so comparison never rebuilds name maps outside the refreshed branch.
	let mut retained = 0;
	for i in 0..map.len() {
		if map[i].is_some() {
			map[retained] = Id(u32::try_from(i).unwrap());
			retained += 1;
		}
	}
	map.truncate(retained);
	let original = map;
	for (base, &(_, branch)) in bases.into_iter().zip(branches) {
		let mut map = Vec::with_capacity(branch.len());
		map.push(base);
		for i in 1..branch.len() {
			if i % 16384 == 0 {
				m.check()?;
			}
			let n = Id(u32::try_from(i).unwrap());
			let id = tree.add_node(
				map[branch.parent[i].0 as usize],
				branch.node_name(n),
				branch.logical_bytes[i],
				branch.allocated_bytes[i],
				branch.mtime_unix_secs[i],
				branch.flags[i],
			);
			tree.stamp[id.0 as usize] = branch.stamp[i];
			map.push(id);
		}
	}
	tree.rollup_subtree_sizes();
	tree.refine_semantic_categories(old.scanned_at_unix_secs, unstorage_core::ColdDataPolicy::default());
	Ok((tree, original))
}

pub(super) fn refresh(d: &Data, root: Id, m: &Meter, exclude: bool) -> Result<(Arc<Data>, Id), String> {
	let name = d.path(root);
	let path = Path::new(&name);
	plain_folder(path)?;
	if d.t.is_virtual_guest_node(root) || d.t.flags[root.0 as usize].contains(Flags::IS_VIRTUAL_FS_MOUNT) {
		return Err(tr("仮想ディスクは全体を再走査してください", "Rescan the entire virtual disk").into());
	}
	let branch = data::open_any_target(path, m, FileTableUse::WhenAllowed)?;
	m.check()?;
	let (tree, original) = if root == Id(0) {
		(branch, vec![])
	} else {
		merge(&d.t, root, &branch, m)?
	};
	let new_root = if root == Id(0) {
		Id(0)
	} else {
		tree.resolve_subpath(&name)
			.ok_or_else(|| tr("フォルダーが変わりました", "Folder changed").to_string())?
	};
	let mut fresh = Data::new_with_options(Arc::new(tree), None, m, exclude)?;
	fresh.source_id = d.source_id;
	routines::check_scope(Path::new(&fresh.t.root_path), d.source_id)?;
	fresh.compare_branch(&d.t, m, original, new_root)?;
	m.check()?;
	Ok((Arc::new(fresh), new_root))
}

pub(super) struct ResultView {
	table: Option<Table>,
	fresh: Option<Arc<Data>>,
	direction: i8,

	message: String,
}
impl ResultView {
	fn new(table: Table, direction: i8) -> Self {
		Self {
			table: Some(table),
			fresh: None,
			direction,

			message: String::new(),
		}
	}
}

impl State {
	pub(super) fn scan_quick_files(&mut self, path: PathBuf, bus: &EventLoopProxy<Answer>) {
		self.files.load();
		let sort = self.files.preferred_sort.clone();
		let (exclude, keep) = (self.exclude_dot_dirs, self.keep_records);
		self.start(bus, path.display().to_string(), move |m| {
			let data = scan_target(&path, m, FileTableUse::Never, exclude, keep)?;
			let mut view = View::default();
			if !sort.is_empty() {
				view.sort = sort;
			}
			let table = build(&data, view, &[], m)?;
			Ok(Output::QuickFiles(data, Box::new(table)))
		});
	}
	pub(super) fn accept_quick_files(&mut self, table: Table) {
		self.accept_files(ResultView::new(table, 0));
	}
	fn view_now(&self) -> View {
		let mut v = self.files.current.view.clone();
		v.offset = self.offset;
		v.selected = self.selected;
		v
	}
	pub(super) fn browsing(&self) -> bool {
		self.active_tab == WorkspaceTab::Explorer && self.listing == Listing::Library
	}
	pub(super) fn accept_files(&mut self, mut r: ResultView) {
		self.phase = AppPhase::Ready;
		let mut selection = None;
		if let Some(fresh) = r.fresh.take() {
			self.fresh = Some((fresh, 0.));
			self.adopt_fresh();
		} else if self.browsing() && r.table.is_some() {
			let now = self.view_now();
			if let Some(tab) = self
				.files
				.tabs
				.iter_mut()
				.find(|v| v.mode == now.mode && v.root == now.root && v.query == now.query)
			{
				tab.clone_from(&now);
			}
			match r.direction {
				-1 => {
					self.files.back.pop();
					self.files.forward.push(now);
				}
				1 => {
					self.files.forward.pop();
					self.files.back.push(now);
				}
				2 => {
					selection = Some(std::mem::take(&mut self.selection));
				}
				_ => {
					self.files.forward.clear();
					self.files.back.push(now);
					if self.files.back.len() > 64 {
						self.files.back.remove(0);
					}
				}
			}
		}
		self.files.panel = std::mem::take(&mut self.files.compare_on_open).then_some(Cmd::Compare);
		self.notice = r.message;
		if let Some(mut t) = r.table {
			self.active_tab = WorkspaceTab::Explorer;
			self.modal = ModalKind::None;
			self.listing = Listing::Library;
			self.offset = t.view.offset;
			self.atlas.key = None;
			self.rows = std::mem::take(&mut t.rows);
			self.clamp();
			self.selected = t.view.selected.filter(|n| self.rows.contains(n));
			self.selection = selection.unwrap_or_default();
			self.click = None;
			self.hover = None;
			self.reveal = r.direction == 2 && self.selected.is_some();
			self.files.excluded = std::mem::take(&mut t.deferred);
			if !t.view.query.is_empty() {
				self.files.history.retain(|q| *q != t.view.query);
				self.files.history.insert(0, t.view.query.clone());
				self.files.history.truncate(12);
			}
			self.files.token = Arc::new(());
			if t.view.mode == Mode::Duplicates && self.basket.items().is_empty() {
				self.files.checks = Checks::default();
			}
			self.files.current = t;
			self.files.update_impact();
			self.remember_copies();
			if let Some(id) = self.selected {
				self.files.focus_photo(id);
			}
		}
	}
	fn visit(&mut self, bus: &EventLoopProxy<Answer>, v: View, direction: i8) {
		let Some(d) = self.growth_data().or_else(|| self.data.clone()) else {
			return;
		};
		self.start(bus, d.path(v.root), move |m| {
			let undo = if v.mode == Mode::Undo {
				journal::read(Path::new(&d.path(v.root)))?
			} else {
				vec![]
			};
			Ok(Output::Files(Box::new(ResultView::new(build(&d, v, &undo, m)?, direction))))
		});
	}
	pub(super) fn file_search(&mut self, bus: &EventLoopProxy<Answer>, root: Id, query: String) {
		self.visit(
			bus,
			View {
				root,
				mode: Mode::All,
				query,
				sort: self.files.current.view.sort.clone(),
				..View::default()
			},
			0,
		);
	}

	pub(super) fn file_action(&mut self, cmd: Cmd, bus: &EventLoopProxy<Answer>) {
		let Some(d) = self.growth_data().or_else(|| self.data.clone()) else {
			return;
		};
		self.files.load();
		let mut view = self.view_now();
		let root = view.root;
		let mut direction = 0;
		match cmd {
			Cmd::Bench(op) => {
				self.workbench(op, bus, None);
				return;
			}
			Cmd::Plot => {
				self.atlas.results = !self.atlas.results;
				return;
			}
			Cmd::Pin => {
				if matches!(view.mode, Mode::All | Mode::Folder) {
					if let Some(i) = self
						.files
						.tabs
						.iter()
						.position(|v| v.mode == view.mode && v.root == view.root && v.query == view.query)
					{
						self.files.tabs.remove(i);
					} else if self.files.tabs.len() < 3 {
						self.files.tabs.push(view);
					}
				}
				return;
			}
			Cmd::Tab(i) => {
				let Some(tab) = self.files.tabs.get(i) else { return };
				view = tab.clone();
			}
			Cmd::Idle | Cmd::Shared | Cmd::Projects => {
				match cmd {
					Cmd::Idle => view.idle = !view.idle,
					Cmd::Shared => view.shared = !view.shared,
					_ => view.by_owner = !view.by_owner,
				}
				view.offset = 0;
				view.selected = None;
			}
			Cmd::Ignore(n) => {
				self.toggle_ignore(&d, n);
				return;
			}
			Cmd::Dismiss => {
				self.files.current.advice.dismissed = true;
				return;
			}
			Cmd::Older => {
				if let Some((_, query)) = self.files.current.advice.older.clone() {
					self.file_search(bus, root, query);
				}
				return;
			}
			Cmd::ShiftPeriod(delta) => {
				self.shift_period(delta);
				return;
			}
			Cmd::Page(_) | Cmd::Group(_) | Cmd::Scale | Cmd::Inspect | Cmd::Zoom | Cmd::Focus(_) => {
				self.board_action(cmd);
				return;
			}
			Cmd::Pair(delta) => {
				self.change_pair(delta);
				return;
			}
			Cmd::Recent => {
				view = View {
					root,
					mode: Mode::All,
					sort: vec![(3, true)],
					..View::default()
				};
			}
			Cmd::Kind(i) => {
				self.file_search(bus, root, format!("ext:{}", KINDS[i].2));
				return;
			}
			Cmd::Open(n, mode) => {
				if self.browsing() && matches!(mode, Mode::Period(_)) && mode == view.mode && root == n {
					return;
				}
				if !d.dir(n) {
					return;
				}
				view = View {
					root: n,
					mode,
					..View::default()
				};
				if !self.files.preferred_sort.is_empty() && matches!(mode, Mode::Folder | Mode::All) {
					view.sort.clone_from(&self.files.preferred_sort);
				} else if mode == Mode::All {
					view.sort = vec![(1, true)];
				}
			}
			Cmd::Order(col, add) => {
				if matches!(view.mode, Mode::Duplicates | Mode::Arrange | Mode::Period(_) | Mode::Undo) {
					return;
				}
				let desc = view.sort.iter().find(|x| x.0 == col).map_or(matches!(col, 1..=3 | 6), |x| !x.1);
				if add {
					view.sort.retain(|x| x.0 != col);
				} else {
					view.sort.clear();
				}
				view.sort.push((col, desc));
				if matches!(view.mode, Mode::Folder | Mode::All) {
					self.files.preferred_sort.clone_from(&view.sort);
					if let Some(base) = super::super::persistence::app_config_dir()
						&& let Err(e) = fs::create_dir_all(&base)
							.and_then(|()| fs::write(base.join("file-order.json"), serde_json::to_vec(&view.sort)?))
					{
						self.notice = e.to_string();
					}
				}
				view.offset = 0;
				direction = 2;
			}
			Cmd::Prev => {
				let Some(prev) = self.files.back.last() else {
					return;
				};
				view = prev.clone();
				direction = -1;
			}
			Cmd::Next => {
				let Some(next) = self.files.forward.last() else {
					return;
				};
				view = next.clone();
				direction = 1;
			}
			Cmd::Up => {
				let n = if view.mode == Mode::Folder && root != Id(0) {
					parent(&d, root)
				} else {
					root
				};
				view = View {
					root: n,
					selected: Some(root),
					..View::default()
				};
			}
			Cmd::Refresh => {
				if self.refresh.is_some() {
					self.notice = i18n::msg(Msg::RefreshBusyWait).into();
					return;
				}
				if self.fresh.is_some() {
					self.show_fresh(bus);
					return;
				}
				let exclude = self.exclude_dot_dirs;
				let target = self.selected.filter(|&n| d.dir(n) && view.mode == Mode::Folder).unwrap_or(root);
				let path = d.path(root);
				self.start(bus, d.path(target), move |m| {
					let (fresh, _) = refresh(&d, target, m, exclude)?;
					view.root = fresh.t.resolve_subpath(&path).unwrap_or(Id(0));
					view.selected = view.selected.and_then(|id| fresh.t.resolve_subpath(&d.path(id)));
					if !matches!(view.mode, Mode::All | Mode::Folder) {
						view.mode = Mode::Folder;
					}
					let mut out = ResultView::new(build(&fresh, view, &[], m)?, 0);
					out.message = format!("{}  {}", tr("再走査", "Rescanned"), d.path(target));
					out.fresh = Some(fresh);
					Ok(Output::Files(Box::new(out)))
				});
				return;
			}
			Cmd::Reasons(_) => {
				self.files.panel = Some(cmd);
				return;
			}
			Cmd::SaveRoutine(i) => {
				if let Some((name, _)) = self.files.recipes.get(i).and_then(|v| v.split_once('|')) {
					let label: String = name.trim().chars().take(36).collect();
					self.files.panel = None;
					self.editing = Some(Action::Files(cmd));
					self.set_input_text(&label);
				}
				return;
			}
			Cmd::Routines | Cmd::RemoveRoutine(_) | Cmd::TryRoutine(_) => {
				self.routine(cmd, String::new(), bus);
				return;
			}
			Cmd::ZipPage(at) => {
				self.files.panel = Some(Cmd::ZipPage(at));
				return;
			}
			Cmd::Zip | Cmd::Reference => {
				self.files.panel = None;
				self.editing = Some(Action::Files(cmd));
				let sibling = PathBuf::from(d.path(root)).with_added_extension("zip");
				if cmd == Cmd::Zip && sibling.is_file() {
					self.set_input_text(&sibling.display().to_string());
				} else {
					self.set_input_text("");
				}
				return;
			}
			Cmd::ForgetRule(i) => {
				if i < self.files.recipes.len() {
					self.files.recipes.remove(i);
					if let Err(e) = self.files.save() {
						self.notice = e;
					}
				}
				return;
			}
			Cmd::Named | Cmd::RecallRule(_) => {
				let initial = if let Cmd::RecallRule(i) = cmd {
					self.files.recipes.get(i).cloned().unwrap_or_default()
				} else {
					String::new()
				};
				self.files.panel = None;
				self.editing = Some(Action::Files(Cmd::Named));
				self.set_input_text(&initial);
				return;
			}
			Cmd::Recipe(recipe) => {
				view = View {
					root,
					mode: Mode::Arrange,
					batch: self.files.recipes.clone(),
					rule: rules::Rule {
						recipe,
						..rules::Rule::default()
					},
					..View::default()
				};
			}
			Cmd::Keep(policy) => {
				self.select_copies(&d, policy);
				return;
			}
			Cmd::Policies | Cmd::Columns | Cmd::History | Cmd::Compare | Cmd::Preview => {
				self.files.panel = if self.files.panel == Some(cmd) { None } else { Some(cmd) };
				return;
			}
			Cmd::Visible(i) => {
				if i != 0 {
					self.files.visible[i] = !self.files.visible[i];
				}
				if let Err(e) = self.files.save() {
					self.notice = e;
				}
				return;
			}
			Cmd::Width(i, delta) => {
				self.files.widths[i] = (self.files.widths[i] + f32::from(delta) * 24.).clamp(70., 500.);
				if let Err(e) = self.files.save() {
					self.notice = e;
				}
				return;
			}
			Cmd::SaveQuery => {
				if !view.query.is_empty() {
					self.files.saved.retain(|s| s != &view.query);
					self.files.saved.insert(0, view.query);
					self.files.saved.truncate(12);
					if let Err(e) = self.files.save() {
						self.notice = e;
					}
				}
				self.files.panel = Some(Cmd::History);
				return;
			}
			Cmd::Forget(i) => {
				if i < self.files.saved.len() {
					self.files.saved.remove(i);
					if let Err(e) = self.files.save() {
						self.notice = e;
					}
				}
				return;
			}
			Cmd::Recall(i) => {
				if let Some(q) = self.files.saved.iter().chain(&self.files.history).nth(i).cloned() {
					self.file_search(bus, root, q);
				}
				return;
			}
			Cmd::NumberRows => {
				self.notice = match self.files.number_rows(&d, &self.rows) {
					Ok(()) => tr(
						"更新日と連番を移動予定に反映しました",
						"Planned names now use modification date and sequence",
					)
					.into(),
					Err(e) => e,
				};
				return;
			}
			Cmd::SaveDraft => {
				if view.mode == Mode::Arrange && !self.rows.is_empty() {
					self.notice = match journal::save_draft(
						Path::new(&d.path(root)),
						&self.rows,
						&self.files.current.moves,
						&self.files.excluded,
					) {
						Ok(()) => tr("下書きを保存しました。仕分けから開けます。", "Draft saved. Reopen from Organize.").into(),
						Err(e) => e,
					};
				}
				return;
			}
			Cmd::Apply => {
				self.apply_files(bus, d);
				return;
			}
			Cmd::Undo => {
				view = View {
					root,
					mode: Mode::Undo,
					..View::default()
				};
			}
			Cmd::Exclude(n) => {
				let excluded = self.files.excluded.contains(&n);
				let t = &self.files.current;
				if t.view.rule.recipe == Recipe::Related
					&& let Some(row) = t.moves.get(&n)
				{
					for (&id, v) in &t.moves {
						if v.to.parent() == row.to.parent() {
							if excluded {
								self.files.excluded.remove(&id);
							} else {
								self.files.excluded.insert(id);
							}
						}
					}
				} else if !self.files.excluded.insert(n) {
					self.files.excluded.remove(&n);
				}
				self.files.update_impact();
				return;
			}
			Cmd::Move => {
				if let Some(n) = self.selected {
					self.stage_archive(n);
				}
				return;
			}
			Cmd::Tree(at) => {
				self.files.panel = Some(Cmd::Tree(at));
				return;
			}
			Cmd::Close => {
				self.files.panel = None;
				return;
			}
		}
		self.visit(bus, view, direction);
	}
}

use super::draw::{Palette, ROW, draw_button, draw_quiet_button, draw_step_button, folder, text};
#[cfg(test)]
pub(super) fn measure(d: &Data, count: usize) {
	let start = Instant::now();
	let table = build(
		d,
		View {
			mode: Mode::All,
			sort: vec![(1, true)],
			..View::default()
		},
		&[],
		&Meter::default(),
	)
	.unwrap();
	assert_eq!(table.rows.len(), count);
	let elapsed = start.elapsed();
	for (query, expected) in [("ext:mp4", count / 4), ("f123.wav", count / 1000)] {
		let timer = Instant::now();
		let matches = build(
			d,
			View {
				mode: Mode::All,
				query: query.to_owned(),
				..View::default()
			},
			&[],
			&Meter::default(),
		)
		.unwrap();
		assert_eq!(matches.rows.len(), expected);
		eprintln!("search {count} {query} {expected} hits {:?}", timer.elapsed());
	}
	eprintln!(
		"files {count} sort {:?}, row buffer {} bytes",
		elapsed,
		table.rows.capacity() * size_of::<Id>()
	);
}
#[cfg(test)]
mod checks;

fn exclusion_key(path: &Path) -> std::borrow::Cow<'_, Path> {
	#[cfg(windows)]
	if let Some(s) = path.to_str() {
		let normal = s.replace('/', r"\");
		let normal = normal.strip_prefix(r"\\?\").unwrap_or(&normal);
		return PathBuf::from(normal.to_uppercase()).into();
	}
	path.into()
}
pub(super) fn overlaps_exclusion(path: &Path, ignored: &HashSet<PathBuf>) -> bool {
	if ignored.is_empty() {
		return false;
	}
	let file = exclusion_key(path);
	ignored.iter().any(|p| {
		let p = exclusion_key(p);
		file.starts_with(&p) || p.starts_with(&file)
	})
}
pub(super) fn exact_exclusion(path: &Path, ignored: &HashSet<PathBuf>) -> bool {
	ignored.iter().any(|p| exclusion_key(p) == exclusion_key(path))
}
fn read_exclusions(path: &Path) -> std::io::Result<HashSet<PathBuf>> {
	match fs::read(path) {
		Ok(data) => {
			let paths: HashSet<PathBuf> = serde_json::from_slice(&data)?;
			if paths
				.iter()
				.any(|p| !p.is_absolute() || p.components().any(|c| c == std::path::Component::ParentDir))
			{
				return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
			}
			Ok(paths)
		}
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashSet::new()),
		Err(e) => Err(e),
	}
}
fn save_exclusions(path: &Path, paths: &HashSet<PathBuf>) -> std::io::Result<()> {
	use std::io::Write as _;
	let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
	let mut file = File::options().write(true).create_new(true).open(&tmp)?;
	let written = serde_json::to_writer(&mut file, paths)
		.map_err(std::io::Error::from)
		.and_then(|()| file.flush())
		.and_then(|()| file.sync_all());
	drop(file);
	let result = written.and_then(|()| fs::rename(&tmp, path));
	if result.is_err() {
		let _ = fs::remove_file(tmp);
	}
	result
}
impl State {
	pub(super) fn toggle_exclusion(&mut self, path: PathBuf) {
		self.files.load();
		if let Some(error) = &self.files.exclusion_error {
			self.notice.clone_from(error);
			return;
		}
		let Some(base) = super::super::persistence::app_config_dir() else {
			self.notice = tr("設定を保存できません", "Settings unavailable").into();
			return;
		};
		let mut paths = self.files.ignored.clone();
		let removed = exact_exclusion(&path, &paths);
		if removed {
			paths.retain(|p| exclusion_key(p) != exclusion_key(&path));
		} else {
			paths.insert(path);
		}
		match fs::create_dir_all(&base).and_then(|()| save_exclusions(&base.join("excluded-projects.json"), &paths)) {
			Ok(()) => {
				self.files.ignored = paths;
				self.relief.invalidate();
				self.notice = if removed {
					tr("除外を解除しました", "Exclusion removed")
				} else {
					tr(
						"一括整理から除外しました。既存の予定はそのままです",
						"Excluded from bulk plans. Existing items are unchanged.",
					)
				}
				.into();
			}
			Err(e) => self.notice = e.to_string(),
		}
	}
}
