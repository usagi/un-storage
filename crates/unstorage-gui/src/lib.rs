//! Native cross-platform desktop UI arrangement for **U.N. Storage**, built on `UNUIT`.
//!
//! Combines a central visual Sunburst / noise-aggregated Treemap observatory stage with
//! virtualized tree/table panels and the human-confirmed Cleanup Staging Basket.

use unstorage_core::ReclaimCategory;
use unuit::{
	Bounds,
	layout::{Dock, Edge, Stage},
};

#[cfg(feature = "observatory")]
pub mod observatory;

/// Computed panel geometry for the main U.N. Storage observatory workspace.
pub type ObservatoryFrame = Stage<3>;

/// Returns a concise human-readable label for a [`ReclaimCategory`] badge in the UI.
#[must_use]
pub const fn category_badge_label(cat: ReclaimCategory) -> &'static str {
	match cat {
		ReclaimCategory::RegenerableCache => "Regenerable Cache",
		ReclaimCategory::VirtualDiskSlack => "VHDX Slack",
		ReclaimCategory::ColdArchiveCandidate => "Cold Archive",
		ReclaimCategory::ProtectedSystemOrVcs => "Protected",
		ReclaimCategory::RegularContent => "Content",
	}
}

/// Computes the responsive `UNUIT` dock stage for a given window `[width, height]`:
/// - Top toolbar (`48` logical units): Drive / WSL `.vhdx` selector, Snapshot Diff toggle, Recovery Gauge
/// - Left tree/category rail (`220..300`, collapses second on narrow widths)
/// - Right Cleanup Staging Basket & Inspector (`260..360`, collapses first on narrow widths)
/// - Center visual Sunburst / Treemap + virtualized table stage (minimum `460 × 300`)
#[must_use]
pub fn arrange_observatory(window_bounds: Bounds) -> Option<ObservatoryFrame> {
	window_bounds
		.stage(
			[460.0, 300.0],
			[
				Dock::fixed(Edge::Top, 48.0),
				Dock::new(Edge::Left, 220.0, 300.0).collapse(2, 40.0),
				Dock::new(Edge::Right, 260.0, 360.0).collapse(1, 0.0),
			],
		)
		.ok()
}

#[cfg(test)]
mod tests {
	use unuit::area;

	use super::*;

	#[test]
	fn observatory_stage_arranges_desktop_and_collapses_gracefully() {
		let wide = area(0.0, 0.0, 1440.0, 900.0);
		let stage_wide = arrange_observatory(wide).expect("1440x900 desktop must fit full 3-pane observatory");
		assert!(stage_wide.center.w >= 460.0);
		assert!(stage_wide.center.h >= 300.0);

		let compact = area(0.0, 0.0, 760.0, 560.0);
		let stage_compact = arrange_observatory(compact).expect("760x560 window must collapse side docks while preserving center stage");
		assert!(stage_compact.center.w >= 460.0);
		assert_eq!(category_badge_label(ReclaimCategory::VirtualDiskSlack), "VHDX Slack");
	}
}
