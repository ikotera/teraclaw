//! 横断管理の画面の起動時の設定（環境変数）。どれも省略できる。
//!
//! 接続:
//! - `TERACLAW_ZEROCLAW_URL`    : gateway の接続先（既定 `http://127.0.0.1:42617`）
//! - `TERACLAW_ZEROCLAW_TOKEN`  : ベアラートークンの上書き（環境変数の値は保存しない）
//! - `TERACLAW_KEYCHAIN_SERVICE`: OS の資格情報保管庫のサービス名（試験用）
//! - `TERACLAW_CONFIG_DIR`      : 設定フォルダ（既定 `~/.config/teraclaw`。projects.json・archive.json・ui-state.json）
//! - `TERACLAW_DEMO=1`          : gateway に繋がず、偽のバックエンド（3 プロジェクト×1,000 件）を使う
//! - `TERACLAW_DEMO_QUOTA=0`    : デモで枠の残量を「未対応」にする
//! - `TERACLAW_DEMO_ARCHIVED=N` : デモで最初の N 件をアーカイブに入れておく（保存しない）
//!
//! 画面の初期状態（合成イベントを使わずに確かめるため）:
//! - `TERACLAW_UI_PAIR_DIALOG=1` : 起動時にペアリングのダイアログを表示
//! - `TERACLAW_UI_SORT=updated|project`
//! - `TERACLAW_UI_FILTER=all|running|approval|error|archived`
//! - `TERACLAW_UI_QUERY=文字`   : 検索欄に入れておく
//! - `TERACLAW_UI_SELECT=N`     : 一覧の N 行目（0 から、見出しを除く）を選ぶ
//! - `TERACLAW_UI_APPEARANCE=light|dark` : OS の外観に従わず固定する
//! - `TERACLAW_UI_WINDOW=幅x高さ` : 窓の大きさ（保存した大きさより優先）
//! - `TERACLAW_UI_LAYOUT=left=300,chat=380,right=200,overview=0.3,editor=0.6` : 境界の位置
//! - `TERACLAW_BACKGROUND=1`    : 窓を前面に出さずに開く（利用者の作業を妨げない確認用）
//!
//! 会話（C チャット）の初期状態と自動の操作（合成イベントを使わずに確かめるため）:
//! - `TERACLAW_UI_OPEN=0,1,2`   : 一覧の N 行目（0 から、見出しを除く）の会話をタブで開く
//! - `TERACLAW_UI_ACTIVE_TAB=N` : 選ぶタブ（既定は最後に開いたもの）
//! - `TERACLAW_UI_NEW_CHAT=1`   : 新しい会話のタブを開く（`TERACLAW_UI_NEW_PROJECT=名前` でプロジェクト）
//! - `TERACLAW_UI_SEND=文`      : 選んだタブで依頼を送る（新しい会話のタブなら接続してから）
//! - `TERACLAW_UI_DRAFT=文`     : 選んだタブの入力欄に書いておく
//! - `TERACLAW_UI_AUTO_APPROVE=approve|always|deny` : 承認の要求に自動で答える（既定は答えない＝カードで止まる）
//! - `TERACLAW_UI_ABORT_AFTER=秒` : 依頼を送ってからその秒数で取り消す
//! - `TERACLAW_UI_EXPAND_TOOLS=1` : 道具の呼び出しを開いた状態で出す
//! - `TERACLAW_UI_SCROLL=top|approval` : 開いた後に先頭・承認のカードへ移る（既定は末尾）
//! - `TERACLAW_UI_RESTORE_TABS=0` : 保存したタブを復元しない
//! - `TERACLAW_UI_CHAT_AUTOSCROLL=秒` : その秒数の後に会話を自動でスクロールして計測する
//! - `TERACLAW_LOG_FRAMES=1`    : 受け取った出来事の種類（本文なし）を標準エラーに出す
//! - `TERACLAW_DEMO_STREAM_CPS=300`・`TERACLAW_DEMO_SKIP_APPROVAL=1` : デモの台本の流し込みの速さ・承認を飛ばす
//! - `TERACLAW_DEMO_SUMMARY_ONLY=1` : デモの承認の要求を古い gateway の形（要約だけ）で出す
//!
//! F の Files と D のエディタ（S4a。合成イベントを使わずに確かめるため）:
//! - `TERACLAW_UI_FILES_OPEN=/path/a,/path/b` : 開くフォルダのタブ（保存したタブより優先）
//! - `TERACLAW_UI_FILES_ACTIVE=N`  : 選ぶフォルダのタブ
//! - `TERACLAW_UI_FILES_EXPAND=src,src/app` : 選んだタブで展開するフォルダ（ルートからの相対）
//! - `TERACLAW_UI_FILES_SELECT=src/main.rs` : 選んだタブで選ぶ項目（ルートからの相対）
//! - `TERACLAW_UI_FILES_HIDE=1`    : 隠し項目と .gitignore の対象を出さない（既定は薄く出す）
//! - `TERACLAW_UI_FILES_MODE=git`  : F を Git の表示にする
//! - `TERACLAW_UI_RESTORE_FILES=0` : 保存した F と D のタブを復元しない
//! - `TERACLAW_UI_EDITOR_OPEN=a.rs,b.md` : 固定のタブで開くファイル（絶対パスか、選んだフォルダのタブからの相対）
//! - `TERACLAW_UI_EDITOR_PREVIEW=c.py` : 仮のタブで開くファイル
//! - `TERACLAW_UI_EDITOR_ACTIVE=N` : 選ぶエディタのタブ
//! - `TERACLAW_UI_EDITOR_CURSOR=行:桁` : 選んだタブのカーソル（1 から）
//! - `TERACLAW_UI_EDITOR_INSERT=文` : 選んだタブのカーソルの位置に文字を入れる（`\n` は改行）
//! - `TERACLAW_UI_EDITOR_ENTER_AFTER=秒` : その秒数の後に、選んだタブで GPUI Kit の Enter のアクションを
//!   1 回送る（Return キーと同じ処理。OS の合成イベントではない。打った改行の形を確かめるため）
//! - `TERACLAW_UI_EDITOR_SAVE_AFTER=秒` : その秒数の後に選んだタブを保存する（⌘S と同じ）
//! - `TERACLAW_UI_EDITOR_RESOLVE=overwrite|reload|cancel`・`TERACLAW_UI_EDITOR_RESOLVE_AFTER=秒` :
//!   衝突の帯が出たら、その秒数の後にその選択肢を押す
//! - `TERACLAW_UI_EDITOR_REVERT_AFTER=秒` : その秒数の後に Revert Last Save を行う（確認は出さない）
//! - `TERACLAW_UI_EDITOR_CHECK_AFTER=秒` : その秒数の後に外部の変更を調べる（窓が前面に戻ったときと同じ）
//! - `TERACLAW_UI_EDITOR_CLOSE_AFTER=秒` : その秒数の後に選んだタブを閉じる（変更があれば確認を出す）
//! - `TERACLAW_UI_FOCUS=editor|files` : 起動後にフォーカスを置く区画
//! - `TERACLAW_EDITOR_LOG=1`       : 開く・保存・取り消しの結果を標準エラーに `TERACLAW_STAT` で出す（本文は出さない）
//!
//! Git と差分（S4b。合成イベントを使わずに確かめるため）:
//! - `TERACLAW_GIT_LOG=1`          : Git の取り直し・監視・差分のタブ・塊の取り消しの結果を `TERACLAW_STAT` で出す
//! - `TERACLAW_GIT_WATCH=0`        : ファイルの監視をしない（手動の更新と、窓が前面に戻ったときの確認だけ）
//! - `TERACLAW_UI_DIFF_OPEN=a.rs`  : 差分のタブで開くファイル（絶対パスか、選んだフォルダのタブからの相対）
//! - `TERACLAW_UI_DIFF_ORIG=b.rs`  : その名前の変更の元（HEAD の側をこのパスで読む）
//! - `TERACLAW_UI_DIFF_OPEN_AFTER=秒` : 差分のタブをその秒数の後に開く（既定は起動時。エディタのタブの
//!   自動の編集を先に済ませるため）
//! - `TERACLAW_UI_DIFF_SPLIT=1`    : 差分を左右に並べて出す
//! - `TERACLAW_UI_DIFF_ASK=N`・`TERACLAW_UI_DIFF_ASK_AFTER=秒` : その秒数の後に N 番目（0 から）の塊の
//!   「Revert Hunk」を押したときと同じ確認の帯を出す（書かない）
//! - `TERACLAW_UI_DIFF_REVERT=N`・`TERACLAW_UI_DIFF_REVERT_AFTER=秒` : その秒数の後に N 番目の塊を取り消す
//!   （確認の帯の「Revert Hunk」を押したのと同じ）
//! - `TERACLAW_UI_DIFF_UNDO_AFTER=秒` : その秒数の後に、差分のタブで ⌘Z と同じ取り消しを行う
//!
//! エディタの使い心地（S4c。合成イベントを使わずに確かめるため）:
//! - 設定ファイル `設定フォルダ/settings.json` の `editor`（テーマ・字体・行間・自動保存。
//!   `teraclaw_editor::config`）。試験は `TERACLAW_CONFIG_DIR` で一時フォルダを指す
//! - `TERACLAW_UI_APPEARANCE_SWITCH=light|dark`・`_AFTER=秒` : その秒数の後に外観を切り替える
//!   （OS の外観が変わったときに呼ばれる `Theme::change` と同じ関数を呼ぶ。OS の設定は変えない）
//! - `TERACLAW_UI_EDITOR_BLUR_AFTER=秒,秒,…` : その秒数ごとに、エディタにフォーカスを置いてから外す
//!   （ほかの区画を押したのと同じ。自動保存の「フォーカスが外れたら」の確認）
//! - `TERACLAW_UI_EDITOR_DEACTIVATE_AFTER=秒,秒,…` : その秒数ごとに、窓が裏に回ったときの自動保存を行う
//! - `TERACLAW_UI_EDITOR_COMPLETE_AFTER=秒` : その秒数の後に、選んだタブのカーソルの位置で補完を求める（S4e。
//!   結果の数は `TERACLAW_EDITOR_LOG=1` の `lsp_completion` に出る）
//! - `TERACLAW_UI_EDITOR_TYPE=文`・`_TYPE_AFTER=秒`（`|` で区切ると、`_TYPE_EVERY` 秒ごとに順に入れる）:
//!   選んだタブのカーソルの位置に文字を入れる（Kit の `insert`。合成のキーではない）
//! - `TERACLAW_UI_MD_TOGGLE_AFTER=秒,秒,…` : その秒数ごとに ⌘⇧V（ソース ⇄ プレビュー）を行う
//! - `TERACLAW_UI_FILES_OPS=操作;操作;…`・`_OPS_AFTER=秒`・`_OPS_EVERY=秒` : 木のファイル操作を順に行う。
//!   操作は `new_file:フォルダ/名前`・`new_folder:フォルダ/名前`・`rename:パス=新しい名前`・
//!   `move:パス>移す先のフォルダ`・`trash:パス`・`undo`・`rename_open:パス`（入力欄を開くだけ）
//!   （パスは選んだフォルダのタブからの相対。
//!   名前の入力は行の中の入力欄に値を入れて Return と同じ確定を行う。ゴミ箱の確認は自動で承ける）
//! - `TERACLAW_TRASH_DIR=フォルダ` : ゴミ箱の代わりにこのフォルダへ移す（試験で利用者のゴミ箱を使わない）
//! - `TERACLAW_UI_FINDER_QUERY=文字`・`_AFTER=秒`・`_OPEN=N` : ⌘P を開いて文字を入れ、N 番目を開く
//!
//! E ターミナル（S4d。合成イベントを使わずに確かめるため）:
//! - `TERACLAW_TERMINAL_SHELL=/bin/sh -i` : 起動するシェル（絶対パス＋引数。既定は利用者のログインシェル
//!   `$SHELL -l`）。確認では利用者のシェルの設定を読ませないために使う
//! - `TERACLAW_UI_TERMINAL_OPEN=N` : 起動後に N 個の端末をタブで開く（既定 0。起動時はシェルを起動しない）
//! - `TERACLAW_UI_TERMINAL_INPUT=文`・`_INPUT_AFTER=秒` : その秒数の後に、選んでいる端末へ文字を送る
//!   （`\n` は改行。打った文字と同じ経路。OS の合成イベントではない）
//! - `TERACLAW_UI_FOCUS=terminal` : 起動後に端末へフォーカスを置く
//!
//! 計測:
//! - `TERACLAW_LSP=0`         : 言語サーバー（補完・診断。S4e）を使わない（設定ファイルの `lsp.enabled` より優先）
//! - `TERACLAW_MEASURE=1`、`TERACLAW_LAUNCH_NS` : 初回描画までの時間を標準エラーに `TERACLAW_STAT` で出す
//! - `TERACLAW_UI_AUTOSCROLL=秒` : その秒数の後に B の一覧を自動でスクロールし、フレームの間隔と
//!   1 フレームの CPU の仕事を記録する（`TERACLAW_RUN_SECS` 秒、既定 8）
//! - `TERACLAW_QUIT_SECS=秒`   : その秒数で自分で終了する
//! - `TERACLAW_NO_APP_NAP=1`   : App Nap を止める
//! - `TERACLAW_FETCH_FOREGROUND=1` : 窓が裏でも前面と同じ間隔（5 秒）で取り直す（前面の取得の
//!   負荷を、窓を前面に出さずに測るため）

use teraclaw_core::SortOrder;
use teraclaw_core::listing::ListFacet;
use teraclaw_core::ui_state::PaneLayout;

/// 外観の固定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub demo: bool,
    pub demo_quota: bool,
    pub demo_archived: usize,
    pub sort: Option<SortOrder>,
    pub facet: Option<ListFacet>,
    pub query: Option<String>,
    pub select: Option<usize>,
    pub appearance: Option<Appearance>,
    pub window: Option<(f32, f32)>,
    pub layout: Vec<(String, f32)>,
    pub background: bool,
    pub measure: bool,
    pub launch_ns: Option<u128>,
    pub autoscroll_after: Option<f64>,
    pub run_secs: f64,
    pub quit_secs: Option<f64>,
    pub no_app_nap: bool,
    pub fetch_foreground: bool,
    pub chat: ChatSettings,
    pub files: FilesSettings,
    pub terminal: TerminalSettings,
    /// 言語サーバーを使わない（`TERACLAW_LSP=0`。S4e）。
    pub lsp_off: bool,
}

/// E ターミナルの初期状態と自動の操作（S4d）。
#[derive(Clone, Debug, Default)]
pub struct TerminalSettings {
    pub shell: Option<String>,
    pub open: usize,
    pub input: Option<String>,
    pub input_after: f64,
}

impl TerminalSettings {
    fn from_env() -> Self {
        Self {
            shell: var("TERACLAW_TERMINAL_SHELL"),
            open: parse("TERACLAW_UI_TERMINAL_OPEN").unwrap_or(0),
            input: std::env::var("TERACLAW_UI_TERMINAL_INPUT")
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| v.replace("\\n", "\n")),
            input_after: parse("TERACLAW_UI_TERMINAL_INPUT_AFTER").unwrap_or(1.5),
        }
    }
}

/// F の Files と D のエディタの初期状態と自動の操作（S4a）。
#[derive(Clone, Debug, Default)]
pub struct FilesSettings {
    pub open: Vec<String>,
    pub active: Option<usize>,
    pub expand: Vec<String>,
    pub select: Option<String>,
    pub hide: bool,
    pub git_mode: bool,
    pub restore: bool,
    pub editor_open: Vec<String>,
    pub editor_preview: Option<String>,
    pub editor_active: Option<usize>,
    pub editor_cursor: Option<(u32, u32)>,
    pub editor_insert: Option<String>,
    pub save_after: Option<f64>,
    pub enter_after: Option<f64>,
    pub resolve: Option<String>,
    pub resolve_after: f64,
    pub revert_after: Option<f64>,
    pub check_after: Option<f64>,
    pub close_after: Option<f64>,
    pub focus: Option<String>,
    pub log: bool,
    // S4b
    pub git_log: bool,
    pub watch: bool,
    pub diff_open: Option<String>,
    pub diff_orig: Option<String>,
    pub diff_open_after: Option<f64>,
    pub diff_split: bool,
    pub diff_ask: Option<usize>,
    pub diff_ask_after: f64,
    pub diff_revert: Option<usize>,
    pub diff_revert_after: f64,
    pub diff_undo_after: Option<f64>,
    // S4c
    pub appearance_switch: Option<Appearance>,
    pub appearance_switch_after: f64,
    pub blur_after: Vec<f64>,
    pub deactivate_after: Vec<f64>,
    /// その秒数の後に、選んだタブのカーソルの位置で補完を求める（S4e。`TERACLAW_UI_EDITOR_COMPLETE_AFTER`）。
    pub complete_after: Option<f64>,
    pub type_text: Vec<String>,
    pub type_after: f64,
    pub type_every: f64,
    pub md_toggle_after: Vec<f64>,
    pub ops: Vec<String>,
    pub ops_after: f64,
    pub ops_every: f64,
    pub trash_dir: Option<String>,
    pub finder_query: Option<String>,
    pub finder_after: f64,
    pub finder_open: Option<usize>,
}

impl FilesSettings {
    fn from_env() -> Self {
        let list = |k: &str| -> Vec<String> {
            var(k)
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        Self {
            open: list("TERACLAW_UI_FILES_OPEN"),
            active: parse("TERACLAW_UI_FILES_ACTIVE"),
            expand: list("TERACLAW_UI_FILES_EXPAND"),
            select: var("TERACLAW_UI_FILES_SELECT"),
            hide: flag("TERACLAW_UI_FILES_HIDE"),
            git_mode: var("TERACLAW_UI_FILES_MODE").is_some_and(|v| v == "git"),
            restore: var("TERACLAW_UI_RESTORE_FILES").is_none_or(|v| v != "0"),
            editor_open: list("TERACLAW_UI_EDITOR_OPEN"),
            editor_preview: var("TERACLAW_UI_EDITOR_PREVIEW"),
            editor_active: parse("TERACLAW_UI_EDITOR_ACTIVE"),
            editor_cursor: var("TERACLAW_UI_EDITOR_CURSOR").and_then(|v| parse_cursor(&v)),
            // 環境変数では改行を書きにくいので `\n` を改行にする
            editor_insert: std::env::var("TERACLAW_UI_EDITOR_INSERT")
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| v.replace("\\n", "\n")),
            save_after: parse("TERACLAW_UI_EDITOR_SAVE_AFTER"),
            enter_after: parse("TERACLAW_UI_EDITOR_ENTER_AFTER"),
            resolve: var("TERACLAW_UI_EDITOR_RESOLVE"),
            resolve_after: parse("TERACLAW_UI_EDITOR_RESOLVE_AFTER").unwrap_or(1.0),
            revert_after: parse("TERACLAW_UI_EDITOR_REVERT_AFTER"),
            check_after: parse("TERACLAW_UI_EDITOR_CHECK_AFTER"),
            close_after: parse("TERACLAW_UI_EDITOR_CLOSE_AFTER"),
            focus: var("TERACLAW_UI_FOCUS"),
            log: flag("TERACLAW_EDITOR_LOG"),
            git_log: flag("TERACLAW_GIT_LOG"),
            watch: var("TERACLAW_GIT_WATCH").is_none_or(|v| v != "0"),
            diff_open: var("TERACLAW_UI_DIFF_OPEN"),
            diff_orig: var("TERACLAW_UI_DIFF_ORIG"),
            diff_open_after: parse("TERACLAW_UI_DIFF_OPEN_AFTER"),
            diff_split: flag("TERACLAW_UI_DIFF_SPLIT"),
            diff_ask: parse("TERACLAW_UI_DIFF_ASK"),
            diff_ask_after: parse("TERACLAW_UI_DIFF_ASK_AFTER").unwrap_or(2.5),
            diff_revert: parse("TERACLAW_UI_DIFF_REVERT"),
            diff_revert_after: parse("TERACLAW_UI_DIFF_REVERT_AFTER").unwrap_or(3.0),
            diff_undo_after: parse("TERACLAW_UI_DIFF_UNDO_AFTER"),
            appearance_switch: match var("TERACLAW_UI_APPEARANCE_SWITCH").as_deref() {
                Some("light") => Some(Appearance::Light),
                Some("dark") => Some(Appearance::Dark),
                _ => None,
            },
            appearance_switch_after: parse("TERACLAW_UI_APPEARANCE_SWITCH_AFTER").unwrap_or(3.0),
            blur_after: secs_list("TERACLAW_UI_EDITOR_BLUR_AFTER"),
            deactivate_after: secs_list("TERACLAW_UI_EDITOR_DEACTIVATE_AFTER"),
            complete_after: parse("TERACLAW_UI_EDITOR_COMPLETE_AFTER"),
            type_text: std::env::var("TERACLAW_UI_EDITOR_TYPE")
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| v.split('|').map(|p| p.replace("\\n", "\n")).collect())
                .unwrap_or_default(),
            type_after: parse("TERACLAW_UI_EDITOR_TYPE_AFTER").unwrap_or(2.0),
            type_every: parse("TERACLAW_UI_EDITOR_TYPE_EVERY").unwrap_or(1.0),
            md_toggle_after: secs_list("TERACLAW_UI_MD_TOGGLE_AFTER"),
            ops: var("TERACLAW_UI_FILES_OPS")
                .map(|v| {
                    v.split(';')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            ops_after: parse("TERACLAW_UI_FILES_OPS_AFTER").unwrap_or(2.0),
            ops_every: parse("TERACLAW_UI_FILES_OPS_EVERY").unwrap_or(1.0),
            trash_dir: var("TERACLAW_TRASH_DIR"),
            finder_query: std::env::var("TERACLAW_UI_FINDER_QUERY").ok(),
            finder_after: parse("TERACLAW_UI_FINDER_AFTER").unwrap_or(2.0),
            finder_open: parse("TERACLAW_UI_FINDER_OPEN"),
        }
    }
}

/// `12:5` → (12, 5)（1 から）。
pub fn parse_cursor(s: &str) -> Option<(u32, u32)> {
    let (l, c) = s.split_once(':').unwrap_or((s, "1"));
    let l: u32 = l.trim().parse().ok()?;
    let c: u32 = c.trim().parse().ok()?;
    (l >= 1 && c >= 1).then_some((l, c))
}

/// 会話の初期状態と自動の操作。
#[derive(Clone, Debug, Default)]
pub struct ChatSettings {
    pub open: Vec<usize>,
    pub active_tab: Option<usize>,
    pub new_chat: bool,
    pub new_project: Option<String>,
    pub send: Option<String>,
    pub draft: Option<String>,
    pub auto_approve: Option<teraclaw_core::model::ApprovalDecision>,
    pub abort_after: Option<f64>,
    pub expand_tools: bool,
    pub scroll: Option<String>,
    pub restore_tabs: bool,
    pub autoscroll_after: Option<f64>,
    /// 会話の自動スクロールの長さ（秒。`TERACLAW_RUN_SECS`、既定 8）。
    pub scroll_secs: f64,
    pub log_frames: bool,
}

impl ChatSettings {
    fn from_env() -> Self {
        use teraclaw_core::model::ApprovalDecision;
        Self {
            open: var("TERACLAW_UI_OPEN")
                .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
                .unwrap_or_default(),
            active_tab: parse("TERACLAW_UI_ACTIVE_TAB"),
            new_chat: flag("TERACLAW_UI_NEW_CHAT"),
            new_project: var("TERACLAW_UI_NEW_PROJECT"),
            send: var("TERACLAW_UI_SEND"),
            draft: var("TERACLAW_UI_DRAFT"),
            auto_approve: match var("TERACLAW_UI_AUTO_APPROVE").as_deref() {
                Some("approve") => Some(ApprovalDecision::Approve),
                Some("always") => Some(ApprovalDecision::ApproveAlways),
                Some("deny") => Some(ApprovalDecision::Deny),
                _ => None,
            },
            abort_after: parse("TERACLAW_UI_ABORT_AFTER"),
            expand_tools: flag("TERACLAW_UI_EXPAND_TOOLS"),
            scroll: var("TERACLAW_UI_SCROLL"),
            restore_tabs: var("TERACLAW_UI_RESTORE_TABS").is_none_or(|v| v != "0"),
            autoscroll_after: parse("TERACLAW_UI_CHAT_AUTOSCROLL"),
            scroll_secs: parse("TERACLAW_RUN_SECS").unwrap_or(8.0),
            log_frames: flag("TERACLAW_LOG_FRAMES"),
        }
    }
}

/// `1,2.5,4` → [1.0, 2.5, 4.0]（読めない項目は飛ばす）。
fn secs_list(key: &str) -> Vec<f64> {
    var(key)
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
        .unwrap_or_default()
}

fn var(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn parse<T: std::str::FromStr>(key: &str) -> Option<T> {
    var(key).and_then(|v| v.parse().ok())
}

fn flag(key: &str) -> bool {
    var(key).is_some_and(|v| v == "1")
}

impl Settings {
    pub fn from_env() -> Self {
        Self {
            demo: flag("TERACLAW_DEMO"),
            demo_quota: var("TERACLAW_DEMO_QUOTA").is_none_or(|v| v != "0"),
            demo_archived: parse("TERACLAW_DEMO_ARCHIVED").unwrap_or(0),
            sort: var("TERACLAW_UI_SORT").and_then(|v| SortOrder::parse(&v)),
            facet: var("TERACLAW_UI_FILTER").and_then(|v| ListFacet::parse(&v)),
            query: var("TERACLAW_UI_QUERY"),
            select: parse("TERACLAW_UI_SELECT"),
            appearance: match var("TERACLAW_UI_APPEARANCE").as_deref() {
                Some("light") => Some(Appearance::Light),
                Some("dark") => Some(Appearance::Dark),
                _ => None,
            },
            window: var("TERACLAW_UI_WINDOW").and_then(|v| parse_size(&v)),
            layout: var("TERACLAW_UI_LAYOUT")
                .map(|v| parse_layout(&v))
                .unwrap_or_default(),
            background: flag("TERACLAW_BACKGROUND"),
            measure: flag("TERACLAW_MEASURE"),
            launch_ns: parse("TERACLAW_LAUNCH_NS"),
            autoscroll_after: parse("TERACLAW_UI_AUTOSCROLL"),
            run_secs: parse("TERACLAW_RUN_SECS").unwrap_or(8.0),
            quit_secs: parse("TERACLAW_QUIT_SECS"),
            no_app_nap: flag("TERACLAW_NO_APP_NAP"),
            fetch_foreground: flag("TERACLAW_FETCH_FOREGROUND"),
            chat: ChatSettings::from_env(),
            files: FilesSettings::from_env(),
            terminal: TerminalSettings::from_env(),
            lsp_off: var("TERACLAW_LSP").is_some_and(|v| v == "0"),
        }
    }

    /// `TERACLAW_UI_LAYOUT` を配置に当てる。
    pub fn apply_layout(&self, mut layout: PaneLayout) -> PaneLayout {
        for (k, v) in &self.layout {
            match k.as_str() {
                "left" => layout.left_width = *v,
                "chat" => layout.chat_width = *v,
                "right" => layout.right_width = *v,
                "overview" => layout.overview_fraction = *v,
                "editor" => layout.editor_fraction = *v,
                _ => {}
            }
        }
        layout.sanitized()
    }
}

/// `1200x800` → (1200, 800)。
pub fn parse_size(s: &str) -> Option<(f32, f32)> {
    let (w, h) = s.split_once(['x', 'X', '×'])?;
    let w: f32 = w.trim().parse().ok()?;
    let h: f32 = h.trim().parse().ok()?;
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

/// `left=300,overview=0.3` → [("left", 300), ("overview", 0.3)]。読めない項目は飛ばす。
pub fn parse_layout(s: &str) -> Vec<(String, f32)> {
    s.split(',')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            let v: f32 = v.trim().parse().ok()?;
            v.is_finite().then(|| (k.trim().to_owned(), v))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{parse_cursor, parse_layout, parse_size};

    #[test]
    fn cursors() {
        assert_eq!(parse_cursor("12:5"), Some((12, 5)));
        assert_eq!(parse_cursor("3"), Some((3, 1)));
        assert_eq!(parse_cursor("0:1"), None);
        assert_eq!(parse_cursor("x"), None);
    }

    #[test]
    fn sizes_and_layouts() {
        assert_eq!(parse_size("820x560"), Some((820.0, 560.0)));
        assert_eq!(parse_size("820×560"), Some((820.0, 560.0)));
        assert_eq!(parse_size("820"), None);
        assert_eq!(parse_size("-1x5"), None);
        assert_eq!(
            parse_layout("left=300, overview=0.3,bad,x=y"),
            vec![("left".to_owned(), 300.0), ("overview".to_owned(), 0.3)]
        );
    }
}
