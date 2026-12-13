//! エディタ系の画面の共有クレート（S4f。R-048・Q24）。
//!
//! teraclaw の D（エディタ）の画面の部品を、teraclaw のアプリから切り出したもの。teranote など別の
//! ホストのアプリからも、同じ部品を git で参照して使う（crates.io には公開しない）。
//!
//! - [`editor::EditorPanel`]: エディタのタブ（仮のタブ・固定、変更ありの印、閉じるときの確認）、GPUI Kit の
//!   エディタ、安全な保存（外部の変更との衝突の帯）、保存の取り消し、自動保存、Markdown のソース ⇄
//!   プレビュー（⌘⇧V）、差分のタブ
//! - [`diff_view::DiffView`]: HEAD と作業ツリーの差分、塊ごとの「Revert Hunk」と ⌘Z での取り消し
//! - [`theme`]: Zed 形式のテーマ（LightMATLAB / DarkMATLAB 等）を Kit の構文の色へ入れる。字体・行間
//! - [`languages`]: Kit に無い言語（MATLAB）の色分けの登録
//! - [`lsp_bridge::LspHub`]: 言語サーバー（`teraclaw-lsp`）と Kit のエディタの接続。**許可していない
//!   フォルダでは起動しない**（判定はコアの `Manager`。許可は [`lsp_bridge::LspHub::allow_folder`]）
//!
//! 依存は GPUI Kit と、teraclaw の GUI 非依存のコア（`teraclaw-editor`・`teraclaw-files`・`teraclaw-lsp`）
//! だけ。会話・横断管理・gateway・端末・`teraclaw-core`・`teraclaw-app` には通常の依存でも推移的な依存でも
//! 依存しない（`tests/independence.rs` で `cargo metadata` の依存グラフを検査する）。
//!
//! ホストとの境界（必要最小限）:
//! - ホストからこの部品へ: 開くファイル（[`editor::EditorPanel::open_file`]・`open_diff`）、保存の記録の
//!   置き場所（`teraclaw_editor::History`。`None` なら記録しない）、字体・自動保存の方式
//!   （[`editor::EditorPanel::configure`]）、言語サーバー（[`editor::EditorPanel::set_lsp`]。使わないなら
//!   つながない）、ファイルの監視の知らせ（`on_fs_changed`）、木での移動・削除（`on_paths_moved`・
//!   `on_paths_removed`）
//! - この部品からホストへ: [`editor::EditorEvent`]（タブの変化・知らせ・差分のタブがファイルを書いた）。
//!   ファイルへの書き込みは、保存・自動保存・塊の取り消しとその取り消しだけで、どれも
//!   `teraclaw_editor` の安全な保存（衝突の検出・記録・一時ファイル → rename）を通る
//! - 画面の文言は英語（R-042）。ログは `log` を有効にしたときだけ標準エラーに `TERACLAW_STAT …` で出す
//!
//! 最小の使い方は `examples/mini_host.rs`、別のホストからの試験は `tests/host.rs`。

pub mod diff_view;
pub mod editor;
pub mod languages;
pub mod lsp_bridge;
pub mod theme;

// `actions!` の展開は `gpui` の名前を使うので、Kit の再エクスポートをまとめて取り込む
use gpui_kit::*;

// ホストが同じ版のコアの型（保存の記録 `History`・テーマの組 `ThemePair`・自動保存の方式・言語サーバーの
// 設定）を使えるように、コアのクレートも再エクスポートする
pub use teraclaw_editor;
pub use teraclaw_lsp;

pub use diff_view::{DiffView, DiffViewEvent};
pub use editor::{EditorEvent, EditorPanel, EditorStatus, OpenTab, OpenTabs};
pub use lsp_bridge::{LspHub, LspHubEvent};
pub use theme::EditorStyle;

/// 部品の寸法（ホストの他の区画とそろえるため公開する）。
pub mod metrics {
    /// タブの帯の高さ。
    pub const TAB_H: f32 = 32.0;
    /// 本文の字の大きさ（macOS の標準 13pt）と、補助の字の大きさ。
    pub const TEXT: f32 = 13.0;
    pub const TEXT_SMALL: f32 = 11.0;
}

actions!(
    teraclaw_editor_ui,
    [
        /// Markdown のソース ⇄ プレビュー（`EditorPanel` の文脈。⌘⇧V）。
        ToggleMarkdownPreview,
        /// 取り消し。差分のタブ（`DiffView` の文脈）では直前の「Revert Hunk」を戻す。ホストは同じ
        /// アクションを自分の区画の取り消し（⌘Z・Edit › Undo）にも使ってよい
        Undo,
    ]
);

/// この部品の文脈（`EditorPanel`・`DiffView`）のキーの割り当て。ホストは [`init`] で入れるか、自分の
/// 割り当てに混ぜる。
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        // S4b: 差分のタブでは ⌘Z が直前の「Revert Hunk」を戻す
        KeyBinding::new("cmd-z", Undo, Some("DiffView")),
        // S4c: ⌘⇧V（Markdown のソース ⇄ プレビュー。VS Code と同じ）
        KeyBinding::new("cmd-shift-v", ToggleMarkdownPreview, Some("EditorPanel")),
    ]
}

/// ホストが起動時に 1 回呼ぶ（`gpui_kit::init` の後）: Kit に無い言語（MATLAB）の登録と、この部品の
/// キーの割り当て。テーマは別に [`theme::install`] で入れる。
pub fn init(cx: &mut App) {
    languages::register_extra_languages();
    cx.bind_keys(key_bindings());
}
