use super::super::capabilities::evaluate_node_capabilities;
use super::super::i18n::{self, Msg};
use super::super::persistence::{
	AppSettings, ExecutedItemLog, ExecutionLogEntry, RunLog, append_execution_log_to, load_execution_logs_from, load_settings_from,
	recover_interrupted_runs, save_settings_to, write_run_detail_log_to,
};
use super::*;
use unstorage_core::ColdDataPolicy;

#[test]
fn packages_are_downloads_not_automatic_rebuilds() {
	let mut t = ArenaTree::with_capacity(5);
	t.root_path = "D:/workspace".into();
	let root = t.add_node(Id::NONE, "workspace", 0, 0, 1, Flags::IS_DIR);
	t.add_node(root, "package.json", 1, 1, 1, Flags::default());
	let deps = t.add_node(root, "node_modules", 0, 0, 1, Flags::IS_DIR);
	t.add_node(deps, "x.bin", 1 << 30, 1 << 30, 1, Flags::default());
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(10, ColdDataPolicy::default());
	let d = Data::new(Arc::new(t), None, &Meter::default()).unwrap();
	let ins = d.insights.iter().find(|i| i.node == Some(deps)).unwrap();
	assert_eq!(ins.guidance(&d.t), unstorage_core::Guidance::Download);
	assert!(!disc::tidy_nodes(&d).contains(&deps));
}
#[test]
fn game_media_review_does_not_offer_trash() {
	let mut t = ArenaTree::with_capacity(5);
	t.root_path = "C:/workspace".into();
	let root = t.add_node(Id::NONE, "workspace", 0, 0, 1, Flags::IS_DIR);
	let docs = t.add_node(root, "Documents", 0, 0, 1, Flags::IS_DIR);
	let media = t.add_node(docs, "Screenshots", 0, 0, 1, Flags::IS_DIR);
	t.add_node(media, "photo.png", 128 << 20, 128 << 20, 1, Flags::default());
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(10, ColdDataPolicy::default());
	let d = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));
	let ins = d.insights.iter().find(|i| i.rule_id == "documents.game_media").unwrap();
	assert!(!s.insight_can_be_checked(&d, ins));
	assert!(s.capabilities(&d, media).can_stage_archive);
	assert!(s.insight_can_be_archived(&d, ins));
}

fn build_sample_state() -> (State, Id, Id, Id, Id, Id, Id, Id) {
	let now = 1_800_000_000_i64;
	let mut t = ArenaTree::with_capacity(24);
	t.root_path = "C:/workspace/project".into();
	t.scanned_at_unix_secs = now;
	t.volume_total_bytes = 1_000_000_000_000;
	t.volume_free_bytes = 250_000_000_000;
	let root = t.add_node(Id::NONE, "project", 0, 0, now, Flags::IS_DIR);
	let bin = t.add_node(root, "$Recycle.Bin", 0, 0, now, Flags::IS_DIR);
	t.add_node(bin, "deleted.iso", 4_000_000_000, 4_000_000_000, now, Flags::default());
	let git = t.add_node(root, ".git", 0, 0, now, Flags::IS_DIR);
	let git_obj = t.add_node(git, "objects.pack", 1024, 4096, now, Flags::default());
	t.add_node(root, "Cargo.toml", 512, 4096, now, Flags::default());
	let target = t.add_node(root, "target", 0, 0, now, Flags::IS_DIR);
	let debug = t.add_node(target, "debug", 0, 0, now, Flags::IS_DIR);
	let inc = t.add_node(debug, "incremental", 0, 0, now, Flags::IS_DIR);
	t.add_node(inc, "dep-graph.bin", 250_000_000, 250_003_456, now, Flags::default());
	t.add_node(debug, "app.exe", 120_000_000, 120_001_536, now, Flags::default());
	t.add_node(debug, "app.d", 0, 0, now, Flags::default());
	t.add_node(debug, ".cargo-lock", 0, 0, now, Flags::default());
	t.add_node(debug, "deps", 0, 0, now, Flags::IS_DIR);
	let vhdx = t.add_node(root, "ext4.vhdx", 0, 0, now, Flags::IS_DIR.union(Flags::IS_VIRTUAL_FS_MOUNT));
	let slack = t.add_node(
		vhdx,
		"[vhdx-unreclaimed-slack]",
		5_000_000_000,
		5_000_000_000,
		now,
		Flags::default(),
	);
	t.category[slack.0 as usize] = unstorage_core::ReclaimCategory::VirtualDiskSlack;
	let rootfs = t.add_node(vhdx, "[rootfs]", 0, 0, now, Flags::IS_DIR);
	let home = t.add_node(rootfs, "home", 0, 0, now, Flags::IS_DIR);
	let devuser = t.add_node(home, "dev", 0, 0, now, Flags::IS_DIR);
	let wsl_work = t.add_node(devuser, "build-out", 0, 0, now, Flags::IS_DIR);
	t.add_node(wsl_work, "weights.bin", 2_000_000_000, 2_000_000_000, now, Flags::default());
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(now, ColdDataPolicy::default());

	let m = Meter::default();
	let d = Arc::new(Data::new(Arc::new(t), None, &m).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d)));
	(s, bin, git_obj, target, inc, slack, devuser, wsl_work)
}

/// The folder for temporary files has rules of its own.
pub(super) fn test_dir() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR"))
		.ancestors()
		.nth(2)
		.unwrap()
		.join("target")
		.join("test-files")
}

fn with_large_caches(d: &Data, nodes: &[Id]) -> Arc<Data> {
	let mut tree = (*d.t).clone();
	for n in nodes {
		tree.allocated_bytes[n.0 as usize] += 3 << 30;
	}
	Arc::new(Data::new(Arc::new(tree), None, &Meter::default()).unwrap())
}

#[test]
fn making_room_offers_caches_only_when_the_drive_is_nearly_full() {
	let (mut s, _, _, target, inc, ..) = build_sample_state();
	let d = with_large_caches(&s.data.clone().unwrap(), &[inc, target, Id(0)]);
	s.data = Some(d.clone());
	s.live_vol_total_override = Some(1 << 40);
	s.live_free_bytes_override = Some(200 << 30);
	assert!(!s.needs_room(&d));
	s.live_free_bytes_override = Some(9 << 30);
	assert!(s.needs_room(&d));

	let offered = |s: &mut State| s.relief_basket(&d).unwrap().items().iter().map(|i| i.node).collect::<Vec<_>>();
	assert_eq!(offered(&mut s), [inc]);
	assert_eq!(s.basket.items().len(), 0);

	// A folder that turned out to be in use is not offered a second time.
	s.last_exec_errors.insert(inc, "in use".into());
	assert_eq!(offered(&mut s), []);
}

#[test]
fn typed_text_scrolls_with_the_caret_and_tells_the_ime_where_it_is() {
	let (mut s, ..) = build_sample_state();
	let Ok(mut fonts) = Fonts::system() else {
		return;
	};
	let (w, h) = (1080_usize, 620_usize);
	let mut pixels = vec![0; w * h];
	let mut spot = |s: &mut State| {
		let mut c = Canvas::new(&mut pixels, w, 1., &mut fonts).unwrap();
		s.draw(&mut c, w as f32, h as f32, 1.);
		s.ime_spot
	};
	assert_eq!(spot(&mut s), None);
	s.editing = Some(Action::Find);
	let empty = spot(&mut s).unwrap();
	s.set_input_text("abc");
	let short = spot(&mut s).unwrap();
	assert!(short.x > empty.x);
	// Converting text moves the place, and a line longer than the box keeps it inside.
	s.input.preedit("にほんご", None).unwrap();
	assert!(spot(&mut s).unwrap().x > short.x);
	s.input.commit(&"長い名前".repeat(80)).unwrap();
	let long = spot(&mut s).unwrap();
	assert!(long.x > short.x && long.right() <= w as f32 - 180.);
	let _ = s.input.key(unuit_ui::Key::Move(unuit_ui::Motion::Home), false);
	assert!((spot(&mut s).unwrap().x - empty.x).abs() < 1.);
	s.editing = None;
	assert_eq!(spot(&mut s), None);
}

#[test]
fn the_basket_lists_the_largest_items_first() {
	let (mut s, _, _, _, inc, ..) = build_sample_state();
	let d = s.data.clone().unwrap();
	let wsl = Id(u32::try_from(d.t.len() - 2).unwrap());
	assert_eq!(d.name(wsl), "build-out");
	for node in [inc, wsl] {
		s.basket.stage(&d.t, suggestion_by_user(&d, node)).unwrap();
	}
	let order: Vec<_> = s.ensure_validated_plan().unwrap().items.iter().map(|i| i.node).collect();
	assert_eq!(order, [wsl, inc]);
}

fn suggestion_by_user(d: &Data, node: Id) -> StagedCandidate {
	StagedCandidate {
		proposed_by_mcp: false,
		reclaimable_bytes: d.t.allocated_bytes[node.0 as usize],
		..suggestion(d, node)
	}
}

#[test]
fn free_space_is_remembered_and_forecast_only_when_records_are_kept() {
	let dir = test_dir().join(format!("unstorage-horizon-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&dir);
	let log = SpaceLog::at(dir.join("free-space.tsv"));
	let (mut s, ..) = build_sample_state();
	let now = current_unix_secs();
	let past = |hours: i64, gib: u64| FreeSpace {
		at_unix_secs: now - hours * 3600,
		free_bytes: gib << 30,
	};
	log.note("C:", 1 << 40, &[past(48, 400), past(24, 300)]);
	s.space_log = Some(log.clone());
	(s.live_vol_total_override, s.live_free_bytes_override) = (Some(1 << 40), Some(200 << 30));
	s.keep_records = false;
	s.note_free_space();
	assert_eq!(s.horizon, None);
	assert_eq!(log.note("C:", 1 << 40, &[]).len(), 2, "nothing is written");
	s.keep_records = true;
	s.note_free_space();
	assert_eq!(s.horizon, Some(Horizon::Days));
	assert_eq!(log.note("C:", 1 << 40, &[]).len(), 3);
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_cause_is_what_grew_most_since_an_older_record() {
	let at = |hours: i64| Record {
		path: PathBuf::new(),
		scanned_at: 1_800_000_000 - hours * 3600,
		allocated_bytes: 0,
	};
	let now = 1_800_000_000;
	assert_eq!(cause_record(&[], now), None);
	assert_eq!(cause_record(&[at(1), at(3)], now), Some(1));
	assert_eq!(cause_record(&[at(1), at(13), at(200)], now), Some(1));

	let (s, _, _, target, inc, ..) = build_sample_state();
	let d = s.data.clone().unwrap();
	let mut old = (*d.t).clone();
	old.scanned_at_unix_secs -= 86_400;
	for node in [d.t.first_child[inc.0 as usize], inc, d.t.parent[inc.0 as usize], target, Id(0)] {
		old.allocated_bytes[node.0 as usize] -= 200_000_000;
	}
	let (compared, cause) = find_cause(&d, &old, 0, &Meter::default()).unwrap();
	assert_eq!(compared.delta(target), 200_000_000);
	let cause = cause.unwrap();
	assert_eq!((cause.name.as_str(), cause.grown, cause.age_secs), ("target", 200_000_000, 86_400));
	assert_eq!(find_cause(&d, &d.t, 0, &Meter::default()).unwrap().1, None);
}

#[test]
fn the_named_cause_is_the_part_that_stands_out() {
	let scan = |at: i64, sizes: &[(&str, u64)]| {
		let mut t = ArenaTree::with_capacity(32);
		t.root_path = "C:/".into();
		t.scanned_at_unix_secs = at;
		let root = t.add_node(Id::NONE, "C:/", 0, 0, at, Flags::IS_DIR);
		let work = t.add_node(root, "work", 0, 0, at, Flags::IS_DIR);
		for &(name, gib) in sizes {
			let dir = t.add_node(work, name, 0, 0, at, Flags::IS_DIR);
			t.add_node(dir, "data.bin", gib << 30, gib << 30, at, Flags::default());
		}
		t.rollup_subtree_sizes();
		Arc::new(t)
	};
	let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
	let sizes = |grown: &[u64]| names.iter().zip(grown).map(|(&n, &g)| (n, 10 + g)).collect::<Vec<_>>();
	let m = Meter::default();
	let headline = |grown: &[u64]| {
		let new = Data::new(scan(200, &sizes(grown)), None, &m).unwrap();
		find_cause(&new, &scan(100, &sizes(&[0; 8])), 0, &m).unwrap().1.unwrap()
	};
	// Eight folders grew. Listing them all says "work"; the headline names the one that matters.
	let cause = headline(&[40, 5, 5, 5, 5, 5, 5, 5]);
	assert_eq!((cause.name.as_str(), cause.grown), ("a / data.bin", 40 << 30));
	let even = headline(&[5; 8]);
	assert_eq!((even.name.as_str(), even.grown), ("work", 40 << 30));
}

#[test]
fn a_thinned_out_record_never_substitutes_another_date() {
	let dir = test_dir().join(format!("unstorage-living-{}", std::process::id()));
	std::fs::create_dir_all(&dir).unwrap();
	let records = [300, 200, 100]
		.map(|at| Record {
			path: dir.join(at.to_string()),
			scanned_at: at,
			allocated_bytes: 0,
		})
		.to_vec();
	let mut s = State {
		records,
		..State::default()
	};
	for kept in ["300", "100"] {
		std::fs::write(dir.join(kept), "x").unwrap();
	}
	assert_eq!(s.living_record(2).unwrap().scanned_at, 100);
	assert_eq!(s.living_record(1), None);
	assert_ne!(s.notice, "");
	assert_eq!(s.records.len(), 2);
	std::fs::remove_dir_all(&dir).unwrap();
	assert_eq!(s.living_record(0), None);
}

#[test]
fn cancellation_does_not_publish_a_partial_scan() {
	let p = ScanProgress::default();
	p.cancelled.store(true, Relaxed);
	let e = scan_with_progress(Path::new("."), &ScanOptions::default(), &p).unwrap_err();
	assert_eq!(e.kind(), std::io::ErrorKind::Interrupted);
}

#[test]
fn capability_matrix_enforces_safety_and_execution_lockout() {
	let (mut s, bin, git_obj, target, inc, slack, devuser, wsl_work) = build_sample_state();
	let d = s.data.clone().unwrap();

	// Protected OS/VCS/home root
	let cap_git = evaluate_node_capabilities(&s, &d, git_obj);
	assert!(cap_git.is_protected);
	assert!(!cap_git.can_stage_delete);
	assert!(!cap_git.can_stage_archive);

	let cap_home = evaluate_node_capabilities(&s, &d, devuser);
	assert!(cap_home.is_protected);
	assert!(!cap_home.can_stage_delete);
	assert!(cap_home.can_copy_wsl_cmd);

	// WSL2 user directory
	let cap_wsl = evaluate_node_capabilities(&s, &d, wsl_work);
	assert!(cap_wsl.can_stage_delete);
	assert!(cap_wsl.can_stage_archive);
	assert!(cap_wsl.can_copy_wsl_cmd);
	assert!(!cap_wsl.can_open_in_os);

	// VHDX slack
	let cap_slack = evaluate_node_capabilities(&s, &d, slack);
	assert!(cap_slack.can_compact_vhdx_now);
	assert!(cap_slack.can_stage_delete);
	assert!(!cap_slack.can_stage_archive);
	assert!(!cap_slack.can_open_in_os);

	// Rust target surgical scope
	let cap_target = evaluate_node_capabilities(&s, &d, target);
	assert!(cap_target.can_pick_rust_scope);
	assert!(cap_target.can_stage_delete);

	// Recycle bin: non-empty vs empty
	s.cleaned_nodes.remove(&bin);
	s.live_recycle_bytes = Some(4_000_000_000);
	let cap_bin_full = evaluate_node_capabilities(&s, &d, bin);
	assert!(cap_bin_full.can_empty_recycle_bin);
	assert!(!cap_bin_full.can_stage_delete);

	s.live_recycle_bytes = Some(1024);
	let cap_bin_empty = evaluate_node_capabilities(&s, &d, bin);
	assert!(!cap_bin_empty.can_empty_recycle_bin);
	assert!(cap_bin_empty.is_cleaned);

	// Executing phase locks out every mutating operation
	s.phase = AppPhase::Executing;
	let cap_inc_busy = evaluate_node_capabilities(&s, &d, inc);
	assert!(!cap_inc_busy.can_stage_delete);
	assert!(!cap_inc_busy.can_stage_archive);
	assert!(!evaluate_node_capabilities(&s, &d, slack).can_compact_vhdx_now);
	assert!(!evaluate_node_capabilities(&s, &d, target).can_pick_rust_scope);
}

#[test]
fn persistence_round_trip_and_unknown_keys() {
	let tmp_dir = test_dir().join(format!("unstorage-persist-test-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&tmp_dir);
	std::fs::create_dir_all(&tmp_dir).unwrap();

	let settings_path = tmp_dir.join("settings.json");
	let cfg = AppSettings {
		theme: 3,
		visual_tier: 2,
		archive_dest: Some(PathBuf::from("D:/Archive")),
		auto_compact_vhdx: false,
		prefer_direct_delete: false,
		exclude_dot_dirs: false,
		keep_records: false,
		fast_drive_scan: false,
		layout: (false, true, 2, 332),
		win_width: Some(1500.0),
		win_height: Some(900.0),
		win_x: Some(40),
		win_y: Some(60),
	};
	save_settings_to(&settings_path, &cfg).unwrap();

	// Inject an unknown future key and confirm graceful forward-compatible load
	let mut raw = std::fs::read_to_string(&settings_path).unwrap();
	let pos = raw.rfind('}').unwrap();
	raw.insert_str(pos, ", \"future_field\": \"keep_ignoring\"\n");
	std::fs::write(&settings_path, raw).unwrap();

	let loaded = load_settings_from(&settings_path);
	assert_eq!(loaded.layout, cfg.layout);
	assert_eq!(loaded.theme, 3);
	assert_eq!(loaded.visual_tier, 2);
	assert_eq!(loaded.archive_dest, Some(PathBuf::from("D:/Archive")));
	assert!(!loaded.auto_compact_vhdx);
	assert!(!loaded.prefer_direct_delete);
	assert!(!loaded.exclude_dot_dirs);
	assert!(!loaded.keep_records && !loaded.fast_drive_scan);
	assert_eq!(loaded.win_width, Some(1500.0));
	assert_eq!(loaded.win_height, Some(900.0));
	assert_eq!(loaded.win_x, Some(40));
	assert_eq!(loaded.win_y, Some(60));

	// Files from before the safer defaults must not carry the old direct-delete default over.
	std::fs::write(&settings_path, r#"{"prefer_direct_delete": true, "auto_compact_vhdx": true}"#).unwrap();
	let migrated = load_settings_from(&settings_path);
	assert!(!migrated.prefer_direct_delete);
	assert!(!migrated.auto_compact_vhdx);
	let chosen = AppSettings {
		prefer_direct_delete: true,
		..AppSettings::default()
	};
	save_settings_to(&settings_path, &chosen).unwrap();
	assert!(load_settings_from(&settings_path).prefer_direct_delete);

	// Lossless per-run detail log (50 items -> 50 lines, zero truncation!)
	let detail_items: Vec<ExecutedItemLog> = (0..50)
		.map(|i| ExecutedItemLog {
			status: if i == 49 { "failed" } else { "ok" }.to_owned(),
			action: "delete_direct".to_owned(),
			path: format!("C:/workspace/proj_{i}/target"),
			bytes: 1024 * (i + 1),
			error: (i == 49).then(|| "Access denied".to_owned()),
		})
		.collect();
	let detail_path = write_run_detail_log_to(&tmp_dir, 1_700_003_600, &detail_items).unwrap();
	let detail_lines: Vec<_> = std::fs::read_to_string(&detail_path).unwrap().lines().map(str::to_owned).collect();
	assert_eq!(detail_lines.len(), 50);
	assert!(detail_lines[49].contains("proj_49/target"));
	assert!(detail_lines[49].contains("Access denied"));

	// Execution log append-only round-trip (newest first)
	let log_path = tmp_dir.join("history.jsonl");
	append_execution_log_to(
		&log_path,
		&ExecutionLogEntry {
			timestamp_unix: 1_700_000_000,
			root_path: "C:/workspace".into(),
			ok_count: 3,
			failed_count: 0,
			freed_bytes: 1_000_000,
			trash_bytes: 0,
			held_bytes: 0,
			archive_bytes: 0,
			vhdx_before: None,
			vhdx_after: None,
			free_before: Some(10_000),
			free_after: Some(1_010_000),
			first_error: None,
			cleared_paths: vec!["C:/workspace/target".into()],
			sample_paths: vec!["C:/workspace/target".into()],
			detail_log_path: None,
		},
	)
	.unwrap();
	append_execution_log_to(
		&log_path,
		&ExecutionLogEntry {
			timestamp_unix: 1_700_003_600,
			root_path: "C:/workspace/ext4.vhdx".into(),
			ok_count: 1,
			failed_count: 1,
			freed_bytes: 500_000,
			trash_bytes: 0,
			held_bytes: 0,
			archive_bytes: 0,
			vhdx_before: Some(2_000_000),
			vhdx_after: Some(1_500_000),
			free_before: Some(1_010_000),
			free_after: Some(1_510_000),
			first_error: Some("Access denied".into()),
			cleared_paths: vec![],
			sample_paths: vec!["[WSL2] /home/dev/cache".into()],
			detail_log_path: Some(detail_path.to_string_lossy().into_owned()),
		},
	)
	.unwrap();
	let logs = load_execution_logs_from(&log_path, 10);
	assert_eq!(logs.len(), 2);
	assert_eq!(logs[0].failed_count, 1);
	assert_eq!(logs[0].first_error.as_deref(), Some("Access denied"));
	assert_eq!(logs[0].detail_log_path.as_deref(), Some(detail_path.to_string_lossy().as_ref()));
	assert_eq!(logs[1].ok_count, 3);
	assert_eq!(logs[1].cleared_paths, ["C:/workspace/target"]);
	assert_eq!(logs[0].cleared_paths, [] as [&str; 0]);
	assert_eq!(logs[1].detail_log_path, None);

	let _ = std::fs::remove_dir_all(&tmp_dir);
}

fn suggestion(d: &Data, node: Id) -> StagedCandidate {
	StagedCandidate {
		node,
		action: PlannedAction::MoveToTrash,
		reclaimable_bytes: d.t.allocated_bytes[node.0 as usize],
		reason: "old build".into(),
		proposed_by_mcp: true,
	}
}

#[test]
fn suggestion_files_cannot_bring_in_unproven_items() {
	let (mut s, _bin, _git_obj, target, ..) = build_sample_state();
	let file = test_dir().join(format!("unstorage-proposals-{}.json", std::process::id()));
	let entry = |path: &str| serde_json::json!({ "path": path, "action": "move_to_trash", "reason": "only a cache" });
	let list = [
		"C:/workspace/project",
		"C:/workspace/project/.git",
		"C:/workspace/project/Cargo.toml",
		"C:/workspace/project/target",
	];
	let json = serde_json::json!({ "pending_proposals": list.map(entry) });
	std::fs::write(&file, json.to_string()).unwrap();
	let loaded = s.load_mcp_proposals_file(&file);
	std::fs::remove_file(&file).unwrap();
	loaded.unwrap();
	assert_eq!(s.basket.mcp_proposals().iter().map(|i| i.node).collect::<Vec<_>>(), [target]);
	assert_eq!(s.basket.items(), []);
	assert!(s.notice.contains('3'), "{}", s.notice);
}

#[test]
fn places_only_one_scan_could_read_do_not_count_as_growth() {
	let scan = |at: i64, readable: bool, file: u64| {
		let mut t = ArenaTree::with_capacity(8);
		t.root_path = "C:/workspace".into();
		t.scanned_at_unix_secs = at;
		let root = t.add_node(Id::NONE, "workspace", 0, 0, at, Flags::IS_DIR);
		let denied = if readable { Flags::default() } else { Flags::ACCESS_DENIED };
		let locked = t.add_node(root, "locked", 0, 0, at, Flags::IS_DIR.union(denied));
		if readable {
			t.add_node(locked, "inside.bin", 9_000, 12_288, at, Flags::default());
		}
		t.add_node(root, "file.bin", file, file, at, Flags::default());
		t.rollup_subtree_sizes();
		Arc::new(t)
	};
	for (before, after) in [(false, true), (true, false)] {
		let m = Meter::default();
		let new = Data::new(scan(200, after, 8_192), None, &m).unwrap();
		let d = new.with_earlier(&scan(100, before, 4_096), &m).unwrap();
		assert_eq!(d.delta(Id(0)), 4_096, "only the readable file grew");
		assert!((1..d.t.len()).all(|i| {
			let n = Id(u32::try_from(i).unwrap());
			d.delta(n) == if d.name(n) == "file.bin" { 4_096 } else { 0 }
		}));
		assert_eq!(d.vanished, []);
	}
}

fn beside(slot: &mut Option<Job>, label: &str) -> Arc<Meter> {
	let m = Arc::new(Meter::default());
	*slot = Some(Job {
		began: Instant::now(),
		m: m.clone(),
		label: label.into(),
	});
	m
}

#[cfg(windows)]
#[test]
fn declining_the_fast_scan_costs_nothing_and_its_result_wins() {
	let stopped = |m: &Meter| m.scan.cancelled.load(Relaxed);
	let (mut s, ..) = build_sample_state();
	let d = s.data.clone().unwrap();
	beside(&mut s.refresh, "C:/workspace/project");
	assert!(!s.can_hurry(), "a folder has no file table of its own");

	// Declined: the slower scan goes on and may be hurried again.
	let walk = beside(&mut s.refresh, "C:\\");
	assert!(s.can_hurry());
	let hurry = beside(&mut s.hurry, "C:\\");
	assert!(!s.can_hurry());
	s.finish(Ok(Output::Refreshed(hurry, Err("declined".into()))));
	assert!(s.refresh.is_some() && s.hurry.is_none() && !stopped(&walk));
	assert!(s.can_hurry());

	// Approved: its result is shown, and the late end of the slower scan changes nothing.
	let hurry = beside(&mut s.hurry, "C:\\");
	s.finish(Ok(Output::Refreshed(hurry, Ok(d.clone()))));
	assert!(stopped(&walk) && s.refresh.is_none() && s.fresh.is_some());
	s.notice.clear();
	s.finish(Ok(Output::Refreshed(walk, Err("interrupted".into()))));
	assert!(s.fresh.is_some() && s.notice.is_empty());

	// The slower scan was first: nobody needs the approval any more.
	s.fresh = None;
	let walk = beside(&mut s.refresh, "C:\\");
	let hurry = beside(&mut s.hurry, "C:\\");
	s.finish(Ok(Output::Refreshed(walk, Ok(d))));
	assert!(stopped(&hurry) && s.hurry.is_none() && s.fresh.is_some());
}

#[test]
fn records_that_count_differently_show_only_what_really_grew() {
	let scan = |at: i64, measured: bool, log: u64| {
		let mut t = ArenaTree::with_capacity(4);
		t.root_path = "C:/workspace".into();
		t.scanned_at_unix_secs = at;
		t.measured_sizes = measured;
		let root = t.add_node(Id::NONE, "workspace", 0, 0, at, Flags::IS_DIR);
		t.add_node(root, "app.exe", 8_192, 8_192, at, Flags::default());
		let (second, flags) = if measured {
			(0, Flags::IS_HARDLINK_DEDUPED)
		} else {
			(8_192, Flags::default())
		};
		t.add_node(root, "same.exe", 8_192, second, at, flags);
		t.add_node(root, "log", log, log, at, Flags::default());
		t.rollup_subtree_sizes();
		Arc::new(t)
	};
	for (before, after) in [(false, true), (true, false), (true, true)] {
		let m = Meter::default();
		let new = Data::new(scan(200, after, 12_288), None, &m).unwrap();
		assert_eq!(new.estimated_total, 28_672);
		let d = new.with_earlier(&scan(100, before, 4_096), &m).unwrap();
		let deltas: Vec<_> = (0..d.t.len()).map(|i| d.delta(Id(u32::try_from(i).unwrap()))).collect();
		assert_eq!(deltas, [8_192, 0, 0, 8_192], "{before} {after}");
		assert_eq!(d.t.allocated_bytes[0], if after { 20_480 } else { 28_672 }, "the shown sizes stay");
	}
}

#[test]
fn a_new_scan_keeps_the_place_and_the_basket() {
	let (mut s, bin, _git_obj, target, inc, ..) = build_sample_state();
	let old = s.data.clone().unwrap();
	for (node, mcp) in [(inc, false), (bin, false), (target, true)] {
		let mut item = suggestion(&old, node);
		item.proposed_by_mcp = mcp;
		let staged = s.basket.stage(&old.t, item);
		assert_eq!(staged.is_ok(), node != bin, "the recycle bin is protected");
	}
	s.active_tab = WorkspaceTab::Explorer;
	s.show_in_folders(target);
	s.disc.open(target);
	s.desk.pins = vec![target, inc];

	// The same folder scanned again: numbering differs, `incremental` grew, and the virtual disk is gone.
	let now = old.t.scanned_at_unix_secs + 60;
	let mut t = ArenaTree::with_capacity(16);
	t.root_path.clone_from(&old.t.root_path);
	t.scanned_at_unix_secs = now;
	let root = t.add_node(Id::NONE, "project", 0, 0, now, Flags::IS_DIR);
	t.add_node(root, "new.txt", 1, 4096, now, Flags::default());
	t.add_node(root, "Cargo.toml", 512, 4096, now, Flags::default());
	let new_target = t.add_node(root, "target", 0, 0, now, Flags::IS_DIR);
	let debug = t.add_node(new_target, "debug", 0, 0, now, Flags::IS_DIR);
	t.add_node(debug, ".cargo-lock", 0, 0, now, Flags::default());
	t.add_node(debug, "deps", 0, 0, now, Flags::IS_DIR);
	let new_inc = t.add_node(debug, "incremental", 0, 0, now, Flags::IS_DIR);
	t.add_node(new_inc, "dep-graph.bin", 300_000_000, 300_003_328, now, Flags::default());
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(now, ColdDataPolicy::default());
	let new = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());

	s.modal = ModalKind::Locations;
	let meter = beside(&mut s.refresh, "C:/workspace/project");
	s.finish(Ok(Output::Refreshed(meter, Ok(new))));
	assert!(s.is_occupied(), "an open dialog must not lose the tree under it");
	assert!(Arc::ptr_eq(s.data.as_ref().unwrap(), &old));

	s.modal = ModalKind::None;
	assert!(!s.is_occupied());
	assert!(!s.adopt_fresh());
	assert_eq!(
		(s.active_tab, s.selected, s.disc.root()),
		(WorkspaceTab::Explorer, Some(new_target), new_target)
	);
	let own: Vec<_> = s.basket.items().iter().map(|i| (i.node, i.reclaimable_bytes)).collect();
	assert_eq!(s.desk.pins, [new_target, new_inc]);
	assert_eq!(own, [(new_inc, 300_003_328)]);
	assert_eq!(s.basket.mcp_proposals()[0].node, new_target);
	assert_eq!(s.staged_total_bytes, 300_003_328);

	// A failed or stopped scan changes nothing on screen.
	let shown = s.data.clone().unwrap();
	let meter = beside(&mut s.refresh, "C:/workspace/project");
	s.finish(Ok(Output::Refreshed(meter, Err("stopped".into()))));
	assert!(s.fresh.is_none() && Arc::ptr_eq(s.data.as_ref().unwrap(), &shown));
	assert_eq!(s.notice, "stopped");
}

#[test]
fn i18n_and_all_v1_tabs_modals_context_menu_fit_across_dpis_and_sizes() {
	let (mut s, _bin, _git_obj, target, inc, slack, _devuser, _wsl_work) = build_sample_state();
	i18n::set_pref_for_test(1);
	assert_eq!(i18n::msg(Msg::HdrHistory), "記録");
	assert_eq!(i18n::msg(Msg::HdrSettings), "設定");
	i18n::set_pref_for_test(2);
	assert_eq!(i18n::msg(Msg::HdrHistory), "History");
	assert_eq!(i18n::msg(Msg::HdrSettings), "Settings");

	// Findings and the reasons in the Basket follow the language.
	let titles = |s: &State| -> Vec<String> { s.data.as_ref().unwrap().insights.iter().map(|i| i.factual_title.clone()).collect() };
	i18n::set_pref_for_test(1);
	s.say_again();
	let (node, reason) = (target, titles(&s)[0].clone());
	let action = PlannedAction::MoveToTrash;
	let item = StagedCandidate {
		node,
		action,
		reclaimable_bytes: 1,
		proposed_by_mcp: false,
		reason,
	};
	s.basket.stage(&s.data.as_ref().unwrap().t, item).unwrap();
	let before = titles(&s);
	i18n::set_pref_for_test(2);
	s.say_again();
	assert!(titles(&s).iter().zip(&before).all(|(new, old)| new != old && new.is_ascii()));
	assert_eq!(s.basket.items()[0].reason, titles(&s)[0]);
	s.basket.unstage(target);

	// Stage `inc` into Basket + seed history log + ExecutionReport banner
	s.basket
		.stage(
			&s.data.as_ref().unwrap().t,
			StagedCandidate {
				node: inc,
				action: PlannedAction::MoveToTrash,
				reclaimable_bytes: 250_003_456,
				proposed_by_mcp: false,
				reason: "Rust incremental cache".into(),
			},
		)
		.unwrap();
	s.refresh_basket_visuals();
	assert!(s.basket_exact.contains_key(&inc));
	assert_eq!(s.basket_branch_bytes_for(target), 250_003_456);
	s.history_logs.push(ExecutionLogEntry {
		timestamp_unix: 1_800_000_000,
		root_path: "C:/workspace/project".into(),
		ok_count: 2,
		failed_count: 1,
		freed_bytes: 500_000_000,
		trash_bytes: 0,
		held_bytes: 0,
		archive_bytes: 0,
		vhdx_before: Some(10_000_000_000),
		vhdx_after: Some(9_500_000_000),
		free_before: Some(250_000_000_000),
		free_after: Some(250_500_000_000),
		first_error: Some("Permission denied".into()),
		cleared_paths: vec![],
		sample_paths: vec!["C:/workspace/project/target".into()],
		detail_log_path: Some("C:/workspace/runs/run-1800000000.jsonl".into()),
	});
	s.selected_history = Some(0);
	s.free_goal = Some(300 * GIB);
	s.last_report = Some(ExecutionReportData {
		ok_count: 2,
		failed_count: 1,
		freed_bytes: 500_000_000,
		trash_bytes: 0,
		held_bytes: 0,
		archive_bytes: 0,
		free_before: Some(250_000_000_000),
		free_after: Some(250_500_000_000),
		vhdx_before: Some(10_000_000_000),
		vhdx_after: Some(9_500_000_000),
		first_error: Some("Permission denied".into()),
	});

	let held_dir = test_dir().join(format!("unstorage-custody-ui-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&held_dir);
	let store = CustodyStore::at(held_dir.join("home"));
	for name in ["first", "second"] {
		let item = held_dir.join("work").join(name).join("target");
		std::fs::create_dir_all(&item).unwrap();
		std::fs::write(item.join("a.rlib"), vec![0; 4096]).unwrap();
		let mut tree = unstorage_scan::scan_directory_portable(&item).unwrap();
		tree.scanned_at_unix_secs = i64::MAX;
		store.hold(&item, &unstorage_scan::Scanned::of(&tree, Id(0))).unwrap();
	}
	s.custody = store.entries();
	assert_eq!(s.custody.len(), 2);
	let mut pending = State {
		active_tab: WorkspaceTab::Custody,
		custody: s.custody.clone(),
		press: Some(Action::RestoreHeld(0)),
		..State::default()
	};
	pending.editing = Some(Action::RestoreAs(0));
	pending.set_custody(s.custody[1..].to_vec());
	assert_eq!(pending.editing, None);
	assert!(pending.press.is_none());
	pending.modal = ModalKind::ConfirmRelease(Some(0));
	pending.set_custody(Vec::new());
	assert_eq!(pending.modal, ModalKind::None);
	let _ = std::fs::remove_dir_all(&held_dir);

	let d = s.data.clone().unwrap();
	let mut old = (*d.t).clone();
	old.scanned_at_unix_secs -= 86_400;
	for node in [target, Id(0)] {
		old.allocated_bytes[node.0 as usize] -= 200_000_000;
	}
	let compared = Arc::new(d.with_earlier(&old, &Meter::default()).unwrap());
	old.add_node(Id(0), "an-old-folder", 5, 5, 0, Flags::IS_DIR);
	let lost = Arc::new(d.with_earlier(&old, &Meter::default()).unwrap());
	assert_eq!(lost.vanished.len(), 1);
	s.records = (1..9)
		.map(|days| Record {
			path: PathBuf::from("record.unsnap"),
			scanned_at: d.t.scanned_at_unix_secs - days * 86_400,
			allocated_bytes: 1,
		})
		.collect();

	let crowded = with_large_caches(&d, &[inc, target, Id(0)]);
	s.summary = breakdown::Summary::build(&lost, Id(0), false, &Meter::default()).unwrap();
	let Ok(mut fonts) = Fonts::system() else {
		return;
	};
	fonts.tabular_digits(true);
	for &(win_w, win_h) in &[(1080_f32, 620_f32), (1420_f32, 854_f32)] {
		for pref in [1_usize, 2_usize] {
			i18n::set_pref_for_test(pref);
			for dpi in [1_f32, 1.25, 1.5, 2.] {
				let width = (win_w * dpi) as usize;
				let mut pixels = vec![0; width * (win_h * dpi) as usize];
				s.modal = ModalKind::None;
				s.context_menu = None;

				// The remaining-items view and the report share the same failed run.
				s.last_exec_errors.insert(inc, "in use".into());
				// The list: folded, opened to its last row, the largest files, a search, and what went away
				s.active_tab = WorkspaceTab::Explorer;
				for (listing, with_growth) in [
					(Listing::Folders, false),
					(Listing::Folders, true),
					(Listing::Files, true),
					(Listing::FilesIn(target), true),
					(Listing::Remaining, true),
					(Listing::Search, true),
					(Listing::Library, true),
					(Listing::Gone, true),
				] {
					s.expanded = if with_growth {
						(0..d.t.len()).map(|i| Id(i as u32)).collect()
					} else {
						HashSet::new()
					};
					s.since = with_growth.then(|| lost.clone());
					s.show_listing(listing);
					// Every kind of row where space is tightest, one row elsewhere.
					let all = if win_w < 1100. && dpi < 1.1 { usize::MAX } else { 1 };
					for selected in s.rows.clone().into_iter().rev().take(all) {
						s.selected = Some(selected);
						s.reveal = true;
						s.theme = selected.0 as usize % 3;
						let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
						s.draw(&mut c, win_w, win_h, dpi);
						assert_hits_valid(&s, win_w, win_h, dpi, &format!("List/{listing:?}/{selected:?}/p{pref}"));
					}
				}
				s.show_listing(Listing::Folders);

				s.show_listing(Listing::Groups);
				{
					let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
					s.draw(&mut c, win_w, win_h, dpi);
					assert_hits_valid(&s, win_w, win_h, dpi, "Extensions");
					assert!(s.hits.iter().any(|(_, a)| matches!(a, Action::GroupFiles(_))));
				}
				s.show_listing(Listing::Folders);
				// Explorer + Context Menu
				s.theme = 0;
				s.context_menu = Some(ContextMenuState {
					node: target,
					x: win_w - 40.,
					y: win_h - 40.,
				});
				{
					let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
					s.draw(&mut c, win_w, win_h, dpi);
					assert_hits_valid(&s, win_w, win_h, dpi, &format!("ContextMenu/p{pref}"));
					assert!(s.hits.iter().any(|(_, a)| *a == Action::List(Listing::FilesIn(target))));
				}
				s.context_menu = None;

				// The list of what can go: folded, at its end, and with every row unfolded once
				for open in std::iter::once(None).chain((0..d.insights.len()).map(Some)) {
					s.active_tab = WorkspaceTab::Suggestions;
					s.selected_insight = open;
					for offset in [0, usize::MAX] {
						s.insights_offset = offset;
						let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
						s.draw(&mut c, win_w, win_h, dpi);
						assert_hits_valid(&s, win_w, win_h, dpi, &format!("Tidy/{open:?}/{offset}/p{pref}"));
					}
				}
				s.selected_insight = None;

				for tab in [
					WorkspaceTab::Disk,
					WorkspaceTab::Basket,
					WorkspaceTab::Custody,
					WorkspaceTab::History,
					WorkspaceTab::Settings,
				] {
					s.active_tab = tab;
					for tier in [1_u8, 2, 3] {
						s.visual_tier = tier;
						s.theme = 3;
						let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
						s.draw(&mut c, win_w, win_h, dpi);
						assert_hits_valid(&s, win_w, win_h, dpi, &format!("{tab:?}/tier{tier}/p{pref}"));
						if tab == WorkspaceTab::Basket {
							assert!(s.hits.iter().any(|(_, a)| *a == Action::ReviewRemaining));
							assert!(s.hits.iter().any(|(_, a)| *a == Action::EditGoal));
							assert!(s.hits.iter().any(|(_, a)| *a == Action::Space(planner::Command::Open)));
						}
					}
				}
				s.visual_tier = 3;
				s.theme = 0;

				// Basket with suggestions from another tool, next to the user's own items and alone
				s.active_tab = WorkspaceTab::Basket;
				let (own, report) = (s.basket.clone(), s.last_report.clone());
				let mut suggested = CleanupBasket::new();
				suggested.stage(&d.t, suggestion(&d, target)).unwrap();
				suggested.stage(&d.t, suggestion(&d, inc)).unwrap();
				for basket in [suggested, own.clone()] {
					s.basket = basket;
					s.last_report = None;
					s.refresh_basket_visuals();
					let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
					s.draw(&mut c, win_w, win_h, dpi);
					assert_hits_valid(&s, win_w, win_h, dpi, &format!("Suggested/p{pref}"));
				}
				s.last_report = report;

				// Every tab while a scan runs beside it
				s.refresh = Some(Job {
					began: Instant::now(),
					m: Arc::new(Meter::default()),
					label: "C:\\".into(),
				});
				for tab in [
					WorkspaceTab::Disk,
					WorkspaceTab::Basket,
					WorkspaceTab::Explorer,
					WorkspaceTab::Suggestions,
					WorkspaceTab::Custody,
					WorkspaceTab::History,
					WorkspaceTab::Settings,
				] {
					s.active_tab = tab;
					let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
					s.draw(&mut c, win_w, win_h, dpi);
					assert_hits_valid(&s, win_w, win_h, dpi, &format!("Refresh/{tab:?}/p{pref}"));
					assert!(s.hits.iter().any(|(_, a)| *a == Action::StopRefresh));
				}
				s.refresh = None;

				// Disk › What Grew, before and after a comparison
				s.active_tab = WorkspaceTab::Disk;
				s.disc.show_growth(true);
				for data in [d.clone(), compared.clone()] {
					s.data = Some(data);
					let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
					s.draw(&mut c, win_w, win_h, dpi);
					assert_hits_valid(&s, win_w, win_h, dpi, &format!("Growth/p{pref}"));
				}
				s.disc.show_growth(false);

				// The nearly full drive is a separate scan with no previous errors.
				s.last_exec_errors.clear();
				// Disk and its confirmation on a drive that is nearly full
				s.horizon = Some(Horizon::Days);
				s.cause = Some(Cause {
					name: "a-project-with-a-long-name / target".into(),
					grown: 35 << 30,
					age_secs: 86_400,
					record: 0,
				});
				let free = s.live_free_bytes_override.replace(9 << 30);
				let total = s.live_vol_total_override.replace(1 << 40);
				s.data = Some(crowded.clone());
				for modal in [ModalKind::None, ModalKind::ConfirmRelief] {
					s.modal = modal;
					let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
					s.draw(&mut c, win_w, win_h, dpi);
					assert_hits_valid(&s, win_w, win_h, dpi, &format!("Relief/{modal:?}/p{pref}"));
					let step = if modal == ModalKind::None {
						Action::AskRelief
					} else {
						Action::ConfirmRelief
					};
					assert!(s.hits.iter().any(|(_, a)| *a == step), "{modal:?}");
				}
				s.modal = ModalKind::None;
				beside(&mut s.refresh, "C:\\");
				{
					let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
					s.draw(&mut c, win_w, win_h, dpi);
					assert_hits_valid(&s, win_w, win_h, dpi, &format!("Relief/refresh/p{pref}"));
				}
				s.refresh = None;
				(s.live_free_bytes_override, s.live_vol_total_override) = (free, total);
				s.data = Some(d.clone());

				// Modals
				for modal in [
					ModalKind::Locations,
					ModalKind::ConfirmEmptyTrash,
					ModalKind::ConfirmCompactVhdx(slack),
					ModalKind::ConfirmRelease(Some(0)),
					ModalKind::ConfirmRelease(None),
				] {
					s.modal = modal;
					let mut c = Canvas::new(&mut pixels, width, dpi, &mut fonts).unwrap();
					s.draw(&mut c, win_w, win_h, dpi);
					assert_hits_valid(&s, win_w, win_h, dpi, &format!("{modal:?}/p{pref}"));
				}
				s.modal = ModalKind::None;
			}
		}
	}
	i18n::set_pref_for_test(0);
}

pub(super) fn assert_hits_valid(s: &State, win_w: f32, win_h: f32, dpi: f32, ctx: &str) {
	for (b, a) in &s.hits {
		assert!(
			b.x >= -0.1 && b.y >= -0.1 && b.right() <= win_w + 0.2 && b.bottom() <= win_h + 0.2,
			"out of bounds in {ctx} ({win_w}x{win_h} dpi={dpi}): {a:?} {b:?}"
		);
		// Skip backdrop-close polygons that intentionally sit beneath modal/menu panels,
		// and background controls covered by the floating context menu dismiss catcher.
		if matches!(a, Action::CloseOverlay | Action::CloseContextMenu) && (b.w > 200. || b.h > 200.) {
			continue;
		}
		let mid = |x: f32| ((x * dpi).floor() + 0.5) / dpi;
		assert_eq!(
			s.hit(mid(b.x + b.w * 0.5), mid(b.y + b.h * 0.5)),
			Some(*a),
			"center hit mismatch in {ctx} ({win_w}x{win_h} dpi={dpi}): {a:?} {b:?}"
		);
	}
}

#[test]
fn largest_files_rank_within_the_folder_before_limiting() {
	let mut tree = ArenaTree::with_capacity(3100);
	tree.root_path = "C:/workspace".into();
	let root = tree.add_node(Id::NONE, "workspace", 0, 0, 100, Flags::IS_DIR);
	let folder = tree.add_node(root, "small", 0, 0, 100, Flags::IS_DIR);
	let sub = tree.add_node(folder, "nested", 0, 0, 100, Flags::IS_DIR);
	let hidden = tree.add_node(folder, "private", 0, 0, 100, Flags::IS_DIR.union(Flags::IS_SENSITIVE_DIR));
	tree.add_node(hidden, "secret", 9000, 9000, 100, Flags::default());
	for i in 0..3000 {
		tree.add_node(root, &format!("outside-{i}"), 100, 100, 100, Flags::default());
	}
	let a = tree.add_node(folder, "a", 10, 10, 100, Flags::default());
	let b = tree.add_node(sub, "b", 10, 10, 100, Flags::default());
	tree.add_node(sub, "c", 0, 0, 100, Flags::default());
	tree.rollup_subtree_sizes();
	let d = Arc::new(Data::new(Arc::new(tree), None, &Meter::default()).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));
	s.show_listing(Listing::Files);
	assert_eq!(s.rows.len(), 1000);
	assert!(s.rows.iter().all(|n| d.t.parent[n.0 as usize] == root));
	s.show_listing(Listing::FilesIn(folder));
	assert_eq!(s.rows, [a, b]);
	assert_eq!(d.largest_files(folder, 1, list::BY_SIZE, true), [a]);
	s.leave_list();
	assert_eq!((s.listing, s.selected), (Listing::Folders, Some(folder)));
}

#[test]
fn progress_and_real_tree_navigation() {
	let m = Meter::default();
	let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
	let rep = scan_with_progress(&dir, &ScanOptions::default(), &m.scan).unwrap();
	assert_eq!(m.scan.pending.load(Relaxed), 0);
	assert_eq!(m.scan.folders.load(Relaxed), rep.directories_scanned);
	assert_eq!(m.scan.entries.load(Relaxed) + 1, rep.tree.len());
	assert_eq!(m.scan.assembled.load(Relaxed), rep.tree.len());
	let d = Arc::new(Data::new(Arc::new(rep.tree), None, &m).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));
	let n = s.rows.iter().copied().find(|&n| d.dir(n)).unwrap();
	let folded = s.rows.len();
	s.toggle(n);
	assert_eq!(s.rows.len(), folded + d.t.children_of(n).count());
	let first = s.rows[s.rows.iter().position(|&r| r == n).unwrap() + 1];
	assert_eq!(d.t.parent[first.0 as usize], n);
	// A row inside a folder that closes hands the selection to the folder.
	s.selected = Some(first);
	s.toggle(n);
	assert_eq!((s.rows.len(), s.selected), (folded, Some(n)));
	s.show_in_folders(first);
	assert!(s.expanded.contains(&n) && s.selected == Some(first) && s.rows.contains(&first));
	s.step_level(false);
	assert_eq!(s.selected, Some(n));
	s.step_level(true);
	assert_eq!(s.selected, Some(first));

	s.show_listing(Listing::Files);
	assert!(s.rows.iter().all(|&n| !d.dir(n)));
	let bytes = |n: Id| d.t.allocated_bytes[n.0 as usize];
	assert!(s.rows.windows(2).all(|w| bytes(w[0]) >= bytes(w[1])));
	assert_eq!(d.largest_files(Id(0), 3, list::BY_SIZE, true), s.rows[..3]);
	s.leave_list();
	assert_eq!((s.listing, s.active_tab), (Listing::Folders, WorkspaceTab::Disk));
	let a = d.search("*.rs", 0, false, &m).unwrap();
	assert!(a.len() > 1);
	assert!(a.windows(2).all(|w| d.name(w[0]) <= d.name(w[1])));
	assert!(
		a.iter()
			.all(|&n| Path::new(d.name(n)).extension().is_some_and(|v| v.eq_ignore_ascii_case("rs")))
	);
}

#[test]
fn disappearing_items_and_search() {
	let mut t = ArenaTree::with_capacity(4);
	let root = t.add_node(Id::NONE, "root", 0, 0, 0, Flags::IS_DIR);
	t.root_path = "root".into();
	let mut old = t.clone();
	old.add_node(root, "gone", 128, 128, 0, Flags::default());
	old.rollup_subtree_sizes();
	let dir = t.add_node(root, "dir", 0, 0, 0, Flags::IS_DIR);
	let f = t.add_node(dir, "Report.PDF", 456, 512, 0, Flags::default());
	t.rollup_subtree_sizes();
	let m = Meter::default();
	let d = Data::new(Arc::new(t), Some(&old), &m).unwrap();
	assert_eq!(d.vanished.len(), 1);
	assert_eq!(d.delta(root), 384);
	assert_eq!(d.search(".pdf", 1, true, &m).unwrap(), vec![f]);
	assert_eq!(d.open_rows(&HashSet::new(), 1, true), vec![dir]);
	assert_eq!(d.open_rows(&HashSet::from([dir]), 1, true), vec![dir, f]);
}

#[test]
fn a_run_that_was_cut_off_shows_up_in_the_history() {
	let dir = test_dir().join(format!("unstorage-cut-off-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&dir);
	let item = |status: &str, action: &str, path: &str, bytes| ExecutedItemLog {
		status: status.to_owned(),
		action: action.to_owned(),
		path: path.to_owned(),
		bytes,
		error: None,
	};

	let mut done = RunLog::start_in(&dir, 100);
	done.begin("C:/workspace/a");
	done.push(&item("ok", "delete_direct", "C:/workspace/a", 7));
	assert!(done.finish().is_some_and(|p| p.ends_with("run-100.jsonl")));

	let mut cut = RunLog::start_in(&dir, 200);
	cut.begin("C:/workspace/b");
	cut.push(&item("ok", "hold_custody", "C:/workspace/b", 5));
	cut.push(&item("partial", "move_to_archive", "C:/workspace/d", 3));
	cut.begin("C:/workspace/c");
	drop(cut);

	assert_eq!(recover_interrupted_runs(&dir, "cut off"), 1);
	assert_eq!(recover_interrupted_runs(&dir, "cut off"), 0);
	let logs = load_execution_logs_from(&dir.join("history.jsonl"), 10);
	assert_eq!(logs.len(), 1);
	assert_eq!(
		(logs[0].timestamp_unix, logs[0].ok_count, logs[0].failed_count, logs[0].held_bytes),
		(200, 1, 2, 5)
	);
	assert_eq!(logs[0].archive_bytes, 3);
	assert_eq!(logs[0].sample_paths, ["C:/workspace/c", "C:/workspace/b", "C:/workspace/d"]);
	assert_eq!(logs[0].first_error.as_deref(), Some("cut off"));
	assert!(logs[0].detail_log_path.as_ref().is_some_and(|p| p.ends_with("run-200.jsonl")));
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adding_in_bulk_leaves_a_narrower_choice_alone() {
	let base = test_dir().join(format!("unstorage-bulk-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&base);
	std::fs::create_dir_all(base.join("target/debug/incremental")).unwrap();
	std::fs::create_dir_all(base.join("target/debug/deps")).unwrap();
	let now = current_unix_secs();
	let old = now - 30 * 86_400;
	let mut t = ArenaTree::with_capacity(16);
	t.root_path = base.to_string_lossy().into_owned();
	t.scanned_at_unix_secs = now;
	let root = t.add_node(Id::NONE, "project", 0, 0, old, Flags::IS_DIR);
	t.add_node(root, "Cargo.toml", 512, 4096, old, Flags::default());
	let target = t.add_node(root, "target", 0, 0, old, Flags::IS_DIR);
	let debug = t.add_node(target, "debug", 0, 0, old, Flags::IS_DIR);
	t.add_node(debug, ".cargo-lock", 0, 0, old, Flags::default());
	let inc = t.add_node(debug, "incremental", 0, 0, old, Flags::IS_DIR);
	t.add_node(inc, "dep-graph.bin", 2 << 30, 2 << 30, old, Flags::default());
	let deps = t.add_node(debug, "deps", 0, 0, old, Flags::IS_DIR);
	t.add_node(deps, "a-0123456789abcdef.rlib", 3 << 30, 3 << 30, old, Flags::default());
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(now, ColdDataPolicy::default());
	let d = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));

	s.basket.stage(&d.t, suggestion_by_user(&d, inc)).unwrap();
	s.refresh_basket_visuals();
	s.add_all_safe_to_basket();
	assert_eq!(s.basket.items().iter().map(|i| i.node).collect::<Vec<_>>(), [inc]);
	assert_eq!(s.notice, i18n::msg(Msg::NoticeNothingToAdd));

	// Without a choice of one's own, the same button does add more.
	s.basket = CleanupBasket::new();
	s.refresh_basket_visuals();
	s.add_all_safe_to_basket();
	assert!(s.basket.items().iter().any(|i| i.node == deps));
	let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_choice_for_one_list_is_never_saved_as_the_default() {
	let (mut s, ..) = build_sample_state();
	s.list_direct_delete = Some(true);
	assert!(s.deletes_directly());
	assert!(!s.current_settings().prefer_direct_delete);
	s.list_direct_delete = None;
	assert!(!s.deletes_directly());
}

#[test]
fn closing_waits_for_the_item_at_hand() {
	let (mut s, ..) = build_sample_state();
	assert!(!s.close_when_done() && !s.may_close());
	let meter = beside(&mut s.job, "cleanup");
	s.phase = AppPhase::Executing;
	assert!(s.close_when_done() && !s.may_close());
	assert!(meter.scan.cancelled.load(Relaxed));
	s.job = None;
	s.phase = AppPhase::Ready;
	assert!(s.may_close());
}

#[test]
fn history_shows_the_time_of_the_users_clock() {
	use super::super::persistence::format_timestamp_compact;
	let shown = format_timestamp_compact(1_798_273_080);
	let local = chrono::NaiveDateTime::parse_from_str(&shown, "%Y-%m-%d %H:%M").unwrap();
	let offset = chrono::DateTime::from_timestamp(1_798_273_080, 0)
		.unwrap()
		.with_timezone(&chrono::Local)
		.offset()
		.local_minus_utc();
	assert_eq!(local.and_utc().timestamp(), 1_798_273_080 + i64::from(offset));
}

/// A project built today, with 2 GiB of incremental caches and 3 GiB of dependencies, 1 GiB of them old versions.
fn project_in_use() -> (State, Arc<Data>, Id, Id, Id) {
	let now = current_unix_secs();
	let mut t = ArenaTree::with_capacity(16);
	t.root_path = "C:/workspace/in-use".into();
	t.scanned_at_unix_secs = now;
	let root = t.add_node(Id::NONE, "in-use", 0, 0, now, Flags::IS_DIR);
	t.add_node(root, "Cargo.toml", 512, 4096, now, Flags::default());
	let target = t.add_node(root, "target", 0, 0, now, Flags::IS_DIR);
	let debug = t.add_node(target, "debug", 0, 0, now, Flags::IS_DIR);
	t.add_node(debug, ".cargo-lock", 0, 0, now, Flags::default());
	let inc = t.add_node(debug, "incremental", 0, 0, now, Flags::IS_DIR);
	t.add_node(inc, "dep-graph.bin", 2 << 30, 2 << 30, now, Flags::default());
	let build = t.add_node(debug, "build", 0, 0, now, Flags::IS_DIR);
	t.add_node(build, "a.rlib", 3 << 30, 3 << 30, now, Flags::default());
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(now, ColdDataPolicy::default());
	let d = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));
	(s, d, target, inc, build)
}

#[test]
fn a_project_in_use_offers_old_versions_once_they_are_known() {
	let (mut s, d, target, inc, build) = project_in_use();
	let plan = tidy::trim_plan(&d, target);
	assert!(s.scope_is_pending(&d, &plan), "nothing is offered before the notes were read");

	let found = OldBuilds {
		folders: vec![(build, 1 << 30, 4)],
	};
	s.finish(Ok(Output::OldBuilds(d.clone(), target, found)));
	assert!(!s.scope_is_pending(&d, &plan));
	assert_eq!(s.rust_scope(&plan), 0);

	let index = d.insights.iter().position(|i| i.node == Some(target)).unwrap();
	let chosen = |s: &State| {
		let mut items: Vec<_> = s.basket.items().iter().map(|i| (i.node, i.action.clone())).collect();
		items.sort_by_key(|i| i.0.0);
		(items, s.staged_total_bytes)
	};
	s.stage_rust(&d, target, 0).unwrap();
	assert_eq!(chosen(&s), (vec![(build, PlannedAction::RemoveOldBuilds)], 1 << 30));

	// What is in the Basket follows the level, and its amount is the one the row shows.
	s.pick_scope(target, 1);
	let both = vec![(inc, PlannedAction::MoveToTrash), (build, PlannedAction::RemoveOldBuilds)];
	assert_eq!(chosen(&s), (both, 3 << 30));
	assert_eq!(s.scope_pick(&d, &plan, 1).bytes(), 3 << 30);
	s.pick_scope(target, 2);
	assert_eq!(s.staged_total_bytes, 5 << 30);
	assert!(s.basket.items().iter().all(|i| i.action == PlannedAction::MoveToTrash));

	// Without anything in the Basket, picking a level only changes the offer.
	s.basket = CleanupBasket::new();
	s.refresh_basket_visuals();
	s.pick_scope(target, 1);
	assert_eq!(s.basket.items(), []);
	assert_eq!(s.rust_scope(&plan), 1);

	// `増えた所` leads to the same row.
	assert_eq!(s.suggestions_for(&d, Id(0)), [index]);
	assert_eq!(s.suggestions_for(&d, inc), [index]);
	s.review_from_disc(inc);
	assert_eq!((s.active_tab, s.selected_insight), (WorkspaceTab::Suggestions, Some(index)));
}

#[test]
fn what_is_left_out_in_bulk_is_said() {
	let base = test_dir().join(format!("unstorage-in-use-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&base);
	std::fs::create_dir_all(base.join("target/debug/incremental")).unwrap();
	let (_, d, target, ..) = project_in_use();
	let mut tree = (*d.t).clone();
	tree.root_path = base.to_string_lossy().into_owned();
	let d = Arc::new(Data::new(Arc::new(tree), None, &Meter::default()).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));

	s.add_all_safe_to_basket();
	assert_eq!(s.basket.items(), []);
	assert_eq!(s.notice, i18n::fmt(Msg::NoticeLeftInUseFmt, &[("n", "1")]));

	// Known to have no old versions, the incremental caches are the gentlest level left.
	s.finish(Ok(Output::OldBuilds(d, target, OldBuilds::default())));
	s.add_all_safe_to_basket();
	assert_eq!(s.staged_total_bytes, 2 << 30);
	let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_virtual_disk_is_shrunk_rather_than_picked_with_one_key() {
	let (s, _, _, target, _, slack, ..) = build_sample_state();
	let d = s.data.clone().unwrap();
	let disk = d.t.parent[slack.0 as usize];
	assert!(!s.may_check(&d, disk));
	assert_eq!(s.disc_basket_button(&d, disk), None);
	assert!(s.may_check(&d, target));
	let step = State::shrink_suggestion(&d, disk).unwrap();
	assert_eq!(d.insights[step].node, Some(slack));
	assert_eq!(State::shrink_suggestion(&d, target), None);

	// Not opened yet, it is a plain file.
	let mut t = ArenaTree::with_capacity(4);
	let root = t.add_node(Id::NONE, "C:/", 0, 0, 0, Flags::IS_DIR);
	let file = t.add_node(root, "Ext4.VHDX", 1 << 30, 1 << 30, 0, Flags::default());
	t.rollup_subtree_sizes();
	let d = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));
	assert!(!s.may_check(&d, file));
	assert_eq!(s.disc_basket_button(&d, file), None);
}

#[test]
fn temporary_files_in_use_can_be_seen_but_not_picked() {
	const GIB: u64 = 1 << 30;
	let now = 1_800_000_000;
	let old = now - 30 * 86_400;
	let mut t = ArenaTree::with_capacity(16);
	t.root_path = "C:/Users/workspace_user".into();
	t.scanned_at_unix_secs = now;
	let root = t.add_node(Id::NONE, "workspace_user", 0, 0, old, Flags::IS_DIR);
	let app_data = t.add_node(root, "AppData", 0, 0, old, Flags::IS_DIR);
	let local = t.add_node(app_data, "Local", 0, 0, old, Flags::IS_DIR);
	let temp = t.add_node(local, "Temp", 0, 0, old, Flags::IS_DIR);
	let tool = t.add_node(temp, "tool", 0, 0, old, Flags::IS_DIR);
	let live = t.add_node(tool, "live", 0, 0, old, Flags::IS_DIR);
	t.add_node(live, "a.bin", 30 * GIB, 30 * GIB, now - 60, Flags::default());
	let done = t.add_node(tool, "done", 0, 0, old, Flags::IS_DIR);
	t.add_node(done, "b.bin", GIB, GIB, old, Flags::default());
	let busy = t.add_node(temp, "busy.tmp", 9 * GIB, 9 * GIB, now - 60, Flags::default());
	let idle = t.add_node(temp, "idle.tmp", 2 * GIB, 2 * GIB, old, Flags::default());
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(now, ColdDataPolicy::default());
	let d = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));

	let ins = d.insights.iter().find(|i| i.node == Some(temp)).unwrap();
	assert_eq!((ins.allocated_bytes, ins.reclaimable_bytes), (42 * GIB, 3 * GIB));
	assert_eq!(State::insight_inline_children(&d, ins), [idle, tool, busy]);
	assert!(!s.may_check(&d, live) && !s.may_check(&d, busy));
	let moves = |s: &State, n| s.capabilities(&d, n).can_stage_archive;
	assert!(!moves(&s, tool) && moves(&s, done));
	assert_eq!(s.stage_single_for_delete(&d, tool), Ok(GIB));
	assert_eq!(s.staged_total_bytes, GIB);
	assert!(s.stage_single_for_delete(&d, live).is_err());

	// After the cleanup the rest is still there, and nothing more can go.
	s.cleaned_nodes.extend(idle_temp_parts(&d.t, tool).unwrap());
	assert!(s.is_used_up(&d, tool) && !s.is_node_cleaned(live) && !s.is_used_up(&d, temp));
}

const GIB: u64 = 1 << 30;
const SCANNED: i64 = 1_800_000_000;
const LONG_AGO: i64 = SCANNED - 30 * 86_400;

/// Adds `path` below the root, with folders as needed. A path that ends in `/` is a folder.
fn put(t: &mut ArenaTree, path: &str, bytes: u64, at: i64) -> Id {
	let mut node = Id(0);
	let names: Vec<&str> = path.split('/').collect();
	for (i, name) in names.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
		let known = t.children_of(node).find(|&c| t.node_name(c) == *name);
		let last = i + 1 == names.len();
		let (size, flags) = if last { (bytes, Flags::default()) } else { (0, Flags::IS_DIR) };
		node = known.unwrap_or_else(|| t.add_node(node, name, size, size, at, flags));
	}
	node
}

pub(super) fn opened(root: &str, build: impl FnOnce(&mut ArenaTree)) -> (Arc<Data>, State) {
	let mut t = ArenaTree::with_capacity(32);
	t.root_path = root.into();
	t.scanned_at_unix_secs = SCANNED;
	t.add_node(Id::NONE, root, 0, 0, LONG_AGO, Flags::IS_DIR);
	build(&mut t);
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(SCANNED, ColdDataPolicy::default());
	let d = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));
	(d, s)
}

#[test]
fn homes_are_protected_wherever_the_scan_began() {
	for (root, below) in [("C:/", "Users/someone/"), ("C:/Users", "someone/"), ("C:/Users/someone", "")] {
		let (d, s) = opened(root, |t| {
			for name in ["AppData", "Documents", "Desktop"] {
				put(t, &format!("{below}{name}/inner/a.bin"), 9, LONG_AGO);
			}
		});
		for name in ["AppData", "Documents", "Desktop"] {
			let node = d.t.resolve_subpath(&format!("{below}{name}")).unwrap();
			assert!(!s.may_check(&d, node), "{root} {name}");
		}
		assert!(s.may_check(&d, d.t.resolve_subpath(&format!("{below}Documents/inner")).unwrap()));
	}
}

#[test]
fn a_folder_of_other_things_gives_only_what_can_go() {
	let (d, mut s) = opened("C:/", |t| {
		put(t, "work/app/Cargo.toml", 4096, LONG_AGO);
		put(t, "work/app/src/mine.psd", 5 * GIB, LONG_AGO);
		put(t, "work/app/target/debug/.cargo-lock", 0, LONG_AGO);
		put(t, "work/app/target/debug/deps/liba-0123456789abcdef.rlib", 3 * GIB, LONG_AGO);
		put(t, "work/app/target/debug/my-save.dat", GIB, LONG_AGO);
	});
	let at = |p: &str| d.t.resolve_subpath(p).unwrap();
	let deps = at("work/app/target/debug/deps");

	// What somebody put next to Cargo's own files stays, also when the profile is picked.
	let debug = at("work/app/target/debug");
	assert!(s.has_parts_to_tidy(&d, debug));
	assert_eq!(
		s.disc_basket_button(&d, debug),
		Some((Action::ToggleCheck(debug), Msg::ListPutPartsBtn))
	);
	s.stage_parts(&d, debug);
	assert_eq!(s.basket.items().iter().map(|i| i.node).collect::<Vec<_>>(), [deps]);

	// Taking the whole profile by force is refused before anything runs.
	let mut whole = CleanupBasket::new();
	let candidate = StagedCandidate {
		node: debug,
		action: PlannedAction::MoveToTrash,
		reclaimable_bytes: 1,
		reason: String::new(),
		proposed_by_mcp: false,
	};
	whole.stage(&d.t, candidate).unwrap();
	let plan = preflight_cleanup_basket(&d.t, &whole, PreflightOptions::default());
	assert!(!plan.items[0].is_executable());

	// The project itself holds the source, so only the build output goes.
	s.basket = CleanupBasket::new();
	s.refresh_basket_visuals();
	let app = at("work/app");
	assert!(s.has_parts_to_tidy(&d, app) && !s.has_parts_to_tidy(&d, at("work/app/src")));
	assert_eq!(s.disc_basket_button(&d, app), Some((Action::StageWhole(app), Msg::CtxAddWhole)));
	let (added, _) = s.stage_remakes(&d, Some(app));
	assert!(added <= 3 * GIB, "{added}");
	assert!(
		s.basket
			.items()
			.iter()
			.all(|i| i.node != app && !d.t.is_ancestor(i.node, at("work/app/src"), true))
	);
	// All of it can still be chosen on purpose.
	s.stage_whole(&d, app);
	assert_eq!(s.basket.items().iter().map(|i| i.node).collect::<Vec<_>>(), [app]);
}

#[test]
fn a_busy_folder_for_temporary_files_keeps_every_part() {
	let (d, mut s) = opened("C:/Users/someone/AppData/Local", |t| {
		put(t, "Temp/app/lock", 1, SCANNED - 60);
		put(t, "Temp/app/data/old.bin", GIB, LONG_AGO);
		put(t, "Temp/done/a.bin", GIB, LONG_AGO);
	});
	let at = |p: &str| d.t.resolve_subpath(p).unwrap();
	for busy in ["Temp/app", "Temp/app/data", "Temp/app/data/old.bin"] {
		assert!(!s.may_check(&d, at(busy)), "{busy}");
		assert!(s.stage_single_for_delete(&d, at(busy)).is_err(), "{busy}");
	}
	s.stage_single_for_delete(&d, at("Temp")).unwrap();
	let plan = preflight_cleanup_basket(&d.t, &s.basket, PreflightOptions::default());
	assert_eq!(plan.items[0].projected_bytes, GIB);
	let mut found = plan;
	found.items[0].issues.clear();
	for script in [found.render_powershell_script(false), found.render_posix_sh_script(false)] {
		assert!(script.contains("[IN THE APP ONLY]"));
		assert!(!script.contains("DeleteDirectory(") && !script.contains("gio trash --"), "{script}");
	}
}

#[test]
fn a_project_in_use_is_not_taken_in_bulk_when_only_a_full_build_would_bring_it_back() {
	let (d, mut s) = opened("C:/", |t| {
		put(t, "work/app/Cargo.toml", 4096, SCANNED);
		put(t, "work/app/target/debug/.cargo-lock", 0, SCANNED);
		put(t, "work/app/target/debug/deps/liba-0123456789abcdef.rlib", 3 * GIB, SCANNED);
	});
	let target = d.t.resolve_subpath("work/app/target").unwrap();
	let deps = d.t.resolve_subpath("work/app/target/debug/deps").unwrap();
	s.old_builds.insert(target, Some(OldBuilds::default()));
	let plan = tidy::trim_plan(&d, target);
	assert!(!s.scope_is_pending(&d, &plan) && s.scope_is_costly(&plan));
	assert_eq!(s.stage_remakes(&d, None).0, 0);

	// A part that moves to another drive is not swapped for a level of the same project.
	let action = PlannedAction::MoveToArchive {
		destination_root: "D:/archive".into(),
	};
	let candidate = StagedCandidate {
		node: deps,
		action: action.clone(),
		reclaimable_bytes: 3 * GIB,
		reason: String::new(),
		proposed_by_mcp: false,
	};
	s.basket.stage(&d.t, candidate).unwrap();
	s.refresh_basket_visuals();
	s.pick_scope(target, 2);
	assert_eq!(s.basket.items().iter().map(|i| &i.action).collect::<Vec<_>>(), [&action]);
	assert_eq!(s.notice, i18n::msg(Msg::NoticeMovesElsewhere));
}

#[test]
fn paths_below_the_root_of_a_file_system_stay_absolute() {
	let mut t = ArenaTree::with_capacity(4);
	t.root_path = "/".into();
	let root = t.add_node(Id::NONE, "/", 0, 0, LONG_AGO, Flags::IS_DIR);
	let file = put(&mut t, "srv/x", 1, LONG_AGO);
	assert_eq!((t.node_path(root), t.node_path(file)), ("/".to_owned(), "/srv/x".to_owned()));
}

#[test]
fn a_report_names_every_amount_and_calls_nothing_done_that_is_not() {
	let run = |freed, held, archived, wsl_trash| RunAmounts {
		freed,
		held,
		archived,
		wsl_trash,
	};
	let moved = run(0, 0, 5 << 30, 0).headline(1, 0);
	assert!(moved.contains(&size(5 << 30)) && !moved.contains(&size(0)), "{moved}");
	let partly = run(0, 0, 5 << 30, 0).headline(0, 1);
	assert!(
		partly.contains(i18n::msg(Msg::ReportPartlyDone)) && partly.contains(&size(5 << 30)),
		"{partly}"
	);
	let nothing = run(0, 0, 0, 0).headline(0, 2);
	assert_eq!(nothing, i18n::fmt(Msg::ReportFailedFmt, &[("fail", "2")]));
	assert_eq!(run(0, 1 << 30, 0, 2 << 30).parts().len(), 2);
	assert_eq!(run(0, 0, 0, 2 << 30).short(), format!("→ {}", size(2 << 30)));
	assert_eq!(run(3 << 30, 0, 0, 2 << 30).short(), format!("+{}", size(3 << 30)));

	let refused = release_notice(&ReleaseReport::default(), &["cannot be read".to_owned()]);
	assert!(refused.contains("cannot be read") && !refused.contains(&size(0)), "{refused}");
}

#[test]
fn disk_offers_the_selected_file_or_folder_without_a_suggestion() {
	let (d, mut s) = opened("C:/workspace", |t| {
		put(t, "photos/mountains.raw", 8 * GIB, LONG_AGO);
		put(t, "archive.iso", 12 * GIB, LONG_AGO);
		put(t, ".git/objects/pack", GIB, LONG_AGO);
	});
	s.active_tab = WorkspaceTab::Disk;
	s.live_vol_total_override = Some(22 * GIB);
	s.live_free_bytes_override = Some(GIB);
	assert!(s.needs_room(&d));
	assert_eq!(s.disc_basket_button(&d, Id(0)), None);
	assert_eq!(s.disc_basket_button(&d, d.t.resolve_subpath(".git/objects/pack").unwrap()), None);
	for path in ["photos", "archive.iso"] {
		let n = d.t.resolve_subpath(path).unwrap();
		assert_eq!(s.suggestions_for(&d, n), [] as [usize; 0]);
		assert_eq!(s.disc_basket_button(&d, n), Some((Action::ToggleCheck(n), Msg::ListPutInBtn)));
		s.disc.pick(n);
		if let Ok(mut fonts) = Fonts::system() {
			let mut pixels = vec![0; 1080 * 620];
			let mut c = Canvas::new(&mut pixels, 1080, 1., &mut fonts).unwrap();
			s.draw(&mut c, 1080., 620., 1.);
			assert_hits_valid(&s, 1080., 620., 1., path);
			assert!(s.hits.iter().any(|(_, a)| *a == Action::DiscPick(n)));
			assert!(s.hits.iter().any(|(_, a)| *a == Action::ToggleCheck(n)));
			assert!(s.hits.iter().any(|(_, a)| *a == Action::List(Listing::Files)));
		}
		s.stage_whole(&d, n);
		assert_eq!(s.disc_basket_button(&d, n), Some((Action::ToggleCheck(n), Msg::ListTakeOutBtn)));
	}
	assert_eq!(s.staged_total_bytes, 20 * GIB);
	assert_eq!(s.basket.items().len(), 2);
}

#[test]
fn protection_filter_composes_with_file_search() {
	let (d, _) = opened("C:/workspace", |t| {
		put(t, "repo/.git/objects/item.bin", GIB, SCANNED);
		put(t, "repo/report.bin", GIB, SCANNED);
	});
	let names = |q| {
		d.search(q, 1, true, &Meter::default())
			.unwrap()
			.into_iter()
			.map(|n| d.name(n).to_owned())
			.collect::<Vec<_>>()
	};
	assert_eq!(names("ext:bin protected:yes"), ["item.bin"]);
	assert_eq!(names("ext:bin protected:no"), ["report.bin"]);
	assert!(filters::Filters::parse("protected:yes protected:no").is_err());
	assert!(filters::Filters::parse("protected:maybe").is_err());
}
#[test]
fn filters_combine_extension_name_allocated_size_and_local_calendar_dates() {
	use chrono::TimeZone;
	let day = chrono::Local.with_ymd_and_hms(2026, 3, 10, 0, 0, 0).earliest().unwrap().timestamp();
	let (d, mut s) = opened("C:/workspace", |t| {
		put(t, "Run 1.ZIP", GIB, day);
		put(t, "run 2.7z", 2 * GIB, day + 1);
		put(t, "run 3.mp4", GIB, day);
		put(t, "run 4.zip", GIB, day - 1);
		put(t, "run 5.zip", GIB - 1, day);
		put(t, "run 6.zip", GIB, 0);
		put(t, "run 7.zip/child", GIB, day);
		put(t, "other.zip", GIB, day);
	});
	let search = |q| d.search(q, 1, true, &Meter::default());
	let rows = search("run ext:zip,7Z min:1GiB max:2GiB since:2026-03-10 before:2026-03-11").unwrap();
	assert_eq!(rows.iter().map(|&n| d.name(n)).collect::<Vec<_>>(), ["run 2.7z", "Run 1.ZIP"]);
	assert_eq!(search("before:2026-03-10").unwrap().len(), 1);
	assert_eq!(search("Run 1").unwrap().len(), 1);
	for q in [
		"min:2GiB max:1GB",
		"min:18446744073709551615TiB",
		"before:2025-02-29",
		"ext:",
		"since:2026-03-10 before:2026-03-10",
	] {
		assert!(search(q).is_err(), "{q}");
	}
	s.filter_preset("min:1GiB");
	s.filter_preset("ext:zip");
	s.filter_preset("min:100MiB");
	assert_eq!(s.input.value(), "ext:zip min:100MiB");
}

#[test]
fn ranges_and_toggles_use_visible_order_and_never_count_children_twice() {
	let (d, mut s) = opened("C:/workspace", |t| {
		put(t, "work/recording.mp4", 8 * GIB, LONG_AGO);
		put(t, "work/notes.txt", GIB, LONG_AGO);
		put(t, "copy.zip", 4 * GIB, LONG_AGO);
		put(t, ".git/log", 2 * GIB, LONG_AGO);
		put(t, "ext4.vhdx", GIB, LONG_AGO);
	});
	let at = |p: &str| d.t.resolve_subpath(p).unwrap();
	let folder = at("work");
	let file = at("work/recording.mp4");
	let zip = at("copy.zip");
	s.toggle(folder);
	s.select_row(folder, false, false);
	s.select_row(zip, false, true);
	assert_eq!(s.selection.many.len(), 4);
	s.select_row(file, true, false);
	assert!(!s.selection.many.contains(&file));
	s.select_row(file, true, false);
	s.select_row(at(".git"), true, false);
	s.select_row(at("ext4.vhdx"), true, false);
	s.batch(true);
	assert_eq!(s.basket.items().len(), 2);
	assert_eq!(s.staged_total_bytes, 13 * GIB);
	assert_eq!(s.estimate.gains(false), (0, 13 * GIB));
	s.batch(true);
	assert_eq!(s.basket.items().len(), 2);
	s.batch(false);
	assert_eq!(s.staged_total_bytes, 0);
	s.toggle(folder);
	assert_eq!(s.selection.many.len(), 0);
}

#[test]
fn release_estimates_separate_guest_bytes_and_ignore_blocked_items() {
	let (mut s, _, _, _, _, slack, _, guest) = build_sample_state();
	let d = s.data.clone().unwrap();
	let file = d.t.resolve_subpath("Cargo.toml").unwrap();
	let mut estimate = recovery::Estimate::default();
	estimate.add(
		&PlannedAction::MoveToArchive {
			destination_root: "R:/archive".into(),
		},
		10,
		false,
	);
	estimate.add(&PlannedAction::MoveToTrash, 50, false);
	estimate.add(&PlannedAction::RemoveOldBuilds, 3, false);
	estimate.add(&PlannedAction::MoveToTrash, 60, true);
	estimate.add(&PlannedAction::CompactVhdxSlack, 8, true);
	assert_eq!(estimate.gains(false), (18, 53));
	assert_eq!(estimate.gains(true), (71, 0));
	for node in [file, guest, slack] {
		s.stage_whole(&d, node);
	}
	let mut plan = s.ensure_validated_plan().unwrap();
	assert_eq!(plan.items.len(), 3);
	for item in &mut plan.items {
		item.issues.clear();
	}
	let approved = recovery::Estimate::executable(&plan);
	assert_eq!(approved.gains(false), (5_000_000_000, 4096));
	plan.items
		.iter_mut()
		.find(|i| i.node == file)
		.unwrap()
		.issues
		.push(unstorage_core::plan::PlanIssue {
			kind: unstorage_core::plan::PlanIssueKind::MissingOnDisk,
			severity: unstorage_core::plan::PlanIssueSeverity::Blocker,
			message: String::new(),
		});
	assert_eq!(recovery::Estimate::executable(&plan).gains(false), (5_000_000_000, 0));
}

#[test]
fn combined_view_tracks_the_tree_and_preserves_row_actions() {
	let (d, mut s) = opened("C:/workspace", |t| {
		put(t, "Travel/landscape.mp4", 8 * GIB, LONG_AGO);
		put(t, "Travel/images.zip", 2 * GIB, LONG_AGO);
		put(t, "archive.7z", 5 * GIB, LONG_AGO);
		put(t, "music.wav", GIB, LONG_AGO);
	});
	let Ok(mut fonts) = Fonts::system() else { return };
	s.active_tab = WorkspaceTab::Explorer;
	let folder = d.t.resolve_subpath("Travel").unwrap();
	let movie = d.t.resolve_subpath("Travel/landscape.mp4").unwrap();
	let zip = d.t.resolve_subpath("Travel/images.zip").unwrap();
	s.show_in_folders(movie);
	s.select_row(zip, true, false);
	s.batch(true);
	for (w, h) in [(1080, 620), (1420, 854)] {
		for step in 0..4 {
			match step {
				1 => s.editing = Some(Action::Find),
				2 => {
					s.editing = None;
					s.active_tab = WorkspaceTab::Basket;
				}
				3 => {
					s.active_tab = WorkspaceTab::Explorer;
					s.select_row(movie, false, false);
				}
				_ => {}
			}
			let mut pixels = vec![0; w * h];
			let mut c = Canvas::new(&mut pixels, w, 1., &mut fonts).unwrap();
			s.draw(&mut c, w as f32, h as f32, 1.);
			assert_hits_valid(&s, w as f32, h as f32, 1., "combined");
			if step == 0 {
				assert_eq!(s.tree_disc.root(), folder);
				assert_eq!(s.disc.root(), Id(0));
				assert!(s.hits.iter().any(|(_, a)| *a == Action::ToggleSplit));
			}
			if step == 1 {
				assert!(s.hits.iter().any(|(_, a)| matches!(a, Action::FilterPreset(_))));
			}
			if step == 3 {
				s.split = false;
				s.draw(&mut c, w as f32, h as f32, 1.);
				assert_hits_valid(&s, w as f32, h as f32, 1., "tree alone");
				s.split = true;
			}
		}
	}
}

#[test]
fn saved_theme_ids_and_system_tracking_preserve_storage_colors() {
	let mut s = State::default();
	for (id, theme, colors) in [
		(0, Theme::AnnularEclipse, (0x009c_b9f2, 0x00ff_8f8f, 0x006e_e7c8)),
		(1, Theme::LunarEclipse, (0x00c3_adff, 0x00ff_adbf, 0x0076_ecc4)),
		(2, Theme::MidnightSun, (0x003f_68a8, 0x00a6_2c4d, 0x0015_7a5e)),
	] {
		s.apply_loaded_settings(AppSettings {
			theme: id,
			..s.current_settings()
		});
		for light in [false, true] {
			s.os_light = light;
			assert_eq!(s.effective_theme(), theme);
			assert_eq!(s.current_settings().theme, id);
		}
		let p = draw::Palette::for_theme(theme);
		assert_eq!((p.blue, p.rose, p.mint), colors);
		assert_eq!(p.bg, theme.atmosphere().base);
		assert_eq!(p.accent, theme.craft().selection_bar);
	}
	s.apply_loaded_settings(AppSettings {
		theme: 3,
		..s.current_settings()
	});
	for (light, expected) in [(true, Theme::MidnightSun), (false, Theme::AnnularEclipse)] {
		s.os_light = light;
		assert_eq!(s.effective_theme(), expected);
		assert_eq!(s.current_settings().theme, 3);
	}
}

#[test]
#[ignore = "release-mode measurement with synthetic scan trees"]
fn large_file_listing_measurements() {
	for count in [3_000_000usize, 6_000_000] {
		let mut t = ArenaTree::with_capacity(count + 10000);
		t.root_path = "C:/workspace".into();
		let root = t.add_node(Id::NONE, "workspace", 0, 0, LONG_AGO, Flags::IS_DIR);
		let names: Vec<_> = (0..1000).map(|i| format!("f{i}.{}", ["mp4", "zip", "txt", "wav"][i % 4])).collect();
		for k in 0..count / 1000 {
			let folder = t.add_node(root, &format!("folder{k}"), 0, 0, LONG_AGO, Flags::IS_DIR);
			for (j, name) in names.iter().enumerate() {
				let bytes = ((k * 1000 + j) as u64 * 104_729) % 10_000_019 + 1;
				t.add_node(folder, name, bytes, bytes, LONG_AGO, Flags::default());
			}
		}
		t.rollup_subtree_sizes();
		let m = Meter::default();
		let d = Data::new(Arc::new(t), None, &m).unwrap();
		library::measure(&d, count);
		let start = Instant::now();
		let mut old: Vec<_> = (1..d.t.len())
			.filter_map(|i| u32::try_from(i).ok().map(Id))
			.filter(|&n| breakdown::is_file(&d, n))
			.collect();
		let peak = old.capacity() * std::mem::size_of::<Id>();
		old.select_nth_unstable_by_key(1000, |n| std::cmp::Reverse(d.t.allocated_bytes[n.0 as usize]));
		old.truncate(1000);
		d.order(&mut old, list::BY_SIZE, true);
		let baseline = start.elapsed();
		let start = Instant::now();
		let mut rows = d.largest_files(root, 1000, list::BY_SIZE, true);
		let rank = start.elapsed();
		assert_eq!(rows, old);
		let start = Instant::now();
		d.order(&mut rows, 0, false);
		let sort = start.elapsed();
		let start = Instant::now();
		let summary = breakdown::Summary::build(&d, root, false, &m).unwrap();
		assert_eq!(summary.len(), 4);
		let current = rows.capacity() * std::mem::size_of::<Id>();
		println!(
			"{count} files: baseline {baseline:?}, rank {rank:?}, re-sort {sort:?}, groups {:?}, candidate bytes {peak} -> {current}",
			start.elapsed()
		);
	}
}

#[test]
fn scope_search_returns_to_groups_without_losing_the_folder() {
	let (d, mut s) = opened("C:/workspace", |t| {
		put(t, "video/day/clip.MP4", GIB, LONG_AGO);
		put(t, "video/clip.mp4", 16, LONG_AGO);
		put(t, "video/music.wav", 2 * GIB, LONG_AGO);
		put(t, "else/clip.mp4", 4 * GIB, LONG_AGO);
	});
	let root = d.t.resolve_subpath("video").unwrap();
	let m = Meter::default();
	let summary = breakdown::Summary::build(&d, root, false, &m).unwrap();
	assert_eq!(summary.len(), 2);
	let scope = summary.scope(1).unwrap();
	let files = d.search_in("min:1GiB", list::BY_SIZE, true, &m, &scope).unwrap();
	assert_eq!(files, [d.t.resolve_subpath("video/day/clip.MP4").unwrap()]);
	s.finish(Ok(Output::Groups(summary)));
	s.finish(Ok(Output::Rows(files, "min:1GiB".into(), list::BY_SIZE, true, scope)));
	assert_eq!(s.current_scope().root, root);
	let scope = s.current_scope();
	let rows = d.search_in("", 1, true, &m, &scope).unwrap();
	s.finish(Ok(Output::Rows(rows.clone(), String::new(), 1, true, scope)));
	s.select_row(rows[0], false, false);
	s.select_row(rows[1], true, false);
	s.finish(Ok(Output::Sorted(vec![rows[1], rows[0]], 1, false)));
	assert_eq!(s.selection.many.len(), 2);
	s.leave_list();
	assert_eq!(s.listing, Listing::Groups);
	s.leave_list();
	assert_eq!(s.listing, Listing::FilesIn(root));
	assert_eq!(s.rows.len(), 3);
}

#[test]
fn targets_and_remaining_items_use_the_current_volume() {
	assert_eq!(recovery::parse_goal(" 2 ", 3 * GIB), Ok(Some(2 * GIB)));
	assert_eq!(recovery::parse_goal("500 MB", GIB), Ok(Some(500_000_000)));
	assert_eq!(recovery::parse_goal("", GIB), Ok(None));
	for v in ["-10", "0", "2GiB", "1 2", "18446744073709551615 TiB"] {
		assert!(recovery::parse_goal(v, GIB).is_err());
	}
	let (d, mut s) = opened("C:/workspace", |t| {
		put(t, "a/b.wav", GIB, LONG_AGO);
		put(t, "outside.wav", 2 * GIB, LONG_AGO);
	});
	let n = d.t.resolve_subpath("a/b.wav").unwrap();
	s.last_exec_errors.insert(n, "busy".into());
	s.show_listing(Listing::Remaining);
	assert_eq!(s.rows, [n]);
	s.free_goal = Some(GIB);
	s.finish(Ok(Output::Tree(opened("D:/other", |_| {}).0)));
	assert_eq!(s.free_goal, None);
	assert!(s.last_exec_errors.is_empty() && s.listing == Listing::Folders);
}

#[test]
fn archive_first_destination_keeps_the_requested_item() {
	let (mut s, ..) = build_sample_state();
	s.archive_dest = None;
	let file = s.data.as_ref().unwrap().t.resolve_subpath("Cargo.toml").unwrap();
	s.stage_archive(file);
	assert!(s.editing.is_some() && s.basket.items().is_empty());
	s.accept_archive_dest("D:/Archive".into());
	assert_eq!(s.basket.items().len(), 1);
	assert_eq!(s.basket.items()[0].node, file);
}

#[test]
fn archive_destination_change_updates_both_rows_and_execution() {
	let (mut s, _, _, _, _, _, _, guest) = build_sample_state();
	let d = s.data.clone().unwrap();
	let file = d.t.resolve_subpath("Cargo.toml").unwrap();
	s.archive_dest = Some("D:/Archive".into());
	s.stage_archive(file);
	s.stage_archive(guest);
	assert_eq!(s.basket.items().len(), 2);
	let _ = s.ensure_validated_plan();
	s.editing = Some(Action::EditArchiveDest);
	s.accept_archive_dest("E:/Archive".into());
	let expected = PlannedAction::MoveToArchive {
		destination_root: "E:/Archive".into(),
	};
	assert_eq!(s.staged_action_for(file), Some(&expected));
	assert!(s.ensure_validated_plan().unwrap().items.iter().all(|i| i.action == expected));
}

#[test]
fn archive_changes_keep_unrelated_items_and_cancel_drops_the_request() {
	let (d, mut s) = opened("C:/workspace", |t| {
		put(t, "photos/a.jpg", 30000, LONG_AGO);
		put(t, "letters/note.pdf", 100, LONG_AGO);
	});
	let photo = d.t.resolve_subpath("photos/a.jpg").unwrap();
	let note = d.t.resolve_subpath("letters/note.pdf").unwrap();
	s.stage_whole(&d, note);
	s.archive_dest = None;
	s.stage_archive(photo);
	s.editing = None;
	s.editing = Some(Action::EditArchiveDest);
	s.accept_archive_dest("D:/Archive".into());
	assert_eq!(s.basket.items().len(), 1);
	assert_eq!(s.staged_action_for(note), Some(&PlannedAction::MoveToTrash));
	s.stage_archive(photo);
	s.editing = Some(Action::EditArchiveDest);
	s.accept_archive_dest("E:/Archive".into());
	assert_eq!(s.staged_action_for(note), Some(&PlannedAction::MoveToTrash));
	assert_eq!(
		s.staged_action_for(photo),
		Some(&PlannedAction::MoveToArchive {
			destination_root: "E:/Archive".into()
		})
	);
}

#[test]
fn alternatives_keep_size_and_name_together() {
	let (s, ..) = build_sample_state();
	let d = s.data.unwrap();
	let m = Meter::default();
	let rows = d.search("ext:exe min:1GiB || ext:toml max:10KiB", 1, true, &m).unwrap();
	assert_eq!(rows.len(), 1);
	assert_eq!(d.name(rows[0]), "Cargo.toml");
	assert!(filters::Filters::parse("kana:あぷり and:版").unwrap().matches_name("アプリ新版"));
	assert!(!filters::Filters::parse("kana:あぷり and:版").unwrap().matches_name("アプリ"));
}
#[test]
fn invert_stays_in_the_table() {
	let (mut s, bin, obj, target, ..) = build_sample_state();
	s.active_tab = WorkspaceTab::Explorer;
	s.listing = Listing::Folders;
	s.rows = vec![bin, obj, target];
	s.selected = Some(obj);
	s.invert_visible();
	assert_eq!(s.selection.many, HashSet::from([bin, target]));
	s.invert_visible();
	assert_eq!(s.selected, Some(obj));
	assert!(s.selection.many.is_empty());
}

#[test]
fn merged_sort_matches_single_sort_and_stops_when_cancelled() {
	let mut rows: Vec<_> = (0..400_003u32).map(|i| Id(i.wrapping_mul(97_213) % 431_011)).collect();
	let mut expected = rows.clone();
	expected.sort_unstable_by_key(|id| id.0);
	let m = Meter::default();
	data::sort_checked(&mut rows, &m, |a, b| a.0.cmp(&b.0)).unwrap();
	assert_eq!(rows, expected);
	m.scan.cancelled.store(true, Relaxed);
	assert!(data::sort_checked(&mut rows, &m, |a, b| a.0.cmp(&b.0)).is_err());
}

#[test]
fn map_and_search_controls_fit_compact_window() {
	let (mut s, ..) = build_sample_state();
	let Ok(mut fonts) = Fonts::system() else { return };
	let mut pixels = vec![0; 1080 * 620];
	let mut check = |s: &mut State| {
		let mut c = Canvas::new(&mut pixels, 1080, 1., &mut fonts).unwrap();
		s.draw(&mut c, 1080., 620., 1.);
		assert_hits_valid(s, 1080., 620., 1., "map");
	};
	s.active_tab = WorkspaceTab::Disk;
	s.atlas.map = true;
	check(&mut s);
	assert!(s.hits.iter().any(|(_, a)| matches!(a, Action::DiscPick(_))));
	for depth in 0..3 {
		s.atlas.depth = depth;
		for color in 0..5 {
			s.atlas.color = color;
			check(&mut s);
		}
	}
	s.open_commands();
	check(&mut s);
	assert!(
		s.hits
			.iter()
			.all(|(_, a)| matches!(a, Action::RunCommand(_) | Action::Submit | Action::Close))
	);
	s.editing = None;
	s.atlas.full = true;
	check(&mut s);
	s.active_tab = WorkspaceTab::Explorer;
	s.split = true;
	s.show_listing(Listing::Folders);
	check(&mut s);
	let table = library::record_results(s.data.as_ref().unwrap(), "ext:bin,exe,toml".into(), &Meter::default()).unwrap();
	s.accept_quick_files(table);
	s.atlas.results = true;
	check(&mut s);
	assert!(s.hits.iter().any(|(b, a)| b.x < 300. && matches!(a, Action::Row(_))));
	s.atlas.map = false;
	check(&mut s);
	let (x, y, r) = s.atlas.ring.unwrap();
	assert!(matches!(s.hit(x + r * 0.7, y), Some(Action::Row(_))));
	s.editing = Some(Action::Find);
	check(&mut s);
	assert!(s.hits.iter().any(|(_, a)| *a == Action::Across));
}

#[test]
#[ignore = "Release-mode full-window CPU drawing benchmark, requires system fonts"]
fn measure_large_explorer() {
	use std::time::Instant;
	let mut t = ArenaTree::with_capacity(2_002_001);
	t.root_path = "D:/".into();
	t.scanned_at_unix_secs = 1_800_000_000;
	let root = t.add_node(Id::NONE, "D:/", 0, 0, 1, Flags::IS_DIR);
	let names: Vec<_> = (0..1000).map(|i| format!("photo{i}.jpg")).collect();
	for i in 0..2000 {
		let dir = t.add_node(root, &format!("album{i}"), 0, 0, 1, Flags::IS_DIR);
		for name in &names {
			t.add_node(dir, name, 4096, 4096, 1, Flags::default());
		}
	}
	t.rollup_subtree_sizes();
	let start = Instant::now();
	let d = Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap());
	let mut fonts = Fonts::system().unwrap();
	let mut s = State::default();
	s.finish(Ok(Output::Tree(d.clone())));
	s.active_tab = WorkspaceTab::Disk;
	s.atlas.map = true;
	s.atlas.depth = 2;
	let mut pixels = vec![0; 2130 * 1281];
	let mut frame = || {
		let mut c = Canvas::new(&mut pixels, 2130, 1.5, &mut fonts).unwrap();
		s.draw(&mut c, 1420., 854., 1.5);
		std::hint::black_box(&pixels);
	};
	frame();
	println!("2M tree to first frame {:?}", start.elapsed());
	let mut times = Vec::new();
	for _ in 0..40 {
		let start = Instant::now();
		frame();
		times.push(start.elapsed());
	}
	times.sort_unstable();
	println!("map p50 {:?} p95 {:?}", times[19], times[37]);
	let start = Instant::now();
	let hits = d.search("photo987.jpg", 0, false, &Meter::default()).unwrap();
	println!("search {:?}, {} matches", start.elapsed(), hits.len());
	assert_eq!(hits.len(), 2000);
}
#[test]
#[ignore = "Release-mode full-window CPU drawing benchmark, requires system fonts"]
fn measure_visual_tiers() {
	let mut t = ArenaTree::with_capacity(64);
	let now = 1_800_000_000;
	t.root_path = "D:/".into();
	t.scanned_at_unix_secs = now;
	t.volume_total_bytes = 512 * GIB;
	t.volume_free_bytes = 112 * GIB;
	let root = t.add_node(Id::NONE, "D:/", 0, 0, now, Flags::IS_DIR);
	let mut nodes = Vec::new();
	for (name, weight, files) in [
		("Videos", 112, ["Travel.mp4", "Live.mp4", "Studio.mp4"]),
		("Pictures", 88, ["Tokyo.jpg", "Winter.jpg", "Garden.jpg"]),
		("Projects", 64, ["Studio.zip", "Scene.zip", "Assets.zip"]),
		("Music", 48, ["Concert.wav", "Tracks.wav", "Piano.wav"]),
		("Downloads", 40, ["Media.zip", "Kit.zip", "Fonts.zip"]),
		("Documents", 24, ["Design.pdf", "Notes.pdf", "Guide.pdf"]),
		("Games", 16, ["Data.bin", "Audio.bin", "World.bin"]),
		("Backup", 8, ["April.zip", "May.zip", "June.zip"]),
	] {
		let folder = t.add_node(root, name, 0, 0, now, Flags::IS_DIR);
		nodes.push(folder);
		for (file, part) in files.into_iter().zip([4, 3, 1]) {
			let bytes = weight * GIB / 8 * part;
			t.add_node(folder, file, bytes, bytes, now, Flags::default());
		}
	}
	t.rollup_subtree_sizes();
	t.refine_semantic_categories(now, ColdDataPolicy::default());
	if let Some(path) = std::env::var_os("UNSTORAGE_BENCH_SAMPLE") {
		let mut file = std::fs::File::create_new(path).unwrap();
		unstorage_core::save_unsnap(&t, &mut file).unwrap();
	}
	i18n::set_pref_for_test(1);
	let mut fonts = Fonts::system().unwrap();
	let mut s = State::default();
	s.finish(Ok(Output::Tree(Arc::new(Data::new(Arc::new(t), None, &Meter::default()).unwrap()))));
	s.active_tab = WorkspaceTab::Disk;
	let mut pixels = vec![0_u32; 2130 * 1281];
	let mut draw = |s: &mut State| {
		let start = std::time::Instant::now();
		let mut c = Canvas::new(&mut pixels, 2130, 1.5, &mut fonts).unwrap();
		s.draw(&mut c, 1420., 854., 1.5);
		std::hint::black_box(&pixels);
		start.elapsed().as_secs_f64() * 1000.
	};
	for map in [false, true] {
		s.atlas.map = map;
		let mut hits = None;
		for theme in 0..3 {
			s.theme = theme;
			for tier in 1..=3 {
				s.visual_tier = tier;
				s.disc.pick(nodes[0]);
				s.hover = None;
				draw(&mut s);
				draw(&mut s);
				assert_eq!(&s.hits, hits.get_or_insert_with(|| s.hits.clone()));
				for mode in ["warm", "hover", "pick"] {
					s.hover = None;
					let mut times = Vec::new();
					for i in 0..40 {
						let node = nodes[(i + 1) % 2];
						if mode == "hover" {
							s.hover = Some(Action::DiscPick(node));
						} else if mode == "pick" {
							s.disc.pick(node);
						}
						times.push(draw(&mut s));
					}
					times.sort_by(f64::total_cmp);
					println!(
						"DRAW,{map},{theme},{tier},{mode},{:.3},{:.3}",
						f64::midpoint(times[19], times[20]),
						times[37]
					);
				}
			}
		}
	}
}

#[test]
fn offline_record_is_navigable_before_the_first_scan() {
	let Ok(mut fonts) = Fonts::system() else { return };
	let mut s = State::default();
	let mut t = ArenaTree::with_capacity(2);
	t.root_path = "D:/workspace".into();
	let root = t.add_node(Id::NONE, "workspace", 0, 0, 1, Flags::IS_DIR);
	let dir = t.add_node(root, "pictures", 0, 0, 1, Flags::IS_DIR);
	s.finish(Ok(Output::ArchiveView(Arc::new(t))));
	let mut pixels = vec![0; 1080 * 620];
	let mut c = Canvas::new(&mut pixels, 1080, 1., &mut fonts).unwrap();
	s.draw(&mut c, 1080., 620., 1.);
	assert!(
		s.hits
			.iter()
			.any(|(_, a)| matches!(a,Action::RunCommand(i) if s.desk.rows[*i].1==Action::Places(places::Op::Browse(dir,0))))
	);
	assert!(
		s.hits
			.iter()
			.all(|(_, a)| matches!(a, Action::RunCommand(_) | Action::Submit | Action::Close))
	);
}
