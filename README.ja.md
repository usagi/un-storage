# U.N. Storage

[English](README.md) | **日本語** · [取扱説明書 (JA)](docs/manual.ja.md) · [User Manual (EN)](docs/manual.en.md)

何がディスクを埋めているかを見て、前回から増えた物を知り、7 日間は取り消せる形で片付ける。Windows と GNU/Linux のデスクトップアプリ兼コマンドラインツールです。Rust と [UNUIT](https://github.com/usagi/un-uit) で作っています。

**対応**: Windows 10 / 11 と GNU/Linux（どちらも 64 ビット）。 **利用条件**: 無料。個人でも仕事でも使えます（MIT License）。

![円盤の画面。金色が空き、輪が使っている物、緑の縁が片付けられる物](assets/screenshots/disk-annular.png)

**Ctrl+K** で操作を検索し、複数の場所を固定して比べられます。Windows の **Ctrl+F5** は NTFS 変更履歴を使った手動更新です。履歴が使えない場合は対象全体を再走査します。

## はじめかた

- **Windows 10 / 11（x86_64）**: [Releases](https://github.com/usagi/un-storage/releases) から Windows 用の ZIP を取得し、展開して `unstorage.exe` を起動します。ほかに入れる物はありません。更新は同梱の UNPackageManager が受け持ちます。
- **GNU/Linux（x86_64）**: 同じ Releases から Linux 用の tar.gz を取得し、展開して `./unstorage` を起動します。Ubuntu 24.04 以降と同じ世代の環境（glibc 2.39 以降）が必要です。画面を使うには `libX11` と `libxkbcommon-x11` も要ります。どちらも、多くのデスクトップには最初から入っています。
- **ソースから（Windows / GNU/Linux）**:

```sh
cargo run --release -p unstorage-cli
```

## できること

### デスクトップやダウンロードを片付ける

昨日の資料が見つからないときは「ファイル整理」から「最近更新した順」や「書類」へ。種類が混ざっていたり同じサイズのファイルがあったりすると、一覧に理由と次の操作が出ます。「重複を探す」では、名前が違っても内容が同じ写真を横に並べ、保存場所を見比べられます。「時期でまとめる」なら、旅行の写真と宿の領収書を同じ日付フォルダーに入れられます。「仕分け」と同様に、行き先を確認してから移す物を選べます。再起動後も、移動元と移動先を含む範囲を走査して元の場所で「元へ戻す」が使えます。

「写真・動画」では日付ごとに眺めたり、似た写真を探して 2〜4 枚を同じ倍率で比較したりできます。動画のコマ表示には任意でローカルの FFmpeg を使います。「仕分け」ではダウンロード整理、作業名でのグループ化、保存した条件の一括適用を選べます。「整理前と整理後」で移動先を確認してから実行します。[写真・動画と日常の整理](docs/manual.ja.md#写真動画と日常の整理)

「環境別」では、見つかった開発環境やアプリの占有量を確認できます。共有ストアだけに絞る、180 日以上更新がない場所を見る、プロジェクトを一括選択から外す、といった操作ができます。表示された量すべてが削除可能とは限りません。

### ドライブ全体を 1 枚の円盤で見る

金色が空き、2 重の輪が使っている物、緑の縁が片付けられる物です。押すと選べ、ダブルクリックで中に入れます。

### 増えた所を名指しする

走査するたびに、名前と大きさの小さな記録を残します。次の走査では、大きなフォルダーではなく、増えた原因の場所を示します。

![3 日前から増えた所](assets/screenshots/growth-annular.png)

### 作り直せる物だけを勧める

- ビルドの生成物、パッケージのフォルダー、アプリのキャッシュを、見分けた理由と一緒に示します。ビルドの道具が作ったと確かめられない物は、`target/` の中にあっても残します。
- Rust の `target/` は、最近のビルドが使っていない古い版だけを片付けられます。次のビルドは速いままです。ビルド済みの実行ファイルだけを残すこともできます。
- 中にリポジトリがあるフォルダーと、走査の後に変わった物は、丸ごと残します。ビルド中の物にも触りません。

| ② 減らす | 預かり中 |
|---|---|
| ![理由の付いた候補](assets/screenshots/tidy-lunar.png) | ![7 日間預かっている物](assets/screenshots/custody-annular.png) |

### 7 日間預かる

片付けた物は、同じドライブの中の預かり場所へ、写さずに移します。ワンクリックで元へ戻すことも、すぐに空けることもできます。7 日たった物は、次にアプリを開いた時に削除します。預かっている間に変わった物は、自分で決めるまで残します。

### 必要な空きから整理案を比べる

バスケットの目標に `+5 GiB` と入力すると、今より 5 GiB 多く空けるための候補が出ます。再取得を避ける案、ダウンロード済みのキャッシュも含む案、別ドライブに退避する案を比べられます。追加しただけではファイルは変わりません。預かり中の容量は今すぐ増える空きに含めません。

### 空きが少ない時は、今すぐ空ける

ドライブの空きが残り少なくなると、失っても困りにくい物だけを全体から集めて示します。一覧を確かめて押せば、預からずに消して、すぐに空きを増やします。

### WSL2 のディスクの中を見る

`.vhdx` を直接開くので、Linux のフォルダーも Windows のフォルダーと並べて見られます。仮想ディスクの使っていない部分は、Windows の空きに戻せます。動いているほかの環境は止めません。

### スクリプトや MCP クライアントから使う

`unstorage` は、走査、記録の比較、JSONL / CSV / Markdown への出力、Model Context Protocol での読み取り専用の問い合わせにも対応します。MCP クライアントにできるのは提案までで、実行できるのは利用者だけです。詳しくは[取扱説明書](docs/manual.ja.md)をご覧ください。

## 知っておいてほしいこと

- **ファイルの内容を読むとき** 通常の容量集計にはファイルの情報を使います。重複照合と実行前の再確認、写真プレビュー、撮影日の取得、同名ファイルの比較、退避時のコピーと検証では対象の内容を読みます。VHDX 内の構造、Cargo のビルド記録、Steam の管理ファイルも対応する分析で読みます。
- **ハードリンクと圧縮ファイル**は、NTFS のドライブ全体を速い方法で読んだ時に、実際に使っている量で数えます。フォルダーを 1 つずつ調べる走査では、Windows だけ元の大きさのまま数えます。
- **テーマ**: 金環蝕・月蝕・白夜と、OS に合わせる自動。日本語と英語に対応します。

![テーマ](assets/screenshots/themes-showcase.png)

## クレート構成

| クレート | 役割 |
|---|---|
| [`crates/unstorage-core`](crates/unstorage-core) | `SoA` アリーナ木、インターナー、根拠付き意味分類、3階層ディスカバリー、二段階お掃除バスケット、`.unsnap` 読み書き、時点差分、多形式ストリーミング出力 |
| [`crates/unstorage-sys`](crates/unstorage-sys) | Windows の変更ジャーナルとファイル参照番号の読み取りを隔離する小さな OS 境界 |
| [`crates/unstorage-scan`](crates/unstorage-scan) | Windows / GNU/Linux 並列スキャナー、Safe Rust 製 MS-VHDX + `ext4` 透過解析器、Steam マニフェスト非破壊診断 |
| [`crates/unstorage-mcp`](crates/unstorage-mcp) | 読み取り専用＋バスケット提案限定のローカル MCP (`stdio`, JSON-RPC 2.0) サーバー |
| [`crates/unstorage-gui`](crates/unstorage-gui) | `UNUIT` ネイティブデスクトップ観測室（`--features observatory`） |
| [`crates/unstorage-cli`](crates/unstorage-cli) | `unstorage` コマンドライン入口（`scan`, `volumes`, `vhdx`, `inspect`, `ecosystem`, `diff`, `export`, `suggest`, `plan`, `custody`, `mcp`） |

## ビルドと試験

Rust 1.100.1 以降が必要です。UNUIT を使うバイナリには [LICENSE.unuit](LICENSE.unuit) を同梱してください。配布用のファイルは `tools/unpm-release` で作ります。

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

## ライセンス

[MIT License](LICENSE) — Copyright (c) 2026 [USAGI.NETWORK](https://usagi.network/) / Usagi Ito.
