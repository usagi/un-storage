//! Cleanup execution preflight validation model and reproducible Dry-Run script generators
//! (PowerShell & POSIX `sh`).
//!
//! Safety Guarantees:
//! - Only user-adopted [`crate::CleanupBasket::items`] are eligible for planning; un-adopted external
//!   [`crate::CleanupBasket::mcp_proposals`] are strictly excluded and reported as `unconfirmed_mcp_proposal_count`.
//! - Flags same-volume archive moves (`0 B` net free-space gain), insufficient destination free space,
//!   protected subtrees, post-snapshot modifications (`TOCTOU` staleness), and unexpected reparse points.
//! - Generated scripts use OS Recycle Bin / `FreeDesktop` Trash and structure-preserving archive moves,
//!   never raw permanent deletion (`Remove-Item -Recurse -Force` / `rm -rf`).

use std::fmt::Write as _;

use crate::{NodeId, PlannedAction, format_bytes, split_virtual_guest_path};

/// Severity of a preflight finding on a staged cleanup candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanIssueSeverity {
	/// Prevents safe execution of this candidate.
	Blocker,
	/// Non-fatal notice (e.g., item already absent on disk).
	Warning,
}

/// Specific preflight validation check result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanIssueKind {
	/// Candidate is inside a protected OS or VCS (`.git`) boundary.
	ProtectedSubtree,
	/// Candidate refers to a path inside a virtual `.vhdx` image rather than a host filesystem entry.
	VirtualGuestPathNotDirectlyMovable,
	/// Archive move destination resides on the exact same physical volume as the source (`0 B` net free space gained).
	SameVolumeArchiveZeroGain { volume_identity: String },
	/// Destination free space could not be verified.
	DestinationUnavailable,
	/// Archive destination volume lacks sufficient free space for the cumulative planned archive batch.
	InsufficientDestinationSpace {
		destination_root: String,
		required_bytes: u64,
		available_bytes: u64,
	},
	/// Candidate is a Cargo output directory that also holds files Cargo did not create.
	ContainsForeignFiles { bytes: u64 },
	/// Target no longer exists on disk at preflight time.
	MissingOnDisk,
	/// Target changed into a symlink or junction reparse point after scanning (`TOCTOU` guard).
	UnexpectedReparsePoint,
	/// Target or immediate metadata was modified after the snapshot timestamp.
	ModifiedSinceSnapshot {
		scanned_at_unix_secs: i64,
		current_mtime_unix_secs: i64,
	},
}

/// Preflight issue attached to a [`ValidatedPlanItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanIssue {
	pub severity: PlanIssueSeverity,
	pub kind: PlanIssueKind,
	pub message: String,
}

/// Single deduplicated, preflight-checked cleanup item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedPlanItem {
	pub archive_volume: Option<String>,
	pub node: NodeId,
	pub source_path: String,
	/// Relative path under `root_path` preserved when archiving to another volume.
	pub relative_path: String,
	pub is_dir: bool,
	/// Temporary files lie in or around it, see [`crate::needs_live_check`].
	pub needs_live_check: bool,
	pub action: PlannedAction,
	pub projected_bytes: u64,
	pub proposed_by_mcp: bool,
	pub reason: String,
	pub issues: Vec<PlanIssue>,
}

impl ValidatedPlanItem {
	/// Returns `true` when the item exists on disk and has zero [`PlanIssueSeverity::Blocker`] issues.
	#[must_use]
	pub fn is_executable(&self) -> bool {
		!self
			.issues
			.iter()
			.any(|i| i.severity == PlanIssueSeverity::Blocker || matches!(i.kind, PlanIssueKind::MissingOnDisk))
	}
}

impl ValidatedPlanItem {
	/// Only the app can tell what is in use among temporary files or which builds are old, so a script never touches them.
	fn is_for_the_app_only(&self) -> bool {
		match self.action {
			PlannedAction::MoveToTrash | PlannedAction::MoveToArchive { .. } => {
				self.needs_live_check || split_virtual_guest_path(&self.source_path).is_some()
			}
			PlannedAction::RemoveOldBuilds | PlannedAction::CompactVhdxSlack => true,
		}
	}
}

/// A script may run long after the scan, so it looks for later changes and for temporary files itself, and like the app
/// for repositories, links, and files of a cloud service. Only the app can tell another item with older dates apart.
const PS_GUARD: &str = r#"# Another file or folder with older dates in the place of a scanned one is not noticed here. The app notices it.
function Test-Unchanged([string]$path, [switch]$Move) {
	$since = [DateTimeOffset]::FromUnixTimeSeconds($scanned).UtcDateTime
	$item = Get-Item -LiteralPath $path -Force
	$isLink = [bool]($item.Attributes -band [IO.FileAttributes]::ReparsePoint)
	$all = @($item) + @(if (-not $isLink) { Get-ChildItem -LiteralPath $path -Recurse -Force })
	$found = if ($isLink) { $item } else { $all | Where-Object {
		$_.LastWriteTimeUtc -ge $since -or $_.CreationTimeUtc -ge $since -or
		($_.PSIsContainer -and $_.Name -in 'temp', 'tmp') -or
		(-not $Move -and $_.Name -in '.git', '.hg', '.svn') -or
		(($_.Attributes -band [IO.FileAttributes]::ReparsePoint) -and ($Move -or -not $_.LinkType))
	} | Select-Object -First 1 }
	if ($found) { Write-Warning "Kept, because it changed after the scan or holds something the script leaves alone: $($found.FullName)" }
	return -not $found
}"#;

const SH_GUARD: &str = r#"# Another file or folder with older dates in the place of a scanned one is not noticed here. The app notices it.
unchanged() {
	[ ! -L "$1" ] || { echo "Kept, because it is a link now: $1" >&2; return 1; }
	SINCE="@$((SCANNED - 1)).999999999"
	FOUND="$(find "$1" \( -newermt "$SINCE" -o -newerct "$SINCE" -o -type d \( -iname temp -o -iname tmp \) \) -print -quit)" || return 1
	if [ -z "$FOUND" ] && [ "${2:-}" != move ]; then
		FOUND="$(find "$1" \( -name .git -o -name .hg -o -name .svn \) -print -quit)" || return 1
	fi
	[ -z "$FOUND" ] || { echo "Kept, because it changed after the scan or holds something the script leaves alone: $FOUND" >&2; return 1; }
}"#;

/// Complete preflight-checked execution plan derived from a [`crate::CleanupBasket`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCleanupPlan {
	pub root_path: String,
	pub scanned_at_unix_secs: i64,
	pub items: Vec<ValidatedPlanItem>,
	pub executable_immediate_freed_bytes: u64,
	pub executable_trash_bytes: u64,
	pub blocked_item_count: usize,
	pub missing_item_count: usize,
	/// Count of un-adopted external MCP proposals left untouched outside this plan.
	pub unconfirmed_mcp_proposal_count: usize,
}

impl ValidatedCleanupPlan {
	#[must_use]
	pub fn executable_item_count(&self) -> usize {
		self.items.iter().filter(|i| i.is_executable()).count()
	}

	/// Items a saved script handles.
	fn scripted(&self) -> impl Iterator<Item = &ValidatedPlanItem> {
		self.items.iter().filter(|i| i.is_executable() && !i.is_for_the_app_only())
	}

	fn scripted_trash_bytes(&self) -> u64 {
		self.scripted()
			.filter(|i| i.action == PlannedAction::MoveToTrash)
			.fold(0, |sum, i| sum.saturating_add(i.projected_bytes))
	}

	/// Generates a human-auditable Windows PowerShell script that sends `MoveToTrash` items to the
	/// Windows Recycle Bin (never `Remove-Item -Force`), preserves directory structure on archive moves,
	/// and names what only the app can do.
	#[must_use]
	pub fn render_powershell_script(&self, dry_run_only: bool) -> String {
		let mut out = String::with_capacity(2048);
		let _ = writeln!(out, "# U.N. Storage — Cleanup Execution Plan (PowerShell)");
		let _ = writeln!(
			out,
			"# Mode: {} | Items in this script: {} | Blocked: {} | Recycle Bin: {}",
			if dry_run_only {
				"DRY-RUN PREVIEW"
			} else {
				"SAFE RECYCLE-BIN & ARCHIVE"
			},
			self.scripted().count(),
			self.blocked_item_count,
			format_bytes(self.scripted_trash_bytes()),
		);
		let _ = writeln!(out, "$ErrorActionPreference = 'Stop'");
		let _ = writeln!(out, "Add-Type -AssemblyName Microsoft.VisualBasic");
		let _ = writeln!(out, "$scanned = {}", self.scanned_at_unix_secs);
		let _ = writeln!(out, "{PS_GUARD}");
		let _ = writeln!(out);

		for item in &self.items {
			if !item.is_executable() {
				let reasons: Vec<&str> = item.issues.iter().map(|i| i.message.as_str()).collect();
				let _ = writeln!(
					out,
					"# [SKIPPED] {} ({}) — {}",
					item.source_path,
					format_bytes(item.projected_bytes),
					reasons.join("; ")
				);
				continue;
			}

			if item.is_for_the_app_only() {
				let _ = writeln!(out, "# [IN THE APP ONLY] {}", item.source_path);
				continue;
			}

			let escaped_src = ps_single_quote(&item.source_path);
			let _ = writeln!(
				out,
				"# {} ({}) — {}",
				item.source_path,
				format_bytes(item.projected_bytes),
				item.reason
			);
			match &item.action {
				PlannedAction::MoveToTrash => {
					if dry_run_only {
						let _ = writeln!(out, "Write-Host '[DRY-RUN RecycleBin] ' {escaped_src}");
					} else if item.is_dir {
						let _ = writeln!(
							out,
							"if (Test-Unchanged {escaped_src}) {{ [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory({escaped_src}, 'OnlyErrorDialogs', 'SendToRecycleBin') }}"
						);
					} else {
						let _ = writeln!(
							out,
							"if (Test-Unchanged {escaped_src}) {{ [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile({escaped_src}, 'OnlyErrorDialogs', 'SendToRecycleBin') }}"
						);
					}
				}
				PlannedAction::MoveToArchive { destination_root } => {
					let dst_full = join_archive_destination(destination_root, &item.relative_path);
					let escaped_dst = ps_single_quote(&dst_full);
					if dry_run_only {
						let _ = writeln!(out, "Write-Host '[DRY-RUN ArchiveMove] ' {escaped_src} ' -> ' {escaped_dst}");
					} else {
						let _ = writeln!(out, "if (Test-Unchanged {escaped_src} -Move) {{");
						let _ = writeln!(out, "$dstParent = Split-Path -Parent {escaped_dst}");
						let _ = writeln!(
							out,
							"if ($dstParent -and -not (Test-Path -LiteralPath $dstParent)) {{ New-Item -ItemType Directory -Path $dstParent -Force | Out-Null }}"
						);
						let _ = writeln!(out, "Move-Item -LiteralPath {escaped_src} -Destination {escaped_dst} }}");
					}
				}
				// Handled above.
				PlannedAction::RemoveOldBuilds | PlannedAction::CompactVhdxSlack => {}
			}
			let _ = writeln!(out);
		}
		out
	}

	/// Generates a human-auditable POSIX `sh` script using `gio trash` (`FreeDesktop` Trash) and structure-preserving `mv`.
	#[must_use]
	pub fn render_posix_sh_script(&self, dry_run_only: bool) -> String {
		let mut out = String::with_capacity(2048);
		let _ = writeln!(out, "#!/bin/sh");
		let _ = writeln!(out, "# U.N. Storage — Cleanup Execution Plan (POSIX sh)");
		let _ = writeln!(
			out,
			"# Mode: {} | Items in this script: {} | Blocked: {} | Trash: {}",
			if dry_run_only {
				"DRY-RUN PREVIEW"
			} else {
				"SAFE FREEDESKTOP TRASH & ARCHIVE"
			},
			self.scripted().count(),
			self.blocked_item_count,
			format_bytes(self.scripted_trash_bytes()),
		);
		let _ = writeln!(out, "set -eu");
		let _ = writeln!(out, "SCANNED={}", self.scanned_at_unix_secs);
		let _ = writeln!(out, "{SH_GUARD}");
		let _ = writeln!(out);

		for item in &self.items {
			if !item.is_executable() {
				let reasons: Vec<&str> = item.issues.iter().map(|i| i.message.as_str()).collect();
				let _ = writeln!(
					out,
					"# [SKIPPED] {} ({}) — {}",
					item.source_path,
					format_bytes(item.projected_bytes),
					reasons.join("; ")
				);
				continue;
			}

			if item.is_for_the_app_only() {
				let _ = writeln!(out, "# [IN THE APP ONLY] {}", item.source_path);
				continue;
			}

			let quoted_src = sh_single_quote(&item.source_path);
			let _ = writeln!(
				out,
				"# {} ({}) — {}",
				item.source_path,
				format_bytes(item.projected_bytes),
				item.reason
			);
			match &item.action {
				PlannedAction::MoveToTrash => {
					if dry_run_only {
						let _ = writeln!(out, "printf '[DRY-RUN Trash] %s\\n' {quoted_src}");
					} else {
						let _ = writeln!(out, "if unchanged {quoted_src}; then gio trash -- {quoted_src}; fi");
					}
				}
				PlannedAction::MoveToArchive { destination_root } => {
					let dst_full = join_archive_destination_unix(destination_root, &item.relative_path);
					let quoted_dst = sh_single_quote(&dst_full);
					if dry_run_only {
						let _ = writeln!(out, "printf '[DRY-RUN ArchiveMove] %s -> %s\\n' {quoted_src} {quoted_dst}");
					} else {
						let _ = writeln!(
							out,
							"if unchanged {quoted_src} move; then mkdir -p -- \"$(dirname -- {quoted_dst})\"; mv -n -- {quoted_src} {quoted_dst}; fi"
						);
					}
				}
				// Handled above.
				PlannedAction::RemoveOldBuilds | PlannedAction::CompactVhdxSlack => {}
			}
			let _ = writeln!(out);
		}
		out
	}
}

/// Computes the relative path of `full_path` under `root_path` so directory hierarchy is preserved on archive moves.
#[must_use]
pub fn compute_relative_archive_subpath(root_path: &str, full_path: &str) -> String {
	let norm_root = root_path.replace('\\', "/");
	let norm_full = full_path.replace('\\', "/");
	let trimmed_root = norm_root.trim_end_matches('/');
	if let Some(rest) = norm_full.strip_prefix(trimmed_root) {
		let clean = rest.trim_start_matches('/');
		if !clean.is_empty() {
			return clean.to_owned();
		}
	}
	norm_full
		.rsplit_once('/')
		.map_or_else(|| norm_full.clone(), |(_, leaf)| leaf.to_owned())
}

fn join_archive_destination(dest_root: &str, rel: &str) -> String {
	let sep = if dest_root.contains('\\') { '\\' } else { '/' };
	let base = dest_root.trim_end_matches(['/', '\\']);
	let normalized_rel = if sep == '\\' {
		rel.replace('/', "\\")
	} else {
		rel.replace('\\', "/")
	};
	format!("{base}{sep}{}", normalized_rel.trim_start_matches(['/', '\\']))
}

fn join_archive_destination_unix(dest_root: &str, rel: &str) -> String {
	let base = dest_root.trim_end_matches(['/', '\\']).replace('\\', "/");
	let clean_rel = rel.replace('\\', "/");
	format!("{base}/{}", clean_rel.trim_start_matches('/'))
}

fn ps_single_quote(raw: &str) -> String {
	format!("'{}'", raw.replace('\'', "''"))
}

fn sh_single_quote(raw: &str) -> String {
	format!("'{}'", raw.replace('\'', "'\"'\"'"))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn renders_safe_recycle_bin_and_archive_scripts_never_rm_rf() {
		let plan = ValidatedCleanupPlan {
			root_path: "C:/workspace".to_owned(),
			scanned_at_unix_secs: 1_800_000_000,
			items: vec![
				ValidatedPlanItem {
					archive_volume: None,
					node: NodeId(2),
					source_path: "C:/workspace/app/target".to_owned(),
					relative_path: "app/target".to_owned(),
					is_dir: true,
					needs_live_check: false,
					action: PlannedAction::MoveToTrash,
					projected_bytes: 104_857_600,
					proposed_by_mcp: false,
					reason: "Rust build cache".to_owned(),
					issues: Vec::new(),
				},
				ValidatedPlanItem {
					archive_volume: None,
					node: NodeId(3),
					source_path: "C:/workspace/runs/R01".to_owned(),
					relative_path: "runs/R01".to_owned(),
					is_dir: true,
					needs_live_check: false,
					action: PlannedAction::MoveToArchive {
						destination_root: "R:/Archive".to_owned(),
					},
					projected_bytes: 536_870_912,
					proposed_by_mcp: false,
					reason: "Cold experiment run".to_owned(),
					issues: Vec::new(),
				},
				ValidatedPlanItem {
					archive_volume: None,
					node: NodeId(4),
					source_path: "C:/workspace/app/tmp".to_owned(),
					relative_path: "app/tmp".to_owned(),
					is_dir: true,
					needs_live_check: true,
					action: PlannedAction::MoveToTrash,
					projected_bytes: 1 << 40,
					proposed_by_mcp: false,
					reason: String::new(),
					issues: Vec::new(),
				},
			],
			executable_immediate_freed_bytes: 536_870_912,
			executable_trash_bytes: 104_857_600,
			blocked_item_count: 0,
			missing_item_count: 0,
			unconfirmed_mcp_proposal_count: 1,
		};

		let ps1 = plan.render_powershell_script(false);
		assert!(ps1.contains("SendToRecycleBin"));
		assert!(!ps1.contains("Remove-Item"));
		// Nothing goes without a look at the disk.
		for line in ps1.lines().filter(|l| l.contains("SendToRecycleBin')")) {
			assert!(line.starts_with("if (Test-Unchanged '"), "{line}");
		}
		assert!(ps1.contains("'R:/Archive/runs/R01'"));
		assert!(
			ps1.contains("Items in this script: 2 ") && ps1.contains("Recycle Bin: 100"),
			"{ps1}"
		);
		assert!(ps1.contains("# [IN THE APP ONLY] C:/workspace/app/tmp"));

		let sh = plan.render_posix_sh_script(false);
		assert!(sh.contains("gio trash --"));
		assert!(!sh.contains("rm -rf"));
		assert!(sh.contains("mv -n --"));
	}
}
