//! **`① ディスク`**: the whole drive as one disc.
//!
//! The gold wedge is free space, the inner ring what fills the rest, the outer ring one level deeper, and the thin
//! green rim how much of each part can be tidied up. The disc is rasterized in polar coordinates into a cached layer,
//! with hover, selection and basket marks painted separately.

use std::f32::consts::TAU;

use super::super::i18n::{self, Msg};
use super::draw::{
	Palette, draw_button, draw_four_point_star, draw_mint_cta, draw_quiet_button, draw_step_button, fit_path_middle, share, signed, text,
};
use super::growth::{Spot, grown, spots};
use super::*;
use unstorage_core::analyze_cargo_output;
use unuit_canvas::{Prepared, mix_rgb};

/// Parts thinner than this are gathered into one "everything else" part.
const MIN_ANGLE: f32 = 0.02;
const MIN_LEAF_ANGLE: f32 = 0.012;
const HOLE: f32 = 0.385;
const INNER_END: f32 = 0.69;
const OUTER_START: f32 = 0.702;
const OUTER_END: f32 = 0.925;
const RIM_START: f32 = 0.938;
/// The free wedge is pulled out of the disc by this share of the radius.
const FREE_PULL: f32 = 0.045;
const FREE_END: f32 = 0.945;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
	Free,
	Node(Id),
	/// Small siblings gathered together.
	Rest,
	/// Used space the scan could not see.
	Unseen,
}

#[derive(Clone, Debug)]
struct Slice {
	part: Part,
	bytes: u64,
	/// Bytes the suggestions can tidy up inside this part.
	tidy: u64,
	from: f32,
	to: f32,
	leaves: Vec<Leaf>,
}

#[derive(Clone, Debug)]
struct Leaf {
	node: Id,
	tidy_share: f32,
	grown: u64,
	from: f32,
	to: f32,
}

#[derive(Default)]
struct Model {
	slices: Vec<Slice>,
	rest_count: usize,
	total: u64,
	tidy: Vec<Id>,
	/// Set while showing what grew: the places to list, largest growth first.
	spots: Option<Vec<Spot>>,
	/// Parts of the disc that hold at least one of those places.
	spotted: HashSet<Id>,
	most_grown: u64,
}

#[derive(Clone, Copy, Default)]
struct Place {
	cx: f32,
	cy: f32,
	radius: f32,
}

#[derive(Default)]
pub(super) struct Disc {
	past: Vec<(Id, Option<Id>)>,
	future: Vec<(Id, Option<Id>)>,
	root: Option<Id>,
	picked: Option<Id>,
	model: Model,
	growth: bool,
	/// The part of the disc that shows the selected node.
	mark: Option<Id>,
	model_key: Option<(usize, Id, u64, u64, bool)>,
	place: Place,
	layer: Vec<[u8; 4]>,
	layer_key: Option<LayerKey>,
	generation: u64,
}

type LayerKey = (usize, Theme, u8, u32, u64, u32);

impl Disc {
	pub(super) fn root(&self) -> Id {
		self.root.unwrap_or(Id(0))
	}

	pub(super) fn picked(&self) -> Option<Id> {
		self.picked
	}

	pub(super) fn pick(&mut self, node: Id) {
		self.picked = Some(node);
	}

	pub(super) fn navigate(&mut self, node: Id) {
		if self.root() != node {
			if self.past.len() >= 128 {
				self.past.remove(0);
			}
			self.past.push((self.root(), self.picked));
			self.future.clear();
			self.open(node);
		}
	}
	pub(super) fn travel(&mut self, forward: bool) -> bool {
		let current = (self.root(), self.picked);
		let (source, target) = if forward {
			(&mut self.future, &mut self.past)
		} else {
			(&mut self.past, &mut self.future)
		};
		let Some((root, pick)) = source.pop() else {
			return false;
		};
		target.push(current);
		self.root = Some(root);
		self.picked = pick;
		true
	}
	pub(super) fn open(&mut self, node: Id) {
		self.root = Some(node);
		self.picked = None;
	}

	pub(super) fn shows_growth(&self) -> bool {
		self.growth
	}

	/// Switches between what is there now and what grew.
	pub(super) fn show_growth(&mut self, on: bool) {
		self.growth = on;
		self.picked = None;
	}

	/// Goes one level up and keeps the part we came from selected.
	pub(super) fn up(&mut self, d: &Data) -> bool {
		let from = self.root();
		let parent = d.t.parent[from.0 as usize];
		if !parent.is_some() {
			return false;
		}
		// Levels the drive view skips (`Users`, the home folder) lead straight back to the drive.
		let skipped = promoted(d, Id(0)).is_some_and(|chain| chain.contains(&parent));
		self.navigate(if skipped { Id(0) } else { parent });
		self.picked = Some(from);
		true
	}

	/// Moves the selection through the list by `by` rows.
	pub(super) fn step(&mut self, by: isize) {
		let nodes = self.model.listed();
		let Some(last) = nodes.len().checked_sub(1) else {
			return;
		};
		let now = self.picked.and_then(|p| {
			nodes.iter().position(|&n| n == p).or_else(|| {
				self.model
					.slice_of(p)
					.and_then(|s| nodes.iter().position(|&n| Part::Node(n) == s.part))
			})
		});
		self.picked = Some(nodes[now.map_or(0, |i| i.saturating_add_signed(by).min(last))]);
	}

	pub(super) fn hit(&self, x: f32, y: f32) -> Option<Action> {
		let Place { cx, cy, radius } = self.place;
		if radius <= 0. {
			return None;
		}
		let (dx, dy) = (x - cx, y - cy);
		let r = dx.hypot(dy) / radius;
		if r < HOLE - 0.03 {
			return (self.root() != Id(0)).then_some(Action::DiscUp);
		}
		if r > 1. {
			return None;
		}
		let a = angle(dx, dy);
		let slice = self.model.slices.iter().find(|s| (s.from..s.to).contains(&a))?;
		if r >= OUTER_START
			&& let Some(leaf) = slice.leaves.iter().find(|l| (l.from..l.to).contains(&a))
		{
			return Some(Action::DiscPick(leaf.node));
		}
		match slice.part {
			Part::Node(n) if r <= INNER_END => Some(Action::DiscPick(n)),
			_ => None,
		}
	}

	fn refresh_model(&mut self, d: &Arc<Data>, used: u64, free: u64) {
		let root = self.root();
		let key = (Arc::as_ptr(d) as usize, root, used, free, self.growth);
		if self.model_key != Some(key) {
			self.model = Model::new(d, root, used, free);
			if self.growth {
				self.model.show_spots(d, spots(d, root));
			}
			self.model_key = Some(key);
			self.generation += 1;
		}
		self.mark = self.picked.and_then(|p| self.model.shown_as(d, p));
		if self.mark.is_none() {
			self.picked = self.model.listed().first().copied();
			self.mark = self.picked.and_then(|p| self.model.shown_as(d, p));
		}
	}
}

/// Clockwise angle from twelve o'clock, in `0..TAU`.
fn angle(dx: f32, dy: f32) -> f32 {
	dx.atan2(-dy).rem_euclid(TAU)
}

/// `C:\`, `C:/`, `C:`, or `/`.
fn is_volume_root(path: &str) -> bool {
	let trimmed = path.trim_end_matches(['/', '\\']);
	trimmed.is_empty() && !path.is_empty() || trimmed.len() == 2 && trimmed.ends_with(':')
}

/// When one folder holds most of a drive, its contents say more than its name. Returns the levels to skip.
fn promoted(d: &Data, root: Id) -> Option<Vec<Id>> {
	let size_of = |n: Id| d.t.allocated_bytes[n.0 as usize];
	let total = size_of(root);
	let mut chain = Vec::new();
	let mut at = root;
	loop {
		let big =
			d.t.children_of(at)
				.filter(|&n| d.dir(n) && !d.hidden[n.0 as usize])
				.max_by_key(|&n| size_of(n))?;
		let dominant = if chain.is_empty() {
			size_of(big) > total / 2
		} else {
			size_of(big) > size_of(at) / 20 * 19
		};
		if !dominant {
			break;
		}
		chain.push(big);
		at = big;
	}
	(!chain.is_empty()).then_some(chain)
}

/// Largest set of nodes the suggestions may tidy up, without overlaps.
pub(super) fn tidy_nodes(d: &Data) -> Vec<Id> {
	let mut nodes: Vec<Id> = Vec::new();
	for ins in &d.insights {
		if ins.tier != TrustTier::DirectBasketSafe || ins.kind == InsightKind::SystemRecycleBin {
			continue;
		}
		let Some(n) = ins.node else {
			continue;
		};
		if ins.kind == InsightKind::RustTargetSurgical {
			nodes.extend(analyze_cargo_output(&d.t, n).removable_nodes(n));
		} else {
			nodes.push(n);
		}
	}
	let all = nodes.clone();
	nodes.retain(|&n| !all.iter().any(|&o| o != n && d.t.is_ancestor(o, n, false)));
	nodes
}

pub(super) fn tidy_bytes(d: &Data, tidy: &[Id], node: Id) -> u64 {
	if tidy.iter().any(|&t| d.t.is_ancestor(t, node, true)) {
		return d.removable(node);
	}
	tidy.iter()
		.filter(|&&t| d.t.is_ancestor(node, t, false))
		.fold(0, |sum, t| sum.saturating_add(d.removable(*t)))
}

impl Model {
	fn new(d: &Data, root: Id, used: u64, free: u64) -> Self {
		let size_of = |n: Id| d.t.allocated_bytes[n.0 as usize];
		let mut items: Vec<Id> = d.t.children_of(root).filter(|&n| size_of(n) > 0).collect();
		if root == Id(0)
			&& let Some(chain) = promoted(d, root)
		{
			// Keep the siblings of every skipped level so that nothing disappears.
			for level in &chain {
				items.retain(|n| n != level);
				items.extend(d.t.children_of(*level).filter(|&n| size_of(n) > 0 && !chain.contains(&n)));
			}
		}
		items.sort_unstable_by(|a, b| size_of(*b).cmp(&size_of(*a)).then(a.0.cmp(&b.0)));

		let sum: u64 = items.iter().map(|&n| size_of(n)).sum();
		// Free space belongs to a whole drive. A scanned folder is shown by itself.
		let is_drive = root == Id(0) && used + free > 0 && (is_volume_root(&d.t.root_path) || sum > used / 5 * 3);
		let (free, unseen) = if is_drive { (free, used.saturating_sub(sum)) } else { (0, 0) };
		let total = sum + free + unseen;
		if total == 0 {
			return Self::default();
		}
		let tidy = tidy_nodes(d);
		let grown_since = |n: Id| if d.earlier.is_some() { grown(d, n) } else { 0 };
		#[allow(clippy::cast_possible_truncation)]
		let turn = |bytes: u64| (bytes as f64 / total as f64) as f32 * TAU;
		let mut slices = Vec::new();
		let mut at = 0_f32;
		let mut push = |part, bytes, tidy, leaves: Vec<Leaf>| {
			let to = at + turn(bytes);
			slices.push(Slice {
				part,
				bytes,
				tidy,
				from: at,
				to,
				leaves,
			});
			at = to;
		};
		if free > 0 {
			push(Part::Free, free, 0, Vec::new());
		}
		let mut start = turn(free);
		let mut rest = (0_usize, 0_u64, 0_u64);
		for n in items {
			let bytes = size_of(n);
			if turn(bytes) < MIN_ANGLE {
				rest = (rest.0 + 1, rest.1 + bytes, rest.2 + tidy_bytes(d, &tidy, n));
				continue;
			}
			let mut kids: Vec<Id> = if d.dir(n) && !d.hidden[n.0 as usize] {
				d.t.children_of(n).filter(|&k| turn(size_of(k)) >= MIN_LEAF_ANGLE).collect()
			} else {
				Vec::new()
			};
			kids.sort_unstable_by(|a, b| size_of(*b).cmp(&size_of(*a)).then(a.0.cmp(&b.0)));
			let mut leaf_at = start;
			let leaves = kids
				.into_iter()
				.map(|k| {
					let from = leaf_at;
					leaf_at += turn(size_of(k));
					Leaf {
						node: k,
						tidy_share: tidy_bytes(d, &tidy, k) as f32 / size_of(k).max(1) as f32,
						grown: grown_since(k),
						from,
						to: leaf_at,
					}
				})
				.collect();
			push(Part::Node(n), bytes, tidy_bytes(d, &tidy, n), leaves);
			start += turn(bytes);
		}
		if rest.1 > 0 {
			push(Part::Rest, rest.1, rest.2, Vec::new());
		}
		if unseen > 0 {
			push(Part::Unseen, unseen, 0, Vec::new());
		}
		Self {
			slices,
			rest_count: rest.0,
			total,
			tidy,
			spots: None,
			spotted: HashSet::new(),
			most_grown: 0,
		}
	}

	fn nodes(&self) -> impl Iterator<Item = Id> + '_ {
		self.slices.iter().filter_map(|s| match s.part {
			Part::Node(n) => Some(n),
			_ => None,
		})
	}

	fn show_spots(&mut self, d: &Data, spots: Vec<Spot>) {
		for spot in &spots {
			if let Some(part) = self.shown_as(d, spot.node) {
				self.spotted.insert(part);
			}
		}
		let grown = |s: &Slice| s.leaves.iter().filter(|l| self.spotted.contains(&l.node)).map(|l| l.grown).max();
		self.most_grown = self.slices.iter().filter_map(grown).max().unwrap_or(0);
		self.spots = Some(spots);
	}

	/// While showing growth, parts without any of the listed places step back.
	fn is_quiet(&self, s: &Slice) -> bool {
		let listed = |n: Id| self.spotted.contains(&n);
		self.spots.is_some() && !s.leaves.iter().any(|l| listed(l.node)) && !matches!(s.part, Part::Node(n) if listed(n))
	}

	/// Nodes the list on the right shows, in order.
	fn listed(&self) -> Vec<Id> {
		self.spots
			.as_ref()
			.map_or_else(|| self.nodes().collect(), |s| s.iter().map(|s| s.node).collect())
	}

	/// `node` or its closest ancestor that has its own part of the disc.
	fn shown_as(&self, d: &Data, node: Id) -> Option<Id> {
		let mut at = node;
		while at.is_some() {
			if self.slice_of(at).is_some() {
				return Some(at);
			}
			at = d.t.parent[at.0 as usize];
		}
		None
	}

	/// The slice showing `node`, either as itself or in its outer ring.
	fn slice_of(&self, node: Id) -> Option<&Slice> {
		self.slices
			.iter()
			.find(|s| s.part == Part::Node(node) || s.leaves.iter().any(|l| l.node == node))
	}
}

struct Paint {
	hues: [u32; 4],
	system: u32,
	quiet: u32,
	gold: [u32; 2],
	mint: u32,
	grown: u32,
	ink: u32,
	hole: u32,
}

impl Paint {
	const fn for_theme(theme: Theme, p: Palette) -> Self {
		let (hues, system, quiet, gold, hole) = match theme {
			Theme::LunarEclipse => (
				[0x00cf_a5ec, 0x00a9_9df0, 0x00e3_a9d8, 0x009a_b0ee],
				0x0066_5a86,
				0x0049_3d68,
				[0x00ff_e9a8, 0x00f3_ae42],
				0x0030_2450,
			),
			Theme::MidnightSun => (
				[0x00b3_a4ea, 0x009f_b2ea, 0x00cf_ade6, 0x0095_c0e4],
				0x00b4_adbf,
				0x00d5_ccc6,
				[0x00ff_e19a, 0x00ee_a93c],
				0x00ff_fbf4,
			),
			Theme::AnnularEclipse => (
				[0x00a9_9be8, 0x008f_9ae6, 0x00bb_a6ee, 0x0083_a5e2],
				0x004a_5378,
				0x0030_3a60,
				[0x00ff_e9a8, 0x00f3_ae42],
				0x0016_1f42,
			),
		};
		Self {
			hues,
			system,
			quiet,
			gold,
			mint: p.mint,
			grown: p.rose,
			ink: p.ink,
			hole,
		}
	}
}

pub(super) fn is_system(d: &Data, n: Id) -> bool {
	let i = n.0 as usize;
	d.t.flags[i].contains(Flags::IS_MANAGED_APP_BOUNDARY)
		|| d.t.category[i] == unstorage_core::ReclaimCategory::ProtectedSystemOrVcs
		|| (d.t.parent[i] == Id(0) && d.t.node_name(n).eq_ignore_ascii_case("ProgramData"))
}

fn slice_color(d: &Data, paint: &Paint, index: usize, part: Part) -> u32 {
	match part {
		Part::Free => paint.gold[1],
		Part::Node(n) if is_system(d, n) => paint.system,
		Part::Node(_) => paint.hues[index % paint.hues.len()],
		Part::Rest => paint.system,
		Part::Unseen => paint.quiet,
	}
}

/// `un-app / target` tells more than a bare `target`.
pub(super) fn spot_label(d: &Data, n: Id) -> String {
	let parent = d.t.parent[n.0 as usize];
	if parent.is_some() && parent != Id(0) {
		format!("{} / {}", d.name(parent), d.name(n))
	} else {
		d.name(n).to_owned()
	}
}

pub(super) fn age_text(secs: i64) -> String {
	let (unit, n) = match secs {
		..3_600 => (Msg::AgeMinutesFmt, secs.max(0) / 60),
		3_600..172_800 => (Msg::AgeHoursFmt, secs / 3_600),
		_ => (Msg::AgeDaysFmt, secs / 86_400),
	};
	i18n::fmt(unit, &[("n", &n.to_string())])
}

/// `5310578` as `5,310,578`.
pub(super) fn grouped(n: usize) -> String {
	let digits = n.to_string();
	let mut out = String::with_capacity(digits.len() + digits.len() / 3);
	for (i, c) in digits.chars().enumerate() {
		if i > 0 && (digits.len() - i).is_multiple_of(3) {
			out.push(',');
		}
		out.push(c);
	}
	out
}

/// Dark ink on light parts and light ink on dark ones.
fn ink_on(color: u32) -> u32 {
	let [_, r, g, b] = color.to_be_bytes();
	let luma = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114;
	if luma > 128_000 { 0x0013_1735 } else { 0x00f4_f1ff }
}

fn over(dst: &mut [f32; 4], color: u32, alpha: f32) {
	if alpha <= 0. {
		return;
	}
	let [_, r, g, b] = color.to_be_bytes();
	for (d, s) in dst.iter_mut().zip([r, g, b]) {
		*d = f32::from(s) * alpha + *d * (1. - alpha);
	}
	dst[3] = alpha + dst[3] * (1. - alpha);
}

/// One colored ring sector in physical pixels.
struct Arc2 {
	r0: f32,
	r1: f32,
	from: f32,
	to: f32,
	color: u32,
	alpha: f32,
	/// Second gradient color, blended in towards the rim.
	rim: Option<u32>,
}

impl Arc2 {
	fn cover(&self, r: f32, a: f32, gap: f32) -> f32 {
		let radial = (r - self.r0 + 0.5).clamp(0., 1.) * (self.r1 - r + 0.5).clamp(0., 1.);
		if radial <= 0. {
			return 0.;
		}
		// Distance to the straight sides, measured along the arc.
		let side = ((a - self.from) * r).min((self.to - a) * r) - gap + 0.5;
		radial * side.clamp(0., 1.)
	}
}

#[derive(Clone, Copy)]
struct Finish {
	tier: u8,
	gold: u32,
	edge: u32,
	glass: u32,
	glow: u32,
}

impl Finish {
	fn new(tier: u8, p: Palette) -> Self {
		Self {
			tier,
			gold: p.accent,
			edge: p.edge_hi,
			glass: p.panel,
			glow: p.glow_b,
		}
	}

	fn face(self, arc: &Arc2, r: f32, a: f32, light: f32, scale: f32) -> u32 {
		let depth = arc.r1 - arc.r0;
		if self.tier == 1 || depth < 4. * scale {
			return arc.color;
		}
		let u = (r - arc.r0) / depth;
		if arc.r0 < 0. {
			return mix_rgb(
				arc.color,
				self.edge,
				(u.powi(4) * if self.tier == 3 { 0.38 } else { 0.12 }).clamp(0., 1.),
			);
		}
		let shade = if self.tier == 2 {
			0.14 * (0.6 - u)
		} else {
			let edge = (r - arc.r0).min(arc.r1 - r).min((a - arc.from).min(arc.to - a) * r) / scale;
			let bevel = (1. - edge / 3.2).clamp(0., 1.);
			let sheen = (1. - (light - 0.42).abs() * 5.).clamp(0., 1.);
			(1. - bevel) * (0.20 * light + 0.24 * sheen - 0.16 * u) + bevel * (if u > 0.5 { light } else { -light }) * 0.52
		};
		mix_rgb(arc.color, if shade > 0. { 0x00ff_ffff } else { 0x0010_132e }, shade.abs())
	}

	fn rim(self, px: &mut [f32; 4], r: f32, radius: f32, a: f32, light: f32, scale: f32) {
		let rich = self.tier == 3;
		let width = radius * 0.076;
		let t = (r - radius) / width;
		let gold = mix_rgb(self.gold, 0x00ff_f8dc, (light * 0.50).max(0.));
		let line = |pos: f32, w: f32| (0.5 + w * scale * 0.5 - (r - pos).abs()).clamp(0., 1.);
		let inner = radius * (HOLE - 0.032);
		if r < radius {
			over(px, self.gold, line(inner, if rich { 1.7 } else { 1. }) * 0.84);
			if rich && radius > 70. * scale {
				over(px, self.edge, line(inner - 4. * scale, 1.));
				over(px, gold, line(inner - 7. * scale, 0.8) * 0.55);
			}
			return;
		}
		if t > 1. {
			return;
		}
		if rich {
			// Fixed highlights on the rim stay independent of the data angles.
			let reflection = (1. - (light.abs() - 0.58).abs() * 5.).max(0.);
			let bevel = (1. - (t - 0.79).abs() * 5.).max(0.);
			let brass = mix_rgb(0x0061_371d, 0x00ff_c45e, 0.46 + 0.32 * light);
			let polished = mix_rgb(brass, 0x00ff_f7cd, (0.5 * reflection + 0.5 * bevel).min(1.));
			over(px, mix_rgb(self.glass, polished, 0.12 + 0.88 * bevel), 1.);
			over(px, polished, line(radius + width * 0.21, 1.));
			over(px, gold, line(radius + width * 0.96, 1.4));
		}
		over(px, gold, line(radius + width * 0.12, 1.3));
		let steps = if radius < 75. * scale {
			32.
		} else if rich {
			120.
		} else {
			60.
		};
		let f = a * steps / TAU;
		let major = (f.round() % 5.) == 0.;
		let dist = (f - f.round()).abs() * TAU * r / steps;
		let weight = if major { 1.35 } else { 0.72 };
		if t > 0.18 && t < if major { 0.70 } else { 0.48 } {
			over(
				px,
				if rich || major { gold } else { self.edge },
				(weight * scale + 0.5 - dist).clamp(0., 1.),
			);
		}
	}
}

/// Rasterizes the disc into premultiplied RGBA, split across a few threads.
fn rasterize(side: usize, radius: f32, arcs: &[Arc2], free: Option<&Arc2>, scale: f32, finish: Finish) -> Vec<[u8; 4]> {
	let mut layer = vec![[0_u8; 4]; side * side];
	let mid = side as f32 / 2.;
	let gap = 0.8 * scale;
	let mut order: Vec<&Arc2> = arcs.iter().collect();
	order.sort_unstable_by(|x, y| x.from.total_cmp(&y.from));
	let workers = if side < 200 {
		1
	} else {
		std::thread::available_parallelism().map_or(1, |n| n.get().clamp(1, 4))
	};
	let rows_each = side.div_ceil(workers).max(1);
	std::thread::scope(|scope| {
		for (block, rows) in layer.chunks_mut(rows_each * side).enumerate() {
			let order = &order;
			scope.spawn(move || {
				for (row, line) in rows.chunks_mut(side).enumerate() {
					let y = (block * rows_each + row) as f32 + 0.5 - mid;
					for (col, out) in line.iter_mut().enumerate() {
						let x = col as f32 + 0.5 - mid;
						let r = x.hypot(y);
						if r > radius * (if finish.tier > 1 { 1.076 } else { 1. }) + 1. {
							continue;
						}
						let mut px = [0_f32; 4];
						if finish.tier > 1 {
							over(&mut px, finish.glow, 0.30 * (1. - r / (1.076 * radius)).max(0.));
						}
						let a = angle(x, y);
						let light = -(x * 0.58 + y * 0.81) / radius;
						if r <= radius + 1. {
							for arc in order.iter().take_while(|s| s.from <= a).filter(|s| s.to >= a) {
								let alpha = arc.cover(r, a, gap) * arc.alpha;
								if alpha > 0. {
									over(&mut px, finish.face(arc, r, a, light, scale), alpha);
								}
							}
							if let Some(f) = free {
								let middle = f32::midpoint(f.from, f.to);
								let pull = radius * FREE_PULL;
								let (fx, fy) = (x - middle.sin() * pull, y + middle.cos() * pull);
								let (fr, fa) = (fx.hypot(fy), angle(fx, fy));
								let shade = if finish.tier == 1 {
									f.color
								} else {
									f.rim
										.map_or(f.color, |rim| mix_rgb(f.color, rim, ((fr - f.r0) / (f.r1 - f.r0)).clamp(0., 1.)))
								};
								over(&mut px, shade, f.cover(fr, fa, 0.) * f.alpha);
							}
						}
						if finish.tier > 1 && (r >= radius || r < radius * HOLE) {
							finish.rim(&mut px, r, radius, a, light, scale);
						}
						*out = px.map(|v| v.round().clamp(0., 255.) as u8);
						out[3] = (px[3] * 255.).round().clamp(0., 255.) as u8;
					}
				}
			});
		}
	});
	layer
}

#[derive(Default)]
pub(super) struct Previews {
	key: Option<(usize, Theme, u32)>,
	layers: [Vec<[u8; 4]>; 3],
}

impl Previews {
	pub(super) fn show(&mut self, c: &mut Canvas<'_>, rect: Bounds, theme: Theme, tier: u8) {
		let scale = c.scale();
		let side = (rect.w * scale).round().max(1.) as usize;
		let key = (side, theme, scale.to_bits());
		if self.key != Some(key) {
			let p = Palette::for_theme(theme);
			let paint = Paint::for_theme(theme, p);
			let radius = side as f32 / 2.16;
			let arc = |from: f32, to: f32, color, r0, r1| Arc2 {
				from: from * TAU,
				to: to * TAU,
				color,
				r0: radius * r0,
				r1: radius * r1,
				alpha: 1.,
				rim: None,
			};
			let free = Arc2 {
				rim: Some(paint.gold[1]),
				..arc(0., 0.22, paint.gold[0], HOLE, FREE_END)
			};
			let mut arcs = Vec::new();
			for (i, pair) in [0.22, 0.51, 0.74, 0.90, 1.].windows(2).enumerate() {
				let color = paint.hues[i];
				arcs.push(arc(pair[0], pair[1], color, HOLE, INNER_END));
				arcs.push(arc(pair[0], pair[1], mix_rgb(color, p.panel, 0.28), OUTER_START, OUTER_END));
			}
			self.layers = std::array::from_fn(|i| rasterize(side, radius, &arcs, Some(&free), scale, Finish::new(i as u8 + 1, p)));
			self.key = Some(key);
		}
		blend_layer(
			c,
			&self.layers[usize::from(tier - 1)],
			side,
			(rect.x * scale).round() as isize,
			(rect.y * scale).round() as isize,
		);
	}
}

pub(super) fn trace(c: &mut Canvas<'_>, center: (f32, f32), radius: f32, range: std::ops::Range<f32>, width: f32, color: u32) {
	let (x, y) = center;
	let steps = ((range.end - range.start) * radius / 4.).ceil() as usize;
	let mut last = range.start.sin_cos();
	for i in 1..=steps {
		let next = (range.start + (range.end - range.start) * i as f32 / steps as f32).sin_cos();
		c.line(
			x + radius * last.0,
			y - radius * last.1,
			x + radius * next.0,
			y - radius * next.1,
			width,
			color,
			1.,
		);
		last = next;
	}
}

fn blend_layer(c: &mut Canvas<'_>, layer: &[[u8; 4]], side: usize, x0: isize, y0: isize) {
	let (pixels, width, [cx0, cy0, cx1, cy1], _) = c.pixels_mut();
	for row in 0..side {
		let y = y0 + row.cast_signed();
		if y < cy0.cast_signed() || y >= cy1.cast_signed() {
			continue;
		}
		for col in 0..side {
			let [r, g, b, a] = layer[row * side + col];
			let x = x0 + col.cast_signed();
			if a == 0 || x < cx0.cast_signed() || x >= cx1.cast_signed() {
				continue;
			}
			let at = &mut pixels[y.cast_unsigned() * width + x.cast_unsigned()];
			let [_, br, bg, bb] = at.to_be_bytes();
			let keep = 255 - u32::from(a);
			let mix = |s: u8, d: u8| (u32::from(s) + (u32::from(d) * keep + 127) / 255).min(255);
			*at = (mix(r, br) << 16) | (mix(g, bg) << 8) | mix(b, bb);
		}
	}
}

const ROW_H: f32 = 40.;
const GROWTH_ROW_H: f32 = 50.;
const CARD_H: f32 = 150.;

impl State {
	/// What apps create again below `node`, or the folder of that kind around it. The largest first.
	pub(super) fn suggestions_for(&self, d: &Data, node: Id) -> Vec<usize> {
		let mut found: Vec<usize> = (0..d.insights.len())
			.filter(|&i| {
				let ins = &d.insights[i];
				tidy::section_of(d, ins) == tidy::Section::Remake
					&& ins
						.node
						.is_some_and(|n| d.t.is_ancestor(node, n, true) || d.t.is_ancestor(n, node, false))
					&& !self.insight_is_gone(d, ins)
			})
			.collect();
		found.sort_by_key(|&i| std::cmp::Reverse(d.insights[i].reclaimable_bytes));
		found
	}

	/// The one thing `増えた所` can offer for `node` on the spot: a `target/`, which is named next to its levels, or `node` itself.
	fn growth_offer(&self, d: &Data, node: Id) -> Option<usize> {
		let found = self.suggestions_for(d, node);
		let &[only] = found.as_slice() else {
			return None;
		};
		let ins = &d.insights[only];
		let clear = self.rust_plan_of(d, ins).is_some() || ins.node == Some(node);
		(clear && self.insight_can_be_checked(d, ins)).then_some(only)
	}

	/// Opens `② 減らす` at the largest suggestion inside `node`.
	pub(super) fn review_from_disc(&mut self, node: Id) {
		let Some(d) = self.data.clone() else {
			return;
		};
		if let Some(&index) = self.suggestions_for(&d, node).first() {
			self.open_tidy_at(&d, index);
		} else if let Some(index) = Self::shrink_suggestion(&d, node) {
			self.open_tidy_at(&d, index);
		}
	}

	pub(super) fn draw_tree_disc(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Arc<Data>, p: Palette) {
		let mut disc = std::mem::take(&mut self.tree_disc);
		let picked = self.selected.unwrap_or(Id(0));
		let parent = d.t.parent[picked.0 as usize];
		let root = if self.expanded.contains(&picked) || !parent.is_some() {
			picked
		} else {
			parent
		};
		disc.open(root);
		if picked != root {
			disc.pick(picked);
		}
		let (total, free) = self.effective_volume_info(d);
		disc.refresh_model(d, total.saturating_sub(free), free);
		if picked == root || disc.picked() != Some(picked) {
			disc.mark = None;
			disc.picked = None;
		}
		let radius = ((r.w - 16.).min(r.h - 74.)) * 0.46;
		disc.place = Place {
			cx: r.x + r.w / 2.,
			cy: r.y + r.h / 2. + 12.,
			radius,
		};
		let path = fit_path_middle(c, &d.path(root), 12., r.w - 12.);
		if let Some(Action::DiscPick(id) | Action::Row(id)) = self.hover {
			let detail = format!("{}   {}", size(d.t.allocated_bytes[id.0 as usize]), d.name(id));
			text(c, r.x + 4., r.bottom() - 22., r.w - 8., 12., p.ink, detail, 0.5);
		}
		text(c, r.x + 6., r.y + 6., r.w - 12., 12., p.ink, path, 0.5);
		self.paint_disc(c, d, &mut disc, &Paint::for_theme(self.effective_theme(), p), p);
		self.tree_disc = disc;
	}

	pub(super) fn draw_disc_tab(&mut self, c: &mut Canvas<'_>, w: f32, h: f32, p: Palette) {
		let Some(d) = self.data.clone() else {
			return;
		};
		let (vol_total, free) = self.effective_volume_info(&d);
		let mut disc = std::mem::take(&mut self.disc);
		let picked = disc
			.picked
			.filter(|id| self.atlas.map && (id.0 as usize) < d.t.len() && d.t.is_ancestor(disc.root(), *id, false));
		disc.refresh_model(&d, vol_total.saturating_sub(free), free);
		if let Some(id) = picked {
			disc.pick(id);
		}
		self.draw_disc_heading(c, w, &d, &disc, p);

		let top = 128.;
		let bottom = h - 42.;
		let diameter = (bottom - top).min(w * 0.5).max(200.);
		let theme = self.effective_theme();
		let paint = Paint::for_theme(theme, p);
		self.disc = disc;
		self.map_buttons(c, area(26., top, 226., 28.), p);
		draw_step_button(
			self,
			c,
			area(262., top, 116., 28.),
			Action::ExpandMap,
			if self.atlas.full {
				library::tr("戻す", "Restore")
			} else {
				library::tr("最大化", "Expand")
			},
			self.atlas.full,
			p,
		);
		draw_step_button(
			self,
			c,
			area(388., top, 114., 28.),
			Action::EditGoal,
			library::tr("空きの目標", "Set goal"),
			false,
			p,
		);
		draw_step_button(
			self,
			c,
			area(504., top, 66., 28.),
			Action::MapDepth,
			&format!("{} {}", library::tr("階層", "Depth"), 1 + self.atlas.depth),
			self.atlas.map,
			p,
		);
		let plot = area(
			26.,
			top + 36.,
			if self.atlas.full { w - 52. } else { (w * 0.49).max(diameter) },
			bottom - top - 36.,
		);
		if self.atlas.map {
			self.paint_map(c, plot, &d, self.disc.root(), false, p);
		} else {
			let mut disc = std::mem::take(&mut self.disc);
			disc.place = Place {
				cx: plot.x + plot.w / 2.,
				cy: plot.y + plot.h / 2.,
				radius: plot.w.min(plot.h) * 0.46,
			};
			self.paint_disc(c, &d, &mut disc, &paint, p);
			self.disc = disc;
		}
		if self.atlas.full {
			return;
		}

		let left = plot.right() + 24.;
		let mut side = area(left, top, w - left - 26., bottom - top);
		if self.needs_room(&d) {
			self.draw_relief_card(c, area(side.x, side.y, side.w, relief::CARD_H), &d, p);
			side.y += relief::CARD_H + 12.;
			side.h -= relief::CARD_H + 12.;
		}
		self.draw_disc_side(c, side, &d, &paint, p);
	}

	fn draw_disc_heading(&mut self, c: &mut Canvas<'_>, w: f32, d: &Data, disc: &Disc, p: Palette) {
		let root = disc.root();
		let mut x = 26.;
		if root != Id(0) {
			draw_button(self, c, area(x, 66., 74., 34.), Action::DiscUp, i18n::msg(Msg::NavBack), false, p);
			x += 90.;
		}
		let right = self.draw_disc_switch(c, w, d, disc, p) - 142.;
		draw_button(
			self,
			c,
			area(right, 66., 134., 34.),
			Action::List(Listing::Folders),
			i18n::msg(Msg::Split),
			false,
			p,
		);
		let title_w = right - x - 100.;
		draw_button(self, c, area(right - 88., 66., 80., 34.), Action::Commands, "Ctrl+K", false, p);
		let (title, sub) = if disc.model.spots.is_some() {
			self.growth_heading(d, disc)
		} else {
			let first = disc.model.nodes().next().map(|n| d.name(n).to_owned());
			let title = match first {
				_ if self.needs_room(d) => {
					let free = size(self.effective_free_bytes(d));
					i18n::fmt(Msg::ReliefTitleFmt, &[("drive", &relief::drive_name(d)), ("free", &free)])
				}
				Some(name) if root == Id(0) => i18n::fmt(Msg::DiscTitleFmt, &[("name", &name)]),
				Some(name) => i18n::fmt(Msg::DiscInsideFmt, &[("root", d.name(root)), ("name", &name)]),
				None => i18n::msg(Msg::DiscNothing).to_owned(),
			};
			let msg = if disc.model.slices.first().is_some_and(|s| s.part == Part::Free) {
				Msg::DiscSubDriveFmt
			} else {
				Msg::DiscSubFolderFmt
			};
			let sub = if self.atlas.map {
				library::tr(
					"面積は占有量 · Ctrl＋ホイールで移動 · Ctrl＋K で比較に固定",
					"Area shows disk usage · Ctrl+wheel to zoom · Ctrl+K to pin",
				)
				.to_owned()
			} else if root == Id(0) {
				i18n::fmt(msg, &[("n", &grouped(d.t.len()))])
			} else {
				fit_path_middle(c, &d.path(root), 12.5, title_w - 20.)
			};
			(title, sub)
		};
		text(c, x, 60., title_w, 21., p.ink, title, 0.);
		// The forecast belongs to a whole drive; it takes the place of the line about the scan.
		let horizon = self
			.horizon
			.filter(|_| disc.model.spots.is_none() && disc.model.slices.first().is_some_and(|s| s.part == Part::Free));
		let (sub, ink) = match horizon {
			Some(horizon) => {
				let soon = match horizon {
					Horizon::Day => Msg::HorizonDay,
					Horizon::Days => Msg::HorizonDays,
					Horizon::Week => Msg::HorizonWeek,
					Horizon::Month => Msg::HorizonMonth,
				};
				let ink = if horizon <= Horizon::Days { p.rose } else { p.dim };
				let cause = if let Some(cause) = &self.cause {
					i18n::fmt(
						Msg::HorizonNamedFmt,
						&[
							("age", &age_text(cause.age_secs)),
							("name", &cause.name),
							("size", &size(cause.grown)),
						],
					)
				} else {
					i18n::msg(Msg::HorizonCause).to_owned()
				};
				let action = self
					.cause
					.as_ref()
					.map_or(Action::DiscGrowth(true), |c| Action::CompareRecord(c.record));
				self.hits.push((area(x, 90., title_w, 24.), action));
				let ink = if self.hover == Some(action) { p.ink } else { ink };
				(format!("{}{cause}", i18n::msg(soon)), ink)
			}
			None => (sub, p.dim),
		};
		if root != Id(0) && !disc.shows_growth() && title_w > 190. {
			let mut path = Vec::new();
			let mut at = root;
			while at.is_some() && path.len() < 4 {
				path.push(at);
				at = d.t.parent[at.0 as usize];
			}
			if at.is_some() {
				path.push(Id(0));
			}
			let width = title_w / path.len() as f32;
			for id in path.into_iter().rev() {
				let label = if id == Id(0) { library::tr("全体", "Root") } else { d.name(id) };
				let hit = area(x, 88., width - 2., 21.);
				if id != root && self.job.is_none() {
					self.hits.push((hit, Action::DiscOpen(id)));
				}
				text(c, x, 92., width - 14., 12., if id == root { p.dim } else { p.blue }, label, 0.);
				if id != root {
					text(c, x + width - 13., 92., 12., 12., p.dim, "›", 0.);
				}
				x += width;
			}
		} else {
			text(c, x + 1., 92., title_w, 12.5, ink, sub, 0.);
		}
	}

	/// `いま | 増えた所` at the top right. Returns its left edge.
	fn draw_disc_switch(&mut self, c: &mut Canvas<'_>, w: f32, d: &Data, disc: &Disc, p: Palette) -> f32 {
		let mut grew = i18n::msg(Msg::GrowthTab).to_owned();
		if let Some(last) = self.records.first() {
			let net = i128::from(d.estimated_total) - i128::from(last.allocated_bytes);
			if net != 0 && d.earlier.is_none() {
				grew = format!("{grew}  {}", signed(net));
			}
		}
		let (now_w, grew_w) = (74., 188.);
		let left = w - 26. - now_w - grew_w - 6.;
		let growing = disc.model.spots.is_some();
		for (r, on, label) in [
			(area(left, 66., now_w, 34.), false, i18n::msg(Msg::GrowthNow)),
			(area(left + now_w + 6., 66., grew_w, 34.), true, grew.as_str()),
		] {
			draw_step_button(self, c, r, Action::DiscGrowth(on), label, on == growing, p);
		}
		left
	}

	fn growth_heading(&self, d: &Data, disc: &Disc) -> (String, String) {
		let Some(earlier) = d.earlier else {
			let sub = if self.keep_records {
				Msg::GrowthNoRecordSub
			} else {
				Msg::GrowthOffSub
			};
			return (i18n::msg(Msg::GrowthNoRecord).to_owned(), i18n::msg(sub).to_owned());
		};
		let title = disc.model.spots.iter().flatten().next().map_or_else(
			|| i18n::msg(Msg::GrowthNone).to_owned(),
			|s| i18n::fmt(Msg::GrowthTitleFmt, &[("name", &spot_label(d, s.node))]),
		);
		let age = age_text(d.t.scanned_at_unix_secs - earlier);
		let net = d.delta(disc.root());
		let msg = if net < 0 { Msg::GrowthSubLessFmt } else { Msg::GrowthSubMoreFmt };
		let net = size(u64::try_from(net.unsigned_abs()).unwrap_or(u64::MAX));
		let mut sub = i18n::fmt(msg, &[("age", &age), ("net", &net)]);
		let remake: i128 = disc.model.tidy.iter().map(|&n| d.delta(n).max(0)).sum();
		if remake >= 1 << 20 {
			let remake = size(u64::try_from(remake).unwrap_or(u64::MAX));
			sub = i18n::fmt(Msg::GrowthRemakeFmt, &[("sub", &sub), ("size", &remake)]);
		}
		if disc.root() == Id(0) && d.added_bytes.saturating_add(d.expanded_bytes) > 0 {
			use std::fmt::Write as _;
			let _ = write!(
				sub,
				" · {} {} · {} {}",
				library::tr("新規", "New paths"),
				size(d.added_bytes),
				library::tr("既存の増加", "Expanded"),
				size(d.expanded_bytes)
			);
		}
		(title, sub)
	}

	#[allow(clippy::cast_possible_truncation)]
	fn paint_disc(&self, c: &mut Canvas<'_>, d: &Data, disc: &mut Disc, paint: &Paint, p: Palette) {
		let scale = c.scale();
		let Place { cx, cy, radius } = disc.place;
		let side = (radius * 2.16 * scale).ceil() as usize + 4;
		let hover = match self.hover {
			Some(Action::DiscPick(n) | Action::DiscOpen(n) | Action::Row(n)) => disc.model.shown_as(d, n),
			_ => None,
		};
		let key = (
			side,
			self.effective_theme(),
			self.visual_tier,
			scale.to_bits(),
			disc.generation,
			radius.to_bits(),
		);
		if disc.layer_key != Some(key) {
			let (arcs, free) = disc_arcs(d, disc, paint, radius * scale);
			disc.layer = rasterize(side, radius * scale, &arcs, free.as_ref(), scale, Finish::new(self.visual_tier, p));
			disc.layer_key = Some(key);
		}
		let half = side as f32 / 2.;
		blend_layer(
			c,
			&disc.layer,
			side,
			(cx * scale - half).round() as isize,
			(cy * scale - half).round() as isize,
		);

		// Keep pointer feedback independent of the cached polar raster.
		for slice in &disc.model.slices {
			if matches!(slice.part, Part::Node(n) if Some(n)==hover) {
				trace(c, (cx, cy), radius * INNER_END - 2., slice.from..slice.to, 3., p.ink);
			}
			if matches!(slice.part, Part::Node(n) if self.is_node_staged(n)) {
				trace(c, (cx, cy), radius * (HOLE - 0.024), slice.from..slice.to, 3., p.mint);
			}
			for leaf in &slice.leaves {
				if Some(leaf.node) == hover {
					trace(c, (cx, cy), radius * OUTER_END - 4., leaf.from..leaf.to, 3., p.ink);
				}
				if self.is_node_staged(leaf.node) {
					trace(c, (cx, cy), radius * OUTER_END, leaf.from..leaf.to, 3., p.mint);
				}
			}
			if let Some(n) = disc
				.mark
				.filter(|n| slice.part == Part::Node(*n) || slice.leaves.iter().any(|l| l.node == *n))
			{
				let (a, b, r0, r1) = slice
					.leaves
					.iter()
					.find(|l| l.node == n)
					.map_or((slice.from, slice.to, HOLE, INNER_END), |l| (l.from, l.to, OUTER_START, OUTER_END));
				trace(c, (cx, cy), radius * r0 + 1.5, a..b, 3., p.ink);
				for edge in [a, b] {
					let (sin, cos) = edge.sin_cos();
					c.line(
						cx + radius * r0 * sin,
						cy - radius * r0 * cos,
						cx + radius * r1 * sin,
						cy - radius * r1 * cos,
						1.5,
						p.ink,
						0.86,
					);
				}
				if self.visual_tier != 3 {
					continue;
				}
				trace(c, (cx, cy), radius * 1.055, a..b, 3., p.accent);
				let (sin, cos) = f32::midpoint(a, b).sin_cos();
				draw_four_point_star(c, cx + radius * 1.055 * sin, cy - radius * 1.055 * cos, 8., 2.4, p.ink, 1.);
			}
		}
		if self.active_tab == WorkspaceTab::Explorer {
			let label = if disc.root() == Id(0) {
				size(disc.model.total)
			} else {
				i18n::msg(Msg::NavBack).to_owned()
			};
			text(
				c,
				cx - radius * HOLE + 4.,
				cy - 10.,
				radius * HOLE * 2. - 8.,
				12.,
				p.ink,
				label,
				0.5,
			);
			return;
		}
		let hole = radius * HOLE * 2. - 26.;
		let line = |c: &mut Canvas<'_>, dy: f32, pt: f32, ink: u32, s: &str| text(c, cx - hole / 2., cy + dy, hole, pt, ink, s, 0.5);
		let gold = if self.effective_theme() == Theme::MidnightSun {
			p.accent
		} else {
			0x00ff_e0a0
		};
		let k = (radius / 320.).clamp(0.72, 1.15);
		if let Some(free) = disc.model.slices.first().filter(|s| s.part == Part::Free) {
			line(c, -52. * k, 13. * k, p.dim, i18n::msg(Msg::DiscFree));
			line(c, -32. * k, 27. * k, gold, &size(free.bytes));
			line(c, 10. * k, 13. * k, p.dim, &share(free.bytes, disc.model.total));
		} else {
			line(c, -34. * k, 13. * k, p.dim, d.name(disc.root()));
			line(c, -12. * k, 25. * k, p.ink, &size(disc.model.total));
		}
		draw_disc_labels(c, d, disc, paint);
		if self.visual_tier >= 3 && disc.root() == Id(0) {
			for (x, y, r) in [(0.80, -0.86, 12.), (0.90, -0.80, 4.), (-0.88, 0.80, 6.), (-0.81, 0.86, 3.)] {
				draw_four_point_star(c, cx + radius * x, cy + radius * y, r * k, r * k * 0.26, gold, 0.9);
			}
		}
	}

	fn draw_disc_side(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, paint: &Paint, p: Palette) {
		if self.disc.model.spots.is_some() {
			self.draw_growth_side(c, r, d, p);
			return;
		}
		let picked = self.disc.picked;
		let current = picked.and_then(|n| self.disc.model.slice_of(n)).map(|s| s.part);
		let rows: Vec<(Part, u64, u64)> = self
			.disc
			.model
			.slices
			.iter()
			.filter(|s| s.part != Part::Free)
			.map(|s| (s.part, s.bytes, s.tidy))
			.collect();
		let widest = rows.iter().map(|r| r.1).max().unwrap_or(1).max(1);
		let fits = ((r.h - CARD_H - 40.) / ROW_H).floor().max(1.) as usize;
		let name_w = (r.w * 0.36).min(230.);
		for (i, &(part, bytes, tidy)) in rows.iter().take(fits).enumerate() {
			let row = area(r.x, r.y + i as f32 * ROW_H, r.w, ROW_H - 4.);
			let label = match part {
				Part::Node(n) => {
					self.hits.push((row, Action::DiscPick(n)));
					if self.hover == Some(Action::DiscPick(n)) && current != Some(part) {
						c.rect(row, 9., p.raised, 0.);
					}
					d.name(n).to_owned()
				}
				Part::Rest => i18n::fmt(Msg::DiscRestFmt, &[("n", &self.disc.model.rest_count.to_string())]),
				Part::Unseen => i18n::msg(Msg::DiscUnseen).to_owned(),
				Part::Free => continue,
			};
			if current == Some(part) {
				c.rect(row, 9., p.sel, 0.);
				c.rect(row, 9., p.ink, 1.2);
				if self.visual_tier == 3 {
					draw_four_point_star(c, row.x, row.y + row.h * 0.5, 7., 2., p.accent, 1.);
				}
			}
			let named = matches!(part, Part::Node(_));
			text(
				c,
				row.x + 14.,
				row.y + 7.,
				name_w - 14.,
				13.5,
				if named { p.ink } else { p.dim },
				label,
				0.,
			);
			let mut track = area(row.x + name_w + 10., row.y + 14., (r.w - name_w - 124.).max(40.), 8.);
			if let Part::Node(n) = part
				&& self.is_target_or_branch_checked(n)
			{
				let badge = if self.is_node_staged(n) {
					i18n::msg(Msg::BadgeChecked).to_owned()
				} else {
					format!("● −{}", size(self.basket_branch_bytes_for(n)))
				};
				track.w -= 94.;
				text(c, track.right() + 4., row.y + 7., 90., 12., p.mint, badge, 1.);
			}
			c.rect(track, 4., p.bg, 0.);
			let filled = |v: u64| area(track.x, track.y, (track.w * (v as f32 / widest as f32)).max(3.), track.h);
			let base = match part {
				Part::Node(n) if !is_system(d, n) => paint.hues[0],
				_ => paint.system,
			};
			c.rect(filled(bytes), 4., base, 0.);
			if tidy > 0 {
				c.rect(filled(tidy.min(bytes)), 4., p.mint, 0.);
			}
			text(c, row.right() - 104., row.y + 7., 92., 13., p.ink, size(bytes), 1.);
		}
		let shown = rows.len().min(fits);
		let key_y = r.y + shown as f32 * ROW_H + 4.;
		let mut x = r.x + 14.;
		for (color, msg) in [(paint.hues[0], Msg::DiscKeyUsed), (p.mint, Msg::DiscKeyTidy)] {
			c.rect(area(x, key_y + 6., 10., 10.), 3., color, 0.);
			text(c, x + 16., key_y, 190., 11.5, p.dim, i18n::msg(msg), 0.);
			x += 150.;
		}
		if let Some(n) = picked {
			self.draw_disc_card(c, area(r.x, r.bottom() - CARD_H, r.w, CARD_H), d, n, None, p);
		}
	}

	/// The places that grew, and the earlier records to compare with.
	fn draw_growth_side(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, p: Palette) {
		let picked = self.disc.picked;
		let spots = self.disc.model.spots.clone().unwrap_or_default();
		let widest = spots.first().map_or(1, |s| s.grown).max(1);
		let offer = picked.and_then(|n| self.growth_offer(d, n));
		let card_h = CARD_H + offer.map_or(0., |i| self.growth_offer_height(d, i));
		// Where even one row would not fit above the levels, the card leads to `② 減らす` instead.
		let (offer, card_h) = if r.h - card_h - 52. < GROWTH_ROW_H {
			(None, CARD_H)
		} else {
			(offer, card_h)
		};
		let fits = ((r.h - card_h - 52.) / GROWTH_ROW_H).floor().max(1.) as usize;
		// Keep the selected row visible while the arrow keys walk a long list.
		let at = picked.and_then(|n| spots.iter().position(|s| s.node == n)).unwrap_or(0);
		let start = (at + 1).saturating_sub(fits);
		let name_w = (r.w * 0.46).min(330.);
		for (i, spot) in spots.iter().skip(start).take(fits).enumerate() {
			let row = area(r.x, r.y + i as f32 * GROWTH_ROW_H, r.w, GROWTH_ROW_H - 4.);
			let action = Action::DiscPick(spot.node);
			self.hits.push((row, action));
			if picked == Some(spot.node) {
				c.rect(row, 9., p.sel, 0.);
				c.rect(row, 9., p.ink, 1.2);
			} else if self.hover == Some(action) {
				c.rect(row, 9., p.raised, 0.);
			}
			text(c, row.x + 14., row.y + 4., name_w - 14., 13.5, p.ink, spot_label(d, spot.node), 0.);
			let (kind, ink) = self.growth_kind(d, spot.node, p);
			text(c, row.x + 14., row.y + 25., name_w - 14., 11., ink, i18n::msg(kind), 0.);
			let track = area(row.x + name_w + 10., row.y + 18., (r.w - name_w - 128.).max(30.), 8.);
			c.rect(track, 4., p.bg, 0.);
			let filled = (track.w * (spot.grown as f32 / widest as f32)).max(3.);
			c.rect(area(track.x, track.y, filled, track.h), 4., p.rose, 0.);
			text(
				c,
				row.right() - 108.,
				row.y + 11.,
				96.,
				13.,
				p.ink,
				format!("+{}", size(spot.grown)),
				1.,
			);
		}
		let shown = spots.len().min(fits);
		let y = r.y + shown as f32 * GROWTH_ROW_H + 6.;
		let hidden = spots.len() - shown;
		let right = if hidden > 0 { r.right() - 100. } else { r.right() };
		if hidden > 0 {
			let more = i18n::fmt(Msg::GrowthMoreFmt, &[("n", &hidden.to_string())]);
			text(c, right + 4., y + 5., 88., 11.5, p.dim, more, 1.);
		}
		if !self.records.is_empty() && self.job.is_none() {
			text(c, r.x + 14., y + 5., 92., 11.5, p.dim, i18n::msg(Msg::GrowthCompareWith), 0.);
			let mut x = r.x + 108.;
			let ages: Vec<(usize, i64)> = self.records.iter().map(|rec| rec.scanned_at).enumerate().collect();
			for (i, at) in ages {
				let label = i18n::fmt(Msg::GrowthAgoFmt, &[("age", &age_text(d.t.scanned_at_unix_secs - at))]);
				if x + 92. > right {
					break;
				}
				draw_step_button(
					self,
					c,
					area(x, y, 88., 30.),
					Action::CompareRecord(i),
					&label,
					d.earlier == Some(at),
					p,
				);
				x += 94.;
			}
		}
		if let Some(n) = picked.filter(|_| d.earlier.is_some()) {
			self.draw_disc_card(c, area(r.x, r.bottom() - card_h, r.w, card_h), d, n, offer, p);
		}
	}

	/// What a place that grew is, in the words `② 減らす` uses.
	fn growth_kind(&self, d: &Data, node: Id, p: Palette) -> (Msg, u32) {
		let found = self.suggestions_for(d, node);
		let around = |&i: &usize| d.insights[i].node.is_some_and(|n| d.t.is_ancestor(n, node, true));
		if found.iter().any(around) {
			(Msg::GrowthCanRemake, p.mint)
		} else if !found.is_empty() {
			(Msg::GrowthHasRemake, p.mint)
		} else if is_system(d, node) {
			(Msg::DiscSystem, p.dim)
		} else if d.t.node_name(node).to_ascii_lowercase().ends_with(".vhdx") {
			(Msg::GrowthVhdx, p.dim)
		} else {
			(Msg::GrowthOwn, p.dim)
		}
	}

	/// The explicit folder button selects the folder itself. Space retains the list's narrower scope.
	pub(super) fn disc_basket_button(&self, d: &Data, n: Id) -> Option<(Action, Msg)> {
		if !self.may_check(d, n) || Self::is_recycle_bin_node(d, n) {
			return None;
		}
		if self.is_target_or_branch_checked(n) {
			return Some((Action::ToggleCheck(n), Msg::ListTakeOutBtn));
		}
		if self.has_parts_to_tidy(d, n) {
			if foreign_in_build(&d.t, n).is_empty() && d.removable(n) == d.t.allocated_bytes[n.0 as usize] {
				return Some((Action::StageWhole(n), Msg::CtxAddWhole));
			}
			return Some((Action::ToggleCheck(n), Msg::ListPutPartsBtn));
		}
		Some((Action::ToggleCheck(n), Msg::ListPutInBtn))
	}

	/// What is selected, what can be done about it, and one gold next step.
	/// `offer` is the suggestion that can be chosen without leaving the view.
	fn draw_disc_card(&mut self, c: &mut Canvas<'_>, card: Bounds, d: &Data, n: Id, offer: Option<usize>, p: Palette) {
		let bytes = d.t.allocated_bytes[n.0 as usize];
		let tidy = tidy_bytes(d, &self.disc.model.tidy, n);
		let growing = self.disc.model.spots.is_some();
		c.rect(card, 14., p.panel, 0.);
		c.rect(card, 14., p.edge, 1.);
		let (x, tw) = (card.x + 20., card.w - 40.);
		text(c, x, card.y + 14., tw - 130., 15.5, p.ink, d.name(n), 0.);
		let amount = if growing { signed(d.delta(n)) } else { size(bytes) };
		text(c, card.right() - 150., card.y + 14., 130., 15.5, p.ink, amount, 1.);
		let mut details = tw;
		if self.job.is_none()
			&& let Some((action, label)) = self.disc_basket_button(d, n)
		{
			let r = area(card.right() - 216., card.y + 40., 196., 38.);
			draw_button(self, c, r, action, i18n::msg(label), false, p);
			details -= 208.;
		}
		let path = fit_path_middle(c, &d.path(n), 11.5, details);
		text(c, x, card.y + 38., details, 11.5, p.dim, path, 0.);
		let story = if self.is_node_cleaned(n) {
			i18n::msg(Msg::ItemCleanedBadge).to_owned()
		} else if d.protection.error().is_some() {
			library::tr(
				"保護設定を読めないため変更を停止中",
				"Changes disabled. Cannot read protection settings.",
			)
			.to_owned()
		} else if d.protection.active() && d.protection.blocks(std::path::Path::new(&d.path(n)), true) {
			library::tr(
				"変更禁止の範囲に含まれるか、保護対象を含みます",
				"Read-only scope or contains protected items",
			)
			.to_owned()
		} else if d.protection.active() && d.protection.blocks(std::path::Path::new(&d.path(n)), false) {
			library::tr("保護設定 · 移動のみ許可", "Protected · moves only").to_owned()
		} else if growing {
			match d.before[n.0 as usize] {
				0 if !d.dir(n)
					&& bytes > 0
					&& d.vanished
						.iter()
						.take(1024)
						.any(|(_, name, was)| *was == d.now(n) && name == d.name(n)) =>
				{
					library::tr(
						"同名・同容量の消失項目あり。移動の可能性",
						"Same name and size disappeared elsewhere. Possible move.",
					)
					.to_owned()
				}
				0 => i18n::fmt(Msg::GrowthNewFmt, &[("now", &size(d.now(n)))]),
				before => i18n::fmt(Msg::GrowthWasFmt, &[("before", &size(before)), ("now", &size(d.now(n)))]),
			}
		} else if let Some(owner) = d.t.owner_of(n) {
			owner.label(i18n::is_ja()).to_owned()
		} else if d.t.flags[n.0 as usize].covers_managed_data() {
			library::tr(
				"保護対象を含みます。中を開いて個別に確認してください",
				"Contains protected items. Open to review individual files.",
			)
			.to_owned()
		} else if tidy > 0 {
			i18n::fmt(Msg::DiscTidyFmt, &[("size", &size(tidy)), ("pct", &share(tidy, bytes))])
		} else if is_system(d, n) {
			i18n::msg(Msg::DiscSystem).to_owned()
		} else if d.removable(n) == 0 {
			i18n::msg(Msg::TempInUse).to_owned()
		} else {
			i18n::msg(Msg::DiscNoTidy).to_owned()
		};
		text(
			c,
			x,
			card.y + 62.,
			details,
			12.5,
			if tidy > 0 && !growing { p.mint } else { p.dim },
			story,
			0.,
		);
		if let Some(index) = offer {
			self.draw_growth_offer(c, area(x, card.y + 92., tw, card.h - 150.), d, index, p);
		}
		if self.job.is_some() {
			return;
		}
		let y = card.bottom() - 52.;
		let can_open = d.dir(n) && !d.hidden[n.0 as usize] && d.t.children_of(n).next().is_some();
		let review = offer.is_none() && !self.suggestions_for(d, n).is_empty();
		let mut at = x;
		// Making room comes first; its card then holds the only gold step.
		let calm = self.needs_room(d);
		if let Some(index) = offer {
			at += self.draw_growth_step(c, area(at, y, (tw * 0.40).clamp(180., 220.), 38.), d, index, !calm, p);
		}
		if review {
			let bw = if can_open {
				(tw - 336.).clamp(166., 236.)
			} else {
				(tw * 0.46).clamp(190., 236.)
			};
			let r = area(at, y, bw, 38.);
			if calm {
				draw_button(self, c, r, Action::DiscReview(n), i18n::msg(Msg::DiscReviewBtn), false, p);
			} else {
				draw_mint_cta(self, c, r, Action::DiscReview(n), i18n::msg(Msg::DiscReviewBtn), p);
			}
			at += bw + 10.;
		}
		if can_open {
			let area_open = area(at, y, 98., 38.);
			if review || offer.is_some() || calm {
				draw_button(self, c, area_open, Action::DiscOpen(n), i18n::msg(Msg::DiscOpenBtn), false, p);
			} else {
				draw_mint_cta(self, c, area_open, Action::DiscOpen(n), i18n::msg(Msg::DiscOpenBtn), p);
			}
			at += 108.;
		}
		if can_open && card.right() - 20. - at >= 218. {
			draw_quiet_button(
				self,
				c,
				area(at, y + 3., 126., 32.),
				Action::List(Listing::FilesIn(n)),
				i18n::msg(Msg::ListFiles),
				false,
				p,
			);
			at += 136.;
		}
		draw_quiet_button(
			self,
			c,
			area(at, y + 3., 82., 32.),
			Action::DiscList(n),
			i18n::msg(Msg::DiscListBtn),
			false,
			p,
		);
	}
}

fn disc_arcs(d: &Data, disc: &Disc, paint: &Paint, radius: f32) -> (Vec<Arc2>, Option<Arc2>) {
	let mut arcs = vec![Arc2 {
		r0: -1.,
		r1: radius * (HOLE - 0.03),
		from: -1.,
		to: TAU + 1.,
		color: paint.hole,
		alpha: 0.55,
		rim: None,
	}];
	let mut free = None;
	let growing = disc.model.spots.is_some();
	for (i, s) in disc.model.slices.iter().enumerate() {
		let base = if s.part != Part::Free && disc.model.is_quiet(s) {
			paint.system
		} else {
			slice_color(d, paint, i, s.part)
		};
		if s.part == Part::Free {
			free = Some(Arc2 {
				r0: radius * HOLE,
				r1: radius * FREE_END,
				from: s.from,
				to: s.to,
				color: paint.gold[0],
				alpha: 1.,
				rim: Some(paint.gold[1]),
			});
			continue;
		}
		let mut arc = |r0: f32, r1: f32, from: f32, to: f32, color: u32, alpha: f32| {
			arcs.push(Arc2 {
				r0: radius * r0,
				r1: radius * r1,
				from,
				to,
				color,
				alpha,
				rim: None,
			});
		};
		arc(HOLE, INNER_END, s.from, s.to, base, 1.);
		for leaf in &s.leaves {
			arc(OUTER_START, OUTER_END, leaf.from, leaf.to, base, 0.50);
			let (rim, color) = if growing {
				let share = leaf.grown as f32 / disc.model.most_grown.max(1) as f32;
				(
					if disc.model.spotted.contains(&leaf.node) {
						share.max(0.03)
					} else {
						0.
					},
					paint.grown,
				)
			} else {
				(leaf.tidy_share, paint.mint)
			};
			if rim > 0.02 {
				let depth = (1. - RIM_START) * rim.clamp(0.14, 1.);
				arc(RIM_START, RIM_START + depth, leaf.from, leaf.to, color, 0.95);
			}
		}
	}
	(arcs, free)
}

fn draw_disc_labels(c: &mut Canvas<'_>, d: &Data, disc: &Disc, paint: &Paint) {
	let Place { cx, cy, radius } = disc.place;
	// A label is drawn only when all of its corners lie inside its own part, so neighbors never collide.
	let fits = |(x, y): (f32, f32), w: f32, h: f32, from: f32, to: f32, r0: f32, r1: f32| {
		[(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].iter().all(|&(kx, ky)| {
			let (dx, dy) = (x + kx * w - cx, y + ky * h - cy);
			let r = dx.hypot(dy) / radius;
			(r0..=r1).contains(&r) && (from..=to).contains(&angle(dx, dy))
		})
	};
	let spot = |from: f32, to: f32, r0: f32, r1: f32| {
		let middle = f32::midpoint(from, to);
		let r = radius * f32::midpoint(r0, r1);
		(cx + middle.sin() * r, cy - middle.cos() * r)
	};
	let measured = |c: &mut Canvas<'_>, s: &str, pt: f32| {
		c.prepare(s, pt, pt + 8., Mode::Natural)
			.ok()
			.and_then(|r| Some(r.plan().lines().next()?.width()))
			.unwrap_or(f32::MAX)
	};
	for (i, s) in disc.model.slices.iter().enumerate() {
		let Part::Node(n) = s.part else {
			continue;
		};
		let muted = disc.model.is_quiet(s);
		let ink = ink_on(if muted { paint.system } else { slice_color(d, paint, i, s.part) });
		let middle = spot(s.from, s.to, HOLE, INNER_END);
		let name = d.name(n);
		let name_w = measured(c, name, 13.);
		if fits(middle, name_w.max(64.), 36., s.from, s.to, HOLE, INNER_END) {
			let (x, y) = middle;
			text(c, x - name_w / 2. - 2., y - 21., name_w + 4., 13., ink, name, 0.5);
			text(c, x - 60., y - 2., 120., 11.5, ink, size(s.bytes), 0.5);
		}
		for leaf in &s.leaves {
			let middle = spot(leaf.from, leaf.to, OUTER_START, OUTER_END);
			let name = d.name(leaf.node);
			let name_w = measured(c, name, 11.);
			if fits(middle, name_w, 14., leaf.from, leaf.to, OUTER_START, OUTER_END) {
				let (x, y) = middle;
				text(c, x - name_w / 2. - 2., y - 10., name_w + 4., 11., paint.ink, name, 0.5);
			}
		}
	}
}

impl State {
	pub(super) fn ring_hit(&self, x: f32, y: f32) -> Option<Action> {
		let (cx, cy, r) = self.atlas.ring?;
		let radius = (x - cx).hypot(y - cy);
		if radius < r * 0.42 || radius > r {
			return None;
		}
		let total = self.atlas.items.iter().map(|t| t.weight as f64).sum::<f64>();
		let mut rest = f64::from(angle(x - cx, y - cy) / std::f32::consts::TAU) * total;
		for tile in &self.atlas.items {
			rest -= tile.weight as f64;
			if rest < 0. {
				return tile.id.map(Action::Row);
			}
		}
		None
	}
	pub(super) fn draw_result_ring(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, p: Palette) {
		let radius = (r.w.min(r.h - 42.) * 0.48).max(1.);
		let cx = r.x + r.w * 0.5;
		let cy = r.y + (r.h - 42.) * 0.5;
		self.atlas.ring = Some((cx, cy, radius));
		let scale = c.scale();
		let side = (radius * 2. * scale).ceil() as usize + 4;
		let key = (side, self.effective_theme(), self.selected, self.hover);
		let total = self.atlas.items.iter().map(|t| t.weight as f64).sum::<f64>();
		if self.atlas.ring_key != Some(key) {
			let mut sum = 0.;
			let mut from = 0.;
			let arcs = self
				.atlas
				.items
				.iter()
				.enumerate()
				.map(|(i, t)| {
					sum += t.weight as f64;
					let to = (sum / total) as f32 * std::f32::consts::TAU;
					let hot = t.id.is_some_and(|n| self.selected == Some(n) || self.hover == Some(Action::Row(n)));
					let color = if hot {
						p.accent
					} else if t.id.is_none() {
						p.dim
					} else {
						[p.mint, p.blue, p.rose][i % 3]
					};
					let arc = Arc2 {
						from,
						to,
						r0: radius * scale * 0.42,
						r1: radius * scale,
						color,
						alpha: if hot { 1. } else { 0.8 },
						rim: None,
					};
					from = to;
					arc
				})
				.collect::<Vec<_>>();
			self.atlas.layer = rasterize(side, radius * scale, &arcs, None, scale, Finish::new(1, p));
			self.atlas.ring_key = Some(key);
		}
		blend_layer(
			c,
			&self.atlas.layer,
			side,
			(cx * scale - side as f32 / 2.).round() as isize,
			(cy * scale - side as f32 / 2.).round() as isize,
		);
		text(c, cx - radius * 0.42, cy - 10., radius * 0.84, 13., p.ink, size(total as u64), 0.5);
		if let Some(Action::Row(n)) = self.hover {
			text(
				c,
				r.x,
				r.bottom() - 32.,
				r.w,
				12.,
				p.ink,
				format!("{}  {}", size(d.t.allocated_bytes[n.0 as usize]), d.name(n)),
				0.5,
			);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use unstorage_core::ColdDataPolicy;

	const GIB: u64 = 1 << 30;

	fn sample() -> (Arc<Data>, [Id; 5]) {
		let now = 1_800_000_000;
		let mut t = ArenaTree::with_capacity(32);
		t.root_path = "C:/".into();
		t.scanned_at_unix_secs = now;
		t.volume_total_bytes = 200 * GIB;
		t.volume_free_bytes = 40 * GIB;
		let root = t.add_node(Id::NONE, "C:/", 0, 0, now, Flags::IS_DIR);
		let users = t.add_node(root, "Users", 0, 0, now, Flags::IS_DIR);
		let home = t.add_node(users, "dev", 0, 0, now, Flags::IS_DIR);
		let work = t.add_node(home, "work", 0, 0, now, Flags::IS_DIR);
		let modules = t.add_node(work, "__pycache__", 0, 0, now, Flags::IS_DIR);
		t.add_node(work, "package.json", 100, 4096, now, Flags::default());
		t.add_node(modules, "x.bin", 30 * GIB, 30 * GIB, now, Flags::default());
		t.add_node(work, "video.mp4", 50 * GIB, 50 * GIB, now, Flags::default());
		let music = t.add_node(home, "music", 0, 0, now, Flags::IS_DIR);
		t.add_node(music, "a.wav", 40 * GIB, 40 * GIB, now, Flags::default());
		let win = t.add_node(root, "Windows", 0, 0, now, Flags::IS_DIR);
		t.add_node(win, "w.bin", 30 * GIB, 30 * GIB, now, Flags::default());
		t.add_node(root, "tiny.txt", 100, 4096, now, Flags::default());
		t.rollup_subtree_sizes();
		t.refine_semantic_categories(now, ColdDataPolicy::default());
		let d = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());
		(d, [users, work, modules, music, win])
	}

	fn at(disc: &Disc, turn: f32, r: f32) -> Option<Action> {
		let a = turn * TAU;
		disc.hit(
			disc.place.cx + a.sin() * r * disc.place.radius,
			disc.place.cy - a.cos() * r * disc.place.radius,
		)
	}

	#[test]
	fn drive_view_accounts_for_every_byte_and_skips_single_folder_levels() {
		let (d, [users, work, modules, music, win]) = sample();
		let m = Model::new(&d, Id(0), 160 * GIB, 40 * GIB);
		assert_eq!(m.nodes().collect::<Vec<_>>(), [work, music, win]);
		assert!(m.slice_of(users).is_none());
		assert_eq!(m.slices.iter().map(|s| s.bytes).sum::<u64>(), 200 * GIB);
		assert!((m.slices.last().unwrap().to - TAU).abs() < 1e-3);
		assert!((m.slices[0].to - TAU / 5.).abs() < 1e-4 && m.slices[0].part == Part::Free);
		assert_eq!(m.slice_of(work).unwrap().tidy, 30 * GIB);
		assert_eq!(m.slice_of(music).unwrap().tidy, 0);
		let leaf = m.slice_of(modules).unwrap().leaves.iter().find(|l| l.node == modules).unwrap();
		assert!((leaf.tidy_share - 1.).abs() < 1e-6);
	}

	#[test]
	fn scanned_folder_is_shown_without_the_rest_of_its_drive() {
		assert!(["C:\\", "C:/", "D:", "/"].iter().all(|p| is_volume_root(p)));
		assert!(!["C:\\work", "/home", ""].iter().any(|p| is_volume_root(p)));
		let (d, [_, work, ..]) = sample();
		let mut t = (*d.t).clone();
		t.root_path = "C:/data".into();
		let d = Data::new(Arc::new(t), None, &Meter::default()).unwrap();
		// 150 GiB scanned on a drive with 1000 GiB in use.
		let m = Model::new(&d, Id(0), 1000 * GIB, 40 * GIB);
		assert_eq!(m.total, d.t.allocated_bytes[0]);
		assert_eq!(m.slices[0].part, Part::Node(work));
	}

	#[test]
	fn pointer_finds_the_part_it_is_over() {
		let (d, [_, work, modules, music, _]) = sample();
		let mut disc = Disc {
			place: Place {
				cx: 300.,
				cy: 300.,
				radius: 250.,
			},
			..Disc::default()
		};
		disc.refresh_model(&d, 160 * GIB, 40 * GIB);
		assert_eq!(disc.picked, Some(work));
		// Free wedge 0..0.2, work 0.2..0.6 (video first, then node_modules), music 0.6..0.8.
		assert_eq!(at(&disc, 0.1, 0.6), None);
		assert_eq!(at(&disc, 0.3, 0.5), Some(Action::DiscPick(work)));
		assert_eq!(at(&disc, 0.55, 0.8), Some(Action::DiscPick(modules)));
		assert_eq!(at(&disc, 0.7, 0.5), Some(Action::DiscPick(music)));
		assert_eq!(at(&disc, 0.3, 0.1), None);
		assert_eq!(at(&disc, 0.3, 1.2), None);

		disc.open(work);
		disc.refresh_model(&d, 160 * GIB, 40 * GIB);
		assert_eq!(disc.model.total, d.t.allocated_bytes[work.0 as usize]);
		assert_eq!(at(&disc, 0.3, 0.1), Some(Action::DiscUp));
		assert!(disc.up(&d));
		assert_eq!((disc.root(), disc.picked), (Id(0), Some(work)));
		assert!(!disc.up(&d));
	}

	#[test]
	fn keys_walk_the_list_and_stop_at_its_ends() {
		let (d, [_, work, modules, music, win]) = sample();
		let mut disc = Disc::default();
		disc.refresh_model(&d, 160 * GIB, 40 * GIB);
		disc.step(-1);
		assert_eq!(disc.picked, Some(work));
		disc.pick(modules);
		disc.step(1);
		assert_eq!(disc.picked, Some(music));
		disc.step(9);
		assert_eq!(disc.picked, Some(win));
	}

	#[test]
	fn growth_view_lists_places_and_dims_the_rest() {
		let (d, [_, work, modules, music, _]) = sample();
		let mut old = (*d.t).clone();
		old.scanned_at_unix_secs -= 86_400;
		// The file inside `node_modules` was 20 GiB smaller.
		let mut at = old.children_of(modules).next().unwrap();
		while at.is_some() {
			old.allocated_bytes[at.0 as usize] -= 20 * GIB;
			at = old.parent[at.0 as usize];
		}
		let d = Arc::new(d.with_earlier(&old, &Meter::default()).unwrap());
		let mut disc = Disc::default();
		disc.show_growth(true);
		disc.refresh_model(&d, 160 * GIB, 40 * GIB);
		assert_eq!(disc.model.listed(), [modules]);
		assert_eq!((disc.picked, disc.mark), (Some(modules), Some(modules)));
		assert!(!disc.model.is_quiet(disc.model.slice_of(work).unwrap()));
		assert!(disc.model.is_quiet(disc.model.slice_of(music).unwrap()));
		disc.show_growth(false);
		disc.refresh_model(&d, 160 * GIB, 40 * GIB);
		assert_eq!(disc.picked, Some(work));
	}

	#[test]
	fn disc_history_restores_selection_and_drops_abandoned_future() {
		let mut d = Disc::default();
		d.pick(Id(3));
		d.navigate(Id(3));
		d.pick(Id(4));
		d.navigate(Id(4));
		assert!(d.travel(false));
		assert_eq!((d.root(), d.picked()), (Id(3), Some(Id(4))));
		assert!(d.travel(true));
		assert_eq!(d.root(), Id(4));
		assert!(d.travel(false));
		d.navigate(Id(5));
		assert!(!d.travel(true));
	}
	#[test]
	fn counts_are_grouped_by_thousands() {
		assert_eq!([0, 999, 1000, 5_310_578].map(grouped), ["0", "999", "1,000", "5,310,578"]);
	}

	#[test]
	fn finishes_distinguish_the_rim_without_changing_the_data_mask() {
		for theme in [Theme::AnnularEclipse, Theme::LunarEclipse, Theme::MidnightSun] {
			let p = Palette::for_theme(theme);
			let arc = Arc2 {
				r0: 40.,
				r1: 69.,
				from: 0.,
				to: TAU / 4.,
				color: p.blue,
				alpha: 1.,
				rim: None,
			};
			let [flat, dial, glass] =
				[1, 2, 3].map(|tier| rasterize(220, 100., std::slice::from_ref(&arc), None, 1., Finish::new(tier, p)));
			let mut marks = [0_usize; 3];
			for (slot, layer) in [&flat, &dial, &glass].into_iter().enumerate() {
				for (i, px) in layer.iter().enumerate() {
					let r = (i as f32 % 220. - 109.5).hypot((i / 220) as f32 - 109.5);
					if r > 100. && px[3] > 128 {
						marks[slot] += 1;
					}
					if (41. ..68.).contains(&r) && matches!(flat[i][3], 0 | 255) {
						assert_eq!(px[3] > 128, flat[i][3] > 128);
					}
				}
			}
			assert_eq!(marks[0], 0);
			assert!(marks[1] > 100 && marks[2] > 2 * marks[1]);
		}
	}

	#[test]
	fn raster_is_smooth_and_stays_inside_the_disc() {
		let arc = Arc2 {
			r0: 20.,
			r1: 40.,
			from: 0.,
			to: TAU / 4.,
			color: 0x00ff_ffff,
			alpha: 1.,
			rim: None,
		};
		let layer = rasterize(
			100,
			45.,
			&[arc],
			None,
			1.,
			Finish::new(1, Palette::for_theme(Theme::AnnularEclipse)),
		);
		let alpha = |x: usize, y: usize| layer[y * 100 + x][3];
		assert_eq!(alpha(71, 29), 255);
		assert_eq!((alpha(29, 29), alpha(50, 50), alpha(99, 0)), (0, 0, 0));
		assert!(layer.iter().any(|p| (1..255).contains(&p[3])));
	}
}
