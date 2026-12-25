//! Safe Local Model Context Protocol (`stdio`) server contract for **U.N. Storage**.
//!
//! Security Invariant: MCP tools are strictly **Read-Only** or **Basket-Staging-Only**.
//! No MCP tool is ever permitted to delete, move, truncate, or compact files autonomously;
//! destructive execution requires explicit human confirmation inside the `UNUIT` desktop UI.

pub mod server;

pub use server::{McpServer, McpServerConfig};
use unstorage_core::{ArenaTree, CleanupBasket, NodeId, PlannedAction, StagedCandidate};

/// Stages an external MCP client proposal into the human-reviewed [`CleanupBasket`] with `proposed_by_mcp = true`.
///
/// # Errors
/// Rejects proposals targeting protected system or VCS (`.git`) directories.
pub fn stage_mcp_proposal(
	tree: &ArenaTree,
	basket: &mut CleanupBasket,
	node: NodeId,
	action: PlannedAction,
	reason: impl Into<String>,
) -> Result<(), &'static str> {
	let idx = node.0 as usize;
	let reclaimable_bytes = tree.allocated_bytes.get(idx).copied().unwrap_or(0);
	basket.stage(
		tree,
		StagedCandidate {
			node,
			action,
			reclaimable_bytes,
			reason: reason.into(),
			proposed_by_mcp: true,
		},
	)
}

/// Safety capability class of an exposed MCP tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpSafetyClass {
	/// Pure read-only query over an in-memory index or saved `.unsnap` snapshot.
	ReadOnlyQuery,
	/// Appends non-destructive candidate proposals to the user's GUI Cleanup Staging Basket.
	StageProposalOnly,
}

/// Static descriptor of a local MCP tool exposed by `unstorage mcp`.
#[derive(Debug, Clone, Copy)]
pub struct McpToolSpec {
	pub name: &'static str,
	pub safety: McpSafetyClass,
	pub summary: &'static str,
}

/// Canonical catalog of local Model Context Protocol (`stdio`) tools.
pub const MCP_TOOLS: &[McpToolSpec] = &[
	McpToolSpec {
		name: "storage_overview",
		safety: McpSafetyClass::ReadOnlyQuery,
		summary: "Summarize volume usage, top root consumers, and reclaimable category totals.",
	},
	McpToolSpec {
		name: "query_top_consumers",
		safety: McpSafetyClass::ReadOnlyQuery,
		summary: "Query largest directories or files under a scoped root within <50ms without recursive shell scans.",
	},
	McpToolSpec {
		name: "find_regenerable_caches",
		safety: McpSafetyClass::ReadOnlyQuery,
		summary: "List safe-to-rebuild build/package caches (with 3-tier surgical Rust target/ trim breakdowns) filtered by age.",
	},
	McpToolSpec {
		name: "inspect_wsl_vhdx_slack",
		safety: McpSafetyClass::ReadOnlyQuery,
		summary: "Inspect Windows WSL2 .vhdx physical allocation vs guest ext4 used space and internal top directories.",
	},
	McpToolSpec {
		name: "diff_snapshots",
		safety: McpSafetyClass::ReadOnlyQuery,
		summary: "Compare two .unsnap storage snapshots and rank subtrees with the largest byte growth.",
	},
	McpToolSpec {
		name: "discover_tidying_insights",
		safety: McpSafetyClass::ReadOnlyQuery,
		summary: "Surface 3-tier transparent tidying insights (safe caches, human review trays, tool/Steam handoffs) with factual detection recipes.",
	},
	McpToolSpec {
		name: "propose_cleanup_basket",
		safety: McpSafetyClass::StageProposalOnly,
		summary: "Propose caches proven to be rebuildable (`proposable_paths` of find_regenerable_caches) for human review. Source code, documents, and anything unproven are refused. Never deletes or modifies files.",
	},
];

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn mcp_catalog_never_exposes_direct_destructive_tools() {
		assert!(!MCP_TOOLS.is_empty());
		for tool in MCP_TOOLS {
			assert!(matches!(
				tool.safety,
				McpSafetyClass::ReadOnlyQuery | McpSafetyClass::StageProposalOnly
			));
			assert!(!tool.name.contains("delete") && !tool.name.contains("remove"));
		}
	}
}
