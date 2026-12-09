//! 画面で使う SVG。状態の印（色だけでなく形で区別する。R-034）は自前で描き、ほかのアイコンは
//! GPUI Kit の既定の組（Lucide の一部）から使う。
//!
//! GPUI は SVG を「形の切り抜き」として描き、色は `text_color` で付ける（SVG の色は使われない）。

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// 動作中: 塗りの丸。
pub const STATE_RUNNING: &str = "teraclaw/state-running.svg";
/// 承認待ち: 感嘆符を抜いた三角。
pub const STATE_APPROVAL: &str = "teraclaw/state-approval.svg";
/// エラー: 太い ×。
pub const STATE_ERROR: &str = "teraclaw/state-error.svg";
/// 完了: チェック。
pub const STATE_COMPLETED: &str = "teraclaw/state-completed.svg";
/// 止めた: 塗りの四角。
pub const STATE_ABORTED: &str = "teraclaw/state-aborted.svg";
/// 待機: 白抜きの丸。
pub const STATE_IDLE: &str = "teraclaw/state-idle.svg";
/// 並べ替えの切り替え（上下の矢印）。
pub const SORT: &str = "teraclaw/sort.svg";

const OWN: [(&str, &str); 7] = [
    (
        STATE_RUNNING,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="5.5"/></svg>"#,
    ),
    (
        STATE_APPROVAL,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill-rule="evenodd" d="M8 1.2 L15.2 14.2 H0.8 Z M7.15 5.4 H8.85 V10.1 H7.15 Z M7.15 11.2 H8.85 V12.9 H7.15 Z"/></svg>"#,
    ),
    (
        STATE_ERROR,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.3 3.3 L12.7 12.7 M12.7 3.3 L3.3 12.7" fill="none" stroke="black" stroke-width="2.6" stroke-linecap="round"/></svg>"#,
    ),
    (
        STATE_COMPLETED,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2.2 8.6 L6.3 12.6 L13.8 3.8" fill="none" stroke="black" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        STATE_ABORTED,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="3" y="3" width="10" height="10" rx="1.6"/></svg>"#,
    ),
    (
        STATE_IDLE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="5" fill="none" stroke="black" stroke-width="1.7"/></svg>"#,
    ),
    (
        SORT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M5 13 V3 M2.5 5.5 L5 3 L7.5 5.5 M11 3 V13 M8.5 10.5 L11 13 L13.5 10.5" fill="none" stroke="black" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
];

// GPUI Kit の既定の組（`Assets`）に入っていない Lucide のアイコン（S4b: 差分のタブ・ブランチ）。
// 使うものだけを埋め込む
gpui_kit::assets::icon_assets!(ExtraIcons, [FileDiff, GitBranch]);

/// teraclaw の SVG を先に探し、次に追加の Lucide、無ければ GPUI Kit の既定の組から読む。
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, svg)) = OWN.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(svg.as_bytes())));
        }
        if let Ok(Some(svg)) = ExtraIcons.load(path) {
            return Ok(Some(svg));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut v: Vec<SharedString> = OWN
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect();
        v.extend(gpui_kit::assets::Assets.list(path)?);
        Ok(v)
    }
}
