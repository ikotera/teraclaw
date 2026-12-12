//! 1 つの端末（PTY ＋端末の状態＋読み書きのスレッド）。
//!
//! 起動すると、alacritty_terminal の読み書きのスレッド（`EventLoop`）が PTY の出力を読み、端末の
//! 状態（`Term`）を更新する。画面の側は [`Session::snapshot`] で写しを取って描き、キー・貼り付け・
//! 大きさの変更は [`Session`] のメソッドで送る。出力が来たことは、起動時に渡した `wake` で知らせる
//! （UI のスレッドを起こすだけ。描き直しの間引きは [`crate::throttle`]）。
//!
//! 閉じるとき（[`Session::shutdown`]・`Drop`）は、前面で動いているプロセスのグループに SIGHUP を
//! 送り、読み書きのスレッドを止め、子のシェルに SIGHUP を送って終わりを待つ。待つのは別のスレッドで
//! 行い、3 秒で終わらなければ SIGKILL を送る（UI を止めない）。

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, State};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Osc52, Term, viewport_to_point};
use alacritty_terminal::tty;

use crate::keys::{self, InputModes, Key, Mods, Wheel};
use crate::launch::ShellSpec;
use crate::palette::Palette;
use crate::policy::{self, Decision, Request};
use crate::snapshot::{self, Snapshot};

/// 起動の指定。
#[derive(Clone, Debug)]
pub struct SessionOptions {
    pub shell: ShellSpec,
    pub cwd: PathBuf,
    /// 子のプロセスへ足す（上書きする）環境変数（[`crate::launch::child_env`]）。
    pub env: HashMap<String, String>,
    pub cols: u16,
    pub lines: u16,
    /// 1 桁の幅・1 行の高さ（ピクセル。端末のプログラムが問い合わせたときに返す）。
    pub cell_width: u16,
    pub cell_height: u16,
    /// スクロールバックの行数。
    pub scrollback: usize,
    pub palette: Palette,
}

impl SessionOptions {
    pub fn new(shell: ShellSpec, cwd: PathBuf) -> Self {
        Self {
            shell,
            cwd,
            env: HashMap::new(),
            cols: 80,
            lines: 24,
            cell_width: 8,
            cell_height: 16,
            scrollback: 10_000,
            palette: Palette::default_light(),
        }
    }
}

/// 画面へ知らせること（[`Session::take_notices`] で受け取る）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// 題名（`None` は既定に戻す）。表示だけに使う。
    Title(Option<String>),
    /// ベル（表示の印だけ）。
    Bell,
    /// 子のプロセスが終わった（終了コード。シグナルで終わったときは `None`）。
    Exited(Option<i32>),
}

/// 前面のプロセスの状態（閉じるときの確認に使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foreground {
    /// シェルだけ（入力待ち）。
    Idle,
    /// シェル以外のプロセスが前面で動いている（プロセスグループの番号）。
    Busy(i32),
    /// 子のプロセスは終わった。
    Exited,
    /// 判定できない（この OS では未対応、または問い合わせに失敗）。
    Unknown,
}

struct Shared {
    sender: OnceLock<EventLoopSender>,
    palette: Mutex<Palette>,
    size: Mutex<WindowSize>,
    notices: Mutex<Vec<Notice>>,
    denied: AtomicUsize,
    dirty: AtomicBool,
    exited: Mutex<Option<Option<i32>>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn reply(&self, text: String) {
        if text.is_empty() {
            return;
        }
        if let Some(s) = self.sender.get() {
            let _ = s.send(Msg::Input(Cow::Owned(text.into_bytes())));
        }
    }

    fn notice(&self, n: Notice) {
        if let Ok(mut v) = self.notices.lock() {
            v.push(n);
        }
    }
}

/// 端末の出来事を受け取る（読み書きのスレッドから呼ばれる）。
#[derive(Clone)]
pub struct Listener(Arc<Shared>);

fn request_of(e: &Event) -> Request {
    match e {
        Event::Wakeup => Request::Redraw,
        Event::Title(_) => Request::Title,
        Event::ResetTitle => Request::ResetTitle,
        Event::ClipboardStore(..) => Request::ClipboardStore,
        Event::ClipboardLoad(..) => Request::ClipboardLoad,
        Event::ColorRequest(..) => Request::ColorQuery,
        Event::TextAreaSizeRequest(_) => Request::SizeQuery,
        Event::PtyWrite(_) => Request::TerminalReply,
        Event::Bell => Request::Bell,
        Event::CursorBlinkingChange => Request::CursorBlink,
        Event::MouseCursorDirty => Request::MouseCursor,
        Event::ChildExit(_) => Request::ChildExit,
        Event::Exit => Request::Exit,
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let s = &self.0;
        match policy::decide(request_of(&event)) {
            Decision::Redraw => {
                s.dirty.store(true, Ordering::Release);
                (s.wake)();
            }
            Decision::ShowTitle => {
                let title = match &event {
                    Event::Title(t) => Some(policy::sanitize_title(t)),
                    _ => None,
                };
                s.notice(Notice::Title(title));
                (s.wake)();
            }
            Decision::ReplyToPty => {
                let text = match event {
                    Event::PtyWrite(t) => t,
                    Event::ColorRequest(i, f) => {
                        let c = s.palette.lock().map(|p| p.by_index(i)).ok();
                        c.map(|c| f(c.to_vte())).unwrap_or_default()
                    }
                    Event::TextAreaSizeRequest(f) => {
                        s.size.lock().map(|sz| f(*sz)).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                s.reply(text);
            }
            Decision::Indicate => {
                s.notice(Notice::Bell);
                (s.wake)();
            }
            Decision::Deny => {
                s.denied.fetch_add(1, Ordering::Relaxed);
            }
            Decision::Exited => {
                let code = match &event {
                    Event::ChildExit(st) => Some(st.code()),
                    _ => None,
                };
                let mut first = false;
                if let Ok(mut ex) = s.exited.lock() {
                    match (&*ex, code) {
                        (None, Some(c)) => {
                            *ex = Some(c);
                            first = true;
                        }
                        (None, None) => {
                            *ex = Some(None);
                            first = true;
                        }
                        (Some(None), Some(c)) => *ex = Some(c),
                        _ => {}
                    }
                }
                if first {
                    s.notice(Notice::Exited(code.flatten()));
                }
                s.dirty.store(true, Ordering::Release);
                (s.wake)();
            }
            Decision::Ignore => {}
        }
    }
}

/// 選択の始め方（クリックの回数）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectKind {
    /// 1 回: 文字単位。
    Simple,
    /// 2 回: 単語。
    Word,
    /// 3 回: 行。
    Line,
}

type IoThread = JoinHandle<(EventLoop<tty::Pty, Listener>, State)>;

/// 1 つの端末。
pub struct Session {
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    shared: Arc<Shared>,
    child_pid: u32,
    /// PTY の親の側の複製（前面のプロセスの問い合わせ用）。
    master: Option<File>,
    io: Option<IoThread>,
    started: Instant,
}

struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

fn window_size(cols: u16, lines: u16, cw: u16, ch: u16) -> WindowSize {
    WindowSize {
        num_lines: lines.max(1),
        num_cols: cols.max(2),
        cell_width: cw.max(1),
        cell_height: ch.max(1),
    }
}

impl Session {
    /// 起動する。`wake` は出力が来たとき・題名が変わったとき・終わったときに読み書きのスレッドから
    /// 呼ばれる（軽く保つ。UI を起こすだけにする）。
    pub fn spawn(
        opts: SessionOptions,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let size = window_size(opts.cols, opts.lines, opts.cell_width, opts.cell_height);
        let shared = Arc::new(Shared {
            sender: OnceLock::new(),
            palette: Mutex::new(opts.palette.clone()),
            size: Mutex::new(size),
            notices: Mutex::new(Vec::new()),
            denied: AtomicUsize::new(0),
            dirty: AtomicBool::new(true),
            exited: Mutex::new(None),
            wake: Box::new(wake),
        });
        let listener = Listener(shared.clone());
        let config = Config {
            scrolling_history: opts.scrollback,
            // OSC 52 は端末の中身の段階でも無効にする（方針でも拒否する。二重の守り）
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        let dims = Size {
            cols: size.num_cols as usize,
            lines: size.num_lines as usize,
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &dims, listener.clone())));
        let pty_opts = tty::Options {
            shell: Some(tty::Shell::new(
                opts.shell.program.to_string_lossy().into_owned(),
                opts.shell.args.clone(),
            )),
            working_directory: Some(opts.cwd.clone()),
            drain_on_exit: true,
            env: opts.env.clone(),
            #[cfg(target_os = "windows")]
            escape_args: true,
        };
        let pty = tty::new(&pty_opts, size, 0)?;
        let child_pid = pty_child_pid(&pty);
        let master = pty_master(&pty);
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let sender = event_loop.channel();
        let _ = shared.sender.set(sender.clone());
        let io = event_loop.spawn();
        Ok(Self {
            term,
            sender,
            shared,
            child_pid,
            master,
            io: Some(io),
            started: Instant::now(),
        })
    }

    /// 子のプロセス（シェル）の番号。
    pub fn child_pid(&self) -> u32 {
        self.child_pid
    }

    /// 起動してからの時間。
    pub fn age(&self) -> Duration {
        self.started.elapsed()
    }

    /// バイト列をそのまま送る。
    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return;
        }
        let _ = self.sender.send(Msg::Input(bytes));
    }

    /// 打った文字（IME の確定を含む）を送る。最新の行へ戻り、選択を外す（Terminal と同じ）。
    pub fn write_text(&self, text: &str) {
        self.on_user_input();
        self.write(keys::encode_text(text));
    }

    /// 貼り付ける（端末のプログラムが求めていれば括る。[`keys::encode_paste`]）。
    pub fn paste(&self, text: &str) {
        let bracketed = self.modes().bracketed_paste;
        self.on_user_input();
        self.write(keys::encode_paste(text, bracketed));
    }

    /// キーを送る。送ったら `true`（文字のキー・⌘ のキーは送らない。[`keys::encode_key`]）。
    pub fn key(&self, key: &Key, mods: Mods, option_as_meta: bool) -> bool {
        match keys::encode_key(key, mods, self.modes(), option_as_meta) {
            Some(bytes) => {
                self.on_user_input();
                self.write(bytes);
                true
            }
            None => false,
        }
    }

    fn on_user_input(&self) {
        let mut t = self.term.lock();
        t.scroll_display(Scroll::Bottom);
        t.selection = None;
    }

    /// 大きさを変える（桁・行・1 桁の幅・1 行の高さ）。同じなら何もしない。
    pub fn resize(&self, cols: u16, lines: u16, cell_width: u16, cell_height: u16) {
        let size = window_size(cols, lines, cell_width, cell_height);
        if let Ok(mut cur) = self.shared.size.lock() {
            if cur.num_cols == size.num_cols
                && cur.num_lines == size.num_lines
                && cur.cell_width == size.cell_width
                && cur.cell_height == size.cell_height
            {
                return;
            }
            *cur = size;
        }
        self.term.lock().resize(Size {
            cols: size.num_cols as usize,
            lines: size.num_lines as usize,
        });
        let _ = self.sender.send(Msg::Resize(size));
    }

    /// 今の桁・行。
    pub fn size(&self) -> (u16, u16) {
        self.shared
            .size
            .lock()
            .map(|s| (s.num_cols, s.num_lines))
            .unwrap_or((80, 24))
    }

    /// 描画用の写し。
    pub fn snapshot(&self, focused: bool) -> Snapshot {
        let palette = self
            .shared
            .palette
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|_| Palette::default_light());
        let t = self.term.lock();
        snapshot::snapshot(&t, &palette, focused)
    }

    /// 入力に関わるモード。
    pub fn modes(&self) -> InputModes {
        snapshot::input_modes(*self.term.lock().mode())
    }

    /// 配色を変える（外観の切り替え）。
    pub fn set_palette(&self, palette: Palette) {
        if let Ok(mut p) = self.shared.palette.lock() {
            *p = palette;
        }
        self.shared.dirty.store(true, Ordering::Release);
    }

    /// スクロールバックを動かす（正は上＝古い方へ）。
    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    /// 最新の行へ戻る。
    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
    }

    /// ホイール（`lines` 行分、正は上）。`col`・`row` は見えている範囲の位置（0 から）。
    pub fn wheel(&self, lines: i32, col: usize, row: usize, mods: Mods) {
        match keys::wheel(lines, col, row, mods, self.modes()) {
            Wheel::Scroll(n) => self.scroll(n),
            Wheel::Send(bytes) => self.write(bytes),
        }
    }

    fn point(&self, t: &Term<Listener>, line: usize, col: usize) -> Point {
        let line = line.min(t.screen_lines().saturating_sub(1));
        let col = col.min(t.columns().saturating_sub(1));
        viewport_to_point(t.grid().display_offset(), Point::new(line, Column(col)))
    }

    /// 範囲選択を始める（見えている範囲の行・桁。`right_half` はその桁の右半分を押したか）。
    pub fn select_start(&self, kind: SelectKind, line: usize, col: usize, right_half: bool) {
        let mut t = self.term.lock();
        let p = self.point(&t, line, col);
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
        };
        let side = if right_half { Side::Right } else { Side::Left };
        t.selection = Some(Selection::new(ty, p, side));
    }

    /// 範囲選択を伸ばす。
    pub fn select_update(&self, line: usize, col: usize, right_half: bool) {
        let mut t = self.term.lock();
        let p = self.point(&t, line, col);
        let side = if right_half { Side::Right } else { Side::Left };
        if let Some(sel) = t.selection.as_mut() {
            sel.update(p, side);
        }
    }

    /// すべてを選ぶ（スクロールバックを含む）。
    pub fn select_all(&self) {
        let mut t = self.term.lock();
        let top = Point::new(Line(-(t.history_size() as i32)), Column(0));
        let bottom = Point::new(
            Line(t.screen_lines() as i32 - 1),
            Column(t.columns().saturating_sub(1)),
        );
        let mut sel = Selection::new(SelectionType::Simple, top, Side::Left);
        sel.update(bottom, Side::Right);
        t.selection = Some(sel);
    }

    /// 選択を外す。
    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    /// 選んでいる文字（空の選択は `None`）。
    pub fn selection_text(&self) -> Option<String> {
        let t = self.term.lock();
        t.selection_to_string().filter(|s| !s.is_empty())
    }

    /// 前回から描き直しが要るか（読んだら下ろす）。
    pub fn take_dirty(&self) -> bool {
        self.shared.dirty.swap(false, Ordering::AcqRel)
    }

    /// 知らせを受け取る。
    pub fn take_notices(&self) -> Vec<Notice> {
        self.shared
            .notices
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }

    /// 拒否したホストへの操作の求め（クリップボード等）の数。
    pub fn denied_host_requests(&self) -> usize {
        self.shared.denied.load(Ordering::Relaxed)
    }

    /// 子のプロセスが終わっていれば、その終了コード（シグナルなら内側が `None`）。
    pub fn exited(&self) -> Option<Option<i32>> {
        self.shared.exited.lock().ok().and_then(|e| *e)
    }

    /// 前面のプロセスの状態。
    pub fn foreground(&self) -> Foreground {
        if self.exited().is_some() {
            return Foreground::Exited;
        }
        foreground_of(self.master.as_ref(), self.child_pid)
    }

    /// シェル以外のプロセスが前面で動いているか（閉じる前の確認に使う）。
    pub fn is_busy(&self) -> bool {
        matches!(self.foreground(), Foreground::Busy(_))
    }

    /// 閉じる（何度呼んでもよい）。UI のスレッドを止めない。
    ///
    /// 順番が大事: 読み書きのスレッドを先に止めると、終わろうとするシェルが端末の出力の吐き出しを
    /// 待ったまま止まる（PTY の親の側を誰も読まないため。macOS で `ps` の状態が `E` のまま残るのを
    /// 試験で確かめた）。そこで、読み書きのスレッドは動かしたまま、前面のプロセスのグループとシェルに
    /// SIGHUP を送り、子が終われば読み書きのスレッドも自分で終わる（残りの出力を読んでから）。
    /// 3 秒で終わらなければ SIGKILL、さらに 2 秒で終わらなければ読み書きのスレッドを止める。
    pub fn shutdown(&mut self) {
        let Some(io) = self.io.take() else {
            return;
        };
        if let Foreground::Busy(pgid) = self.foreground() {
            hangup_group(pgid);
        }
        // PTY の親の側の複製を閉じる（読み書きのスレッドの PTY は開いたまま）
        self.master = None;
        let pid = self.child_pid;
        let sender = self.sender.clone();
        let exited = self.exited().is_some();
        let _ = std::thread::Builder::new()
            .name("teraclaw-terminal-close".into())
            .spawn(move || {
                let wait_finished = |limit: Duration| {
                    let until = Instant::now() + limit;
                    while !io.is_finished() && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    io.is_finished()
                };
                if !exited {
                    hangup(pid);
                    if !wait_finished(Duration::from_secs(3)) {
                        kill_hard(pid);
                        if !wait_finished(Duration::from_secs(2)) {
                            let _ = sender.send(Msg::Shutdown);
                        }
                    }
                } else {
                    let _ = sender.send(Msg::Shutdown);
                }
                // 読み書きのスレッドが返したものを落とすと PTY を閉じる（子は既に終わっている）
                if let Ok(parts) = io.join() {
                    drop(parts);
                }
            });
    }

    /// 閉じた後、子のプロセスが無くなったか（試験用。`timeout` まで待つ）。
    pub fn wait_gone(pid: u32, timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        loop {
            if !process_alive(pid) {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(unix)]
fn pty_child_pid(pty: &tty::Pty) -> u32 {
    pty.child().id()
}

#[cfg(unix)]
fn pty_master(pty: &tty::Pty) -> Option<File> {
    pty.file().try_clone().ok()
}

#[cfg(not(unix))]
fn pty_child_pid(_pty: &tty::Pty) -> u32 {
    0
}

#[cfg(not(unix))]
fn pty_master(_pty: &tty::Pty) -> Option<File> {
    None
}

#[cfg(unix)]
fn foreground_of(master: Option<&File>, child_pid: u32) -> Foreground {
    let Some(m) = master else {
        return Foreground::Unknown;
    };
    match rustix::termios::tcgetpgrp(m) {
        Ok(pgid) => {
            let pgid = pgid.as_raw_pid();
            if pgid == child_pid as i32 {
                Foreground::Idle
            } else {
                Foreground::Busy(pgid)
            }
        }
        Err(_) => Foreground::Unknown,
    }
}

#[cfg(not(unix))]
fn foreground_of(_master: Option<&File>, _child_pid: u32) -> Foreground {
    Foreground::Unknown
}

#[cfg(unix)]
fn hangup_group(pgid: i32) {
    if let Some(p) = rustix::process::Pid::from_raw(pgid) {
        let _ = rustix::process::kill_process_group(p, rustix::process::Signal::HUP);
    }
}

#[cfg(not(unix))]
fn hangup_group(_pgid: i32) {}

#[cfg(unix)]
fn hangup(pid: u32) {
    if let Some(p) = rustix::process::Pid::from_raw(pid as i32) {
        let _ = rustix::process::kill_process(p, rustix::process::Signal::HUP);
    }
}

#[cfg(not(unix))]
fn hangup(_pid: u32) {}

#[cfg(unix)]
fn kill_hard(pid: u32) {
    if let Some(p) = rustix::process::Pid::from_raw(pid as i32) {
        // シェルはプロセスグループの長（setsid）なので、グループごと止める
        let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
        let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
    }
}

#[cfg(not(unix))]
fn kill_hard(_pid: u32) {}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    match rustix::process::Pid::from_raw(pid as i32) {
        Some(p) => rustix::process::test_kill_process(p).is_ok(),
        None => false,
    }
}

#[cfg(not(unix))]
fn process_alive(_pid: u32) -> bool {
    false
}
