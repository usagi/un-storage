//! Compare bounded alternatives without editing the user's Basket until they accept one.
use super::draw::{Palette, draw_button, fit_path_middle, text};
use super::library::tr;
use super::*;
use unstorage_core::relief::relief_options;
use unstorage_scan::query_volume_identity;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
	Open,
	Select(usize),
	Apply,
	Ignore(Id),
	Omit(Id),
	Destination,
	NextReturn,
}

#[derive(Default)]
pub(super) struct Review {
	options: Option<Options>,
	selected: usize,
	first: usize,
	page: usize,
	returned_index: usize,
}
impl Review {
	pub(super) fn scroll(&mut self, by: isize) {
		let count = self.options.as_ref().map_or(0, |o| o.plans[self.selected].items.len());
		self.first = self.first.saturating_add_signed(by).min(count.saturating_sub(self.page));
	}
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Impact {
	Build,
	Cache,
	Fetch,
	Archive,
}
impl Impact {
	fn label(self) -> &'static str {
		match self {
			Self::Build => tr("再ビルド", "Rebuild"),
			Self::Cache => tr("再生成", "Regenerate"),
			Self::Fetch => tr("再取得の可能性", "May download"),
			Self::Archive => tr("別ドライブへ移動", "Move to archive"),
		}
	}
}
#[derive(Clone, Copy)]
struct Pick {
	id: Id,
	bytes: u64,
	demand: u64,
	impact: Impact,
}
#[derive(Default)]
struct Plan {
	items: Vec<Pick>,
	gain: u64,
	demand: u64,
}
impl Plan {
	fn choose(tree: &ArenaTree, items: impl Iterator<Item = Pick>, need: u64, room: u64) -> Self {
		let mut plan = Self::default();
		let mut selected = HashSet::new();
		let mut parents = HashSet::new();
		for item in items {
			if plan.gain >= need {
				break;
			}
			if item.bytes == 0
				|| item.demand > room.saturating_sub(plan.demand)
				|| parents.contains(&item.id)
				|| selected.contains(&item.id)
				|| unstorage_core::basket::has_selected_parent(tree, &selected, item.id)
			{
				continue;
			}
			selected.insert(item.id);
			let mut parent = tree.parent[item.id.0 as usize];
			while parent.is_some() {
				parents.insert(parent);
				parent = tree.parent[parent.0 as usize];
			}
			plan.gain = plan.gain.saturating_add(item.bytes);
			plan.demand = plan.demand.saturating_add(item.demand);
			plan.items.push(item);
		}
		plan
	}
}
pub(super) struct Options {
	data: Arc<Data>,
	goal: u64,
	free: u64,
	base: (u64, u64),
	direct: bool,
	plans: [Plan; 3],
	original: CleanupBasket,
	dest: Option<PathBuf>,
	room: Option<u64>,
	reserved: u64,
	returned: Vec<(Id, u64)>,
	excluded: usize,
}
fn overlaps(t: &ArenaTree, id: Id, others: &HashSet<Id>) -> bool {
	others.iter().any(|&n| t.is_ancestor(id, n, true) || t.is_ancestor(n, id, true))
}
fn is_personal_file(d: &Data, n: Id) -> bool {
	let idx = n.0 as usize;
	let old = d.t.mtime_unix_secs[idx];
	if old <= 0
		|| d.t.scanned_at_unix_secs.saturating_sub(old) < 90 * 86400
		|| d.t.allocated_bytes[idx] < (1 << 20)
		|| d.dir(n)
		|| d.hidden[idx]
		|| d.removable(n) != d.t.allocated_bytes[idx]
	{
		return false;
	}
	let flags = d.t.flags[idx];
	if [
		Flags::IS_CLOUD_PLACEHOLDER,
		Flags::IS_SYMLINK_OR_JUNCTION,
		Flags::IS_HARDLINK_DEDUPED,
		Flags::ACCESS_DENIED,
	]
	.iter()
	.any(|&f| flags.contains(f))
	{
		return false;
	}
	let Some(ext) = Path::new(d.name(n)).extension().and_then(|s| s.to_str()) else {
		return false;
	};
	if !matches!(
		ext.to_ascii_lowercase().as_str(),
		"mp4"
			| "mov"
			| "mkv"
			| "avi"
			| "webm"
			| "zip"
			| "7z"
			| "rar"
			| "iso"
			| "jpg"
			| "jpeg"
			| "png"
			| "webp"
			| "heic"
			| "raw"
			| "wav"
			| "flac"
			| "pdf"
	) {
		return false;
	}
	let path = PathBuf::from(d.path(n));
	path.parent().and_then(Path::file_name).and_then(|s| s.to_str()).is_some_and(|s| {
		matches!(
			s.to_ascii_lowercase().as_str(),
			"downloads"
				| "videos"
				| "pictures"
				| "documents"
				| "desktop"
				| "music"
				| "ダウンロード"
				| "ビデオ"
				| "ピクチャ"
				| "デスクトップ"
				| "ドキュメント"
				| "ミュージック"
		)
	})
}
pub(super) fn returned_paths(d: &Data, logs: &[ExecutionLogEntry]) -> Vec<(Id, u64)> {
	let mut seen = HashSet::new();
	let mut rows = vec![];
	for log in logs {
		if !same_root(&log.root_path, &d.t.root_path) || log.timestamp_unix >= d.t.scanned_at_unix_secs || log.ok_count == 0 {
			continue;
		}
		for path in &log.cleared_paths {
			if !seen.insert(path) {
				continue;
			}
			if let Some(n) = d.t.resolve_subpath(path)
				&& n != Id(0)
				&& d.now(n) > 0
				&& d.path(n) == *path
			{
				rows.push((n, d.now(n)));
			}
		}
	}
	rows.sort_unstable_by_key(|&(id, b)| (std::cmp::Reverse(b), id.0));
	rows
}
pub(super) fn archive_label(path: &str, room: Option<u64>, demand: u64) -> String {
	let budget = room.map_or_else(
		|| tr("空き不明", "Space unknown").into(),
		|r| {
			if r < demand {
				format!("{} {}", tr("不足", "Short"), size(demand - r))
			} else {
				format!("{} {}", tr("退避後の空き目安", "Estimated space left"), size(r - demand))
			}
		},
	);
	format!("{budget}   ·   {path}")
}
impl Options {
	fn gains(&self, index: usize) -> (u64, u64) {
		let mut gains = self.base;
		let gain = self.plans[index].gain;
		if index == 2 || self.direct {
			gains.0 = gains.0.saturating_add(gain);
		} else {
			gains.1 = gains.1.saturating_add(gain);
		}
		gains
	}
}
impl State {
	pub(super) fn request_options(&mut self, bus: &EventLoopProxy<Answer>) {
		let (Some(data), Some(goal)) = (self.data.clone(), self.free_goal) else {
			return;
		};
		if self.job.is_some() || self.refresh.is_some() || self.fresh.is_some() {
			self.notice = i18n::msg(Msg::RefreshBusyWait).into();
			return;
		}
		self.files.load();
		if let Some(error) = &self.files.exclusion_error {
			self.notice.clone_from(error);
			return;
		}
		let excluded = self.files.ignored.clone();
		let mut blocked = self.cleaned_nodes.clone();
		blocked.extend(self.basket.mcp_proposals().iter().map(|i| i.node));
		blocked.extend(self.last_exec_errors.keys().copied());
		blocked.extend(self.basket.items().iter().map(|i| i.node));
		let direct = self.deletes_directly();
		let dest = self.archive_dest.clone();
		let basket = self.basket.clone();
		let logs = self.history_logs.clone();
		self.start(bus, tr("整理案を比較", "Compare plans").into(), move |m| {
			let d = &data;
			let t = &d.t;
			let source = Path::new(&t.root_path);
			let free = Self::probe_host_volume(&t.root_path)
				.ok_or_else(|| tr("空きを確認できません", "Free space unavailable").to_owned())?
				.1;
			let validated = preflight_live_basket(t, &basket);
			let base = recovery::Estimate::executable(&validated).gains(direct);
			let reserved = validated
				.items
				.iter()
				.filter(|it| matches!(it.action, PlannedAction::MoveToArchive { .. }))
				.fold(0u64, |v, it| {
					v.saturating_add(t.logical_bytes[it.node.0 as usize].max(it.projected_bytes))
				});
			let room = dest.as_deref().and_then(|p| {
				if query_volume_identity(p)?.eq_ignore_ascii_case(&query_volume_identity(source)?) {
					return None;
				}
				query_volume_space(p).map(|(_, r)| r)
			});
			let returned = returned_paths(d, &logs);
			blocked.extend(returned.iter().map(|&(n, _)| n));
			let skip = |id: Id| {
				let path = PathBuf::from(d.path(id));
				id == Id(0)
					|| d.hidden[id.0 as usize]
					|| overlaps(t, id, &blocked)
					|| library::overlaps_exclusion(&path, &excluded)
					|| State::is_protected_ui_container(d, id)
					|| t.is_virtual_guest_node(id)
					|| unstorage_core::basket::check_whole(t, id).is_err()
			};
			let mut local = vec![];
			let mut fetch = vec![];
			for tier in relief_options(t, &d.insights, skip) {
				for id in tier.nodes {
					m.check()?;
					if !unstorage_core::foreign_in_selection(t, id).is_empty() {
						continue;
					}
					let impact = match t.evidence[id.0 as usize] {
						ClassificationEvidence::PythonToolCache | ClassificationEvidence::VrchatDownloadCache => Impact::Fetch,
						ClassificationEvidence::GpuOrAppDerivedCache | ClassificationEvidence::UnrealEngineCache => Impact::Cache,
						_ => Impact::Build,
					};
					let pick = Pick {
						id,
						bytes: d.removable(id),
						demand: 0,
						impact,
					};
					if impact == Impact::Fetch {
						fetch.push(pick);
					} else {
						local.push(pick);
					}
				}
			}
			let mut archive = vec![];
			let need = goal.saturating_sub(free.saturating_add(base.0));
			if need > 0 && room.is_some() {
				m.phase(3, t.len());
				for (i, &logical) in t.logical_bytes.iter().enumerate().skip(1) {
					if i % 4096 == 0 {
						m.check()?;
						m.done.store(i, Relaxed);
					}
					let id = Id(i as u32);
					if is_personal_file(d, id)
						&& !skip(id)
						&& !d
							.path(id)
							.split(['/', '\\'])
							.any(|p| matches!(p, "target" | "node_modules" | ".git" | ".venv"))
					{
						archive.push(Pick {
							id,
							bytes: d.removable(id),
							demand: logical.max(d.removable(id)),
							impact: Impact::Archive,
						});
					}
				}
				archive.sort_unstable_by_key(|p| (std::cmp::Reverse(p.bytes), p.id.0));
			}
			let later_need = need.saturating_sub(base.1);
			let plans = [
				Plan::choose(t, local.iter().copied(), later_need, 0),
				Plan::choose(t, local.into_iter().chain(fetch), later_need, 0),
				Plan::choose(t, archive.into_iter(), need, room.unwrap_or_default().saturating_sub(reserved)),
			];

			Ok(Output::Plans(Box::new(Options {
				data,
				goal,
				free,
				base,
				direct,
				plans,
				dest,
				room,
				reserved,
				returned,
				original: basket,
				excluded: excluded.len(),
			})))
		});
	}
	pub(super) fn accept_options(&mut self, options: Options, cancelled: bool) {
		self.phase = AppPhase::Ready;
		if cancelled || !self.data.as_ref().is_some_and(|d| Arc::ptr_eq(d, &options.data)) {
			return;
		}
		self.live_free_bytes_override = Some(options.free);
		self.cached_plan = None;
		self.planner = Review {
			options: Some(options),
			..Review::default()
		};
		self.modal = ModalKind::SpacePlan;
	}
	pub(super) fn space_command(&mut self, cmd: Command, bus: &EventLoopProxy<Answer>) {
		match cmd {
			Command::NextReturn => {
				if let Some(o) = self.planner.options.as_ref() {
					self.planner.returned_index = (self.planner.returned_index + 1) % o.returned.len().max(1);
				}
			}
			Command::Open => self.request_options(bus),
			Command::Destination => {
				self.planner = Review::default();
				self.modal = ModalKind::None;
				self.act(Action::EditArchiveDest, bus);
			}
			Command::Select(i) => {
				self.planner.selected = i;
				self.planner.first = 0;
			}
			Command::Ignore(n) => {
				let Some(d) = self.data.as_ref() else { return };
				self.toggle_exclusion(PathBuf::from(d.path(n)));
			}
			Command::Omit(id) => {
				if let Some(o) = self.planner.options.as_mut() {
					for plan in &mut o.plans {
						if let Some(i) = plan.items.iter().position(|p| p.id == id) {
							let p = plan.items.remove(i);
							plan.gain = plan.gain.saturating_sub(p.bytes);
							plan.demand = plan.demand.saturating_sub(p.demand);
						}
					}
					self.planner.scroll(0);
				}
			}
			Command::Apply => {
				if let Err(e) = self.apply_plan() {
					self.notice = e;
				}
				self.modal = ModalKind::None;
				self.planner = Review::default();
			}
		}
	}
	fn apply_plan(&mut self) -> Result<(), String> {
		let stale = || {
			tr(
				"条件が変わりました。整理案を作り直してください。",
				"Conditions changed. Compare plans again.",
			)
			.to_string()
		};
		let o = self.planner.options.as_ref().ok_or_else(stale)?;
		let d = self.data.as_ref().ok_or_else(stale)?;
		if !Arc::ptr_eq(d, &o.data)
			|| self.free_goal != Some(o.goal)
			|| self.deletes_directly() != o.direct
			|| self.archive_dest != o.dest
			|| self.basket.items() != o.original.items()
			|| self.basket.mcp_proposals() != o.original.mcp_proposals()
			|| self.refresh.is_some()
			|| self.fresh.is_some()
		{
			return Err(stale());
		}
		let mut draft = self.basket.clone();
		let plan = &o.plans[self.planner.selected];
		for pick in &plan.items {
			let node = pick.id;
			let caps = self.capabilities(d, node);
			if caps.is_staged || caps.is_partial || self.files.excluded_path(&d.path(node)) {
				return Err(stale());
			}
			let action = if pick.impact == Impact::Archive && caps.can_stage_archive {
				PlannedAction::MoveToArchive {
					destination_root: o.dest.as_ref().ok_or_else(stale)?.display().to_string(),
				}
			} else if pick.impact != Impact::Archive && caps.can_stage_delete {
				PlannedAction::MoveToTrash
			} else {
				return Err(stale());
			};
			draft.stage(
				&d.t,
				StagedCandidate {
					node,
					action,
					reclaimable_bytes: pick.bytes,
					reason: pick.impact.label().into(),
					proposed_by_mcp: false,
				},
			)?;
		}
		self.basket = draft;
		self.refresh_basket_visuals();
		self.basket_offset = 0;
		self.notice = tr(
			"予定に追加しました。実行前に一覧と方法を確認してください。",
			"Added to Basket. Review the list and method before running.",
		)
		.into();
		Ok(())
	}
}

pub(super) fn outcome(goal: u64, free: u64, predicted: u64, rep: &ExecutionReportData) -> String {
	let estimate = format!("{} +{}", tr("見込み", "Expected"), size(predicted));
	if free >= goal {
		return format!("{estimate}   ·   {}  {}", tr("目標達成", "Goal reached"), size(goal));
	}
	let reason = if rep.failed_count > 0 {
		tr("未処理の項目あり", "Some items remain")
	} else if rep.held_bytes > 0 {
		tr("預かり中は空きが増えません", "Held items still occupy space")
	} else {
		tr("追加の整理が必要です", "More space needed")
	};
	format!("{estimate}  ·  {} {}  ·  {reason}", tr("目標まで", "Short by"), size(goal - free))
}

#[cfg(test)]
mod tests;
mod view;
