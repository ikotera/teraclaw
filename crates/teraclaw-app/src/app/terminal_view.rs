//! E ターミナルの 1 つの端末の画面（S4d）。
//!
//! 端末の中身は `teraclaw-terminal`（GUI 非依存）。この画面は、写し（[`Snapshot`]）を桁の格子に
//! 描き、キー・文字の入力（IME を含む）・マウス・ホイールを端末へ送るだけ。teraclaw の他の画面
//! （会話・エディタ・Files）には依存しない（R-048: 将来 teranote 等へ移せるように、依存は GPUI Kit と
//! `teraclaw-terminal` だけにする）。
//!
//! - 描画: `canvas` の中で、行ごとに「同じ見た目の文字の連続」を `shape_line` し、桁の幅を固定して
//!   置く（全角は 2 桁）。背景・選択・カーソル・変換中の文字は四角で塗る。
//! - 文字の入力: 文字のキーはここで処理せず、OS の文字の入力（`EntityInputHandler`）で受ける。
//!   日本語の変換中の文字（marked text）はカーソルの位置に重ねて描き、確定したら端末へ送る。
//! - 文字にならないキー（Return・矢印・Ctrl＋文字 等）は `on_key_down` で端末のバイト列にして送る。
//! - 出力の知らせは PTY のスレッドから来る。描き直しは [`Throttle`] で 16 ms に 1 回までにする。
//!   カーソルは点滅させない（窓が裏・フォーカスが無いときに描き直さないため。S3 の気づき）。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_terminal::{
    CursorKind, Key, Mods, Named, Next, Notice, Palette, Rgb, SelectKind, Session, SessionOptions,
    ShellSpec, Snapshot, Throttle,
};

// 端末の中の操作（キーの割り当ては使う側のアプリが `bind_keys` で行う。文脈は "Terminal"）
actions!(
    terminal,
    [
        TerminalCopy,
        TerminalPaste,
        TerminalSelectAll,
        TerminalTab,
        TerminalBackTab
    ]
);

/// 端末の中のキーの割り当て（⌘C・⌘V・⌘A、Tab・⇧Tab を端末へ。深い文脈の割り当ては Kit の Root の
/// Tab＝フォーカスの移動より先に効く）。
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-c", TerminalCopy, Some("Terminal")),
        KeyBinding::new("cmd-v", TerminalPaste, Some("Terminal")),
        KeyBinding::new("cmd-a", TerminalSelectAll, Some("Terminal")),
        KeyBinding::new("tab", TerminalTab, Some("Terminal")),
        KeyBinding::new("shift-tab", TerminalBackTab, Some("Terminal")),
    ]);
}

/// 端末の配色（明暗の組）。起動時に Zed のテーマの `terminal.ansi.*` から作る（`mod.rs`）。
#[derive(Clone, Debug)]
pub struct TerminalPalettes {
    pub light: Palette,
    pub dark: Palette,
}

impl Global for TerminalPalettes {}

impl Default for TerminalPalettes {
    fn default() -> Self {
        Self {
            light: Palette::default_light(),
            dark: Palette::default_dark(),
        }
    }
}

/// 今の外観の配色。
pub fn palette_for(cx: &App) -> Palette {
    let dark = cx.theme().is_dark();
    let p = cx
        .try_global::<TerminalPalettes>()
        .cloned()
        .unwrap_or_default();
    if dark { p.dark } else { p.light }
}

/// 余白（ピクセル）。
const PAD: f32 = 4.0;

fn hsla(c: Rgb) -> Hsla {
    Rgba {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

/// 字と格子の大きさ。
#[derive(Clone, Debug, PartialEq)]
struct Metrics {
    font: Font,
    font_size: Pixels,
    cell_w: Pixels,
    line_h: Pixels,
}

fn metrics(window: &Window, cx: &App) -> Metrics {
    let t = cx.theme();
    let font = font(t.mono_font_family.clone());
    let font_size = t.mono_font_size.max(px(9.));
    let ts = window.text_system();
    let id = ts.resolve_font(&font);
    let cell_w = ts
        .advance(id, font_size, 'm')
        .map(|s| s.width)
        .unwrap_or(font_size * 0.6);
    let line_h = (font_size * 1.3).round();
    Metrics {
        font,
        font_size,
        cell_w: cell_w.max(px(1.)),
        line_h: line_h.max(px(1.)),
    }
}

/// 窓の位置 → 格子の（行, 桁, 右半分か）。
fn grid_pos(
    bounds: Bounds<Pixels>,
    m: &Metrics,
    pos: Point<Pixels>,
    cols: usize,
    lines: usize,
) -> (usize, usize, bool) {
    let x = f32::from(pos.x - bounds.origin.x) - PAD;
    let y = f32::from(pos.y - bounds.origin.y) - PAD;
    let cw = f32::from(m.cell_w);
    let lh = f32::from(m.line_h);
    let col_f = (x / cw).max(0.0);
    let col = (col_f as usize).min(cols.saturating_sub(1));
    let line = ((y / lh).max(0.0) as usize).min(lines.saturating_sub(1));
    (line, col, col_f.fract() >= 0.5)
}

/// GPUI のキー → 端末のキー（文字にならないキーと、Ctrl・Option を伴う文字）。
pub fn to_terminal_key(ks: &Keystroke) -> Option<(Key, Mods)> {
    let m = ks.modifiers;
    let mods = Mods {
        shift: m.shift,
        ctrl: m.control,
        alt: m.alt,
        cmd: m.platform,
    };
    let named = |n| Some((Key::Named(n), mods));
    match ks.key.as_str() {
        "enter" => named(Named::Enter),
        "backspace" => named(Named::Backspace),
        "tab" => named(Named::Tab),
        "escape" => named(Named::Escape),
        "up" => named(Named::Up),
        "down" => named(Named::Down),
        "left" => named(Named::Left),
        "right" => named(Named::Right),
        "home" => named(Named::Home),
        "end" => named(Named::End),
        "pageup" => named(Named::PageUp),
        "pagedown" => named(Named::PageDown),
        "insert" => named(Named::Insert),
        "delete" => named(Named::Delete),
        "space" => Some((Key::Char(' '), mods)),
        k => {
            if let Some(n) = k.strip_prefix('f').and_then(|d| d.parse::<u8>().ok())
                && (1..=12).contains(&n)
            {
                return named(Named::F(n));
            }
            let mut chars = k.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some((Key::Char(c), mods)),
                _ => None,
            }
        }
    }
}

/// 画面へ知らせること。
pub enum TerminalViewEvent {
    /// 題名・終了・ベルが変わった（タブの帯を描き直す）。
    Changed,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

/// 1 つの端末の画面。
pub struct TerminalView {
    session: Option<Session>,
    error: Option<String>,
    focus: FocusHandle,
    cwd: PathBuf,
    default_title: String,
    title: Option<String>,
    exited: Option<Option<i32>>,
    /// 選んでいないときに鳴ったベル。
    pub bell: bool,
    /// 変換中の文字（IME）。
    marked: Option<String>,
    marked_selected: Option<Range<usize>>,
    // 直前の描画の結果（マウス・IME の位置の計算に使う）
    bounds: Option<Bounds<Pixels>>,
    metrics: Option<Metrics>,
    grid: (usize, usize),
    cursor_cell: Option<(usize, usize)>,
    selecting: bool,
    scroll_px: f32,
    dark: Option<bool>,
    throttle: Throttle,
    _pump: Option<Task<()>>,
}

/// 描画の 1 フレーム分（`canvas` の prepaint → paint へ渡す）。
pub struct Frame {
    snap: Option<Snapshot>,
    m: Metrics,
    palette: Palette,
    marked: Option<String>,
    focus: FocusHandle,
    view: Entity<TerminalView>,
}

impl TerminalView {
    /// 端末を起動する（`pump` が偽なら出力の知らせを受けない。試験用）。
    pub fn new(mut opts: SessionOptions, pump: bool, cx: &mut Context<Self>) -> Self {
        opts.palette = palette_for(cx);
        let cwd = opts.cwd.clone();
        let (tx, rx) = smol::channel::bounded::<()>(1);
        let wake = move || {
            let _ = tx.try_send(());
        };
        let (session, error) = match Session::spawn(opts, wake) {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(format!("Could not start the shell: {e}"))),
        };
        let task = (pump && session.is_some()).then(|| {
            cx.spawn(async move |this, cx| {
                while rx.recv().await.is_ok() {
                    // 出力が続くときは 16 ms に 1 回までにまとめる
                    let wait = this
                        .update(cx, |v, _| v.throttle.on_wake(Instant::now()))
                        .ok();
                    match wait {
                        None => break,
                        Some(Next::After(d)) => cx.background_executor().timer(d).await,
                        Some(Next::Now) => {}
                    }
                    while rx.try_recv().is_ok() {}
                    if this.update(cx, |v, cx| v.poll(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        Self {
            session,
            error,
            focus: cx.focus_handle(),
            default_title: default_title(&cwd),
            cwd,
            title: None,
            exited: None,
            bell: false,
            marked: None,
            marked_selected: None,
            bounds: None,
            metrics: None,
            grid: (0, 0),
            cursor_cell: None,
            selecting: false,
            scroll_px: 0.0,
            dark: None,
            throttle: Throttle::default(),
            _pump: task,
        }
    }

    /// 利用者のログインシェルを `cwd` で起動するときの指定。
    pub fn options(shell: ShellSpec, cwd: PathBuf) -> SessionOptions {
        let parent: Vec<(String, String)> = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect();
        let mut o = SessionOptions::new(shell, cwd);
        o.env = teraclaw_terminal::child_env(
            parent.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            env!("CARGO_PKG_VERSION"),
        );
        o
    }

    /// 出力の知らせを処理する（題名・終了・ベル・描き直し）。
    pub fn poll(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let mut changed = false;
        for n in s.take_notices() {
            match n {
                Notice::Title(t) => {
                    self.title = t.filter(|t| !t.is_empty());
                    changed = true;
                }
                Notice::Bell => {
                    self.bell = true;
                    changed = true;
                }
                Notice::Exited(code) => {
                    self.exited = Some(code);
                    changed = true;
                }
            }
        }
        if self.exited.is_none()
            && let Some(code) = s.exited()
        {
            self.exited = Some(code);
            changed = true;
        }
        let dirty = s.take_dirty();
        self.throttle.drew(Instant::now());
        if changed {
            cx.emit(TerminalViewEvent::Changed);
        }
        if dirty || changed {
            cx.notify();
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// タブに出す題名。
    pub fn title(&self) -> String {
        let base = self
            .title
            .clone()
            .unwrap_or_else(|| self.default_title.clone());
        if self.exited.is_some() {
            format!("{base} (exited)")
        } else {
            base
        }
    }

    /// シェル以外のプロセスが前面で動いているか（閉じる前の確認）。
    pub fn is_busy(&self) -> bool {
        self.session.as_ref().is_some_and(Session::is_busy)
    }

    /// 変換中の文字（試験用）。
    #[cfg(test)]
    pub fn marked_text(&self) -> Option<&str> {
        self.marked.as_deref()
    }

    /// 閉じる（子のプロセスを止める）。
    pub fn shutdown(&mut self) {
        if let Some(s) = self.session.as_mut() {
            s.shutdown();
        }
    }

    fn live(&self) -> Option<&Session> {
        self.session.as_ref().filter(|_| self.exited.is_none())
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // 変換中のキーは IME が先に受ける（gpui の macOS の実装）。ここに来ても送らない
        if self.marked.is_some() {
            return;
        }
        let Some(s) = self.live() else { return };
        let Some((key, mods)) = to_terminal_key(&ev.keystroke) else {
            return;
        };
        if s.key(&key, mods, false) {
            self.bell = false;
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_tab(&mut self, _: &TerminalTab, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.live() {
            s.key(&Key::Named(Named::Tab), Mods::NONE, false);
            cx.notify();
        }
    }

    fn on_back_tab(&mut self, _: &TerminalBackTab, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.live() {
            let shift = Mods {
                shift: true,
                ..Mods::NONE
            };
            s.key(&Key::Named(Named::Tab), shift, false);
            cx.notify();
        }
    }

    fn on_copy(&mut self, _: &TerminalCopy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.session.as_ref().and_then(Session::selection_text) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn on_paste(&mut self, _: &TerminalPaste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        if let Some(s) = self.live() {
            s.paste(&text);
            cx.notify();
        }
    }

    fn on_select_all(&mut self, _: &TerminalSelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &self.session {
            s.select_all();
            cx.notify();
        }
    }

    fn cell_at(&self, pos: Point<Pixels>) -> Option<(usize, usize, bool)> {
        let b = self.bounds?;
        let m = self.metrics.as_ref()?;
        let (cols, lines) = self.grid;
        (cols > 0 && lines > 0).then(|| grid_pos(b, m, pos, cols, lines))
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.bell = false;
        let Some((line, col, right)) = self.cell_at(ev.position) else {
            return;
        };
        let Some(s) = &self.session else { return };
        // 端末のプログラムがマウスを求めているときは選択しない（Shift で選べる。Terminal と同じ）
        if s.modes().mouse_report && !ev.modifiers.shift {
            return;
        }
        let kind = match ev.click_count {
            0 | 1 => SelectKind::Simple,
            2 => SelectKind::Word,
            _ => SelectKind::Line,
        };
        s.select_start(kind, line, col, right);
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some((line, col, right)) = self.cell_at(ev.position) else {
            return;
        };
        if let Some(s) = &self.session {
            s.select_update(line, col, right);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        self.selecting = false;
        // 押しただけ（動かさない）の選択は外す
        if let Some(s) = &self.session
            && s.selection_text().is_none()
        {
            s.clear_selection();
        }
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.metrics.clone() else {
            return;
        };
        let lines = match ev.delta {
            ScrollDelta::Lines(p) => p.y.round() as i32,
            ScrollDelta::Pixels(p) => {
                self.scroll_px += f32::from(p.y);
                let lh = f32::from(m.line_h);
                let n = (self.scroll_px / lh).trunc();
                self.scroll_px -= n * lh;
                n as i32
            }
        };
        if lines == 0 {
            return;
        }
        let (line, col, _) = self.cell_at(ev.position).unwrap_or((0, 0, false));
        if let Some(s) = &self.session {
            let mods = Mods {
                shift: ev.modifiers.shift,
                ctrl: ev.modifiers.control,
                alt: ev.modifiers.alt,
                cmd: ev.modifiers.platform,
            };
            s.wheel(lines, col, line, mods);
            cx.notify();
        }
    }

    /// 描く前の準備: 大きさを端末へ伝え、写しを取る。
    fn prepare(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Frame {
        let m = metrics(window, cx);
        let cols = ((f32::from(bounds.size.width) - 2.0 * PAD) / f32::from(m.cell_w)).floor();
        let lines = ((f32::from(bounds.size.height) - 2.0 * PAD) / f32::from(m.line_h)).floor();
        let cols = (cols.max(2.0) as usize).min(1000);
        let lines = (lines.max(1.0) as usize).min(500);
        let palette = palette_for(cx);
        let dark = cx.theme().is_dark();
        let focused = self.focus.is_focused(window);
        let snap = self.session.as_ref().map(|s| {
            if self.dark != Some(dark) {
                s.set_palette(palette.clone());
            }
            s.resize(
                cols as u16,
                lines as u16,
                f32::from(m.cell_w).round() as u16,
                f32::from(m.line_h).round() as u16,
            );
            s.snapshot(focused)
        });
        self.dark = Some(dark);
        self.bounds = Some(bounds);
        self.grid = snap.as_ref().map_or((cols, lines), |s| (s.cols, s.lines));
        self.cursor_cell = snap
            .as_ref()
            .and_then(|s| s.cursor.map(|c| (c.line, c.col)))
            .or(self.cursor_cell);
        self.metrics = Some(m.clone());
        Frame {
            snap,
            m,
            palette,
            marked: self.marked.clone(),
            focus: self.focus.clone(),
            view: cx.entity(),
        }
    }

    fn cursor_bounds(&self) -> Option<Bounds<Pixels>> {
        let b = self.bounds?;
        let m = self.metrics.as_ref()?;
        let (line, col) = self.cursor_cell?;
        Some(Bounds::new(
            point(
                b.origin.x + px(PAD) + m.cell_w * col as f32,
                b.origin.y + px(PAD) + m.line_h * line as f32,
            ),
            size(m.cell_w, m.line_h),
        ))
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn default_title(cwd: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && cwd == home
    {
        return "~".into();
    }
    cwd.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| cwd.to_string_lossy().into_owned())
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn run_font(m: &Metrics, bold: bool, italic: bool) -> Font {
    let mut f = m.font.clone();
    if bold {
        f.weight = FontWeight::BOLD;
    }
    if italic {
        f.style = FontStyle::Italic;
    }
    f
}

/// 1 つの連続を描く（描く内容と GPUI の文脈をそのまま受け取る）。
#[allow(clippy::too_many_arguments)]
fn paint_text(
    origin: Point<Pixels>,
    text: &str,
    width_cells: f32,
    font: Font,
    color: Hsla,
    underline: bool,
    strike: bool,
    m: &Metrics,
    window: &mut Window,
    cx: &mut App,
) {
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: underline.then_some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: strike.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(color),
        }),
    };
    let line = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        m.font_size,
        &[run],
        Some(m.cell_w * width_cells),
    );
    let _ = line.paint(origin, m.line_h, TextAlign::Left, None, window, cx);
}

/// 1 フレームを描く。
fn paint_frame(bounds: Bounds<Pixels>, f: Frame, window: &mut Window, cx: &mut App) {
    window.handle_input(
        &f.focus,
        ElementInputHandler::new(bounds, f.view.clone()),
        cx,
    );
    let m = &f.m;
    let Some(snap) = f.snap else { return };
    window.paint_quad(fill(bounds, hsla(snap.background)));
    let origin = bounds.origin + point(px(PAD), px(PAD));
    let at =
        |line: usize, col: usize| origin + point(m.cell_w * col as f32, m.line_h * line as f32);
    // 背景（既定と違う色・選択）
    for (li, row) in snap.rows.iter().enumerate() {
        for r in &row.runs {
            if r.style.bg != snap.background {
                window.paint_quad(fill(
                    Bounds::new(at(li, r.col), size(m.cell_w * r.cells as f32, m.line_h)),
                    hsla(r.style.bg),
                ));
            }
        }
    }
    // 文字
    for (li, row) in snap.rows.iter().enumerate() {
        for r in &row.runs {
            if r.text.trim().is_empty() && !r.style.underline && !r.style.strike {
                continue;
            }
            let per_char = if r.wide { 2.0 } else { 1.0 };
            paint_text(
                at(li, r.col),
                &r.text,
                per_char,
                run_font(m, r.style.bold, r.style.italic),
                hsla(r.style.fg),
                r.style.underline,
                r.style.strike,
                m,
                window,
                cx,
            );
        }
    }
    // 変換中の文字（IME）はカーソルの位置に重ね、カーソルは描かない
    if let Some(cursor) = snap.cursor {
        let pos = at(cursor.line, cursor.col);
        if let Some(text) = f.marked.as_deref().filter(|t| !t.is_empty()) {
            let cells: usize = text
                .chars()
                .map(|c| if (c as u32) >= 0x1100 { 2 } else { 1 })
                .sum();
            window.paint_quad(fill(
                Bounds::new(pos, size(m.cell_w * cells as f32, m.line_h)),
                hsla(snap.background),
            ));
            let run = TextRun {
                len: text.len(),
                font: m.font.clone(),
                color: hsla(f.palette.foreground),
                background_color: None,
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(hsla(f.palette.foreground)),
                    wavy: false,
                }),
                strikethrough: None,
            };
            let line = window.text_system().shape_line(
                SharedString::from(text.to_owned()),
                m.font_size,
                &[run],
                None,
            );
            let _ = line.paint(pos, m.line_h, TextAlign::Left, None, window, cx);
        } else {
            let w = m.cell_w * if cursor.wide { 2.0 } else { 1.0 };
            let color = hsla(f.palette.cursor);
            match cursor.kind {
                CursorKind::Block => {
                    window.paint_quad(fill(Bounds::new(pos, size(w, m.line_h)), color));
                    // カーソルの下の文字を地の色で描き直す
                    if let Some(row) = snap.rows.get(cursor.line)
                        && let Some(r) = row
                            .runs
                            .iter()
                            .find(|r| r.col <= cursor.col && cursor.col < r.col + r.cells)
                    {
                        let step = if r.wide { 2 } else { 1 };
                        let idx = (cursor.col - r.col) / step;
                        if let Some(ch) = r.text.chars().nth(idx) {
                            paint_text(
                                pos,
                                &ch.to_string(),
                                step as f32,
                                run_font(m, r.style.bold, r.style.italic),
                                hsla(snap.background),
                                false,
                                false,
                                m,
                                window,
                                cx,
                            );
                        }
                    }
                }
                CursorKind::Hollow => {
                    window.paint_quad(outline(
                        Bounds::new(pos, size(w, m.line_h)),
                        color,
                        BorderStyle::Solid,
                    ));
                }
                CursorKind::Beam => {
                    window.paint_quad(fill(Bounds::new(pos, size(px(2.), m.line_h)), color));
                }
                CursorKind::Underline => {
                    window.paint_quad(fill(
                        Bounds::new(pos + point(px(0.), m.line_h - px(2.)), size(w, px(2.))),
                        color,
                    ));
                }
            }
        }
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.marked.clone().unwrap_or_default();
        let units: Vec<u16> = text.encode_utf16().collect();
        let end = range.end.min(units.len());
        let start = range.start.min(end);
        *adjusted = Some(start..end);
        Some(String::from_utf16_lossy(&units[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.marked.as_deref().map_or(0, utf16_len);
        let range = self.marked_selected.clone().unwrap_or(len..len);
        Some(UTF16Selection {
            range,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_deref().map(|t| 0..utf16_len(t))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.marked_selected = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 確定（IME の確定、または普通の文字のキー）: 変換中の文字を消して端末へ送る
        self.marked = None;
        self.marked_selected = None;
        if !text.is_empty()
            && let Some(s) = self.live()
        {
            s.write_text(text);
            self.bell = false;
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 変換中: 端末へは送らず、カーソルの位置に重ねて描くだけ
        if new_text.is_empty() {
            self.marked = None;
            self.marked_selected = None;
        } else {
            self.marked = Some(new_text.to_owned());
            self.marked_selected = new_selected;
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // 変換の候補の窓をカーソルの下に出す
        self.cursor_bounds()
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let palette = palette_for(cx);
        let entity = cx.entity();
        let exited = self.exited;
        v_flex()
            .id("terminal-view")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .bg(hsla(palette.background))
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_back_tab))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_select_all))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .when_some(self.error.clone(), |d, e| {
                d.child(div().p_2().text_color(t.danger).text_size(px(12.)).child(e))
            })
            .when(self.error.is_none(), |d| {
                d.child(
                    canvas(
                        move |bounds, window, cx| {
                            entity.update(cx, |v, cx| v.prepare(bounds, window, cx))
                        },
                        paint_frame,
                    )
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                )
            })
            .when_some(exited, |d, code| {
                let msg = match code {
                    Some(c) => format!("[Process completed with exit code {c}]"),
                    None => "[Process completed]".to_owned(),
                };
                d.child(
                    div()
                        .flex_none()
                        .px_2()
                        .py_0p5()
                        .text_size(px(11.))
                        .text_color(t.muted_foreground)
                        .bg(t.muted)
                        .child(msg),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Metrics, PAD, grid_pos, to_terminal_key};
    use gpui_kit::{Bounds, Keystroke, font, point, px, size};
    use teraclaw_terminal::{Key, Named};

    /// R-048: この画面は GPUI Kit と teraclaw-terminal だけに依存する（teranote 等へ移せるように）。
    #[test]
    fn view_depends_only_on_kit_and_terminal_core() {
        let src = include_str!("terminal_view.rs");
        let body = src.split("#[cfg(test)]").next().unwrap_or(src);
        for line in body.lines() {
            let l = line.trim_start();
            if l.starts_with("use ") {
                assert!(
                    l.starts_with("use std::")
                        || l.starts_with("use gpui_kit::")
                        || l.starts_with("use teraclaw_terminal::"),
                    "unexpected dependency: {l}"
                );
            }
            assert!(!l.contains("crate::"), "unexpected dependency: {l}");
            assert!(!l.contains("super::"), "unexpected dependency: {l}");
        }
    }

    #[test]
    fn keystrokes_map_to_terminal_keys() {
        let k = |s: &'static str| Keystroke::parse(s).ok().and_then(|ks| to_terminal_key(&ks));
        assert_eq!(k("enter").map(|x| x.0), Some(Key::Named(Named::Enter)));
        assert_eq!(k("f5").map(|x| x.0), Some(Key::Named(Named::F(5))));
        let (key, mods) = k("ctrl-c").unwrap_or_else(|| panic!("ctrl-c"));
        assert_eq!(key, Key::Char('c'));
        assert!(mods.ctrl);
        assert!(k("cmd-v").is_some_and(|(_, m)| m.cmd));
        assert_eq!(k("space").map(|x| x.0), Some(Key::Char(' ')));
    }

    #[test]
    fn positions_map_to_cells() {
        let m = Metrics {
            font: font("Menlo"),
            font_size: px(12.),
            cell_w: px(8.),
            line_h: px(16.),
        };
        let b = Bounds::new(point(px(100.), px(50.)), size(px(400.), px(200.)));
        let p = |x: f32, y: f32| point(px(100. + PAD + x), px(50. + PAD + y));
        assert_eq!(grid_pos(b, &m, p(0., 0.), 40, 10), (0, 0, false));
        assert_eq!(
            grid_pos(b, &m, p(8. * 3. + 6., 16. * 2. + 1.), 40, 10),
            (2, 3, true)
        );
        // 外側は端に寄せる
        assert_eq!(grid_pos(b, &m, p(-50., -50.), 40, 10), (0, 0, false));
        assert_eq!(grid_pos(b, &m, p(9999., 9999.), 40, 10).0, 9);
    }
}

/// 試験用の窓（GPUI の本物のイベント経路）で、本物の PTY と往復する。シェルは `/bin/sh`、
/// `HOME`・作業フォルダは一時フォルダ（利用者のシェルの設定を読ませない）。入力は架空の文字。
#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
pub(crate) mod gui_tests {
    // `use super::*` は gpui の `test` 属性まで取り込み、展開が止まるので個別に取り込む
    use super::{PAD, TerminalView};
    use gpui_kit::{
        ClipboardItem, Entity, EntityInputHandler, Modifiers, MouseButton, TestAppContext,
        VisualTestContext, point, px,
    };
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use teraclaw_terminal::{SessionOptions, ShellSpec, Snapshot};

    pub(crate) struct Dir(pub(crate) PathBuf);

    impl Dir {
        pub(crate) fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let p = std::env::temp_dir().join(format!(
                "teraclaw-terminal-view-{tag}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn options(dir: &Dir) -> SessionOptions {
        let mut env: HashMap<String, String> =
            teraclaw_terminal::child_env(std::iter::empty::<(&str, &str)>(), "test");
        let d = dir.0.to_string_lossy().into_owned();
        for (k, v) in [
            ("HOME", d.as_str()),
            ("ZDOTDIR", d.as_str()),
            ("ENV", ""),
            ("BASH_ENV", ""),
            ("PS1", "$ "),
            ("HISTFILE", "/dev/null"),
            ("LANG", "en_US.UTF-8"),
        ] {
            env.insert(k.into(), v.into());
        }
        let mut o = SessionOptions::new(ShellSpec::new("/bin/sh", Vec::new()), dir.0.clone());
        o.env = env;
        o
    }

    fn open<'a>(
        dir: &Dir,
        cx: &'a mut TestAppContext,
    ) -> (Entity<TerminalView>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::bind_keys(cx);
        });
        let opts = options(dir);
        let (view, cx) = cx.add_window_view(|_, cx| TerminalView::new(opts, false, cx));
        view.update_in(cx, |v, window, cx| {
            let f = v.focus.clone();
            window.focus(&f, cx);
        });
        draw(cx);
        (view, cx)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn snap(view: &Entity<TerminalView>, cx: &mut VisualTestContext) -> Snapshot {
        view.read_with(cx, |v, _| v.session().unwrap().snapshot(true))
    }

    fn wait(
        view: &Entity<TerminalView>,
        cx: &mut VisualTestContext,
        what: &str,
        pred: impl Fn(&Snapshot) -> bool,
    ) -> Snapshot {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            draw(cx);
            let s = snap(view, cx);
            if pred(&s) {
                return s;
            }
            assert!(
                Instant::now() < until,
                "timed out waiting for {what}; screen:\n{}",
                s.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn rows_eq(s: &Snapshot, line: &str) -> usize {
        s.rows.iter().filter(|r| r.text() == line).count()
    }

    fn busy(view: &Entity<TerminalView>, cx: &mut VisualTestContext) -> bool {
        view.read_with(cx, |v, _| v.is_busy())
    }

    fn wait_busy(view: &Entity<TerminalView>, cx: &mut VisualTestContext, want: bool) {
        let until = Instant::now() + Duration::from_secs(15);
        while busy(view, cx) != want {
            assert!(Instant::now() < until, "busy != {want}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[gpui_kit::test]
    fn ime_composition_is_sent_only_when_committed(cx: &mut TestAppContext) {
        let dir = Dir::new("ime");
        let (view, cx) = open(&dir, cx);
        view.read_with(cx, |v, _| v.session().unwrap().write_text("cat\n"));
        wait_busy(&view, cx, true);
        // 変換中: 端末へは送らない
        view.update_in(cx, |v, window, cx| {
            v.replace_and_mark_text_in_range(None, "にほんご", None, window, cx)
        });
        assert_eq!(
            view.read_with(cx, |v, _| v.marked_text().map(str::to_owned)),
            Some("にほんご".into())
        );
        let range = view.update_in(cx, |v, window, cx| v.marked_text_range(window, cx));
        assert_eq!(range, Some(0..4));
        draw(cx);
        let b = view.update_in(cx, |v, window, cx| {
            v.bounds_for_range(0..1, gpui_kit::Bounds::default(), window, cx)
        });
        assert!(
            b.is_some(),
            "the IME candidate window needs the cursor bounds"
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(!snap(&view, cx).text().contains("にほんご"));
        // 確定: 送る。Return は on_key_down の経路
        view.update_in(cx, |v, window, cx| {
            v.replace_text_in_range(None, "日本語", window, cx)
        });
        assert_eq!(
            view.read_with(cx, |v, _| v.marked_text().map(str::to_owned)),
            None
        );
        cx.simulate_keystrokes("enter");
        let s = wait(&view, cx, "echo and cat output", |s| {
            rows_eq(s, "日本語") >= 2
        });
        assert!(!s.text().contains("にほんご"));
        cx.simulate_keystrokes("ctrl-d");
        wait_busy(&view, cx, false);
    }

    #[gpui_kit::test]
    fn keys_tab_and_paste_reach_the_pty(cx: &mut TestAppContext) {
        let dir = Dir::new("keys");
        let (view, cx) = open(&dir, cx);
        // stty も前面のプロセスなので、READY を待ってから打つ（stty の前に打った文字は捨てられうる）
        view.read_with(cx, |v, _| {
            v.session()
                .unwrap()
                .write_text("stty -echo; echo READY; cat -vt\n")
        });
        wait(&view, cx, "READY", |s| rows_eq(s, "READY") == 1);
        wait_busy(&view, cx, true);
        // 文字は OS の文字の入力の経路、Tab は端末の割り当て（Kit の Root の Tab より先）。
        // macOS の cat は -t を付けないとタブを ^I にしない
        cx.simulate_input("a");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("b");
        cx.simulate_keystrokes("enter");
        wait(&view, cx, "a^Ib", |s| rows_eq(s, "a^Ib") == 1);
        // ⌘V で貼り付け
        cx.write_to_clipboard(ClipboardItem::new_string("pasted-text".into()));
        cx.simulate_keystrokes("cmd-v");
        cx.simulate_keystrokes("enter");
        wait(&view, cx, "pasted-text", |s| rows_eq(s, "pasted-text") == 1);
        cx.simulate_keystrokes("ctrl-c");
        wait_busy(&view, cx, false);
    }

    #[gpui_kit::test]
    fn mouse_selection_and_copy(cx: &mut TestAppContext) {
        let dir = Dir::new("select");
        let (view, cx) = open(&dir, cx);
        view.read_with(cx, |v, _| {
            v.session()
                .unwrap()
                .write_text("X=COP; printf '%sYME\\n' \"$X\"\n")
        });
        let s = wait(&view, cx, "COPYME", |s| rows_eq(s, "COPYME") == 1);
        let row = s.rows.iter().position(|r| r.text() == "COPYME").unwrap();
        let (origin, cw, lh) = view.read_with(cx, |v, _| {
            let m = v.metrics.clone().unwrap();
            (
                v.bounds.unwrap().origin,
                f32::from(m.cell_w),
                f32::from(m.line_h),
            )
        });
        let at = |col: f32| {
            point(
                origin.x + px(PAD + cw * col),
                origin.y + px(PAD + lh * row as f32 + lh / 2.0),
            )
        };
        cx.simulate_mouse_down(at(0.1), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(at(5.8), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(at(5.8), MouseButton::Left, Modifiers::default());
        cx.simulate_keystrokes("cmd-c");
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.as_deref(), Some("COPYME"));
    }
}
