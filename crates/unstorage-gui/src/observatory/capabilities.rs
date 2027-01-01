//! Single-source-of-truth capability matrix (`evaluate_node_capabilities`).
//!
//! Every interactive control — checkboxes, inline buttons, right-panel primary CTAs,
//! right-click context menu items, and keyboard shortcuts (`Space` / `Delete` / `Enter`) —
//! queries this pure function so UI affordances and safety guards never diverge.

use unstorage_core::NodeId as Id;
use unstorage_scan::{parse_wsl_virtual_target, resolve_vhdx_host_path, validate_wsl_guest_delete_path};

use super::survey::State;
use super::survey::data::Data;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct NodeCapabilities {
	pub can_stage_delete: bool,
	pub can_stage_archive: bool,
	pub can_pick_rust_scope: bool,
	pub can_compact_vhdx_now: bool,
	pub can_empty_recycle_bin: bool,
	pub can_open_in_os: bool,
	pub can_copy_wsl_cmd: bool,
	pub is_protected: bool,
	pub is_cleaned: bool,
	pub is_staged: bool,
	pub is_partial: bool,
}

/// Evaluates every allowed operation for `id` given current app state `s` and tree data `d`.
pub(super) fn evaluate_node_capabilities(s: &State, d: &Data, id: Id) -> NodeCapabilities {
	let idx = id.0 as usize;
	if idx >= d.t.len() {
		return NodeCapabilities::default();
	}

	let executing = s.is_busy_executing();
	let is_recycle = State::is_recycle_bin_node(d, id);
	let is_vhdx_slack = State::is_vhdx_slack_node(d, id);
	let is_wsl_guest = !is_vhdx_slack && d.t.is_virtual_guest_node(id);
	let recycle_empty = is_recycle && s.live_recycle_bytes().is_some_and(|b| b < (16 << 20));
	let is_cleaned = recycle_empty || s.is_node_cleaned(id);
	let is_staged = !is_cleaned && s.is_node_staged(id);
	let branch_b = if is_staged || is_cleaned {
		0
	} else {
		s.basket_branch_bytes_for(id)
	};
	let is_partial = !is_staged && branch_b > 0;
	let bytes = if s.is_used_up(d, id) { 0 } else { d.removable(id) };
	let is_protected = id == Id(0) || (!is_vhdx_slack && !is_recycle && State::is_protected_ui_container(d, id));

	let can_empty_recycle_bin = !executing && is_recycle && !is_cleaned && bytes > 0;
	let can_compact_vhdx_now =
		!executing && is_vhdx_slack && !is_cleaned && bytes > 0 && resolve_vhdx_host_path(&d.path(id), &d.t.root_path).is_some();

	let raw_path = d.path(id);
	let wsl_deletable = if is_wsl_guest {
		parse_wsl_virtual_target(&raw_path, &d.t.root_path)
			.is_some_and(|(_, guest_path)| validate_wsl_guest_delete_path(&guest_path).is_ok())
	} else {
		true
	};

	let can_stage_delete =
		!executing && !is_cleaned && id != Id(0) && !is_recycle && bytes > 0 && (can_compact_vhdx_now || (!is_protected && wsl_deletable));

	// Moving takes the whole item; temporary files still in use must not go along.
	let can_stage_archive = can_stage_delete && !is_vhdx_slack && bytes == d.t.allocated_bytes[idx];
	let path = std::path::Path::new(&raw_path);
	let locked = d.protection.blocks(path, false);
	let is_protected = is_protected || d.protection.blocks(path, true);
	let can_stage_archive = can_stage_archive && !is_protected;
	let can_stage_delete = can_stage_delete && !locked;
	let can_empty_recycle_bin = can_empty_recycle_bin && !locked;
	let can_compact_vhdx_now = can_compact_vhdx_now && !locked;
	let can_pick_rust_scope = !locked && !executing && !is_cleaned && !is_protected && wsl_deletable && State::is_rust_surgical(d, id);
	let can_open_in_os = !is_vhdx_slack && !is_wsl_guest;
	let can_copy_wsl_cmd = is_wsl_guest;

	NodeCapabilities {
		can_stage_delete,
		can_stage_archive,
		can_pick_rust_scope,
		can_compact_vhdx_now,
		can_empty_recycle_bin,
		can_open_in_os,
		can_copy_wsl_cmd,
		is_protected,
		is_cleaned,
		is_staged,
		is_partial,
	}
}
