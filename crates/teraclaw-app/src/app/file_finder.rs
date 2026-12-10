//! ⌘P（ファイルを名前で開く。S4c）: 開いているフォルダのタブの中のファイルを、あいまい一致で選んで
//! 開く（Zed の File Finder に合わせた）。
//!
//! - 候補は開いたときにバックグラウンドで 1 回だけ走査する（`teraclaw_files::scan`。`.gitignore` を
//!   守る。件数・時間に上限）。常駐の索引は持たない
//! - 打つたびの一致もバックグラウンドで行い、最後の入力の結果だけを出す（`teraclaw_files::fuzzy`）
//! - ↑↓ で選び、Return で開く（固定のタブ）、Esc・外を押すと閉じる

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_files::folder_label;
use teraclaw_files::scan::{ScanLimits, scan};

use super::chrome::{TEXT, TEXT_SMALL};
use super::{FinderClose, FinderNext, FinderOpen, FinderPrev};

/// 出す件数の上限。
const MAX_RESULTS: usize = 200;
const ROW_H: f32 = 26.0;
const VISIBLE_ROWS: usize = 12;

#[derive(Clone, Debug)]
pub enum FinderEvent {
    Open { path: PathBuf, root: PathBuf },
    Dismiss,
}

#[derive(Clone, Debug)]
struct Candidate {
    root: usize,
    rel: String,
}

#[derive(Clone, Debug)]
struct Hit {
    cand: usize,
    /// 表示の文字列の中の一致した文字（`char` の番号）。
    positions: Vec<usize>,
}

pub struct FileFinder {
    pub focus: FocusHandle,
    input: Entity<InputState>,
    roots: Vec<PathBuf>,
    candidates: Arc<Vec<Candidate>>,
    /// 一致に使う文字列（フォルダのタブが複数なら「フォルダ名/相対パス」）。
    shown: Arc<Vec<String>>,
    hits: Vec<Hit>,
    selected: usize,
    scanning: bool,
    truncated: bool,
    /// 最後に一致を求めた文字列（結果が今の入力のものか）。
    matched_query: Option<String>,
    match_task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    log: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FinderEvent> for FileFinder {}

fn stat(line: &str) {
    eprintln!("TERACLAW_STAT {line}");
}

impl FileFinder {
    pub fn new(
        roots: Vec<PathBuf>,
        log: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Go to file…"));
        let subs =
            vec![cx.subscribe_in(
                &input,
                window,
                |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::Change => this.rematch(cx),
                    InputEvent::PressEnter { .. } => this.open_selected(cx),
                    // 外を押したら閉じる（Zed と同じ）
                    InputEvent::Blur if !this.focus.contains_focused(window, cx) => {
                        cx.emit(FinderEvent::Dismiss);
                    }
                    _ => {}
                },
            )];
        let mut this = Self {
            focus: cx.focus_handle(),
            input,
            roots,
            candidates: Arc::new(Vec::new()),
            shown: Arc::new(Vec::new()),
            hits: Vec::new(),
            selected: 0,
            scanning: true,
            truncated: false,
            matched_query: None,
            match_task: None,
            scroll: UniformListScrollHandle::new(),
            log,
            _subs: subs,
        };
        this.start_scan(cx);
        this
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    /// 入力欄の文字を置き換える（試験用。打ったのと同じく一致をやり直す）。
    pub fn set_query(&mut self, q: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |s, cx| s.set_value(q.to_owned(), window, cx));
        self.rematch(cx);
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// 結果が今の入力のものになったか（試験用）。
    pub fn settled(&self, cx: &App) -> bool {
        !self.scanning && self.matched_query.as_deref() == Some(self.query(cx).as_str())
    }

    pub fn result_paths(&self) -> Vec<String> {
        self.hits
            .iter()
            .filter_map(|h| self.shown.get(h.cand).cloned())
            .collect()
    }

    fn start_scan(&mut self, cx: &mut Context<Self>) {
        let roots = self.roots.clone();
        let started = Instant::now();
        let task = cx.background_executor().spawn(async move {
            let mut cands = Vec::new();
            let mut truncated = false;
            for (i, r) in roots.iter().enumerate() {
                let s = scan(r, ScanLimits::default());
                truncated |= s.truncated;
                cands.extend(s.files.into_iter().map(|rel| Candidate { root: i, rel }));
            }
            let multi = roots.len() > 1;
            let shown: Vec<String> = cands
                .iter()
                .map(|c| {
                    if multi {
                        format!("{}/{}", folder_label(&roots[c.root]), c.rel)
                    } else {
                        c.rel.clone()
                    }
                })
                .collect();
            (cands, shown, truncated)
        });
        let log = self.log;
        let n_roots = self.roots.len();
        cx.spawn(async move |this, cx| {
            let (cands, shown, truncated) = task.await;
            let _ = this.update(cx, |this, cx| {
                if log {
                    stat(&format!(
                        "finder_scan roots={n_roots} files={} truncated={truncated} ms={:.1}",
                        cands.len(),
                        started.elapsed().as_secs_f64() * 1000.0
                    ));
                }
                this.candidates = Arc::new(cands);
                this.shown = Arc::new(shown);
                this.truncated = truncated;
                this.scanning = false;
                this.rematch(cx);
            });
        })
        .detach();
    }

    /// 今の入力で一致をやり直す（バックグラウンド。最後の入力の結果だけを使う）。
    fn rematch(&mut self, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        let query = self.query(cx);
        let shown = self.shown.clone();
        let started = Instant::now();
        let q = query.clone();
        let task = cx.background_executor().spawn(async move {
            let mut hits: Vec<(i64, usize, Vec<usize>)> = shown
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    teraclaw_files::fuzzy::score(&q, p).map(|m| (m.score, i, m.positions))
                })
                .collect();
            hits.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then(shown[a.1].len().cmp(&shown[b.1].len()))
                    .then(shown[a.1].cmp(&shown[b.1]))
            });
            hits.truncate(MAX_RESULTS);
            hits
        });
        let log = self.log;
        self.match_task = Some(cx.spawn(async move |this, cx| {
            let hits = task.await;
            let _ = this.update(cx, |this, cx| {
                if log {
                    stat(&format!(
                        "finder_match query_chars={} candidates={} results={} ms={:.1}",
                        query.chars().count(),
                        this.shown.len(),
                        hits.len(),
                        started.elapsed().as_secs_f64() * 1000.0
                    ));
                }
                this.hits = hits
                    .into_iter()
                    .map(|(_, cand, positions)| Hit { cand, positions })
                    .collect();
                this.selected = 0;
                this.matched_query = Some(query);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            });
        }));
    }

    pub fn open_index(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(ix) else { return };
        let Some(c) = self.candidates.get(hit.cand) else {
            return;
        };
        let root = self.roots[c.root].clone();
        cx.emit(FinderEvent::Open {
            path: root.join(&c.rel),
            root,
        });
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        self.open_index(self.selected, cx);
    }

    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let n = self.hits.len() as isize;
        self.selected = ((self.selected as isize + step).rem_euclid(n)) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(hit) = self.hits.get(ix) else {
            return div().h(px(ROW_H)).into_any_element();
        };
        let text = self.shown.get(hit.cand).cloned().unwrap_or_default();
        // 一致した文字を強調する（文字の番号 → バイトの範囲）
        let starts: Vec<(usize, char)> = text.char_indices().collect();
        let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = hit
            .positions
            .iter()
            .filter_map(|&ci| starts.get(ci).map(|&(b, ch)| b..b + ch.len_utf8()))
            .map(|r| {
                (
                    r,
                    HighlightStyle {
                        color: Some(t.blue),
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let name_at = text.rfind('/').map_or(0, |i| i + 1);
        let dimmed = HighlightStyle {
            color: Some(t.muted_foreground),
            ..Default::default()
        };
        let mut runs: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
        if name_at > 0 {
            runs.push((0..name_at, dimmed));
        }
        // 強調は薄い色の上に重ねる（重なりは後のものが勝つ）
        runs.extend(highlights);
        runs.sort_by_key(|(r, _)| r.start);
        let runs = merge_runs(runs);
        let selected = ix == self.selected;
        h_flex()
            .id(("finder-row", ix))
            .h(px(ROW_H))
            .w_full()
            .px_3()
            .items_center()
            .text_size(px(TEXT))
            .cursor_pointer()
            .when(selected, |d| d.bg(t.list_active))
            .when(!selected, |d| d.hover(|s| s.bg(t.list_hover)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_index(ix, cx)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(StyledText::new(text).with_highlights(runs)),
            )
            .into_any_element()
    }
}

/// 重なった範囲を、後のものを優先して重ならない列にする。
fn merge_runs(
    mut runs: Vec<(std::ops::Range<usize>, HighlightStyle)>,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let mut out: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    runs.sort_by_key(|(r, _)| (r.start, std::cmp::Reverse(r.end)));
    for (r, st) in runs {
        // 前の範囲がこの範囲を含むなら、前を分ける
        if let Some((last, last_st)) = out.last().cloned()
            && last.end > r.start
        {
            out.pop();
            if last.start < r.start {
                out.push((last.start..r.start, last_st));
            }
            out.push((r.clone(), st));
            if last.end > r.end {
                out.push((r.end..last.end, last_st));
            }
            continue;
        }
        out.push((r, st));
    }
    out
}

impl Render for FileFinder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let footer = if self.scanning {
            "Scanning files…".to_owned()
        } else if self.candidates.is_empty() {
            "No files. Open a folder in Files first.".to_owned()
        } else {
            format!(
                "{} of {} files{}",
                self.hits.len(),
                self.candidates.len(),
                if self.truncated {
                    " (the scan stopped at the limit)"
                } else {
                    ""
                }
            )
        };
        let rows = self.hits.len().clamp(1, VISIBLE_ROWS);
        v_flex()
            .id("file-finder")
            .key_context("FileFinder")
            .track_focus(&self.focus)
            .w(px(560.))
            .max_w_full()
            .bg(t.popover)
            .text_color(t.popover_foreground)
            .border_1()
            .border_color(t.border)
            .rounded(px(8.))
            .shadow_lg()
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &FinderNext, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &FinderPrev, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &FinderOpen, _, cx| this.open_selected(cx)))
            .on_action(cx.listener(|_, _: &FinderClose, _, cx| cx.emit(FinderEvent::Dismiss)))
            .child(
                div()
                    .p_2()
                    .border_b_1()
                    .border_color(t.border)
                    .child(Input::new(&self.input).appearance(false)),
            )
            .child(
                div().h(px(ROW_H * rows as f32)).child(
                    uniform_list(
                        "finder-list",
                        self.hits.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            range.map(|ix| this.render_row(ix, cx)).collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .size_full(),
                ),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(t.border)
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.muted_foreground)
                    .child(footer),
            )
    }
}

/// 試験用: 開いてから結果がそろうまで待つ（最長 `max`）。
pub async fn wait_settled(
    finder: &WeakEntity<FileFinder>,
    cx: &mut AsyncWindowContext,
    max: Duration,
) -> bool {
    let started = Instant::now();
    while started.elapsed() < max {
        let done = finder.update(cx, |f, cx| f.settled(cx)).unwrap_or(true);
        if done {
            return true;
        }
        cx.background_executor()
            .timer(Duration::from_millis(30))
            .await;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::merge_runs;
    use gpui_kit::HighlightStyle;

    #[test]
    fn runs_do_not_overlap() {
        let a = HighlightStyle::default();
        let b = HighlightStyle {
            fade_out: Some(0.5),
            ..Default::default()
        };
        let out = merge_runs(vec![(0..10, a), (2..3, b), (5..6, b)]);
        let ranges: Vec<_> = out.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(ranges, vec![0..2, 2..3, 3..5, 5..6, 6..10]);
        assert_eq!(out[1].1, b);
        assert_eq!(out[2].1, a);
    }
}
