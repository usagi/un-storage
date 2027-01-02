# U.N. Storage

**English** | [日本語](README.ja.md) · [User Manual (EN)](docs/manual.en.md) · [取扱説明書 (JA)](docs/manual.ja.md)

See what fills your disk, find out what grew since last time, and tidy it up with seven days to change your mind. A desktop app and command line tool for Windows and GNU/Linux, written in Rust with [UNUIT](https://github.com/usagi/un-uit).

**Runs on**: Windows 10 / 11 and GNU/Linux (both 64-bit). **Terms**: free for personal and commercial use (MIT License).

![The disc: free space in gold, what fills the rest, and a green rim for what can be tidied up](assets/screenshots/disk-annular.png)

**Ctrl+K** finds commands and pins locations for comparison. On Windows, **Ctrl+F5** requests an NTFS journal refresh. If the journal is unavailable the whole scan location is rescanned.

## Quick Start

- **Windows 10 / 11 (x86_64)**: Download the Windows ZIP from [Releases](https://github.com/usagi/un-storage/releases), extract it, and run `unstorage.exe`. Nothing else to install. The bundled UNPackageManager handles updates.
- **GNU/Linux (x86_64)**: get the Linux tar.gz from the same Releases, extract it, and run `./unstorage`. It needs a system as recent as Ubuntu 24.04 (glibc 2.39 or later). The window also needs `libX11` and `libxkbcommon-x11`, which most desktops already have.
- **From source (Windows and GNU/Linux)**:

```sh
cargo run --release -p unstorage-cli
```

## What It Does

### Tidy your Desktop or Downloads

Looking for yesterday’s document? Open **Organize** and choose **Recently modified** or **Documents**. The list suggests what to try when file types are mixed or several files share a size. Compare identical photos side by side and check where each copy lives, even when the names differ. Choose **By date** to keep trip photos and hotel receipts together in a dated folder. Preview where loose files will go, choose what to move and undo moves even after restarting. Scan both locations and open the original folder.

Open **Gallery** to browse by date, review similar shots and compare two to four selections at the same zoom. Video contact sheets use an optional local FFmpeg installation. **Organize** can group related task names, classify downloads and combine saved filters. Check **Before / after** before moving anything. [Gallery and organizing guide](docs/manual.en.md#gallery-and-everyday-organizing)

**By app** shows storage used by detected development tools and applications. Filter for shared stores or locations unchanged for 180 days and exclude projects from bulk suggestions. The sizes shown include data you may need to keep.

### Shows the whole drive on one disc

Gold is free space. Two rings show what fills the rest, and the green rim marks what can be tidied up. Click to select, double-click to look inside.

### Names what grew

Every scan leaves a small record of names and sizes. The next scan points at the places that explain the growth, not just at the large folder around them.

![What grew since three days ago](assets/screenshots/growth-annular.png)

### Offers only what can be made again

- Build output, package folders, and app caches are offered with the reason they were recognized. Files that a build tool did not demonstrably create stay, even inside `target/`.
- For Rust, versions in `target/` that no recent build uses can go while the next build stays fast. You can also keep nothing but the built programs.
- Folders with a repository inside, and anything that changed after the scan, are kept whole. Running builds are left alone.

| Tidy Up | In Custody |
|---|---|
| ![Suggestions with their reasons](assets/screenshots/tidy-lunar.png) | ![Items held for seven days](assets/screenshots/custody-annular.png) |

### Holds things for seven days

Tidied items move into a holding folder on the same drive without being copied. Put them back with one click, or free the space right away. After seven days they are deleted the next time the app opens. Anything that changed while it was held stays until you decide.

### Compare plans for a space target

Enter `+5 GiB` in the Basket to make another 5 GiB available. Compare local rebuilds, a broader plan including download caches, and moving files to another drive. Adding a plan changes no files. The immediate estimate excludes items in custody.

### Makes room when a drive is nearly full

When little space is left, the app gathers what costs least to lose from the whole drive. Check the list, confirm, and it is deleted right away instead of being held, so the space is there at once.

### Looks inside WSL2 disks

`.vhdx` files are opened directly, so Linux folders show up next to Windows ones. Unused space inside the virtual disk can be returned to Windows. Other running distributions are never stopped.

### Works from scripts and MCP clients

`unstorage` also scans, compares snapshots, exports JSONL / CSV / Markdown, and serves read-only queries over the Model Context Protocol. MCP clients can propose items, but only you can act on them. See the [manual](docs/manual.en.md).

## Good to Know

- **When files are read.** Ordinary size totals use metadata. Duplicate detection and rechecks, photo previews, capture dates, name conflict comparisons and verified archive copies read file contents. Specialized analysis also reads VHDX filesystem structures, Cargo build records and Steam manifests.
- **Hard links and compressed files** count what they really occupy when a whole NTFS drive is read the fast way. Scans that open folders one by one count them at their full size on Windows.
- **Themes**: Annular Eclipse, Lunar Eclipse, and Midnight Sun, or follow the system. Japanese and English.

![Themes](assets/screenshots/themes-showcase.png)

## Workspace Crates

| Crate | Role |
|---|---|
| [`crates/unstorage-core`](crates/unstorage-core) | `SoA` arena tree, segment pool, evidence-backed semantic classifier, 3-tier discovery engine, two-stage cleanup basket, `.unsnap` codec, snapshot diff, and streaming exporters |
| [`crates/unstorage-sys`](crates/unstorage-sys) | Small Windows API boundary for reading change journals and file references |
| [`crates/unstorage-scan`](crates/unstorage-scan) | Parallel Windows / GNU/Linux metadata scanner, Safe Rust MS-VHDX + `ext4` inspector, and non-destructive Steam manifest advisor |
| [`crates/unstorage-mcp`](crates/unstorage-mcp) | Scoped read-only & basket-staging Model Context Protocol (`stdio`, JSON-RPC 2.0) server |
| [`crates/unstorage-gui`](crates/unstorage-gui) | Native desktop observatory built on `UNUIT` (`--features observatory`) |
| [`crates/unstorage-cli`](crates/unstorage-cli) | `unstorage` CLI (`scan`, `volumes`, `vhdx`, `inspect`, `ecosystem`, `diff`, `export`, `suggest`, `plan`, `custody`, `mcp`) |

## Build & Test

Requires Rust 1.100.1 or later. Include [LICENSE.unuit](LICENSE.unuit) with binaries that use UNUIT. Release archives are built with `tools/unpm-release`.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

## License

[MIT License](LICENSE) — Copyright (c) 2026 [USAGI.NETWORK](https://usagi.network/) / Usagi Ito.
