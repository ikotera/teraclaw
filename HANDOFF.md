# teraclaw 引き継ぎ書

- 更新日: 2026-12-13（S4f の実装の時点で冒頭・§1〜§4 を更新。S4e の実装の時点の更新、S4d の実装の時点、2026-12-10・S4c 完了の時点の追記を含む）。2026-12-08 版（計画だけの時期）は全面的に置き換えた
- **S4c.1（2026-12-10、サブエージェントが実装。版上げ・commit・push・入れ替えは親が行う）**: WISHLIST の「プレビューモードがスクロールしない」を R-046 として修正済み（原因は `TextView` の要素側の `scrollable` の欠落。[S4c1-notes](docs/steps/S4c1-notes.md)）。変更は `editor.rs`・`teraclaw-app/Cargo.toml`（dev-dependency）・`Cargo.lock`（追加のみ）・PLAN・docs。版は v0.8.1 の候補。S4d とは混ぜていない。
- **S4d（2026-12-13、完了・v0.9.0）**: commit `b30f24d`。GitHub Actions の実行 48999090934 で全試験に合格し、署名を確かめ直して `/Applications` へ配備済み（親の確認）。E ターミナルを実装（[S4d-notes](docs/steps/S4d-notes.md)）。新しいクレート `crates/teraclaw-terminal`（`alacritty_terminal` 0.26.0）、画面は `terminal_view.rs`・`terminal_panel.rs`。WISHLIST の teranote の要望を R-048 として転記し、設計の制約（端末・エディタのコアと端末の画面を teraclaw の他の部分に依存させない。試験で検査）と S4f・Q24 に割り当てた。`build-macos.yml` に GUI のクレートの試験と全体の clippy を足した（上の実行で通過）。**前面の窓での確認（vim・less・htop・claude・本物の IME）とアプリの計測は未実施**（S4d-notes §5・§7）
- **S4e（2026-12-13、サブエージェントが実装。版上げ・commit・push・CI・署名・入れ替えは親が行う。版は v0.10.0 の候補）**: 言語サーバーによる補完・診断と MATLAB の色分け（[S4e-notes](docs/steps/S4e-notes.md)）。新しいクレート `crates/teraclaw-lsp`（自作のクライアント。スレッドと同期の入出力、`lsp-types` 0.97）、接続は `teraclaw-app` の `lsp_bridge.rs`、MATLAB は `languages.rs`（`tree-sitter-matlab` 1.3.4）と `teraclaw-editor/src/matlab_highlights.scm`。導入済みの rust-analyzer・basedpyright・vtsls（いずれも Zed の導入分を読むだけで使う）で 4 言語の補完・診断を確かめた。**公開前の安全確認で、許可していないフォルダでは言語サーバーを起動しないようにした**（Q25 決定。G の「… language server blocked」を押し、フォルダと危険の確認の上でアプリを終えるまで許可。全言語・全経路で起動の前と起動の直前に判定、境界は実体のパス。許可していなくても編集と MATLAB の色分けは使える。teraclaw は通信を遮断せず隔離もしない。S4e-notes §2.2）。**clippy・全体の試験・リリースビルドは手元で流していない（Actions で確かめる）。前面の窓での確認、アプリの計測、ワークスペースの信頼の仕組み（Q25）は未実施**（S4e-notes §6）
- **S4e の配備（親）**: v0.10.0。GitHub Actions の実行 49069356063 で合格し、アプリと CLI を配備済み（親の確認）
- **S4f（2026-12-13、v0.11.0。サブエージェントが実装・版上げ・commit・push。親が別のホストの試験と依存グラフの検査を流し直して合格。CI の確認・署名・入れ替えは親）**: Q24 の決定（利用者の承認「進めてください」）に従い、エディタ・Markdown・差分・テーマ・言語サーバーの接続の画面を、ワークスペースの中の共有クレート `crates/teraclaw-editor-ui` へ `git mv` で移した（別のリポジトリ・crates.io の公開はしない。[S4f-notes](docs/steps/S4f-notes.md)）。アプリは再エクスポートして公開 API を使う。別のホストからの再利用の試験（`tests/host.rs`）・依存グラフの検査（`tests/independence.rs`）・最小の例（`examples/mini_host.rs`）を足した。**AI による入力補完の置き場所は未決（PLAN の Q26）**。全体の試験・全体の clippy・リリースビルドは手元で流していない（Actions）
- 次にやること: v0.11.0 の Actions の確認と入れ替え（親）。その後 S5（0.12.0。着手時に Q21 を確認）。S4c〜S4f の前面の窓での確認（各 notes）も残っている
- 読み順: この文書 → [PLAN.md](PLAN.md)（唯一の正本）→ [WISHLIST.md](WISHLIST.md) → [S4f-notes](docs/steps/S4f-notes.md) → [S4e-notes](docs/steps/S4e-notes.md) → [docs/steps/S4-plan.md](docs/steps/S4-plan.md) → [S4d-notes](docs/steps/S4d-notes.md) → [S4c-notes](docs/steps/S4c-notes.md)・[S4b-notes](docs/steps/S4b-notes.md)・[S4a-notes](docs/steps/S4a-notes.md)（実装済みの部品）。必要に応じて [S3-notes](docs/steps/S3-notes.md)
- 食い違ったら PLAN.md が優先。「現状」の項（プロセス・ディスク・負荷）は 2026-12-10 12:19〜12:22 JST の時点の値で、**再開時に必ず確かめ直す**

## 1. 現状（確認済みの事実）

- リポジトリ: `ikotera/teraclaw`（2026-12-12 以降は公開。MIT OR Apache-2.0。重いビルド・全体の試験は Actions の `build-macos.yml`）、ローカル `~/Github/teraclaw`、`main`。S4f の着手時の HEAD は `649a4f1`（v0.10.0、S4e。作業ツリーは clean）。S4e の着手時の HEAD は `b30f24d`（v0.9.0、S4d。作業ツリーは clean）。S4d の着手時の HEAD は `6686a52`（v0.8.1 の後、CI の追加）。2026-12-10 の更新の直前の HEAD は `ef4f852`（v0.7.0、タグ `v0.7.0`）で、作業ツリーは clean だった
- 完了: S0〜S4e（v0.10.0。S4e は Actions の実行 49069356063、S4d は 48999090934 で合格）。S0〜S4c の内訳（S0 計測、S1 コア、S2 横断管理、S2.1 英語化、S3 会話、S3.1 承認の全文、S3.2 キーチェーン、S3.3 証明書署名、S4a 木とエディタ、S4b Git と差分、S4c テーマ・自動保存・Markdown・ファイル操作・⌘P）。S4c の版上げ・commit・push・`/Applications` の入れ替えは、実装したサブエージェントではなく指揮役が行う（この文書の更新時点では未実施。`git log` で確かめる）
- 入れ替え済み: `/Applications/teraclaw.app` と CLI は v0.10.0（親の配備）
- 12:19〜12:22 の Mac: ディスク空き 16〜17 GB。負荷（load average）は 12:22 に 39 と高かった（他のセッションのビルド等の可能性。未調査）。zeroclaw gateway は `pgrep` で見えなかった

## 2. 決定事項（再質問しない）

- 技術: **Rust のみ**。GUI は GPUI＋GPUI Kit（`gpui-kit =0.13.0`、固定する GPUI は `gpui-pre 0.3.16`）。`rust-toolchain.toml` で 1.100.1 に固定（このリポジトリだけ）。将来 Windows・Linux でも使うので OS 固有の処理は `teraclaw-mac` 等に閉じ込める。Swift・Web 技術は使わない
- 言語: **画面の文言はすべて英語**（R-042。メニュー・CLI の出力も）。文書・コメントは日本語
- 日本語 IME: 利用者が S0・S2 のときに確認して問題なし。S3 以降の入力欄（送信の Return・変換中の Return）の実操作は未確認
- 配置: layout.svg の A〜G、「標準タイトルバーの下にタブを置く」位置は利用者承認済み（信号機と同じ段には上げない）
- ステップの分け方（Q20、**推奨をすべて承認済み**）: S4a ファイルの木とエディタの基本（済）／S4b Git と差分（済）／S4c 使い心地（済、v0.8.0）／S4d 端末（v0.9.0）／S4e 言語サーバー（v0.10.0）。S4f（共有クレートへの切り出し。Q24）は 0.11.0 で、S5 以降は 0.12.0〜0.16.0 に繰り下げ済み
  - 自動保存の既定は「フォーカスが外れたら」、Git は表示と塊の取り消しまで（ステージ・commit・push は入れない）、保存の記録は 1 ファイル 20 版・合計 200 MB、D のタブは Zed と同じ仮のタブ、端末はタブで複数、言語サーバーは Rust・Python・TS/JS から同時に 2 つまで（使わなくなって 10 分で止める）
- R-045（定期ジョブの GUI。gateway の cron＋launchd＋cron）は **S5** に割り当て済み。システムのジョブの変更範囲（Q21）は未決で、S5 の着手時に利用者へ確認する（S4c〜S4e では扱わない）

### S4c で作ったもの（S4-plan §3.3、PLAN §8.2・§8.4。詳細は S4c-notes）

- 下の 3 項は着手前の計画。結果: テーマの外観への追従は確かめた（アプリの中の `Theme::change`）。Kit に無い構文キーは 10 個ではなく 9 個。⌘⇧F は後回しのまま
- テーマを使うには、`~/.config/teraclaw/themes/` に `MATLAB.json` を置くか、`settings.json` の `editor.theme_file` で指す（利用者の本番の設定は触っていない）。無いと起動のたびに知らせの帯が出る

- テーマ LightMATLAB / DarkMATLAB: 原本は `../matlab-themes/zed/MATLAB.json`（Zed 形式を読む案。S4-plan §6）。Kit の構文キーに無い 10 個は親の色で代用され、DarkMATLAB で一部の色が変わる点を PLAN に書く。**「Kit の `Theme` に渡せば外観の切り替えに追従する」は推測で、最初に確かめる**
- 字体・行間（`Editor` の `.font_family`／`.text_size`／`.line_height` で上書き）。自動保存（衝突・UTF-8 でない・読み取り専用では保存しない。続けての自動保存は記録を 1 つにまとめる）。Markdown のソース⇄プレビュー（⌘⇧V。プレビューでの編集は対象外）。木でのファイル操作（新規・名前の変更・ゴミ箱・移動、⌘Z。計画 → 記録 → 実行 → 取り消し）。⌘P
- ⌘⇧F（プロジェクト内検索）は後回しの推奨（S4-plan §10 の 14）。ファイル操作の部品の候補は file-classifier の `fc-core` の `exec.rs`・`journal.rs`・`transfer.rs`、`fc-mac` の `move_to_trash`（S4-plan §3.3、PLAN §8.5）

## 3. 実装の地図

- S4f: エディタ系の画面は共有クレート `teraclaw-editor-ui`（`members` だけ。GUI を含むので `default-members` には入れない）。`editor.rs`（`EditorPanel`）・`diff_view.rs`（`DiffView`）・`theme.rs`（旧 `editor_theme.rs`）・`languages.rs`・`lsp_bridge.rs`（`LspHub`）をアプリから移した。依存は GPUI Kit と `teraclaw-editor`・`-files`・`-lsp` だけ（`tests/independence.rs` が `cargo metadata` で検査）。アプリは `app/mod.rs` で `editor`・`lsp_bridge`・`editor_theme`（＝`theme`）・`ToggleMarkdownPreview`・`Undo` を再エクスポートし、`teraclaw_editor_ui::init(cx)` で MATLAB の登録と ⌘⇧V・差分の ⌘Z を入れる。タブの並びは共有クレートの `OpenTabs` を `workspace.rs` で ui-state の `SavedEditor` へ写す
- ワークスペース（`Cargo.toml`）: `members` は `teraclaw-core`・`-zeroclaw`・`-cli`・`-files`・`-editor`・`-app`。`default-members` は GUI の `teraclaw-app` を**除く** 5 つ（素の `cargo test` は GUI をビルドしない）。S4c で `teraclaw-mac`（ゴミ箱）、S4d で `teraclaw-terminal`（端末のコア）、S4e で `teraclaw-lsp`（言語サーバーのクライアントのコア）を足し、`members`・`default-members` の両方に入れた。計画にある `teraclaw-hermes` はまだ無い
- 主なもの（詳細は各ステップの記録）:
  - `teraclaw-core`: モデル、共通の窓口 `Backend`、状態機械、集計、認証情報の保管の trait（`keyring` 3.6.3）、`SecretString`
  - `teraclaw-zeroclaw`: gateway の REST・WebSocket・ペアリング（同期の `ureq`＋`tungstenite`）
  - `teraclaw-files`: 木の状態、フォルダのタブ、`.gitignore`、`git.rs`（git の読み取り）、`watch.rs`（監視の範囲）、`ops.rs`（ファイル操作と取り消し、記録は `file-ops/journal.jsonl`）、`fuzzy.rs`・`scan.rs`（⌘P）
  - `teraclaw-editor`: 読み込みの判定、安全な保存、保存の記録と取り消し（`history.rs`）、`hunks.rs`（塊の取り消し）、`theme.rs`・`config.rs`（`settings.json` の `editor`）・`autosave.rs`・`markdown.rs`
  - `teraclaw-mac`: ゴミ箱（`NSFileManager`）
  - `teraclaw-terminal`（S4d）: PTY・端末の状態（alacritty_terminal）・描画用の写し・キー → バイト列・貼り付け・配色・出力によるホストの操作をしない方針。teraclaw の他のクレートに依存させない（R-048。`tests/independence.rs`）。本物の PTY の試験は `/bin/sh` を一時フォルダで起動する。画面は `teraclaw-app` の `terminal_view.rs`（GPUI Kit と `teraclaw-terminal` だけに依存）と `terminal_panel.rs`
  - `teraclaw-lsp`（S4e）: フォルダの許可（`Manager::allow_folder`・`untrusted_folder`、判定は `ensure`・`start_or_queue`・`launch`、境界は `spec::real_path`。許可を飛ばす設定は作らない。試験も同じ口で許可する）、Content-Length の枠組み・位置の変換（UTF-8／UTF-16 ⇄ 文字の桁）・URI・拡張子と根のフォルダ・コマンドの探し方（ワークスペースの中は探さない）・`settings.json` の `lsp`・1 つのサーバーのプロセスと送受信（`client.rs`）・同時に 2 つまでと 10 分の停止（`manager.rs`）。teraclaw の他のクレートと GUI に依存させない（R-048。`tests/independence.rs`）。偽のサーバーは `tests/fixtures/fake_lsp.py`（Python の標準ライブラリだけ）。本物のサーバーの試験は `cargo test -p teraclaw-lsp --test real_servers -- --ignored --nocapture`（導入済みのサーバーが要る。Actions では流さない）。画面との接続は `lsp_bridge.rs`（S4f で `teraclaw-editor-ui` へ移した。GPUI Kit と `teraclaw-lsp` だけに依存。GPUI の試験の実行器のため、試験では出来事を取りに行く形 `wake=false`）
  - `teraclaw-app`: `src/app/` に `chat`・`files`・`sessions`・`workspace`・`watcher`・`gateway_auth`・`settings`（確認用の環境変数の一覧）・`terminal_view`・`terminal_panel` など。`editor`・`diff_view` 等は S4f で `teraclaw-editor-ui` へ移した
- ファイルの木・安全な保存・履歴・差分・監視は**既存実装を読んで再利用する**（作り直さない）。S4c のファイル操作・自動保存は S4a の `save`（`SaveMode`、記録の種類）を通す
- file-classifier（`../file-classifier`、MIT、利用者のリポジトリ）は木の状態・記録・`run_git`・パニックの記録を流用済みで、今後も使える。ただし GPUI の版が違う（file-classifier は `gpui 0.2`、teraclaw は `gpui-pre 0.3.16`）ので画面の部品は丸ごとコピーせず、Kit に同じ部品があればそちらを優先する（S4-plan §4.1）

## 4. コマンド

```bash
cargo test                                  # GUI を含まない（コア・CLI・files・editor・zeroclaw）
cargo test -p teraclaw-app                  # GUI のクレート
cargo test -p teraclaw-editor-ui            # エディタ系の画面の共有クレート（S4f。移した試験・別のホスト・依存グラフ）
cargo run -p teraclaw-editor-ui --example mini_host -- <ファイル> [--diff]  # 最小のホスト（窓が開く）
cargo test -p teraclaw-lsp                  # 言語サーバーのコア（偽のサーバーとの往復を含む。python3 が要る）
cargo test -p teraclaw-lsp --test real_servers -- --ignored --nocapture  # 導入済みの本物のサーバーとの往復（S4e。手元だけ）
TERACLAW_LSP=0 target/release/teraclaw      # 言語サーバーを使わずに起動
cargo clippy --all-targets
cargo clippy -p teraclaw-app --all-targets
cargo build -p teraclaw-app --release -j 4  # リリースビルド（並列は 4。ビルドを並行させない）
TERACLAW_DEMO=1 target/release/teraclaw     # デモのデータで起動。gateway に繋がない
scripts/bundle.sh                           # dist/teraclaw.app を作る
scripts/bundle.sh --install                 # 作って /Applications に入れる（起動中なら終了させて置換）
scripts/bump_version.sh minor               # 版を上げて commit・タグ（S4d 完了時に v0.9.0）
python3 -I scripts/s4a_check.py flows       # shots / measure もある
python3 -I scripts/s4b_check.py flows       # shots / measure もある（実際の usage はスクリプトで確認）
python3 -I scripts/s4c_check.py flows       # shots <出力先> / measure もある
cargo test -p teraclaw-terminal             # 端末のコア（本物の PTY の往復を含む。/bin/sh・一時フォルダ）
cargo test -p teraclaw-terminal --test pty_roundtrip -- --ignored --nocapture measure   # 端末のコアの計測
# 端末を開いた状態で起動（利用者のシェルの設定を読ませない確認用）
TERACLAW_DEMO=1 TERACLAW_TERMINAL_SHELL=/bin/sh TERACLAW_UI_TERMINAL_OPEN=1 target/release/teraclaw
```

- 手元は対象を絞った試験だけ（`-p` を付ける）。全体の試験・リリースビルド・`.app` は Actions（`build-macos.yml`）。`cargo fmt -p teraclaw-app` は触っていない `editor.rs` まで整形するので使わない（ファイルを指定して `rustfmt --edition 2024`。`mod.rs` を指定すると子のモジュールまで整形される）
- 最新の検証（S4f、2026-12-13、サブエージェント）: `cargo test -p teraclaw-editor-ui` 30 件（単体 21・別のホスト 5・依存グラフ 4）、`cargo test -p teraclaw-app` 28 件、`cargo clippy -p teraclaw-editor-ui -p teraclaw-app --all-targets -- -D warnings` 警告 0。全体の `cargo test`・全体の clippy・リリースビルドは手元で流していない（Actions）
- その前の検証（S4d、2026-12-13、サブエージェント）: `cargo test -p teraclaw-terminal` 43 件（3 回連続）、`cargo test -p teraclaw-app` 41 件、clippy は `-D warnings` で GUI のクレート・既定の対象とも警告 0。全体の `cargo test` は手元で流していない（Actions）

- 最新の検証（S4c。親のレビューで保留の後、実装したサブエージェントが 2026-12-10 15 時台に実行。指揮役の流し直しは未）: `cargo test` 235 件＋`cargo test -p teraclaw-app` 29 件＝264 件が通過（ignored 1）、clippy は両方とも警告 0、`s4c_check.py flows` 全件 ok
- その前の検証（S4b。親が 2026-12-10 に再実行）: `cargo test` 190 件＋`cargo test -p teraclaw-app` 25 件＝215 件が通過、clippy は両方とも警告 0。画面は親が確認した。**クリック・キーの実操作は未確認**（S4b-notes §9 に利用者に試してもらう手順がある）

## 5. 認証・署名

- gateway のトークンは macOS のキーチェーン（`keyring` 3.6.3）。service は `com.ikotera.teraclaw`、account は gateway の URL。優先順位は 環境変数 `TERACLAW_ZEROCLAW_TOKEN` → キーチェーン → 未設定。**Finder から起動して「未設定」と出るのは失効ではない**（環境変数が無く、まだ保存していないだけ）
- ペアリング: GUI の「Pair with Gateway…」か `teraclaw-cli pair`。コードは 6 桁ではなく 32 字程度の英数字。**実際の値を変換せず、`<` `>` を付けずに貼る**。コード・トークンを会話に貼らせない・保存しない・記録に書かない
- 署名: ad-hoc 署名だと版を上げるたびにキーチェーンの許可が聞かれる。personal-assistant の既存の対策を S3.3 で流用し、`scripts/bundle.sh` は既存の「Apple Development」証明書を自動選択する（`TERACLAW_SIGN_IDENTITY` で指定可。無ければ ad-hoc）。**証明書は新規作成していない**。共通知識は knowledge-base の「証明書署名によるキーチェーン許可の保持」と、dotfiles の `shared-references/dev/{stack-selection.md,templates/scripts/bundle.sh}` に反映済み
- 版を上げた後に許可ダイアログが出ないことは、利用者から未報告。**解決したとは断定しない**

## 6. gateway（ZeroClaw フォーク）

- フォーク `~/Github/zeroclaw`（`main`、タグ `ikotera-v0.8.0`、本家は 0.9.0）、実行ファイルは `~/.local/bin/zeroclaw`。承認の要求に引数の全文 `arguments` と `arguments_truncated`（64 KB で切る）を足し、秘密らしいキーの値は伏せる。`arguments_summary` は互換のため残した。旧い gateway では要約と警告のまま
- gateway は `zeroclaw gateway start`、`127.0.0.1:42617`。利用者の日常設定は `~/.zeroclaw/`
- フォークに変更を足すなら、そちらのリポジトリの規約（`AGENTS.md`・PLAN）を先に読む。本家の `master` は触らない。runtime の `relay::local_dial_tests` 2 件が既知の失敗（変更前から。現在の不具合とは断定しない）
- 2026-12-08 の旧引き継ぎにあった gateway 側の未実施項目（スキルの変更の自動 commit＝旧 Q-b、持ち出し用の非公開リポジトリ `ikotera/teraclaw-home` の作成と `~/.zeroclaw` の push＝旧 Q-c。利用者は承認済み）は、**現状を確認していない**。着手するなら `../zeroclaw/PLAN.md` と `../zeroclaw/docs/ikotera/usage.md` で状態を見てから（teraclaw 本体の S4c〜とは無関係）。push 前に `scripts/ikotera-home.sh check` で秘密情報が無いことを確かめる
- 比較の基準の計測値（この Mac: M1、8 コア、メモリ 8 GB）: ZeroClaw gateway 待機中 約 15.6 MB、Hermes gateway 約 620〜740 MB、Hermes デスクトップ版の画面 約 1.2 GB・流し込み中 CPU 約 70%。比較は `vmmap --summary` の Physical footprint で行う（RSS は圧縮メモリで小さく出る）

## 7. 安全上の注意（必ず守る）

- ファイルの保存・塊の取り消しの試験は**一時フォルダの試験用リポジトリだけ**。本物のリポジトリを書き換えない。利用者のファイル・本番の config・キーチェーンに試験で触れない（デモ＋一時の設定フォルダ＋別のキーチェーンの service を使う）
- gateway への実依頼: 記憶の既存の行（`user_msg` 等）が上書きされた前例がある。S3 の試験で増えた記憶 3 件は利用者の指示で削除済み（残りは当時 4 件）。**今後勝手に消さない**。生きている gateway へ設定・DB 全体の復元をしない。ペアリング試験は隔離した設定＋別ポート＋偽の gateway を優先し、実物を使ったら自分が作った端末の登録だけを片づける。**利用者の gateway の起動・停止は、依頼がない限りしない**
- ビルド: グローバルの build-queue（`~/.local/bin/cargo` のラッパー）で 1 本ずつ。回避しない。`-j 4`。メモリは 8 GB。ディスク空きを確かめ、勝手に掃除しない
  - 過去に他セッションのビルドと重なって高負荷になり、gateway が 2 回止まった（因果は未確定）。リリースビルドの出力が 1 回消えた（原因未確定。当時容量不足だったとは断定できない）。ビルド前に負荷（`uptime`）・空き・プロセスを確かめ、別プロジェクトのビルドは止めない
- 画面の確認は合成のキー・マウスを送らず、環境変数＋アプリ内のタイマーで行う
- 確認スクリプトの固定 sleep は高負荷で落ちる（`s4a_check.py flows` が 1〜2 件落ち、3 回目で全件 ok。原因は未確定）。**次に直す候補**
- 委任したサブエージェントの作業が S4a で 2 回中断した（S4b の開始前に S4a のテスト補完は成功）。子が止まったら報告を信じず `git status`・テスト・clippy を自分で流す

## 8. 既知の未確認・制限

- S4c のファイル操作は、親のレビューで保留の後に直した（予定の記録の先書きと同期、上書きしない rename、完了の無い操作は取り消さない。S4c-notes §3.1）。`ops.rs` を直すときは、この順と「普通の rename に戻さない」を崩さない
- S4c: プレビューを開いたときにカーソルの段落まで送る処理は、隠れた窓では効かず（GPUI が表示の同期を止める）、前面では未確認。裏の窓ではフォーカスの出来事が来ないため、「フォーカスが外れたら」の自動保存は同じ関数を直接呼んで確かめた。キー・ドラッグ・OS の確認の窓・本物のゴミ箱は未確認（S4c-notes §9）。DarkMATLAB は 3 キーと `module`・`namespace` で Zed と色が違う。⌘P の窓を開いたままだと無操作の CPU が 10 秒で 0.08〜0.14 秒。`cargo fmt --check` は S4c で触っていない `teraclaw-zeroclaw/tests/transcript_recordings.rs` で差が出る（既存）

- S4b: 未追跡・削除・バイナリ・巨大な差分は理由を表示するだけで塊の取り消しはできない。監視は再帰せず最大 400 か所。深い未展開フォルダの新しい変更は手動更新（↻・⌘R）か窓が前面に戻ったときに反映。狭い窓で塊の行の「Revert Hunk」が右端で切れる。前面での定常 CPU・スクロールは未計測
- 数式・mermaid は未対応（R-023 は未達）、通知・Dock のバッジなし、画像の添付・会話ごとのモデル変更の API なし
- 窓を 820×560 にすると描画が止まった現象は、後で 9 回試して再現しなかった。**解決とは断定できない**
- S3.2 のペアリング・Finder 起動での再接続、S2〜S4b の実操作（ドラッグ・右クリック・⌘F 等）は利用者による確認が残っている
- 計測値（S4b、裏の窓・デモ）: メモリ 93.8 MB（ピーク 100.3 MB）、無操作の CPU 0.0 秒/10 秒、`git status`（追跡 2,364 ファイル）0.03〜0.08 秒、アプリ内の更新 155〜158 ms。MB と MiB が混ざるので、数値の根拠は元の notes を優先（S4b-notes §5、PLAN §11.2）

## 9. 再開の手順

1. `git status`・`git log -1`・`git fetch` で `main` が `origin/main` と一致するか確かめる
2. `uptime`・`df -h /`・`pgrep -fl zeroclaw`・`pgrep -fl teraclaw` で負荷・空き・プロセスを確かめる（ビルドの前に）
3. WISHLIST.md の `git diff` と、PLAN §7.3 に最後に転記した後の `git log -p -- WISHLIST.md` を見て、利用者が足した要望を拾う
4. S4d を PLAN §8.2・S4-plan に従って着手。版を上げる前に `git diff --cached --stat` で PLAN.md が入っていることを確かめる

## 10. PLAN.md の整合について（大規模な修正はしていない）

- 冒頭「状態」の行は継ぎ足しの結果、古い記述（「次は S1」等）が残っていたので、今回 1 行だけ現状に直した
- §13 変更履歴の並びは日付順になっていない（S4b・S4a・S4 分割が S3 系より上、S2 系が下）。内容の誤りではない
- §8.4 の各ステップの詳細は新しいものが上（S4b → S4a → S3.3 …）。S4b の「確認」は、サブエージェントの報告と親の再実行が混ざった書き方なので、数値の正は本書 §4 の最新検証
- 要望一覧 §7.3 の R-012・R-017・R-024・R-041・R-028〜R-031 は S4 全体が終わっていないため「計画済」のまま（S4a・S4b の完了分も反映していない）。S4e の完了時にまとめて整合させる予定だったが、S4e の実装の時点でも状態の列は変えず、備考に S4e の結果だけ足した（前面の窓での確認の後に、親か利用者が「完了」にするか決める）
- §12 の「候補」は未 distill。今回は knowledge-base への大規模な distill はしていない
