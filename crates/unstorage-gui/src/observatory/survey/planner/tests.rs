use super::super::tests::opened;
use super::*;
const MIB: u64 = 1 << 20;
fn sample() -> (Arc<Data>, State, Id, Id, Id) {
	let (d, s) = opened("C:/workspace", |t| {
		let folder = t.add_node(Id(0), "Downloads", 0, 0, 1, Flags::IS_DIR);
		t.add_node(folder, "movie.mp4", 5 * MIB, 4 * MIB, 1, Flags::default());
		t.add_node(folder, "new.pdf", MIB, MIB, t.scanned_at_unix_secs, Flags::default());
		t.add_node(folder, "online.jpg", 2 * MIB, 2 * MIB, 1, Flags::IS_CLOUD_PLACEHOLDER);
	});
	(d, s, Id(1), Id(2), Id(3))
}
fn pick(id: Id) -> Pick {
	Pick {
		id,
		bytes: 4 * MIB,
		demand: 5 * MIB,
		impact: Impact::Archive,
	}
}
#[test]
fn archive_counts_the_copy_and_limits_scope() {
	let (d, _, dir, movie, new) = sample();
	assert!(is_personal_file(&d, movie));
	for id in [dir, new, Id(4)] {
		assert!(!is_personal_file(&d, id));
	}
	let tree = &d.t;
	let choices = [pick(movie), pick(dir), pick(new)];
	let plan = |need, room| Plan::choose(tree, choices.into_iter(), need, room);
	assert!(plan(0, 10 * MIB).items.is_empty());
	assert!(plan(MIB, 4 * MIB).items.is_empty());
	assert_eq!(plan(MIB, 10 * MIB).gain, 4 * MIB);
	assert_eq!(plan(10 * MIB, 10 * MIB).gain, 8 * MIB);
	assert!(overlaps(tree, dir, &HashSet::from([movie])));
	assert!(overlaps(tree, movie, &HashSet::from([dir])));
	assert!(!overlaps(tree, movie, &HashSet::from([new])));
}
#[test]
fn regenerated_paths_require_a_completed_removal_and_a_later_scan() {
	let (d, _, _, id, _) = sample();
	let mut log = ExecutionLogEntry {
		timestamp_unix: d.t.scanned_at_unix_secs - 1,
		ok_count: 1,
		root_path: d.t.root_path.clone(),
		sample_paths: vec![d.path(id)],
		..ExecutionLogEntry::default()
	};
	let rows = |log: &ExecutionLogEntry| returned_paths(&d, std::slice::from_ref(log));
	assert_eq!(rows(&log), []);
	log.cleared_paths = vec![d.path(id), d.path(id)];
	assert_eq!(rows(&log), vec![(id, 4 * MIB)]);
	log.timestamp_unix += 1;
	assert_eq!(rows(&log), []);
}
#[test]
fn review_and_accept_are_separate_and_stale_choices_are_refused() {
	let (d, mut s, dir, movie, new) = sample();
	let goal = 8 * MIB;
	s.free_goal = Some(goal);
	s.list_direct_delete = Some(false);
	s.archive_dest = Some("D:/storage".into());
	let mut rebuild = pick(new);
	rebuild.demand = 0;
	rebuild.impact = Impact::Build;
	let o = Options {
		data: d.clone(),
		goal,
		free: 0,
		base: (MIB, MIB),
		direct: false,
		plans: [
			Plan::choose(&d.t, [rebuild].into_iter(), goal, 0),
			Plan::default(),
			Plan::choose(&d.t, [pick(movie)].into_iter(), goal, 9 * MIB),
		],
		original: s.basket.clone(),
		dest: s.archive_dest.clone(),
		room: Some(9 * MIB),
		reserved: 0,
		returned: vec![],
		excluded: 0,
	};
	assert_eq!(o.gains(0), (MIB, 5 * MIB));
	assert_eq!(o.gains(2), (5 * MIB, MIB));
	s.accept_options(o, false);
	assert_eq!(s.basket.items(), []);
	s.planner.selected = 2;
	s.files.ignored.insert(PathBuf::from(d.path(dir)));
	assert!(s.apply_plan().is_err());
	s.files.ignored.clear();
	s.list_direct_delete = Some(true);
	assert!(s.apply_plan().is_err());
	s.list_direct_delete = Some(false);
	s.apply_plan().unwrap();
	assert_eq!(s.basket.items().len(), 1);
	assert!(matches!(&s.basket.items()[0].action,PlannedAction::MoveToArchive{destination_root} if destination_root=="D:/storage"));
	assert!(s.apply_plan().is_err());
}
#[test]
fn extra_space_is_relative_to_the_current_reading() {
	assert_eq!(recovery::resolve_goal("+2 MiB", 9 * MIB, 3 * MIB), Ok(Some(5 * MIB)));
	assert_eq!(recovery::resolve_goal("2 MiB", 9 * MIB, 3 * MIB), Ok(Some(2 * MIB)));
	assert!(recovery::resolve_goal("+7 MiB", 9 * MIB, 3 * MIB).is_err());
	assert!(recovery::resolve_goal("+", 9 * MIB, 3 * MIB).is_err());
}
