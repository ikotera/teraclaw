//! 偽の言語サーバー（`tests/fixtures/fake_lsp.py`、Python の標準ライブラリだけ）との本物のプロセスの往復。
//!
//! 一時フォルダだけを使い、利用者のファイル・設定・PATH の道具は使わない（python3 だけを探す）。
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lsp_types::{CompletionResponse, Position};
use serde_json::json;
use teraclaw_lsp::spec::{is_executable, search_dirs};
use teraclaw_lsp::{
    Attach, Client, CommandSpec, Event, LspConfig, Manager, RequestError, ServerKind, ServerSpec,
    ServerState, StopReason,
};

// ---- 道具 ----

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "teraclaw-lsp-fake-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(std::fs::canonicalize(&p).unwrap())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn python() -> PathBuf {
    let dirs = search_dirs(std::env::var_os("PATH").as_deref(), None, None);
    dirs.iter()
        .chain([PathBuf::from("/usr/bin")].iter())
        .map(|d| d.join("python3"))
        .find(|p| is_executable(p))
        .expect("python3 is needed for the fake language server")
}

fn fixture() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fake_lsp.py")
        .to_string_lossy()
        .into_owned()
}

fn fake(log: &Path, opts: &[&str]) -> CommandSpec {
    let mut args = vec![
        "-I".to_owned(),
        fixture(),
        log.to_string_lossy().into_owned(),
    ];
    args.extend(opts.iter().map(|s| (*s).to_owned()));
    CommandSpec {
        program: python().to_string_lossy().into_owned(),
        args,
    }
}

fn spec(root: &Path, candidates: Vec<CommandSpec>) -> ServerSpec {
    ServerSpec {
        kind: ServerKind::Rust,
        root: Some(root.to_path_buf()),
        candidates,
        search_dirs: vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")],
        home: None,
        env: vec![("CARGO_NET_OFFLINE".into(), "true".into())],
        initialization_options: json!({"checkOnSave": false}),
        settings: json!({"fake": {"answer": 42}}),
        request_timeout: Duration::from_secs(5),
        init_timeout: Duration::from_secs(20),
    }
}

fn sink() -> (teraclaw_lsp::Sink, Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let f: teraclaw_lsp::Sink = Arc::new(move |e| {
        let _ = tx.lock().unwrap().send(e);
    });
    (f, rx)
}

fn wait_event(rx: &Receiver<Event>, secs: u64, mut pred: impl FnMut(&Event) -> bool) -> Event {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let e = rx
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("timed out waiting for an event"));
        if pred(&e) {
            return e;
        }
    }
}

fn wait_state(rx: &Receiver<Event>, secs: u64, want: impl Fn(&ServerState) -> bool) -> ServerState {
    match wait_event(
        rx,
        secs,
        |e| matches!(e, Event::State { state, .. } if want(state)),
    ) {
        Event::State { state, .. } => state,
        _ => unreachable!(),
    }
}

fn read_log(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn wait_log(p: &Path, needle: &str, secs: u64) -> String {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let s = read_log(p);
        if s.contains(needle) {
            return s;
        }
        assert!(
            Instant::now() < deadline,
            "log never contained {needle:?}:\n{s}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "stat="])
        .output()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_owned();
            // ゾンビ（Z）は終わったものとみなす
            !s.is_empty() && !s.starts_with('Z')
        })
        .unwrap_or(false)
}

fn completion_now(
    c: &Client,
    path: &Path,
    pos: Position,
    trigger: Option<&str>,
) -> Result<CompletionResponse, RequestError> {
    let (tx, rx) = mpsc::channel();
    c.completion(
        path,
        pos,
        trigger.map(str::to_owned),
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    rx.recv_timeout(Duration::from_secs(10)).unwrap()
}

fn labels(r: &CompletionResponse) -> Vec<String> {
    match r {
        CompletionResponse::Array(a) => a.iter().map(|i| i.label.clone()).collect(),
        CompletionResponse::List(l) => l.items.iter().map(|i| i.label.clone()).collect(),
    }
}

fn items(r: &CompletionResponse) -> Vec<lsp_types::CompletionItem> {
    match r {
        CompletionResponse::Array(a) => a.clone(),
        CompletionResponse::List(l) => l.items.clone(),
    }
}

fn char_col(line: &str, needle: &str) -> u32 {
    let byte = line.find(needle).unwrap();
    line[..byte].chars().count() as u32
}

// ---- 1 つのサーバー ----

#[test]
fn diagnostics_positions_are_converted_for_utf16_and_utf8() {
    for enc in ["utf-16", "utf-8"] {
        let t = Temp::new("diag");
        let log = t.0.join("log.txt");
        let (s, rx) = sink();
        let c = Client::start(
            1,
            spec(&t.0, vec![fake(&log, &[&format!("encoding={enc}")])]),
            s,
        );
        let st = wait_state(&rx, 20, |s| *s == ServerState::Ready || !s.is_live());
        assert_eq!(st, ServerState::Ready);
        assert_eq!(c.info().unwrap().encoding.label(), enc);
        let line = "    let 名前 = \"😀ERR\";";
        let text = format!("fn main() {{\n{line}\n}}\n");
        let file = t.0.join("src/main.rs");
        c.did_open(&file, "rust", 1, Arc::from(text.as_str()));
        let ev = wait_event(&rx, 10, |e| matches!(e, Event::Diagnostics { .. }));
        let Event::Diagnostics {
            path,
            version,
            diagnostics,
            ..
        } = ev
        else {
            unreachable!()
        };
        assert_eq!(path, file);
        assert_eq!(version, Some(1));
        assert_eq!(diagnostics.len(), 1);
        let want = char_col(line, "ERR");
        assert_eq!(diagnostics[0].range.start, Position::new(1, want), "{enc}");
        assert_eq!(
            diagnostics[0].range.end,
            Position::new(1, want + 3),
            "{enc}"
        );
        assert_eq!(diagnostics[0].message, "fake error at ERR");
    }
}

#[test]
fn pulled_and_pushed_diagnostics_are_merged_and_refreshed() {
    let t = Temp::new("pull");
    let log = t.0.join("log.txt");
    let (s, rx) = sink();
    let c = Client::start(1, spec(&t.0, vec![fake(&log, &["pull"])]), s);
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    let file = t.0.join("a.rs");
    // 押し出しの診断（ERR）と取りに行く診断（WARN）。日本語の後ろでも桁が合う
    let line = "日本 ERR 😀 WARN";
    c.did_open(&file, "rust", 1, Arc::from(format!("{line}\n").as_str()));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut got = Vec::new();
    while got.len() < 2 && Instant::now() < deadline {
        if let Ok(Event::Diagnostics { diagnostics, .. }) =
            rx.recv_timeout(Duration::from_millis(200))
        {
            got = diagnostics;
        }
    }
    assert_eq!(got.len(), 2, "{got:?}");
    let col = |n: &str| Position::new(0, char_col(line, n));
    assert!(got.iter().any(|d| d.range.start == col("ERR")), "{got:?}");
    assert!(got.iter().any(|d| d.range.start == col("WARN")), "{got:?}");
    // 編集すると取り直す（WARN を消すと、取りに行く側の診断が消える）
    c.did_change(&file, 2, Arc::from("ERR only\n"));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(Event::Diagnostics {
            diagnostics,
            version,
            ..
        }) = rx.recv_timeout(Duration::from_millis(200))
            && version == Some(2)
            && diagnostics.len() == 1
        {
            assert_eq!(diagnostics[0].range.start, Position::new(0, 0));
            break;
        }
        assert!(Instant::now() < deadline, "no refreshed diagnostics");
    }
    let s = read_log(&log);
    assert!(
        s.contains("response:workspace/diagnostic/refresh:null"),
        "{s}"
    );
    assert!(s.matches("textDocument/diagnostic").count() >= 2, "{s}");
}

#[test]
fn completion_position_and_text_edits_are_converted() {
    for (enc, unit) in [("utf-16", 2u32), ("utf-8", 4u32)] {
        let t = Temp::new("compl");
        let log = t.0.join("log.txt");
        let (s, rx) = sink();
        let c = Client::start(
            1,
            spec(&t.0, vec![fake(&log, &[&format!("encoding={enc}")])]),
            s,
        );
        wait_state(&rx, 20, |s| *s == ServerState::Ready);
        let file = t.0.join("a.rs");
        let line = "x = 😀.ab";
        c.did_open(&file, "rust", 1, Arc::from(format!("{line}\n").as_str()));
        // カーソルは "ab" の後（文字の桁 8）
        let col = line.chars().count() as u32;
        let r = completion_now(&c, &file, Position::new(0, col), Some("b")).unwrap();
        // サーバーには選んだ単位で届く（😀 は UTF-16 で 2、UTF-8 で 4）
        let server_col = col - 1 + unit;
        assert!(
            labels(&r).contains(&format!("pos:0:{server_col}")),
            "{enc}: {:?}",
            labels(&r)
        );
        // "replaced" の置き換えの範囲は「文字の桁」に戻る（"ab" の始まり 6 から 8）
        let it = items(&r)
            .into_iter()
            .find(|i| i.label == "replaced")
            .unwrap();
        let Some(lsp_types::CompletionTextEdit::Edit(e)) = it.text_edit else {
            panic!()
        };
        assert_eq!(
            e.range.start,
            Position::new(0, char_col(line, "ab")),
            "{enc}"
        );
        assert_eq!(e.range.end, Position::new(0, col), "{enc}");
        // 補完を始める文字は "." だけ（"b" は Invoked で送る）
        let s = wait_log(&log, "completion_at", 5);
        assert!(s.contains("\"triggerKind\": 1"), "{s}");
        let r2 = completion_now(&c, &file, Position::new(0, col - 2), Some(".")).unwrap();
        assert!(!labels(&r2).is_empty());
        let s = wait_log(&log, "\"triggerCharacter\": \".\"", 5);
        assert!(s.contains("\"triggerKind\": 2"), "{s}");
    }
}

#[test]
fn slow_responses_do_not_block_the_caller_and_time_out() {
    let t = Temp::new("slow");
    let log = t.0.join("log.txt");
    let (s, rx) = sink();
    let mut sp = spec(&t.0, vec![fake(&log, &["delay=3"])]);
    sp.request_timeout = Duration::from_millis(300);
    let c = Client::start(1, sp, s);
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    let file = t.0.join("a.rs");
    c.did_open(&file, "rust", 1, Arc::from("abc\n"));
    let (tx, rrx) = mpsc::channel();
    let started = Instant::now();
    c.completion(
        &file,
        Position::new(0, 3),
        None,
        Box::new(move |r| {
            let _ = tx.send((r, Instant::now()));
        }),
    );
    let call = started.elapsed();
    assert!(
        call < Duration::from_millis(50),
        "the call itself must not wait: {call:?}"
    );
    let (r, at) = rrx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(r, Err(RequestError::Timeout));
    let waited = at - started;
    assert!(
        waited >= Duration::from_millis(250) && waited < Duration::from_millis(2500),
        "{waited:?}"
    );
    wait_log(&log, "$/cancelRequest", 10);
    // 遅れて届いた応答は捨てる（落ちない）。次の要求は普通に答える（遅いので時間を延ばした別のサーバーで）
    assert_eq!(c.state(), ServerState::Ready);
}

#[test]
fn a_newer_completion_cancels_the_older_one() {
    let t = Temp::new("cancel");
    let log = t.0.join("log.txt");
    let (s, rx) = sink();
    let c = Client::start(1, spec(&t.0, vec![fake(&log, &["delay=0.5"])]), s);
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    let file = t.0.join("a.rs");
    c.did_open(&file, "rust", 1, Arc::from("abc\n"));
    let (tx, rrx) = mpsc::channel();
    let tx2 = tx.clone();
    c.completion(
        &file,
        Position::new(0, 1),
        None,
        Box::new(move |r| {
            let _ = tx.send((1, r));
        }),
    );
    c.completion(
        &file,
        Position::new(0, 2),
        None,
        Box::new(move |r| {
            let _ = tx2.send((2, r));
        }),
    );
    let a = rrx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(a, (1, Err(RequestError::Cancelled)));
    let b = rrx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(b.0, 2);
    assert!(labels(&b.1.unwrap()).contains(&"pos:0:2".to_owned()));
}

#[test]
fn server_requests_are_answered_without_editing_files() {
    let t = Temp::new("reqs");
    let log = t.0.join("log.txt");
    let (s, rx) = sink();
    let c = Client::start(1, spec(&t.0, vec![fake(&log, &[])]), s);
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    let s = wait_log(&log, "response:client/registerCapability", 10);
    assert!(
        s.contains("response:workspace/configuration:[{\"answer\": 42}, null]"),
        "{s}"
    );
    assert!(
        s.contains("response:workspace/applyEdit:{\"applied\": false"),
        "{s}"
    );
    assert!(
        s.contains("initializationOptions:{\"checkOnSave\": false}"),
        "{s}"
    );
    assert!(
        s.contains(&format!("processId:{}", std::process::id())),
        "{s}"
    );
    // 子の環境: PATH は探す場所の並び、足した変数が届く、作業フォルダは根
    assert!(s.contains("\"CARGO_NET_OFFLINE\": \"true\""), "{s}");
    assert!(s.contains("\"PATH\": \"/usr/bin:/bin\""), "{s}");
    assert!(s.contains(&format!("cwd:{}", t.0.display())), "{s}");
    for line in s.lines().filter(|l| l.starts_with("env:")) {
        let v: serde_json::Value = serde_json::from_str(&line[4..]).unwrap();
        for (k, val) in v.as_object().unwrap() {
            if k.starts_with("TERACLAW_") {
                assert_eq!(val, "", "{k} must not reach the language server");
            }
        }
    }
    drop(c);
}

#[test]
fn a_crash_is_reported_and_later_requests_fail_fast() {
    let t = Temp::new("crash");
    let log = t.0.join("log.txt");
    let (s, rx) = sink();
    let c = Client::start(1, spec(&t.0, vec![fake(&log, &["delay=5"])]), s);
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    let file = t.0.join("a.rs");
    c.did_open(&file, "rust", 1, Arc::from("ok\n"));
    // 応答を待っている要求があるときに落ちる
    let (tx, rrx) = mpsc::channel();
    c.completion(
        &file,
        Position::new(0, 1),
        None,
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    std::thread::sleep(Duration::from_millis(200));
    let pid = c.info().unwrap().pid;
    // 偽物は補完の応答を遅らせている間は読まないので、外からプロセスを止めて「動いている途中で終わる」を作る
    let _ = std::process::Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .status();
    let st = wait_state(&rx, 10, |s| matches!(s, ServerState::Crashed { .. }));
    let ServerState::Crashed { message } = st else {
        unreachable!()
    };
    assert!(
        message.contains("exit") || message.contains("signal"),
        "{message}"
    );
    assert_eq!(
        rrx.recv_timeout(Duration::from_secs(5)).unwrap(),
        Err(RequestError::NotRunning)
    );
    let started = Instant::now();
    assert_eq!(
        completion_now(&c, &file, Position::new(0, 1), None),
        Err(RequestError::NotRunning)
    );
    assert!(started.elapsed() < Duration::from_millis(500));
    // 文書の変更は捨てられるだけ（落ちない）
    c.did_change(&file, 2, Arc::from("more\n"));
}

#[test]
fn a_server_that_exits_on_its_own_is_reported() {
    let t = Temp::new("selfexit");
    let log = t.0.join("log.txt");
    let (s, rx) = sink();
    let c = Client::start(1, spec(&t.0, vec![fake(&log, &[])]), s);
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    c.did_open(&t.0.join("a.rs"), "rust", 1, Arc::from("CRASH\n"));
    let st = wait_state(&rx, 10, |s| matches!(s, ServerState::Crashed { .. }));
    let ServerState::Crashed { message } = st else {
        unreachable!()
    };
    assert!(message.contains("exit status: 3"), "{message}");
}

#[test]
fn start_falls_back_to_the_next_candidate_and_reports_missing_servers() {
    let t = Temp::new("cands");
    let log1 = t.0.join("log1.txt");
    let log2 = t.0.join("log2.txt");
    // 1 つ目は初期化の前に終わる（rustup の代理が本体を持たないときと同じ）→ 2 つ目
    let (s, rx) = sink();
    let c = Client::start(
        1,
        spec(
            &t.0,
            vec![
                CommandSpec::new("teraclaw-no-such-server", &[]),
                fake(&log1, &["crash_on_init"]),
                fake(&log2, &["name=second"]),
            ],
        ),
        s,
    );
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    assert_eq!(c.info().unwrap().name, "second");
    // 見つからないものだけ → 未導入
    let (s, rx) = sink();
    let _c = Client::start(
        2,
        spec(&t.0, vec![CommandSpec::new("teraclaw-no-such-server", &[])]),
        s,
    );
    let st = wait_state(&rx, 10, |s| !s.is_live());
    let ServerState::NotInstalled { tried } = st else {
        panic!("{st:?}")
    };
    assert_eq!(
        tried,
        vec!["teraclaw-no-such-server (not found)".to_owned()]
    );
    // 見つかったが初期化の前に終わる → 失敗
    let (s, rx) = sink();
    let _c = Client::start(3, spec(&t.0, vec![fake(&log1, &["crash_on_init"])]), s);
    let st = wait_state(&rx, 10, |s| !s.is_live());
    assert!(
        matches!(st, ServerState::Failed { ref message } if message.contains("exited before initializing")),
        "{st:?}"
    );
}

#[test]
fn shutdown_sends_shutdown_and_exit_and_ends_the_process() {
    let t = Temp::new("shutdown");
    let log = t.0.join("log.txt");
    let (s, rx) = sink();
    let c = Client::start(1, spec(&t.0, vec![fake(&log, &[])]), s);
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    let pid = c.info().unwrap().pid;
    assert!(alive(pid));
    c.shutdown();
    assert_eq!(
        wait_state(&rx, 10, |s| matches!(s, ServerState::Stopped(_))),
        ServerState::Stopped(StopReason::Requested)
    );
    let s = wait_log(&log, "exiting", 5);
    let order: Vec<&str> = s
        .lines()
        .filter(|l| *l == "shutdown" || *l == "exit")
        .collect();
    assert_eq!(order, vec!["shutdown", "exit"]);
    assert!(!alive(pid));
}

#[test]
fn a_server_ignoring_shutdown_is_killed_in_time() {
    let t = Temp::new("stubborn");
    let log = t.0.join("log.txt");
    let (s, rx) = sink();
    let c = Client::start(1, spec(&t.0, vec![fake(&log, &["ignore_shutdown"])]), s);
    wait_state(&rx, 20, |s| *s == ServerState::Ready);
    let pid = c.info().unwrap().pid;
    let started = Instant::now();
    drop(c); // 窓口を落とすのも止める合図
    wait_state(&rx, 10, |s| matches!(s, ServerState::Stopped(_)));
    // shutdown の応答を 2 秒待ち、exit を送り、1 秒待ってから止める（exit で終わる偽物なので早い）
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    assert!(!alive(pid));
}

// ---- 管理（上限・使われないときの停止） ----

fn project(t: &Temp) -> PathBuf {
    let root = t.0.join("proj");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    root
}

fn manager_with_fakes(t: &Temp, max: usize) -> (Manager, Receiver<Event>) {
    let mut cfg = LspConfig {
        max_servers: max,
        ..LspConfig::default()
    };
    for k in ServerKind::ALL {
        let log = t.0.join(format!("{}.log", k.key()));
        cfg.server_mut(k).candidates = vec![fake(&log, &[&format!("name=fake-{}", k.key())])];
    }
    let (s, rx) = sink();
    let m = Manager::new(cfg, s).with_env(Some(t.0.clone()), Some("/usr/bin:/bin".into()));
    (m, rx)
}

/// 出来事を受けるたびに pump し、その間に動いているサーバーの数の最大を記録する。
fn pump_until(
    m: &mut Manager,
    rx: &Receiver<Event>,
    secs: u64,
    max_seen: &mut usize,
    mut done: impl FnMut(&Manager) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        *max_seen = (*max_seen).max(m.live_count());
        if done(m) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out: {:#?}", m.statuses());
        if rx.recv_timeout(Duration::from_millis(50)).is_ok() {
            m.pump(Instant::now());
        }
    }
}

fn state_of(m: &Manager, kind: ServerKind) -> Option<ServerState> {
    m.statuses()
        .into_iter()
        .find(|s| s.key.kind == kind)
        .map(|s| s.state)
}

#[test]
fn at_most_two_servers_run_and_the_least_recently_used_yields() {
    let t = Temp::new("limit");
    let root = project(&t);
    let (mut m, rx) = manager_with_fakes(&t, 2);
    assert!(m.allow_folder(&root, Instant::now()));
    let mut max_seen = 0;
    let rs = root.join("src/main.rs");
    let py = root.join("tool.py");
    let ts = root.join("web.ts");
    assert!(matches!(
        m.open(&rs, Arc::from("fn main() {}\n"), Instant::now()),
        Attach::Attached(_)
    ));
    pump_until(&mut m, &rx, 20, &mut max_seen, |m| {
        state_of(m, ServerKind::Rust) == Some(ServerState::Ready)
    });
    std::thread::sleep(Duration::from_millis(20));
    m.open(&py, Arc::from("x = 1\n"), Instant::now());
    pump_until(&mut m, &rx, 20, &mut max_seen, |m| {
        state_of(m, ServerKind::Python) == Some(ServerState::Ready)
    });
    std::thread::sleep(Duration::from_millis(20));
    // 3 つ目: 最も長く使われていない Rust が止まってから TypeScript が起動する
    m.open(&ts, Arc::from("let a = 1;\n"), Instant::now());
    assert_eq!(
        state_of(&m, ServerKind::TypeScript),
        Some(ServerState::Queued)
    );
    pump_until(&mut m, &rx, 20, &mut max_seen, |m| {
        state_of(m, ServerKind::TypeScript) == Some(ServerState::Ready)
    });
    assert_eq!(
        state_of(&m, ServerKind::Rust),
        Some(ServerState::Stopped(StopReason::Limit))
    );
    assert!(
        max_seen <= 2,
        "at most 2 servers may run at once, saw {max_seen}"
    );
    // 止めた Rust の文書を編集すると、今度は Python（最も長く使われていない）が譲る
    std::thread::sleep(Duration::from_millis(20));
    m.change(&rs, Arc::from("fn main() { }\n"), Instant::now());
    pump_until(&mut m, &rx, 20, &mut max_seen, |m| {
        state_of(m, ServerKind::Rust) == Some(ServerState::Ready)
    });
    assert_eq!(
        state_of(&m, ServerKind::Python),
        Some(ServerState::Stopped(StopReason::Limit))
    );
    assert!(max_seen <= 2, "saw {max_seen}");
    // 起動し直した Rust には文書が送り直されている（didOpen が 2 回。1 回目のサーバーは exit で終わった）
    let rlog = t.0.join("rust.log");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = read_log(&rlog);
        let opens = s.lines().filter(|l| *l == "textDocument/didOpen").count();
        if opens == 2 {
            assert!(s.contains("exiting"), "{s}");
            break;
        }
        assert!(Instant::now() < deadline, "{s}");
        std::thread::sleep(Duration::from_millis(20));
    }
    m.shutdown_all();
}

#[test]
fn an_idle_server_stops_and_comes_back_on_the_next_edit() {
    let t = Temp::new("idle");
    let root = project(&t);
    let (mut m, rx) = manager_with_fakes(&t, 2);
    assert!(m.allow_folder(&root, Instant::now()));
    let mut max_seen = 0;
    let py = root.join("a.py");
    let t0 = Instant::now();
    m.open(&py, Arc::from("x = 1\n"), t0);
    pump_until(&mut m, &rx, 20, &mut max_seen, |m| {
        state_of(m, ServerKind::Python) == Some(ServerState::Ready)
    });
    // 9 分では止めない、10 分で止める
    m.pump(t0 + Duration::from_secs(9 * 60));
    assert_eq!(state_of(&m, ServerKind::Python), Some(ServerState::Ready));
    m.pump(t0 + Duration::from_secs(10 * 60 + 1));
    pump_until(&mut m, &rx, 10, &mut max_seen, |m| {
        state_of(m, ServerKind::Python) == Some(ServerState::Stopped(StopReason::Idle))
    });
    assert_eq!(m.live_count(), 0);
    // 編集すると起動し直して、今の本文を送る
    m.change(
        &py,
        Arc::from("x = ERR\n"),
        t0 + Duration::from_secs(11 * 60),
    );
    pump_until(&mut m, &rx, 20, &mut max_seen, |m| {
        state_of(m, ServerKind::Python) == Some(ServerState::Ready)
    });
    let ev = wait_event(&rx, 10, |e| matches!(e, Event::Diagnostics { .. }));
    let Event::Diagnostics {
        id, diagnostics, ..
    } = ev
    else {
        unreachable!()
    };
    assert!(m.accepts(id, &py));
    assert_eq!(diagnostics.len(), 1);
    m.shutdown_all();
}

#[test]
fn missing_servers_and_other_files_leave_editing_alone() {
    let t = Temp::new("missing");
    let root = project(&t);
    let mut cfg = LspConfig::default();
    cfg.python.candidates = vec![CommandSpec::new("teraclaw-no-such-server", &["--stdio"])];
    let (s, rx) = sink();
    let mut m = Manager::new(cfg, s).with_env(Some(t.0.clone()), Some("/usr/bin:/bin".into()));
    assert!(m.allow_folder(&root, Instant::now()));
    let py = root.join("a.py");
    assert!(matches!(
        m.open(&py, Arc::from("x = 1\n"), Instant::now()),
        Attach::Attached(_)
    ));
    let mut max_seen = 0;
    pump_until(&mut m, &rx, 10, &mut max_seen, |m| {
        matches!(
            state_of(m, ServerKind::Python),
            Some(ServerState::NotInstalled { .. })
        )
    });
    // 補完はすぐ「動いていない」、変更・保存・閉じるは何も起こさない
    let (tx, rrx) = mpsc::channel();
    m.completion(
        &py,
        Position::new(0, 1),
        None,
        Instant::now(),
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    assert_eq!(
        rrx.recv_timeout(Duration::from_secs(1)).unwrap(),
        Err(RequestError::NotRunning)
    );
    m.change(&py, Arc::from("x = 2\n"), Instant::now());
    m.save(&py, Instant::now());
    m.close(&py);
    // 対象外・大きすぎる・Cargo.toml の無い Rust
    assert_eq!(
        m.open(&root.join("README.md"), Arc::from("# x"), Instant::now()),
        Attach::Unsupported
    );
    let big: String = "x".repeat(m.config().max_file_bytes + 1);
    assert_eq!(
        m.open(
            &root.join("big.py"),
            Arc::from(big.as_str()),
            Instant::now()
        ),
        Attach::TooLarge
    );
    let loose = t.0.join("loose/a.rs");
    std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
    assert_eq!(
        m.open(&loose, Arc::from("fn x() {}"), Instant::now()),
        Attach::NoProject
    );
    assert_eq!(m.live_count(), 0);
}

// ---- フォルダの許可（公開前の安全策。PLAN Q25） ----

/// 種類ごとに起動の回数を数える偽物を設定した管理（許可はしない）。
fn manager_with_counters(t: &Temp) -> (Manager, Receiver<Event>) {
    let mut cfg = LspConfig::default();
    for k in ServerKind::ALL {
        let log = t.0.join(format!("{}.log", k.key()));
        let count = t.0.join(format!("{}.count", k.key()));
        cfg.server_mut(k).candidates = vec![fake(
            &log,
            &[
                &format!("name=fake-{}", k.key()),
                &format!("count={}", count.display()),
            ],
        )];
    }
    let (s, rx) = sink();
    let m = Manager::new(cfg, s).with_env(Some(t.0.clone()), Some("/usr/bin:/bin".into()));
    (m, rx)
}

/// 起動の回数（数えるファイルの行数。無ければ 0）。
fn starts(t: &Temp, kind: ServerKind) -> usize {
    read_log(&t.0.join(format!("{}.count", kind.key())))
        .lines()
        .filter(|l| l.starts_with("start "))
        .count()
}

fn total_starts(t: &Temp) -> usize {
    ServerKind::ALL.iter().map(|k| starts(t, *k)).sum()
}

/// 偽物が起動していれば数えるファイルに書くまでの猶予を置いてから数える。
fn settle() {
    std::thread::sleep(Duration::from_millis(800));
}

fn complete_via_manager(m: &mut Manager, path: &Path) -> Result<CompletionResponse, RequestError> {
    let (tx, rx) = mpsc::channel();
    m.completion(
        path,
        Position::new(0, 1),
        Some("a".into()),
        Instant::now(),
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    rx.recv_timeout(Duration::from_secs(2)).unwrap()
}

#[test]
fn unallowed_folders_start_no_server_by_any_path() {
    let t = Temp::new("untrusted");
    let root = project(&t);
    let (mut m, rx) = manager_with_counters(&t);
    let t0 = Instant::now();
    let rs = root.join("src/main.rs");
    let py = root.join("tool.py");
    let ts = root.join("web.ts");
    let js = root.join("app.js");
    // 全言語: 割り当てるが起動しない。許可の単位は根のフォルダ（実体のパス）
    for (p, text) in [
        (&rs, "fn main() { ERR }\n"),
        (&py, "x = ERR\n"),
        (&ts, "let a = ERR;\n"),
        (&js, "let b = ERR;\n"),
    ] {
        match m.open(p, Arc::from(text), t0) {
            Attach::Untrusted { folder, .. } => assert_eq!(folder, root),
            other => panic!("{p:?}: {other:?}"),
        }
        assert_eq!(m.untrusted_folder(p), Some(root.clone()));
    }
    // 編集・保存・補完・起動し直し（1 つ・全部）・待ちと使われないときの確かめ・名前の変更
    m.change(&rs, Arc::from("fn main() { }\n"), t0);
    m.save(&py, t0);
    for p in [&rs, &py, &ts, &js] {
        assert_eq!(
            complete_via_manager(&mut m, p),
            Ok(CompletionResponse::Array(Vec::new()))
        );
    }
    let key = teraclaw_lsp::ServerKey {
        kind: ServerKind::Rust,
        root: Some(root.clone()),
    };
    m.restart(Some(&key), t0);
    m.restart(None, t0);
    m.pump(t0 + Duration::from_secs(11 * 60));
    m.rename(&ts, &root.join("web2.ts"), t0);
    settle();
    while rx.try_recv().is_ok() {}
    m.pump(Instant::now());
    settle();
    assert_eq!(total_starts(&t), 0, "no server process may start");
    assert_eq!(m.live_count(), 0);
    assert!(m.statuses().iter().all(|s| !s.state.is_live()));
    m.shutdown_all();
}

#[test]
fn allowing_a_folder_starts_only_its_servers_and_follows_real_paths() {
    let t = Temp::new("allow");
    // 2 つのプロジェクト（別の根）。a の中のリンクは b を指す
    let a = t.0.join("a");
    let b = t.0.join("b");
    for d in [&a, &b] {
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&b, a.join("link")).unwrap();
    let (mut m, rx) = manager_with_counters(&t);
    let t0 = Instant::now();
    let a_rs = a.join("src/main.rs");
    let b_py = b.join("tool.py");
    let b_rs = b.join("src/lib.rs");
    m.open(&a_rs, Arc::from("fn main() {}\n"), t0);
    m.open(&b_py, Arc::from("x = 1\n"), t0);
    m.open(&b_rs, Arc::from("fn b() {}\n"), t0);
    // a の中のリンクを通した b のファイルは、b として扱う
    #[cfg(unix)]
    {
        let via_link = a.join("link/src/via.rs");
        match m.open(&via_link, Arc::from("fn v() {}\n"), t0) {
            Attach::Untrusted { folder, key } => {
                assert_eq!(folder, b);
                assert_eq!(key.root, Some(b.clone()));
            }
            other => panic!("{other:?}"),
        }
    }
    settle();
    assert_eq!(total_starts(&t), 0);
    // a だけを許可する（リンクのパスでなく実体で覚える）
    assert!(m.allow_folder(&a, t0));
    let mut max_seen = 0;
    pump_until(&mut m, &rx, 20, &mut max_seen, |m| {
        m.status_for(&a_rs).map(|s| s.state) == Some(ServerState::Ready)
    });
    assert_eq!(starts(&t, ServerKind::Rust), 1, "only a's server starts");
    // b の文書は許可していないまま。編集・補完・全部の起動し直し・待ちでも b のサーバーは起動しない
    assert_eq!(m.untrusted_folder(&b_py), Some(b.clone()));
    assert_eq!(m.untrusted_folder(&a_rs), None);
    m.change(&b_py, Arc::from("x = 2\n"), Instant::now());
    m.change(&b_rs, Arc::from("fn b() { }\n"), Instant::now());
    assert_eq!(
        complete_via_manager(&mut m, &b_py),
        Ok(CompletionResponse::Array(Vec::new()))
    );
    m.restart(None, Instant::now());
    pump_until(&mut m, &rx, 20, &mut max_seen, |m| {
        m.status_for(&a_rs).map(|s| s.state) == Some(ServerState::Ready)
    });
    settle();
    m.pump(Instant::now());
    assert_eq!(starts(&t, ServerKind::Python), 0);
    assert_eq!(starts(&t, ServerKind::TypeScript), 0);
    // Rust は a の起動 1 回と、a の起動し直し 1 回だけ（b の Rust は起動しない）
    assert_eq!(starts(&t, ServerKind::Rust), 2);
    let rust_roots: Vec<_> = m
        .statuses()
        .into_iter()
        .filter(|s| s.state.is_live())
        .map(|s| s.key.root)
        .collect();
    assert_eq!(rust_roots, vec![Some(a.clone())]);
    // サーバーに渡したのは a のファイルだけ（b の本文は送らない）
    let sent = read_log(&t.0.join("rust.log"));
    assert!(!sent.contains("fn b()"), "{sent}");
    m.shutdown_all();
}

#[test]
fn allow_folder_rejects_missing_folders_and_dot_dot_tricks() {
    let t = Temp::new("allow-edge");
    let root = project(&t);
    let (mut m, _rx) = manager_with_counters(&t);
    assert!(!m.allow_folder(&t.0.join("no-such-folder"), Instant::now()));
    assert!(m.allow_folder(&root, Instant::now()));
    // 許可したフォルダから `..` で外へ出るパス（まだ無いフォルダ）は中と判定しない
    let outside = root.join("../elsewhere/x.py");
    let attach = m.open(&outside, Arc::from("x = 1\n"), Instant::now());
    assert!(
        !matches!(attach, Attach::Attached(_)),
        "a path leaving the allowed folder must not attach: {attach:?}"
    );
    settle();
    assert_eq!(total_starts(&t), 0);
}
