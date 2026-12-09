//! S0 の計測用の画面（GPUI＋GPUI Kit の土台のコスト）。`teraclaw measure <モード>` で起動する。
//!
//! 計測のモード（`measure` の次の引数か `TERACLAW_MODE`）:
//! - `empty`  : 空の窓（版の表示だけ）
//! - `list`   : 1,000 件の会話の一覧（uniform_list）を自動で上下にスクロールし、フレームの間隔を記録
//! - `stream` : 約 2 万字の Markdown を一定の間隔で少しずつ追記して描く（LLM の応答の流し込みの模擬）
//! - `editor` : 1 万行の Rust のソースを gpui-component のエディタで開き、自動でスクロール
//!   （`TERACLAW_MEASURE_EDITOR_LINES=50000` で行数を変える。S4a）
//!
//! 環境変数（すべて省略可）:
//! - `TERACLAW_MEASURE=1`      : 初回描画までの時間などを標準エラーに `TERACLAW_STAT` で出す
//! - `TERACLAW_LAUNCH_NS`      : 起動した側が記録した起動の時刻（UNIX 時刻のナノ秒）。初回描画の時間をここから数える
//! - `TERACLAW_START_SECS`     : 自動の操作（スクロール・流し込み）を始めるまでの秒数（既定 20）
//! - `TERACLAW_RUN_SECS`       : 自動スクロールを続ける秒数（既定 15）
//! - `TERACLAW_STREAM_CPS`     : 流し込みの速さ（文字毎秒、既定 300）。刻みのたびに、経過時間から決まる位置まで足す（タイマーが遅れても全体の速さは変わらない）
//! - `TERACLAW_CHUNK_MS`       : 流し込みの刻みの間隔（ミリ秒、既定 20）
//! - `TERACLAW_TICKER`         : 流し込みの刻み。`gpui`（既定）は GPUI のタイマー、`thread` は OS のスレッドで眠ってチャンネルで知らせる（実際の gateway の受信に近い形。S0 の比較用）
//! - `TERACLAW_STREAM_FADE=1`  : 流し込みの文字を徐々に表示する効果を有効にする
//! - `TERACLAW_DRIVER`         : 自動スクロールの進め方。`raf`（既定）は render の中で `request_animation_frame`、`next_frame` は `on_next_frame` の連鎖（S0 の比較用）
//! - `TERACLAW_NO_APP_NAP=1`   : macOS の App Nap を止める（裏の窓のタイマーの間引きの切り分け用）
//! - `TERACLAW_FOCUS=1`        : 起動時に窓を前面に出してキーの入力先にする（既定は利用者の作業を妨げないよう出さない）
//! - `TERACLAW_QUIT_SECS`      : この秒数で自分で終了する（計測の後にプロセスを残さないための保険）

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

use crate::app_nap;
use crate::dummy::{self, Conversation, Status};
use crate::stats::{self, FrameStats};

const ROW_HEIGHT: f32 = 56.0;
const LIST_COUNT: usize = 1_000;
const MARKDOWN_CHARS: usize = 20_000;
const EDITOR_LINES: usize = 10_000;
/// 自動スクロールの速さ（ピクセル毎秒）。60 fps で1フレーム 25 px。
const SCROLL_SPEED: f64 = 1_500.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Empty,
    List,
    Stream,
    Editor,
}

impl Mode {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "empty" => Some(Mode::Empty),
            "list" => Some(Mode::List),
            "stream" => Some(Mode::Stream),
            "editor" => Some(Mode::Editor),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Mode::Empty => "empty",
            Mode::List => "list",
            Mode::Stream => "stream",
            Mode::Editor => "editor",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Config {
    mode: Mode,
    measure: bool,
    launch_ns: Option<u128>,
    start_secs: f64,
    run_secs: f64,
    stream_cps: f64,
    chunk_ms: u64,
    stream_fade: bool,
    focus: bool,
    /// true なら `on_next_frame` の連鎖、false なら render の中の `request_animation_frame`
    next_frame_driver: bool,
    /// true なら流し込みの刻みを OS のスレッドで作る
    thread_ticker: bool,
    quit_secs: Option<f64>,
}

fn env_parse<T: std::str::FromStr>(key: &str) -> Option<T> {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok())
}

fn env_flag(key: &str) -> bool {
    std::env::var(key).is_ok_and(|v| v == "1")
}

impl Config {
    fn from_env(arg_mode: Option<String>) -> Self {
        let env_mode = std::env::var("TERACLAW_MODE").ok();
        let mode = arg_mode
            .as_deref()
            .and_then(Mode::parse)
            .or_else(|| env_mode.as_deref().and_then(Mode::parse))
            .unwrap_or(Mode::Empty);
        Self {
            mode,
            measure: env_flag("TERACLAW_MEASURE"),
            launch_ns: env_parse("TERACLAW_LAUNCH_NS"),
            start_secs: env_parse("TERACLAW_START_SECS").unwrap_or(20.0),
            run_secs: env_parse("TERACLAW_RUN_SECS").unwrap_or(15.0),
            stream_cps: env_parse("TERACLAW_STREAM_CPS")
                .unwrap_or(300.0_f64)
                .max(1.0),
            chunk_ms: env_parse("TERACLAW_CHUNK_MS").unwrap_or(20).max(1),
            stream_fade: env_flag("TERACLAW_STREAM_FADE"),
            focus: env_flag("TERACLAW_FOCUS"),
            next_frame_driver: std::env::var("TERACLAW_DRIVER").is_ok_and(|v| v == "next_frame"),
            thread_ticker: std::env::var("TERACLAW_TICKER").is_ok_and(|v| v == "thread"),
            quit_secs: env_parse("TERACLAW_QUIT_SECS"),
        }
    }
}

fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// 計測の台本が読む1行を標準エラーに出す。
fn stat(line: &str) {
    eprintln!("TERACLAW_STAT {line}");
}

enum Phase {
    Waiting,
    Running(Instant),
    Done,
}

enum Body {
    Empty,
    List {
        items: Rc<Vec<Conversation>>,
        handle: UniformListScrollHandle,
    },
    Stream {
        state: Entity<TextViewState>,
        source: Rc<str>,
        /// 追記済みのバイト位置（常に文字の境界）
        pos: usize,
    },
    Editor {
        state: Entity<EditorState>,
    },
}

struct Bench {
    cfg: Config,
    main_started: Instant,
    first_render_done: bool,
    body: Body,
    frames: FrameStats,
    /// render の開始時刻（フレームの CPU の仕事の始点）
    render_started: Rc<Cell<Option<Instant>>>,
    /// render の開始から最後の要素の paint までの時間（ミリ秒）。自動スクロール中だけ記録
    work_ms: Rc<RefCell<Vec<f64>>>,
    phase: Phase,
    status: SharedString,
    /// 流し込みで足した回数と、最後に進み具合を出した経過秒
    chunks: u64,
    chars_pushed: u64,
    last_progress_secs: u64,
    _tasks: Vec<Task<()>>,
}

impl Bench {
    fn new(
        cfg: Config,
        main_started: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let build_started = Instant::now();
        let body = match cfg.mode {
            Mode::Empty => Body::Empty,
            Mode::List => Body::List {
                items: Rc::new(dummy::conversations(LIST_COUNT)),
                handle: UniformListScrollHandle::new(),
            },
            Mode::Stream => {
                let state = cx.new(|cx| TextViewState::markdown("", cx).scrollable(true));
                state
                    .read(cx)
                    .list_state()
                    .set_follow_mode(FollowMode::Tail);
                Body::Stream {
                    state,
                    source: dummy::long_markdown(MARKDOWN_CHARS).into(),
                    pos: 0,
                }
            }
            Mode::Editor => {
                // S4a: 行数の上限を決めるため、TERACLAW_MEASURE_EDITOR_LINES で行数を変えられる
                let lines = std::env::var("TERACLAW_MEASURE_EDITOR_LINES")
                    .ok()
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(EDITOR_LINES);
                let source = dummy::rust_source(lines);
                let state = cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language("rust")
                        .default_value(source)
                });
                Body::Editor { state }
            }
        };
        if cfg.measure {
            stat(&format!(
                "build_view mode={} ms={:.1}",
                cfg.mode.name(),
                build_started.elapsed().as_secs_f64() * 1000.0
            ));
        }

        let mut tasks = Vec::new();
        if cfg.mode != Mode::Empty {
            let start = Duration::from_secs_f64(cfg.start_secs.max(0.0));
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(start).await;
                let _ = this.update_in(cx, |this, window, cx| this.start_activity(window, cx));
            }));
        }
        if let Some(q) = cfg.quit_secs {
            tasks.push(cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(q.max(0.0)))
                    .await;
                cx.update(|cx| cx.quit());
            }));
        }

        Self {
            cfg,
            main_started,
            first_render_done: false,
            body,
            frames: FrameStats::default(),
            render_started: Rc::new(Cell::new(None)),
            work_ms: Rc::new(RefCell::new(Vec::new())),
            phase: Phase::Waiting,
            status: "Idle".into(),
            chunks: 0,
            chars_pushed: 0,
            last_progress_secs: 0,
            _tasks: tasks,
        }
    }

    fn start_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let started = Instant::now();
        self.phase = Phase::Running(started);
        stat(&format!(
            "activity_start mode={} since_main_s={:.2}",
            self.cfg.mode.name(),
            self.main_started.elapsed().as_secs_f64()
        ));
        match self.body {
            Body::List { .. } | Body::Editor { .. } => {
                self.status = "Auto-scrolling".into();
                if self.cfg.next_frame_driver {
                    let this = cx.entity().downgrade();
                    window.on_next_frame(move |window, cx| frame_tick(this, window, cx));
                }
            }
            Body::Stream { .. } => {
                self.status = "Streaming".into();
                let interval = Duration::from_millis(self.cfg.chunk_ms);
                if self.cfg.thread_ticker {
                    let (tx, rx) = smol::channel::bounded::<()>(64);
                    std::thread::spawn(move || {
                        // 受け手が閉じたら終わる。眠りの実際の長さも記録する（タイマーの間引きの切り分け）
                        let mut slept = Duration::ZERO;
                        let mut n = 0u32;
                        loop {
                            let t = Instant::now();
                            std::thread::sleep(interval);
                            slept += t.elapsed();
                            n += 1;
                            if n == 100 {
                                stat(&format!(
                                    "ticker_sleep avg_ms={:.1} requested_ms={}",
                                    slept.as_secs_f64() * 1000.0 / f64::from(n),
                                    interval.as_millis()
                                ));
                                slept = Duration::ZERO;
                                n = 0;
                            }
                            if tx.send_blocking(()).is_err() {
                                break;
                            }
                        }
                    });
                    self._tasks.push(cx.spawn(async move |this, cx| {
                        while rx.recv().await.is_ok() {
                            let more = this
                                .update(cx, |this, cx| this.push_chunk(cx))
                                .unwrap_or(false);
                            if !more {
                                break;
                            }
                        }
                    }));
                } else {
                    self._tasks.push(cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor().timer(interval).await;
                            let more = this
                                .update(cx, |this, cx| this.push_chunk(cx))
                                .unwrap_or(false);
                            if !more {
                                break;
                            }
                        }
                    }));
                }
            }
            Body::Empty => {}
        }
        cx.notify();
    }

    /// 流し込みの1回分を足す。続きがあれば true。
    fn push_chunk(&mut self, cx: &mut Context<Self>) -> bool {
        let elapsed = match self.phase {
            Phase::Running(t) => t.elapsed().as_secs_f64(),
            _ => return false,
        };
        let target_chars = (elapsed * self.cfg.stream_cps) as u64;
        let chunk_chars = usize::try_from(target_chars.saturating_sub(self.chars_pushed))
            .unwrap_or(usize::MAX)
            .max(1);
        let Body::Stream { state, source, pos } = &mut self.body else {
            return false;
        };
        let rest = source.get(*pos..).unwrap_or("");
        if rest.is_empty() {
            return false;
        }
        let end = rest
            .char_indices()
            .nth(chunk_chars)
            .map_or(rest.len(), |(i, _)| i);
        let chunk = rest.get(..end).unwrap_or("").to_string();
        *pos += end;
        self.chunks += 1;
        self.chars_pushed += chunk.chars().count() as u64;
        if let Phase::Running(t) = self.phase {
            let secs = t.elapsed().as_secs();
            if secs >= self.last_progress_secs + 5 {
                self.last_progress_secs = secs;
                stat(&format!(
                    "progress mode=stream elapsed_s={:.1} chunks={} chars={}",
                    t.elapsed().as_secs_f64(),
                    self.chunks,
                    self.chars_pushed
                ));
            }
        }
        let done = *pos >= source.len();
        let total_chars = if done { source.chars().count() } else { 0 };
        state.update(cx, |s, cx| s.push_str(&chunk, cx));
        if done {
            let elapsed = match self.phase {
                Phase::Running(t) => t.elapsed().as_secs_f64(),
                _ => 0.0,
            };
            stat(&format!(
                "activity_end mode=stream elapsed_s={elapsed:.2} chars={total_chars} chunks={}",
                self.chunks
            ));
            self.phase = Phase::Done;
            self.status = "Streaming done".into();
            cx.notify();
        }
        !done
    }

    /// 自動スクロールの1フレーム分。続けるなら true。
    /// `notify` が false のときは呼び出し側（render）が次のフレームを頼む。
    fn on_frame(&mut self, notify: bool, cx: &mut Context<Self>) -> bool {
        let Phase::Running(started) = self.phase else {
            return false;
        };
        let now = Instant::now();
        self.frames.tick(now);
        let elapsed = now.duration_since(started).as_secs_f64();
        if elapsed >= self.cfg.run_secs {
            let label = format!("frames mode={}", self.cfg.mode.name());
            match self.frames.summary() {
                Some(s) => eprintln!("{}", s.line(&label)),
                None => stat(&format!("{label} frames=0")),
            }
            let work = self.work_ms.borrow();
            if let Some(s) = stats::summarize(&work) {
                stat(&format!(
                    "work mode={} frames={} avg_ms={:.2} max_ms={:.2} p99_ms={:.2} over_16_7_pct={:.2}",
                    self.cfg.mode.name(),
                    s.frames,
                    s.avg_ms,
                    s.max_ms,
                    s.p99_ms,
                    s.over_budget_pct
                ));
            }
            stat(&format!(
                "activity_end mode={} elapsed_s={elapsed:.2}",
                self.cfg.mode.name()
            ));
            self.phase = Phase::Done;
            self.status = "Auto-scroll done".into();
            if notify {
                cx.notify();
            }
            return false;
        }
        let travel = elapsed * SCROLL_SPEED;
        match &self.body {
            Body::List { handle, .. } => {
                let base = handle.0.borrow().base_handle.clone();
                let max = f64::from(f32::from(base.max_offset().y.abs()));
                let y = triangle(travel, max);
                base.set_offset(point(px(0.), px(-(y as f32))));
            }
            Body::Editor { state } => {
                state.update(cx, |s, cx| {
                    let max = (s.content_height_f64() - 600.0).max(0.0);
                    let y = triangle(travel, max);
                    s.set_scroll_y_f64(-y, cx);
                });
            }
            _ => {}
        }
        if notify {
            cx.notify();
        }
        true
    }
}

/// 0 → max → 0 を往復する位置。
fn triangle(travel: f64, max: f64) -> f64 {
    if max <= 0.0 {
        return 0.0;
    }
    let period = max * 2.0;
    let t = travel % period;
    if t > max { period - t } else { t }
}

fn frame_tick(this: WeakEntity<Bench>, window: &mut Window, cx: &mut App) {
    let keep = this
        .update(cx, |b, cx| b.on_frame(true, cx))
        .unwrap_or(false);
    if keep {
        window.on_next_frame(move |window, cx| frame_tick(this, window, cx));
    }
}

fn status_color(status: Status, cx: &App) -> Hsla {
    let theme = cx.theme();
    match status {
        Status::Running => theme.info,
        Status::Waiting => theme.warning,
        Status::Error => theme.danger,
        Status::Done => theme.success,
    }
}

impl Render for Bench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measuring_work = matches!(self.phase, Phase::Running(_));
        self.render_started.set(Some(Instant::now()));
        if !self.first_render_done {
            self.first_render_done = true;
            if self.cfg.measure {
                let main_started = self.main_started;
                let launch_ns = self.cfg.launch_ns;
                let mode = self.cfg.mode.name();
                let render_ms = main_started.elapsed().as_secs_f64() * 1000.0;
                // 最初のフレームを描き終えた直後に呼ばれる
                window.on_next_frame(move |_, _| {
                    let main_ms = main_started.elapsed().as_secs_f64() * 1000.0;
                    let launch = launch_ns
                        .map(|l| format!("{:.1}", now_ns().saturating_sub(l) as f64 / 1e6))
                        .unwrap_or_else(|| "NA".into());
                    stat(&format!(
                        "first_frame mode={mode} first_render_since_main_ms={render_ms:.1} since_main_ms={main_ms:.1} since_launch_ms={launch}"
                    ));
                });
            }
        }

        if !self.cfg.next_frame_driver
            && matches!(self.phase, Phase::Running(_))
            && matches!(self.body, Body::List { .. } | Body::Editor { .. })
            && self.on_frame(false, cx)
        {
            window.request_animation_frame();
        }

        let theme = cx.theme();
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;
        let bg = theme.background;

        let body: AnyElement = match &self.body {
            Body::Empty => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted)
                .child(format!(
                    "teraclaw v{}(S0: empty window)",
                    teraclaw_core::VERSION
                ))
                .into_any_element(),
            Body::List { items, handle } => {
                let items = items.clone();
                let colors: [Hsla; 4] = [
                    status_color(Status::Running, cx),
                    status_color(Status::Waiting, cx),
                    status_color(Status::Error, cx),
                    status_color(Status::Done, cx),
                ];
                uniform_list("conversations", items.len(), move |range, _, _| {
                    range
                        .filter_map(|i| items.get(i).map(|c| (i, c)))
                        .map(|(i, c)| {
                            let color = match c.status {
                                Status::Running => colors[0],
                                Status::Waiting => colors[1],
                                Status::Error => colors[2],
                                Status::Done => colors[3],
                            };
                            v_flex()
                                .id(i)
                                .w_full()
                                .h(px(ROW_HEIGHT))
                                .px_3()
                                .py_1()
                                .gap_0p5()
                                .border_b_1()
                                .border_color(border)
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(div().size(px(8.)).rounded_full().bg(color))
                                        .child(
                                            div()
                                                .flex_1()
                                                .truncate()
                                                .text_color(fg)
                                                .child(SharedString::from(c.title.clone())),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(SharedString::from(c.time.clone())),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .text_sm()
                                        .text_color(muted)
                                        .child(div().text_color(color).child(c.status.label()))
                                        .child(c.project)
                                        .child(
                                            div()
                                                .flex_1()
                                                .truncate()
                                                .child(SharedString::from(c.last_message.clone())),
                                        ),
                                )
                        })
                        .collect::<Vec<_>>()
                })
                .track_scroll(handle)
                .size_full()
                .into_any_element()
            }
            Body::Stream { state, .. } => div()
                .size_full()
                .p_4()
                .child(
                    TextView::new(state)
                        .stream_fade(self.cfg.stream_fade)
                        .size_full(),
                )
                .into_any_element(),
            Body::Editor { state } => div()
                .size_full()
                .child(Editor::new(state).h_full())
                .into_any_element(),
        };

        v_flex()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .child(div().flex_1().min_h_0().overflow_hidden().child(body))
            .child(
                h_flex()
                    .h(px(24.))
                    .px_3()
                    .gap_3()
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child(format!("Mode: {}", self.cfg.mode.name()))
                    .child(self.status.clone())
                    .child(div().flex_1())
                    .child(format!("v{}", teraclaw_core::VERSION)),
            )
            .child({
                // 最後に paint される要素で、render の開始からの CPU の仕事の時間を記録する
                let started = self.render_started.clone();
                let work = self.work_ms.clone();
                canvas(
                    |_, _, _| {},
                    move |_, _, _, _| {
                        if measuring_work && let Some(t) = started.take() {
                            work.borrow_mut().push(t.elapsed().as_secs_f64() * 1000.0);
                        }
                    },
                )
                .absolute()
                .size_0()
            })
    }
}

/// 計測用の画面を開く。`mode` は `empty`・`list`・`stream`・`editor`（省略・不明なら `empty`）。
pub fn run(mode: Option<String>, main_started: Instant) {
    let cfg = Config::from_env(mode);
    if env_flag("TERACLAW_NO_APP_NAP") {
        app_nap::disable();
    }
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: cfg.focus,
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Bench::new(cfg, main_started, window, cx))
            })
            .detach_and_log_err(cx);
            if cfg.focus {
                cx.activate(true);
            }
        });
}
