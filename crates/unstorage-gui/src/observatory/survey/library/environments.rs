//! Inspect known storage locations. A name match alone never authorizes removal.
use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cost {
	Local,
	Download,
	Shared,
	Review,
}
impl Cost {
	pub(super) fn label(self) -> &'static str {
		match self {
			Self::Local => tr("再ビルド", "Rebuild"),
			Self::Download => tr("再取得", "Download"),
			Self::Shared => tr("共有・管理ツール", "Shared · use manager"),
			Self::Review => tr("個別確認", "Review only"),
		}
	}
}
#[derive(Clone, Copy)]
pub(super) struct Entry {
	pub label: &'static str,
	pub cost: Cost,
	pub owner: Id,
	pub latest: i64,
}
fn identify(d: &Data, n: Id) -> Option<Entry> {
	use ClassificationEvidence as E;
	use Cost::{Download, Local, Review, Shared};
	let par = parent(d, n);
	let host = if par.is_some() { d.name(par) } else { "" };
	let has = |names: &[&str]| par.is_some() && d.t.children_of(par).any(|id| names.contains(&d.name(id)));
	let inside = |marker: &str| d.t.children_of(n).any(|id| d.name(id) == marker);
	let name = d.name(n);
	let (label, cost) = match d.t.evidence[n.0 as usize] {
		E::RustCargoTarget => ("Rust · Cargo", Local),
		E::PythonVirtualEnv => ("Python · venv", Review),
		E::NodeModulesWithPackageJson => ("Node.js · packages", Download),
		E::NodeModulesStandalone => ("Node.js", Review),
		E::VrchatDownloadCache => ("VRChat", Review),
		E::UnityProjectCache => ("Unity", Local),
		E::UnrealEngineCache => ("Unreal Engine", Local),
		_ => match name {
			"target" | ".target" if has(&["Cargo.toml"]) || inside(".rustc_info.json") => ("Rust · Cargo", Local),
			"registry" | "git" if host == ".cargo" => ("Cargo", Shared),
			".next" | ".nuxt" | ".turbo" | ".vite" | ".parcel-cache" if has(&["package.json"]) => ("Web", Local),
			"node_modules" if has(&["package.json"]) => ("Node.js", Download),
			"npm-cache" | ".npm" => ("npm", Shared),
			".pnpm-store" | "pnpm-store" => ("pnpm", Shared),
			"store" if host == "pnpm" => ("pnpm", Shared),
			"cache" if host == ".yarn" || host == "Yarn" => ("Yarn", Shared),
			"cache" if host == "install" && d.path(n).contains(".bun") => ("Bun", Shared),
			"__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" => ("Python", Local),
			".venv" | "venv" if inside("pyvenv.cfg") => ("Python · venv", Review),
			"pip" | "uv" | "pypoetry" if host == ".cache" => (
				match name {
					"uv" => "uv",
					"pip" => "pip",
					_ => "Poetry",
				},
				Shared,
			),
			"Cache" | "cache" if matches!(host, "pip" | "uv" | "pypoetry") => (
				match host {
					"uv" => "uv",
					"pip" => "pip",
					_ => "Poetry",
				},
				Shared,
			),
			"envs" | "pkgs" if host.contains("conda") || host == "miniforge3" => ("Conda", Review),
			"CMakeFiles" => ("CMake", Local),
			"build" if inside("CMakeCache.txt") => ("CMake", Local),
			"build" if inside("build.ninja") => ("Ninja", Local),
			"vcpkg_installed" => ("vcpkg", Download),
			".conan" | ".conan2" => ("Conan", Shared),
			".ccache" | "ccache" => ("ccache", Shared),
			"packages" if host == ".nuget" => ("NuGet", Shared),
			".vs" => ("Visual Studio", Review),
			"bin" | "obj" | "x64" | "x86"
				if par.is_some()
					&& d.t
						.children_of(par)
						.any(|id| matches!(ext(d, id), "csproj" | "fsproj" | "vcxproj" | "vbproj" | "sln")) =>
			{
				("MSBuild · .NET", Review)
			}
			".gradle" if inside("caches") => ("Gradle", Shared),
			".gradle" | "build" if has(&["settings.gradle", "settings.gradle.kts", "build.gradle", "build.gradle.kts"]) => {
				("Gradle", Local)
			}
			"target" if has(&["pom.xml"]) => ("Maven", Local),
			"repository" if host == ".m2" => ("Maven", Shared),
			"Sdk" | "sdk" | "avd" if matches!(host, "Android" | ".android") => ("Android SDK", Review),
			"go-build" => ("Go", Shared),
			"mod" if host == "pkg" && inside("cache") => ("Go modules", Shared),
			".dart_tool" if has(&["pubspec.yaml"]) => ("Dart · Flutter", Download),
			"build" if has(&["pubspec.yaml"]) => ("Flutter", Local),
			".pub-cache" | "Cache" if name == ".pub-cache" || host == "Pub" => ("pub", Shared),
			"Library" | "Temp" if has(&["Assets"]) && has(&["ProjectSettings"]) => ("Unity", Local),
			"DerivedDataCache" | "Intermediate" if has(&["Content", "Engine", "Source"]) => ("Unreal Engine", Local),
			".godot" if has(&["project.godot"]) => ("Godot", Review),
			"docker" | "Docker" if inside("overlay2") || inside("wsl") || inside("volumes") => ("Docker", Review),
			"containers" if inside("storage") => ("Podman", Review),
			"buildkit" if inside("content") || inside("metadata_v2.db") => ("BuildKit", Shared),
			"huggingface" if inside("hub") => ("Hugging Face", Shared),
			"torch" if host == ".cache" => ("PyTorch", Shared),
			"models" if host == ".ollama" => ("Ollama", Review),
			"extensions" if matches!(host, ".vscode" | ".vscode-insiders") => ("VS Code", Review),
			"JetBrains" if matches!(host, "Local" | ".cache") => ("JetBrains", Review),
			"Cache" | "Code Cache" | "GPUCache" if matches!(host, "Code" | "discord" | "Default" | "Teams") => ("Desktop · Web", Review),
			"steamapps" => ("Steam", Review),
			"common" if host == "steamapps" => ("Steam", Review),
			"Saved" if has(&["Content"]) && inside("SaveGames") => ("Unreal Engine · SaveGames", Review),
			"XboxGames"
				if d.t
					.children_of(n)
					.any(|child| d.t.children_of(child).any(|file| d.name(file) == "Content")) =>
			{
				("Xbox", Review)
			}
			"models" if inside("checkpoints") && (inside("loras") || inside("vae")) => ("Diffusion models", Review),
			"models" if host == ".lmstudio" => ("LM Studio", Review),
			"hub" if host == "huggingface" => ("Hugging Face", Shared),
			"checkpoints" if host == "hub" && d.path(n).replace('\\', "/").contains("/torch/hub/") => ("PyTorch", Shared),
			".cxx" if has(&["build.gradle", "build.gradle.kts"]) => ("Android · CMake", Local),
			"wrapper" if host == ".gradle" && inside("dists") => ("Gradle · wrapper", Shared),
			"vendor" if has(&["go.mod"]) && inside("modules.txt") => ("Go · vendor", Review),
			"vendor" if has(&["composer.json"]) && inside("autoload.php") => ("Composer", Review),
			"Media Cache Files" | "Media Cache" if host == "Common" => ("Adobe", Review),
			"CacheClip" | "ProxyMedia" => ("DaVinci Resolve", Review),
			"Audio Files" | "Recorded" if has(&["ProjectInfo", "Ableton Project Info"]) => ("DAW", Review),
			_ if name.ends_with("Previews.lrdata") => ("Lightroom", Review),
			_ if name.starts_with("blendcache_") => ("Blender", Review),
			_ => return None,
		},
	};
	let owner = if !par.is_some()
		|| cost == Shared
		|| matches!(name, "__pycache__" | "steamapps" | "models" | "containers" | "docker" | "Docker")
	{
		n
	} else {
		par
	};
	Some(Entry {
		label,
		cost,
		owner,
		latest: d.t.mtime_unix_secs[n.0 as usize],
	})
}
pub(super) fn collect(d: &Data, t: &mut Table, m: &Meter) -> Result<(), String> {
	let mut todo = vec![t.view.root];
	let cutoff = current_unix_secs().saturating_sub(180 * 86400);
	while let Some(n) = todo.pop() {
		m.check()?;
		if let Some(mut entry) = identify(d, n) {
			if t.view.shared && entry.cost != Cost::Shared {
				continue;
			}
			let mut known = entry.latest > 0;
			for (i, id) in breakdown::descendants(&d.t, n).enumerate() {
				if i % 8192 == 0 {
					m.check()?;
				}
				let index = id.0 as usize;
				let stamp = d.t.mtime_unix_secs[index];
				known &= stamp > 0 && !d.t.flags[index].contains(Flags::ACCESS_DENIED);
				entry.latest = entry.latest.max(stamp);
			}
			if t.view.idle && (!known || entry.latest > cutoff) {
				continue;
			}

			t.environments.insert(n, entry);
			t.rows.push(n);
			continue;
		}
		for (i, id) in d.t.children_of(n).enumerate() {
			if i % 8192 == 0 {
				m.check()?;
			}
			if d.dir(id) && !d.hidden[id.0 as usize] && !d.t.flags[id.0 as usize].contains(Flags::IS_SYMLINK_OR_JUNCTION) {
				todo.push(id);
			}
		}
	}
	t.rows
		.sort_unstable_by_key(|n| (std::cmp::Reverse(d.t.allocated_bytes[n.0 as usize]), n.0));
	if t.view.by_owner {
		let mut totals = HashMap::<Id, u64>::new();
		for &n in &t.rows {
			*totals.entry(t.environments[&n].owner).or_default() += d.t.allocated_bytes[n.0 as usize];
		}
		t.rows.sort_by_key(|n| {
			let owner = t.environments[n].owner;
			(std::cmp::Reverse(totals[&owner]), owner.0)
		});
	}
	Ok(())
}
impl Files {
	pub(in crate::observatory::survey) fn excluded_path(&self, path: &str) -> bool {
		let file = Path::new(path);
		self.exclusion_error.is_some() || super::overlaps_exclusion(file, &self.ignored)
	}
}
impl State {
	pub(super) fn toggle_ignore(&mut self, d: &Data, n: Id) {
		let Some(entry) = self.files.current.environments.get(&n) else {
			return;
		};
		self.toggle_exclusion(PathBuf::from(d.path(entry.owner)));
	}
	pub(super) fn environment_card(&mut self, c: &mut Canvas<'_>, r: Bounds, d: &Data, p: Palette) {
		let x = r.x + 16.;
		if let Some(n) = self.selected
			&& let Some(entry) = self.files.current.environments.get(&n).copied()
		{
			let path = d.path(entry.owner);
			let ignored = self.files.excluded_path(&path);
			let hint = match entry.cost {
				Cost::Shared => tr(
					"共有領域です。専用の管理ツールで使用状況を確認してください。",
					"Shared storage. Check usage in its package manager.",
				),
				Cost::Review => tr(
					"設定や個人データを含む可能性があります。中身を確認してください。",
					"May include settings or personal data. Inspect before acting.",
				),
				Cost::Download => tr(
					"復元に再取得やネット接続が必要な場合があります。",
					"Reinstalling may require a network connection.",
				),
				Cost::Local => tr(
					"再ビルドの時間がかかります。作業中のプロジェクトは残してください。",
					"Rebuilding takes time. Keep active projects intact.",
				),
			};
			text(c, x, r.y + 12., r.w - 410., 14., p.ink, hint, 0.);
			text(c, x, r.y + 44., r.w - 410., 13., p.dim, path, 0.);
			self.tool(
				c,
				area(r.right() - 382., r.y + 22., 206., 36.),
				Cmd::Ignore(n),
				if ignored {
					tr("まとめて選択に戻す", "Include in bulk picks")
				} else {
					tr("まとめて選択から除外", "Exclude from bulk picks")
				},
				ignored,
				p,
			);
			self.tool(
				c,
				area(r.right() - 168., r.y + 22., 150., 36.),
				Cmd::Open(n, Mode::Folder),
				tr("中を見る", "Inspect"),
				false,
				p,
			);
		} else {
			text(
				c,
				x,
				r.y + 15.,
				r.w - 50.,
				14.,
				p.ink,
				tr(
					"占有量は回収見込みではありません。共有領域や仮想環境は個別に確認してください。",
					"Sizes show disk use, not recoverable space. Review shared stores and virtual environments separately.",
				),
				0.,
			);
			text(
				c,
				x,
				r.y + 45.,
				r.w - 50.,
				13.,
				p.dim,
				tr(
					"日付は配下を含む最新の更新日です。項目を選ぶと詳細を表示します。",
					"Dates include changes in subfolders. Select a row for details.",
				),
				0.,
			);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn locations_need_context_and_nested_stores_count_once() {
		let mut t = ArenaTree::with_capacity(48);
		t.root_path = "/srv/workspace".into();
		let root = t.add_node(Id::NONE, "workspace", 0, 0, 1, Flags::IS_DIR);
		for (name, marker, folder) in [
			("web", "package.json", "node_modules"),
			("backend", "pom.xml", "target"),
			("app", "app.csproj", "obj"),
			("game", "project.godot", ".godot"),
			("plain", "notes.txt", "build"),
			("android", "build.gradle.kts", ".cxx"),
		] {
			let parent = t.add_node(root, name, 0, 0, 1, Flags::IS_DIR);
			t.add_node(parent, marker, 5, 5, 1, Flags::default());
			let output = t.add_node(parent, folder, 0, 0, 1, Flags::IS_DIR);
			let nested = t.add_node(output, "__pycache__", 0, 0, 1, Flags::IS_DIR);
			t.add_node(nested, "example.pyc", 50, 50, 1, Flags::default());
		}
		t.rollup_subtree_sizes();
		let m = Meter::default();
		let d = Data::new(Arc::new(t), None, &m).unwrap();
		let t = build(
			&d,
			View {
				mode: Mode::Environments,
				..View::default()
			},
			&[],
			&m,
		)
		.unwrap();
		assert_eq!(t.rows.len(), 6);
		assert!(t.environments.values().any(|e| e.label == "Android · CMake"));
		assert_eq!(t.rows.iter().filter(|&&n| d.name(n) == "__pycache__").count(), 1);
		assert!(!t.rows.iter().any(|&n| d.name(n) == "build"));
	}
}
