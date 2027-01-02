use super::organize::transfer;
use super::*;
#[test]
#[ignore = "release-mode measurement on one million distinct sizes"]
fn distinct_size_measurement() {
	let count = match std::env::var("UNSTORAGE_BENCH_MILLIONS").as_deref() {
		Ok("5") => 5_000_000u64,
		Ok("10") => 10_000_000,
		_ => 1_000_000,
	};
	let mut t = ArenaTree::with_capacity(usize::try_from(count + count / 1000 + 1).unwrap());
	t.root_path = "C:/workspace".into();
	let root = t.add_node(Id::NONE, "workspace", 0, 0, 1, Flags::IS_DIR);
	let names: Vec<_> = (0..1000).map(|i| format!("photo{i}.JPG")).collect();
	for i in 0..count / 1000 {
		let dir = t.add_node(root, &format!("album{i}"), 0, 0, 1, Flags::IS_DIR);
		for (j, name) in names.iter().enumerate() {
			let len = ((i * 1000 + j as u64) * 104_729) % count + 1;
			t.add_node(dir, name, len, len, 1, Flags::default());
		}
	}
	t.rollup_subtree_sizes();
	let m = Meter::default();
	t.refine_semantic_categories(1, unstorage_core::ColdDataPolicy::default());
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
		assert_eq!(
			table.rows.len(),
			if mode == Mode::All { usize::try_from(count).unwrap() } else { 0 }
		);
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
	let test_root = Path::new(env!("CARGO_MANIFEST_DIR"))
		.ancestors()
		.nth(2)
		.unwrap()
		.join("target/test-files");
	fs::create_dir_all(&test_root).unwrap();
	let base = test_root.join(format!("storage-folders-{}", std::process::id()));
	fs::create_dir(&base).unwrap();
	let _cleanup = Cleanup(base.clone());
	let folder = base.join("Downloads");
	fs::create_dir_all(folder.join("album")).unwrap();
	fs::write(base.join("outside.pdf"), b"old").unwrap();
	for (name, content) in [("a.JPG", "abc"), ("album/b.jpg", "abc"), ("c.jpg", "def"), ("skip.xyz", "xyz")] {
		fs::write(folder.join(name), content.repeat(4096)).unwrap();
	}
	fs::hard_link(folder.join("c.jpg"), folder.join("alias.jpg")).unwrap();
	let m = Meter::default();
	let tree = data::open_any_target(&base, &m, FileTableUse::Never).unwrap();
	let root = tree.resolve_subpath("Downloads").unwrap();
	let d = Arc::new(Data::new(Arc::new(tree), None, &m).unwrap());
	let view = |mode| View {
		root,
		mode,
		..View::default()
	};
	let dup = build(&d, view(Mode::Duplicates), &[], &m).unwrap();
	assert_eq!(dup.rows.len(), 2);
	assert_eq!(dup.copies[&dup.rows[0]], dup.copies[&dup.rows[1]]);
	let mut state = State {
		data: Some(d.clone()),
		..State::default()
	};
	state.selection.many.extend(dup.rows.iter().copied());
	state.files.current = dup;
	state.batch(true);
	assert_eq!(state.basket.items().len(), 1, "{}", state.notice);
	let kept = state
		.files
		.current
		.copies
		.keys()
		.copied()
		.find(|&n| !state.is_node_staged(n))
		.unwrap();
	assert!(state.stage_single_for_delete(&d, kept).is_err());
	state.files.checks.verify(&d, &state.basket, &m).unwrap();
	let external = base.join("Archive");
	fs::create_dir(&external).unwrap();
	fs::write(external.join("saved.jpg"), b"abc".repeat(4096)).unwrap();
	let mut reference = view(Mode::Duplicates);
	reference.reference = Some(external.clone());
	let matched = build(&d, reference, &[], &m).unwrap();
	assert_eq!(matched.rows.len(), 2);
	assert!(
		matched
			.overlap
			.as_ref()
			.is_some_and(|summary| summary.contains("2/5") && summary.contains("1/1"))
	);
	let mut across = State {
		data: Some(d.clone()),
		..State::default()
	};
	across.selection.many.extend(matched.rows.iter().copied());
	across.files.current = matched;
	across.batch(true);
	assert_eq!(across.basket.items().len(), 2);
	across.files.checks.verify(&d, &across.basket, &m).unwrap();
	fs::write(external.join("saved.jpg"), b"changed").unwrap();
	assert!(across.files.checks.verify(&d, &across.basket, &m).is_err());
	fs::remove_file(external.join("saved.jpg")).unwrap();
	assert!(across.files.checks.verify(&d, &across.basket, &m).is_err());
	let mut rule = view(Mode::Arrange);
	rule.rule.recipe = Recipe::Named;
	rule.rule.name = "Travel".into();
	rule.query = "*.jpg".into();
	let named = build(&d, rule, &[], &m).unwrap();
	assert_eq!(named.moves.len(), 1);
	assert!(named.moves.values().all(|v| v.to == folder.join("Travel/a.JPG")));
	let row = &named.moves[&named.rows[0]];
	let saved = ((row.from.clone(), row.to.clone(), row.mark.record()), true);
	let make = || Table {
		view: view(Mode::Arrange),
		..Table::default()
	};
	let mut draft = make();
	journal::restore_rows(&d, &mut draft, &m, vec![saved.clone()]).unwrap();
	assert!(draft.deferred.contains(&named.rows[0]));
	assert_eq!(draft.moves[&named.rows[0]].to, row.to);
	assert!(journal::restore_rows(&d, &mut make(), &m, vec![saved.clone(), saved.clone()]).is_err());
	let mut modified_row = saved.clone();
	modified_row.0.2.2 += 1;
	assert!(journal::restore_rows(&d, &mut make(), &m, vec![modified_row]).is_err());
	let mut redirected = saved;
	redirected.0.1 = base.join("unscanned/file.jpg");
	assert!(journal::restore_rows(&d, &mut make(), &m, vec![redirected]).is_err());
	let mut date = view(Mode::Arrange);
	date.rule.recipe = Recipe::Month;
	let monthly = build(&d, date, &[], &m).unwrap();
	assert_eq!(monthly.moves.len(), 1);
	let mut sibling = view(Mode::Arrange);
	sibling.rule.recipe = Recipe::Named;
	sibling.rule.name = external.display().to_string();
	assert!(build(&d, sibling.clone(), &[], &m).is_err());
	let (with_archive, downloads) = refresh(&d, Id(0), &m, false).unwrap();
	assert_eq!(downloads, Id(0));
	sibling.root = with_archive.t.resolve_subpath("Downloads").unwrap();
	let named = build(&with_archive, sibling, &[], &m).unwrap();
	assert_eq!(named.moves.len(), 1);
	let revert = transfer(&named.moves[&named.rows[0]]).unwrap();
	let (rescanned, _) = refresh(&with_archive, Id(0), &m, false).unwrap();
	let undo_view = View {
		root: rescanned.t.resolve_subpath("Downloads").unwrap(),
		..view(Mode::Undo)
	};
	let available = build(&rescanned, undo_view, std::slice::from_ref(&revert), &m).unwrap();
	assert_eq!(available.rows.len(), 1);
	transfer(&revert).unwrap();
	let plan = build(&d, view(Mode::Arrange), &[], &m).unwrap();
	assert_eq!(plan.rows.len(), 1);
	let item = &plan.moves[&plan.rows[0]];
	assert!(!item.to.exists());
	fs::create_dir_all(item.to.parent().unwrap()).unwrap();
	fs::write(&item.to, b"collision").unwrap();
	let mut numbered = view(Mode::Arrange);
	numbered.rule.recipe = Recipe::Numbered;
	let numbered = build(&d, numbered, &[], &m).unwrap();
	assert_eq!(numbered.moves[&plan.rows[0]].to, folder.join("Pictures/a (2).JPG"));
	let (conflict_tree, location) = refresh(&d, root, &m, false).unwrap();
	let mut comparison = View {
		root: location,
		..view(Mode::Arrange)
	};
	comparison.rule.recipe = Recipe::Numbered;
	let compared = build(&conflict_tree, comparison, &[], &m).unwrap();
	assert_eq!(compared.conflicts[&compared.rows[0]], Some(false));
	assert!(transfer(item).is_err());
	assert_eq!(fs::read(&item.to).unwrap(), b"collision");
	fs::remove_file(&item.to).unwrap();
	let marker = folder.join("Cargo.toml");
	fs::write(&marker, b"[package]").unwrap();
	assert!(transfer(item).is_err());
	assert!(item.from.exists() && !item.to.exists());
	fs::remove_file(marker).unwrap();
	let reverse = transfer(item).unwrap();
	assert!(state.files.checks.verify(&d, &state.basket, &m).is_err());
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
	let duplicate_history = [reverse.clone(), reverse.clone()];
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
	let marker = reverse.from.parent().unwrap().join("Cargo.toml");
	fs::write(&marker, b"project").unwrap();
	assert!(transfer(&reverse).is_err());
	assert!(reverse.from.exists() && !reverse.to.exists());
	fs::remove_file(marker).unwrap();
	transfer(&reverse).unwrap();
	assert_eq!(fs::read(&item.from).unwrap(), b"abc".repeat(4096));
	let replay = build(
		&fresh,
		View {
			root: at,
			..view(Mode::Undo)
		},
		&duplicate_history,
		&m,
	)
	.unwrap();
	assert_eq!(replay.rows, Vec::<Id>::new());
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

#[test]
#[ignore = "release-mode scoped refresh measurement"]
fn refresh_small_branch_in_large_tree() {
	let count = 6_000_000;
	let m = Meter::default();
	let mut t = ArenaTree::with_capacity(count + 8000);
	t.root_path = "/srv/workspace".into();
	let root = t.add_node(Id::NONE, "workspace", 0, 0, 1, Flags::IS_DIR);
	let target = t.add_node(root, "Downloads", 0, 0, 1, Flags::IS_DIR);
	let mut branch = ArenaTree::with_capacity(101);
	let sub = branch.add_node(Id::NONE, "Downloads", 0, 0, 1, Flags::IS_DIR);
	for i in 0..100 {
		let filename = format!("file{i}.pdf");
		t.add_node(target, &filename, 1, 1, 1, Flags::default());
		branch.add_node(sub, &filename, 2, 2, 2, Flags::default());
	}
	let names: Vec<_> = (0..1000).map(|i| format!("file{i}.txt")).collect();
	for i in 0..count / 1000 {
		let dir = t.add_node(root, &format!("dir{i}"), 0, 0, 1, Flags::IS_DIR);
		for name in &names {
			t.add_node(dir, name, 1, 1, 1, Flags::default());
		}
	}
	t.rollup_subtree_sizes();
	branch.rollup_subtree_sizes();
	let start = Instant::now();
	let (merged, original) = merge(&t, target, &branch, &m).unwrap();
	let elapsed = start.elapsed();
	assert_eq!(merged.logical_bytes[0], t.logical_bytes[0] + 100);
	let mut data = Data::new(Arc::new(merged), None, &m).unwrap();
	data.compare_branch(&t, &m, original, target).unwrap();
	let total = start.elapsed();
	let table = build(
		&data,
		View {
			mode: Mode::All,
			query: "*.pdf".into(),
			..View::default()
		},
		&[],
		&m,
	)
	.unwrap();
	assert_eq!(table.rows.len(), 100);
	eprintln!(
		"6M files, 100 changed: merge {elapsed:?}, including rebuild {total:?}, search {:?}",
		start.elapsed().saturating_sub(total)
	);
}

#[test]
fn refreshed_branch_matches_full_comparison() {
	let mut t = ArenaTree::with_capacity(12);
	t.root_path = "/srv/workspace".into();
	let root = t.add_node(Id::NONE, "workspace", 0, 0, 1, Flags::IS_DIR);
	let a = t.add_node(root, "refresh", 0, 0, 1, Flags::IS_DIR);
	let b = t.add_node(root, "keep", 0, 0, 1, Flags::IS_DIR);
	t.add_node(a, "changed", 5, 5, 1, Flags::default());
	t.add_node(a, "removed", 8, 8, 1, Flags::default());
	t.add_node(b, "keep", 4, 4, 1, Flags::default());
	t.rollup_subtree_sizes();
	let mut branch = ArenaTree::with_capacity(4);
	let r = branch.add_node(Id::NONE, "refresh", 0, 0, 1, Flags::IS_DIR);
	branch.add_node(r, "changed", 7, 7, 1, Flags::default());
	branch.add_node(r, "new", 9, 9, 1, Flags::default());
	branch.rollup_subtree_sizes();
	let m = Meter::default();
	let (tree, ids) = merge(&t, a, &branch, &m).unwrap();
	let tree = Arc::new(tree);
	let full = Data::new(tree.clone(), Some(&t), &m).unwrap();
	let mut partial = Data::new(tree, None, &m).unwrap();
	partial.compare_branch(&t, &m, ids, a).unwrap();
	assert_eq!(partial.before, full.before);
	assert_eq!(partial.vanished, full.vanished);
	assert_eq!((partial.added_bytes, partial.expanded_bytes), (9, 2));
}
#[test]
fn related_sets_and_equal_directories_do_not_select_files() {
	let dir = super::super::tests::test_dir().join(format!("related-{}", std::process::id()));
	fs::create_dir_all(dir.parent().unwrap()).unwrap();
	fs::create_dir(&dir).unwrap();
	for folder in ["a", "b", "c"] {
		fs::create_dir(dir.join(folder)).unwrap();
		fs::write(dir.join(folder).join("copy.jpg"), b"match").unwrap();
	}
	for sub in ["first/nested", "second/nested", "partial/nested"] {
		fs::create_dir_all(dir.join(sub)).unwrap();
		fs::write(dir.join(sub).join("photo.jpg"), b"nested").unwrap();
	}
	fs::write(dir.join("partial/extra.jpg"), b"unique").unwrap();
	for name in ["c/more", "raw.nef", "raw.jpg", "video.mkv", "video.ja.srt", "lone.xmp"] {
		fs::write(dir.join(name), name).unwrap();
	}
	let m = Meter::default();
	let t = data::open_any_target(&dir, &m, FileTableUse::Never).unwrap();
	let d = Data::new(Arc::new(t), None, &m).unwrap();
	let duplicates = build(
		&d,
		View {
			mode: Mode::Duplicates,
			..View::default()
		},
		&[],
		&m,
	)
	.unwrap();
	let mut matched: Vec<_> = duplicates.same_folders.iter().map(|&n| d.name(n)).collect();
	matched.sort_unstable();
	assert_eq!(matched, ["a", "b", "first", "nested", "nested", "nested", "second"]);
	let sets = build(
		&d,
		View {
			mode: Mode::Arrange,
			rule: rules::Rule {
				recipe: Recipe::Related,
				..rules::Rule::default()
			},
			..View::default()
		},
		&[],
		&m,
	)
	.unwrap();
	assert_eq!(sets.moves.len(), 4);
	assert!(sets.moves.values().all(|v| v.from.is_file() && !v.to.exists()));
	let first = sets.rows[0];
	let other = *sets
		.rows
		.iter()
		.find(|id| sets.moves[id].to.parent() != sets.moves[&first].to.parent())
		.unwrap();
	let mut files = Files {
		current: sets,
		..Files::default()
	};
	files.excluded.insert(other);
	assert!(files.redirect_row(first, other).is_err());
	files.excluded.clear();
	files.redirect_row(first, other).unwrap();
	assert!(
		files
			.current
			.moves
			.values()
			.all(|v| v.to.parent() == files.current.moves[&other].to.parent())
	);
	assert_eq!(files.current.moves[&first].to.parent(), files.current.moves[&other].to.parent());
	assert!(files.current.moves[&first].from.is_file());
	assert!(!files.current.moves[&first].to.exists());
	let rows = files.current.rows.clone();
	files.number_rows(&d, &rows).unwrap();
	let item = &files.current.moves[&first];
	assert_eq!(item.from.extension(), item.to.extension());
	assert!(item.to.file_stem().unwrap().to_str().unwrap().ends_with("-0001"));
	assert!(item.from.is_file());
	assert!(!item.to.exists());
	fs::remove_dir_all(dir).unwrap();
}
#[test]
fn damaged_exclusions_do_not_silently_enable_bulk_selection() {
	let base = super::super::tests::test_dir().join(format!("exclusions-{}", std::process::id()));
	fs::create_dir_all(&base).unwrap();
	let path = base.join("excluded-projects.json");
	let blocked = HashSet::from([base.join("personal")]);
	save_exclusions(&path, &blocked).unwrap();
	assert_eq!(read_exclusions(&path).unwrap(), blocked);
	fs::write(&path, b"[").unwrap();
	assert!(read_exclusions(&path).is_err());
	let files = Files {
		exclusion_error: Some("invalid".into()),
		..Files::default()
	};
	assert!(files.excluded_path("any"));
	fs::remove_file(path).unwrap();
	fs::remove_dir(base).unwrap();
}

#[test]
fn exclusion_components_follow_platform_case() {
	let mut files = Files::default();
	files.ignored.insert(PathBuf::from("Work/Été"));
	assert_eq!(files.excluded_path("work/été/build"), cfg!(windows));
	assert_eq!(files.excluded_path("WORK"), cfg!(windows));
	assert!(!files.excluded_path("Work/Été2"));
}

#[test]
fn daily_and_media_views_are_review_only() {
	use media::Lens;
	let root = Path::new(env!("CARGO_MANIFEST_DIR"))
		.ancestors()
		.nth(2)
		.unwrap()
		.join(format!("target/test-files/review-{}", std::process::id()));
	fs::create_dir_all(root.join("Trip")).unwrap();
	for name in [
		"Trip.zip",
		"Trip (1).pdf",
		"Trip-day.pdf",
		"Trip-notes.txt",
		"Setup-1.2.exe",
		"Setup-1.10.exe",
		"other.exe",
		"record.mp4",
		"record-b.mp4",
	] {
		fs::write(root.join(name), name).unwrap();
	}
	for (i, name) in ["a.jpg", "b.png", "c.webp"].iter().enumerate() {
		let image = image::RgbImage::from_pixel(480, 240, image::Rgb(if i < 2 { [12u8, 24, 206] } else { [245, 30, 3] }));
		image.save(root.join(name)).unwrap();
	}
	let mut raw = b"embedded".to_vec();
	raw.extend(fs::read(root.join("a.jpg")).unwrap());
	fs::write(root.join("frame.nef"), raw).unwrap();
	let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
	for entry in fs::read_dir(&root).unwrap().flatten().filter(|e| e.path().is_file()) {
		File::options().write(true).open(entry.path()).unwrap().set_modified(stamp).unwrap();
	}
	let m = Meter::default();
	let d = Data::new(Arc::new(data::open_any_target(&root, &m, FileTableUse::Never).unwrap()), None, &m).unwrap();
	let arrange = |recipe| {
		build(
			&d,
			View {
				mode: Mode::Arrange,
				rule: rules::Rule {
					recipe,
					..rules::Rule::default()
				},
				batch: vec!["A | *.pdf".into(), "B | *.txt".into()],
				..View::default()
			},
			&[],
			&m,
		)
		.unwrap()
	};
	let downloads = arrange(Recipe::Downloads);
	for (file, group) in [
		("Trip.zip", "Archives with matching folders"),
		("Trip (1).pdf", "Possible copies"),
		("Setup-1.2.exe", "Earlier installers"),
		("Setup-1.10.exe", "Installers"),
	] {
		let id = d.t.resolve_subpath(file).unwrap();
		assert_eq!(downloads.moves[&id].to, root.join(group).join(file));
		assert!(!root.join(group).exists());
	}
	assert!(!downloads.moves.contains_key(&d.t.resolve_subpath("other.exe").unwrap()));
	assert_eq!(arrange(Recipe::Tasks).rows.len(), 3);
	assert_eq!(arrange(Recipe::Batch).rows.len(), 3);
	let gallery = |lens| {
		build(
			&d,
			View {
				mode: Mode::Media(lens),
				..View::default()
			},
			&[],
			&m,
		)
		.unwrap()
	};

	assert_eq!(gallery(Lens::All).rows.len(), 6);
	for lens in [Lens::Similar, Lens::Burst] {
		let t = gallery(lens);
		assert_eq!(t.rows.len(), 3);
		assert!(t.checked.is_empty() && t.moves.is_empty() && t.copies.is_empty());
	}
	assert_eq!(gallery(Lens::Day).board.groups.len(), 1);
	assert_eq!(gallery(Lens::Sessions).rows.len(), 2);
	assert_eq!(gallery(Lens::Videos).rows.len(), 2);
	let mut files = Files {
		current: gallery(Lens::All),
		..Files::default()
	};
	assert_eq!(files.preview_bytes(), 0);
	let n = d.t.resolve_subpath("a.jpg").unwrap();
	files.current.board.wanted.push(n);
	let old = files.token.clone();
	files.receive_media(Loaded(old.clone(), n, media::decode(&d, n, false)));
	assert!(files.preview_bytes() > 0);
	files.purge();
	files.receive_media(Loaded(old, n, media::decode(&d, n, false)));
	assert_eq!(files.preview_bytes(), 0);
	if let Ok(mut fonts) = Fonts::system() {
		let mut state = State {
			data: Some(Arc::new(d)),
			..State::default()
		};
		let data = state.data.clone().unwrap();
		let mut table = build(
			&data,
			View {
				mode: Mode::Media(Lens::All),
				..View::default()
			},
			&[],
			&m,
		)
		.unwrap();
		table.has_history = true;
		state.accept_files(ResultView::new(table, 0));
		let mut pixels = vec![0; 1080 * 620];
		for step in 0..8 {
			match step {
				1 => {
					state.selection.many.extend(state.rows.iter().take(4));
					state.board_action(Cmd::Inspect);
				}
				2 => state.files.panel = Some(Cmd::Preview),
				3 => state.accept_files(ResultView::new(downloads_for_layout(&data, &m), 0)),
				4 => state.files.panel = Some(Cmd::Tree(0)),
				5 => {
					state.files.panel = None;
					state.files.current.has_history = true;
				}
				6 => state.files.panel = Some(Cmd::Bench(bench::Op::Open)),
				7 => state.files.panel = Some(Cmd::Compare),
				_ => {}
			}
			let mut canvas = Canvas::new(&mut pixels, 1080, 1., &mut fonts).unwrap();
			state.draw(&mut canvas, 1080., 620., 1.);
			super::super::tests::assert_hits_valid(&state, 1080., 620., 1., "gallery and daily");
		}
	}
	fs::remove_dir_all(root).unwrap();
}

fn downloads_for_layout(d: &Data, m: &Meter) -> Table {
	build(
		d,
		View {
			mode: Mode::Arrange,
			rule: rules::Rule {
				recipe: Recipe::Downloads,
				..rules::Rule::default()
			},
			..View::default()
		},
		&[],
		m,
	)
	.unwrap()
}

#[test]
fn compare_range_excludes_hidden_files() {
	let mut s = State {
		active_tab: WorkspaceTab::Explorer,
		listing: Listing::Library,
		rows: vec![Id(1), Id(2), Id(3)],
		..State::default()
	};
	s.files.current.view.mode = Mode::Media(media::Lens::All);
	s.select_row(Id(1), false, false);
	s.select_row(Id(3), true, false);
	s.board_action(Cmd::Inspect);
	s.select_row(Id(3), true, false);
	s.select_row(Id(1), false, true);
	assert_eq!(s.selection.many, HashSet::from([Id(1), Id(3)]));
}
