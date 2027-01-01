//! Application-owned trees and files that must survive bulk operations.
use crate::{ArenaTree, NodeFlags, NodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
	Game,
	Steam,
	Epic,
	Gog,
	Unreal,
	Project,
	Photos,
	Backup,
	Sync,
	VirtualMachine,
	Model,
	Container,
	Saves,
}

impl Owner {
	#[must_use]
	pub const fn label(self, ja: bool) -> &'static str {
		let (j, e) = match self {
			Self::Game => ("ゲーム配信データ · ランチャーで管理", "Game data · use the launcher"),
			Self::Steam => ("Steam · ストレージ設定で管理", "Steam · use Storage settings"),
			Self::Epic => ("Epic Games · ライブラリで管理", "Epic Games · use Library"),
			Self::Gog => ("GOG · インストール先を確認", "GOG · check installation"),
			Self::Unreal => ("Unreal Engine · ゲームの配信データ", "Unreal Engine · game content"),
			Self::Project => ("制作プロジェクト · 素材との参照を保護", "Creative project · preserve linked media"),
			Self::Photos => ("写真ライブラリ · 写真管理アプリで確認", "Photo library · use the photo manager"),
			Self::Backup => ("バックアップ · 復旧用の複製を保護", "Backup · preserve recovery copies"),
			Self::Sync => ("同期フォルダー · 他の端末への影響を確認", "Sync folder · check other devices"),
			Self::VirtualMachine => ("仮想マシン · 管理アプリで確認", "Virtual machine · check the VM manager"),
			Self::Model => ("モデル・学習データの可能性 · 作成元を確認", "Possible model weights · check origin"),
			Self::Container => ("コンテナ · 管理ツールで確認", "Containers · use the runtime"),
			Self::Saves => ("セーブデータ · ゲーム内で管理", "Game saves · manage in game"),
		};
		if ja { j } else { e }
	}
}

fn ends(name: &str, suffix: &str) -> bool {
	name.get(name.len().saturating_sub(suffix.len())..)
		.is_some_and(|s| s.eq_ignore_ascii_case(suffix))
}
/// A directory name with a specific ownership convention.
#[must_use]
pub fn directory(name: &str) -> Option<Owner> {
	if ends(name, ".photoslibrary") || ends(name, ".lrcat-data") {
		return Some(Owner::Photos);
	}
	if ends(name, ".logicx") || ends(name, ".fcpbundle") {
		return Some(Owner::Project);
	}
	if ends(name, ".sparsebundle") {
		return Some(Owner::Backup);
	}
	match name.to_ascii_lowercase().as_str() {
		"steamapps" => Some(Owner::Steam),
		"saved games" | "savegames" | "savedata" => Some(Owner::Saves),
		"backups.backupdb" | "filehistory" | "windowsimagebackup" => Some(Owner::Backup),
		"onedrive" | "dropbox" | "syncthing" => Some(Owner::Sync),
		"virtual machines" | "virtualbox vms" => Some(Owner::VirtualMachine),
		_ => None,
	}
}
/// A marker identifies its enclosing application tree.
#[must_use]
pub fn marker(name: &str) -> Option<Owner> {
	if name.eq_ignore_ascii_case(".egstore") {
		return Some(Owner::Epic);
	}
	if name.eq_ignore_ascii_case(".stfolder") || name.eq_ignore_ascii_case(".dropbox") {
		return Some(Owner::Sync);
	}
	if name.eq_ignore_ascii_case("UnityPlayer.dll") {
		return Some(Owner::Game);
	}
	if name.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("goggame-")) && ends(name, ".info") {
		return Some(Owner::Gog);
	}
	if ends(name, "-Win64-Shipping.exe") || ends(name, ".utoc") {
		return Some(Owner::Unreal);
	}
	if ends(name, ".vbox") || ends(name, ".vmx") {
		return Some(Owner::VirtualMachine);
	}
	if ends(name, ".lrcat") {
		return Some(Owner::Photos);
	}
	if ends(name, ".prproj") || ends(name, ".aep") || ends(name, ".rpp") || ends(name, ".als") || ends(name, ".drp") || ends(name, ".blend")
	{
		return Some(Owner::Project);
	}
	None
}
#[must_use]
pub fn file(name: &str) -> Option<Owner> {
	let ext = name.rsplit_once('.')?.1;
	if ["vdi", "vmdk", "qcow2", "vhd", "avhdx"].iter().any(|s| ext.eq_ignore_ascii_case(s)) {
		Some(Owner::VirtualMachine)
	} else if ["safetensors", "gguf", "ckpt", "onnx", "pth"]
		.iter()
		.any(|s| ext.eq_ignore_ascii_case(s))
	{
		Some(Owner::Model)
	} else if ["sav", "save"].iter().any(|s| ext.eq_ignore_ascii_case(s)) {
		Some(Owner::Saves)
	} else {
		None
	}
}
#[must_use]
pub fn marks_folder(parent: &str, owner: Owner) -> bool {
	!matches!(owner, Owner::Photos | Owner::Project | Owner::VirtualMachine)
		|| !["Downloads", "Desktop", "Documents", "Pictures", "Videos", "Music", "Temp", "tmp"]
			.iter()
			.any(|s| parent.eq_ignore_ascii_case(s))
}
#[must_use]
pub fn context(parent: &str, child: &str) -> Option<Owner> {
	if parent.eq_ignore_ascii_case("Content") && child.eq_ignore_ascii_case("Paks") {
		Some(Owner::Unreal)
	} else if (parent.eq_ignore_ascii_case("docker") && child.eq_ignore_ascii_case("overlay2"))
		|| (parent.eq_ignore_ascii_case("containers") && child.eq_ignore_ascii_case("storage"))
	{
		Some(Owner::Container)
	} else {
		None
	}
}

impl ArenaTree {
	/// Re-evaluate from metadata only, including when opening an older record.
	pub(crate) fn guard_owned(&mut self) {
		let parts = crate::place::parts(&self.root_path);
		let common: Vec<_> = self.segments.iter().take(262_144).map(|(_, s)| (file(s), marker(s))).collect();
		let inside = parts.iter().any(|p| directory(p).is_some()) || parts.windows(2).any(|p| context(p[0], p[1]).is_some());
		for idx in 0..self.len() {
			let p = self.parent[idx];
			let n = NodeId(u32::try_from(idx).expect("arena index"));
			let name = self.node_name(n);
			let is_dir = self.flags[idx].contains(NodeFlags::IS_DIR);
			let (leaf, mark) = common
				.get(self.name[idx].0 as usize)
				.copied()
				.unwrap_or_else(|| (file(name), marker(name)));
			let own = if is_dir {
				directory(name).or_else(|| context(self.node_name(p), name))
			} else {
				leaf
			};
			let anchor = if idx == 0 && inside || own.is_some() {
				idx
			} else if p.is_some()
				&& let Some(owner) = mark
			{
				let parent = if p == NodeId(0) {
					parts.last().copied().unwrap_or_else(|| self.node_name(p))
				} else {
					self.node_name(p)
				};
				if (p == NodeId(0) && parts.iter().all(|part| part.ends_with(':'))) || !marks_folder(parent, owner) {
					idx
				} else {
					p.0 as usize
				}
			} else {
				continue;
			};
			self.flags[anchor] = self.flags[anchor].union(NodeFlags::IS_OWNED);
		}
		for idx in 0..self.len() {
			let p = self.parent[idx];
			if self.flags[idx].contains(NodeFlags::IS_OWNED) || p.is_some() && self.flags[p.0 as usize].contains(NodeFlags::IS_OWNED) {
				self.flags[idx] = self.flags[idx].union(NodeFlags::IS_OWNED).union(NodeFlags::IS_MANAGED_APP_BOUNDARY);
			}
		}
	}

	/// Explain a selected item's boundary without storing a string per file.
	#[must_use]
	pub fn owner_of(&self, mut n: NodeId) -> Option<Owner> {
		if !self.flags.get(n.0 as usize)?.contains(NodeFlags::IS_OWNED) {
			return self.flags[n.0 as usize].contains(NodeFlags::IS_PLAYER_DATA).then_some(Owner::Game);
		}
		while self.parent[n.0 as usize].is_some() && self.flags[self.parent[n.0 as usize].0 as usize].contains(NodeFlags::IS_OWNED) {
			n = self.parent[n.0 as usize];
		}
		let name = self.node_name(n);
		if !self.flags[n.0 as usize].contains(NodeFlags::IS_DIR) {
			return file(name).or_else(|| marker(name));
		}
		directory(name)
			.or_else(|| context(self.node_name(self.parent[n.0 as usize]), name))
			.or_else(|| self.children_of(n).find_map(|c| marker(self.node_name(c))))
			.or_else(|| crate::place::parts(&self.root_path).iter().find_map(|s| directory(s)))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn loose_projects_do_not_claim_shared_folders() {
		for name in ["Temp", "tmp", "Downloads", "Desktop", "Documents"] {
			let mut t = ArenaTree::with_capacity(4);
			let root = t.add_node(NodeId::NONE, "workspace", 0, 0, 1, NodeFlags::IS_DIR);
			let shared = t.add_node(root, name, 0, 0, 1, NodeFlags::IS_DIR);
			let item = t.add_node(shared, "film.blend", 1, 1, 1, NodeFlags::default());
			let other = t.add_node(shared, "other", 1, 1, 1, NodeFlags::default());
			t.refine_semantic_categories(10, crate::ColdDataPolicy::default());
			assert_eq!(t.owner_of(item), Some(Owner::Project));
			assert!(!t.flags[other.0 as usize].covers_managed_data());
		}
	}
	#[test]
	fn protect_siblings_inside_app_but_not_next_to_it() {
		for (mark, owner) in [
			(".egstore", Owner::Epic),
			("goggame-42.info", Owner::Gog),
			("edit.prproj", Owner::Project),
			("guest.vbox", Owner::VirtualMachine),
			(".stfolder", Owner::Sync),
			("camera.lrcat", Owner::Photos),
		] {
			let mut t = ArenaTree::with_capacity(5);
			let root = t.add_node(NodeId::NONE, "workspace", 0, 0, 1, NodeFlags::IS_DIR);
			let folder = t.add_node(root, "collection", 0, 0, 1, NodeFlags::IS_DIR);
			let x = t.add_node(folder, "Cache", 0, 0, 1, NodeFlags::IS_DIR);
			t.add_node(folder, mark, 0, 0, 1, NodeFlags::default());
			let sibling = t.add_node(root, "unrelated", 1, 1, 1, NodeFlags::default());
			t.refine_semantic_categories(10, crate::ColdDataPolicy::default());
			assert_eq!(t.owner_of(x), Some(owner));
			assert!(t.flags[0].covers_managed_data());
			assert!(!t.flags[sibling.0 as usize].covers_managed_data());
		}
	}
}
