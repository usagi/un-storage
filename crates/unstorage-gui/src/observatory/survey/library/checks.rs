use super::organize::transfer;
use super::*;
#[test]
#[ignore = "release-mode measurement on one million distinct sizes"]
fn distinct_size_measurement() {
	let count = 1_000_000u64;
	let mut t = ArenaTree::with_capacity(1_000_001);
	t.root_path = "C:/workspace".into();
	let root = t.add_node(Id::NONE, "workspace", 0, 0, 1, Flags::IS_DIR);
	let names: Vec<_> = (0..1000).map(|i| format!("photo{i}.JPG")).collect();
	for i in 0..1000 {
		let dir = t.add_node(root, &format!("album{i}"), 0, 0, 1, Flags::IS_DIR);
		for (j, name) in names.iter().enumerate() {
			let len = ((i * 1000 + j as u64) * 104_729) % count + 1;
			t.add_node(dir, name, len, len, 1, Flags::default());
		}
	}
	t.rollup_subtree_sizes();
	let m = Meter::default();
	let d = Data::new(Arc::new(t), None, &m).unwrap();
	for mode in [Mode::All, Mode::Duplicates] {
		let start = Instant::now();
		let table = build(
			&d,
			View {
				mode,
				sort: vec![(1, true)],
				..View::default()
			},
			&[],
			&m,
		)
		.unwrap();
		eprintln!(
			"{mode:?}: {:?}, {} bytes retained for rows",
			start.elapsed(),
			table.rows.capacity() * size_of::<Id>()
		);
		assert_eq!(table.rows.len(), if mode == Mode::All { 1_000_000 } else { 0 });
		assert_eq!(table.skipped, 0);
	}
}
#[test]
fn uncapped_multi_order_and_queries() {
	let (d, _) = super::super::tests::opened("C:/workspace", |t| {
		let r = t.add_node(Id(0), "album", 0, 0, 1, Flags::IS_DIR);
		for i in 0..1500 {
			t.add_node(r, &format!("photo{i:04}.JPG"), i % 3, i % 3, 1, Flags::default());
		}
	});
	let m = Meter::default();
	let rows = |q: &str| {
		build(
			&d,
			View {
				mode: Mode::All,
				query: q.into(),
				sort: vec![(1, true), (0, false)],
				..View::default()
			},
			&[],
			&m,
		)
		.map(|t| t.rows)
	};
	assert_eq!(query_label(&format!("ext:{}", KINDS[2].2)), tr("動画", "Videos"));
	assert_eq!(query_label("ext:mp4 path:album"), "ext:mp4 path:album");
	let all = rows("*.jpg path:album").unwrap();
	assert_eq!(all.len(), 1500);
	assert_eq!(d.name(all[0]), "photo0002.JPG");
	assert_eq!(d.name(all[1]), "photo0005.JPG");
	assert_eq!(rows(r"re:^photo000\d not:0002").unwrap().len(), 9);
	assert!(rows("re:[").is_err());
	assert_eq!(rows("photo????.jpg not:album/").unwrap(), [] as [Id; 0]);
	m.scan.cancelled.store(true, Relaxed);
	assert!(rows("").is_err());
}
#[test]
fn organize_compare_refresh_and_undo() {
	struct Cleanup(PathBuf);
	impl Drop for Cleanup {
		fn drop(&mut self) {
			fs::remove_dir_all(&self.0).unwrap();
		}
	}
	let base = std::env::temp_dir().join(format!("storage-folders-{}", std::process::id()));
	fs::create_dir(&base).unwrap();
	let _cleanup = Cleanup(base.clone());
	let folder = base.join("Downloads");
	fs::create_dir_all(folder.join("album")).unwrap();
	fs::write(base.join("outside.pdf"), b"old").unwrap();
	for (name, content) in [("a.JPG", "abc"), ("album/b.jpg", "abc"), ("c.jpg", "def"), ("skip.xyz", "xyz")] {
		fs::write(folder.join(name), content).unwrap();
	}
	fs::hard_link(folder.join("c.jpg"), folder.join("alias.jpg")).unwrap();
	let m = Meter::default();
	let tree = data::open_any_target(&base, &m, FileTableUse::Never).unwrap();
	let root = tree.resolve_subpath("Downloads").unwrap();
	let d = Data::new(Arc::new(tree), None, &m).unwrap();
	let view = |mode| View {
		root,
		mode,
		..View::default()
	};
	let dup = build(&d, view(Mode::Duplicates), &[], &m).unwrap();
	assert_eq!(dup.rows.len(), 2);
	assert_eq!(dup.copies[&dup.rows[0]], dup.copies[&dup.rows[1]]);
	let plan = build(&d, view(Mode::Arrange), &[], &m).unwrap();
	assert_eq!(plan.rows.len(), 1);
	let item = &plan.moves[&plan.rows[0]];
	assert!(!item.to.exists());
	let marker = folder.join("Cargo.toml");
	fs::write(&marker, b"[package]").unwrap();
	assert!(transfer(item).is_err());
	assert!(item.from.exists() && !item.to.exists());
	fs::remove_file(marker).unwrap();
	let reverse = transfer(item).unwrap();
	let history = organize::updated_history(std::slice::from_ref(&reverse), vec![reverse.clone()], false);
	assert_eq!(history.len(), 1);
	let kept = organize::updated_history(&history, vec![], true);
	assert_eq!(kept.len(), 1);
	assert_eq!(organize::updated_history(&kept, vec![item.clone()], true).len(), 0);
	fs::write(&item.from, b"new").unwrap();
	assert!(transfer(&reverse).is_err());
	assert_eq!(fs::read(&item.from).unwrap(), b"new");
	fs::remove_file(&item.from).unwrap();
	fs::write(base.join("outside.pdf"), b"changed").unwrap();
	fs::write(folder.join("album/new.png"), b"picture").unwrap();
	let (fresh, at) = refresh(&d, root, &m, false).unwrap();
	assert_eq!(fresh.t.logical_bytes[0], d.t.logical_bytes[0] + 7);
	let undo = build(
		&fresh,
		View {
			root: at,
			..view(Mode::Undo)
		},
		std::slice::from_ref(&reverse),
		&m,
	)
	.unwrap();
	assert_eq!(undo.rows.len(), 1);
	transfer(&reverse).unwrap();
	assert_eq!(fs::read(&item.from).unwrap(), b"abc");
	let duplicate_history = [reverse.clone(), reverse];
	let undo_again = build(
		&fresh,
		View {
			root: at,
			..view(Mode::Undo)
		},
		&duplicate_history,
		&m,
	)
	.unwrap();
	assert_eq!(undo_again.rows.len(), 1);
	assert_eq!(undo_again.skipped, 1);
	fs::write(&item.from, b"edited").unwrap();
	assert!(transfer(item).is_err());
}

#[test]
fn quick_open_and_repeated_names_keep_folder_scope() {
	let (d, mut state) = super::super::tests::opened("C:/workspace", |t| {
		for dir in ["北", "南", "西", "東"] {
			let at = t.add_node(Id(0), dir, 0, 0, 1, Flags::IS_DIR);
			for n in ["photo.jpg", "note.txt"] {
				t.add_node(at, n, 32, 4096, 2, Flags::default());
			}
		}
	});
	let m = Meter::default();
	let t = build(&d, View::default(), &[], &m).unwrap();
	state.finish(Ok(Output::QuickFiles(d.clone(), Box::new(t))));
	assert!(state.browsing());
	assert_eq!(state.rows.len(), 4);
	let files = build(
		&d,
		View {
			mode: Mode::All,
			query: "*.JPG path:北".into(),
			..View::default()
		},
		&[],
		&m,
	)
	.unwrap();
	assert_eq!(files.rows.len(), 1);
	assert_eq!(d.name(parent(&d, files.rows[0])), "北");
}
#[test]
fn sample_match_is_not_a_duplicate_and_small_files_still_group() {
	struct Probe(PathBuf);
	impl Drop for Probe {
		fn drop(&mut self) {
			fs::remove_dir_all(&self.0).unwrap();
		}
	}
	let dir = std::env::temp_dir().join(format!("storage-compare-{}", std::process::id()));
	fs::create_dir(&dir).unwrap();
	let _probe = Probe(dir.clone());
	let mut bytes = vec![7u8; 512 * 1024];
	for name in ["second.jpg", "first.jpg"] {
		fs::write(dir.join(name), &bytes).unwrap();
	}
	bytes[100_000] = 8;
	fs::write(dir.join("changed.jpg"), bytes).unwrap();
	for name in ["a.txt", "b.txt"] {
		fs::write(dir.join(name), b"same").unwrap();
	}
	let m = Meter::default();
	let tree = data::open_any_target(&dir, &m, FileTableUse::Never).unwrap();
	let d = Data::new(Arc::new(tree), None, &m).unwrap();
	let table = build(
		&d,
		View {
			mode: Mode::Duplicates,
			..View::default()
		},
		&[],
		&m,
	)
	.unwrap();
	let labels: Vec<_> = table.rows.iter().map(|&n| (d.name(n), table.copies[&n])).collect();
	assert_eq!(labels, [("first.jpg", 1), ("second.jpg", 1), ("a.txt", 2), ("b.txt", 2)]);
}
