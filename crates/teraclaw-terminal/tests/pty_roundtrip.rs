//! 本物の PTY での往復の試験（S4d）。
//!
//! 利用者の環境に触れないよう、シェルは `/bin/sh`（利用者のログインシェルではない）を、一時フォルダ
//! を `HOME`・作業フォルダにして起動する。`ENV`・`BASH_ENV` を空にし、シェルの起動ファイルを読ま
//! せない。入力はすべて架空の文字（`hello`・`日本語テスト` 等）。端末の出力でホストの操作をしない
//! ことも確かめる。
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use teraclaw_terminal::{
    Foreground, Key, Mods, Named, Notice, Palette, SelectKind, Session, SessionOptions, ShellSpec,
    Snapshot,
};

const WAIT: Duration = Duration::from_secs(15);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "teraclaw-terminal-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn options(dir: &Path) -> SessionOptions {
    let mut env: HashMap<String, String> =
        teraclaw_terminal::child_env(std::iter::empty::<(&str, &str)>(), "test");
    let d = dir.to_string_lossy().into_owned();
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
    let mut o = SessionOptions::new(ShellSpec::new("/bin/sh", Vec::new()), dir.to_path_buf());
    o.env = env;
    o.cols = 80;
    o.lines = 24;
    o.scrollback = 2_000;
    o.palette = Palette::default_light();
    o
}

fn spawn(dir: &Path) -> Session {
    Session::spawn(options(dir), || {}).unwrap()
}

fn wait_for(s: &Session, what: &str, pred: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let until = Instant::now() + WAIT;
    loop {
        let snap = s.snapshot(true);
        if pred(&snap) {
            return snap;
        }
        if Instant::now() > until {
            panic!("timed out waiting for {what}; screen:\n{}", snap.text());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_text(s: &Session, needle: &str) -> Snapshot {
    wait_for(s, needle, |snap| snap.text().contains(needle))
}

fn wait_line(s: &Session, line: &str) -> (Snapshot, usize) {
    let snap = wait_for(s, line, |snap| snap.rows.iter().any(|r| r.text() == line));
    let i = snap.rows.iter().position(|r| r.text() == line).unwrap();
    (snap, i)
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let until = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn ctrl(c: char) -> (Key, Mods) {
    (
        Key::Char(c),
        Mods {
            ctrl: true,
            ..Mods::NONE
        },
    )
}

#[test]
fn echo_roundtrip_in_start_dir() {
    let dir = TempDir::new("echo");
    let s = spawn(&dir.0);
    s.write_text("printf 'hello %s\\n' $((6*7)); pwd\n");
    let (snap, _) = wait_line(&s, "hello 42");
    let canonical = dir.0.canonicalize().unwrap();
    // 長いパスは折り返すので、行をつないで探す
    let joined = snap.text().replace('\n', "");
    assert!(
        joined.contains(&*dir.0.to_string_lossy())
            || joined.contains(&*canonical.to_string_lossy()),
        "pwd should print the start dir; screen:\n{}",
        snap.text()
    );
}

#[test]
fn japanese_text_roundtrip_is_wide() {
    let dir = TempDir::new("ja");
    let s = spawn(&dir.0);
    s.write_text("cat\n");
    wait_until("cat in foreground", || s.is_busy());
    s.write_text("日本語テスト\n");
    // 端末の折り返し（エコー）と cat の出力で 2 行
    let snap = wait_for(&s, "two lines of 日本語テスト", |snap| {
        snap.rows
            .iter()
            .filter(|r| r.text() == "日本語テスト")
            .count()
            >= 2
    });
    let run = snap
        .rows
        .iter()
        .flat_map(|r| r.runs.iter())
        .find(|r| r.text == "日本語テスト")
        .unwrap();
    assert!(run.wide);
    assert_eq!(run.cells, 12, "全角 6 文字 = 12 桁");
    let (k, m) = ctrl('d');
    assert!(s.key(&k, m, false));
    wait_until("cat ends", || !s.is_busy());
}

#[test]
fn ansi_colors_reach_the_snapshot() {
    let dir = TempDir::new("color");
    let s = spawn(&dir.0);
    let p = Palette::default_light();
    s.write_text("printf '\\033[31m%s\\033[0m \\033[1;32m%s\\033[0m \\033[38;5;196m%s\\033[0m\\n' RED BOLD IDX\n");
    let snap = wait_for(&s, "colored runs", |snap| {
        snap.rows
            .iter()
            .flat_map(|r| r.runs.iter())
            .any(|r| r.text == "IDX")
    });
    let runs: Vec<_> = snap.rows.iter().flat_map(|r| r.runs.iter()).collect();
    let red = runs.iter().find(|r| r.text == "RED").unwrap();
    assert_eq!(red.style.fg, p.ansi[1]);
    let bold = runs.iter().find(|r| r.text == "BOLD").unwrap();
    assert!(bold.style.bold);
    assert_eq!(bold.style.fg, p.ansi[10], "太字は明るい緑");
    let idx = runs.iter().find(|r| r.text == "IDX").unwrap();
    assert_eq!(idx.style.fg, teraclaw_terminal::Rgb::new(255, 0, 0));
}

#[test]
fn resize_reaches_the_program() {
    let dir = TempDir::new("resize");
    let s = spawn(&dir.0);
    s.write_text("stty size\n");
    wait_line(&s, "24 80");
    s.resize(100, 30, 8, 16);
    assert_eq!(s.size(), (100, 30));
    s.write_text("stty size\n");
    let snap = wait_line(&s, "30 100").0;
    assert_eq!((snap.cols, snap.lines), (100, 30));
}

#[test]
fn scrollback_can_be_scrolled() {
    let dir = TempDir::new("scroll");
    let s = spawn(&dir.0);
    s.write_text("i=1; while [ $i -le 200 ]; do echo L$i; i=$((i+1)); done\n");
    wait_line(&s, "L200");
    let snap = s.snapshot(true);
    assert!(snap.history > 100, "history = {}", snap.history);
    assert_eq!(snap.display_offset, 0);
    s.scroll(100);
    let up = s.snapshot(true);
    assert_eq!(up.display_offset, 100);
    assert!(!up.text().contains("L200"));
    assert!(up.rows.iter().any(|r| r.text().starts_with('L')));
    s.scroll_to_bottom();
    assert_eq!(s.snapshot(true).display_offset, 0);
}

#[test]
fn selection_is_copied_as_text() {
    let dir = TempDir::new("select");
    let s = spawn(&dir.0);
    s.write_text("X=COP; printf '%sYME\\n' \"$X\"\n");
    let (_, row) = wait_line(&s, "COPYME");
    s.select_start(SelectKind::Simple, row, 0, false);
    s.select_update(row, 5, true);
    assert_eq!(s.selection_text().as_deref(), Some("COPYME"));
    let snap = s.snapshot(true);
    assert!(snap.rows[row].runs.iter().any(|r| r.style.selected));
    // 単語の選択（ダブルクリック）
    s.select_start(SelectKind::Word, row, 2, false);
    assert_eq!(s.selection_text().as_deref(), Some("COPYME"));
    // 打つと選択は外れる
    s.write_text(" ");
    assert_eq!(s.selection_text(), None);
}

#[test]
fn bracketed_paste_reaches_program_without_breakout() {
    let dir = TempDir::new("paste");
    let s = spawn(&dir.0);
    // stty も前面のプロセスなので、READY を待ってから送る（stty の前に送った文字は捨てられうる）
    s.write_text("printf '\\033[?2004h'; stty -echo; echo READY; cat -v\n");
    wait_line(&s, "READY");
    wait_until("bracketed paste mode", || s.modes().bracketed_paste);
    wait_until("cat in foreground", || s.is_busy());
    s.paste("ab\x1b[201~cd\nef");
    s.write_text("\n");
    let snap = wait_text(&s, "ef^[[201~");
    assert!(
        snap.text().contains("^[[200~ab[201~cd"),
        "ESC inside the pasted text must be removed; screen:\n{}",
        snap.text()
    );
    let (k, m) = ctrl('c');
    s.key(&k, m, false);
}

#[test]
fn app_cursor_mode_changes_arrow_bytes() {
    let dir = TempDir::new("appcursor");
    let s = spawn(&dir.0);
    s.write_text("printf '\\033[?1h'; stty -echo; echo READY; cat -v\n");
    wait_line(&s, "READY");
    wait_until("app cursor mode", || s.modes().app_cursor);
    wait_until("cat in foreground", || s.is_busy());
    assert!(s.key(&Key::Named(Named::Up), Mods::NONE, false));
    s.write_text("\n");
    wait_line(&s, "^[OA");
    let (k, m) = ctrl('c');
    s.key(&k, m, false);
}

#[test]
fn busy_detection_follows_foreground_process() {
    let dir = TempDir::new("busy");
    let s = spawn(&dir.0);
    s.write_text("echo ready\n");
    wait_line(&s, "ready");
    wait_until("idle shell", || s.foreground() == Foreground::Idle);
    s.write_text("sleep 30\n");
    wait_until("sleep in foreground", || s.is_busy());
    let (k, m) = ctrl('c');
    assert!(s.key(&k, m, false));
    wait_until("back to idle", || s.foreground() == Foreground::Idle);
}

#[test]
fn exit_is_reported() {
    let dir = TempDir::new("exit");
    let s = spawn(&dir.0);
    s.write_text("exit 3\n");
    wait_until("exit", || s.exited().is_some());
    assert_eq!(s.exited(), Some(Some(3)));
    assert_eq!(s.foreground(), Foreground::Exited);
    let notices = s.take_notices();
    assert!(notices.contains(&Notice::Exited(Some(3))), "{notices:?}");
}

#[test]
fn closing_a_busy_terminal_ends_its_processes() {
    let dir = TempDir::new("close");
    let mut s = spawn(&dir.0);
    let shell = s.child_pid();
    s.write_text("sleep 60\n");
    wait_until("sleep in foreground", || s.is_busy());
    let Foreground::Busy(job) = s.foreground() else {
        panic!("expected a busy terminal");
    };
    s.shutdown();
    let state = |pid: i32| {
        let out = std::process::Command::new("ps")
            .args(["-o", "pid=,ppid=,pgid=,stat=,comm=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    assert!(
        Session::wait_gone(job as u32, WAIT),
        "the job must end: job [{}] shell [{}]",
        state(job),
        state(shell as i32)
    );
    assert!(
        Session::wait_gone(shell, WAIT),
        "the shell must end: shell [{}]",
        state(shell as i32)
    );
}

#[test]
fn closing_ends_a_shell_that_ignores_hangup() {
    let dir = TempDir::new("hup");
    let mut s = spawn(&dir.0);
    let shell = s.child_pid();
    s.write_text("trap '' HUP; echo trapped\n");
    wait_line(&s, "trapped");
    let started = Instant::now();
    s.shutdown();
    assert!(
        Session::wait_gone(shell, WAIT),
        "SIGKILL after the grace period"
    );
    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "SIGHUP alone must not end it"
    );
}

#[test]
fn output_cannot_drive_host_operations() {
    let dir = TempDir::new("osc");
    let s = spawn(&dir.0);
    // OSC 52（クリップボードの書き換え・読み出し）、OSC 0（題名）、OSC 8（リンク）、OSC 7（作業フォルダ）
    s.write_text(
        "printf '\\033]52;c;ZmFrZQ==\\007\\033]52;c;?\\007\\033]0;fake title\\007\\033]8;;https://example.invalid\\007link\\033]8;;\\007\\033]7;file:///nonexistent\\007\\n'; echo done\n",
    );
    wait_line(&s, "done");
    std::thread::sleep(Duration::from_millis(200));
    let notices = s.take_notices();
    // 題名は表示だけ。ほかの知らせ（クリップボード・リンク・フォルダ）は届かない
    assert!(
        notices.contains(&Notice::Title(Some("fake title".into()))),
        "{notices:?}"
    );
    assert!(
        notices
            .iter()
            .all(|n| matches!(n, Notice::Title(_) | Notice::Bell)),
        "{notices:?}"
    );
    // クリップボードの読み出しの求めに、何も返していない（返していればシェルに文字が打たれる）
    // 読み出しに答えていれば、その応答がシェルの入力として打たれて「$ 」の後に残る
    let snap = s.snapshot(true);
    let rows: Vec<String> = snap.rows.iter().map(|r| r.text()).collect();
    let done = rows.iter().rposition(|r| r == "done").unwrap();
    assert_eq!(rows[done + 1], "$", "screen:\n{}", snap.text());
    assert!(
        !rows.iter().any(|r| r == "fake"),
        "screen:\n{}",
        snap.text()
    );
}

#[test]
fn two_sessions_are_independent() {
    let a_dir = TempDir::new("tab-a");
    let b_dir = TempDir::new("tab-b");
    let a = spawn(&a_dir.0);
    let b = spawn(&b_dir.0);
    a.write_text("echo tab-A-only\n");
    b.write_text("echo tab-B-only\n");
    wait_line(&a, "tab-A-only");
    wait_line(&b, "tab-B-only");
    assert!(!a.snapshot(true).text().contains("tab-B-only"));
    assert!(!b.snapshot(true).text().contains("tab-A-only"));
    assert_ne!(a.child_pid(), b.child_pid());
}

#[test]
fn child_env_marks_the_terminal() {
    let dir = TempDir::new("env");
    let s = spawn(&dir.0);
    s.write_text("printf 'P=%s T=%s\\n' \"$TERM_PROGRAM\" \"$TERM\"\n");
    wait_line(&s, "P=teraclaw T=xterm-256color");
}

/// 計測（既定では走らせない）: `cargo test -p teraclaw-terminal --test pty_roundtrip -- --ignored
/// --nocapture measure`。無操作時の CPU（このプロセスの CPU 時間の増分。PTY の読み書きのスレッドを
/// 含む）、大量の出力（20 万行）を最後まで読むまでの時間、写しを取る時間。
#[test]
#[ignore]
fn measure_idle_and_bulk_output() {
    fn cpu_secs() -> f64 {
        let out = std::process::Command::new("ps")
            .args(["-o", "time=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        let t = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        // [[hh:]mm:]ss.cc
        t.split(':').fold(0.0, |acc, p| {
            acc * 60.0 + p.trim().parse::<f64>().unwrap_or(0.0)
        })
    }
    let dir = TempDir::new("measure");
    let s = spawn(&dir.0);
    s.write_text("echo ready\n");
    wait_line(&s, "ready");
    std::thread::sleep(Duration::from_secs(1));
    let c0 = cpu_secs();
    std::thread::sleep(Duration::from_secs(10));
    let idle = cpu_secs() - c0;
    println!("MEASURE idle_cpu_10s={idle:.3}s");

    let t0 = Instant::now();
    let c0 = cpu_secs();
    s.write_text("seq 1 200000; echo bulk-done\n");
    wait_line(&s, "bulk-done");
    let bulk = t0.elapsed();
    println!(
        "MEASURE bulk_200k_lines wall={:.2}s cpu={:.2}s history={}",
        bulk.as_secs_f64(),
        cpu_secs() - c0,
        s.snapshot(true).history
    );
    for (cols, lines) in [(80u16, 24u16), (200, 60)] {
        s.resize(cols, lines, 8, 16);
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        for _ in 0..200 {
            let _ = s.snapshot(true);
        }
        println!(
            "MEASURE snapshot {cols}x{lines} avg={:.3}ms",
            t.elapsed().as_secs_f64() * 1000.0 / 200.0
        );
    }
}
