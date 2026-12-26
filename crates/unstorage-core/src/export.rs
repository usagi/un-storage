//! High-speed streaming multi-format exporters (JSONL, Markdown Cleanup Report, Filtered CSV).
//!
//! Designed to avoid the classic "dump a 3 GiB raw CSV onto an already-full drive" anti-pattern:
//! all exporters stream directly to `impl Write`, apply depth / minimum-size filters, and redact
//! individual filenames inside sensitive credential directories (`.ssh`, `.gnupg`, etc.) by default.

use std::io::Write;

use crate::{ArenaTree, CleanupBasket, DiffKind, NodeFlags, NodeId, PlannedAction, ReclaimCategory, SnapshotDiff};

/// Filtering and privacy policy shared across JSONL, Markdown, and Streaming CSV exports.
#[derive(Debug, Clone, Copy)]
pub struct ExportFilter {
	/// Maximum hierarchy depth from the root (`0` = root only, `None` = unlimited).
	pub max_depth: Option<u32>,
	/// Minimum `allocated_bytes` threshold (default: `10 MiB`).
	pub min_allocated_bytes: u64,
	/// Emit only actionable cleanup items (`RegenerableCache`, `VirtualDiskSlack`, `ColdArchiveCandidate`).
	pub only_actionable: bool,
	/// Maximum number of rows to emit (`None` = unlimited).
	pub limit: Option<usize>,
	/// Redact individual child entries inside sensitive directories (`.ssh`, `.gnupg`, etc.).
	pub redact_sensitive: bool,
}

impl Default for ExportFilter {
	fn default() -> Self {
		Self {
			max_depth: Some(6),
			min_allocated_bytes: 10 * 1024 * 1024, // 10 MiB safe default
			only_actionable: false,
			limit: None,
			redact_sensitive: true,
		}
	}
}

/// Formats a byte count using exact binary units (`GiB`, `MiB`, `KiB`, `B`).
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn format_bytes(bytes: u64) -> String {
	const KIB: u64 = 1024;
	const MIB: u64 = 1024 * 1024;
	const GIB: u64 = 1024 * 1024 * 1024;
	const TIB: u64 = 1024 * 1024 * 1024 * 1024;

	if bytes >= TIB {
		format!("{:.2} TiB", bytes as f64 / TIB as f64)
	} else if bytes >= GIB {
		format!("{:.2} GiB", bytes as f64 / GIB as f64)
	} else if bytes >= MIB {
		format!("{:.1} MiB", bytes as f64 / MIB as f64)
	} else if bytes >= KIB {
		format!("{:.1} KiB", bytes as f64 / KIB as f64)
	} else {
		format!("{bytes} B")
	}
}

#[must_use]
const fn category_slug(cat: ReclaimCategory) -> &'static str {
	match cat {
		ReclaimCategory::RegenerableCache => "regenerable_cache",
		ReclaimCategory::VirtualDiskSlack => "virtual_disk_slack",
		ReclaimCategory::ColdArchiveCandidate => "cold_archive_candidate",
		ReclaimCategory::ProtectedSystemOrVcs => "protected",
		ReclaimCategory::RegularContent => "regular",
	}
}

/// Streams filtered [`ArenaTree`] nodes as RFC 8259 JSON Lines (`.jsonl`).
///
/// # Errors
/// Returns `std::io::Error` if writing to `writer` fails.
pub fn export_jsonl<W: Write>(tree: &ArenaTree, filter: ExportFilter, mut writer: W) -> std::io::Result<usize> {
	let mut emitted = 0_usize;
	if let Some(root) = tree.root_id() {
		visit_filtered(tree, root, 0, filter, &mut emitted, &mut |id, depth, out_count| {
			let idx = id.0 as usize;
			let path = tree.node_path(id);
			let is_dir = tree.flags[idx].contains(NodeFlags::IS_DIR);
			let cat = category_slug(tree.category[idx]);
			let reason = tree.evidence[idx].explanation();
			write!(writer, "{{\"path\":\"")?;
			write_json_escaped(&mut writer, &path)?;
			write!(
				writer,
				"\",\"depth\":{depth},\"is_dir\":{is_dir},\"allocated_bytes\":{},\"logical_bytes\":{},\"descendant_count\":{},\"mtime_unix_secs\":{},\"category\":\"{cat}\",\"reason\":\"",
				tree.allocated_bytes[idx], tree.logical_bytes[idx], tree.descendant_count[idx], tree.mtime_unix_secs[idx],
			)?;
			write_json_escaped(&mut writer, reason)?;
			writeln!(writer, "\"}}")?;
			*out_count += 1;
			Ok(())
		})?;
	}
	writer.flush()?;
	Ok(emitted)
}

/// Streams filtered [`ArenaTree`] nodes as RFC 4180 CSV without buffering the full text in memory.
///
/// # Errors
/// Returns `std::io::Error` if writing to `writer` fails.
pub fn export_streaming_csv<W: Write>(tree: &ArenaTree, filter: ExportFilter, mut writer: W) -> std::io::Result<usize> {
	writeln!(
		writer,
		"path,depth,is_dir,allocated_bytes,logical_bytes,descendant_count,mtime_unix_secs,category,explanation"
	)?;
	let mut emitted = 0_usize;
	if let Some(root) = tree.root_id() {
		visit_filtered(tree, root, 0, filter, &mut emitted, &mut |id, depth, out_count| {
			let idx = id.0 as usize;
			let path = tree.node_path(id);
			let is_dir = tree.flags[idx].contains(NodeFlags::IS_DIR);
			write_csv_field(&mut writer, &path)?;
			write!(
				writer,
				",{depth},{is_dir},{},{},{},{},{},",
				tree.allocated_bytes[idx],
				tree.logical_bytes[idx],
				tree.descendant_count[idx],
				tree.mtime_unix_secs[idx],
				category_slug(tree.category[idx]),
			)?;
			write_csv_field(&mut writer, tree.evidence[idx].explanation())?;
			writeln!(writer)?;
			*out_count += 1;
			Ok(())
		})?;
	}
	writer.flush()?;
	Ok(emitted)
}

/// Writes a concise, human-friendly Markdown Storage Observatory & Cleanup Report (`.md`).
///
/// # Errors
/// Returns `std::io::Error` if writing to `writer` fails.
pub fn export_markdown_report<W: Write>(
	tree: &ArenaTree,
	basket: Option<&CleanupBasket>,
	diff: Option<&SnapshotDiff>,
	filter: ExportFilter,
	mut writer: W,
) -> std::io::Result<()> {
	let Some(root) = tree.root_id() else {
		writeln!(writer, "# U.N. Storage Report\n\n_Empty snapshot._")?;
		return writer.flush();
	};
	let root_idx = root.0 as usize;
	let root_path = tree.node_path(root);

	writeln!(writer, "# U.N. Storage — Observatory Report")?;
	writeln!(writer)?;
	writeln!(writer, "- **Root**: `{root_path}`")?;
	writeln!(
		writer,
		"- **Total Indexed**: {} nodes ({} unique path segments)",
		tree.len(),
		tree.segments.len()
	)?;
	writeln!(
		writer,
		"- **Physical Allocated**: **{}** (Logical: {})",
		format_bytes(tree.allocated_bytes[root_idx]),
		format_bytes(tree.logical_bytes[root_idx])
	)?;
	if tree.volume_total_bytes > 0 {
		writeln!(
			writer,
			"- **Volume Capacity**: {} total / {} free",
			format_bytes(tree.volume_total_bytes),
			format_bytes(tree.volume_free_bytes)
		)?;
	}
	writeln!(writer)?;

	// Top actionable candidates (deduplicating nested children of an already-listed regenerable cache)
	let mut actionable: Vec<NodeId> = Vec::new();
	collect_top_actionable(tree, root, filter.min_allocated_bytes, filter.redact_sensitive, &mut actionable);
	actionable.sort_by(|&a, &b| tree.allocated_bytes[b.0 as usize].cmp(&tree.allocated_bytes[a.0 as usize]));
	let max_rows = filter.limit.unwrap_or(25);

	writeln!(writer, "## Actionable Cleanup & Archive Candidates")?;
	writeln!(writer)?;
	if actionable.is_empty() {
		writeln!(
			writer,
			"_No regenerable caches, virtual-disk slack, or cold archive candidates above {}._",
			format_bytes(filter.min_allocated_bytes)
		)?;
	} else {
		writeln!(writer, "| Category | Allocated | Files | Path | Basis |")?;
		writeln!(writer, "|---|---:|---:|---|---|")?;
		for &id in actionable.iter().take(max_rows) {
			let idx = id.0 as usize;
			writeln!(
				writer,
				"| `{}` | {} | {} | `{}` | {} |",
				category_slug(tree.category[idx]),
				format_bytes(tree.allocated_bytes[idx]),
				tree.descendant_count[idx],
				escape_md_inline(&tree.node_path(id)),
				tree.evidence[idx].explanation()
			)?;
		}
	}
	writeln!(writer)?;

	// Largest immediate/top consumers
	let mut top_dirs: Vec<NodeId> = tree
		.children_of(root)
		.filter(|&id| tree.allocated_bytes[id.0 as usize] >= filter.min_allocated_bytes)
		.collect();
	top_dirs.sort_by(|&a, &b| tree.allocated_bytes[b.0 as usize].cmp(&tree.allocated_bytes[a.0 as usize]));

	writeln!(writer, "## Top Root Consumers")?;
	writeln!(writer)?;
	writeln!(writer, "| Allocated | Logical | Items | Entry |")?;
	writeln!(writer, "|---:|---:|---:|---|")?;
	for &id in top_dirs.iter().take(max_rows) {
		let idx = id.0 as usize;
		writeln!(
			writer,
			"| {} | {} | {} | `{}` |",
			format_bytes(tree.allocated_bytes[idx]),
			format_bytes(tree.logical_bytes[idx]),
			tree.descendant_count[idx],
			escape_md_inline(&tree.node_path(id))
		)?;
	}
	writeln!(writer)?;

	if let Some(d) = diff {
		write_markdown_diff_section(&mut writer, d, max_rows)?;
	}

	if let Some(b) = basket {
		write_markdown_basket_section(&mut writer, tree, b)?;
	}

	writer.flush()
}

fn write_markdown_diff_section<W: Write>(writer: &mut W, d: &SnapshotDiff, max_rows: usize) -> std::io::Result<()> {
	writeln!(writer, "## Snapshot Time-Diff")?;
	writeln!(writer)?;
	let sign = if d.net_delta_allocated_bytes >= 0 { "+" } else { "-" };
	writeln!(
		writer,
		"- **Net Change**: **{sign}{}** (`{}` → `{}`)",
		format_bytes(d.net_delta_allocated_bytes.unsigned_abs()),
		format_bytes(d.older_total_allocated_bytes),
		format_bytes(d.newer_total_allocated_bytes),
	)?;
	writeln!(writer)?;
	if !d.top_growth.is_empty() {
		writeln!(writer, "| Change | Delta | New Size | Path |")?;
		writeln!(writer, "|---|---:|---:|---|")?;
		for entry in d.top_growth.iter().take(max_rows) {
			let tag = match entry.kind {
				DiffKind::Added => "NEW",
				DiffKind::Grew => "GREW",
				DiffKind::Shrank => "SHRANK",
				DiffKind::Removed => "REMOVED",
			};
			writeln!(
				writer,
				"| `{tag}` | ↑ +{} | {} | `{}` |",
				format_bytes(entry.delta_allocated_bytes.unsigned_abs()),
				format_bytes(entry.new_allocated_bytes),
				escape_md_inline(&entry.path)
			)?;
		}
		writeln!(writer)?;
	}
	Ok(())
}

fn write_markdown_basket_section<W: Write>(writer: &mut W, tree: &ArenaTree, b: &CleanupBasket) -> std::io::Result<()> {
	let bd = b.recovery_breakdown(tree);
	writeln!(writer, "## Cleanup Staging Basket")?;
	writeln!(writer)?;
	writeln!(
		writer,
		"- **Immediate Volume Recovery**: **{}** (VHDX compaction: {}, Archive destination needed: {})",
		format_bytes(bd.immediate_freed_bytes),
		format_bytes(bd.vhdx_compact_slack_bytes),
		format_bytes(bd.archive_destination_required_bytes),
	)?;
	writeln!(
		writer,
		"- **Freed After Emptying Trash**: **{}**",
		format_bytes(bd.trash_pending_empty_bytes)
	)?;
	if bd.pending_mcp_proposal_bytes > 0 {
		writeln!(
			writer,
			"- **Un-adopted MCP Proposals (Not Counted Above)**: {} ({} items awaiting user review)",
			format_bytes(bd.pending_mcp_proposal_bytes),
			b.mcp_proposals().len()
		)?;
	}
	if !b.items().is_empty() {
		writeln!(writer)?;
		writeln!(writer, "| Action | Projected | Provenance | Path | Reason |")?;
		writeln!(writer, "|---|---:|---|---|---|")?;
		for item in b.items() {
			let action = match &item.action {
				PlannedAction::MoveToTrash => "Trash",
				PlannedAction::MoveToArchive { .. } => "Archive Move",
				PlannedAction::CompactVhdxSlack => "Compact VHDX",
				PlannedAction::RemoveOldBuilds => "Old Build Versions",
			};
			let prov = if item.proposed_by_mcp { "MCP Proposal (Adopted)" } else { "User" };
			writeln!(
				writer,
				"| {action} | {} | {prov} | `{}` | {} |",
				format_bytes(item.reclaimable_bytes),
				escape_md_inline(&tree.node_path(item.node)),
				escape_md_inline(&item.reason),
			)?;
		}
	}
	Ok(())
}

fn collect_top_actionable(tree: &ArenaTree, node: NodeId, min_bytes: u64, redact_sensitive: bool, out: &mut Vec<NodeId>) {
	let idx = node.0 as usize;
	if tree.allocated_bytes[idx] < min_bytes {
		return;
	}
	if matches!(
		tree.category[idx],
		ReclaimCategory::RegenerableCache | ReclaimCategory::VirtualDiskSlack | ReclaimCategory::ColdArchiveCandidate
	) {
		out.push(node);
		// Stop descending into a regenerable cache directory (`node_modules/`, `target/`) so we report the clean root unit!
		return;
	}
	if redact_sensitive && tree.flags[idx].contains(NodeFlags::IS_SENSITIVE_DIR) {
		return;
	}
	for child in tree.children_of(node) {
		collect_top_actionable(tree, child, min_bytes, redact_sensitive, out);
	}
}

fn visit_filtered<F>(
	tree: &ArenaTree,
	node: NodeId,
	depth: u32,
	filter: ExportFilter,
	emitted: &mut usize,
	emit: &mut F,
) -> std::io::Result<()>
where
	F: FnMut(NodeId, u32, &mut usize) -> std::io::Result<()>,
{
	if filter.limit.is_some_and(|max| *emitted >= max) {
		return Ok(());
	}
	let idx = node.0 as usize;
	if tree.allocated_bytes[idx] < filter.min_allocated_bytes {
		return Ok(());
	}

	let actionable_match = !filter.only_actionable
		|| matches!(
			tree.category[idx],
			ReclaimCategory::RegenerableCache | ReclaimCategory::VirtualDiskSlack | ReclaimCategory::ColdArchiveCandidate
		);

	if actionable_match {
		emit(node, depth, emitted)?;
	}

	if filter.max_depth.is_some_and(|max_d| depth >= max_d) {
		return Ok(());
	}
	if filter.redact_sensitive && tree.flags[idx].contains(NodeFlags::IS_SENSITIVE_DIR) {
		return Ok(());
	}

	// Collect children and visit largest-first so `--limit` always yields the heaviest subtrees!
	let mut children: Vec<NodeId> = tree
		.children_of(node)
		.filter(|&c| tree.allocated_bytes[c.0 as usize] >= filter.min_allocated_bytes)
		.collect();
	children.sort_by(|&a, &b| tree.allocated_bytes[b.0 as usize].cmp(&tree.allocated_bytes[a.0 as usize]));

	for child in children {
		if filter.limit.is_some_and(|max| *emitted >= max) {
			break;
		}
		visit_filtered(tree, child, depth + 1, filter, emitted, emit)?;
	}
	Ok(())
}

fn write_json_escaped<W: Write>(writer: &mut W, text: &str) -> std::io::Result<()> {
	for ch in text.chars() {
		match ch {
			'"' => writer.write_all(b"\\\"")?,
			'\\' => writer.write_all(b"\\\\")?,
			'\n' => writer.write_all(b"\\n")?,
			'\r' => writer.write_all(b"\\r")?,
			'\t' => writer.write_all(b"\\t")?,
			c if c.is_control() => write!(writer, "\\u{:04x}", c as u32)?,
			c => {
				let mut buf = [0_u8; 4];
				writer.write_all(c.encode_utf8(&mut buf).as_bytes())?;
			}
		}
	}
	Ok(())
}

fn write_csv_field<W: Write>(writer: &mut W, text: &str) -> std::io::Result<()> {
	if text.contains([',', '"', '\n', '\r']) {
		writer.write_all(b"\"")?;
		for b in text.as_bytes() {
			if *b == b'"' {
				writer.write_all(b"\"\"")?;
			} else {
				writer.write_all(&[*b])?;
			}
		}
		writer.write_all(b"\"")
	} else {
		writer.write_all(text.as_bytes())
	}
}

fn escape_md_inline(text: &str) -> String {
	text.replace('|', "\\|").replace('`', "'")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn redacts_sensitive_dir_children_and_formats_jsonl_csv_markdown() {
		let mut tree = ArenaTree::with_capacity(8);
		tree.root_path = "/srv/workspace".to_owned();
		let root = tree.add_node(NodeId::NONE, "workspace", 0, 0, 100, NodeFlags::IS_DIR);
		let ssh = tree.add_node(root, ".ssh", 0, 0, 100, NodeFlags::IS_DIR);
		let _secret = tree.add_node(ssh, "id_ed25519", 4096, 4096, 100, NodeFlags::default());
		let cache = tree.add_node(root, "__pycache__", 0, 0, 100, NodeFlags::IS_DIR);
		let _pyc = tree.add_node(cache, "mod.pyc", 20_000_000, 20_971_520, 100, NodeFlags::default());
		tree.rollup_subtree_sizes();

		let filter = ExportFilter {
			min_allocated_bytes: 1,
			..ExportFilter::default()
		};

		let mut jsonl = Vec::new();
		export_jsonl(&tree, filter, &mut jsonl).unwrap();
		let jsonl_str = String::from_utf8(jsonl).unwrap();
		assert!(jsonl_str.contains("\"/srv/workspace/.ssh\""));
		assert!(!jsonl_str.contains("id_ed25519"), "private key filename must be redacted!");
		assert!(jsonl_str.contains("__pycache__"));

		let mut csv = Vec::new();
		export_streaming_csv(&tree, filter, &mut csv).unwrap();
		let csv_str = String::from_utf8(csv).unwrap();
		assert!(!csv_str.contains("id_ed25519"));

		let mut md = Vec::new();
		export_markdown_report(&tree, None, None, filter, &mut md).unwrap();
		let md_str = String::from_utf8(md).unwrap();
		assert!(md_str.contains("regenerable_cache"));
	}
}
