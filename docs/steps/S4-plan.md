# S4 の実装計画（D エディタ・E ターミナル・F ファイルツリーと Git）

- 作成日: 2026-12-09。対象: v0.5.0 の次（S4）。状態: 計画（未着手）。コード・PLAN.md・WISHLIST.md は変えていない
- 進み具合（2026-12-13 追記）: S4a〜S4c・S4c.1・S4d（v0.9.0）は完了。S4e は実装済み（記録は [S4e-notes.md](S4e-notes.md)。版上げは親）。S4d の §3.4 からの主な変更: シェルは `/usr/bin/login` を経由せず `$SHELL -l` を直接起動、gpui-terminal は写さず自前で描画、閉じる順番（PTY を読み続けたまま SIGHUP）、出力によるホストの操作をしない方針を足した。S4e の後に S4f（teranote 向けの切り出し、R-048・Q24）を足した。S4e の §3.5 からの主な変更: クライアントのコアを `teraclaw-editor` の中ではなく新しいクレート `teraclaw-lsp` にした、診断は押し出しに加えて LSP 3.17 の取りに行く形も使う（rust-analyzer の型の誤りがそちらでしか届かないため）、起動の候補を順に試して最後に Zed が導入済みのサーバーを読むだけで使う、ワークスペースのコードを動かす機能（ビルドスクリプト・手続き的マクロ・保存時の cargo check）と型の定義の自動取得を既定で切る。公開前の安全確認で、許可していないフォルダでは言語サーバーを起動しないようにした（Q25）。定義へ移動・ホバー等は入れていない
- 関係する要望: R-012、R-017（D・E・F）、R-024、R-028〜R-031、R-041。PLAN §3.1、§4.3、§5、§8.1、§8.5、§11.1
- 表記: ［確認］＝ソース・crates.io の API・GitHub の API で確かめた。［推測］＝確かめていない見込み。［未確認］＝調べられなかった、またはビルドして確かめていない

---

## 1. 要約（結論）

**推奨: S4 を 5 つのステップに分け、S4a → S4b → S4c → S4d → S4e の順に作る。**

| Step | 内容（各 1 回の実装で終わる大きさ） | 単独で得られる価値 |
|---|---|---|
| S4a | F の Files（複数フォルダのタブ、遅延読み込みの木）＋ D のエディタのタブ（開く・編集・**安全な保存**） | プロジェクトのファイルを見て直すのに Zed を開かなくてよい |
| S4b | F の Git（ブランチ・変更一覧）＋ D の差分のタブ＋**塊（hunk）ごとの取り消し**＋外部の変更の検出（ファイルの監視） | エージェントが変えた所を確かめ、要らない部分だけ戻せる |
| S4c | エディタの使い心地: LightMATLAB / DarkMATLAB、字体・行間、自動保存、Markdown のソース⇄プレビュー、木でのファイル操作（新規・名前の変更・ゴミ箱・移動、⌘Z）、⌘P | Hermes の画面への不満（R-028〜R-031）の大半が解ける |
| S4d | E ターミナル（alacritty_terminal＋自前の描画） | プロジェクトのフォルダで端末を開くのに別のアプリが要らない |
| S4e | 言語サーバー（補完・診断）、MATLAB の色分け | 補完と診断（R-028 の残り） |

順序の理由:

1. **S4a を最初に**: D と F は以降のすべて（差分・Markdown・言語サーバー）の土台。保存の安全策（PLAN §5）はここで作り切る。後から足すと、安全でない保存が一度は出回る。
2. **S4b を 2 番目に**: teraclaw の主な使い方は「エージェントが変えたファイルを確かめる」こと。Git の変更一覧と差分、部分的な取り消しは、テーマや自動保存より価値が高い［推測。利用者の判断で入れ替えてよい］。外部の変更の検出も、エージェントが開いているファイルを書き換える場面で要る。
3. **S4c**: 不満の解消（R-028〜R-031）。部品はほぼ GPUI Kit にあり、作業は中くらい。
4. **S4d**: 端末は自作の描画が要り、作業が重い。macOS の Terminal で当面代わりが利くので、ファイル・差分の後にする。
5. **S4e を最後に**: 言語サーバーは 1 つで 1〜3 GB を使い（PLAN §4.3）、クライアントも自作。補完が無くても作業は回る。

調べて分かった要点:

- **file-classifier の画面の部品は、ほぼ流用しない。** 入力欄・右クリックメニュー・確認画面は GPUI Kit にあり（S2 で Kit を採った判断と同じ）、名前の変更画面・アイコン表示はタグの用途に特化している。**流用するのは GUI に依存しない部分**: 木の状態（`fc-app/src/tree.rs`、GPUI の使用 0 件）、git の呼び出し（`fc-core/src/git_sync.rs` の `run_git`）、ボリュームをまたぐ移動（`transfer.rs`）、外からのドロップの判定（`external_drop.rs`）、記録（`journal.rs`）、macOS のゴミ箱（`fc-mac/src/lib.rs` の `move_to_trash`、12 行）。外向きのドラッグ（`fc-mac/src/drag.rs`、unsafe あり）は、**gpui-pre 0.3.16 に同じ機能（`external_drag_payload`）が入った**ので要らない［確認。macOS だけ実装］。
- **GPUI Kit の部品**: エディタ（tree-sitter、約 35 言語、検索・置換、折りたたみ、行番号、折り返し、字体・行間は `Styled` で指定、言語サーバーの「提供者」の trait、診断の表示）、差分（unified / split、塊の移動、行の選択、競合の解決）、Markdown の表示（元の文の位置との対応 `range_for_source`、`reveal_range`）、タブ、木、`NativeMenu`、分割の部品。**木（Tree）は使わない**: 子を持つ項目だけがフォルダ扱いで遅延読み込みに向かず、選択も 1 つだけ。file-classifier の木の状態（遅延読み込み・複数選択・自然順の並べ替え）を写して、`uniform_list` で描く。
- **テーマ（R-028）**: 利用者の `matlab-themes` は VS Code の JSON を原本に、Zed のテーマ JSON（`zed/MATLAB.json`）を生成している。**GPUI Kit の構文の色は Zed のテーマの `style` と同じ形**（`HighlightThemeStyle`）なので、Zed 用の JSON をほぼそのまま読める［ソースで確認。読み込みの実行は未確認］。Kit に無い構文のキー 10 個は親のキーで代わりに塗られ、DarkMATLAB では 4 色が変わる（§6）。端末の 16 色も同じ JSON にある。
- **端末**: `alacritty_terminal` 0.26.0（Apache-2.0。PTY も持ち、Windows は ConPTY）。この Mac で新しく入るクレートは 6 個。描画は `gpui-terminal`（MIT OR Apache-2.0、gpui 0.2.2 向け、主要 4 ファイルで約 2,700 行）を写して gpui-pre に直す。日本語入力と範囲選択は自前で足す。
- **Git**: `git` コマンドを子プロセスで呼ぶ（依存 0、file-classifier で実績）。gix は新しいクレートが 59 個、git2 は C の libgit2 をビルドする。
- **言語サーバー**: `lsp-types` 0.97（Kit が既に使っている。追加 0）＋自前の JSON-RPC（スレッドで同期に読み書き。S1 と同じく非同期ランタイムを持ち込まない）。
- **監視と差分**: `notify` 9.0.0 と `similar` 2.7 は、gpui-component が既に依存していて、アプリに組み込まれている［確認: Cargo.lock］。足してもビルドは増えない。

**新しく足す依存（推奨）**: `alacritty_terminal`（S4d）、`tree-sitter-matlab`（S4e、任意）、Kit の言語の機能（`tree-sitter-python` 等）。Windows・Linux のゴミ箱には後で `trash` を足す。それ以外は既存の依存と自前のコードで済む。

---

## 2. 前提（読んだもの）

- teraclaw: PLAN.md（§1.2、§3、§4.3、§5、§7.3、§8、§11.1）、WISHLIST.md、layout.svg、docs/s0/gpui/notes.md（§6・§7・§9）、docs/steps/S2-notes.md・S3-notes.md、`crates/teraclaw-app/src/app/`（`workspace.rs` 1,470 行、`chat.rs`、`chrome.rs` の `tab_bar`）、`crates/teraclaw-core/src/`（`edit.rs` の計画 → 記録 → 取り消し、`fsutil.rs` の一時ファイル → rename、`project.rs`、`ui_state.rs`）。
- 現状の D・E・F: タブの帯と「Coming in a later version」の表示だけ（`workspace.rs` 1377〜1392 行）。C のタブの帯は自前（`chat.rs` の `render_tab_bar`）。右クリックは Kit の `NativeMenu`。
- 規約: dotfiles の `shared-references/dev/principles.md`（監視・索引を安易に持たない、計画 → プレビュー → 記録 → 実行 → 取り消し、UI のスレッドで入出力をしない）、`macos-look-and-feel.md`。
- knowledge-base: `02_MOC/Rust製macOSアプリ開発.md`、`GPUI Kitの部品と採用判断`、`GPUIの外向きドラッグ`、`GPUIのドラッグ＆ドロップとイベント遮蔽`。

---

## 3. ステップの案

### 3.0 全体

- 版: ステップごとに MINOR を上げる（versioning.md）。S4a〜S4e を 0.6.0〜0.10.0 とし、PLAN §8.2 の S5 以降の版を繰り下げる（§7 の決めること 12）。
- S4 全体の完了条件（PLAN §8.2）「1 つのプロジェクトの作業を Zed なしで行える」は、S4a〜S4d で満たす。S4e は補完・診断の上積み。
- クレートの分け方の案（PLAN §8.1 の `teraclaw-editor` を具体化する。§7 の決めること 11）:

```text
crates/teraclaw-files/     GUI・OS 非依存: フォルダの一覧、木の状態、ファイル操作の計画・記録・取り消し、git の呼び出しと出力の解釈、監視の出来事のまとめ
crates/teraclaw-editor/    GUI 非依存: 文書（読み込みの判定、改行・BOM、基準の内容）、安全な保存と保存の記録、差分の塊と取り消し、言語サーバーのクライアント
crates/teraclaw-terminal/  GUI 非依存: PTY と端末の状態（alacritty_terminal）、描画用の行の写し、キー → バイト列
crates/teraclaw-mac/       macOS 固有: ゴミ箱（NSFileManager）。将来 teraclaw-win・teraclaw-linux
```

- 3 つのコアのクレートは `default-members` に入れ、`cargo test` で GUI をビルドせずに試せるようにする。

### 3.1 S4a: Files パネルとエディタの基本（v0.6.0）

- **要望**: R-012、R-017（D・F）、R-024（プロジェクトに紐付かないフォルダ）、R-041、§5（ファイルの変更）。
- **作るもの**:
  - F の Files: 上端にフォルダのタブ（プロジェクトのフォルダは自動で並べ、「＋」で任意のフォルダを足す。開いたタブは次の起動で戻す）。木は Zed のプロジェクトパネルに合わせる（フォルダを先、名前は自然順、`.git` は出さない、隠し項目と `.gitignore` の対象は薄く／出さないを切り替え）。キー操作（↑↓、→で開く・←で閉じる、Return で開く）、型番選択、「Reveal in Finder」（GPUI の `reveal_path`）、「Copy Path」。
  - フォルダの中身の読み込みはバックグラウンドで、開いたフォルダの分だけ行う（全体を走査しない）。
  - D のエディタのタブ: 木から開く（Zed と同じく、シングルクリックは仮のタブ、編集かダブルクリックで固定。§7 の決めること 3）、拡張子で言語を決める、未保存の印、⌘S、⌘W で閉じるときの確認、次の起動でタブを戻す。G に開いているファイルの行・桁。
  - **安全な保存**（コアで単体テストする）:
    1. 開くとき: 大きさの上限（例: 20 MB を超えたら開かない）、NUL を含むものはバイナリとして開かない、UTF-8 でないものは読み取り専用で開く（**化けた文字のまま保存しない**）、改行（LF / CRLF / 混在）と BOM を覚える。開いた時点の内容（基準）・更新時刻・大きさを持つ。
    2. 保存の直前: 実際のファイルの更新時刻・大きさ・内容を基準と比べ、変わっていたら書かずに「衝突」として止め、選ばせる（上書き・読み直し・差分を見る）。
    3. 書き込み: 一時ファイル → sync → rename（`fsutil.rs` と同じ型）。権限を引き継ぐ。シンボリックリンクはリンク先に書く。改行は開いたときの形に揃える。
    4. 記録: 保存の前の内容を `~/.config/teraclaw/history/` に残し（JSON Lines の索引＋本文）、「Revert to Before Save」で戻せる。保存の数・大きさに上限を設けて古いものから消す（§7 の決めること 4）。
- **コアに置くもの**: 木の状態（`fc-app/src/tree.rs` を写し、`Entry` からタグを除く）、フォルダの一覧（`fc-core/src/listing.rs` を写す）、文書の読み込みの判定、保存の計画・衝突の判定・書き込み・記録・取り消し、改行の揃え方。
- **使う部品**: file-classifier の `tree.rs`・`listing.rs`・`workspace.rs` の `render_rows`（約 170 行。行の描き方の参考）、Kit の `Editor`・`EditorState`、`uniform_list`、`NativeMenu`、C のタブの帯（`chat.rs` を共通の部品にする）。新しい依存は Kit の言語の機能（`tree-sitter-python`・`-javascript`・`-typescript`・`-json`・`-toml`・`-yaml`・`-markdown`・`-bash` 等。§7 の決めること 13）。
- **完了条件**: teraclaw のリポジトリの木を開き、1 万行のファイルを開いて編集・保存できる。開いてから外で書き換えたファイルを保存しようとすると衝突として止まる。保存を取り消せる。テストと clippy が通る。メモリが §11.1 の 400 MB 以内（1 プロジェクト、ファイル 5 つ）。5 万行のファイルを開いた値を §11.2 に記録する。
- **リスク**:
  - Kit のエディタの位置づけは「約 5 万行まで」（`EditorState::new` の doc。README は「20 万行で安定」）。5 万行を超えるファイルは読み取り専用にするか警告する［上限の根拠は doc の一文だけ。実測で決める］。
  - 改行: Kit の入力は CRLF を保つ［確認: `textarea_cursor_treats_crlf_as_one_newline` のテスト］が、打った改行は LF になる見込み［推測］。保存時に揃える処理と、その単体テストが要る。
  - 大きなフォルダ（`node_modules`・`target`）: 開いたフォルダの分だけ読み、1 フォルダの項目が多いときも仮想化した一覧で描く。
  - Kit の言語を増やすとバイナリが大きくなる［量は未確認］。§11.1 の 50 MB の目安で測る。
- **確かめ方**: 単体テスト（木の展開・折りたたみ・選択、衝突の判定、権限・リンクの保持、改行の揃え、記録と取り消し）。画面は環境変数で初期状態（開くフォルダ・ファイル）を指定して撮る（S2 の型。合成の入力イベントは使わない）。計測は `scripts/s2_measure.py` の型で。

### 3.2 S4b: Git パネルと、エージェントの変更の確認（v0.7.0）

- **要望**: R-012、R-017（F の Git）、§4.3（差分の確認と部分的な取り込み）、§5（外部の変更との衝突）。
- **作るもの**:
  - F の Git: ブランチと上流との差（ahead / behind）、変更の一覧（ステージ済み・未ステージ・追跡外）。押すと D に差分のタブ（Kit の `DiffState`。unified ⇄ split、次・前の変更）。G に現在のブランチ。
  - 塊ごとの「Revert」: 作業中のファイルから、その塊だけを HEAD の内容に戻す（＝エージェントの変更の一部だけを取り込まない）。書き込みは S4a の安全な保存の経路を通し、⌘Z で戻せる。`git apply` は使わずコアで行う（テストしやすく、git の版に依存しない）。
  - 外部の変更の検出: 開いているフォルダの `.git/HEAD`・`.git/index` と、開いているファイルのあるフォルダだけを監視する（再帰しない。`notify`）。変わったら Git の一覧を取り直す。未編集のタブは読み直し、編集中のタブは帯で知らせて選ばせる（読み直す・差分を見る・そのまま）。窓が前面に来たときにも確かめる。
  - ステージ・commit・push は入れない（§7 の決めること 7）。
- **コアに置くもの**: `git status --porcelain=v2 -z --branch` の解釈、`git diff` の実行と差分の塊の型、塊の取り消し（`similar` で HEAD と作業中の内容を比べ、行を置き換える）、監視の出来事のまとめ（同じパスの連続をまとめ、自分の保存による出来事を除く）。
- **使う部品**: `git_sync.rs` の `run_git`（時間の上限、`GIT_TERMINAL_PROMPT=0`、`GIT_OPTIONAL_LOCKS=0`、`--literal-pathspecs`、出力を別スレッドで読む）を写して直す（出力をバイト列で受ける、`-z`、`-c core.fsmonitor=false`）。`toplevel`・`group_by_repo` も使える。Kit の `DiffState`（unified diff の文字列を `DiffFile::parse` に渡す。文字列は `similar` か `git diff` で作る）。`notify`（既に組み込み済み）。
- **完了条件**: エージェントが書き換えたファイルが 1〜2 秒で一覧に出る。差分を見て、塊の 1 つだけを戻し、⌘Z で元に戻せる。監視を入れても無操作時の CPU が §11.1 の上限内。テスト（一時フォルダの git リポジトリで。file-classifier のテストの型）と clippy が通る。
- **リスク**:
  - 監視の自己ループ（自分の保存・`git status` の副作用で出来事が起き、取り直しが止まらない）。file-classifier は同じ理由で監視を持たなかった（`index.rs` の注記）。自分の保存の出来事を除き、取り直しに間隔の下限を設け、無操作時の CPU を測る。
  - 大きなリポジトリでの `git status` の時間。バックグラウンドで行い、上限時間で止める。
  - `git` コマンドは、リポジトリの設定（`core.fsmonitor` 等）次第で任意のコマンドを動かしうる［git の仕様。今回は試していない］。利用者自身のリポジトリが主なので危険は小さいが、`-c core.fsmonitor=false` を付ける。
  - Windows では Git for Windows の導入が要る。
- **確かめ方**: 単体テスト（porcelain v2 の解釈、塊の取り消し、名前の変更・削除・追跡外・空白を含むパス・日本語のパス、監視の出来事のまとめ）。実物: teraclaw のリポジトリの作業コピーを一時フォルダに複製して書き換える（本物のリポジトリは触らない）。

### 3.3 S4c: エディタの使い心地（v0.8.0）

- **要望**: R-028（テーマの部分）、R-029、R-030、R-031、§3（⌘P）、R-041（ファイル操作）。
- **作るもの**:
  - テーマ: LightMATLAB / DarkMATLAB を Zed 用の JSON から読み、外観（ライト・ダーク）に合わせて切り替える（§6）。設定ファイルでテーマのファイルの場所を指定する。
  - 字体・字の大きさ・行間（R-031）: 設定ファイルで指定。`Editor` は `Styled` なので `.font_family(...)`・`.text_size(...)`・`.line_height(relative(...))` で上書きできる［確認: `gpui-component/src/input/editor.rs` 160〜170 行。既定の行間は 1.5］。設定の画面は S6。
  - 自動保存（R-029）: 「しない／フォーカスが外れたら／編集が止まって N ミリ秒後」（Zed の設定の考え方に合わせる［Zed の設定の名前は未確認］）。衝突しているとき、UTF-8 でないとき、読み取り専用のときは保存しない。保存の記録は自動保存でも取るが、続けての自動保存は 1 つの記録にまとめる。
  - Markdown（R-030）: 同じタブで ⌘⇧V でソース ⇄ プレビューを切り替える。プレビューは Kit の `TextView`（Markdown）。切り替えで位置を保つ（カーソルのある元の文の範囲 → `range_for_source` → `reveal_range`）。左右に並べる表示も選べる。**プレビューでの編集は対象外**（§5）。
  - 木でのファイル操作: 新しいファイル・フォルダ、名前の変更（行の中の入力欄）、ゴミ箱（⌘⌫）、ドラッグでの移動、外からのドロップ、外（Finder 等）へのドラッグ、⌘Z。確認画面は Finder・Zed に合わせて、ゴミ箱と上書きのときだけ。
  - ⌘P（ファイルを名前で開く）: 開いているフォルダをバックグラウンドで走査し（`.gitignore` を守る）、あいまい一致で並べる。
  - プロジェクト内の検索（⌘⇧F）は、入れるかを §7 の決めること 14 で決める。
- **コアに置くもの**: テーマの JSON の変換、自動保存の判定（いつ保存してよいか）、ファイル操作の計画・検証（衝突・自分の中への移動）・記録・取り消し、あいまい一致の点数。
- **使う部品**: `fc-core` の `exec.rs`（実行・取り消し・再試行の型。`plan.rs` の型に依存するので、計画の型を簡単にして写す）・`journal.rs`・`transfer.rs`・`external_drop.rs`、`fc-app/src/file_ops.rs` の論理の部分（貼り付け先・「名前 のコピー」・落とせるかの判定）、`fc-mac/src/lib.rs` の `move_to_trash`（そのまま `teraclaw-mac` へ。ゴミ箱の中のパスを返すので取り消せる）、gpui-pre の `external_drag_payload`（外へのドラッグ）と `ExternalPaths`（外からのドロップ）、Kit の `TextView`・`Input`。
- **完了条件**: LightMATLAB / DarkMATLAB が外観の切り替えに追従する。字体・行間を設定ファイルで変えられる。自動保存が働き、衝突時は保存しない。Markdown を位置を保って切り替えられる。ファイル操作をすべて ⌘Z で戻せる。テストと clippy が通る。
- **リスク**:
  - テーマ: Kit の構文の色のキーにない 10 個は親のキーで代用される（§6）。完全に合わせるには Kit への提案（上流）か、エディタの色の割り当てを自前で持つ必要がある。
  - Kit の `Theme::change` でテーマを切り替えると、構文の色が既定に戻るかもしれない［推測。`Theme` の `light_theme`・`dark_theme` に Kit の形の設定（`ThemeConfig` の `highlight`）として渡せば追従する見込み。実装時に確かめる］。
  - 外へのドラッグは gpui-pre では macOS だけ実装（`can_start_external_drag` が macOS だけ `true`）。
  - ⌘P の走査は大きなフォルダで重い。表示中のフォルダのタブの分だけ・裏で・上限付きで行う。

### 3.4 S4d: ターミナル（v0.9.0）

- 実装の記録と受け入れ条件の照合は [S4d-notes.md](S4d-notes.md)（2026-12-13）。以下は着手前の計画のまま

- **要望**: R-017（E）、§4.3。
- **作るもの**: E に端末。シェルは利用者のログインシェル、起動フォルダは F で選んでいるフォルダ（無ければ選んでいる会話のプロジェクト。§7 の決めること 8）。色（ANSI の 16 色。テーマの JSON の `terminal.ansi.*` を使う）、太字・斜体・下線、カーソル、スクロールバック、範囲選択とコピー、貼り付け（bracketed paste）、窓の大きさの変更、アプリのカーソルキーのモード（vim・less・htop）、日本語入力（変換中の文字をカーソルの位置に重ねる）、タブで複数（layout.svg にはタブが無い。§7 の決めること 8）。タブを閉じると子プロセスを止め、動いているものがあれば確認する。
- **コアに置くもの**: PTY の起動と終了、読み取りのスレッド、端末の状態（alacritty_terminal の `Term`）から描画用の行の写し（文字・色・属性の連続をまとめた列）を作る関数、キー → バイト列の変換、出力が続くときの描き直しの間引き（数 ms ごとに 1 回）。バイト列を流し込んで写しを確かめる単体テストが書ける。
- **使う部品**: `alacritty_terminal` 0.26.0（新しい依存。PTY も含むので `portable-pty` は要らない）。`gpui-terminal`（MIT OR Apache-2.0）の `render.rs`（826 行）・`input.rs`（432 行）・`view.rs`（1,002 行）・`terminal.rs`（471 行）を手本に写して gpui-pre に直す（MIT を選んで取り込み、出典と著作権の表示を残す）。描画は `canvas` で行ごとに `shape_line` し、背景は `paint_quad`［確認: gpui-terminal の `render.rs`］。Zed の `terminal`・`terminal_view` は GPL-3.0 なので読まない・写さない。
- **完了条件**: `vim`・`less`・`htop`・`git log`・`claude` が正しく表示・操作できる。日本語を入力できる。大量の出力（大きなファイルの `cat`）で UI が止まらない。窓が裏のとき・端末にフォーカスが無いときにカーソルの点滅で描き直さない（S3 の気づき）。無操作時の CPU とメモリを §11.2 に記録する。
- **リスク**:
  - `gpui-terminal` は日本語入力（marked text）を実装していない［確認: `EntityInputHandler`・`marked` が無い］。自前で足す（Kit の入力欄の作りが手本）。範囲選択も手本の範囲は小さい［確認: `selection` は `view.rs` に 10 か所だけ］。
  - 大量の出力時の CPU。読み取りのスレッドで解析し、描き直しは間引く。全画面の TUI が「同期した出力」を宣言しているときは、その間の描き直しを待つ手がある（dev.to の記事の検索結果の抜粋で確認。本文は未取得）。
  - Windows（ConPTY）・Linux は未確認（`alacritty_terminal` は対応している）。

### 3.5 S4e: 言語サーバー（補完・診断）と MATLAB の色分け（v0.10.0）

- **要望**: R-028（入力補完）、§4.3（言語サーバー）。
- **作るもの**: プロジェクト × 言語ごとに、最初にその言語のファイルを開いたときに言語サーバーを起動し、使わなくなって一定時間（例: 10 分）で止める。最小の範囲は**診断と補完**（`initialize`・`initialized`・`textDocument/didOpen`・`didChange`（全文の同期から始める）・`didSave`・`didClose`・`publishDiagnostics`・`completion`・`shutdown`・`exit`）。定義へ移動とホバーは、時間が残れば足す（Kit に提供者の trait がある）。言語 → コマンドの表を設定ファイルに置く（既定: rust-analyzer、Python は basedpyright か pyright、TypeScript は typescript-language-server。§7 の決めること 9）。G に動いている言語サーバーの名前と状態。
- MATLAB の色分け: `tree-sitter-matlab` 1.3.4（MIT）を `LanguageRegistry::singleton().register("matlab", &GrammarConfig::new(...))` で足す［登録の API は確認。文法の版との組み合わせは未確認］。
- **コアに置くもの**: Content-Length の枠組みの読み書き、要求の ID と応答の対応、取り消し・時間の上限、サーバーの状態機械（起動中・準備完了・止めた・落ちた）、文字の位置の変換（Kit はバイト位置、LSP の既定は UTF-16。`positionEncoding` で UTF-8 を求め、断られたら変換する）。偽のサーバー（テストの中で動かす小さなプロセス）で単体テストする。
- **使う部品**: `lsp-types` 0.97.0（Kit と同じ版。追加 0）。Kit の `CompletionProvider`（`gpui::Task<Result<CompletionResponse>>` を返す）と診断の集合（`EditorState::diagnostics_mut`）。送受信はスレッドで同期に行い、結果をチャンネルで UI へ渡す（S1・S3 と同じ型）。
- **完了条件**: 小さな Rust・Python のプロジェクトで、診断の下線と補完が出る。言語サーバーが止まったときに知らせて、エディタは使い続けられる。言語サーバーのメモリを §11.2 に別に記録する。
- **リスク**: メモリ（1 つ 1〜3 GB。この Mac は 8 GB）。同時に動かす数に上限を設ける。サーバーごとの癖（初期化の設定、`workspace/configuration` の要求）。MATLAB の言語サーバーは MATLAB 本体が要る［推測］。

---

## 4. 棚卸し: file-classifier（R-041）

- 対象: `../file-classifier`（v1.15.0、MIT、`gpui 0.2`）。読んだだけ。
- 「GPUI の使用」は、`gpui::`・`cx.`・`Context<`・`Window`・`div(`・`uniform_list`・`on_mouse`・`FocusHandle`・`Entity<`・`actions!`・`px(` を含む行の数（目安）。
- 移す手間: **そのまま**＝ほぼ写すだけ／**写して直す**＝型や依存を直す／**流用しない**＝Kit の部品を使うか、用途が違う。

| 部品 | 何をするか | 行数 | GPUI の使用 | 移す手間 | macOS 専用 | teraclaw での使い道 |
|---|---|---|---|---|---|---|
| `fc-app/src/tree.rs` | 木の状態（行・展開・複数選択・カーソル・並べ替え・自然順の比較）。GPUI 非依存で単体テスト 7 件 | 558 | 0 | 写して直す（`fc_core::listing::Entry` のタグを除く） | いいえ | **S4a** の F の木の状態（`teraclaw-files`） |
| `fc-app/src/sidebar.rs` | Finder の移動先・場所の一覧、ショートカットの割り当て、並べ替えのドラッグ | 578 | 70 | 流用しない | いいえ | なし（S2 でも参考のみ） |
| `fc-app/src/context_menu.rs` | 右クリックメニュー（自前の描画、サブメニュー）、タグ・圧縮の項目 | 1,011 | 71 | 流用しない（Kit の `NativeMenu` を S2 で採用済み） | 一部（Finder 拡張・圧縮） | 項目の並び（開く・コピー・ゴミ箱）だけ参考 |
| `fc-app/src/text_input.rs` | 1 行の入力欄（GPUI の例が元、IME 対応） | 856 | 119 | 流用しない（Kit の `Input`） | いいえ | なし |
| `fc-app/src/file_ops.rs` | コピー・カット・ペースト、ドラッグでの移動、外からのドロップ、外へのドラッグの開始 | 426 | 32 | 写して直す（論理の部分。外へのドラッグは gpui-pre の API に替える） | 一部（Finder のクリップボードは `fc_mac`） | **S4c** の木でのファイル操作 |
| `fc-app/src/dialog.rs` | 実行前の確認画面（計画の一覧）、タグ名の入力 | 531 | 87 | 流用しない（Kit のダイアログ） | いいえ | 確認画面の型だけ参考 |
| `fc-app/src/icon_view.rs` | アイコン表示（Quick Look のサムネイル） | 502 | 41 | 流用しない | はい（`qlmanage`） | なし |
| `fc-app/src/rename_editor.rs` | 名前をブロックに分けて編集する画面 | 1,275 | 153 | 流用しない（タグ用） | いいえ | なし |
| `fc-app/src/workspace.rs`（該当部分） | 一覧の描画（`render_rows` 約 170 行）、展開時の裏での読み込み、キー操作のアクション、ドラッグ中の移動 | 3,544（全体） | 361（全体） | 写して直す（該当部分だけ） | いいえ | S4a の木の描画、S4c のドラッグ |
| `fc-core/src/exec.rs` | 計画の実行、取り消し、再試行（失敗した件は記録して続ける） | 570 | 0 | 写して直す（`plan.rs` の型への依存を外す） | いいえ | S4c のファイル操作の取り消し |
| `fc-core/src/plan.rs` | 要求（タグ・名前・移動）→ 変更前後の一覧と検証 | 897 | 0 | 流用しない（タグ・語彙・自動タグに密結合） | いいえ | 検証の考え方（衝突・存在しない・Windows のパス長）だけ |
| `fc-core/src/journal.rs` | 記録（JSON Lines、操作ごとの取り消し） | 200 | 0 | そのまま〜写して直す | いいえ | S4a の保存の記録、S4c の操作の記録 |
| `fc-core/src/git_sync.rs` | 触ったパスだけの自動 commit・push。`run_git`（時間の上限・プロンプト無効・出力を別スレッドで読む）、`toplevel`、`group_by_repo` | 610 | 0 | 写して直す（`run_git` 等の下回りだけ。出力はバイト列に） | いいえ（`git` が要る） | **S4b** の Git |
| `fc-core/src/exclude.rs` | ファイル操作の対象外（設定・`.git`・`.obsidian`・パッケージ・隠し項目） | 279 | 0 | 流用しない | 一部（パッケージの判定） | なし（木の非表示は `.gitignore` を見る別物） |
| `fc-core/src/index.rs` | タグの索引 | 404 | 0 | 流用しない | いいえ | なし |
| `fc-core/src/mounts.rs` | ネットワークドライブの接続先の記録と再接続 | 337 | 0 | 流用しない | 実質 macOS（`mount` の出力） | なし（共有のフォルダを開くようになったら再検討） |
| `fc-core/src/listing.rs`（追加） | フォルダの中身の一覧（1 回の走査、lstat） | 207 | 0 | 写して直す（タグを除く） | いいえ | S4a |
| `fc-core/src/transfer.rs`（追加） | ボリュームをまたぐ移動（コピー → 元を消す。途中の失敗は作りかけを消す） | 192 | 0 | そのまま | いいえ | S4c |
| `fc-core/src/external_drop.rs`（追加） | 外から落とされた項目の移動／コピーの判定 | 219 | 0 | そのまま | いいえ | S4c |
| `fc-mac/src/trash.rs` ＋ `lib.rs` の `move_to_trash` | macOS のゴミ箱（NSFileManager、移した先のパスを返す）、無ければボリュームのゴミ箱フォルダ | 173 ＋ 12 | 0 | `move_to_trash` はそのまま、ボリュームのゴミ箱は写す | はい | S4c（`teraclaw-mac`）。Windows・Linux は後で `trash` クレート |
| `fc-mac/src/drag.rs` | 外へのドラッグ（AppKit、unsafe） | 289 | 3 | **流用しない**（gpui-pre 0.3.16 の `external_drag_payload` で同じことができる） | はい | なし |
| `fc-mac/src/icons.rs` | Finder と同じアイコンを PNG に（unsafe 1 か所） | 124 | 0 | 流用しない | はい | なし（Zed に合わせ、拡張子ごとの SVG のアイコンにする） |
| `fc-mac/src/finder_info.rs` | Finder の「情報を見る」（AppleScript） | 80 | 0 | 流用しない（要れば後で） | はい | なし（「Reveal in Finder」は GPUI の `reveal_path`） |

### 4.1 gpui 0.2 と gpui-pre 0.3.16 の API の違い（両方のソースで確認）

| 項目 | gpui 0.2.2 | gpui-pre 0.3.16 | 移すときの手間 |
|---|---|---|---|
| `uniform_list(id, 件数, Fn(Range, &mut Window, &mut App) -> Vec<R>)` | 同じ | 同じ | なし |
| `div` の `on_drag`・`on_drop`・`on_drag_move`・`can_drop`・`track_focus`・`key_context`・`on_action` | あり | 同じ名前であり | ほぼ無し |
| `FocusHandle::focus` | `focus(&self, window)` | `focus(&self, window, cx)` | 引数を足す |
| `Window::focus` | `focus(&mut self, handle)` | `focus(&mut self, handle, cx)` | 引数を足す |
| `Context::spawn`・`spawn_in`・`listener`・`notify`・`on_next_frame` | あり | 同じ形 | なし |
| `actions!` | `action.rs` | 同じ | なし（データを持つ Action の derive は `extern crate gpui_kit as gpui;` が要る。S2 の気づき） |
| 外からのドロップ `ExternalPaths` | 中身は `pub(crate)` | 中身が `pub` | 簡単になる |
| 外へのドラッグ | 無い（file-classifier は AppKit で自作） | `external_drag_payload`（`on_drag` の後に呼ぶ。macOS だけ実装） | 自作が要らない |
| `EntityInputHandler`（IME） | 基本のメソッド | `paste`・`selection_bounds_for_range`・`set_selected_text_range`・`text_length_utf16`・`accepts_text_input`・`text_input_configuration`・`text_input_editable_range` が増えた | 端末の日本語入力（S4d）で新しい形に合わせる |
| クリップボード・`prompt_for_paths`・`reveal_path`・`open_with_system` | あり | あり（`read_from_clipboard_async` が増えた） | なし |
| GPUI の入口 | `gpui` を直接依存 | `use gpui_kit::*;`（gpui を直接足さない） | `use` を替える |

---

## 5. 棚卸し: GPUI Kit 0.13.0 の部品（`~/.cargo/registry/src/*/gpui-component-0.13.0`・`gpui-base-0.13.0` のソースで確認）

| 部品 | 有無と中身 | file-classifier と重なるとき | teraclaw での使い方 |
|---|---|---|---|
| 木 `Tree`／`TreeState`（gpui-base `tree.rs` 911 行） | ある。`TreeItem` は「子を持てばフォルダ」、全体を最初に渡す形、選択は 1 つ（`selected_index`）、`uniform_list` で仮想化、右クリックの状態あり | **file-classifier の `tree.rs` を使う**。理由: 遅延読み込み（展開したときに子を差し込む）、複数選択（⌘・⇧）、自然順、状態の復元がある。Kit の木では空のフォルダと未読み込みのフォルダを区別できない | 使わない |
| タブ `TabBar`／`Tab` | ある（`selected_index`・`prefix`・`suffix`・`context_menu`・`underline`・`pill`・`segmented` 等） | ― | C は自前のタブの帯（`chat.rs`）。見た目を揃えるため、D・E・F も同じ自前の帯を共通にして使う。F の Files ⇄ Git の切り替えには `segmented` が使える |
| エディタ `Editor`／`EditorState`（`EditorState = InputBaseState<EditorMode>`、本文は `ropey`） | ある。tree-sitter の色分け（機能 `tree-sitter-<言語>`、約 35 言語、全部は `tree-sitter-languages`）。`LanguageRegistry::register`・`register_parser_factory` で言語を足せる。syntect も選べる（機能 `syntect`）。検索・置換（⌘F の組み込みの帯、`searchable`）、折りたたみ、行番号、字下げの線、折り返し（`soft_wrap`）、括弧の自動の補完、読み取り専用、診断、行・範囲・余白の飾り | ― | D の本体（S4a） |
| エディタの字体・行間 | `Editor` は `Styled`。既定は Kit のテーマの `mono_font_family`・`mono_font_size`、行間 `relative(1.5)`。`.font_family()`・`.text_size()`・`.line_height()` で上書きできる | ― | R-031（S4c） |
| エディタのテーマ | `HighlightTheme { name, appearance, style: HighlightThemeStyle }`。doc に「Zed のテーマの形と互換」。`ThemeConfig.highlight` が Zed のテーマの `style` の部分に当たる。エディタは毎回の描画で `cx.theme().highlight_theme` を当てる | ― | R-028（S4c。§6） |
| 言語サーバーの口 | `EditorState::lsp_mut()` の `Lsp` に、補完・コードアクション・ホバー・定義・色・セマンティックトークン・インレイヒントの提供者（trait）を差す。型は `lsp-types` 0.97。プロセスの起動・JSON-RPC・文書の同期は**無い** | ― | S4e（クライアントは自作） |
| 「約 5 万行」の根拠 | `EditorState::new` の doc「単純な編集・表示が目的で、完全なコードエディタではない。約 5 万行まで」。README は「Tree-sitter の色分けと LSP で 20 万行で安定」。計測の根拠は書かれていない | ― | S4a で 5 万行を実測して上限を決める |
| 差分 `Diff`／`DiffState`（`diff/` 約 1 万行） | ある。読み取り専用、仮想化。外から渡した unified diff を解析（`DiffFile::parse`）。unified ⇄ split、変わらない行の折りたたみ、次・前の変更、行の選択（`selected_lines`）、Git の状態、競合の印の解決（`resolve_conflict`）、構文の色 | ― | S4b の差分のタブ。塊の「Revert」のボタンは飾りか見出しの行に自分で置く［推測］ |
| Markdown の表示 `TextView`／`TextViewState::markdown` | ある。読み取り専用。元の文と表示の位置の対応（`range_for_source`、`selected_source_range`）、`reveal_range`（位置へ送る） | ― | R-030 の切り替え（S4c） |
| 外部のエディタの土台 `text::editor_host` | ある。「外部のエディタが自分の文書モデルを持ち、Kit に `BlockNode` の木を渡すと、Kit が描いて、文字の位置（当たり判定・キャレット・IME の位置）を返す」 | ― | プレビューでの編集（R-030 の理想）を将来作るときの土台。S4 では使わない |
| 右クリックメニュー | `ContextMenuExt`（自前の描画）と `NativeMenu`（OS が描く。窓の外にはみ出せる。macOS・Windows・その他） | Kit を使う（S2 で決定済み） | 木・タブ・エディタの右クリック |
| ドラッグ＆ドロップ | GPUI の `on_drag`・`on_drop`・`drag_over`・`ExternalPaths`・`external_drag_payload`。Kit の `dock` にパネルのドラッグもある | file-classifier の判定の論理（`external_drop.rs`・`can_drop_files`）を写す | S4c |
| 分割 `h_resizable`／`v_resizable`（`ResizablePanelGroup`） | ある | ― | 使わない（S2 で境界を自前で作り、保存まで済んでいる）。Markdown の左右並べには使える |
| ドック `DockArea` | ある（Zed 風のパネルの配置・保存） | ― | 使わない（配置は layout.svg に固定） |
| ファイルの監視 | Kit は `notify` 9.0.0 に依存（テーマのフォルダの監視 `ThemeRegistry::watch_dir`） | ― | S4b で `notify` を直接使う（追加のビルドなし） |
| 端末 | 無い | ― | S4d で自作 |

---

## 6. テーマの読み込みの方針（R-028）

**確かめたこと**:

- `../matlab-themes`（非公開、MIT）: 原本は VS Code のテーマ `vscode/themes/LightMATLAB-color-theme.json`・`DarkMATLAB-color-theme.json`（`colors`・`tokenColors`・`semanticTokenColors` を持つ。セマンティックの色付けが有効）。Zed 用の `zed/MATLAB.json` は `scripts/build-zed.mjs`（355 行）が VS Code の TextMate のスコープと意味的トークンを Zed の構文のキーへ対応づけて生成した物（README）。
- `zed/MATLAB.json` は Zed のテーマの族の形（`name`・`author`・`themes[]`、各テーマは `name`・`appearance`・`style`）。`style` に 142 個のキー（`editor.*`・`terminal.ansi.*` を含む）と `syntax` に 48 個のキー（各 `{color, font_style, font_weight}`、色は `#rrggbbaa`）。
- `../vscode-theme-kind-colors` は、VS Code でテーマのライト／ダークに応じて `settings.json` の配色の上書きを書き込む拡張機能。テーマの定義そのものではなく、teraclaw には要らない。
- Kit の `HighlightThemeStyle` は Zed の `style` と同じキー名（`editor.background`・`editor.foreground`・`editor.active_line.background`・`editor.line_number`・`editor.active_line_number`・`editor.invisible`・`editor.gutter.background`・状態の色・`syntax`）。`deny_unknown_fields` は無く、知らないキーは捨てる。色は gpui の `Hsla` が `#rrggbbaa` の文字列から読める（`gpui-pre/src/color.rs` の `Deserialize`）。
- Kit の構文のキー（`SyntaxColors`、41 個）と MATLAB.json の差:
  - MATLAB.json にだけある: `comment.doc`、`function.builtin`、`function.call`、`function.method`、`function.method.call`、`function.special`、`module`、`namespace`、`type.builtin`、`variable.parameter`
  - Kit の `comment_doc` は serde の名前の付け替えが無く、JSON の `comment.doc` を読まない（読み込んだ後に `comment.doc` を手で移す）。
  - ほかの 9 個は、Kit の `style(name)` が「`.` を含む名前は親の名前で代用する」ので親の色で塗られる。`module`・`namespace` は親が無く、既定の文字の色になる。
  - 影響: LightMATLAB は該当のキーがすべて親と同じ色なので**差なし**。DarkMATLAB は `function.builtin`（#be8d64 → `function` の #a5ad77）、`type.builtin`（#8370be → `type` の #a5ad77）、`variable.parameter`（#ada793 → `variable` の #7dbab7d1）、`module`・`namespace`（#c0817c・#b595bc → 既定の文字の色）が変わる。

**方針（推奨）**:

1. 原本の形は **Zed 用の `MATLAB.json` を読む**。利用者のリポジトリが既に生成しており、Kit の形とほぼ同じなので、変換は「`themes[]` の各要素の `style` を `HighlightThemeStyle` として読み、`comment.doc` を移す」だけで済む［推測: 本体 100〜150 行＋テスト］。VS Code の JSON を直接読むには、`build-zed.mjs` のスコープの対応づけを Rust に移す必要があり、手間が数倍になる［推測］。
2. 読み込みは `teraclaw-editor`（GUI 非依存）で行い、変換の結果を単体テストする（MATLAB.json の写しをテストの入力にする。利用者のリポジトリは非公開なので、テストには必要な部分だけを抜き出した小さな JSON を置く）。
3. 画面への当て方: Kit の `ThemeConfig` の `highlight` に入れ、`Theme` の `light_theme`・`dark_theme` に LightMATLAB・DarkMATLAB を渡して、外観の切り替えに追従させる［推測。S4c の最初に確かめる］。
4. エディタ以外の色: `editor.background` 等はエディタに効く。窓全体の色（パネル・タブ等）を Zed のテーマから移すのは S6（カスタマイズ）に回す。端末の 16 色は `terminal.ansi.*` を S4d で使う。
5. 失われる 10 個のキー: S4c では親の色で代用し、差を PLAN に書く。直すなら (a) Kit の `SyntaxColors` にキーを足す提案を上流に出す、(b) エディタの色の割り当て（`HighlightStyleResolver`）を自前で持つ（Kit の `Editor` は毎回の描画でテーマの色を当て直すので、gpui-base の `Editor` を直接使う必要がある）。推奨は (a)。
6. テーマのファイルの場所は設定ファイルで指定する（既定は `~/.config/teraclaw/themes/`。`~/Github/matlab-themes/zed/MATLAB.json` を直接指してもよい）。変わったら読み直す（Kit の `ThemeRegistry::watch_dir` が使えるかは未確認）。

---

## 7. 依存の候補の比較

### 7.1 数え方

- 版・ライセンス・公開日は crates.io の API（`https://crates.io/api/v1/crates/<名前>`）で 2026-12-09 に確認。
- 「直接の依存」は crates.io の依存の一覧の normal の数（任意の依存を含む）。
- 「この Mac で増えるクレート」は、一時フォルダの空のクレートで `cargo generate-lockfile` → `cargo tree --target aarch64-apple-darwin -e normal` を取り、teraclaw の Cargo.lock（823 件）に同じ名前・同じ版が無いものを数えた。ビルドはしていない。ビルドの時間・バイナリの増分は**未計測**。

### 7.2 端末（E）

| 候補 | 版・ライセンス | 依存 | Windows・Linux | 判定 |
|---|---|---|---|---|
| **`alacritty_terminal`** | 0.26.0（2026-04-06）、Apache-2.0、rust-version 1.85 | 直接 17。この Mac で増えるのは 6（`alacritty_terminal`・`vte`・`rustix-openpty`・`signal-hook`・`home`・`cursor-icon`）。依存の総数は mac 34・Windows 44・Linux 35 | Unix（`rustix-openpty`）と Windows（`miow`・`windows-sys`、ConPTY）の PTY を持つ | **採用**。Zed と同じ端末の中身。PTY も含む |
| `portable-pty` | 0.9.0（2025-02-11）、MIT | 直接 15、増えるのは 3 | 対応 | 不要（alacritty_terminal の PTY で足りる）。gpui-terminal はこれを使う |
| `gpui-terminal`（[zortax/gpui-terminal](https://github.com/zortax/gpui-terminal)） | 0.1.0、MIT OR Apache-2.0、GitHub の最終更新 2026-07-30 | `gpui` 0.2.2・`alacritty_terminal` 0.25.1・`portable-pty`・`arboard`・`flume`・`ropey` | ― | **依存にはしない**（gpui 0.2.2 と gpui-pre は混ぜられない）。描画・キー入力の**手本として写して直す**。日本語入力なし |
| termy（[lassejlv/termy](https://github.com/lassejlv/termy)） | MIT、`gpui-kit =0.7.0` を使う端末アプリ | 自前の端末の中身（alacritty ではない）で大きい | ― | 参考のみ（Kit の上で端末を描く例） |
| tty7（[l0ng-ai/tty7](https://github.com/l0ng-ai/tty7)）、kiln（[MaxB-Coder/kiln](https://github.com/MaxB-Coder/kiln)） | Apache-2.0／MIT OR Apache-2.0。GPUI＋alacritty_terminal の端末アプリ | ― | ― | 参考のみ（GitHub の API で一覧を見ただけ。中身は未読） |
| Zed の `terminal`・`terminal_view` | GPL-3.0-or-later | ― | ― | **使わない・写さない**（teraclaw は MIT） |

- GitHub の検索（`gpui terminal alacritty`、2026-12-09）では、GPL-3.0・AGPL-3.0 のもの（tre-term、moth、termua）もある。写すときはライセンスを必ず確かめる。
- 作業量の見込み［推測］: コア 600〜900 行、画面 1,200〜1,800 行（gpui-terminal の主要 4 ファイル 2,731 行を写して直す＋日本語入力・選択）。

### 7.3 Git（F）

| 候補 | 版・ライセンス | 増えるクレート（この Mac） | バイナリ・ビルド時間 | 安全性 | Windows・Linux | 判定 |
|---|---|---|---|---|---|---|
| **`git` コマンド** | 利用者の git（この Mac は 2.54.0） | 0 | 増えない | `-C`・`--literal-pathspecs`・`GIT_TERMINAL_PROMPT=0`・`GIT_OPTIONAL_LOCKS=0`・`-c core.fsmonitor=false` を付ける。状態の取得は hooks を動かさない［git の仕様。今回は試していない］ | git の導入が要る（Windows は Git for Windows） | **採用**。file-classifier の `run_git` を写せる。出力の形（porcelain v2）は安定した仕様 |
| `gix`（gitoxide） | 0.91.0（2026-11-22）、MIT OR Apache-2.0、rust-version 1.95 | 59（`status`・`blob-diff`・`revision` の機能で） | 未計測（増える見込み） | Rust だけで、外のコマンドを動かさない | 対応 | 予備。`git` が無い環境を対象にするときに再検討 |
| `git2`（libgit2） | 0.21.0（2026-12-05）、MIT OR Apache-2.0 | 3（`git2`・`libgit2-sys`・`libz-sys`）。ただし C の libgit2 をビルドする | 未計測 | C のライブラリ（unsafe の境界） | 対応（C のコンパイラが要る） | 不採用 |

### 7.4 言語サーバー

| 候補 | 版・ライセンス | 増えるクレート | 判定 |
|---|---|---|---|
| **`lsp-types`** | 0.97.0（2024-06-04）、MIT | 0（Kit が同じ版を使っている） | **採用**（型） |
| **自前の JSON-RPC（スレッドで同期）** | ― | 0 | **採用**。Content-Length の枠組み＋ID の対応＋時間の上限で、数百行［推測］ |
| `lsp-server`（rust-analyzer の） | 0.10.0、MIT OR Apache-2.0 | 2（`lsp-server`・`crossbeam-channel`） | 予備。サーバー向けだが、`Message` の読み書きはクライアントでも使える |
| `async-lsp` | 0.2.4、MIT OR Apache-2.0 | 3（ただし非同期の実行環境が要る） | 不採用（S1 で非同期ランタイムを持ち込まない方針） |
| `tower-lsp` | 0.20.0（2023-08）、MIT OR Apache-2.0 | ― | 不採用（サーバー向け、更新が止まっている） |

作業量の見込み［推測］: コア 1,200〜1,800 行（テストを含む）、画面 300〜500 行。

### 7.5 そのほか

| 用途 | 候補 | 版・ライセンス | 増えるクレート | 判定 |
|---|---|---|---|---|
| ファイルの監視 | `notify` | 9.0.0（2026-11-21）、crates.io の表示は CC0-1.0 | 0（gpui-component が依存。アプリに組み込み済み） | **採用**（S4b）。範囲を絞る |
| 監視のまとめ | `notify-debouncer-full` | 0.8.0、MIT OR Apache-2.0 | 2 | 不採用（まとめ方は自前でコアに置き、単体テストする） |
| 差分 | `similar` | 2.7（gpui-component が依存。最新は 3.2.1）、Apache-2.0 | 0（2.7 を使えば） | **採用**（保存前の差分・塊の取り消し） |
| 差分 | `imara-diff` | 0.2.0、Apache-2.0 | 3 | 不採用 |
| ゴミ箱 | file-classifier の `move_to_trash`（NSFileManager） | ― | 0（`objc2-foundation` は既にある） | **採用**（macOS。移した先のパスを返すので取り消せる） |
| ゴミ箱 | `trash` | 5.4.0、MIT | mac 1・Windows 19・Linux 9（総数） | Windows・Linux の対応のときに足す。macOS では移した先のパスを返さない［推測。API を確かめる］ |
| ⌘P の走査 | `ignore` | 0.4.35、Unlicense OR MIT | Cargo.lock にあるがビルド時の依存の可能性［未確認］ | S4c で候補。`.gitignore` を守る走査 |
| あいまい一致 | 自前（部分列の一致の点数） | ― | 0 | 推奨（`nucleo-matcher` は MPL-2.0） |
| MATLAB の文法 | `tree-sitter-matlab`（[acristoffers/tree-sitter-matlab](https://github.com/acristoffers/tree-sitter-matlab)） | 1.3.4（2026-11-20）、MIT | 1〜2［推測］ | S4e で任意 |

---

## 8. 保存の安全策とファイルの監視の方針（PLAN §5、R-029）

| 項目 | 方針 | ステップ |
|---|---|---|
| 保存前の差分 | 毎回は出さない（Zed・VS Code と同じ操作感を保つ）。衝突したとき、または「Save with Diff…」で、基準と編集中の差を Kit の差分で見せる | S4a（衝突時）、S4c（コマンド） |
| 記録 | 保存の前の内容を `~/.config/teraclaw/history/` に残す（JSON Lines の索引＋本文）。数と大きさに上限 | S4a |
| 取り消し | 「Revert to Before Save」で直前の保存の前に戻す。戻すのも保存として記録する（戻しの戻しができる） | S4a |
| 外部の変更との衝突 | 開いたときの内容・更新時刻・大きさを基準に持ち、保存の直前に比べる。違えば書かない | S4a |
| 書き込み | 一時ファイル → sync → rename。権限を保つ。シンボリックリンクはリンク先へ。改行・BOM を保つ。UTF-8 でないファイルは読み取り専用 | S4a |
| 自動保存（R-029） | 既定は「フォーカスが外れたら」（§7 の決めること 5）。衝突中・読み取り専用・UTF-8 でないときは保存しない。続けての自動保存は記録を 1 つにまとめる | S4c |
| 監視 | 原則（principles.md）どおり範囲を絞る: 開いているフォルダの `.git/HEAD`・`.git/index`、開いているファイルのフォルダ、木で開いているフォルダだけ。再帰しない。自分の保存の出来事を除き、まとめて 1 回の取り直しにする。窓が前面に来たときにも確かめる。無操作時の CPU を足す前と後で測る | S4b |
| エージェントの変更の取り込み | gateway の差分は今は届かない（道具の結果の文字列だけ）。作業中のファイルと HEAD の差を「エージェントの変更」として扱い、塊ごとに戻せるようにする | S4b |

---

## 9. Markdown のソースとプレビューの切り替え（R-030）

- 実現方法（S4c）: 同じタブに `EditorState`（ソース）と `TextViewState::markdown`（プレビュー）を持ち、⌘⇧V（VS Code と同じキー）で切り替える。プレビューに切り替えるときは、ソースのカーソルの位置（バイト位置）を `RenderedText::range_for_source` で表示の位置に直し、`TextViewState::reveal_range` で送る。戻すときは、プレビューの上端に見えている段落の元の位置へカーソルを置く［逆向きの対応は `selected_source_range` 等で取れる見込み。未確認］。
- プレビューの更新: 編集中は `set_text` で入れ替える（解析は Kit が裏のスレッドで行う。S0 で確認）。数百ミリ秒まとめて入れ替える。
- 左右に並べる表示: 任意（分割の部品は Kit の `h_resizable` が使える）。スクロールの連動は上の対応で行う。
- **プレビューのまま編集（理想）**: S4 の対象外。Kit の `text::editor_host`（文書モデルは自分で持ち、Kit が描画と文字の位置・IME の位置を返す）で作れる見込みだが、編集の意味（段落・リスト・表の操作）を全部自作することになり、作業量が大きい［推測］。S4 の後に判断する（PLAN §7.3 の R-030 の備考どおり）。
- 数式・mermaid: S3 と同じく、Kit が描かない（S3-notes §5）。プレビューでも同じ。

---

## 10. 利用者に決めてもらうこと（選択肢と推奨）

| # | 論点 | 選択肢 | 推奨 |
|---|---|---|---|
| 1 | ステップの分け方 | (a) 5 つ（本書）、(b) PLAN の当初案の 2 つ（S4a: D・F、S4b: E・言語サーバー）、(c) 3 つ（D・F／Git・端末／言語サーバー） | (a)。各ステップが 1 回の実装で終わり、単独で使える |
| 2 | 順序 | (a) Files → Git → 使い心地 → 端末 → 言語サーバー、(b) 使い心地（テーマ等）を Git より先、(c) 端末を先 | (a)。エージェントの変更の確認を早く手に入れる |
| 3 | D のタブ | (a) Zed と同じく、シングルクリックは仮のタブ（次のシングルクリックで置き換わる）、(b) 開くたびに固定のタブ | (a)（Zed の操作感） |
| 4 | 保存の記録の保ち方 | 1 ファイルあたりの版の数・合計の大きさ・日数 | 1 ファイル直近 20 版、合計 200 MB、超えたら古いものから消す |
| 5 | 自動保存の既定 | しない／フォーカスが外れたら／N ミリ秒後 | フォーカスが外れたら（R-029 の不満への直接の対処。衝突中は保存しない） |
| 6 | テーマの原本 | (a) Zed 用の `MATLAB.json` を読む、(b) VS Code の JSON を読む | (a)。失われる 10 キーは上流への提案で直す |
| 7 | S4b の Git の操作の範囲 | (a) 表示＋塊の取り消しまで、(b) ステージ・commit・push まで | (a)。commit はエージェントか CLI に任せる。必要なら S4 の後に足す |
| 8 | 端末 | E にタブで複数を置くか／起動フォルダ | タブで複数。起動フォルダは F で選んでいるフォルダ → 無ければ選んでいる会話のプロジェクト |
| 9 | 言語サーバー | 最初に対応する言語、同時に動かす数 | Rust・Python・TypeScript／JavaScript。同時に 2 つまで、使わなくなって 10 分で止める。MATLAB は後 |
| 10 | Markdown | 切り替え／左右に並べる／両方 | 同じタブで ⌘⇧V の切り替えを主に、左右に並べるのは任意 |
| 11 | クレートの分け方 | (a) `teraclaw-files`・`teraclaw-editor`・`teraclaw-terminal` を分ける、(b) `teraclaw-editor` 1 つにまとめる | (a)。端末と言語サーバーの依存を、要らないクレートのテストに巻き込まない |
| 12 | 版 | (a) S4a〜S4e を 0.6.0〜0.10.0、S5 以降を繰り下げ、(b) S4 を 0.6.x にまとめる | (a)（versioning.md の「機能は MINOR」と合う） |
| 13 | エディタで色分けする言語 | 必要な分だけ／全部（`tree-sitter-languages`） | 使う言語だけ（Rust・Python・JS・TS・TSX・JSON・TOML・YAML・Markdown・Bash・HTML・CSS・SQL・Diff・Make 程度）。バイナリの大きさを測って決める |
| 14 | プロジェクト内の検索（⌘⇧F） | S4c に入れる／後に回す | 後に回す（Zed では日常で使う機能だが、走査と結果の画面で 1 ステップ分の作業になる）［推測］ |
| 15 | GPUI Kit の版 | S4 の間は `=0.13.0` のまま／途中で上げる | S4 の間は上げない（毎週 API が変わる）。S4 の後にまとめて上げ、計測し直す |

---

## 11. 確かめたことと、推測・未確認

### 11.1 確かめたこと（ソース・出典）

- file-classifier の行数・GPUI の使用の数・依存（`../file-classifier`、v1.15.0、`git log` 0917185）。`tree.rs`・`git_sync.rs`・`exec.rs`・`journal.rs`・`transfer.rs`・`external_drop.rs` は GPUI に依存しない。`fc-mac/src/drag.rs`・`icons.rs` は unsafe を局所で許可している。
- gpui 0.2.2 と gpui-pre 0.3.16 の API（`~/.cargo/registry/src/index.crates.io-*/gpui-0.2.2`・`gpui-pre-0.3.16`）: `uniform_list` 同じ、`FocusHandle::focus`・`Window::focus` に `cx` が増えた、`ExternalPaths` の中身が公開、`external_drag_payload`（`elements/div.rs` 664 行、macOS の `can_start_external_drag` が `true`）、`EntityInputHandler` のメソッドが増えた。
- GPUI Kit 0.13.0 の部品（§5 の表）。`EditorState` の doc の「約 5 万行」（`gpui-base/src/input/base/state.rs` 14761〜14762 行）と README の「20 万行」。言語の機能の一覧（`gpui-component` の Cargo.toml）。`LanguageRegistry::register`。`HighlightThemeStyle`・`SyntaxColors` のキー、`ThemeConfig.highlight`。`Editor` の字体・行間（`gpui-component/src/input/editor.rs`）。LSP の提供者の trait（`gpui-base/src/input/editor/lsp/`）。差分の API（`gpui-component/src/diff/`）。Markdown の `range_for_source`・`reveal_range`・`editor_host`。
- teraclaw の Cargo.lock に `notify` 9.0.0・`similar` 2.7.0・`lsp-types` 0.97.0・`ropey` 2.0.0-beta.1 があり、`notify`・`similar` は gpui-component が非任意で依存。
- matlab-themes の中身（§6）。MATLAB.json に `terminal.ansi.*` がある。
- crates.io の版・ライセンス・依存の数（§7、2026-12-09）。GitHub の API で gpui-terminal（Apache-2.0 と表示、Cargo.toml は MIT OR Apache-2.0、gpui 0.2.2）、termy（MIT、gpui-kit =0.7.0）、tty7（Apache-2.0）、kiln（MIT OR Apache-2.0）のライセンスと依存。gpui-terminal の主要 4 ファイルの行数と、日本語入力の実装が無いこと。
- この Mac の `git` は 2.54.0、`rust-analyzer` は `~/.cargo/bin` にある。pyright・typescript-language-server は PATH に無い。

### 11.2 推測・未確認

- **未確認（ビルドしていない）**: MATLAB.json を Kit の `HighlightThemeStyle` として実際に読めるか、`Theme::change` と自前の構文の色の関係、`tree-sitter-matlab` と Kit の tree-sitter 0.27 の組み合わせ、`alacritty_terminal` 0.26 と gpui-pre の同居（依存の版の衝突）、各依存のビルド時間とバイナリの増分、Kit の言語を増やしたときのバイナリの大きさ、5 万行を超えるファイルの編集の速さ、Kit のエディタで打った改行が LF になるか。
- **推測**: 各ステップの作業量（行数）、Git を使い心地より先にする価値の判断、`trash` クレートが macOS で移した先のパスを返さないこと、`git status` が hooks を動かさないこと、`core.fsmonitor` の危険、Zed の自動保存の設定の名前、プレビューでの編集の作業量、MATLAB の言語サーバーに MATLAB 本体が要ること、dev.to の記事（[Building a native terminal for AI coding agents in Rust + GPUI](https://dev.to/arthurj-dev/building-a-native-terminal-for-ai-coding-agents-in-rust-gpui-2bg4)）の内容は検索結果の抜粋だけで、本文は読めていない。
- **調べられなかったこと**: Web のページの本文の取得（取得の道具が使えなかった）。GitHub と crates.io は API で確かめた。

### 11.3 出典

- crates.io: [alacritty_terminal](https://crates.io/crates/alacritty_terminal)、[portable-pty](https://crates.io/crates/portable-pty)、[gix](https://crates.io/crates/gix)、[git2](https://crates.io/crates/git2)、[lsp-types](https://crates.io/crates/lsp-types)、[lsp-server](https://crates.io/crates/lsp-server)、[async-lsp](https://crates.io/crates/async-lsp)、[tower-lsp](https://crates.io/crates/tower-lsp)、[notify](https://crates.io/crates/notify)、[notify-debouncer-full](https://crates.io/crates/notify-debouncer-full)、[similar](https://crates.io/crates/similar)、[imara-diff](https://crates.io/crates/imara-diff)、[trash](https://crates.io/crates/trash)、[ignore](https://crates.io/crates/ignore)、[nucleo-matcher](https://crates.io/crates/nucleo-matcher)、[tree-sitter-matlab](https://crates.io/crates/tree-sitter-matlab)、[gpui-terminal](https://crates.io/crates/gpui-terminal)
- GitHub: [zortax/gpui-terminal](https://github.com/zortax/gpui-terminal)、[lassejlv/termy](https://github.com/lassejlv/termy)、[l0ng-ai/tty7](https://github.com/l0ng-ai/tty7)、[MaxB-Coder/kiln](https://github.com/MaxB-Coder/kiln)、[acristoffers/tree-sitter-matlab](https://github.com/acristoffers/tree-sitter-matlab)、Zed の端末のライセンス（[crates/terminal/Cargo.toml](https://github.com/zed-industries/zed/blob/main/crates/terminal/Cargo.toml)、docs/s0/gpui/notes.md §7 で確認済み）
- ローカル: `../file-classifier`、`../matlab-themes`、`../vscode-theme-kind-colors`、`~/.cargo/registry/src/index.crates.io-*/`（gpui-0.2.2、gpui-pre-0.3.16、gpui-pre-macos-0.3.16、gpui-base-0.13.0、gpui-component-0.13.0）

---

## 12. 他のプロジェクトにも役立つ気づき（PLAN §12 の候補）

- gpui-pre 0.3.16 には外へのドラッグの API（`external_drag_payload`）がある。gpui 0.2 で AppKit を呼んで自作していた処理（file-classifier の `drag.rs`）は要らなくなった（macOS だけ実装）。
- GPUI Kit の構文の色は Zed のテーマの `style` と同じ形で、Zed 用のテーマ JSON をほぼそのまま読める。ただし Kit に無い構文のキー（`function.method`・`type.builtin`・`variable.parameter` 等）は親のキーで塗られ、`comment.doc` は名前の付け替えが無く読まれない。
- 依存を足す前に、対象のアプリの Cargo.lock を見ると、既に別の依存が引き込んでいてビルドが増えないものがある（teraclaw では `notify`・`similar`・`lsp-types`）。空のクレートで `cargo generate-lockfile` → `cargo tree --target ...` を取り、Cargo.lock と名前・版で突き合わせれば、ビルドせずに増えるクレートの数が分かる。
