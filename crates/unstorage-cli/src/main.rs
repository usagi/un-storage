//! Command-line entry point for **U.N. Storage** (`unstorage`).

#![cfg_attr(all(windows, feature = "desktop"), windows_subsystem = "windows")]

use std::env;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(not(feature = "desktop"))]
use unstorage_core::lang;
use unstorage_core::{
	ArenaTree, CleanupBasket, DiffKind, DiffOptions, DiscoveryOptions, EcosystemOptions, ExportFilter, InsightKind, NodeId,
	PlanIssueSeverity, PlannedAction, ReclaimCategory, StagedCandidate, TrustTier, analyze_ecosystems, analyze_rust_target_trim,
	diff_trees, discover_insights, export_jsonl, export_markdown_report, export_streaming_csv, format_bytes, load_unsnap_from_file,
	save_unsnap_to_file,
};
use unstorage_gui::{arrange_observatory, category_badge_label};
use unstorage_mcp::{MCP_TOOLS, McpServer, McpServerConfig};
use unstorage_scan::{
	CustodyStore, FileTableUse, PreflightOptions, ScanOptions, SteamPlayState, VhdxInspectionMode, VolumeBackingKind, discover_steam_games,
	discover_system_storage_report, discover_wsl_vhdx_files, inspect_vhdx, preflight_cleanup_basket, scan_directory_with_options,
};

fn verify_startup_transaction_clean() -> Result<(), Box<dyn std::error::Error>> {
	#[cfg(feature = "desktop")]
	{
		unstorage_gui::observatory::i18n::init();
		unstorage_gui::observatory::unpm::verify_startup_transaction_clean().map_err(io::Error::other)?;
	}
	#[cfg(not(feature = "desktop"))]
	lang::use_japanese(lang::locale_tag_is_ja(&lang::detect_os_locale()));
	#[cfg(all(not(feature = "desktop"), windows))]
	{
		if let Ok(exe) = env::current_exe()
			&& let Some(dir) = exe.parent()
		{
			let marker = dir.join(".unpm-transaction");
			match marker.symlink_metadata() {
				Err(e) if e.kind() == io::ErrorKind::NotFound => {}
				Ok(_) | Err(_) => {
					return Err(io::Error::other(
						"An interrupted UNPackageManager update (.unpm-transaction) was detected. Open standalone UNPackageManager to recover before launching U.N. Storage.",
					)
					.into());
				}
			}
		}
	}
	Ok(())
}

/// Ends this program when the terminal program that waits for it is gone.
fn follow_terminal() {
	if env::var_os("UNSTORAGE_LIFELINE").is_some() {
		std::thread::spawn(|| {
			let _ = io::copy(&mut io::stdin(), &mut io::sink());
			std::process::exit(130);
		});
	}
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
	verify_startup_transaction_clean()?;
	let args: Vec<String> = env::args().skip(1).collect();
	if args.iter().skip(1).any(|a| matches!(a.as_str(), "-h" | "--help")) {
		print_usage();
		return Ok(());
	}
	#[cfg(windows)]
	let own_copy = args.first().is_some_and(|a| a == unstorage_scan::FILE_TABLE_COMMAND);
	#[cfg(not(windows))]
	let own_copy = false;
	if !own_copy {
		follow_terminal();
	}
	match args.first().map(String::as_str) {
		#[cfg(feature = "desktop")]
		None => unstorage_gui::observatory::run_from_args(std::iter::empty())?,
		#[cfg(feature = "desktop")]
		Some("gui") => unstorage_gui::observatory::run_from_args(env::args_os().skip(2))?,
		#[cfg(feature = "desktop")]
		Some("--survey" | "--overview" | "--candidates" | "--proposals") => {
			unstorage_gui::observatory::run_from_args(env::args_os().skip(1))?;
		}
		#[cfg(windows)]
		Some(unstorage_scan::FILE_TABLE_COMMAND) => unstorage_scan::serve_file_table(&args[1..])?,
		Some("scan") => cmd_scan(&args[1..])?,
		Some("volumes") => cmd_volumes(),
		Some("vhdx") => cmd_vhdx(&args[1..])?,
		Some("inspect") => cmd_inspect(&args[1..])?,
		Some("ecosystem") => cmd_ecosystem(&args[1..])?,
		Some("diff") => cmd_diff(&args[1..])?,
		Some("export") => cmd_export(&args[1..])?,
		Some("suggest") => cmd_suggest(&args[1..])?,
		Some("plan") => cmd_plan(&args[1..])?,
		Some("custody") => cmd_custody(&args[1..])?,
		Some("mcp") => cmd_mcp(&args[1..])?,
		Some("mcp-tools") => cmd_mcp_tools(),
		Some("layout-check") => cmd_layout_check(),
		Some("-V" | "--version" | "version") => println!("U.N. Storage {}", env!("CARGO_PKG_VERSION")),
		Some("-h" | "--help" | "help") => print_usage(),
		#[cfg(feature = "desktop")]
		Some(first) if Path::new(first).exists() => {
			unstorage_gui::observatory::run_from_args(env::args_os().skip(1))?;
		}
		_ => print_usage(),
	}
	Ok(())
}

fn cmd_scan(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let mut target = ".";
	let mut save_path: Option<&str> = None;
	let mut threads = 0_usize;
	let mut top_k = 10_usize;
	let mut expand_vhdx = false;
	let mut file_table = FileTableUse::default();

	let mut idx = 0;
	while idx < args.len() {
		match args[idx].as_str() {
			"--save" | "--out" | "-o" => {
				idx += 1;
				save_path = Some(args.get(idx).ok_or("missing value for --save")?);
			}
			"--fast" => file_table = FileTableUse::AskForApproval,
			"--no-fast" => file_table = FileTableUse::Never,
			"--threads" | "-j" => {
				idx += 1;
				threads = args.get(idx).ok_or("missing value for --threads")?.parse()?;
			}
			"--top" => {
				idx += 1;
				top_k = args.get(idx).ok_or("missing value for --top")?.parse()?;
			}
			"--expand-vhdx" => expand_vhdx = true,
			arg if !arg.starts_with('-') => target = arg,
			other => return Err(format!("unknown scan option: {other}").into()),
		}
		idx += 1;
	}

	let opts = ScanOptions {
		threads,
		expand_vhdx,
		file_table,
		..ScanOptions::default()
	};
	let report = scan_directory_with_options(Path::new(target), &opts)?;
	if let Some(reason) = &report.file_table_error {
		eprintln!("Walked the directories instead of reading the file table: {reason}");
	}
	println!(
		"U.N. Storage scan complete in {} ms: {} nodes ({} dirs, {} unique segments, {} unreadable)",
		report.elapsed_ms,
		report.tree.len(),
		report.directories_scanned,
		report.tree.segments.len(),
		report.access_denied_count,
	);
	print_tree_summary(&report.tree, top_k);

	if let Some(out) = save_path {
		let t0 = Instant::now();
		let bytes_written = save_unsnap_to_file(&report.tree, Path::new(out))?;
		println!(
			"Saved snapshot -> {} ({}, {} ms)",
			out,
			format_bytes(bytes_written as u64),
			t0.elapsed().as_millis()
		);
	}
	Ok(())
}

fn cmd_vhdx(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let mut target_path: Option<&str> = None;
	let mut distro_hint: Option<&str> = None;
	let mut save_path: Option<&str> = None;
	let mut top_k = 10_usize;

	let mut idx = 0;
	while idx < args.len() {
		match args[idx].as_str() {
			"--auto" => {}
			"--distro" | "-d" => {
				idx += 1;
				distro_hint = args.get(idx).map(String::as_str);
			}
			"--save" | "-o" => {
				idx += 1;
				save_path = args.get(idx).map(String::as_str);
			}
			"--top" => {
				idx += 1;
				top_k = args.get(idx).ok_or("missing value for --top")?.parse()?;
			}
			arg if !arg.starts_with('-') => target_path = Some(arg),
			other => return Err(format!("unknown vhdx option: {other}").into()),
		}
		idx += 1;
	}

	let targets = if let Some(explicit) = target_path {
		vec![(explicit.to_owned(), PathBuf::from(explicit))]
	} else {
		let discovered = discover_wsl_vhdx_files();
		if discovered.is_empty() {
			println!("No WSL2 / Docker .vhdx virtual disks discovered under %LOCALAPPDATA%.");
			return Ok(());
		}
		discovered.into_iter().map(|d| (d.label, d.path)).collect()
	};

	for (label, path) in &targets {
		let report = inspect_vhdx(path, distro_hint)?;
		let mode_str = match report.mode {
			VhdxInspectionMode::DirectSafeRustExt4 => "Mode A: Pure Safe Rust Direct VHDX+ext4 (9P-free)",
			VhdxInspectionMode::RunningWslPipeStream => "Mode B: Running WSL Pipe Stream",
		};
		let guest_used = report.summary.guest_used_bytes.unwrap_or(0);
		let slack = report.summary.reclaimable_slack_bytes().unwrap_or(0);

		println!("WSL2 / Virtual Disk Observatory: {label} ({})", path.display());
		println!("  Engine:           {mode_str} in {} ms", report.elapsed_ms);
		println!(
			"  Host NTFS Size:   {} | Guest ext4 Used: {} | Reclaimable VHDX Slack: {}",
			format_bytes(report.summary.host_allocated_bytes),
			format_bytes(guest_used),
			format_bytes(slack),
		);
		if let Some(geom) = &report.geometry {
			println!(
				"  VHDX Geometry:    Virtual Max = {}, BlockSize = {}, Present BAT Blocks = {} ({})",
				format_bytes(geom.virtual_disk_bytes),
				format_bytes(u64::from(geom.block_size)),
				geom.present_payload_blocks,
				format_bytes(geom.bat_allocated_payload_bytes),
			);
		}
		println!(
			"  Guest Indexed:    {} nodes ({} unique segments, {} hardlinks deduped, dirty_journal={})",
			report.guest_tree.len(),
			report.guest_tree.segments.len(),
			report.hardlink_deduped_count,
			report.needs_journal_recovery,
		);
		print_top_guest_dirs(&report.guest_tree, top_k);
		print_tree_summary(&report.guest_tree, top_k);

		if let Some(out) = save_path
			&& targets.len() == 1
		{
			let bytes = save_unsnap_to_file(&report.guest_tree, Path::new(out))?;
			println!("  Saved guest .unsnap -> {out} ({})", format_bytes(bytes as u64));
		}
		println!();
	}
	Ok(())
}

fn print_top_guest_dirs(tree: &ArenaTree, top_k: usize) {
	let Some(root) = tree.root_id() else {
		return;
	};
	let mut top: Vec<NodeId> = tree.children_of(root).collect();
	top.sort_by(|&a, &b| tree.allocated_bytes[b.0 as usize].cmp(&tree.allocated_bytes[a.0 as usize]));
	println!("  Guest `/` Top Directories:");
	for &id in top.iter().take(top_k) {
		let idx = id.0 as usize;
		if tree.allocated_bytes[idx] == 0 {
			continue;
		}
		println!(
			"    - {:>10}  /{} ({} items)",
			format_bytes(tree.allocated_bytes[idx]),
			tree.node_name(id),
			tree.descendant_count[idx]
		);
	}
}

fn cmd_inspect(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let snap_path = args.first().ok_or("usage: unstorage inspect <snapshot.unsnap> [--top K]")?;
	let mut top_k = 10_usize;
	let mut idx = 1;
	while idx < args.len() {
		match args[idx].as_str() {
			"--top" => {
				idx += 1;
				top_k = args.get(idx).ok_or("missing value for --top")?.parse()?;
			}
			other => return Err(format!("unknown inspect option: {other}").into()),
		}
		idx += 1;
	}

	let t0 = Instant::now();
	let tree = load_unsnap_from_file(Path::new(snap_path))?;
	println!(
		"Loaded .unsnap in {} ms: {} nodes ({} unique segments) from `{}`",
		t0.elapsed().as_millis(),
		tree.len(),
		tree.segments.len(),
		tree.root_path
	);
	print_tree_summary(&tree, top_k);
	Ok(())
}

fn cmd_diff(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	if args.len() < 2 {
		return Err("usage: unstorage diff <older.unsnap> <newer.unsnap|dir> [--min-delta 1MiB] [--limit 20]".into());
	}
	let older = load_or_scan_target(&args[0])?;
	let newer = load_or_scan_target(&args[1])?;

	let mut options = DiffOptions {
		limit: 20,
		..DiffOptions::default()
	};
	let mut idx = 2;
	while idx < args.len() {
		match args[idx].as_str() {
			"--min-delta" => {
				idx += 1;
				let raw = args.get(idx).ok_or("missing value for --min-delta")?;
				options.min_abs_delta_bytes = parse_byte_size(raw)?;
			}
			"--limit" => {
				idx += 1;
				options.limit = args.get(idx).ok_or("missing value for --limit")?.parse()?;
			}
			"--include-ancestors" => options.collapse_trivial_ancestors = false,
			other => return Err(format!("unknown diff option: {other}").into()),
		}
		idx += 1;
	}

	let t0 = Instant::now();
	let diff = diff_trees(&older, &newer, options);
	let sign = if diff.net_delta_allocated_bytes >= 0 { "+" } else { "-" };
	println!(
		"Snapshot Time-Diff ({} ms): {} -> {} (Net: {sign}{})",
		t0.elapsed().as_millis(),
		format_bytes(diff.older_total_allocated_bytes),
		format_bytes(diff.newer_total_allocated_bytes),
		format_bytes(diff.net_delta_allocated_bytes.unsigned_abs()),
	);

	if !diff.top_growth.is_empty() {
		println!("\nTop Growth Hotspots:");
		for entry in &diff.top_growth {
			let tag = if entry.kind == DiffKind::Added { "NEW " } else { "GREW" };
			println!(
				"  [{tag}] ↑ {:>11} (now {:>10})  {}",
				format!("+{}", format_bytes(entry.delta_allocated_bytes.unsigned_abs())),
				format_bytes(entry.new_allocated_bytes),
				entry.path
			);
		}
	}
	if !diff.top_shrink.is_empty() {
		println!("\nTop Freed / Shrunk:");
		for entry in &diff.top_shrink {
			let tag = if entry.kind == DiffKind::Removed { "DEL " } else { "SHRK" };
			println!(
				"  [{tag}] ↓ {:>11} (was {:>10})  {}",
				format!("-{}", format_bytes(entry.delta_allocated_bytes.unsigned_abs())),
				format_bytes(entry.old_allocated_bytes),
				entry.path
			);
		}
	}
	Ok(())
}

fn cmd_export(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let target = args
		.first()
		.ok_or("usage: unstorage export <in.unsnap|dir> [--format md|jsonl|csv] [--out file]")?;
	let mut format = "md";
	let mut out_path: Option<&str> = None;
	let mut filter = ExportFilter::default();

	let mut idx = 1;
	while idx < args.len() {
		match args[idx].as_str() {
			"--format" | "-f" => {
				idx += 1;
				format = args.get(idx).ok_or("missing value for --format")?;
			}
			"--out" | "-o" => {
				idx += 1;
				out_path = args.get(idx).map(String::as_str);
			}
			"--min-size" => {
				idx += 1;
				filter.min_allocated_bytes = parse_byte_size(args.get(idx).ok_or("missing value for --min-size")?)?;
			}
			"--max-depth" => {
				idx += 1;
				let d: u32 = args.get(idx).ok_or("missing value for --max-depth")?.parse()?;
				filter.max_depth = (d > 0).then_some(d);
			}
			"--limit" => {
				idx += 1;
				filter.limit = Some(args.get(idx).ok_or("missing value for --limit")?.parse()?);
			}
			"--actionable" => filter.only_actionable = true,
			other => return Err(format!("unknown export option: {other}").into()),
		}
		idx += 1;
	}

	let tree = load_or_scan_target(target)?;
	if let Some(path) = out_path {
		let file = File::create(path)?;
		let writer = BufWriter::with_capacity(128 * 1024, file);
		write_formatted_export(&tree, format, filter, writer)?;
		println!("Exported `{format}` report -> {path}");
	} else {
		let stdout = io::stdout();
		let writer = BufWriter::new(stdout.lock());
		write_formatted_export(&tree, format, filter, writer)?;
	}
	Ok(())
}

fn tier_label(tier: TrustTier) -> &'static str {
	match tier {
		TrustTier::DirectBasketSafe => unstorage_core::pick(
			"Tier 1 — Direct Basket Safe (再生成可能キャッシュ・粒度選択可)",
			"Tier 1 — Direct Basket Safe (caches that can be made again, in steps)",
		),
		TrustTier::HumanReviewTray => unstorage_core::pick(
			"Tier 2 — Human Review Tray (見直し・引っ越しトレイ／自動削除対象外)",
			"Tier 2 — Human Review Tray (to look over or move, never deleted automatically)",
		),
		TrustTier::ExternalToolHandoff => unstorage_core::pick(
			"Tier 3 — Official Tool / Launcher Handoff (公式ツール委譲)",
			"Tier 3 — Official Tool / Launcher Handoff",
		),
	}
}

fn cmd_suggest(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let mut target = ".";
	let mut limit = 30_usize;
	let mut include_steam = false;

	let mut idx = 0;
	while idx < args.len() {
		match args[idx].as_str() {
			"--limit" => {
				idx += 1;
				limit = args.get(idx).ok_or("missing value for --limit")?.parse()?;
			}
			"--steam" => include_steam = true,
			arg if !arg.starts_with('-') => target = arg,
			other => return Err(format!("unknown suggest option: {other}").into()),
		}
		idx += 1;
	}

	let tree = load_or_scan_target(target)?;
	let now = if tree.scanned_at_unix_secs > 0 {
		tree.scanned_at_unix_secs
	} else {
		current_unix_secs()
	};
	let insights = discover_insights(
		&tree,
		DiscoveryOptions {
			now_unix_secs: now,
			limit,
			..DiscoveryOptions::default()
		},
	);

	println!(
		"U.N. Storage Transparent Discovery (`{}` · {} insights):",
		tree.root_path,
		insights.len()
	);

	for tier in [
		TrustTier::DirectBasketSafe,
		TrustTier::HumanReviewTray,
		TrustTier::ExternalToolHandoff,
	] {
		let group: Vec<_> = insights.iter().filter(|i| i.tier == tier).collect();
		if group.is_empty() {
			continue;
		}
		let heading = tier_label(tier);
		println!("\n{heading}:");
		for item in group {
			let est_mark = if item.is_estimated { "~" } else { "" };
			println!(
				"  - [{:<28}] {:>10} (reclaimable: {est_mark}{})  {}",
				item.rule_id,
				format_bytes(item.allocated_bytes),
				format_bytes(item.reclaimable_bytes),
				item.factual_title
			);
			println!("      Path:   {}", item.path);
			println!("      Basis:  {}", item.detection_recipe);
			println!("      Action: {}", item.suggested_action);
			if item.kind == InsightKind::RustTargetSurgical
				&& let Some(node_id) = item.node
			{
				let plan = analyze_rust_target_trim(&tree, node_id, now, 7);
				if !plan.kept_profile_reasons.is_empty() {
					let kept: Vec<String> = plan
						.kept_profile_reasons
						.iter()
						.map(|k| format!("{} ({}: {})", k.profile_name, format_bytes(k.allocated_bytes), k.reason))
						.collect();
					println!("      Kept ready to build by default: {}", kept.join(", "));
				}
			}
		}
	}

	if include_steam {
		let games = discover_steam_games(current_unix_secs(), 180);
		if !games.is_empty() {
			println!("\nSteam Library Handoff (`appmanifest_*.acf` non-destructive inspection):");
			for g in &games {
				let status = match g.state {
					SteamPlayState::InstalledNeverLaunched => unstorage_core::say!(
						"Backlog / Never Launched (削除提案なし)",
						"Backlog / Never Launched (not suggested for removal)"
					),
					SteamPlayState::Active { days_since_played } => format!("Active ({days_since_played}d ago)"),
					SteamPlayState::Dormant { days_since_played } => {
						format!("Dormant ({days_since_played}d untouched -> steam://nav/games)")
					}
				};
				println!(
					"  - {:>10}  [{}] {} (AppID {})",
					format_bytes(g.size_on_disk_bytes),
					status,
					g.name,
					g.app_id
				);
			}
		}
	}
	Ok(())
}

fn cmd_volumes() {
	let report = discover_system_storage_report();
	println!(
		"U.N. Storage System Inventory (Deduplicated Physical Capacity: {} across {} physical drive(s)):",
		format_bytes(report.physical_total_bytes),
		report.physical_drive_count,
	);
	println!(
		"  Physical Used: {} | Physical Free: {} | Cloud/Virtual Mounts Excluded: {} | WSL2 .vhdx Host Footprint: {} ({} disk(s))",
		format_bytes(report.physical_used_bytes),
		format_bytes(report.physical_free_bytes),
		report.virtual_mount_count,
		format_bytes(report.vhdx_host_allocated_bytes),
		report.vhdx_count,
	);
	println!();

	for item in &report.entries {
		let backing_badge = match item.backing {
			VolumeBackingKind::PhysicalLocal => "PHYSICAL      ",
			VolumeBackingKind::SameDisk => "SAME DISK     ",
			VolumeBackingKind::CloudOrVirtualMount => "VIRTUAL/MIRROR",
			VolumeBackingKind::VirtualDiskFile => "VHDX FILE     ",
		};
		let counted_note = if item.counted_in_physical_total {
			"counted"
		} else {
			"excluded from physical total"
		};
		let fs_str = item.filesystem.as_deref().unwrap_or("-");
		let id_str = item.volume_identity.as_deref().unwrap_or("-");
		let label_str = item.volume_label.as_deref().unwrap_or("");
		let label_part = if label_str.is_empty() {
			String::new()
		} else {
			format!(" label=`{label_str}`")
		};
		println!(
			"  [{backing_badge}] {:<28} used {:>10} / {:>10} (free {:>10})  [fs={fs_str} id={id_str}{label_part} · {counted_note}]",
			item.display_name(),
			format_bytes(item.entry.used_bytes),
			format_bytes(item.entry.total_bytes),
			format_bytes(item.entry.free_bytes),
		);
	}
}

fn cmd_ecosystem(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let mut target = ".";
	let mut max_hotspots = 10_usize;
	let mut min_hotspot_items = 10_000_u32;

	let mut idx = 0;
	while idx < args.len() {
		match args[idx].as_str() {
			"--hotspots" => {
				idx += 1;
				max_hotspots = args.get(idx).ok_or("missing value for --hotspots")?.parse()?;
			}
			"--min-items" => {
				idx += 1;
				min_hotspot_items = args.get(idx).ok_or("missing value for --min-items")?.parse()?;
			}
			arg if !arg.starts_with('-') => target = arg,
			other => return Err(format!("unknown ecosystem option: {other}").into()),
		}
		idx += 1;
	}

	let tree = load_or_scan_target(target)?;
	let now = if tree.scanned_at_unix_secs > 0 {
		tree.scanned_at_unix_secs
	} else {
		current_unix_secs()
	};
	let report = analyze_ecosystems(
		&tree,
		EcosystemOptions {
			now_unix_secs: now,
			min_hotspot_items,
			max_hotspots,
			..EcosystemOptions::default()
		},
	);

	println!("U.N. Storage Ecosystem & Cache Temperature Cross-Lens (`{}`):", tree.root_path);
	println!(
		"  Regenerable Cache Temperature: Warm (<=7d active) = {} | Cool (8..30d) = {} | Cold (>30d zero-friction) = {}",
		format_bytes(report.regenerable_warm_bytes),
		format_bytes(report.regenerable_cool_bytes),
		format_bytes(report.regenerable_cold_bytes),
	);

	if !report.buckets.is_empty() {
		println!("\n  Ecosystem Footprint Breakdown (non-overlapping):");
		for b in &report.buckets {
			println!(
				"    - {:>10}  {:<52} ({} roots, {} items | Warm {} / Cool {} / Cold {})",
				format_bytes(b.allocated_bytes),
				b.kind.label(),
				b.root_count,
				b.descendant_items,
				format_bytes(b.warm_active_bytes),
				format_bytes(b.cool_idle_bytes),
				format_bytes(b.cold_dormant_bytes),
			);
		}
	}

	if !report.high_density_hotspots.is_empty() {
		println!("\n  High File-Density Hotspots (MFT / inode pressure, >= {min_hotspot_items} items):");
		for h in &report.high_density_hotspots {
			println!(
				"    - {:>9} items | {:>10} (avg {:>8}/item)  [{}] {}",
				h.descendant_count,
				format_bytes(h.allocated_bytes),
				format_bytes(h.average_bytes_per_item),
				category_badge_label(h.category),
				h.path,
			);
		}
	}
	Ok(())
}

#[allow(clippy::too_many_lines)]
fn cmd_plan(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let target = args
		.first()
		.ok_or("usage: unstorage plan <in.unsnap|dir> [--trash subpath ...] [--archive subpath ...] [--to dest_root] [--script ps1|sh] [--live-script] [--allow-modified]")?;
	let mut trash_targets: Vec<&str> = Vec::new();
	let mut archive_targets: Vec<&str> = Vec::new();
	let mut archive_dest: Option<&str> = None;
	let mut script_kind: Option<&str> = None;
	let mut live_script = false;
	let mut allow_modified = false;

	let mut idx = 1;
	while idx < args.len() {
		match args[idx].as_str() {
			"--trash" => {
				idx += 1;
				trash_targets.push(args.get(idx).ok_or("missing value for --trash")?);
			}
			"--archive" => {
				idx += 1;
				archive_targets.push(args.get(idx).ok_or("missing value for --archive")?);
			}
			"--to" => {
				idx += 1;
				archive_dest = Some(args.get(idx).ok_or("missing value for --to")?);
			}
			"--script" => {
				idx += 1;
				script_kind = Some(args.get(idx).ok_or("missing value for --script")?);
			}
			"--live-script" => live_script = true,
			"--allow-modified" => allow_modified = true,
			other => return Err(format!("unknown plan option: {other}").into()),
		}
		idx += 1;
	}

	if !archive_targets.is_empty() && archive_dest.is_none() {
		return Err("--archive requires --to <destination_root>".into());
	}

	let tree = load_or_scan_target(target)?;
	let mut basket = CleanupBasket::new();

	for sub in trash_targets {
		let node = tree
			.resolve_subpath(sub)
			.ok_or_else(|| format!("subpath `{sub}` not found inside `{}`", tree.root_path))?;
		let bytes = tree.allocated_bytes[node.0 as usize];
		basket.stage(
			&tree,
			StagedCandidate {
				node,
				action: PlannedAction::MoveToTrash,
				reclaimable_bytes: bytes,
				reason: tree.evidence[node.0 as usize].explanation().to_owned(),
				proposed_by_mcp: false,
			},
		)?;
	}

	if let Some(dest) = archive_dest {
		for sub in archive_targets {
			let node = tree
				.resolve_subpath(sub)
				.ok_or_else(|| format!("subpath `{sub}` not found inside `{}`", tree.root_path))?;
			let bytes = tree.allocated_bytes[node.0 as usize];
			basket.stage(
				&tree,
				StagedCandidate {
					node,
					action: PlannedAction::MoveToArchive {
						destination_root: dest.to_owned(),
					},
					reclaimable_bytes: bytes,
					reason: format!("Structure-preserving archive move to {dest}"),
					proposed_by_mcp: false,
				},
			)?;
		}
	}

	let plan = preflight_cleanup_basket(
		&tree,
		&basket,
		PreflightOptions {
			allow_modified_since_scan: allow_modified,
		},
	);

	if let Some(kind) = script_kind {
		let dry_run_only = !live_script;
		match kind {
			"ps1" | "powershell" => print!("{}", plan.render_powershell_script(dry_run_only)),
			"sh" | "posix" => print!("{}", plan.render_posix_sh_script(dry_run_only)),
			other => return Err(format!("unsupported --script `{other}` (expected ps1 or sh)").into()),
		}
		return Ok(());
	}

	println!(
		"U.N. Storage Preflight Cleanup Plan (`{}` · {} executable, {} blocked, {} missing):",
		plan.root_path,
		plan.executable_item_count(),
		plan.blocked_item_count,
		plan.missing_item_count,
	);
	println!(
		"  Projected Immediate Source Free Space: {} | Recycle Bin / Trash Pending Empty: {}",
		format_bytes(plan.executable_immediate_freed_bytes),
		format_bytes(plan.executable_trash_bytes),
	);
	for item in &plan.items {
		let status = if item.is_executable() { "READY  " } else { "BLOCKED" };
		let action_label = match &item.action {
			PlannedAction::MoveToTrash => "Trash / Recycle Bin".to_owned(),
			PlannedAction::MoveToArchive { destination_root } => format!("Archive -> {destination_root} (rel `{}`)", item.relative_path),
			PlannedAction::CompactVhdxSlack => "Compact VHDX Slack".to_owned(),
			PlannedAction::RemoveOldBuilds => "Remove old build versions".to_owned(),
		};
		println!(
			"  [{status}] {:>10}  {:<36}  {}",
			format_bytes(item.projected_bytes),
			action_label,
			item.source_path,
		);
		for issue in &item.issues {
			let sev = match issue.severity {
				PlanIssueSeverity::Blocker => "BLOCKER",
				PlanIssueSeverity::Warning => "WARNING",
			};
			println!("            ! [{sev}] {}", issue.message);
		}
	}
	Ok(())
}

fn cmd_mcp(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let mut allowed_roots = Vec::new();
	let mut preload_snapshots = Vec::new();
	let mut basket_proposal_out = None;

	let mut idx = 0;
	while idx < args.len() {
		match args[idx].as_str() {
			"--allow-root" => {
				idx += 1;
				let root = args.get(idx).ok_or("missing value for --allow-root")?;
				allowed_roots.push(PathBuf::from(root));
			}
			"--snapshot" => {
				idx += 1;
				let snap = args.get(idx).ok_or("missing value for --snapshot")?;
				preload_snapshots.push(PathBuf::from(snap));
			}
			"--basket-out" => {
				idx += 1;
				let out = args.get(idx).ok_or("missing value for --basket-out")?;
				basket_proposal_out = Some(PathBuf::from(out));
			}
			other => return Err(format!("unknown mcp option: {other}").into()),
		}
		idx += 1;
	}

	if allowed_roots.is_empty() {
		allowed_roots.push(env::current_dir()?);
	}

	let mut server = McpServer::new(McpServerConfig {
		allowed_roots,
		preload_snapshots,
		basket_proposal_out,
	})?;
	let stdin = io::stdin();
	let stdout = io::stdout();
	server.serve_stdio(BufReader::new(stdin.lock()), BufWriter::new(stdout.lock()))?;
	Ok(())
}

fn write_formatted_export<W: Write>(
	tree: &ArenaTree,
	format: &str,
	filter: ExportFilter,
	writer: W,
) -> Result<(), Box<dyn std::error::Error>> {
	match format {
		"md" | "markdown" => export_markdown_report(tree, None, None, filter, writer)?,
		"jsonl" | "json" => {
			export_jsonl(tree, filter, writer)?;
		}
		"csv" => {
			export_streaming_csv(tree, filter, writer)?;
		}
		other => return Err(format!("unsupported export format `{other}` (expected md, jsonl, or csv)").into()),
	}
	Ok(())
}

fn load_or_scan_target(target: &str) -> Result<ArenaTree, Box<dyn std::error::Error>> {
	let path = Path::new(target);
	if path.is_file() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("unsnap")) {
		Ok(load_unsnap_from_file(path)?)
	} else {
		Ok(scan_directory_with_options(path, &ScanOptions::default())?.tree)
	}
}

fn print_tree_summary(tree: &ArenaTree, top_k: usize) {
	let Some(root) = tree.root_id() else {
		return;
	};
	let r_idx = root.0 as usize;
	println!(
		"  Total Physical Allocated: {} (Logical: {})",
		format_bytes(tree.allocated_bytes[r_idx]),
		format_bytes(tree.logical_bytes[r_idx]),
	);

	// Summarize top-level actionable totals without double counting nested items inside a regenerable cache
	let mut regen_bytes = 0_u64;
	let mut vhdx_bytes = 0_u64;
	let mut cold_bytes = 0_u64;
	let mut actionable_nodes = Vec::new();
	accumulate_actionable_roots(
		tree,
		root,
		&mut regen_bytes,
		&mut vhdx_bytes,
		&mut cold_bytes,
		&mut actionable_nodes,
	);

	println!(
		"  Actionable Breakdown: Regenerable Caches = {}, VHDX Images = {}, Cold Archive Candidates = {}",
		format_bytes(regen_bytes),
		format_bytes(vhdx_bytes),
		format_bytes(cold_bytes),
	);

	if !actionable_nodes.is_empty() && top_k > 0 {
		actionable_nodes.sort_by(|&a, &b| tree.allocated_bytes[b.0 as usize].cmp(&tree.allocated_bytes[a.0 as usize]));
		println!("  Top Cleanup / Inspection Candidates:");
		for &id in actionable_nodes.iter().take(top_k) {
			let idx = id.0 as usize;
			println!(
				"    - {:>10}  [{:<17}] {} ({})",
				format_bytes(tree.allocated_bytes[idx]),
				category_badge_label(tree.category[idx]),
				tree.node_path(id),
				tree.evidence[idx].explanation()
			);
		}
	}
}

fn accumulate_actionable_roots(tree: &ArenaTree, node: NodeId, regen: &mut u64, vhdx: &mut u64, cold: &mut u64, nodes: &mut Vec<NodeId>) {
	let idx = node.0 as usize;
	let bytes = tree.allocated_bytes[idx];
	match tree.category[idx] {
		ReclaimCategory::RegenerableCache => {
			*regen = regen.saturating_add(bytes);
			if bytes > 0 {
				nodes.push(node);
			}
			return;
		}
		ReclaimCategory::VirtualDiskSlack => {
			*vhdx = vhdx.saturating_add(bytes);
			if bytes > 0 {
				nodes.push(node);
			}
			return;
		}
		ReclaimCategory::ColdArchiveCandidate => {
			*cold = cold.saturating_add(bytes);
			if bytes > 0 {
				nodes.push(node);
			}
			return;
		}
		ReclaimCategory::ProtectedSystemOrVcs | ReclaimCategory::RegularContent => {}
	}
	for child in tree.children_of(node) {
		accumulate_actionable_roots(tree, child, regen, vhdx, cold, nodes);
	}
}

fn parse_byte_size(raw: &str) -> Result<u64, Box<dyn std::error::Error>> {
	let trimmed = raw.trim();
	let split_at = trimmed.find(|c: char| !c.is_ascii_digit()).unwrap_or(trimmed.len());
	let (num_str, unit_str) = trimmed.split_at(split_at);
	let num: u64 = num_str.parse()?;
	let mult = match unit_str.trim().to_ascii_lowercase().as_str() {
		"" | "b" => 1,
		"k" | "kb" | "kib" => 1024,
		"m" | "mb" | "mib" => 1024 * 1024,
		"g" | "gb" | "gib" => 1024 * 1024 * 1024,
		"t" | "tb" | "tib" => 1024_u64 * 1024 * 1024 * 1024,
		other => return Err(format!("unknown byte size unit `{other}` in `{raw}`").into()),
	};
	num.checked_mul(mult).ok_or_else(|| format!("byte size overflow in `{raw}`").into())
}

fn current_unix_secs() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn cmd_mcp_tools() {
	println!("U.N. Storage Local MCP Tools ({}):", MCP_TOOLS.len());
	for tool in MCP_TOOLS {
		println!("  - {:<26} [{:?}] {}", tool.name, tool.safety, tool.summary);
	}
}

fn cmd_layout_check() {
	let bounds = unuit::area(0.0, 0.0, 1440.0, 900.0);
	if let Some(frame) = arrange_observatory(bounds) {
		println!(
			"UNUIT observatory center stage: {}x{} (sample badge: {})",
			frame.center.w,
			frame.center.h,
			category_badge_label(ReclaimCategory::RegenerableCache),
		);
	}
}

fn cmd_custody(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
	let store = CustodyStore::for_user().ok_or("cannot locate the application data folder")?;
	let entries = store.entries();
	match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
		[] | ["list"] => {
			let now = current_unix_secs();
			for e in &entries {
				println!(
					"{}  {:>10}  {}  {}",
					e.id(),
					format_bytes(e.bytes),
					if e.kept {
						"kept".to_owned()
					} else {
						format!("{} day(s) left", e.days_left(now))
					},
					e.original.display()
				);
			}
			println!("{} item(s) held", entries.len());
		}
		["restore", id] => {
			let mut hits = entries.iter().filter(|e| e.id() == *id);
			let entry = hits.next().ok_or_else(|| format!("no held item with id `{id}`"))?;
			if hits.next().is_some() {
				return Err(format!("several drives hold an item with id `{id}`; restore it from the desktop app").into());
			}
			store.restore(entry)?;
			println!("Restored -> {}", entry.original.display());
		}
		_ => return Err("usage: unstorage custody [list | restore <id>]".into()),
	}
	Ok(())
}

fn print_usage() {
	println!("U.N. Storage {} (USAGI.NETWORK)", env!("CARGO_PKG_VERSION"));
	println!("Usage:");
	println!("  unstorage [gui] [in.unsnap|path] [earlier.unsnap] [--proposals file.json]");
	println!("  unstorage scan [path] [--fast] [--threads N] [--expand-vhdx] [--save out.unsnap] [--top K]");
	println!("  unstorage volumes       Inspect deduplicated physical drives, cloud/virtual mounts, and .vhdx disks");
	println!("  unstorage vhdx [path|--auto] [--distro name] [--save out.unsnap] [--top K]");
	println!("  unstorage inspect <in.unsnap> [--top K]");
	println!("  unstorage ecosystem [in.unsnap|path] [--hotspots K] [--min-items N]");
	println!("  unstorage diff <older.unsnap> <newer.unsnap|path> [--min-delta 1MiB] [--limit K]");
	println!("  unstorage export <in.unsnap|path> [--format md|jsonl|csv] [--out file] [--min-size 10MiB] [--actionable]");
	println!("  unstorage suggest [in.unsnap|path] [--steam] [--limit K]");
	println!("  unstorage plan <in.unsnap|path> [--trash subpath ...] [--archive subpath --to dest] [--script ps1|sh]");
	println!("  unstorage custody [restore <id>]   List items held for 7 days, or move one back");
	println!("  unstorage mcp [--allow-root path ...] [--snapshot in.unsnap ...] [--basket-out proposals.json]");
	println!("  unstorage mcp-tools     List safe read-only / basket-staging MCP tools");
	println!("  unstorage layout-check  Verify UNUIT desktop dock arrangement");
}
