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
//! 計測:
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
    use super::{parse_layout, parse_size};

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
