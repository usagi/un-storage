# U.N. Storage 取扱説明書

日本語 · [English](manual.en.md) · [README](../README.ja.md)

U.N. Storage は、ストレージ容量の調査・WSL2 仮想ディスク（`.vhdx` / `ext4`）の透過解析・安全な整理計画・時点比較（`.unsnap`）を行える、Windows / GNU/Linux 向けのデスクトップアプリ・CLI・ローカル MCP サーバーです。

## まずは 3 ステップ

1. **起動して対象を選ぶ**  
   配布 ZIP を展開して `unstorage.exe` を起動します（追加ランタイム不要）。画面上のドライブやフォルダ、`ext4.vhdx`、過去の `.unsnap` 記録を選ぶと解析が始まります。
2. **円盤で見て、減らす物を選ぶ**  
   **① ディスク** の円盤で、何が場所を使っているかを確かめます。金色が空き、緑の縁が片付けられる物です。押すと選べ、ダブルクリックか Enter で中へ入り、Esc か円盤の真ん中で戻ります。「片付けられる物を見る」を押すと **② 減らす** が開くので、理由を確かめ、整理したい項目だけをバスケットへ入れます。Rust の `target/` は 3 段階（増分のみ / ＋古いビルド / 生成物すべて）から選べ、ドットフォルダ（`.target`・`.cargo/registry`・`.venv`・`.cache` 等）は既定で自動おすすめから除外されます。
3. **Before → After を確認して実行する**  
   **③ バスケット** で回復見込みと処理方式（既定は 7 日間の預かり。ほかに完全削除 / 別ドライブ退避 / WSL2 `.vhdx` 圧縮）を確認して実行します。実行結果は 1 件の欠損もなく全件監査ログへ記録され、「記録」タブから後から照合できます。

## 主な画面

| ① ディスク | ② 減らす | 預かり中 |
| --- | --- | --- |
| [![円盤の画面](../assets/screenshots/disk-annular.png)](../assets/screenshots/disk-annular.png) | [![減らす画面](../assets/screenshots/tidy-lunar.png)](../assets/screenshots/tidy-lunar.png) | [![預かり中の画面](../assets/screenshots/custody-annular.png)](../assets/screenshots/custody-annular.png) |
| 空き・使っている物・片付けられる物を 1 枚の円盤で見ます。 | 見分けた理由と、残す物の量を確かめて選びます。 | 7 日間は元へ戻せます。すぐに空けることもできます。 |

## よくある質問（FAQ）

**Q1. ソースコード・設定・`.git`・ドットフォルダは誤って消されませんか？**  
U.N. Storage はファイルの中身を一切読み取らず、OS 重要領域・`.git`・`.svn`・`.hg`・`.target`・`.cargo/registry` 等の保護領域は常に削除対象から除外します。また、既定で「ドットフォルダを自動おすすめから除外する」が有効です（「設定」タブで切替可能ですが、`.target` や `.cargo/registry` 等の必須保護は常に維持されます）。`target/` の中でも、cargo が作ったと確かめられない物（書き出したファイル、画像、ログ等）は残します。走査の後に変わった項目と、中に `.git` がある項目は、丸ごと残します。片付けた物は既定で 7 日間預かるので、「預かり中」からいつでも元の場所へ戻せます。

**Q2. WSL2 の `.vhdx` 内部を整理したのに Windows 側の空きが増えないのはなぜですか？**  
動的拡張型の `.vhdx` は、WSL 内でファイルを消しただけでは NTFS 上のファイルサイズが自動で縮みません。**③ バスケット** の「続けて仮想ディスク (.vhdx) も圧縮する」を有効にするか（その WSL 環境を止めます）、未回収スラック項目の「今すぐ VHDX を圧縮」を実行すると `fstrim` と最適化が行われ、Windows 側の空き容量まで回復します。

**Q3. 実行後に「実際に何が処理されたか」を全件確認できますか？**  
はい。実行ごとに全対象アイテムの結果（成功・スキップ・失敗・キャンセル・バイト数・エラー理由）を無欠損の JSONL 監査ログ（Windows: `%LOCALAPPDATA%\UNStorage\runs\run-<timestamp>.jsonl`、GNU/Linux: `$XDG_DATA_HOME/UNStorage/runs/`）へ保存します。「記録」タブの **「全件ログを開く ↗」** からいつでも確認できます。

---

## 詳細ガイド

<details>
<summary>3 階層ディスカバリーと Rust target/ の 3 段階整理</summary>

おすすめ候補は以下の 3 階層に明確に分離されます。

- **安全にバスケット追加できる再生成キャッシュ**: 一時ファイル、GPU シェーダーキャッシュ、Rust `target/`、ノード・Python 等の再生成可能なビルドキャッシュ（直近 7 日以内に更新されたアクティブな `target/` や `release` は一括安全追加で温存されます）。
- **人間による見直しトレイ（自動削除対象外）**: `Downloads` の導入済みインストーラー・展開済みアーカイブ重複・書類束、`Documents` 内のゲーム録画・スクリーンショット、`AppData` 内の大容量セーブ領域通知。
- **公式ツール／ランチャー委譲**: `Windows.old` / Windows Update キャッシュ、`rustup` ツールチェーン、`conda` 環境、共有 `.cargo/registry`、`Steam` の `appmanifest_*.acf` 参照案内、WSL2 `.vhdx` 未回収スラック。

Rust `target/` は包括関係のある 3 段階（**レベル 1: 増分キャッシュのみ ⊆ レベル 2: ＋古いプロファイル ⊆ レベル 3: 生成物すべて**）から選べ、温存される容量と理由が同時に表示されます。

</details>

<details>
<summary>テーマ・表現段階・表示言語（JA/EN）と設定保存</summary>

**設定** タブの内容は `%LOCALAPPDATA%\UNStorage\settings.json`（GNU/Linux: `$XDG_CONFIG_HOME/UNStorage/settings.json`）へ自動保存されます。

- **テーマ（4 択）**: `自動 (OS連動)`（ダーク時は `金環蝕`、ライト時は `白夜`）・`金環蝕`・`白夜`・`月蝕`
- **表現段階（3 択）**: `シンプル`・`標準`・`リッチ`
- **言語**: `自動` / `日本語` / `English`
- **自動おすすめの範囲**: 「ドットフォルダを自動おすすめから除外する（推奨）」（既定 ON）
- **片付け方の既定**: 「7日間預かる」（既定）または「完全に削除」
- **WSL2 自動圧縮**: ゲスト内削除後に `.vhdx` 圧縮も行うかどうか（既定はオフ。対象の WSL 環境だけを止め、ほかの環境が動いている間は圧縮しません）

</details>

<details>
<summary>増えた所（前の走査と比べる）</summary>

- ドライブやフォルダーを走査するたびに、名前と大きさの記録を自動で残します。ファイルの中身は読みません。
- 2 回目からは **① ディスク** の右上の「増えた所」で、前回から増えた場所を大きい順に見られます。円盤では、増えた物を含む所だけに色が付き、縁の太さが増えた量を表します。
- 「比べる相手」で、もっと前の記録も選べます。古い記録は自動で間引き、1 つの走査先につき最大 8 件、180 日前まで残します。
- 記録は `%LOCALAPPDATA%\UNStorage\records`（GNU/Linux: `$XDG_DATA_HOME/UNStorage/records`）にあります。残したくない時は、「記録」タブの「走査のたびに残す」を外してください。残っている記録は、このフォルダーを消せば無くなります。

</details>

<details>
<summary>7 日間の預かり（元へ戻す・いま空ける）</summary>

- 片付けた物は消さずに、同じドライブの中の `UNStorage-Custody` フォルダーへ移します。移すだけなので一瞬で終わり、中身は変わりません。場所は、`C:` なら `%LOCALAPPDATA%\UNStorage\UNStorage-Custody`、ほかのドライブなら直下です。
- **元へ戻す**: 元の場所へ戻します。同じ名前の新しい物がある時は上書きせず、預かったままにします。
- **いま空ける**: 確認のあと、完全に削除します。
- 預かっている間、空き容量は増えません。7 日たった物は、次に U.N. Storage を開いた時に完全に削除し、「記録」に残します。
- WSL2 の中の物は、その WSL 環境のごみ箱へ移します。

</details>

<details>
<summary>CLI コマンドと .unsnap スナップショット差分比較</summary>

`unstorage` CLI からデスクトップ UI なしで高速走査・スナップショット保存・時点差分・ストリーミング出力を行えます。

```sh
# ディレクトリを走査して圧縮スナップショット (.unsnap) を保存
unstorage scan C:\workspace --save before.unsnap

# WSL2 .vhdx 内部ツリーと未回収スラックを解析（9P 非経由）
unstorage vhdx C:\path\to\ext4.vhdx

# 2 時点の .unsnap から急増したサブツリーを特定
unstorage diff before.unsnap after.unsnap

# 預かっている物の一覧と、元の場所へ戻す操作
unstorage custody
unstorage custody restore <id>

# JSONL / CSV / Markdown へストリーミング出力
unstorage export after.unsnap --format markdown
```

</details>

<details>
<summary>ローカル MCP サーバー（unstorage mcp）と安全境界</summary>

`unstorage mcp` は `stdio` 上で動作する JSON-RPC 2.0 の Model Context Protocol サーバーです。明示した `--allow-root` 配下のみを参照でき、**直接削除・移動・圧縮を行うツールは一切公開していません**。

- 読み取り系クエリと、人間の確認を前提とした仮置きトレイ（`mcp_proposals`）への提案登録のみを提供します。
- `.ssh` / `.gnupg` / `.aws` / `.kube` 等の機微なディレクトリでは配下のファイル名を自動で秘匿します。
- 提案された項目は GUI の **③ バスケット** で利用者が確認・採用しない限り実行されません。

</details>
