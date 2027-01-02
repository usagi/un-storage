# U.N. Storage User Manual

[日本語](manual.ja.md) · English · [README](../README.md)

U.N. Storage is a native Windows and GNU/Linux desktop workbench, CLI, and scoped local MCP server for fast storage inspection, 9P-free WSL2 `.vhdx` (`ext4`) analysis, transparent cleanup planning, and `.unsnap` snapshot diffing.

**Runs on**: Windows 10 / 11 and GNU/Linux (both 64-bit). **Terms**: free for personal and commercial use (MIT License).

## Quick Start (3 Steps)

For a quick tidy, open Downloads or Desktop from the location picker. In an existing scan, right-click a folder and choose **Organize here**.

1. **Launch and choose a target**  
   Extract the Windows ZIP and run `unstorage.exe` (no extra runtime required). On GNU/Linux, extract the tar.gz and run `./unstorage`. Pick a drive, folder, WSL2 `ext4.vhdx` image, or saved `.unsnap` snapshot to start inspecting.
2. **Look at the disc, then pick what to tidy up**  
   **1. Disk** shows what takes up space. Gold is free space and the green rim is what can be tidied up. Click to select, double-click or press Enter to look inside, and press Esc or the center of the disc to go back. Select a file or folder on the disc or in the list beside it and choose **Put in Basket**, even without a suggestion. For folders with suggestions inside, choose **Add the Whole Folder** for everything, or right-click and choose **Put What Can Go in Basket** (Space) for just the suggested items. **Review What Can Go** opens **2. Tidy Up**, a list of what can go, sorted by how much could go at most. Check only the rows you want to clean. The number on a row is what goes into the Basket. For a Rust `target/`, **How Far…** offers four choices. Dot-folders (`.target`, `.cargo/registry`, `.venv`, `.cache`, etc.) are excluded from auto-suggestions by default.
3. **Check Before → After free space and execute**  
   Open **3. Basket** to review the projected host drive recovery and action mode (held for 7 days by default; permanent delete, cross-drive archive move, or WSL2 `.vhdx` compaction). Every item is written to a log of the run, which you can open later from **History**.

## Choose a task and location

Select a task before opening a location, or click the current location to free space, investigate growth, organize files, find duplicates or inspect storage by app.

**By app** estimates usage from names and nearby files. Filter for shared stores or items unchanged for 180 days, or group by location. Dates include child updates and are not necessarily last use or build dates. Detection can miss or misidentify data. Use the appropriate package manager for shared stores. Models, environments and containers may contain personal data. Excluding a project from bulk picks affects bulk rebuildable suggestions and low-space proposals. Manual choices and existing Basket entries remain intact.

Unrecognized entries under Cargo deps, incremental, build and .fingerprint keep that intermediate folder out of bulk cleanup. Preflight also blocks deleting a containing folder and shows an example. Keep personal work outside build output because files named like generated artifacts can be misidentified.

## Gallery and everyday organizing

1. Choose **Organize → Gallery** to include subfolders. Year, month and day prefer the EXIF capture date, falling back to modification time for videos and missing dates. Use ‹ › for groups with counts and sizes, and ← → for pages.
2. Choose **Similar** or **Burst** to start analysis. Ctrl-select two to four items and select **Compare**. Click a detail to zoom all previews at the same relative position. Drag to pan together. Edge measures fine contrast on a reduced image. Noise can also raise this score. Choose keepers yourself and use **Duplicates** to check exact contents.
3. Choose **Organize** for loose files in the current folder. Check **Before / after**, return to the list and deselect anything you want to leave in place. This works even when moving files saves no space.
4. Drag a selected row onto another to use that row’s destination folder. **Date + number** uses the modification date and list order for moves into immediate subfolders, preserving extensions. **Save draft** (up to 16 MiB) stores one plan per folder, including destinations and excluded rows. After restarting, use **Organize → Open draft** in the same folder. Review the plan and choose **Move** to apply it. If sources changed or destinations are occupied, rescan and plan again.

<details><summary>Media support and memory use</summary>

JPEG, PNG and WebP previews are built in. For NEF, CR2, ARW and DNG the app looks for an embedded JPEG starting in the first 8 MiB. It does not develop RAW files. Very large images, protected items, cloud placeholders and files changed since scanning may be unavailable.

Video, AVIF, HEIC and HEIF previews require trusted local copies of ffmpeg and ffprobe. The default directory is &#37;ProgramFiles&#37;\ffmpeg\bin on Windows or /usr/bin on Linux. For another location, set UNSTORAGE_FFMPEG_DIR to the absolute directory containing both programs before launch. Format support depends on the installed decoders. They are neither bundled nor downloaded.

When available, video frames come from 8%, 50% and 90% of the duration. **30 min+** filters by duration. **Sessions** groups recordings modified at most an hour apart in the same folder. Similarity estimates use reduced image contrast and color, plus duration and sample frames for videos. Bursts look for shots within eight seconds. Compare up to 100,000 files at once. Matches can be missed or incorrect. Analysis never moves or deletes files automatically.

Only visible previews are cached in memory. No preview cache is written to disk. Clearing previews in Settings leaves held files, history and undo records intact. Settings & records totals file sizes at the top of the settings and data directories plus run logs. A dash means unavailable.

</details>

<details><summary>Downloads, tasks and saved filter priority</summary>

Downloads groups likely older installers, copy names such as (1), and archives with a same-named folder. Names alone cannot confirm extraction or identical contents. Group by task looks for a shared prefix before a space, hyphen or underscore. Saved filters together uses the first matching saved subfolder | filter rule, newest first. Absolute paths and rules without filters are skipped.

</details>

### Repeat a sort in the same folder

1. In Downloads, choose **Organize → Group by selection or filter** and enter `Invoices | *.pdf`. Open **Organize** again and choose **Save** beside the recent entry to name it. Use a subfolder name and a nonempty filter.
2. Next time, choose **Organize → Rules for this folder → Rescan & preview**. New and changed candidates are marked relative to the previous preview using file identity, size and modification information. **No longer eligible** includes files already sorted. Choose **Why skipped** to review issues such as name conflicts.
3. Deselect any rows to leave in place, then choose **Move**. The rule checks loose files again each time. Previous selections and individual edits do not carry over. Use **Save draft** to keep a specific plan.

Storage keeps up to six rules per folder locally, with a combined 4 MiB limit including previous candidate names and comparison data. **Remove** clears only the rule and its comparison data.

### Keep related files together

Check the move preview for pairs such as RAW and JPEG images or a movie and its subtitles. A shared name is only a clue. In duplicate review, “=” indicates matching names and contents including subfolders. Empty folders or unverified entries prevent a match. Camera information appears when available.

### Organize across folders and drives

1. In each folder, choose **Organize**, review the preview and select **Add to bench**. In **Related files**, toggling or dragging a row affects its set.
2. Open **Workbench** and review the selected rows. Use **Set destination** to enter or drop an existing folder, even on another drive. Choose **Move** and confirm. Refresh the source list with F5.
3. After an interruption, reopen Workbench. Use **Undo** for completed moves and **Move** for pending ones. If both copies exist, **Review** leaves them in place. Confirming **Forget** also removes the undo record.

Workbench holds up to 512 entries including completed moves, with an 8 MiB journal limit. Cross-drive moves verify the copy before removing the original. Each file moves separately. An interruption can leave part of a related set at its destination.

### Compare a ZIP with an extracted folder

Open the extracted folder and choose **Duplicates → Compare ZIP**. Check the suggested sibling ZIP or enter or drop another path. Compare relative paths and contents to see matching files, different contents and files unique to either side. Empty folders and timestamps are ignored. Comparison never extracts or deletes files.

<details><summary>ZIP comparison limits</summary>

Use a single classic ZIP with stored or Deflate entries. Each side is limited to 10,000 entries and 32 levels. The archive and each side’s contents have separate 1 GiB limits. The time budget is about 30 seconds. ZIP64, encryption, links, ambiguous names, read failures or exceeded limits can stop comparison.

</details>

### Check a selection in Disk

- Press Alt+Enter to see size, allocated space and the reason for the classification. Ctrl+Enter opens supported documents and images. Use Ctrl+wheel on the disc to change levels and the mouse back and forward buttons to revisit locations.
- Items that require downloading again are separate from rebuildable items. When Storage identifies a game or creative project, use its managing application. Detection relies on names and marker files. An unmarked item may still be important.
- A possible move in a growth comparison means an item of the same name and size disappeared since the previous scan. Its contents have not been verified.

### Set your own protection rules

Right-click a file or folder on the disc or in the list.

- **Protect · read only** blocks deletion, custody, archiving and organizer moves. You can still inspect usage.
- **Protect · moves only** blocks deletion and custody. Other safety checks still apply to moves.
- **Exclude from bulk plans** limits suggestions. Choose read only to block manual cleanup as well.

Setting a rule clears overlapping Basket entries. Right-click the original location to remove its rule. The stricter rule wins where paths overlap. Rules apply within Storage by path. They do not follow external renames, affect other apps or change existing custody deadlines.

The Basket separates immediate gains from space expected after seven days. Archive requirements are estimates. The download count covers recognized candidates only.

## Key Screens

| 1. Disk | 2. Tidy Up | In Custody |
| --- | --- | --- |
| [![Disk view](../assets/screenshots/disk-annular.png)](../assets/screenshots/disk-annular.png) | [![Tidy Up view](../assets/screenshots/tidy-lunar.png)](../assets/screenshots/tidy-lunar.png) | [![In Custody view](../assets/screenshots/custody-annular.png)](../assets/screenshots/custody-annular.png) |
| Free space, what fills the rest, and what can be tidied up on one disc. | See what happens after each choice, then check what should go. | Restore within seven days, or free the space right away. |

## FAQ

**Q1. Can source code, settings, `.git`, or dot-folders be removed automatically?**  
A normal scan primarily uses names and metadata. It may inspect virtual disk structures, Cargo records and Steam game lists. Running a duplicate check reads candidate file contents and photo comparison generates thumbnails. Capture dates, name conflicts, duplicate rechecks and verified archive copies also require reading files. U.N. Storage always protects OS roots, `.git`, `.svn`, and `.hg`. `.target` and shared `.cargo/registry` storage are never suggested, whatever the settings say; they go only if you pick them, or a folder around them as a whole, yourself. Other dot-folders are not suggested by default, which you can change in **Settings**. Unknown files in Cargo intermediate folders block bulk cleanup. A personal file named like a build output may still be misidentified. Items that changed after the scan or contain a `.git` directory are kept whole. Items are held for 7 days by default, so you can restore them from **In Custody**.

**Q2. Why didn't Windows free space grow immediately after cleaning files inside WSL2 `.vhdx`?**  
Dynamic `.vhdx` images do not shrink automatically when guest files are deleted. Turn on **Also shrink the WSL2 virtual disk (.vhdx) afterwards** in **3. Basket** (it stops that distribution and waits about a minute until WSL lets go of the disk), or run **Compact VHDX Now** on the unreclaimed slack item to execute `fstrim` and optimize the disk image.

**Q3. Can I audit every single path that was processed after a cleanup run?**  
Yes. Each run writes a JSONL log, item by item as it goes, with every item's `status`, `action`, `path`, `bytes`, and any `error` to `%LOCALAPPDATA%\UNStorage\runs\run-<timestamp>.jsonl` (or `$XDG_DATA_HOME/UNStorage/runs/` on GNU/Linux). Click **Open Full Log ↗** in the **History** tab at any time. If you close the window during a cleanup, it closes once the current item is done and leaves the rest untouched. Even after a power cut, the next start shows in **History** how far the run came. If the drive is too full to write the log, the cleanup goes on and the app tells you.

---

## Detailed Guide

<details>
<summary>Refresh changed folders on Windows</summary>

**Ctrl+F5** or **Ctrl+K → Refresh NTFS changes** requests a refresh of the current scan location. F5 rescans only the selection.

- Storage reads the NTFS change journal without elevation and rescans up to 32 separate changed folders, including both sides of a move. Wider or uncertain changes trigger a full scan. With no recorded changes, the view stays in place. Close files being written before refreshing.
- The baseline lives only in memory. After opening a snapshot, or if gaps, high activity or access restrictions prevent a reliable partial refresh, Storage rescans the whole location. Check the status at the bottom. This does not run a continuous monitor or create or reconfigure a journal.
- For interrupted managed Linux updates, use standalone UNPM 2.14.1 with `recover ROOT` and the absolute path of the parent of `current`. Check the recovered version before retrying. If verification fails, preserve the markers and custody records.

</details>

<details>
<summary>Use Ctrl+K for comparison, protection and custody</summary>

- On Disk, cycle **Depth** through one to three treemap levels. Select a parent by its header. Use Ctrl+wheel to zoom in or out. Cycle colors by type, age, change, protection or inferred owner.
- Select an item and choose **Ctrl+K → Pin for comparison**. Repeat to compare sizes. Press F5 to rescan the selected location. Pins follow paths that still exist. Type to filter commands, use the arrow keys and Enter to choose one, or Esc to close.
- For 7- and 30-day trends the nearest record of the same location within one third of that interval provides the estimated size difference. Check the actual elapsed days shown. Data found at a cleared path may be different from the original files.
- **Manage protected paths** lists rules even for disconnected drives. Removing a child rule leaves parent rules active. **Auto records** shows total usage and lets you stop or resume saving. New automatic records exceeding the combined 512 MiB limit are skipped. Manual saves are separate.
- Under **In Custody**, choose **+7 days** to extend a deadline. **Stop expiry** permanently excludes that item from expiry and bulk release. Individual permanent deletion is still possible. To preserve a conflicting item choose **Restore as…** and enter a new absolute path including the name on the same drive. Grouped items never merge into an existing folder. Retry with an unused name.

</details>

<details>
<summary>Explore a treemap and stage items in the Basket</summary>

1. Choose **Map** on Disk or in the split tree view. Each rectangle represents the allocated size of an immediate child. Small items may be grouped together. Use the list to select them individually. Click **Type** to cycle through age, change and type. Change needs an earlier scan.
2. Select a tile to locate it in the list. Drag the divider to resize the chart. Choose **All files → Plot** in Organize to chart filtered files. Search charts omit folders to avoid counting their contents twice.
3. Drag from the chart or list to the Basket at the top. Dropping stages a plan for review. Protected items and items requiring extra checks retain their usual restrictions.

**Search** with `protected:yes` or `protected:no` to filter by protection status. An unprotected item may still be important. Use Ctrl+F to preview counts and allocated file size. Try `kana:さくら and:旅行 ext:jpg || ext:mp4 min:1GiB` for JPGs whose names contain さくら or サクラ plus 旅行, or MP4s of at least 1 GiB. Put spaces around `||`. Click an active preset again to remove it.

**All records** searches files in the latest saved scan of each location. Check the date and location before opening a result. Overlapping locations appear separately. Use F5 to check for changes since the scan. In Disk and the tree, F5 scans the selected folder or the parent of a selected file. Without a selection it may scan the whole location.

**Pin views** with **+ Tab** in Folder or All files. Keep up to three views within a scan and unpin with **−**. Ctrl+I inverts the list selection. Ctrl+C copies paths, Ctrl+Alt+C copies names and Ctrl+Shift+C copies allocated bytes and paths.

</details>

<details>
<summary>Find, compare and move files with Organize</summary>

1. **Folder** shows direct children. **All files** includes subfolders. Before selecting a row, use **Recently modified** or choose a type such as Documents or Pictures. Click a folder in the path or use the Back and Forward buttons on screen or on your mouse.
2. **Duplicates** checks the displayed folder and its subfolders, even when a search is active. After confirmation it reads files of matching length and groups matching SHA-256 digests by number. Large files are sampled first. Empty, linked, protected and online-only files are excluded. Check which locations still need a copy. No files are automatically deleted.
3. Choose **Organize → By type**. All candidates start selected. Click rows to leave files in place, check the count and click **Move**. Only loose files move into Documents, Pictures, Videos, Music or Archives under the current folder. Existing names are never overwritten. Finish scanning and empty the Basket first.

**Suggestions** appear above the list when at least six loose files span two or more supported categories. Otherwise, if at least six of twelve or more files have gone unchanged for six months, you can search for older files including subfolders. Equal sizes prompt a content check but do not establish a match. Choose **Hide** to dismiss the suggestions. Suggestions alone do not read file contents.

**By date** keeps related files such as trip photos and hotel receipts together. **By date** in Folder view starts with creation dates. **Group by date** in the suggestion strip starts with modification dates. Switch between them in the preview. When a creation date is unavailable, the row shows the modification date it uses instead. Creation dates can change when copying and may differ from capture or download dates.

- Only loose files of the types supported by Organize are considered. Starting with the newest local calendar day, group up to three consecutive days at a time. A gap starts another group. Each proposal needs at least two files. For example, files from August 1 and 2 go into `2026-08-01_2026-08-02`. One day uses `2026-08-01`.
- The suggestion estimates counts from the scan. Preview excludes changed files and occupied destination names, so counts may drop. Use the arrows to review periods, deselect files to leave in place and click **Move**. Only the displayed group moves. Switching the date basis rebuilds the proposals and resets selections.

**Compare photos** — Choose **Check copies**, review the scope and select **Compare contents**. Matching photos appear side by side. With three or more copies, use the arrows to change the right-hand image while keeping the left one in view. Select a photo or list row and check the location before adding anything to the Basket. Resized or recompressed versions with different contents do not match.

JPEG, PNG and WebP previews are created in memory only. Unsupported, damaged or changed images and images over 64 MiB, 16,384 pixels on either axis or the decoding memory limit may have no preview. The paths of confirmed matches remain in the list.

**Organize** by year, month or day modified. Date taken reads EXIF metadata in supported photos and skips missing or unreadable dates. Number conflicts adds (2) or higher to existing names and reads same-size files with matching names to compare contents. Check the preview first.

Use **Group by selection or filter** for selected loose files or all eligible loose files if nothing is selected. Try `Trip | *.pdf` to group PDFs. You can also enter the absolute path of an existing folder on the same volume within this scan. Reuse or remove the last four rules in Organize. They are saved locally. Use the Basket for moves to another drive.

**Choose copies** after comparing within a folder. Keep the newest, oldest, original-looking name or a copy in the selected file’s folder. Review the other copies selected for you. To compare another folder or drive, enter a non-overlapping absolute path. Storage reads matching-size candidates in both locations and lists matches on this side only. The other side remains intact. Each side shows matching file count, total count and logical bytes of matches. Two copies on one side can match one on the other. These totals do not measure reclaimable space. Before executing a Basket action staged from these results, Storage checks contents and verifies that a matching copy remains. Avoid concurrent edits.

**Undo moves** works after restarting. Scan both locations and open the original folder. Paths and file identities are saved locally before moving. If the history cannot be written, moves do not start. Changed files and occupied names are skipped. Empty folders remain. The seven-day holding period does not apply. Windows requires hard-link support and an interrupted move can leave both names in place.

**Search and display** — Press Ctrl+F and try `*.jpg path:holiday not:edited` or `re:^IMG_[0-9]+`. Save a query locally and use **Saved** to recall or remove it. Unsaved history lasts for this session. Click a header to sort and Shift-click another to add a key. Use **Columns** to adjust visibility and widths.

**Rescan** — Select a folder in Folder view and press F5 to rescan just that subtree. With no selection, F5 scans the current location. Rescan first when starting from a saved record. Rescan the entire drive to account for changes elsewhere and hard links across folders.

</details>

<details>
<summary>Temporary Files: Only What Nobody Used for Seven Days</summary>

`Temp` also holds what running apps are working on. So whatever you pick inside it, anything used in the last seven days stays. The size shown is what was not modified for seven days. The last check before the cleanup may keep a little more, such as an old file that was copied there lately, so slightly less can be freed. Items marked **Used lately** cannot be picked. The row appears only when at least 16 MiB can go.

A folder that holds nothing but folders is judged one by one, down to three levels below `Temp`. A folder with files in it stays whole if anything in it was used lately, and no part of it can be picked.

The same goes for `/tmp` inside WSL2. If anything in one of the folders directly in `/tmp` was used in the last seven days, that folder and every part of it are refused before the cleanup starts.

</details>

<details>
<summary>The List (Folders and Largest Files)</summary>

Choose **Disc + tree** on the Disk screen to see the disc and folder tree together. The disc shows the expanded folder or the selected file’s parent. Click a sector to reveal its row. Toggle **Disc + tree** to use the full width for the list.

- **Largest files here** — Select a folder on the Disc and choose **Largest Files**, or right-click a folder on the Disc or in the list and choose **Largest files here** to see up to 1,000 files ranked by allocated space, including subfolders. Choose **To folder** to return to that folder or **Entire scan** to see the overall ranking.
- **File types** — Choose **File types** in the list for the whole scan, or right-click a folder to summarize its contents. Switch between extensions and categories inferred from extensions. All visible files count, including those outside the top 1,000. Sort by count, allocated space or change since the previous scan. Select a row to see the files. Zero-count rows show groups that disappeared.
- **Search here** — Right-click a folder to search within it. Press Ctrl+F in a group’s file list to narrow that group. **Entire scan** clears the folder and group restrictions. Esc returns to the summary with its order and scroll position intact.
- **Multiple selection** — Ctrl-click to add or deselect rows in a list or search results. Shift-click or Shift+↑/↓ selects a range. **Add whole items** includes folder contents. Selecting a parent and child adds just the parent. Protected items, build outputs needing a scope and overlapping plans are skipped. **Remove from Basket** removes exact matches only. Esc clears the selection.
- **Filters** — Open Search (Ctrl+F), choose presets, edit their values and press Enter. For example, `ext:mp4,mkv min:1GiB before:2026-01-01` finds videos of at least 1 GiB modified before 2026 within the current scope. Add a name fragment to narrow the results. Filters match files only.
- **Limits** — `min:` and `max:` include the stated allocated size. Use whole numbers in B, KB through TB or KiB through TiB. Dates use local time and YYYY-MM-DD. The day in `since:` is included and the day in `before:` is excluded.
- **Move to another drive** — Right-click a file or folder and choose Move to Another Drive. Setting the first destination adds that item to the Basket. Changing the destination applies to all pending moves. Check the destination on each row before running the plan.
- **Free space target** — In the Basket, enter `50` for 50 GiB in total, or `+5 GiB` for another 5 GiB above the displayed free space. Units such as `500 MB` work too. Submit a blank field to clear the target. The target applies to the current scan location for this session.
- **Compare plans** — Local rebuilds may slow the next build or launch. Including download caches can require another download. Neither option looks for personal documents to delete. Archive only considers selected media, PDFs and archives of at least 1 MiB, unchanged for 90 days, directly inside folders with common names such as Downloads, Desktop, Documents, Pictures, Videos or Music. After choosing another drive, reopen Compare plans. The estimated destination balance includes existing moves and proposed additions.
- **Before running** — Compare each plan’s additions and the projected balance including your existing Basket. Omit individual suggestions, then use Add plan to Basket. Check the list, destination and disposal method. Existing actions stay in place. Changing the archive destination affects all moves. Items in custody still occupy space. Check any shortfall and compare the estimate with measured free space after running. Other apps can change the balance too.
- **Exclusions and recurring usage** — Right-click to exclude a location from bulk plans or lift its exclusion. This also covers suggestions for an enclosing folder. Manual choices remain available. Local history records up to 256 paths confirmed absent after each cleanup. After rescanning, Compare plans shows paths from the latest 200 runs that occupy space again. Use Next to cycle through them. Restored or unrelated files at the same path count too.
- **Review items** — The report shows the measured change in free space when available. Other activity may affect it. Choose **Review items** and select a remaining item to see why it stayed. Sizes are from the scan. Rescan after a partial cleanup to see current sizes.
- **Free space** — The list estimates gains from selected items. Step 3 counts only items that pass validation. Holding items frees no space immediately. The additional amount after seven days assumes successful release. Permanent deletion and cross-drive moves count toward immediate gains. Removing files inside WSL alone does not free host space.

- **Folders**: press the mark on the left, or double-click, to open a folder in place. The green part is what can be tidied up. With an earlier record, a column shows the change. Press a heading to sort.
- **Largest Files**: up to 1,000 of the largest files, wherever they are. Double-click one to see it among its folders.
- **The panel below**: what the selected item is and what you can do next. **More…** has the rest: open its location, copy its path, move it to another drive. A right-click opens the same menu.
- **Folders that hold other things, too**: **Put What Can Go in Basket** and Space take only the parts that can be tidied up. Source code and photos stay. To take the folder with everything in it, choose **Add the Whole Folder** under **More…**.
- **Keys**: ↑ ↓ select, ← → fold and unfold, Space puts an item in the Basket or takes it out, Esc goes back to the disc.

A WSL disk (`.vhdx`) does not go into the Basket with Space or the button, because deleting it would lose everything in it.

</details>

<details>
<summary>The Tidy Up List and How Far to Clean Rust target/</summary>

Items under **Check these yourself** have no deletion checkbox. Inspect the contents and choose a destination when a move button is available. To select individual files, use Disk. A folder containing recognized game data cannot be moved or removed as a whole.

The list has three parts, each sorted by how much could go at most. The button on the right of a row shows its choices or contents, and why it is listed.

- **Apps create these again**: temporary files, GPU shader caches, Rust `target/`, and package/build caches. **Pick What Apps Create Again** takes each row as it is shown. For a `target/` built within the last 7 days that means old versions only, or the incremental caches if there are none; built programs stay. Other caches used within the last 7 days are left out, and the line at the bottom says how many.
- **Check these yourself (never picked in bulk)**: `Downloads` installers, archives with extracted sibling folders, scattered document bundles, `Documents` game captures, and oversized `AppData` save warnings.
- **Freed in their own way (Recycle Bin, or by Windows and the tools they belong to)**: `Windows.old` / Windows Update caches, `rustup` toolchains, `conda` environments, shared `.cargo/registry` caches, `Steam` `appmanifest_*.acf` references, and WSL2 `.vhdx` unreclaimed slack.

Rust `target/` offers four choices, each wider than the one above. If you change it later, the Basket follows.

- **Old versions only** — removes versions of crates left behind whenever a dependency or a build setting changed. Whatever was built within a day of the last build stays, together with everything it was built from, so the next build stays about as fast. If something needed goes after all, Cargo builds just that crate again. To tell them apart, the app reads only the notes Cargo keeps in its `build` folder. If they cannot be read, or an older Cargo made the folder, this choice is not available.
- **Incremental caches, too** — the next build is a little slower, once.
- **Keep only the programs** — built programs and the libraries next to them stay, so your apps still start. Programs built in `examples` stay, too. Intermediates and debug symbols go, and the next build starts from scratch.
- **All build output** — programs go, too. Used only when you pick it.

Files you put in `target/` yourself stay whatever you choose. The exceptions are places and names that cannot be told from Cargo's own:

- `deps`, `build`, `incremental`, and `.fingerprint` are Cargo's workplaces. Anything you put in there goes with them.
- `doc` is where documentation is written. Anything in `static.files`, and any file of a web page (`html`, `js`, `css`, `json`, `woff2`, `svg`), goes even if you put it there.
- A file named like something that was built, with only another extension (`app.pdb` or `app.d` next to `app.exe`), counts as made by Cargo.

</details>

<details>
<summary>Themes, Visual Effects, Language (JA/EN), and Settings</summary>

Preferences are stored automatically in `%LOCALAPPDATA%\UNStorage\settings.json` (GNU/Linux: `$XDG_CONFIG_HOME/UNStorage/settings.json`).

- **Themes (4 choices)**: `Auto (System)` (follows OS dark/light as `Annular Eclipse` / `Midnight Sun`), `Annular Eclipse`, `Midnight Sun`, and `Lunar Eclipse`.
- **Visual effects** — Compare the discs in Settings. Choose `Simple` for flat colors, `Standard` for a gold rim and ticks, or `Rich` for a metallic bezel and glass shading. In Treemap, Standard shows each item’s share of the displayed total with a bar. Rich uses beveled glass tiles and circular gauges. Small tiles fall back to a bar or omit the gauge. Area ratios, protection indicators and click targets stay the same.
- **Language**: `Auto`, `Japanese`, or `English`.
- **Auto-Suggestion Scope**: `Exclude dot-folders from auto-suggestions (recommended)` (ON by default).
- **Default Removal Method**: Hold for 7 days (default) or permanent delete.
- **WSL2 Auto-Shrink**: Also compact `.vhdx` after removing WSL2 guest files (off by default; stops only that distribution, and waits while any other distribution is running).

</details>

<details>
<summary>Scan Speed, and Working While a Scan Runs</summary>

- When the same drive and folder can be verified, the app opens the last record and scans again in the background. You can look around, search, and fill the Basket meanwhile. The new result takes over without losing your place or the Basket. Only carrying out a cleanup waits until the scan ends.
- When you choose a whole NTFS drive to scan, Windows asks for administrator approval. With it, the app reads the drive's file table (the list of file names and sizes) in one go instead of opening every folder. It only reads and never writes.
- Declining is fine: the scan then opens folders one by one and takes longer. The automatic scan at startup never asks. It uses the fast way only if Windows is set to grant administrator rights without a prompt.
- To finish that automatic scan sooner, click **Approve to Finish Fast** at the bottom of the window. The scan goes on while Windows asks, so declining loses nothing.
- The fast way also measures exactly. Compressed files count what they really occupy, and a file with several names (hard links) counts once: at the name closest to the root, while the others show 0 B. Records measured in different ways are compared on equal terms, so the difference never shows up under **What Grew**.
- To stop being asked, clear **Read NTFS drives quickly** under **Settings**. On the command line, use `unstorage scan C:\ --fast`.

</details>

<details>
<summary>What Grew (Compare with Earlier Scans)</summary>

- Open **History → Saved places · Schedule · Timeline** or use the first command under Ctrl+K. Save up to 16 scan roots or selected folders. Forgetting a place keeps its records.
- **Enable hourly scans while open** is opt-in for each place. With **Keep every scan** enabled, the app scans one place at a time when the latest record is at least an hour old or there is no record yet. Closing the app stops scheduling.
- Records contain names and sizes and share a 512 MiB limit. The app reserves 2 GiB of free space on the recording volume. Check the list of places for reasons a scheduled scan was skipped, including a missing or replaced drive, a metered connection or an unknown connection type.
- Choose the previous scan, a scan near 7 or 30 days ago, or a specific timestamp. Missing periods are marked. Comparisons use estimates when measurement methods differ. Unreadable areas do not count as freed space.
- **History** lists read-only records even for disconnected drives and earlier versions. Browse folders in pages of 100 entries. Press Esc to resume your work. A standalone `.unsnap` also opens read-only.
- From the second scan on, **What Grew** at the top right of **1. Disk** lists the places that grew, largest first. On the disc, only parts that hold such a place keep their color, and the thickness of the rim shows how much they grew.
- The list also says whether a place can be created again. For a Rust `target/` or a folder of that kind, choose how far to clean right there and go on to the Basket. Where several such things grew together, **Review What Can Go** opens **2. Tidy Up**.
- **Compare with** offers older records. They are thinned out automatically: at most 8 per scan target, up to 180 days back.
- Records live in `%LOCALAPPDATA%\UNStorage\records` (GNU/Linux: `$XDG_DATA_HOME/UNStorage/records`). To stop keeping them, clear **Keep every scan** under **History**. Delete the folder to remove existing records.

</details>

<details>
<summary>When the Drive Will Be Full</summary>

- Below the heading of a drive, the app says roughly when it will be full at the current pace: today or tomorrow, in a few days, in about a week, or in about a month. If it lasts longer, it says nothing.
- Once the scan is done, it also names the place that grew most since an earlier record. Click the line to open **What Grew**.
- This is a rough guide. Large downloads and cleanups change it, so it never names a number of days. It goes by the last day or the last 30 days, whichever filled the drive faster.
- It needs at least half a day of readings, so it may stay silent on the first day.
- Only the free space and the time are noted when you open the app, in `%LOCALAPPDATA%\UNStorage\free-space.tsv` (GNU/Linux: `$XDG_DATA_HOME/UNStorage/free-space.tsv`). Forecasting does not require a background service. Clear **Keep every scan** under **History** to stop both the notes and the forecast.

</details>

<details>
<summary>When a Drive Is Nearly Full (Free Now)</summary>

- When less than a tenth of the drive (30 GiB at most) is free, **1. Disk** offers to free space right away at the top right.
- It starts with what costs least to lose: compiler intermediates and display caches of apps, gathered from all projects. If that is not enough, it offers output nobody used for 7 days.
- The button opens a list of places and sizes. You can look at every place, and nothing is deleted until you confirm it there.
- These items are **not held in custody and cannot be restored**. Holding them would keep them on the same drive and free nothing.
- Anything being built, anything changed since the scan, and files you put into `target/` yourself stay. A cache known only by a common name is not deleted here unless it lies in a folder for app data, such as `AppData`. Those of Python tools (`__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `.tox`) may go wherever they are.

</details>

<details>
<summary>Seven-Day Custody (Restore / Free Now)</summary>

- Cleaned items are not deleted. They move into a `UNStorage-Custody` folder on the same drive, without being copied, so even large items take little time and nothing inside changes. On the drive that holds `%LOCALAPPDATA%` (usually `C:`) this is `%LOCALAPPDATA%\UNStorage\UNStorage-Custody`; on other drives it is a folder with your user name inside `UNStorage-Custody` at the drive root.
- **Restore** puts an item back. If the name is taken or the destination passes through a link or junction, the item stays in custody. Restoring individual files on Windows requires hard link support.
- **Free Now** deletes an item permanently after a confirmation. If something in it cannot be read, nothing is deleted and the reason is shown.
- Free space does not grow while items are held. Items older than 7 days are deleted permanently the next time U.N. Storage opens, and the release is recorded in **History**.
- Anything that arrives or changes while an item is being deleted stays, too.
- Items that changed while they were being put into custody or held, items that cannot be shown to be unchanged (such as those held by 0.5.0 or earlier), and items that could not go back are not deleted after 7 days. They are marked **Kept**, and you decide whether to restore them or free the space.
- Items inside WSL2 go to that distribution's own Trash.
- `unstorage custody` lists held items; `unstorage custody restore <id>` moves one back.

</details>

<details>
<summary>CLI Commands and .unsnap Snapshot Diffing</summary>

The `unstorage` CLI provides headless scanning, snapshot diffing, and streaming exports.

On Windows, type `.\unstorage` in the extracted folder, or add the folder to PATH and type `unstorage`. The `unstorage.com` file next to the app waits for the command and returns its result. If you type the name with `.exe`, the terminal goes on without waiting.

```sh
# Scan a directory and save a compact .unsnap snapshot
unstorage scan C:\workspace --save before.unsnap

# Inspect a WSL2 .vhdx (ext4) image directly without 9P overhead
unstorage vhdx C:\path\to\ext4.vhdx

# Diff two .unsnap snapshots to pinpoint growing subtrees
unstorage diff before.unsnap after.unsnap

# Stream-export snapshot data as JSONL, CSV, or Markdown
unstorage export after.unsnap --format markdown
```

</details>

<details>
<summary>Local MCP Server (unstorage mcp) and Safety Boundaries</summary>

`unstorage mcp` runs a JSON-RPC 2.0 Model Context Protocol server over `stdio`. Access is strictly bounded by explicit `--allow-root` directories, and **no direct delete, move, or compact tool is ever exposed**.

- Only read-only inspection queries and two-stage basket proposal staging (`mcp_proposals`) are available.
- Filenames inside sensitive directories (`.ssh`, `.gnupg`, `.aws`, `.kube`, etc.) are automatically redacted.
- Only caches and build output that the scan proves can be made again may be proposed. Source code, documents, whole projects, and anything unrecognized are refused, whatever reason the client gives.
- Each proposal is shown with its location and why it was recognized. Staged proposals are never executed unless explicitly reviewed and adopted inside **3. Basket**.

</details>
