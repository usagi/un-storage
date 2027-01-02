# Changelog

All notable changes to **U.N. Storage** are documented in this file.

## [Unreleased]

## [1.10.0] - 2027-01-02

- Save named sorting rules for a folder. Review changes since the last preview before moving files.
- Save up to 16 places in History. Compare disk usage with the previous scan, a scan near 7 or 30 days ago, or a specific record.
- Opt into hourly scans for each place while the app is open. Scheduled scans skip metered or unknown connections and low storage.
- Browse disconnected drives, earlier versions’ records and standalone .unsnap files in read-only mode. A replacement drive at the same path does not inherit the old selection.

- よく使うフォルダーに仕分け条件を名前付きで保存できます。再利用すると、前回から変わった候補を移動前に確認できます。
- 「記録」から最大16件の場所を保存し、前回・約7日前・約30日前・選んだ日時の記録と容量を比較できます。
- 場所ごとに起動中の毎時記録を選べます。初期状態は手動です。従量制接続や接続種別が不明な場合、空き容量が不足する場合は定期走査を見送ります。
- 未接続のドライブ、旧版の記録、単独で開いた .unsnap は閲覧専用です。同じパスに別の媒体が接続されても、元の選択を引き継ぎません。

## [1.9.0] - 2027-01-02

- Collect moves from multiple folders in **Workbench**, including moves to another drive. Reopen it after a restart to review pending rows or undo completed moves.
- Save an **Organize** draft, drag rows to change destinations or rename files by modification date and sequence number. Select related files together, such as videos and subtitles or RAW and JPEG images.
- Open an extracted folder and choose **Duplicates → Compare ZIP** to compare relative paths and contents without extracting files to disk. See changed files and files unique to each side.
- Pan and zoom photos together. Folder duplicate comparisons and incremental NTFS scans across multiple changed locations have also improved.

- **整理作業台**に複数のフォルダーから移動予定を集め、別ドライブにも整理できます。再起動後も作業台で未処理の行を確認し、完了した移動を取り消せます。
- **仕分け**の下書き保存、ドラッグによる移動先変更、更新日と連番での名前変更に対応しました。動画と字幕、RAW と JPEG などをひと組で選べます。
- 展開先で **重複を探す → ZIP と照合** を選ぶと、ディスクに展開せずに相対パスと内容を比較できます。片側にしかないファイルと内容の違いを区別します。
- 写真の比較で同じ位置を拡大・移動できるようになりました。フォルダー間の重複比較と、NTFS で複数の場所が変わったときの差分走査も改善しました。

## [1.8.1] - 2027-01-02

- **Restore as** reserves a new folder before restoring grouped items. An existing destination leaves the items in custody.
- **別名で戻す** で複数の項目をまとめて復元する前に、新しいフォルダーを確保します。同名の復元先がある場合は預かりに残します。

## [1.8.0] - 2027-01-02

- Press Ctrl+F5 on Windows to refresh a live scan using NTFS journal changes. Fall back to a full walk when a safe scope cannot be identified.
- Bundle UN Package Manager 2.14.1 on Windows. On Linux, use the standalone 2.14.1 manager for interrupted updates.

- Explore up to three treemap levels. Color by protection or likely owner, and pin items for comparison from Ctrl+K.
- Search commands, compare nearby 7- and 30-day records, revisit cleared paths and manage protection rules even for unavailable drives.
- Extend custody by a week, suspend expiry or restore under a different name on the same volume. Bulk release skips suspended items.
- Limit automatic scan records across all locations to 512 MiB.

## [1.7.1] - 2027-01-02

- Reject redirected custody and restore paths. Keep conflicting items in custody instead of replacing a new file.

## [1.7.0] - 2027-01-01

- Preview three visual effects in Settings. Treemap shows shares of the displayed total with bars in Standard and circular gauges on large glass tiles in Rich. All three finishes preserve tile areas and controls.
- Protect a path from all cleanup or allow only moves. Recheck rules at execution even for an older basket. Show archive space, possible downloads and blocked items in the Basket.
- Distinguish rebuildable data from downloads, moves, review, app-managed items and protected files. Recognize additional game, creative, backup and sync data and recheck selected management markers before acting.
- Navigate Disk with history, inspect selection details, remember sorting and flag possible moves in growth comparisons.
- Preview related files together, compare camera information and flag matching direct file sets in duplicate review.
- Reuse unchanged node mappings during partial refresh and shorten the search delay.

## [1.6.3] - 2026-12-31

- Preserve game cache protection when scanning a subfolder directly or opening a saved scan of it. Recognize case variations of the three supported player cache names.

## [1.6.2] - 2026-12-31

- Prevent whole-folder cleanup from including recognized game data through a parent folder. Other files alongside it remain selectable.
- Remove deletion checkboxes from review suggestions and their expanded contents. Use the move button for eligible groups or select individual files in Disk.
- Clarify that a matching folder name does not prove an archive was extracted.

## [1.6.1] - 2026-12-31

- Protect recognized Unity game data when scanning folders or opening saved scans. Numbered folders could be mistaken for older versions and selected together for removal. They no longer count toward reclaimable space or provide a batch cleanup action based on numbering alone.
- Require the standard VRChat location before identifying WindowsPlayer caches as VRChat downloads. Ask for review before cleanup.

## [1.6.0] - 2026-12-30

- Switch between a disc and an area-weighted treemap. Compare file type, age and changes in allocated size. Resize the split view, expand the disk chart or plot filtered files.
- Preview search counts and allocated file size while typing. Combine alternatives with ` || `, add required words with `and:`, match hiragana and katakana with `kana:` and search the latest saved record for each location.
- Pin up to three folder or search views within a scan. Invert a selection, copy multiple paths or names, and drag items onto the Basket for review.
- Refresh a selected branch with F5 from the disk or tree. Check cancellation during large result sorts.

## [1.5.1] - 2026-12-30

- Limit range selection and keyboard navigation to the items shown in a media comparison. Files between the chosen items in the full gallery could otherwise be selected without appearing in the comparison.

## [1.5.0] - 2026-12-30

- Browse photos and videos by date. Compare two to four previews at shared zoom, review visually similar shots, bursts and recording sessions, and find long videos with an optional local decoder.
- Preview Downloads, task and saved-filter moves side by side with their original locations. Keep or omit individual files before moving them.
- Show preview memory and settings and record sizes. Clear visible previews without affecting custody or undo data.
- Reuse case-insensitive name ranks when sorting large results with repeated names. Extend the release-mode listing benchmark with extension and filename queries.

## [1.4.1] - 2026-12-30

- Check archive space using at least the logical size and combine demand across folders on the same volume.
- Stop archive moves if the destination volume identity changes after review. Protect newly created files against replacement during copying.
- Respect bulk exclusions across path case changes on Windows.

## [1.4.0] - 2026-12-30

- Compare local rebuilds, download caches and archive moves against a total or additional free space target. Review and omit suggestions before adding them to the Basket.
- Show available space after existing and proposed moves, distinguish immediate gains from custody release and compare estimates with measured results.
- Highlight paths using space again after cleanup. Exclude files or folders from bulk cleanup and pause suggestions if exclusions cannot be read.

## [1.3.1] - 2026-12-29

- Recheck both folders when undoing a move, including project markers added after preview.
- Reject unverifiable archive space, redirected archive parents and same-volume host moves. Use exclusive creation and verified copying for archive transfers.
- Clarify when the application reads file contents.

## [1.3.0] - 2026-12-29

- Sort loose files by date or a saved rule, compare name conflicts and undo moves from the original folder after restarting.
- Compare identical files across folders or drives and choose which copy to keep in each group. Recheck contents before acting on duplicate selections.
- Explore disk usage by development environment, including Node.js, Python and .NET. Exclude mixed Rust build folders from cleanup suggestions when unexpected files are detected.
- Reuse name classifications when merging partial scans.

## [1.2.1] - 2026-12-29

- Recheck project markers before moving each file, including when a project appeared after the preview. Undo no longer tries to create the original folder or requires a parent above a drive root.
- Clarify when duplicate checks and photo previews read file contents in both manuals.

## [1.2.0] - 2026-12-29

- Open everyday folders directly and review suggestions for sorting loose files by type or by a short date range. Preview each move, skip individual files and undo the batch during the same session.
- Find identical files in a chosen folder and its subfolders. Compare JPEG, PNG and WebP thumbnails side by side and choose which copies to put in the Basket.
- Browse the full file list beyond the first 1,000 results. Use path, exclusion, wildcard and regular expression filters, range selection, favorites and navigation history.

## [1.1.1] - 2026-12-29

- Changing the move destination updates every pending move in the Basket and recalculates the execution plan. Setting a destination for the first time now adds the item you selected.

## [1.1.0] - 2026-12-29

- **Explore a folder.** See its largest files across subfolders, group by type or extension, and compare counts, allocated space and changes. Search within the current scope and add selected files to the Basket.
- **Set a free space target.** Check how much space you still need now, after cleanup and after custody ends. Setting a target never triggers deletion.
- **Review the result.** Compare measured free space before and after cleanup. Inspect unfinished items and see why they stayed. Changed files no longer contribute stale estimates to the execution plan.
- **Reliability.** Release custody and build locks explicitly when other processes are starting. Correct the Linux package launch entry and block startup during interrupted updates on both platforms.

## [1.0.2] - 2026-12-29

- Serialize restore and automatic release for each item in custody. Keep items that could not return to their original location. Cancel pending actions when the custody list changes.

## [1.0.1] - 2026-12-28

- **Disk** now lets you put a selected file or folder in the Basket directly, even when there is no automatic suggestion. Use the button, Space or the context menu. Copy Path now follows the selection on the disc.
- **Disc + tree** shows the folder tree beside the disc. Select rows with Ctrl or Shift to add or remove several items at once. Parent folders and their contents count only once.
- **Search** can combine a name with file extensions, allocated size and modification dates across the full scan.
- **Free space** now distinguishes immediate gains from space that may become available when seven-day custody ends. Files removed inside WSL are counted separately from host space. When space runs low, Largest Files is available even if there are no cleanup suggestions.

## [1.0.0] - 2026-12-27

One list for everything that can be tidied up, faster cleanups, and nothing goes that you did not see and agree to.

- **The list** is one table that opens in place, with what can be tidied up, the size, and the change since an earlier record in each row. The separate tree, map and view modes are gone.
- **Largest Files** lists up to 1,000 of the largest files, wherever they are.
- **Temporary files** used in the last seven days stay, whichever folder inside `Temp` you pick. Before, the rule held only for `Temp` as a whole. The sizes shown are now what can really go.
- **Folders that hold other things, too**: the list puts only the parts that can be tidied up into the Basket. Before, Space took the whole folder, source code included. Taking everything is now a choice of its own.
- **Faster cleanup**: large folders are checked and deleted by several threads, about four times as fast in our measurements. Nothing is deleted before the whole item has been checked, as before.
- **Permanent deletion** takes only what the check saw. A file that appears, changes, or is swapped for another of the same name meanwhile stays. The same holds inside WSL2 and when held items are deleted after seven days.
- **What was scanned is what goes**: if another file or folder took the place of the one you picked, it stays, even if its dates are older than the scan.
- **Keep only the programs** keeps the programs in `examples`, too, and files of your own next to them. A copy such as `app.backup.pdb` is no longer taken for build output, nor are a `.d` file on its own, empty files, and your own files in `target/doc` other than web pages.
- **Partly cleaned items** stay in the Basket and say how many entries are left. They no longer count as done in the report either, nor in the history of a run that was cut off. The report names every amount: removed, held, moved to another drive, or in the Trash of WSL.
- **The same protection from everywhere**: home folders, `AppData`, and `Documents` cannot be picked as a whole, wherever the scan began. Files of your own in a Rust `target/` also stay when a folder inside it is picked, and a running build is noticed from any depth. If a build lock cannot be checked, the folder stays.
- **Seven-day custody** never deletes something by itself that came while the item was being put away. **Free Now** deletes nothing if a part cannot be read, and says so. It also notices when a held file was replaced, even by an older or smaller one. Items held by 0.5.0 or earlier cannot be checked that way, so they wait for your decision instead of being deleted after seven days.
- **Linux**: items on another drive are held on that drive. Drives whose names contain spaces are listed correctly, other mounts of the same disk, such as `/home` on btrfs, are no longer called virtual, and items moved to the Trash carry the local time.
- **WSL2**: a disk is matched to its distribution by its full path, and its files are read from that distribution, never from the default one. Compacting no longer shuts down WSL as a whole.
- **Holding for seven days** takes about a third of the time for large folders.
- **One language**: findings, drive names, and the reasons why something stays now follow the language you chose. Before, many were always in Japanese and some always in English.
- **Moving to another drive**: an item that changed after the scan is not moved, nor is one to which something was added before the copy began, and a file that changes after it was copied stays where it was. The original also stays if its copy is gone or was replaced, empty folders included.
- **Saved scripts** look at the disk when they run and skip what changed after the scan. They do not notice another item with older dates in the same place, which the app does. They leave repositories and folders with temporary files alone, and anything inside a folder named `Temp` or `tmp`, because only the app can tell what is in use. The totals at the top count only what the script does.
- **Inside WSL2**, builds wait until a cleanup is over, and what lies in `/tmp` stays if it was used in the last seven days. If the Trash of WSL is on another file system, the item stays and the reason is shown.
- **Moving out of WSL2** no longer leaves empty folders behind.
- **Copied WSL commands** name the distribution they are for and no longer shut down WSL as a whole.
- **Changing how far a `target/` is cleaned** no longer drops a part you had set to move to another drive.
- **Tidy Up** is one list, sorted by how much can go, instead of seven categories. A row shows one number: what goes into the Basket. Rust `target/` folders say what happens after each choice, and changing it updates the Basket at once.
- **What Grew** leads straight to the cleanup: choose how far to clean where you noticed the growth, then check it in the Basket.
- **Picking in bulk** takes only old versions from Rust projects in use, or their incremental caches if there are none, and says how many places were left out.
- **Steam games** are listed only when they are in the place you scanned.

## [0.5.0] - 2026-12-26

This version closes gaps where a cleanup could reach further than what you had checked.

- **Moving to another drive**: names that differ only in case are never merged, the original is compared once more after the copy, and only what was copied is removed. On any difference the original stays and the unfinished copy goes.
- **Seven-day custody**: items that changed while they were held, and items that could not go back, are kept after seven days until you decide.
- **Free Now on a nearly full drive**: every place is listed before you confirm. Caches known only by a common name are no longer deleted for good outside app data folders.
- **Basket**: choosing permanent deletion applies to the current list only; the default changes only in Settings. Adding in bulk never widens a choice you made yourself. The button that ran the whole list again under the name of a retry is gone.
- **Closing during a cleanup**: the window closes once the current item is done. Each item is logged as it goes, so a run that was cut off shows up in History.
- **Recycle Bin**: emptying it is left to the system alone, so bins of other users on the drive stay.
- **Linux**: a file system mounted inside a folder is never touched when the folder is cleaned.
- **Running builds**: locks inside a folder are held, too, while it is deleted. Inside WSL2, folders with a running Cargo build are now kept.
- **Clearer numbers**: the Basket no longer shows held items as gained space.
- **History**: times follow the clock of your computer.
- **Manual**: now says that the app also reads the lists of games Steam keeps.
- **Rust builds**: a new gentlest level removes only versions of crates that no recent build uses, so the next build stays fast. For this the app reads the notes Cargo keeps in `target/`.
- **Forecast**: opening a drive says roughly when it will be full at the current pace, and names the place that grew most. Nothing runs in the background.
- **What Grew**: folders with many grown parts name the ones that stand out. Opening a record that was just thinned out no longer fails.
- **Basket**: the largest items come first, and the report no longer calls removed bytes free space. The measured free space is shown next to it.
- **Text drawing**: moved to maintained font libraries (UNUIT 4.0). The look stays the same.

## [0.4.0] - 2026-12-26

- **Exact sizes**: fast scans of NTFS drives count what compressed files really occupy and count files with several names once.
- **What Grew**: records measured in different ways are compared on equal terms.
- **Command line on Windows**: terminals wait for `unstorage` to finish and get its exit code. Ctrl+C stops the work, too.
- **Text**: Japanese and Latin letters now share one baseline.
- **Cleanup reports**: the freed amount no longer includes files that stay under another name.

## [0.3.0] - 2026-12-26

- **Nearly full drives**: the first screen says how little is left and frees what costs least to lose, across all projects, in one confirmed step. These items are deleted right away, because holding them would not free anything.
- **Finish a running scan fast**: one click switches the background scan of a drive to its file table. The slower scan goes on until the approval is given.
- **Startup scan**: read from the file table right away on computers set to grant administrator rights without a prompt.
- **Rust builds**: a new level removes everything except the built programs and the libraries next to them, usually well over 90% of `target`. Automatic choices never take built programs any more.
- **Running builds**: output of a running Cargo build is never moved or deleted. A build started during a permanent deletion waits for it.
- **Text input**: the box shows a caret, follows long text, and tells the input method where to open its candidates.

## [0.2.0] - 2026-12-26

- **Fast**: whole NTFS drives can be read from their file table after administrator approval. Without it, scans open folders one by one as before.
- **Work while scanning**: opens with the last record at once and scans in the background. The new result takes over without losing your place or the Basket.
- **MCP server**: clients may propose only items proven to be rebuildable. Whole projects, source code, and anything unrecognized are refused, and archive proposals are no longer accepted.
- **Basket**: each proposed item shows where it is and why it was recognized.
- **What Grew**: places that only one of the two scans could read no longer count as growth.

## [0.1.0] - 2026-12-25

First release.

- **Disk**: the whole drive on one disc, with free space, what fills the rest, and what can be tidied up.
- **What Grew**: a compact record of every scan, and the places that explain the growth since an earlier one.
- **Tidy Up**: suggestions with the reason each item was recognized. Only files that can be made again are offered. Repositories, files that changed after the scan, and files a build tool did not create stay.
- **In Custody**: tidied items are held for seven days on the same drive and can be restored or released early.
- **WSL2**: `.vhdx` disks are read directly, including updates still pending in their log. Items inside can be cleaned, and unused space can be returned to Windows without stopping other distributions.
- **Snapshots**: compact `.unsnap` files with comparison and JSONL / CSV / Markdown export.
- **History**: a complete log of every cleanup.
- **Command line**: `scan`, `vhdx`, `inspect`, `ecosystem`, `diff`, `export`, `suggest`, `plan`, and `custody`.
- **MCP server**: read-only queries and cleanup proposals over `stdio`, limited to the folders you allow.
- Japanese and English, three themes plus automatic, and three levels of visual richness.
