# S4f の記録（エディタ系の画面の共有クレートへの切り出し）

- 日付: 2026-12-13。実装・版上げ（v0.11.0）・commit・push はサブエージェント（親の許可）。親が `tests/host.rs` 5 件と `tests/independence.rs` 4 件を手元で流し直して全件合格。CI の確認・署名・入れ替えは親が行う
- 決定: Q24（利用者の承認、2026-12-13「進めてください」）。時期は S4e の直後（S4f）、粒度はエディタ・Markdown・差分・テーマの画面を 1 つのクレートにまとめる、置き場所は teraclaw のワークスペースのまま（別のリポジトリは作らない。crates.io にも公開しない）。**AI による入力補完をどこに置くかは未決**（PLAN §9.2 Q26）
- 要望: R-048（エディタ系を teranote でも使える独立したクレートに）
- 表記: ［実測］＝この記録の作成時に試験で確かめた。［未確認］＝確かめていない。［推測］＝確かめていない見込み
- teranote のアプリは作っていない。別のホストは試験（`tests/host.rs`）と最小の例（`examples/mini_host.rs`）だけ

## 1. 作ったもの・移したもの

| 場所 | 中身 |
|---|---|
| `crates/teraclaw-editor-ui/`（新しいクレート。`members` に追加、GUI を含むので `default-members` には入れない。`publish = false`） | エディタ系の画面の共有クレート。依存は GPUI Kit と teraclaw の GUI 非依存のコア（`teraclaw-editor`・`teraclaw-files`・`teraclaw-lsp`）だけ |
| `src/editor.rs`（← `teraclaw-app/src/app/editor.rs`） | `EditorPanel`: タブ（仮のタブ・固定）、安全な保存と衝突の帯、保存の取り消し、自動保存、Markdown のソース ⇄ プレビュー（スクロールの往復を含む）、差分のタブ |
| `src/diff_view.rs`（← `app/diff_view.rs`） | `DiffView`: HEAD と作業ツリーの差分、塊ごとの取り消しと ⌘Z |
| `src/theme.rs`（← `app/editor_theme.rs`） | Zed 形式のテーマを Kit の構文の色へ（外観の切り替えに追従）、`EditorStyle`（字体・行間） |
| `src/languages.rs`（← `app/languages.rs`） | MATLAB の文法の登録 |
| `src/lsp_bridge.rs`（← `app/lsp_bridge.rs`） | `LspHub`: 言語サーバーと Kit のエディタの接続（フォルダの許可の判定はコアの `Manager` のまま） |
| `src/lib.rs`（新規） | 公開 API の入口: 再エクスポート、`metrics`（タブの帯の高さ・字の大きさ）、アクション `ToggleMarkdownPreview`・`Undo`、`key_bindings()`、`init(cx)`。ホストが同じ版のコアの型を使えるよう `teraclaw_editor`・`teraclaw_lsp` も再エクスポート |
| `tests/host.rs`（新規） | 別のホストからの再利用の試験 5 件（§3） |
| `tests/independence.rs`（新規） | 依存グラフ・複製・ソースの検査 4 件（§3） |
| `examples/mini_host.rs`（新規） | 開発者向けの最小の利用例（§4） |
| `crates/teraclaw-app` | 移した 5 ファイルを削除（`git mv`）。`app/mod.rs` で共有クレートのモジュールを再エクスポート（`editor`・`lsp_bridge`・`editor_theme`＝`theme`、`ToggleMarkdownPreview`・`Undo`）し、他のモジュールは `super::editor` 等のまま使う。起動時の `languages::register_extra_languages()` を `teraclaw_editor_ui::init(cx)` に、⌘⇧V・差分の ⌘Z の割り当てを共有クレートの `key_bindings()` に。`chrome.rs` の `TAB_H`・`TEXT`・`TEXT_SMALL` は共有クレートの `metrics` を再エクスポート。`workspace.rs` は共有クレートの `OpenTabs` を ui-state の `SavedEditor`（`teraclaw-core`）へ写す。`Cargo.toml` から Kit の tree-sitter の機能と `tree-sitter`・`tree-sitter-matlab` を共有クレートへ移した（機能は Cargo の統合でアプリにも効く） |
| `.github/workflows/build-macos.yml` | GUI のクレートの試験に `-p teraclaw-editor-ui` を足し、GUI を含まない試験から除いた |

- 移したファイルは中身を書き換えず、`use super::…`（アプリの中の参照）を共有クレートの中の参照に直し、ホストが状態を読む口（読むだけ）を足しただけ。複製は残していない（`tests/independence.rs` の `app_keeps_no_copy_of_the_moved_views` で検査）
- 移した既存の試験 21 件（Markdown のプレビューのスクロール 5・言語サーバー 6（フォルダの許可を含む）・差分 3・テーマ 3・MATLAB 2・開く指定と帯の選択 2）は削らず、共有クレートの試験として流れる。アプリの試験はその分だけ減った（49 → 28）

## 2. 設計の決定

- **アプリの型に依存しない境界**: 移す前の `editor.rs` が依存していたアプリの部品は 4 つだけだった（`teraclaw_core::ui_state::{SavedEditor, SavedEditorTab}`、`chrome` の寸法 3 つ、アクション `ToggleMarkdownPreview`・`Undo`）。それぞれ次のようにした
  - タブの並びの保存: 共有クレートの `OpenTabs`/`OpenTab`（パスと仮のタブかどうか）を返し、保存の形（ui-state の JSON）はホストが決める。teraclaw は `SavedEditor` へ写す（保存の形は変えていない）
  - 寸法: 共有クレートの `metrics` に移し、アプリの `chrome` はそれを再エクスポート（値は同じ。複製しない）
  - アクション: 共有クレートが定義し（名前空間 `teraclaw_editor_ui`）、アプリは再エクスポートして同じ型を ⌘Z（B の一覧・F の木）と Edit › Undo にも使う。差分のタブで Edit › Undo を選んだときにタブへ届く振る舞いは変わらない。JSON のキーマップは使っていないので名前空間の変更の影響は無い［ソースで確認］
- **ホストとの境界は必要最小限**（lib.rs の冒頭に一覧）: ホストから渡すのは、開くファイル、保存の記録の置き場所（`History`。`None` なら保存しない）、字体・自動保存の方式、言語サーバー（つながなければ使わない）、監視の知らせ、木での移動・削除。部品からホストへは `EditorEvent`（タブの変化・知らせ・差分のタブがファイルを書いた）だけ。ファイルへの書き込みは保存・自動保存・塊の取り消しとその取り消しだけで、どれも `teraclaw_editor` の安全な保存を通る。OS 固有の操作（ゴミ箱・Finder）は部品に入れていない（木はアプリ側）
- **状態を読む口**（試験とホストのため。何も変えない）: `EditorPanel::active_path`・`active_text`・`active_is_dirty`・`is_showing_markdown_preview`・`active_banner`、`DiffView::hunk_count`・`message`・`is_busy`
- **言語サーバーのフォルダの許可**（Q25）はコア（`teraclaw-lsp` の `Manager`）と `LspHub` の中にあり、移しても判定の場所・順は変わらない。許可の確認の窓（「Allow Until Quit」）も `EditorPanel::language_server_clicked` のまま
- **画面の文言は英語のまま**（R-042）。移しただけで文言は変えていない
- 共有クレートの名前は `teraclaw-editor-ui`（コアの `teraclaw-editor` と区別する）。`TERACLAW_STAT` の記録の書式と、確認用の環境変数を読むのはアプリのまま（共有クレートは環境変数を読まない）

## 3. 試験の結果

（§5 に実行したコマンドと結果の行）

### 3.1 別のホストからの再利用（`tests/host.rs`）

結合試験は外のクレートとしてビルドされ、公開 API しか使えない。teraclaw の会話・横断管理・gateway・端末・`teraclaw-core` は使わない。データは一時フォルダの架空のファイルと、架空の作者で commit した一時の Git リポジトリだけ（利用者の Git の設定・フックは読まない: `GIT_CONFIG_GLOBAL=/dev/null`・`core.hooksPath=/dev/null`）。窓は GPUI の試験用の窓（画面に出ない。合成の入力を利用者の窓へ送らない）。

| 試験 | 確かめること |
|---|---|
| `host_opens_edits_and_saves_and_keeps_conflict_protection` | 開く（本文・言語 Rust）→ 編集 → 保存（ディスクに反映、記録のフォルダができる）→ 外で書き換えてから保存すると上書きせず衝突の帯 |
| `host_autosaves_when_the_window_is_deactivated` | 自動保存（窓が裏に回ったら）でディスクに反映 |
| `host_toggles_the_markdown_preview_and_back` | Markdown のプレビュー ⇄ ソース。本文は変わらず、変更ありにならない |
| `host_installs_a_theme_that_follows_the_appearance` | 架空のテーマの族（HostLight／HostDark）を入れ、ダーク ⇄ ライトで構文の色のテーマと地の色が替わる |
| `host_reverts_a_git_hunk_and_undoes_it` | 2 か所を変えたファイルの差分（塊 2 つ）→ 1 つ目を取り消す（ディスクの該当行だけ戻る）→ ⌘Z と同じ処理で元に戻る |

### 3.2 依存グラフの検査（`tests/independence.rs`）

| 試験 | 確かめること |
|---|---|
| `shared_ui_crate_reaches_no_conversation_gateway_terminal_or_app_crate` | `cargo metadata --locked` の解決結果を、通常とビルドの依存（`[dev-dependencies]` は除く）で全 OS についてたどり、`teraclaw-core`・`-zeroclaw`・`-cli`・`-terminal`・`-mac`・`-app`・`alacritty_terminal`・`keyring`・`tungstenite`・`ureq` が無く、teraclaw のクレートは `teraclaw-editor`・`-files`・`-lsp` だけであること |
| `teraclaw_app_uses_the_shared_ui_crate` | アプリの依存グラフに共有クレートがある |
| `app_keeps_no_copy_of_the_moved_views` | アプリに移したファイルが無く、`EditorPanel`・`DiffView`・`LspHub`・`EditorStyle`・`register_extra_languages` を定義していない |
| `sources_do_not_reach_into_host_crates` | 共有クレートのソース（試験を除く）が `teraclaw_core` 等を参照しない |

既存の検査（`teraclaw-terminal/tests/independence.rs`・`teraclaw-lsp/tests/independence.rs`、移した `lsp_bridge.rs` の `bridge_depends_only_on_kit_and_lsp_core`、アプリの `terminal_view.rs` の検査）はそのまま残した。

## 4. 開発者向けの使い方

```bash
cargo test -p teraclaw-editor-ui                        # 共有クレートの試験（別のホスト 5・依存グラフ 4・移した既存の試験）
cargo test -p teraclaw-editor-ui --test host            # 別のホストからの再利用の試験だけ
cargo test -p teraclaw-editor-ui --test independence    # 依存グラフの検査だけ
cargo run -p teraclaw-editor-ui --example mini_host -- <ファイル> [--diff]   # 最小のホスト（窓が開く）
```

別のホストからの最小の使い方（`examples/mini_host.rs` の要点）:

```rust
gpui_kit::application().run(move |cx| {
    gpui_kit::init(cx);
    teraclaw_editor_ui::init(cx);                         // MATLAB の色分けと ⌘⇧V・差分の ⌘Z
    teraclaw_editor_ui::theme::install(&theme_pair, cx);  // Zed 形式のテーマ（無ければ Kit の既定）
    gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
        let panel = cx.new(|cx| EditorPanel::new(Some(History::new(dir)), false, None, None, window, cx));
        panel.update(cx, |p, cx| p.open_file(path, root, false, true, window, cx));
        panel
    })
    .detach_and_log_err(cx);
});
```

- 別のリポジトリ（teranote 等）からは git で参照する（例: `teraclaw-editor-ui = { git = "https://github.com/ikotera/teraclaw", tag = "v0.11.0" }`）。同じリポジトリの `teraclaw-editor`・`-files`・`-lsp` も一緒に取られる［タグの公開後に、使い捨ての利用側で `cargo metadata`・`cargo tree` を確かめる（結果は親への報告。このリポジトリには残さない）］
- `rust-toolchain.toml`（1.100.1）と `gpui-kit =0.13.0` の固定はホスト側でもそろえる必要がある［推測］
- 言語サーバーを使うなら、ホストが `LspHub::new(config, None, log, true, cx)` を作って `EditorPanel::set_lsp` でつなぐ。許可していないフォルダでは起動しない（許可は G の表記を押したときと同じ `language_server_clicked`、またはホストが確認した上で `LspHub::allow_folder`）

## 5. 実行した試験（2026-12-13、この Mac。手元は対象を絞った試験だけ）

ロードアベレージ 14〜48 の高負荷（別のセッションのビルドと重なった）。cargo は build-queue のラッパー経由、`-j 4`。

| コマンド | 結果［実測］ |
|---|---|
| `cargo check -p teraclaw-editor-ui --all-targets`・`cargo check -p teraclaw-app --all-targets` | 警告 0 |
| `cargo test -p teraclaw-editor-ui` | 単体 `test result: ok. 21 passed; 0 failed`、`tests/host.rs` `ok. 5 passed; 0 failed`、`tests/independence.rs` `ok. 4 passed; 0 failed`（例 `mini_host` もビルド）。最初のビルドは試験用の機能つきの GPUI で 28 分 |
| `cargo test -p teraclaw-app` | `test result: ok. 28 passed; 0 failed`（移す前の 49 件から移した 21 件を引いた数） |
| `cargo clippy -p teraclaw-editor-ui -p teraclaw-app --all-targets -- -D warnings` | 1 回目は `tests/host.rs` の不要な寿命の指定 1 件で失敗 → 直して `Finished`（警告 0） |
| 直した後の `cargo test -p teraclaw-editor-ui --test host --test independence` | `ok. 5 passed`・`ok. 4 passed` |
| 依存グラフの検査が働くことの確認（RED）: 共有クレートに `teraclaw-core` への依存を一時的に足して `--test independence` | `shared_ui_crate_reaches_no_conversation_gateway_terminal_or_app_crate ... FAILED`（`teraclaw-editor-ui must not depend on teraclaw-core (directly or transitively)`）。`Cargo.toml`・`Cargo.lock` は元に戻した |

- `Cargo.lock` の変化は追加だけ（`teraclaw-editor-ui` の項と、アプリの依存の並びの付け替え。既存の版は不変）
- 新しく書いた `tests/host.rs`・`tests/independence.rs`・`examples/mini_host.rs` は `rustfmt --edition 2024` で整形した。移したファイルは整形していない（移す前から `cargo fmt` の差があるため。HANDOFF §4）

## 6. 未完・未確認

- 全体の試験・全体の clippy・リリースビルド・`.app` は手元で流していない（Actions の `build-macos.yml`。親が流す）
- 前面の窓での見た目と操作（エディタ・差分・Markdown・テーマ・言語サーバーの G の表記）は、移す前と同じはずだが確かめていない［未確認］。コードの振る舞いは変えていない（参照の付け替えと、読むだけの口の追加だけ）
- `examples/mini_host.rs` はビルドだけ確かめ、窓を開いて動かしてはいない（合成の入力を利用者の窓に送らない方針。手で試すときは上のコマンド）［未確認］
- 別のリポジトリから git で参照してビルドすることは試していない［未確認］
- AI による入力補完の置き場所（Q26）は未決。teranote のアプリそのもの、ファイルの木（F）・端末の画面（E）の切り出しは対象外（木はゴミ箱・Finder 等の OS 固有の操作と結び付いているため、今回は移していない）
- バイナリの大きさ・メモリの変化は計測していない（リリースビルドが要る。移しただけなので変化は小さい見込み［推測］）
