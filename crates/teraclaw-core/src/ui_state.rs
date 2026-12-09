//! 画面の状態（列の幅・区画の高さの比・窓の位置と大きさ・一覧の並べ方）の保存と、
//! 窓の大きさに合わせた配置の計算。GUI に依存しない（GPUI の型を使わない）。
//!
//! 配置は [layout.svg](../../../layout.svg) の読み取り（PLAN §3.1）: 左から A/B の列・C・D/E の列・F。
//! 利用者がドラッグで決めた「希望の値」（[`PaneLayout`]）と、窓に合わせて毎回計算する
//! 「表示の値」（[`ResolvedLayout`]）を分ける。窓を小さくしても希望の値は書き換えない。
//!
//! 保存先は `<設定フォルダ>/ui-state.json`。一時ファイル → rename。壊れたファイル・新しい版の
//! ファイルは `ui-state.json.bad` に写してから既定値で始める（画面の状態だけなので止めない）。

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::aggregate::SortOrder;
use crate::fsutil;
use crate::project::StoreError;

/// 画面の状態のファイル名。
pub const UI_STATE_FILE: &str = "ui-state.json";
/// 形式の版。
pub const UI_STATE_VERSION: u32 = 1;

/// 最小の幅・高さ（論理ピクセル）。
pub mod limits {
    pub const MIN_LEFT: f32 = 200.0;
    pub const MIN_CHAT: f32 = 200.0;
    pub const MIN_EDITOR: f32 = 180.0;
    pub const MIN_RIGHT: f32 = 140.0;
    pub const MIN_OVERVIEW: f32 = 118.0;
    pub const MIN_LIST: f32 = 160.0;
    pub const MIN_EDITOR_H: f32 = 80.0;
    pub const MIN_TERMINAL_H: f32 = 60.0;
    /// 比の範囲。
    pub const OVERVIEW_FRACTION: (f32, f32) = (0.10, 0.60);
    pub const EDITOR_FRACTION: (f32, f32) = (0.20, 0.90);
}

/// 利用者が決めた配置（希望の値）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneLayout {
    /// 左列（A・B）の幅。
    pub left_width: f32,
    /// C（チャット）の幅。
    pub chat_width: f32,
    /// 右列（F）の幅。3 列目（D・E）は残りの幅。
    pub right_width: f32,
    /// 左列の中の A（オーバービュー）の高さの比。
    pub overview_fraction: f32,
    /// 3 列目の中の D（エディタ）の高さの比。
    pub editor_fraction: f32,
}

impl Default for PaneLayout {
    /// layout.svg の比（全幅 633 に対し 左 133・C 192・D/E 198・F 98、A は左列の 22%、D は 71%）を
    /// 幅 1200 の窓に当てた値。
    fn default() -> Self {
        Self {
            left_width: 252.0,
            chat_width: 364.0,
            right_width: 186.0,
            overview_fraction: 0.22,
            editor_fraction: 0.71,
        }
    }
}

/// 窓に合わせた実際の配置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedLayout {
    pub left: f32,
    pub chat: f32,
    pub editor: f32,
    pub right: f32,
    /// A・B の高さ（左列の高さを分ける）。
    pub overview: f32,
    pub list: f32,
    /// D・E の高さ（3 列目の高さを分ける）。
    pub editor_h: f32,
    pub terminal_h: f32,
}

/// ドラッグで動かす境界。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Boundary {
    /// 左列と C の間。
    LeftChat,
    /// C と 3 列目の間。
    ChatEditor,
    /// 3 列目と F の間。
    EditorRight,
    /// A と B の間。
    OverviewList,
    /// D と E の間。
    EditorTerminal,
}

impl Boundary {
    /// 縦の線（左右に動かす）か。
    pub fn is_vertical(self) -> bool {
        matches!(
            self,
            Boundary::LeftChat | Boundary::ChatEditor | Boundary::EditorRight
        )
    }
}

fn clamp_range(v: f32, lo: f32, hi: f32) -> f32 {
    if !v.is_finite() {
        return lo;
    }
    if hi < lo { lo } else { v.clamp(lo, hi) }
}

/// 高さ `h` を上下に分ける（上の比 `frac`、それぞれの最小）。下を優先して確保する。
fn split_height(h: f32, frac: f32, min_top: f32, min_bottom: f32, range: (f32, f32)) -> (f32, f32) {
    let h = h.max(0.0);
    let frac = clamp_range(frac, range.0, range.1);
    let max_top = (h - min_bottom).max(0.0);
    let top = (h * frac).max(min_top).min(max_top);
    (top, h - top)
}

impl PaneLayout {
    /// 値を正す（数でない・負の値を既定値へ、比を範囲へ）。読み込みの後に呼ぶ。
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let fix = |v: f32, dv: f32, min: f32| {
            if v.is_finite() && v > 0.0 {
                v.max(min)
            } else {
                dv
            }
        };
        Self {
            left_width: fix(self.left_width, d.left_width, limits::MIN_LEFT),
            chat_width: fix(self.chat_width, d.chat_width, limits::MIN_CHAT),
            right_width: fix(self.right_width, d.right_width, limits::MIN_RIGHT),
            overview_fraction: if self.overview_fraction.is_finite() {
                clamp_range(
                    self.overview_fraction,
                    limits::OVERVIEW_FRACTION.0,
                    limits::OVERVIEW_FRACTION.1,
                )
            } else {
                d.overview_fraction
            },
            editor_fraction: if self.editor_fraction.is_finite() {
                clamp_range(
                    self.editor_fraction,
                    limits::EDITOR_FRACTION.0,
                    limits::EDITOR_FRACTION.1,
                )
            } else {
                d.editor_fraction
            },
        }
    }

    /// 幅 `width`・高さ `height`（列の領域。ステータスバーを除く）に合わせた配置。
    ///
    /// 3 列目が最小の幅を割るときは、F → C → 左列の順に最小まで縮める。それでも足りない
    /// （窓が最小の合計より狭い）ときは 3 列目を削る。
    pub fn resolve(&self, width: f32, height: f32) -> ResolvedLayout {
        use limits::*;
        let s = self.sanitized();
        let width = width.max(0.0);
        let mut left = s.left_width;
        let mut chat = s.chat_width;
        let mut right = s.right_width;
        let mut deficit = (left + chat + right + MIN_EDITOR) - width;
        for (w, min) in [
            (&mut right, MIN_RIGHT),
            (&mut chat, MIN_CHAT),
            (&mut left, MIN_LEFT),
        ] {
            if deficit <= 0.0 {
                break;
            }
            deficit = shrink(w, min, deficit);
        }
        let editor = (width - left - chat - right).max(0.0);
        let (overview, list) = split_height(
            height,
            s.overview_fraction,
            MIN_OVERVIEW,
            MIN_LIST,
            OVERVIEW_FRACTION,
        );
        let (editor_h, terminal_h) = split_height(
            height,
            s.editor_fraction,
            MIN_EDITOR_H,
            MIN_TERMINAL_H,
            EDITOR_FRACTION,
        );
        ResolvedLayout {
            left,
            chat,
            editor,
            right,
            overview,
            list,
            editor_h,
            terminal_h,
        }
    }

    /// 境界をドラッグした結果。`start`・`at_start` はドラッグを始めたときの希望の値と表示の値、
    /// `delta` は始点からのマウスの移動（縦の境界は x、横の境界は y）、`width`・`height` は列の領域。
    pub fn dragged(
        start: &PaneLayout,
        at_start: &ResolvedLayout,
        boundary: Boundary,
        delta: f32,
        width: f32,
        height: f32,
    ) -> PaneLayout {
        use limits::*;
        let mut next = start.sanitized();
        let delta = if delta.is_finite() { delta } else { 0.0 };
        match boundary {
            Boundary::LeftChat => {
                let max = width - at_start.chat - at_start.right - MIN_EDITOR;
                next.left_width = clamp_range(at_start.left + delta, MIN_LEFT, max);
                next.chat_width = at_start.chat;
                next.right_width = at_start.right;
            }
            Boundary::ChatEditor => {
                let max = width - at_start.left - at_start.right - MIN_EDITOR;
                next.chat_width = clamp_range(at_start.chat + delta, MIN_CHAT, max);
                next.left_width = at_start.left;
                next.right_width = at_start.right;
            }
            Boundary::EditorRight => {
                let max = width - at_start.left - at_start.chat - MIN_EDITOR;
                next.right_width = clamp_range(at_start.right - delta, MIN_RIGHT, max);
                next.left_width = at_start.left;
                next.chat_width = at_start.chat;
            }
            Boundary::OverviewList => {
                if height > 0.0 {
                    let top =
                        clamp_range(at_start.overview + delta, MIN_OVERVIEW, height - MIN_LIST);
                    next.overview_fraction =
                        clamp_range(top / height, OVERVIEW_FRACTION.0, OVERVIEW_FRACTION.1);
                }
            }
            Boundary::EditorTerminal => {
                if height > 0.0 {
                    let top = clamp_range(
                        at_start.editor_h + delta,
                        MIN_EDITOR_H,
                        height - MIN_TERMINAL_H,
                    );
                    next.editor_fraction =
                        clamp_range(top / height, EDITOR_FRACTION.0, EDITOR_FRACTION.1);
                }
            }
        }
        next
    }

    /// 境界のダブルクリックで、その境界だけ既定に戻す。
    pub fn reset(&self, boundary: Boundary) -> PaneLayout {
        let d = PaneLayout::default();
        let mut next = *self;
        match boundary {
            Boundary::LeftChat => next.left_width = d.left_width,
            Boundary::ChatEditor => next.chat_width = d.chat_width,
            Boundary::EditorRight => next.right_width = d.right_width,
            Boundary::OverviewList => next.overview_fraction = d.overview_fraction,
            Boundary::EditorTerminal => next.editor_fraction = d.editor_fraction,
        }
        next
    }
}

/// `w` を `floor` まで縮めて `deficit` を減らし、残りの不足を返す。
fn shrink(w: &mut f32, floor: f32, deficit: f32) -> f32 {
    let room = (*w - floor).max(0.0);
    let take = room.min(deficit);
    *w -= take;
    deficit - take
}

/// 窓の位置と大きさ（画面の論理座標）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// 最大化（ズーム）していたか。
    #[serde(default)]
    pub maximized: bool,
}

impl WindowRect {
    /// どれかの画面（`displays` は各画面の x, y, 幅, 高さ）に、窓の一部（幅・高さとも 80 以上）が
    /// 入っていて、大きさが `min` 以上なら使う。外れていれば `None`（既定の位置に開く）。
    pub fn usable(&self, displays: &[(f32, f32, f32, f32)], min: (f32, f32)) -> Option<WindowRect> {
        let vals = [self.x, self.y, self.width, self.height];
        if vals.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let r = WindowRect {
            width: self.width.max(min.0),
            height: self.height.max(min.1),
            ..*self
        };
        let visible = displays.iter().any(|&(dx, dy, dw, dh)| {
            let ix = (r.x + r.width).min(dx + dw) - r.x.max(dx);
            let iy = (r.y + r.height).min(dy + dh) - r.y.max(dy);
            ix >= 80.0 && iy >= 80.0
        });
        visible.then_some(r)
    }
}

/// 開いている会話のタブ（C チャット）。次の起動で復元する（履歴を読むだけで、接続はタブを
/// 表示したときにする）。新しい会話のうち、まだ依頼を送っていないもの（ID の無いもの）は保存しない。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    /// バックエンドの種類（例 `zeroclaw`）。
    pub backend: String,
    pub session_id: String,
    /// タブの題名（一覧に名前が無いときに使う）。
    #[serde(default)]
    pub title: Option<String>,
}

/// F の Files で開いているフォルダのタブ（S4a）。パスは絶対パス。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedFolder {
    pub root: PathBuf,
    /// 展開しているフォルダ（親が先）。
    pub expanded: Vec<PathBuf>,
    /// 選んでいた項目。
    pub selected: Option<PathBuf>,
}

/// F の Files の状態（S4a）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedFiles {
    pub folders: Vec<SavedFolder>,
    pub active: Option<usize>,
    /// 隠し項目と `.gitignore` の対象を出さない（既定は薄く出す）。
    pub hide_dimmed: bool,
}

/// D のエディタのタブ（S4a）。未保存の内容は保存しない（終了時に確認する）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedEditorTab {
    pub path: PathBuf,
    /// 仮のタブ（次に開いたファイルで置き換わる）。
    pub preview: bool,
}

/// D のエディタの状態（S4a）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedEditor {
    pub tabs: Vec<SavedEditorTab>,
    pub active: Option<usize>,
}

/// 保存する画面の状態。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    pub version: u32,
    pub layout: PaneLayout,
    pub window: Option<WindowRect>,
    pub sort: SortOrder,
    /// 開いている会話のタブ（左から順）。
    pub chat_tabs: Vec<SavedTab>,
    /// 選択中のタブ（`chat_tabs` の位置）。
    pub active_tab: Option<usize>,
    /// F の Files（S4a で追加。古いファイルに無ければ既定値）。
    pub files: SavedFiles,
    /// D のエディタ（S4a で追加）。
    pub editor: SavedEditor,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            version: UI_STATE_VERSION,
            layout: PaneLayout::default(),
            window: None,
            sort: SortOrder::Updated,
            chat_tabs: Vec::new(),
            active_tab: None,
            files: SavedFiles::default(),
            editor: SavedEditor::default(),
        }
    }
}

impl UiState {
    /// `dir/ui-state.json` を読む。無ければ既定値。壊れていれば `ui-state.json.bad` に写して
    /// 既定値を返し、2 つ目の値に理由を入れる。
    pub fn load_or_default(dir: &Path) -> (UiState, Option<String>) {
        let path = dir.join(UI_STATE_FILE);
        let result = fsutil::read_optional(&path).and_then(|t| match t {
            None => Ok(UiState::default()),
            Some(text) => {
                // version が無いファイルも壊れたとみなす（parse_versioned）
                fsutil::parse_versioned::<UiState>(&path, &text, UI_STATE_VERSION)
            }
        });
        match result {
            Ok(mut s) => {
                s.layout = s.layout.sanitized();
                s.version = UI_STATE_VERSION;
                if s.active_tab.is_some_and(|i| i >= s.chat_tabs.len()) {
                    s.active_tab = s.chat_tabs.len().checked_sub(1);
                }
                if s.files.active.is_some_and(|i| i >= s.files.folders.len()) {
                    s.files.active = s.files.folders.len().checked_sub(1);
                }
                if s.editor.active.is_some_and(|i| i >= s.editor.tabs.len()) {
                    s.editor.active = s.editor.tabs.len().checked_sub(1);
                }
                (s, None)
            }
            Err(e) => {
                let bad = backup_path(&path);
                let _ = std::fs::copy(&path, &bad);
                (
                    UiState::default(),
                    Some(format!(
                        "{e} (copied to {} and started with the default layout)",
                        bad.display()
                    )),
                )
            }
        }
    }

    /// 保存する。
    pub fn save(&self, dir: &Path) -> Result<(), StoreError> {
        let path = dir.join(UI_STATE_FILE);
        let json = serde_json::to_string_pretty(self).map_err(|e| StoreError::Io {
            path: path.clone(),
            source: io::Error::other(e),
        })?;
        fsutil::write_atomic(&path, &json)
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".bad");
    PathBuf::from(s)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    use super::{Boundary, PaneLayout, UI_STATE_FILE, UiState, WindowRect, limits};
    use crate::aggregate::SortOrder;
    use crate::fsutil::TempDir;

    fn total(r: &super::ResolvedLayout) -> f32 {
        r.left + r.chat + r.editor + r.right
    }

    #[test]
    fn default_matches_layout_svg_ratios() {
        let r = PaneLayout::default().resolve(1200.0, 776.0);
        assert!((total(&r) - 1200.0).abs() < 0.01);
        // layout.svg: 左 21%・C 30%・D/E 31%・F 15.6%
        let pct = |v: f32| (v / 1200.0 * 100.0).round();
        assert_eq!(
            (pct(r.left), pct(r.chat), pct(r.editor), pct(r.right)),
            (21.0, 30.0, 33.0, 16.0)
        );
        assert!((r.overview / 776.0 - 0.22).abs() < 0.01);
        assert!((r.editor_h / 776.0 - 0.71).abs() < 0.01);
        assert!((r.overview + r.list - 776.0).abs() < 0.01);
    }

    #[test]
    fn narrow_window_shrinks_right_then_chat_and_keeps_desired() {
        let l = PaneLayout::default();
        let r = l.resolve(820.0, 500.0);
        assert!((total(&r) - 820.0).abs() < 0.01);
        assert!(r.editor >= limits::MIN_EDITOR - 0.01, "{r:?}");
        assert!(r.right >= limits::MIN_RIGHT - 0.01);
        assert_eq!(r.left, l.left_width, "左列は最後まで縮めない");
        // 希望の値は変わらない
        let wide = l.resolve(1600.0, 900.0);
        assert_eq!(wide.chat, l.chat_width);
        assert_eq!(wide.right, l.right_width);
        // 極端に狭いと 3 列目を削る（負にはしない）
        let tiny = l.resolve(300.0, 100.0);
        assert!(tiny.editor >= 0.0 && tiny.overview >= 0.0 && tiny.list >= 0.0);
    }

    #[test]
    fn low_window_keeps_list_height_first() {
        let r = PaneLayout::default().resolve(1200.0, 250.0);
        assert!(r.list >= limits::MIN_LIST - 0.01, "{r:?}");
        assert!((r.overview + r.list - 250.0).abs() < 0.01);
    }

    #[test]
    fn dragging_each_boundary() {
        let start = PaneLayout::default();
        let (w, h) = (1200.0, 776.0);
        let at = start.resolve(w, h);
        let d = PaneLayout::dragged(&start, &at, Boundary::LeftChat, 40.0, w, h);
        assert_eq!(d.left_width, at.left + 40.0);
        assert_eq!(d.chat_width, at.chat);
        // 3 列目を最小より狭くできない
        let d = PaneLayout::dragged(&start, &at, Boundary::ChatEditor, 5000.0, w, h);
        let r = d.resolve(w, h);
        assert!((r.editor - limits::MIN_EDITOR).abs() < 0.01, "{r:?}");
        let d = PaneLayout::dragged(&start, &at, Boundary::EditorRight, -30.0, w, h);
        assert_eq!(d.right_width, at.right + 30.0);
        let d = PaneLayout::dragged(&start, &at, Boundary::LeftChat, -5000.0, w, h);
        assert_eq!(d.left_width, limits::MIN_LEFT);
        let d = PaneLayout::dragged(&start, &at, Boundary::OverviewList, 77.6, w, h);
        assert!((d.overview_fraction - 0.32).abs() < 0.001);
        let d = PaneLayout::dragged(&start, &at, Boundary::EditorTerminal, 1e6, w, h);
        assert!(d.editor_fraction <= limits::EDITOR_FRACTION.1);
        let d = PaneLayout::dragged(&start, &at, Boundary::OverviewList, f32::NAN, w, h);
        assert!(d.overview_fraction.is_finite());
        assert_eq!(d.reset(Boundary::OverviewList).overview_fraction, 0.22);
        assert!(Boundary::LeftChat.is_vertical() && !Boundary::EditorTerminal.is_vertical());
    }

    #[test]
    fn save_load_and_corrupt_backup() {
        let d = TempDir::new("ui-state");
        let (s, warn) = UiState::load_or_default(&d.0);
        assert_eq!(s, UiState::default());
        assert!(warn.is_none());
        let mut s2 = s.clone();
        s2.layout.left_width = 300.0;
        s2.window = Some(WindowRect {
            x: 10.0,
            y: 20.0,
            width: 1000.0,
            height: 700.0,
            maximized: false,
        });
        s2.sort = SortOrder::Project;
        s2.save(&d.0).unwrap();
        let (back, warn) = UiState::load_or_default(&d.0);
        assert!(warn.is_none());
        assert_eq!(back, s2);

        fs::write(d.0.join(UI_STATE_FILE), "{ 壊れた").unwrap();
        let (fallback, warn) = UiState::load_or_default(&d.0);
        assert_eq!(fallback, UiState::default());
        assert!(warn.unwrap().contains(".bad"));
        assert_eq!(
            fs::read_to_string(d.0.join(format!("{UI_STATE_FILE}.bad"))).unwrap(),
            "{ 壊れた"
        );
        // 足りない項目・おかしな値は既定値で埋める
        fs::write(
            d.0.join(UI_STATE_FILE),
            r#"{"version":1,"layout":{"left_width":-5,"overview_fraction":9}}"#,
        )
        .unwrap();
        let (partial, warn) = UiState::load_or_default(&d.0);
        assert!(warn.is_none());
        assert_eq!(partial.layout.left_width, PaneLayout::default().left_width);
        assert_eq!(
            partial.layout.overview_fraction,
            limits::OVERVIEW_FRACTION.1
        );
        assert_eq!(partial.sort, SortOrder::Updated);
    }

    #[test]
    fn window_rect_must_be_on_a_display() {
        let displays = [(0.0, 0.0, 1512.0, 982.0)];
        let r = WindowRect {
            x: 100.0,
            y: 100.0,
            width: 500.0,
            height: 300.0,
            maximized: false,
        };
        let u = r.usable(&displays, (800.0, 500.0)).unwrap();
        assert_eq!((u.width, u.height), (800.0, 500.0));
        let off = WindowRect { x: 5000.0, ..r };
        assert!(off.usable(&displays, (800.0, 500.0)).is_none());
        let nan = WindowRect { y: f32::NAN, ..r };
        assert!(nan.usable(&displays, (800.0, 500.0)).is_none());
    }

    #[test]
    fn chat_tabs_round_trip_and_old_files_still_load() {
        let dir = TempDir::new("ui-state-tabs");
        let st = UiState {
            chat_tabs: vec![
                super::SavedTab {
                    backend: "zeroclaw".into(),
                    session_id: "a".into(),
                    title: Some("日本語の題名".into()),
                },
                super::SavedTab {
                    backend: "zeroclaw".into(),
                    session_id: "b".into(),
                    title: None,
                },
            ],
            active_tab: Some(1),
            ..UiState::default()
        };
        st.save(&dir.0).unwrap();
        let (back, warn) = UiState::load_or_default(&dir.0);
        assert!(warn.is_none());
        assert_eq!(back, st);
        // S2 の形式（タブの項目が無い）も読める
        fs::write(
            dir.0.join(UI_STATE_FILE),
            r#"{"version":1,"sort":"project"}"#,
        )
        .unwrap();
        let (old, warn) = UiState::load_or_default(&dir.0);
        assert!(warn.is_none(), "{warn:?}");
        assert!(old.chat_tabs.is_empty());
        assert_eq!(old.active_tab, None);
        // 範囲外の選択は最後のタブに直す
        fs::write(
            dir.0.join(UI_STATE_FILE),
            r#"{"version":1,"chat_tabs":[{"backend":"zeroclaw","session_id":"a"}],"active_tab":5}"#,
        )
        .unwrap();
        let (fixed, _) = UiState::load_or_default(&dir.0);
        assert_eq!(fixed.active_tab, Some(0));
    }

    #[test]
    fn files_and_editor_tabs_round_trip() {
        use super::{SavedEditor, SavedEditorTab, SavedFiles, SavedFolder};
        use std::path::PathBuf;
        let dir = TempDir::new("ui-state-files");
        let st = UiState {
            files: SavedFiles {
                folders: vec![SavedFolder {
                    root: PathBuf::from("/tmp/プロジェクト"),
                    expanded: vec![PathBuf::from("/tmp/プロジェクト/src")],
                    selected: Some(PathBuf::from("/tmp/プロジェクト/src/main.rs")),
                }],
                active: Some(0),
                hide_dimmed: true,
            },
            editor: SavedEditor {
                tabs: vec![
                    SavedEditorTab {
                        path: PathBuf::from("/tmp/プロジェクト/src/main.rs"),
                        preview: false,
                    },
                    SavedEditorTab {
                        path: PathBuf::from("/tmp/プロジェクト/メモ.md"),
                        preview: true,
                    },
                ],
                active: Some(1),
            },
            ..UiState::default()
        };
        st.save(&dir.0).unwrap();
        let (back, warn) = UiState::load_or_default(&dir.0);
        assert!(warn.is_none());
        assert_eq!(back, st);
        // S3 の形式（項目が無い）は空として読み、範囲外の選択は直す
        fs::write(
            dir.0.join(UI_STATE_FILE),
            r#"{"version":1,"editor":{"tabs":[{"path":"/a"}],"active":3},"files":{"active":1}}"#,
        )
        .unwrap();
        let (fixed, warn) = UiState::load_or_default(&dir.0);
        assert!(warn.is_none(), "{warn:?}");
        assert_eq!(fixed.editor.active, Some(0));
        assert_eq!(fixed.files.active, None);
        assert!(!fixed.files.hide_dimmed);
    }
}
