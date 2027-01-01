//! Display language catalog (`System` / `日本語` / `English` + external `languages/*.toml` overrides)
//! built on `unuit_ui::i18n::Catalog` (`100% #![forbid(unsafe_code)]`).
//!
//! Never localizes filesystem paths, volume serials, `NTFS`/`ext4`/`VHDX`, byte units (`GiB`/`MiB`),
//! or CLI/MCP wire identifiers.

use std::{
	env, fs, io,
	path::{Path, PathBuf},
	sync::{
		LazyLock, Mutex,
		atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
	},
};
use unstorage_core::lang::{detect_os_locale, locale_tag_is_ja, use_japanese};
use unuit_ui::i18n::Catalog;

macro_rules! messages {
	($($key:ident => ($path:literal, $en:literal, $ja:literal),)*) => {
		#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
		pub enum Msg { $($key,)* }
		const ITEMS: &[(Msg, &str, &str, &str)] = &[$((Msg::$key, $path, $en, $ja),)*];
	};
}

messages! {
	WindowTitle => ("app.title", "U.N. Storage   ·   Disk Cleanup & Space Analyzer", "U.N. Storage   ·   ディスク整理・容量アナライザー"),
	LanguageReadErr => ("language.read", "Could not read external translations; using built-in dictionary.", "外部辞書を読めないため内蔵辞書を使用します。"),
	LanguageRejectErr => ("language.reject", "Rejected invalid translation file:", "無効な翻訳ファイルを除外しました:"),
	UnpmInterrupted => ("unpm.interrupted", "An interrupted UNPackageManager update (.unpm-transaction) was detected. Open standalone UNPackageManager to recover before launching U.N. Storage.", "中断された更新処理 (.unpm-transaction) を検出しました。単独版 UNPackageManager を起動して復旧を完了させてから起動してください。"),
	UnpmLaunched => ("unpm.launched", "Opened bundled UNPackageManager.", "同梱の UNPackageManager を開きました。"),

	// Single Clean Top Bar: Human 3-Step Flow (`① ディスク` › `② 減らす` › `③ バスケット`) + Quiet Right Utilities
	ModeEasyClean => ("mode.easy_clean", "2. Tidy Up", "② 減らす"),
	ModeEasyCleanFmt => ("mode.easy_clean_fmt", "2. Tidy Up (%{n})", "② 減らす (%{n})"),
	ModeDisk => ("mode.disk", "1. Disk", "① ディスク"),
	ModeBasketEmpty => ("mode.basket_empty", "3. Basket", "③ バスケット"),
	ModeBasketFmt => ("mode.basket_fmt", "3. Basket (%{gain})", "③ バスケット (%{gain})"),
	HdrLocations => ("hdr.locations", "Drives", "対象切替"),
	HdrHistory => ("hdr.history", "History", "記録"),
	HdrSettings => ("hdr.settings", "Settings", "設定"),
	HdrSearch => ("hdr.search", "Search", "検索"),
	HdrOpen => ("hdr.open", "Open", "開く"),

	// Inline Input Prompt Bar
	EditScanBtn => ("edit.scan_btn", "Scan", "走査"),
	EditScanHint => ("edit.scan_hint", "Absolute folder or .vhdx path to inspect", "走査するフォルダーまたは .vhdx の絶対パス"),
	EditFindBtn => ("edit.find_btn", "Search", "検索"),
	EditFindHint => ("edit.find_hint", "Name or filters   e.g.   ext:zip,7z min:100MiB before:2026-01-01", "名前や条件を入力　例　ext:zip,7z min:100MiB before:2026-01-01"),
	FilterError => ("filter.error", "Check the filter: %{term}", "絞り込み条件を確認してください　%{term}"),
	FilterTypes => ("filter.types", "Archives", "圧縮ファイル"),
	FilterVideo => ("filter.video", "Videos", "動画"),
	FilterOlder => ("filter.older", "Over a year old", "1 年より前"),
	FilterRecent => ("filter.recent", "Last 7 days", "直近 7 日"),
	FilterHint => ("filter.hint", "Combine filters and press Enter. Try *.jpg  path:album  not:copy  or  re:^IMG_", "条件を組み合わせて Enter で検索。例　*.jpg  path:album  not:copy　または　re:^IMG_"),
	Split => ("list.split", "Disc + tree", "円盤とツリー"),
	BatchCount => ("list.batch_count", "%{n} selected", "%{n} 件を選択中"),
	BatchAdd => ("list.batch_add", "Add whole items", "選択した物をまとめて入れる"),
	BatchRemove => ("list.batch_remove", "Remove from Basket", "バスケットから外す"),
	BatchClear => ("list.batch_clear", "Deselect", "選択解除"),
	BatchHint => ("list.batch_hint", "Folders include their contents. Protected items and special cleanup options are skipped.", "フォルダーは中身ごと対象です。保護対象や個別の範囲指定が必要な物は除きます。"),
	BatchResult => ("list.batch_result", "Basket changes: %{n}   ·   Skipped or covered: %{skip}", "バスケットを変更した項目 %{n} 件　対象外・重複 %{skip} 件"),
	EditSaveBtn => ("edit.save_btn", "Save", "保存"),
	EditSaveHint => ("edit.save_hint", "New .unsnap absolute path  ·  never overwrites", "新しい .unsnap の絶対パス  ·  上書き不可"),
	EditDiffBtn => ("edit.diff_btn", "Compare", "比較"),
	EditDiffHint => ("edit.diff_hint", "Another .unsnap snapshot of the same root", "同じ走査場所の別の .unsnap 記録"),
	EditLoadBtn => ("edit.load_btn", "Open", "開く"),
	EditLoadHint => ("edit.load_hint", "Absolute path to .unsnap file or folder", "記録ファイル (.unsnap) またはフォルダーの絶対パス"),
	EditArchiveBtn => ("edit.arch_btn", "Set", "設定"),
	EditArchiveHint => ("edit.arch_hint", "Destination for all Basket moves on another drive (absolute path)", "バスケットの全退避項目に適用する別ドライブのフォルダー（絶対パス）"),
	EditCancel => ("edit.cancel", "Cancel", "取消"),

	// S0: Drive & WSL2 VHDX Launcher
	S0PhysicalFmt => ("s0.physical_fmt", "Physical Total %{total}   (Used %{used}  /  Free %{free}  ·  %{drives} physical drive(s))", "物理総容量 %{total}   （使用中 %{used}  /  空き %{free}  ·  物理ドライブ %{drives} 台）"),
	S0ExcludedFmt => ("s0.excluded_fmt", "Excluded from total to avoid double-counting: %{virtuals} virtual/cloud mount(s), %{vhdxs} WSL2 .vhdx disk(s) (%{vhdx_size})", "二重計上防止のため物理合計から除外: 仮想・クラウド %{virtuals} 件 / WSL2 .vhdx %{vhdxs} 件 (%{vhdx_size})"),
	S0DrivesHeading => ("s0.drives_heading", "Drives & WSL2 Virtual Disks", "ドライブ・WSL2 仮想ディスク"),
	S0QuickHeading => ("s0.quick_heading", "Browse folders & snapshots", "身近なフォルダーと記録"),
	S0TagPhysical => ("s0.tag_physical", "DRIVE", "物理ドライブ"),
	S0TagSameDisk => ("s0.tag_same_disk", "SAME DISK", "同じディスク"),
	S0TagVirtual => ("s0.tag_virtual", "VIRTUAL / CLOUD", "仮想・クラウド"),
	S0TagVhdx => ("s0.tag_vhdx", "WSL2 VHDX", "WSL2 仮想ディスク"),
	S0ScanAction => ("s0.scan_action", "Scan Drive ›", "このドライブを走査 ›"),
	S0VhdxAction => ("s0.vhdx_action", "Inspect VHDX ›", "VHDX内部を調査 ›"),
	S0CustomBtn => ("s0.custom_btn", "Scan Custom Folder Path…", "フォルダーのパスを指定して走査…"),
	S0OpenSnapBtn => ("s0.open_snap_btn", "Open Saved .unsnap…", "保存済み .unsnap を開く…"),
	S0DropNote => ("s0.drop_note", "Flow:  1. See the disk  →  2. Pick what to tidy up  →  3. Check the Basket and hand over for 7 days", "流れ:  ① ディスクで見る  →  ② 減らす物を選ぶ  →  ③ バスケットで確かめて、7日間預ける"),
	S0ResumeBtn => ("s0.resume_btn", "‹ Back to Current Results", "‹ 現在の結果へ戻る"),

	// Mode 1: Smart Categorized Cleanup (`おすすめ整理` — 7 Human Categories)


	Cat0Recycle => ("cat.0_recycle", "Recycle Bin", "ごみ箱 ($Recycle.Bin)"),
	TidyTitle => ("tidy.title", "What can go", "片付けられる物"),
	TidySub => ("tidy.sub", "Sorted by how much could go at most. The number is what goes into the Basket.", "減らせる量の大きい順です。右の数字は、選ぶとバスケットに入る量です。"),
	TidyPickAll => ("tidy.pick_all", "Pick What Apps Create Again", "作り直せる物をまとめて選ぶ"),
	TidyEmpty => ("tidy.empty", "Nothing to tidy up was found here.", "ここには、片付けられる物が見つかりませんでした。"),
	TidyRemake => ("tidy.remake", "Apps create these again", "作り直せる物"),
	TidyOwn => ("tidy.own", "Check these yourself", "自分で確かめる物"),
	TidySpecial => ("tidy.special", "Freed in their own way", "専用の方法で空ける物"),
	TidyInUse => ("tidy.in_use", "Used in the last 7 days. It will be created again, but you would have to wait.", "7日以内に使った物です。作り直せますが、待つことになります。"),
	TidyRemakeThen => ("tidy.remake_then", "It is created again the next time it is needed.", "次に使う時、自動で作り直します。"),
	TidyScope => ("tidy.scope", "How Far…", "範囲を変える"),
	TidyInside => ("tidy.inside", "Look Inside", "中を見る"),
	TidyMore => ("tidy.more", "Details", "くわしく"),
	TidyClose => ("tidy.close", "Close", "閉じる"),
	TidyEmptyBin => ("tidy.empty_bin", "Empty Recycle Bin…", "ごみ箱を空にする…"),
	TidyCompact => ("tidy.compact", "Shrink Virtual Disk…", "仮想ディスクを縮める…"),
	TidySteamFmt => ("tidy.steam", "Not played for %{n} days. Uninstall it in Steam.", "%{n} 日遊んでいません。Steam から取り除けます。"),
	ScopeRowFmt => ("scope.row", "%{name}. %{then}", "%{name}。%{then}"),
	ScopePending => ("scope.pending", "Looking for old versions…", "古い版を調べています…"),
	ScopeOld => ("scope.old", "Old versions only", "古い版だけ"),
	ScopeOldThen => ("scope.old_then", "The next build stays fast", "次のビルドは速いまま"),
	ScopeOldNone => ("scope.old_none", "No old versions were found", "古い版は見つかりませんでした"),
	ScopeIncremental => ("scope.inc", "Incremental caches, too", "増分キャッシュも"),
	ScopeIncrementalOnly => ("scope.inc_only", "Incremental caches only", "増分キャッシュだけ"),
	ScopeIncrementalThen => ("scope.inc_then", "The next build is a little slower, once", "次のビルドが1回だけ少し遅い"),
	ScopePrograms => ("scope.programs", "Keep only the programs (EXE, DLL)", "実行ファイルだけ残す（EXE・DLL）"),
	ScopeProgramsThen => ("scope.programs_then", "Built apps still start. The next build starts from scratch", "作ったアプリは動く。次のビルドは最初から"),
	ScopeAll => ("scope.all", "All build output", "生成物を全部"),
	ScopeAllThen => ("scope.all_then", "The built programs go, too", "作ったアプリも消える"),
	NoticeLeftInUseFmt => ("notice.left_in_use", "%{n} place(s) used recently or still being looked up were left out. You can check them one by one.", "最近使った物か、まだ調べている物を %{n} か所残しました。1つずつなら選べます。"),
	GrowthPickFmt => ("grow.pick", "Pick This (%{size})", "これを選ぶ（%{size}）"),
	GrowthMoreFmt => ("grow.more", "%{n} more", "ほか %{n} か所"),
	GrowthUnpick => ("grow.unpick", "Take Back", "選ぶのをやめる"),
	ToBasketBtn => ("basket.check", "Check in Basket ›", "バスケットで確かめる ›"),
	GrowthCanRemake => ("grow.remake", "Can be created again", "作り直せる物"),
	GrowthHasRemake => ("grow.has_remake", "Holds things that can be created again", "作り直せる物が入っています"),
	GrowthVhdx => ("grow.vhdx", "Virtual disk", "仮想ディスク"),
	GrowthOwn => ("grow.own", "Look inside before deciding", "中を見て確かめる物"),
	GrowthRemakeFmt => ("grow.sub_remake", "%{sub} %{size} of what grew can be created again.", "%{sub}増えた物のうち %{size} は、作り直せる物です。"),
	BulkWinStorageBtn => ("bulk.win_storage", "Windows Temp Settings ↗", "Windows 設定 ↗"),

	ItemMoveDriveBtn => ("item.move_drive", "Move Drive", "別ドライブ退避"),
	ItemOpenInMap => ("item.open_map", "In the List", "一覧で見る"),
	ItemCleanedBadge => ("item.cleaned", "FREED ✓", "解放済み ✓"),
	ItemHiberfilBtn => ("item.hiberfil_btn", "Copy `powercfg /h off`", "無効化コマンドコピー"),

	// Mode 2: Explorer Navigation & Table
	NavBack => ("nav.back", "‹ Back", "‹ 戻る"),
	NavClear => ("nav.clear", "Clear", "解除"),
	NavSearchFmt => ("nav.search_fmt", "Search Results   \"%{q}\"", "全体検索   「%{q}」"),


	ColName => ("col.name", "Name", "名前"),
	ColAllocated => ("col.allocated", "Size", "サイズ"),
	ColAge => ("col.age", "Updated", "更新時期"),
	ColVanishedHdr => ("col.vanished_hdr", "Previous name & parent   /   Previous size", "前回の名前・親フォルダー   /   前回のサイズ"),

	BadgeChecked => ("badge.checked", "IN BASKET", "バスケット済"),
	BadgeMoveChecked => ("badge.move", "MOVE", "退避予定"),

	// Always-Visible Persistent Bottom Basket & Recovery Gauge Dock
	DockSelectedHeadFmt => ("dock.sel_head", "Cleanup Basket:  %{n} item(s)   ·   %{gain}", "お掃除バスケット:  %{n} 件   ·   %{gain}"),
	DockBtnClear => ("dock.btn_clear", "Empty Basket", "空に戻す"),
	DockIdleGuideFmt => ("dock.idle_guide", "Free now: %{free} / %{total}   ·   Check [✓] items to put them in the Basket. Nothing moves until step 3.", "現在の空き %{free} / %{total}   ·   [✓] を入れるとバスケットに入ります。③ で決めるまで、何も動きません。"),

	// Direct Context Actions when 0 items are in Basket in Explorer Mode
	InspWslCopyCmd => ("insp.wsl_cmd", "Copy WSL Cmd", "WSLコマンド"),
	InspVhdxCompactCmd => ("insp.vhdx_cmd", "Copy Cmd", "手順コピー"),
	InspEmpty => ("insp.empty", "Pick items with [✓] or Space, then check and move them in the Basket.", "左の [✓] や Space キーで選び、③ バスケットで確かめてから動かします。"),
	InspWslGuestExplain => ("insp.wsl_explain", "Inside WSL2 (.vhdx) — add to Basket [✓] to clean it through WSL (`wsl.exe`).", "WSL2 (.vhdx) 内のデータです。[✓] でバスケットに入れると `wsl.exe` 経由で整理できます。"),
	InspVhdxSlackExplain => ("insp.slack_explain", "Unused slack inside WSL2 `.vhdx` — add to Basket or click [Shrink VHDX Now] to reclaim host disk space in place!", "WSL2 内で削除済みなのに Windows 側で未回収の余白です。バスケット追加または「今すぐVHDX圧縮」でその場で回収できます！"),

	StateUnreadable => ("state.unreadable", "Unreadable", "読取不可"),
	StateLink => ("state.link", "Shortcut / Junction", "リンク（追跡なし）"),
	StateCloud => ("state.cloud", "Cloud Only (0 B)", "クラウド上のみ"),
	StateHidden => ("state.hidden", "Private", "非表示保護"),
	StateVhdxSlack => ("state.vhdx_slack", "Reclaimable VHDX Slack", "回収できるVHDX余白"),

	AgeAfterScan => ("age.after", "Just now", "記録直後"),
	AgeUnder24h => ("age.24h", "Today (Active)", "今日 (使用中)"),
	AgeDaysWarmFmt => ("age.warm_fmt", "%{d}d ago (Active)", "%{d}日前 (使用中)"),
	AgeDaysCoolFmt => ("age.cool_fmt", "%{d}d ago", "%{d}日前"),
	AgeDaysColdFmt => ("age.cold_fmt", "%{d}d ago (Idle)", "%{d}日前 (放置)"),

	// P1: Inclusive Visual Stacked Bar for Rust `target/` Cleanup
	OldBuildsSearching => ("old.searching", "…", "調査中"),
	OldBuildsReasonFmt => ("old.reason", "%{n} versions of crates that no recent build uses", "最近のビルドが使っていない、部品の古い版 %{n} 個"),
	TagOldBuilds => ("tag.old", "Old versions", "古い版だけ"),

	// Step 3 Workspace: Cleanup Basket & Liberation Studio (`③ お掃除バスケット`)
	ConfirmTitleFmt => ("cfm.title_fmt", "Basket  ·  %{n} items  ·  Ready %{size}", "バスケット %{n} 件　実行可能 %{size}"),
	GoalEdit => ("goal.edit", "Free space target", "目標空き容量"),
	GoalApply => ("goal.apply", "Apply", "設定"),
	GoalHint => ("goal.hint", "Target free space (50 GiB) or extra space (+5 GiB). Blank clears.", "空きの合計は 50 GiB、追加で空けるなら +5 GiB。空欄で解除"),
	GoalInvalid => ("goal.invalid", "Enter a positive whole number and unit within the drive size. The default is GiB.", "ドライブ容量以内の正の整数と単位を入力してください。単位の省略時は GiB です。"),
	GoalLine => ("goal.line", "Target %{goal}   ·   Shortfall   ·   now %{now}   →   after cleanup %{after}   →   after release %{later}", "目標 %{goal}   ·   不足分　現在 %{now}　→　実行直後 %{after}　→　預かり解放後 %{later}"),
	GoalMet => ("goal.met", "Target reached", "達成"),
	ReviewLeft => ("report.left", "Review items", "残りを確認"),
	RemainingItems => ("report.remaining", "%{n} items to check   ·   %{size} at scan time. Select a row for the reason.", "要確認 %{n} 件   ·   走査時の占有量 %{size}。行を選ぶと理由を確認できます。"),
	RunStopped => ("report.stop", "Skipped because the operation was stopped.", "中断したため未処理です。"),
	NoMeasurement => ("report.unknown", "Free space change unavailable", "空き容量の変化は測定できませんでした"),
	GainTiming => ("basket.timing", "Est. now +%{now}   ·   After 7 days +%{later} more", "空きの見込み　実行直後 ＋%{now}　·　7 日後にさらに ＋%{later}"),
	GuestSeparate => ("basket.guest", "   ·   WSL only %{size}", "　·　WSL 内のみ %{size}"),
	FreeTimeline => ("basket.timeline", "Free space   %{free} now   →   %{after} immediately   →   %{later} after release", "空き容量　現在 %{free}　→　実行直後 %{after}　→　預かり解放後 %{later}"),
	BasketAutoShrinkVhdx => ("bsk.auto_shrink", "Also shrink the WSL2 virtual disk (.vhdx) afterwards (stops this WSL distribution, asks for administrator approval)", "続けて仮想ディスク (.vhdx) も圧縮する（この WSL 環境を止めます・管理者の許可が必要です）"),
	ConfirmModeDirectTitle => ("cfm.direct_title", "Delete permanently", "完全に削除する"),
	ConfirmModeDirectDesc => ("cfm.direct_desc", "Free space grows at once, but this cannot be undone.", "すぐに空きが増えますが、元に戻せません。"),
	ConfirmModeTrashTitle => ("cfm.trash_title", "Hold for 7 days  (Recommended)", "7日間預かる（おすすめ）"),
	ConfirmModeTrashDesc => ("cfm.trash_desc", "Moved within the same drive in an instant. Restore any time, or release early.", "同じドライブの中で移すだけ。いつでも元の場所へ戻せます。"),
	ConfirmMcpBannerFmt => ("cfm.mcp_fmt", "Suggested by another tool: %{n} (%{bytes}) — nothing is included until you press [Adopt].", "外部ツールからの提案: %{n} 件 (%{bytes}) — 「採用」を押すまで実行対象には含まれません。"),
	McpRefusedFmt => ("mcp.refused_fmt", "Left out %{n} suggestion(s) that are not proven to be rebuildable.", "作り直せると確かめられない提案を %{n} 件外しました。"),
	McpMoreFmt => ("mcp.more_fmt", "%{n} more after these", "この後に、あと %{n} 件あります"),
	McpReasonFmt => ("mcp.reason_fmt", "Tool says: %{reason}", "ツールの説明: %{reason}"),
	D2Adopt => ("d2.adopt", "Adopt", "採用する"),
	D2Dismiss => ("d2.dismiss", "Dismiss", "見送る"),
	D2Empty => ("d2.empty", "Your Basket is empty. Choose items on the disk or from suggestions. Nothing moves until you confirm here.", "バスケットは空です。「① ディスク」や「② 減らす」で選んだ物がここに並びます。ここで決めるまで、何も動きません。"),
	D2ArchiveBarFmt => ("d2.arch_bar", "Relocation Drive (moves files intact without deleting):   %{path}", "別ドライブ退避先 （データを消さずに引っ越して元ドライブを空けます）:   %{path}"),
	D2ArchiveNone => ("d2.arch_none", "Relocation Drive:   (Not set — click [Change…] to pick another drive)", "別ドライブ退避先:   （未設定 — 「退避先を指定…」から別ドライブを選べます）"),
	D2ArchiveEdit => ("d2.arch_edit", "Change…", "退避先を指定…"),
	TagDirectDel => ("cfm.tag_direct", "DELETE", "完全に削除"),
	TagHold => ("cfm.tag_hold", "HOLD 7 DAYS", "7日間預かる"),
	TagWslTrash => ("cfm.tag_wsl_trash", "WSL TRASH", "WSL のごみ箱へ"),
	TagArchiveMove => ("cfm.tag_arch", "MOVE", "退避"),
	TagVhdxShrink => ("cfm.tag_vhdx", "VHDX SHRINK", "VHDX圧縮"),
	ItemAlreadyGone => ("cfm.already_gone", "Already removed from disk.", "すでにディスク上から削除済みです。"),
	BtnRemoveFromList => ("cfm.remove_item", "Remove", "外す"),
	D2ExportMd => ("d2.export_md", "Report (.md)", "レポート保存"),
	D2ExportScript => ("d2.export_script", "Script (.ps1/.sh)", "スクリプト保存"),
	BtnCancel => ("cfm.cancel", "‹ Keep Browsing", "‹ 探すのを続ける"),
	BtnExecuteMixedFmt => ("cfm.exec_mixed_fmt", "Carry Out This List (%{size})", "この一覧のとおり進める（%{size}）"),
	BtnExecuteNowFmt => ("cfm.exec_now_fmt", "Hold for 7 Days (%{size})", "7日間預ける（%{size}）"),
	BtnDeleteNowFmt => ("cfm.delete_now_fmt", "Delete Permanently (%{size})", "完全に削除する（%{size}・元に戻せません）"),

	// Confirm VHDX Shrink Modal & Executing Progress Modal
	VhdxModalTitleFmt => ("vhdx.modal_title", "Shrink WSL2 Virtual Disk (.vhdx) Now?   (Reclaim ~%{size})", "WSL2 仮想ディスク (.vhdx) を今すぐ圧縮して空きを回復しますか？ （見込み ＋%{size}）"),
	VhdxModalDesc => ("vhdx.modal_desc", "Runs `fstrim /`, stops this WSL distribution, and shrinks the `.vhdx` file via Optimize-VHD / diskpart (administrator approval required). Save your work inside it first. It takes a minute or two, mostly waiting for WSL to let go of the disk. While another distribution is running, nothing is stopped and shrinking has to wait.", "`fstrim /` のあと、この WSL 環境を止めて仮想ディスクを縮めます（管理者の許可が必要です）。中の作業は先に保存してください。ほかの WSL 環境が動いている間は、何も止めずにお知らせします。WSL がディスクを手放すのを待つため、1〜2 分かかります。"),
	VhdxModalExecFmt => ("vhdx.modal_exec", "Shrink VHDX (+%{size})", "今すぐVHDXを圧縮 (＋%{size})"),
	ExecModalTitle => ("exec.modal_title", "Tidying up…", "バスケットの中身を整理しています…"),
	ExecModalSub => ("exec.modal_sub", "Safely cleaning selected items & updating live drive free space. Please wait a moment.", "選択された項目を安全に整理し、ドライブの空き容量を回復しています。完了までそのままお待ちください。"),

	// Confirm Empty Recycle Bin Modal
	EmptyBinTitleFmt => ("bin.title_fmt", "Empty OS Recycle Bin?   (+%{size} Freed Immediately)", "ごみ箱を空にしますか？   （＋%{size} が今すぐ空き容量に戻ります）"),
	EmptyBinDesc => ("bin.desc", "All previously deleted files currently sitting inside the Recycle Bin on this drive will be permanently removed, freeing the space immediately.", "このドライブのごみ箱 ($Recycle.Bin) に溜まっている削除済みファイルを完全に消去し、今すぐドライブの空き容量を回復します。"),
	EmptyBinConfirmFmt => ("bin.confirm_fmt", "Empty Recycle Bin (+%{size})", "ごみ箱を空にする（＋%{size} 空ける）"),

	// Progress, Hints & Status Notices (calm, minimal)
	FooterHintMain => ("footer.main", "Nothing is deleted until you execute in Step 3 Basket.", "③ バスケットで実行するまで実際のファイルは消えません。"),
	FooterHintList => ("footer.list", "Ctrl to select more  ·  Shift for a range  ·  Space for Basket  ·  Esc to go back", "Ctrl で追加選択  ·  Shift で範囲選択  ·  Space でバスケットに出し入れ  ·  Esc で戻る"),
	FooterHintSearch => ("footer.search", "Space checks for Basket  ·  Enter opens  ·  Esc clears search", "Space でバスケット追加  ·  Enter で開く  ·  Esc で解除"),
	FooterHintMissing => ("footer.missing", "Click a row to open its surviving parent folder  ·  Esc returns", "行クリックで親フォルダーへ移動  ·  Esc で戻ります"),

	// Step 1 Right Detail Inspector (Zero-Modal!)

	// Right-Click Context Menu
	CtxAddBasket => ("ctx.add", "Add to Basket", "バスケットへ追加"),
	CtxRemoveBasket => ("ctx.remove", "Remove from Basket", "バスケットから外す"),
	CtxMoveDrive => ("ctx.move", "Move to Another Drive", "別ドライブ退避で追加"),
	CtxCompactVhdx => ("ctx.compact", "Shrink VHDX Now…", "今すぐ VHDX 圧縮…"),
	CtxEmptyBin => ("ctx.empty_bin", "Empty Recycle Bin…", "ごみ箱を空にする…"),
	CtxOpenFolder => ("ctx.open", "Open Inside", "中を開く"),
	CtxRevealOs => ("ctx.reveal", "Show in File Manager", "実場所を開く"),
	CtxCopyPath => ("ctx.copy", "Copy Full Path", "パスをコピー"),
	CtxCopyWslCmd => ("ctx.wsl_cmd", "Copy WSL Inspect Cmd", "WSL コマンドをコピー"),

	// Step 3 Execution Report Banner
	ReportDoneFmt => ("rep.done", "%{ok} item(s) done", "%{ok} 件を整理しました"),
	ReportPartlyDone => ("rep.partly", "Only partly done", "一部だけ整理しました"),
	ReportFreedFmt => ("rep.freed", "%{size} removed", "消した物 %{size}"),
	ReportHeldFmt => ("rep.held", "%{size} held", "預かり %{size}"),
	ReportArchivedFmt => ("rep.archived", "%{size} moved to another drive", "別のドライブへ %{size}"),
	ReportWslTrashFmt => ("rep.wsl_trash", "%{size} in the Trash of WSL", "WSL のごみ箱へ %{size}"),
	ReportKeptFmt => ("rep.kept", "%{fail} kept", "残した物 %{fail} 件"),
	ReportFailedFmt => ("rep.failed", "%{fail} item(s) were kept", "%{fail} 件を残しました"),
	ReportFreeDeltaFmt => ("rep.free_delta", "Free space: %{before} → %{after}", "空き容量: %{before} → %{after}"),
	ReportVhdxDeltaFmt => ("rep.vhdx_delta", "VHDX: %{before} → %{after}", "VHDX: %{before} → %{after}"),
	ReportViewHistory => ("rep.view_hist", "View History", "記録を見る"),
	ReportDismiss => ("rep.dismiss", "Dismiss", "閉じる"),

	// History & Snapshots Tab (`記録`)
	HistTitle => ("hist.title", "History & Snapshots", "記録・スナップショット"),
	HistSnapSection => ("hist.snap_sec", "Snapshots (.unsnap)", "スナップショット (.unsnap)"),
	HistSnapSave => ("hist.save", "Save Current (.unsnap)…", "現在を .unsnap 保存…"),
	HistSnapOpen => ("hist.open", "Open .unsnap / Folder…", "記録・フォルダーを開く…"),
	HistSnapDiff => ("hist.diff", "Compare with .unsnap…", "別の .unsnap と比較…"),
	HistLogSection => ("hist.log_sec", "Liberation Log (Persistent)", "解放ログ（履歴）"),
	HistEmpty => ("hist.empty", "No cleanup runs recorded yet.", "まだ解放履歴はありません。"),
	HistStatusOk => ("hist.ok", "Done", "完了"),
	HistStatusPartial => ("hist.partial", "Partial", "一部失敗"),
	HistStatusFail => ("hist.fail", "Failed", "失敗"),
	HistDetailSelect => ("hist.detail_sel", "Select a log entry to inspect details.", "左の一覧からログを選ぶと詳細を表示します。"),
	HistDetailError => ("hist.detail_err", "Error Detail", "エラー詳細"),
	HistDetailSamples => ("hist.detail_samples", "Items", "主な対象"),
	HistOpenDetailLog => ("hist.open_log", "Open Full Log ↗", "全件ログを開く ↗"),

	// Settings Tab (`設定`)
	SetTitle => ("set.title", "Settings", "設定"),
	SetSubtitle => ("set.sub", "Preferences are saved automatically.", "変更内容は自動で保存されます。"),
	SetThemeHeading => ("set.theme", "Appearance Theme", "外観テーマ"),
	SetThemeSystem => ("set.theme_system", "System (Auto)", "自動 (OS連動)"),
	SetThemeAmber => ("set.theme_amber", "Annular Eclipse", "金環蝕"),
	SetThemeViolet => ("set.theme_violet", "Lunar Eclipse", "月蝕"),
	SetThemeLight => ("set.theme_light", "Midnight Sun", "白夜"),
	TierFlat => ("tier.flat","Flat colors","平面・装飾なし"),
	TierDial => ("tier.dial","Gold rim and ticks","金環と目盛り"),
	TierGlass => ("tier.glass","Metal and glass","金属環とガラス"),
	SetTierHeading => ("set.tier", "Visual effects", "視覚効果"),
	SetTierSimple => ("set.tier_simple", "Simple", "シンプル"),
	SetTierMiddle => ("set.tier_middle", "Standard", "標準"),
	SetTierRich => ("set.tier_rich", "Rich", "リッチ"),
	SetLangHeading => ("set.lang", "Display Language", "表示言語"),
	SetLangCycleHint => ("set.lang_hint", "Click to cycle Auto / Japanese / English", "クリックで 自動 / 日本語 / English を切り替え"),
	SetArchiveHeading => ("set.archive", "Default Move Destination (Another Drive)", "別ドライブ退避先の既定フォルダー"),
	SetDeleteDefaultHeading => ("set.del_default", "Default Removal Method", "片付け方の既定"),
	SetDotDirHeading => ("set.dotdir_h", "Auto-Suggestion Scope", "自動おすすめの範囲"),
	SetDotDirLabel => ("set.dotdir_lbl", "Exclude dot-folders (.local / .target / .cargo, etc.) from auto-suggestions (recommended)", "ドットフォルダ（.local / .target / .cargo 等）を自動おすすめから除外する（推奨）"),
	SetWslHeading => ("set.wsl", "WSL2 Virtual Disk (.vhdx)", "WSL2 仮想ディスク (.vhdx)"),
	SetWslAutoLabel => ("set.wsl_auto", "Shrink .vhdx after deleting WSL2 files (stops that distribution, asks for administrator approval)", "WSL2 内のファイル削除後に .vhdx を圧縮する（その WSL 環境を止めます・管理者の許可が必要です）"),
	SetUnpmHeading => ("set.unpm", "Software Updates", "ソフトウェア更新"),
	SetUnpmLaunch => ("set.unpm_btn", "Open UNPackageManager", "UNPackageManager を開く"),
	SetUnpmAbsent => ("set.unpm_none", "Standalone build (no bundled updater).", "単体ビルド（同梱アップデーターなし）"),
	VanishedExplain1 => ("vanished.exp1", "Folders and files that existed only in the earlier snapshot.", "前回の記録にのみ存在していたフォルダーとファイルです。"),
	VanishedExplain2 => ("vanished.exp2", "Click any row to jump to its surviving parent folder.", "行をクリックすると現在残っている親フォルダーへ移動します。"),

	JobCancelling => ("job.cancelling", "Stopping…", "中止しています…"),
	ScanWaitingApproval => ("scan.approval", "Waiting for administrator approval (declining only makes the scan slower)", "管理者の許可を待っています（断っても走査できます）"),
	ScanFileTableFmt => ("scan.file_table_fmt", "Reading the drive's file table · %{n} items", "ドライブの管理表を読んでいます · %{n} 項目"),
	SetFastHeading => ("set.fast_heading", "Scanning whole drives", "ドライブ全体の走査"),
	SetFastLabel => ("set.fast_label", "Read NTFS drives quickly (asks for administrator approval; reads only, changes nothing)", "NTFS ドライブを速く読む（管理者の許可が必要です・読むだけで何も変えません）"),
	RefreshBusyWait => ("refresh.busy", "Available once the new scan finishes. You can stop it at the bottom of the window.", "新しい走査が終わると実行できます（画面の下で中止もできます）。"),
	RefreshScanning => ("refresh.scanning", "Another scan is running. Stop it at the bottom of the window first.", "いまの走査が終わるか、画面の下で中止してから始めてください。"),
	RefreshHurry => ("refresh.hurry", "Approve to Finish Fast", "許可して速く終える"),
	RefreshNotHurried => ("refresh.not_hurried", "Without the approval, the scan goes on as before.", "速い読み方を使えないため、これまでの方法で走査を続けます。"),
	RefreshStop => ("refresh.stop", "Stop", "中止"),
	RefreshShow => ("refresh.show", "Show new result", "新しい結果を表示"),
	RefreshProgressFmt => ("refresh.progress_fmt", "Scanning %{root} · %{n} items", "%{root} を走査中 · %{n} 項目"),
	RefreshFinishing => ("refresh.finishing", "Putting the new result together…", "新しい結果をまとめています…"),
	RefreshReady => ("refresh.ready", "A new scan result is ready", "新しい走査の結果があります"),
	RefreshDroppedFmt => ("refresh.dropped_fmt", "%{n} item(s) no longer there were taken out of the Basket.", "無くなっていた %{n} 件をバスケットから外しました。"),
	ClosingAfterItem => ("job.closing", "The window closes once the current item is done. The rest stays untouched.", "いまの1件が終わったら閉じます。残りには触りません。"),
	RunInterrupted => ("job.interrupted", "The app ended during this cleanup", "片付けの途中でアプリが終わりました"),
	NoticeInterruptedRun => ("notice.interrupted", "The last cleanup was cut off. See History for how far it came.", "前回の片付けは途中で切れました。どこまで進んだかは「記録」で見られます。"),
	NoticeLogNotSaved => ("notice.log_lost", "This run could not be fully written to History.", "この実行の記録を、最後まで保存できませんでした。"),
	NoticeNothingToAdd => ("notice.nothing_to_add", "Nothing new to add. Your own choices stay as they are.", "新しく入れる物はありませんでした。選んである物は、そのままです。"),
	JobBusyWait => ("job.busy_wait", "Please wait for the current task to finish or click Stop.", "処理が完了するまでお待ちください（または中止を押してください）。"),
	JobCancelledKeep => ("job.cancelled_keep", "Stopped — keeping previous view.", "中止しました（前の表示を維持します）。"),
	JobPhaseScanFmt => ("job.scan_fmt", "Scanning  %{dirs} folders  ·  %{entries} items  ·  %{bytes}  (Queue %{pending}, Locked %{denied})", "走査中  %{dirs} フォルダー  ·  %{entries} 項目  ·  %{bytes}  （待機 %{pending} ・ 保護 %{denied}）"),
	JobPhaseRollup => ("job.rollup", "Computing sizes & detecting cleanup items…", "サイズ集計と整理候補の自動検出を実行中…"),
	JobPhaseAssembleFmt => ("job.assemble_fmt", "Building folder tree   %{done} / %{total}", "階層ツリーを構築中   %{done} / %{total}"),
	JobPhaseVhdx => ("job.vhdx", "Inspecting WSL2 .vhdx (ext4) & measuring reclaimable slack…", "WSL2 仮想ディスク (.vhdx / ext4) と未回収余白を解析中…"),
	JobPhaseLoadUnpack => ("job.load_unpack", "Opening & verifying .unsnap snapshot…", "記録ファイルを展開・検証中…"),
	JobPhaseLoadFmt => ("job.load_fmt", "Loading snapshot   %{done} / %{total}", "記録を読込中   %{done} / %{total}"),
	JobPhaseCompareFmt => ("job.cmp_fmt", "Comparing snapshots   %{done} / %{total}", "前回との差分を計算中   %{done} / %{total}"),
	JobPhaseSearchFmt => ("job.search_fmt", "Searching all names   %{done} / %{total}", "高速検索中   %{done} / %{total}"),
	JobPhaseSortFmt => ("job.sort_fmt", "Sorting   %{total} items", "並べ替え中   %{total} 件"),
	JobPhaseSaveFmt => ("job.save_fmt", "Saving compact .unsnap   %{total} nodes", "コンパクト記録 (.unsnap) を保存中   %{total} 項目"),
	JobPhaseExecFmt => ("job.exec_fmt", "Cleaning & freeing disk space   %{done} / %{total}", "削除・移動を実行して空き容量を回復中   %{done} / %{total}"),
	JobPhaseIndexFmt => ("job.idx_fmt", "Preparing cleanup categories & size map   %{done} / %{total}", "整理カテゴリーとマップを準備中   %{done} / %{total}"),

	NoticeScanDoneFmt => ("notice.scan_done", "Scanned %{nodes} items in %{secs}s (%{denied} unreadable).", "%{nodes} 項目を %{secs} 秒で走査しました（読めない場所 %{denied} 件）。"),
	NoticeRecordOpenedFmt => ("notice.record_opened", "Opened a record taken %{age} ago (%{nodes} items). Scan again before removing anything.", "%{age}前の記録を開きました（%{nodes} 項目）。片付ける前に、もう一度走査してください。"),
	AgeMinutesFmt => ("age.minutes", "%{n} min", "%{n} 分"),
	AgeHoursFmt => ("age.hours", "%{n} h", "%{n} 時間"),
	AgeDaysFmt => ("age.days", "%{n} d", "%{n} 日"),
	HdrCustody => ("hdr.custody", "In Custody", "預かり中"),
	CustodyTitleFmt => ("cus.title", "Holding %{n} item(s)  ·  %{size}", "%{n} 件を預かっています  ·  %{size}"),
	CustodyHow => ("cus.how", "Restore any time. After 7 days, items become free space the next time U.N. Storage opens. Items that changed or could not go back are kept.", "いつでも元の場所へ戻せます。7日たった物は、次に U.N. Storage を開いた時に空きになります。中身が変わった物と、戻せなかった物は残します。"),
	CustodyEmpty => ("cus.empty", "Nothing is being held", "預かっている物はありません"),
	CustodyRestore => ("cus.restore", "Restore", "元へ戻す"),
	CustodyReleaseOne => ("cus.release", "Free Now…", "いま空ける…"),
	CustodyReleaseAll => ("cus.release_all", "Free All Now…", "すべて空ける…"),
	CustodyReveal => ("cus.reveal", "Open", "開く"),
	CustodyDaysFmt => ("cus.days", "%{n} day(s) left", "あと %{n} 日"),
	CustodyKept => ("cus.kept", "Kept", "消さずに保管"),
	CustodyDueSoon => ("cus.due", "At next start", "次の起動で"),
	CustodyReleasing => ("cus.releasing", "Freeing held items…", "預かった物を空けています…"),
	CustodyConfirmTitle => ("cus.cfm_title", "Delete permanently?", "完全に削除しますか？"),
	CustodyConfirmDesc => ("cus.cfm_desc", "This cannot be undone.", "元には戻せません。"),
	CustodyAllItemsFmt => ("cus.cfm_all", "All %{n} held item(s)", "預かっている %{n} 件すべて"),
	CustodyConfirmBtnFmt => ("cus.cfm_btn", "Delete (%{size})", "完全に削除する（%{size}）"),
	CustodyKeepHolding => ("cus.keep", "Keep Holding", "預けたままにする"),
	HistHeldFmt => ("hist.held", "held %{size}", "預かり %{size}"),
	NoticeCustodyDueFmt => ("notice.cus_due", "7 days are over: %{n} held item(s) released (+%{size}).", "7日たった %{n} 件を空けました（＋%{size}）。"),
	NoticeHeldRestoredFmt => ("notice.cus_back", "Restored: %{path}", "元の場所へ戻しました: %{path}"),
	NoticeHeldReleasedFmt => ("notice.cus_free", "Freed %{size}.", "%{size} 空けました。"),
	NoticeHeldPartFmt => ("notice.cus_part", "Freed %{size}. %{left} file(s) in use stay in custody.", "%{size} 空けました。使用中の %{left} 件は預かったままです。"),
	NoticeHeldRefusedFmt => ("notice.cus_refused", "%{n} item(s) not deleted: %{why}", "消さなかった物 %{n} 件: %{why}"),
	HorizonDay => ("horizon.day", "At this pace, the drive is full today or tomorrow.", "この調子だと、今日か明日のうちにいっぱいになります。"),
	HorizonDays => ("horizon.days", "At this pace, the drive is full in a few days.", "この調子だと、数日でいっぱいになります。"),
	HorizonWeek => ("horizon.week", "At this pace, the drive is full in about a week.", "この調子だと、1 週間ほどでいっぱいになります。"),
	HorizonMonth => ("horizon.month", "At this pace, the drive is full in about a month.", "この調子だと、1 か月ほどでいっぱいになります。"),
	HorizonNamedFmt => ("horizon.named", " %{name} grew by %{size} in %{age}.", "%{age}で %{name} が %{size} 増えました。"),
	HorizonCause => ("horizon.cause", " See What Grew for the cause.", "原因は「増えた所」で分かります。"),
	ReliefTitleFmt => ("relief.title", "%{drive} has only %{free} left", "%{drive} の空きは、残り %{free} です"),
	ReliefFirstFmt => ("relief.first", "%{size} can be freed at little cost", "すぐ作り直せる物が %{size} あります"),
	ReliefFirstSubFmt => ("relief.first_sub", "%{n} place(s). The next build or start is slower, once.", "%{n} か所。次のビルドや起動が、1 回だけ遅くなります。"),
	ReliefIdleFmt => ("relief.idle", "%{size} of old output can be freed", "7 日以上使っていない生成物が %{size} あります"),
	ReliefIdleSubFmt => ("relief.idle_sub", "%{n} place(s). Built or downloaded again when needed.", "%{n} か所。次に使う時は、作り直しか再ダウンロードが要ります。"),
	ReliefBtnFmt => ("relief.btn", "Free %{size} Now…", "%{size} を今すぐ空ける…"),
	ReliefWait => ("relief.wait", "Checking the drive again. You can free it as soon as that is done.", "いま調べ直しています。終わると、すぐに空けられます。"),
	ReliefNone => ("relief.none", "Nothing more can be freed at little cost", "手軽に空けられる物は、もうありません"),
	ReliefNoneSub => ("relief.none_sub", "Check the largest files. Holding them for 7 days will not free space right away.", "大きいファイルを確認しましょう。7 日間の預かりでは、すぐに空きは増えません。"),
	ReliefConfirmFmt => ("relief.cfm", "Permanently delete these %{n} place(s)?", "次の %{n} か所を、完全に削除しますか？"),
	ReliefConfirmDesc => ("relief.cfm_desc", "This cannot be undone. Anything being built or changed since the scan stays.", "元には戻せません。ビルド中の物と、走査の後に変わった物は残します。"),
	ReliefScrollFmt => ("relief.scroll", "%{from}–%{to} of %{n} · scroll to see the rest", "%{n} か所のうち %{from}〜%{to} · ホイールで続きを見る"),
	ListFolders => ("list.folders", "Folders", "フォルダー"),
	ListFiles => ("list.files", "Largest Files", "大きいファイル"),
	ListGone => ("list.gone", "What Went Away", "消えた物"),
	ListTotalsFmt => ("list.totals", "%{root}   %{used} listed  ·  %{free} free", "%{root}   一覧の合計 %{used}  ·  空き %{free}"),
	SortingRows => ("list.sorting", "Sorting results", "検索結果を並べ替えています"),
	GroupFound => ("types.results", "%{n} files", "ファイル %{n} 件"),
	GroupFooter => ("types.footer", "Select a row for details  ·  Ctrl+F to search  ·  Esc to go back", "行を選んで内訳を表示  ·  Ctrl+F で検索  ·  Esc で戻る"),
	GoalAlreadyMet => ("goal.already", "Free space target of %{goal} reached", "目標の空き容量 %{goal} を達成しました"),
	Types => ("list.types", "File types", "種類別の容量"),
	KindGroup => ("types.kind", "Category", "種類"),
	ExtGroup => ("types.ext", "Extension", "拡張子"),
	TypeCount => ("types.count", "Files", "ファイル数"),
	TypeChange => ("types.change", "Change", "前回比"),
	NoExt => ("types.none", "No extension", "拡張子なし"),
	KindImage => ("types.images", "Images", "画像"),
	KindAudio => ("types.audio", "Audio", "音声"),
	KindDocs => ("types.docs", "Documents", "文書"),
	KindBuild => ("types.build", "Programs & libraries", "プログラム・ライブラリ"),
	KindDisk => ("types.disk", "Disk images", "ディスクイメージ"),
	KindOther => ("types.other", "Other", "その他"),
	SearchHere => ("list.find_here", "Search here", "この中を検索"),
	TypesTotal => ("types.total", "%{n} groups   ·   %{size} allocated", "%{n} 分類   ·   占有量 %{size}"),
	TypesHint => ("types.hint", "Includes all visible files in this folder and its subfolders. Choose a row to see files, then search or add them to the Basket.", "下の階層も含め、表示できるファイルをすべて集計しています。行を選ぶと内訳を検索したり、バスケットに入れたりできます。"),
	ScopeFiles => ("list.scope", "Largest files here", "この中の大きいファイル"),
	ScopeBack => ("list.scope_back", "To folder", "フォルダーへ"),
	ScopeEntireScan => ("list.scope_all", "Entire scan", "走査範囲全体へ"),
	ScopeFilesFmt => ("list.scope_n", "Top %{n} files in", "大きいファイル 上位 %{n} 件"),
	ListFilesFmt => ("list.files_n", "The %{n} largest files, wherever they are", "フォルダーをまたいで、大きいファイル %{n} 件"),
	ListFoundFmt => ("list.found", "%{n} found for \"%{q}\"", "「%{q}」で %{n} 件見つかりました"),
	ListGrewFmt => ("list.grew", "Change in %{age}", "%{age}の増減"),
	ListTidyKey => ("list.tidy", "Can be tidied up", "片付けられる量"),
	ListPutInBtn => ("list.put_in", "Put in Basket", "バスケットに入れる"),
	ListPutPartsBtn => ("list.put_parts", "Put What Can Go in Basket", "片付けられる物を入れる"),
	CtxAddWhole => ("ctx.add_whole", "Add the Whole Folder", "フォルダーごとバスケットへ"),
	NoticeMovesElsewhere => ("notice.moves_elsewhere", "Part of it is set to move to another drive, so the range was not changed. Take it out of the Basket first.", "別のドライブへ移す物が入っているので、範囲は変えていません。先にバスケットから出してください。"),
	ListTakeOutBtn => ("list.take_out", "Take out of Basket", "バスケットから出す"),
	ListMoreBtn => ("list.more", "More…", "ほかの操作"),
	ListShrinkBtn => ("list.shrink", "See How to Shrink It", "縮め方を見る"),
	ListVhdxStory => ("list.vhdx", "A WSL disk. It can be shrunk without deleting anything in it.", "WSL のディスクです。中身を消さずに、空いた分だけ縮められます。"),
	ListPickHint => ("list.pick", "Select a row to see what can be done with it.", "行を選ぶと、できることがここに出ます。"),
	CtxOnDisc => ("ctx.disc", "Show on the Disc", "円盤で中を見る"),
	DiscTitleFmt => ("disc.title", "%{name} takes up the most space", "%{name} が、いちばん場所を使っています"),
	DiscInsideFmt => ("disc.inside", "%{name} is the largest part of %{root}", "%{root} の中では、%{name} がいちばん大きい"),
	DiscNothing => ("disc.nothing", "Nothing here takes up space", "ここに場所を使う物はありません"),
	DiscSubDriveFmt => ("disc.sub_drive", "%{n} items checked. The gold part of the disc is free space.", "%{n} 項目を調べました。円盤の金色が、いまの空きです。"),
	DiscSubFolderFmt => ("disc.sub_folder", "%{n} items checked.", "%{n} 項目を調べました。"),
	DiscFree => ("disc.free", "Free", "空き"),
	DiscRestFmt => ("disc.rest", "%{n} smaller items", "ほか %{n} 件"),
	DiscUnseen => ("disc.unseen", "Not in the list", "一覧に出ない分"),
	DiscKeyUsed => ("disc.key_used", "Used", "使っている量"),
	DiscKeyTidy => ("disc.key_tidy", "Can be tidied up", "うち、片付けられる物"),
	DiscTidyFmt => ("disc.tidy", "%{size} of it can be tidied up (%{pct}).", "このうち %{size}（%{pct}）は、片付けられます。"),
	TempInUse => ("temp.in_use", "Used in the last 7 days, so it stays.", "7日以内に使われているため、片付けません。"),
	TempInUseShort => ("temp.in_use_short", "Used lately", "最近使用"),
	DiscNoTidy => ("disc.no_tidy", "No automatic suggestions.", "自動でおすすめする物はありません。"),
	DiscSystem => ("disc.system", "Needed by Windows or installed apps.", "Windows やアプリが使っている場所です。"),
	DiscReviewBtn => ("disc.review", "Review What Can Go", "片付けられる物を見る"),
	DiscOpenBtn => ("disc.open", "Look Inside", "中を見る"),
	DiscListBtn => ("disc.list", "As a List", "一覧で見る"),
	FooterHintDisc => ("footer.disc", "Click to select  ·  Space for Basket  ·  Right-click for more  ·  Enter to open  ·  Esc to go back", "クリックで選ぶ  ·  Space でバスケット  ·  右クリックでほかの操作  ·  Enter で中を見る  ·  Esc で戻る"),
	GrowthNow => ("grow.now", "Now", "いま"),
	GrowthTab => ("grow.tab", "What Grew", "増えた所"),
	GrowthLoading => ("grow.loading", "Comparing with an earlier scan…", "前の記録と比べています…"),
	GrowthTitleFmt => ("grow.title", "%{name} grew the most", "%{name} が、いちばん増えました"),
	GrowthNone => ("grow.none", "Nothing grew noticeably", "目立って増えた所はありません"),
	GrowthSubMoreFmt => ("grow.sub_more", "Compared with %{age} ago: %{net} more in total.", "%{age}前と比べて、全体では %{net} 増えました。"),
	GrowthSubLessFmt => ("grow.sub_less", "Compared with %{age} ago: %{net} less in total.", "%{age}前と比べて、全体では %{net} 減りました。"),
	GrowthNoRecord => ("grow.no_record", "There is no earlier scan to compare with yet", "比べる記録が、まだありません"),
	GrowthNoRecordSub => ("grow.no_record_sub", "This scan was kept. Scan again later to see what grew.", "今回の記録を残しました。次に走査すると、増えた所が分かります。"),
	GrowthOffSub => ("grow.off_sub", "Turn on automatic records under History to see what grew.", "「記録」で自動の記録を入にすると、増えた所が分かるようになります。"),
	GrowthWasFmt => ("grow.was", "It was %{before} and is %{now} now.", "前は %{before}、いまは %{now} です。"),
	GrowthNewFmt => ("grow.new", "It did not exist before. It takes %{now} now.", "前は無かった物です。いまは %{now} あります。"),
	GrowthCompareWith => ("grow.with", "Compare with", "比べる相手"),
	GrowthAgoFmt => ("grow.ago", "%{age} ago", "%{age}前"),
	GrowthKeepFmt => ("grow.keep", "Keep every scan (%{size})", "走査のたびに残す（%{size}）"),
	NoticeNoCargoOutput => ("notice.no_cargo", "Nothing here could be confirmed as Cargo output, so nothing was selected.", "cargo の生成物と確かめられる物が無いため、選んでいません。"),
	NoticeRowsDoneFmt => ("notice.rows_done", "Found %{rows} items in %{secs}s", "%{rows} 件見つかりました（%{secs} 秒）"),
	NoticeCopiedPath => ("notice.copied", "Copied full path to clipboard.", "フルパスをクリップボードにコピーしました。"),
	NoticeCopiedWslCmdFmt => ("notice.copied_wsl", "Copied WSL command to clipboard:  %{cmd}", "WSL 確認コマンドをコピーしました（ターミナルに貼り付けて実行できます）:  %{cmd}"),
	PartlyLeftFmt => ("report.partly_left", "%{n} entries stayed: in use or changed. Scan again to see what is left.", "%{n} 件が残りました（使用中か、変わった物）。走査し直すと、残りの量が出ます。"),
	NoticeCopiedVhdxCmd => ("notice.copied_vhdx", "Copied the command that shrinks this virtual disk. Run it in an elevated PowerShell.", "WSL2 仮想ディスクの余白圧縮コマンドをクリップボードにコピーしました。"),
	NoticeCopiedHiberfilCmd => ("notice.copied_hiber", "Copied `powercfg /h off` to clipboard. Run it in an Administrator terminal to disable Hibernate and free space immediately.", "`powercfg /h off` をコピーしました。管理者ターミナルで実行すると休止状態が無効化され即座に空きが増えます。"),
	NoticeOpenedWinStorage => ("notice.win_storage", "Opened Windows Storage Settings (`ms-settings:storagesense`).", "Windows 標準の「ストレージ（一時ファイル削除）」設定を開きました。"),
	NoticeNeedAbsPath => ("notice.abs_path", "Please enter an absolute path (starting with C:\\ or /).", "絶対パス（C:\\ や / から始まるパス）を入力してください。"),
	NoticeNeedOpenFirst => ("notice.open_first", "Select a drive or open a .unsnap snapshot first.", "先に走査するドライブを選ぶか、記録ファイル (.unsnap) を開いてください。"),
	NoticeSavedFmt => ("notice.saved", "Saved %{size}  ->  %{path}", "保存しました（%{size}） ->  %{path}"),
	NoticeCheckedFmt => ("notice.checked", "Added to the Basket (%{size}). Check it in [3. Basket].", "お掃除バスケットに入れました（合計 %{size}）。「③ バスケット」で確かめてください。"),
	NoticeCheckedArchFmt => ("notice.checked_arch", "Added to Basket as relocation -> %{dest} (+%{size} freed on source drive).", "別ドライブ退避（-> %{dest}）としてバスケットに追加しました（データを消さずに ＋%{size} 空きます）。"),
	NoticeArchiveSetFmt => ("notice.arch_set", "Move destination updated to %{path}", "別ドライブ退避先を %{path} に設定しました。"),
	NoticeUnchecked => ("notice.unchecked", "Removed from Cleanup Basket.", "お掃除バスケットから外しました。"),
	NoticeRecycleEmptiedFmt => ("notice.bin_emptied", "Recycle Bin emptied! Drive free space is now %{free}.", "ごみ箱を空にしました！ 現在のドライブ空き容量は %{free} です。"),
	NoticeVhdxCompactedFmt => ("notice.vhdx_done", "VHDX compacted! Reclaimed +%{gained} (%{before} -> %{after}). Free space is now %{free}.", "VHDX 仮想ディスクの圧縮が完了しました！ ＋%{gained} 縮小（%{before} → %{after}）・現在の空き容量: %{free}"),
}

fn preference_file_path() -> io::Result<PathBuf> {
	#[cfg(windows)]
	let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
	#[cfg(not(windows))]
	let base = env::var_os("XDG_CONFIG_HOME")
		.map(PathBuf::from)
		.or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
	let root = base.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "config directory unavailable"))?;
	Ok(root.join("UNStorage").join("language.txt"))
}

fn external_language_dir() -> Option<PathBuf> {
	let pref = preference_file_path().ok()?;
	Some(pref.parent()?.join("languages"))
}

struct CatalogStore {
	cat: Catalog<Msg>,
	os_locale: String,
	pref: Mutex<String>,
	had_read_error: bool,
	rejected_files: Vec<String>,
}

static STORE: LazyLock<CatalogStore> = LazyLock::new(|| {
	let mut cat = Catalog::new("en-US", ITEMS.iter().map(|&(k, path, en, _)| (k, path, en))).expect("valid built-in en-US catalog");
	cat.merge("ja-JP", ITEMS.iter().map(|&(_, path, _, ja)| (path, ja)))
		.expect("valid built-in ja-JP catalog");

	let mut had_read_error = false;
	let mut rejected_files = Vec::new();
	if let Some(dir) = external_language_dir()
		&& dir.is_dir()
	{
		match cat.load_dir(&dir) {
			Ok(rep) => {
				for (p, reason) in rep.rejected {
					let fname = p
						.file_name()
						.map_or_else(|| p.display().to_string(), |s| s.to_string_lossy().into_owned());
					rejected_files.push(format!("{fname} ({reason})"));
				}
			}
			Err(_) => had_read_error = true,
		}
	}

	let initial_pref = preference_file_path().ok().and_then(|p| fs::read_to_string(p).ok()).map_or_else(
		|| "system".to_owned(),
		|s| {
			let t = s.trim();
			if t.is_empty() { "system".to_owned() } else { t.to_owned() }
		},
	);

	CatalogStore {
		cat,
		os_locale: detect_os_locale(),
		pref: Mutex::new(initial_pref),
		had_read_error,
		rejected_files,
	}
});

static TEST_OVERRIDE: AtomicUsize = AtomicUsize::new(0);
static JA_FONT_AVAILABLE: AtomicBool = AtomicBool::new(true);

pub fn set_japanese_font_available(avail: bool) {
	JA_FONT_AVAILABLE.store(avail, Relaxed);
	tell_the_rest();
}

/// Reasons and findings come from the other crates, which know only this much about languages.
fn tell_the_rest() {
	use_japanese(is_ja());
}

pub fn init() {
	let _ = &*STORE;
	if !system_has_cjk_font() {
		JA_FONT_AVAILABLE.store(false, Relaxed);
	}
	tell_the_rest();
}

fn system_has_cjk_font() -> bool {
	let candidates: &[&str] = if cfg!(windows) {
		&[
			r"C:\Windows\Fonts\YuGothM.ttc",
			r"C:\Windows\Fonts\YuGothR.ttc",
			r"C:\Windows\Fonts\meiryo.ttc",
			r"C:\Windows\Fonts\msgothic.ttc",
		]
	} else {
		&[
			"/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
			"/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
			"/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
			"/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
			"/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf",
		]
	};
	if candidates.iter().any(|p| Path::new(p).is_file()) {
		return true;
	}
	if !cfg!(windows)
		&& let Ok(entries) = fs::read_dir("/usr/share/fonts")
	{
		for e in entries.flatten() {
			let name = e.file_name().to_string_lossy().to_ascii_lowercase();
			if name.contains("cjk") || name.contains("noto") || name.contains("ipa") {
				return true;
			}
		}
	}
	false
}

fn active_locale() -> &'static str {
	match TEST_OVERRIDE.load(Relaxed) {
		1 => return "ja-JP",
		2 => return "en-US",
		_ => {}
	}
	let store = &*STORE;
	let pref = store.pref.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
	let ja_ok = JA_FONT_AVAILABLE.load(Relaxed);
	store
		.cat
		.resolve(&pref, &store.os_locale, |loc| !locale_tag_is_ja(loc) || ja_ok)
		.unwrap_or("en-US")
}

#[must_use]
pub fn is_ja() -> bool {
	locale_tag_is_ja(active_locale())
}

#[must_use]
pub fn msg(key: Msg) -> &'static str {
	let loc = active_locale();
	STORE.cat.text(loc, key).unwrap_or("")
}

#[must_use]
pub fn fmt(key: Msg, vars: &[(&str, &str)]) -> String {
	let loc = active_locale();
	if let Ok(formatted) = STORE.cat.format(loc, key, vars) {
		return formatted;
	}
	let mut out = msg(key).to_owned();
	for &(k, v) in vars {
		let pat = format!("%{{{k}}}");
		out = out.replace(&pat, v);
	}
	out
}

pub fn cycle() {
	let store = &*STORE;
	let ja_ok = JA_FONT_AVAILABLE.load(Relaxed);
	let locales: Vec<&str> = store.cat.locales().filter(|loc| !locale_tag_is_ja(loc) || ja_ok).collect();
	let mut guard = store.pref.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	let cur = guard.trim();
	let next = if cur.is_empty() || cur.eq_ignore_ascii_case("system") {
		locales.first().copied().unwrap_or("system").to_owned()
	} else if let Some(idx) = locales.iter().position(|l| l.eq_ignore_ascii_case(cur)) {
		if idx + 1 < locales.len() {
			locales[idx + 1].to_owned()
		} else {
			"system".to_owned()
		}
	} else {
		"system".to_owned()
	};
	(*guard).clone_from(&next);
	drop(guard);
	tell_the_rest();

	if let Ok(path) = preference_file_path() {
		if let Some(parent) = path.parent() {
			let _ = fs::create_dir_all(parent);
		}
		let _ = fs::write(path, next);
	}
}

#[must_use]
pub fn button_label() -> String {
	match TEST_OVERRIDE.load(Relaxed) {
		1 => return "日本語 ›".into(),
		2 => return "English ›".into(),
		_ => {}
	}
	let store = &*STORE;
	let cur = store.pref.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
	if cur.is_empty() || cur.eq_ignore_ascii_case("system") {
		if is_ja() {
			"言語: 自動 ›".into()
		} else {
			"Lang: Auto ›".into()
		}
	} else if locale_tag_is_ja(&cur) {
		"日本語 ›".into()
	} else if cur.to_ascii_lowercase().starts_with("en") {
		"English ›".into()
	} else {
		format!("{cur} ›")
	}
}

#[must_use]
pub fn diagnostic_note() -> Option<String> {
	let store = &*STORE;
	let mut notes = Vec::new();
	if store.had_read_error {
		notes.push(msg(Msg::LanguageReadErr).to_owned());
	}
	if !store.rejected_files.is_empty() {
		notes.push(format!("{} {}", msg(Msg::LanguageRejectErr), store.rejected_files.join(", ")));
	}
	if notes.is_empty() { None } else { Some(notes.join("  ")) }
}

#[cfg(test)]
pub fn set_pref_for_test(mode: usize) {
	TEST_OVERRIDE.store(mode, Relaxed);
	tell_the_rest();
}
