//! 1 つの言語サーバーのプロセスと、その送受信。
//!
//! スレッドの分け方（非同期の実行環境を持ち込まない。S1 と同じ型）:
//!
//! - **制御のスレッド**（1 つ）: コマンドを探して起動し、`initialize` を待ち、要求の ID と応答を対応させ、
//!   時間の上限を見て、止める。文書の本文の写しを持ち、位置を変換する
//! - **読み取りのスレッド**: サーバーの標準出力から枠組みを読み、制御のスレッドへ渡す
//! - **書き込みのスレッド**: サーバーの標準入力へ書く（サーバーが読まずに管が詰まっても、制御のスレッドを
//!   止めない）
//! - **標準エラーのスレッド**: 最後の数行だけを残す（落ちたときの説明に使う。管を詰まらせない）
//!
//! 呼び出し側（UI のスレッド）は送るだけで待たない。結果は [`Event`] と、補完の要求ごとの返事の関数で届く。

use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lsp_types::{CompletionResponse, CompletionTextEdit, Position, Range};
use serde_json::{Value, json};

use crate::config::lookup;
use crate::framing::{read_message, write_message};
use crate::spec::{CommandSpec, ServerKind, resolve};
use crate::text::{DocText, Encoding};
use crate::uri::{path_to_uri, uri_to_path};

/// サーバーの番号（起動のたびに新しい）。
pub type ServerId = u64;

/// サーバーの状態。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerState {
    /// 同時に動かす数の上限に達していて、別のサーバーが止まるのを待っている。
    Queued,
    Starting,
    Ready,
    Stopping,
    Stopped(StopReason),
    /// どの候補も見つからなかった（未導入）。
    NotInstalled {
        tried: Vec<String>,
    },
    /// 見つかったが、起動・初期化に失敗した。
    Failed {
        message: String,
    },
    /// 動いている途中で終わった。
    Crashed {
        message: String,
    },
}

impl ServerState {
    /// 子のプロセスを持ちうる状態か（同時に動かす数に数える）。
    pub fn is_live(&self) -> bool {
        matches!(self, Self::Starting | Self::Ready | Self::Stopping)
    }

    /// 画面の表記（英語）。
    pub fn label(&self) -> String {
        match self {
            Self::Queued => "waiting".into(),
            Self::Starting => "starting".into(),
            Self::Ready => "ready".into(),
            Self::Stopping => "stopping".into(),
            Self::Stopped(StopReason::Idle) => "stopped (idle)".into(),
            Self::Stopped(StopReason::Limit) => "stopped (limit)".into(),
            Self::Stopped(StopReason::Requested) => "stopped".into(),
            Self::NotInstalled { .. } => "not installed".into(),
            Self::Failed { .. } => "failed to start".into(),
            Self::Crashed { .. } => "stopped unexpectedly".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// 使われなくなって一定時間が過ぎた。
    Idle,
    /// 同時に動かす数の上限のため、別のサーバーに譲った。
    Limit,
    /// 終了・再起動の求め。
    Requested,
}

/// 初期化で分かったサーバーの情報。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfo {
    /// 画面に出す名前（`serverInfo.name`。無ければ実行ファイルの名前）。
    pub name: String,
    pub version: Option<String>,
    pub program: PathBuf,
    pub pid: u32,
    pub encoding: Encoding,
    pub completion: bool,
    pub trigger_characters: Vec<String>,
}

/// サーバーから届いたもの（呼び出し側の関数へ、制御のスレッドから渡す）。
#[derive(Clone, Debug)]
pub enum Event {
    State {
        id: ServerId,
        kind: ServerKind,
        state: ServerState,
        info: Option<ServerInfo>,
    },
    /// 診断（位置は「文字の桁」）。`version` はサーバーが示した文書の版。
    Diagnostics {
        id: ServerId,
        path: PathBuf,
        version: Option<i32>,
        diagnostics: Vec<lsp_types::Diagnostic>,
    },
    /// `window/showMessage` の誤り・警告。
    Message {
        id: ServerId,
        kind: ServerKind,
        error: bool,
        text: String,
    },
}

/// 出来事を受ける関数（どのスレッドから呼ばれてもよいこと）。
pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// 要求の失敗。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestError {
    Timeout,
    /// 同じ文書の新しい要求で取り消した。
    Cancelled,
    /// サーバーが動いていない・止まった。
    NotRunning,
    /// サーバーが誤りを返した。
    Server(String),
    /// 応答の形が違う。
    Invalid(String),
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => write!(f, "timed out"),
            Self::Cancelled => write!(f, "cancelled"),
            Self::NotRunning => write!(f, "language server is not running"),
            Self::Server(m) => write!(f, "language server error: {m}"),
            Self::Invalid(m) => write!(f, "invalid response: {m}"),
        }
    }
}

/// 補完の返事の関数（制御のスレッドから 1 回だけ呼ぶ。呼ばずに捨てることもある＝送れなかった）。
pub type CompletionReply = Box<dyn FnOnce(Result<CompletionResponse, RequestError>) + Send>;

/// 1 回の補完で返す候補の上限（それより多ければ切って `isIncomplete` にする）。
pub const MAX_COMPLETION_ITEMS: usize = 1000;

/// サーバーを起動するための材料。
#[derive(Clone, Debug)]
pub struct ServerSpec {
    pub kind: ServerKind,
    pub root: Option<PathBuf>,
    pub candidates: Vec<CommandSpec>,
    /// コマンドを探す場所（子の `PATH` にもする）。
    pub search_dirs: Vec<PathBuf>,
    pub home: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub initialization_options: Value,
    pub settings: Value,
    pub request_timeout: Duration,
    pub init_timeout: Duration,
}

enum DocOp {
    Open {
        uri: String,
        language_id: &'static str,
        version: i32,
        text: Arc<str>,
    },
    Change {
        uri: String,
        version: i32,
        text: Arc<str>,
    },
    Save {
        uri: String,
    },
    Close {
        uri: String,
    },
}

enum Cmd {
    Doc(DocOp),
    Completion {
        uri: String,
        pos: Position,
        trigger: Option<String>,
        reply: CompletionReply,
    },
    Incoming {
        epoch: u32,
        msg: Value,
    },
    ReaderClosed {
        epoch: u32,
        why: String,
    },
    Shutdown(StopReason),
}

struct Shared {
    state: ServerState,
    info: Option<ServerInfo>,
}

/// 1 つのサーバーの窓口。落とすと（`Drop`）サーバーを止める。
pub struct Client {
    id: ServerId,
    kind: ServerKind,
    tx: Sender<Cmd>,
    shared: Arc<Mutex<Shared>>,
}

impl Client {
    /// 起動を始める（すぐ戻る。コマンドを探す・起動する・初期化するのは制御のスレッド）。
    pub fn start(id: ServerId, spec: ServerSpec, sink: Sink) -> Self {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared {
            state: ServerState::Starting,
            info: None,
        }));
        let kind = spec.kind;
        let ctl = Control {
            id,
            spec,
            sink,
            shared: shared.clone(),
            rx,
            tx: tx.clone(),
            epoch: 0,
            proc: None,
            info: None,
            encoding: Encoding::Utf16,
            sync: SyncCaps::default(),
            next_id: 1,
            pending: HashMap::new(),
            docs: HashMap::new(),
            pushed: HashMap::new(),
            pulled: HashMap::new(),
            pull_due: HashMap::new(),
            queued: VecDeque::new(),
        };
        let spawned = std::thread::Builder::new()
            .name(format!("lsp-{}-{id}", kind.key()))
            .spawn(move || ctl.run());
        if let Err(e) = spawned {
            let mut s = lock(&shared);
            s.state = ServerState::Failed {
                message: format!("cannot start a thread: {e}"),
            };
        }
        Self {
            id,
            kind,
            tx,
            shared,
        }
    }

    pub fn id(&self) -> ServerId {
        self.id
    }

    pub fn kind(&self) -> ServerKind {
        self.kind
    }

    pub fn state(&self) -> ServerState {
        lock(&self.shared).state.clone()
    }

    pub fn info(&self) -> Option<ServerInfo> {
        lock(&self.shared).info.clone()
    }

    pub fn did_open(&self, path: &Path, language_id: &'static str, version: i32, text: Arc<str>) {
        let _ = self.tx.send(Cmd::Doc(DocOp::Open {
            uri: path_to_uri(path),
            language_id,
            version,
            text,
        }));
    }

    pub fn did_change(&self, path: &Path, version: i32, text: Arc<str>) {
        let _ = self.tx.send(Cmd::Doc(DocOp::Change {
            uri: path_to_uri(path),
            version,
            text,
        }));
    }

    pub fn did_save(&self, path: &Path) {
        let _ = self.tx.send(Cmd::Doc(DocOp::Save {
            uri: path_to_uri(path),
        }));
    }

    pub fn did_close(&self, path: &Path) {
        let _ = self.tx.send(Cmd::Doc(DocOp::Close {
            uri: path_to_uri(path),
        }));
    }

    /// 補完を求める（`pos` は「文字の桁」）。サーバーが動いていなければすぐ `NotRunning` を返す。
    pub fn completion(
        &self,
        path: &Path,
        pos: Position,
        trigger: Option<String>,
        reply: CompletionReply,
    ) {
        let cmd = Cmd::Completion {
            uri: path_to_uri(path),
            pos,
            trigger,
            reply,
        };
        if let Err(mpsc::SendError(Cmd::Completion { reply, .. })) = self.tx.send(cmd) {
            reply(Err(RequestError::NotRunning));
        }
    }

    /// 止める（`shutdown` → `exit` → 時間が過ぎたらプロセスグループごと止める）。すぐ戻る。
    pub fn shutdown(&self) {
        self.stop(StopReason::Requested);
    }

    /// 理由を付けて止める（使われない・上限）。
    pub fn stop(&self, reason: StopReason) {
        let _ = self.tx.send(Cmd::Shutdown(reason));
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown(StopReason::Requested));
    }
}

fn lock(m: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Clone, Copy, Debug, Default)]
struct SyncCaps {
    /// `didChange` を送らない（`TextDocumentSyncKind::None`）。
    no_change: bool,
    /// 診断を取りに行ける（`diagnosticProvider`）。rust-analyzer は自前の診断（型の不一致等）を
    /// この形でだけ返す（押し出すのは cargo check の結果だけ）。
    pull: bool,
    /// `didSave` を送る。
    save: bool,
    save_include_text: bool,
}

struct Proc {
    child: Child,
    writer: Sender<Value>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    program: PathBuf,
}

enum PendingKind {
    Initialize,
    Shutdown,
    Completion { uri: String, reply: CompletionReply },
    Diagnostic { uri: String, version: i32 },
}

struct Pending {
    deadline: Instant,
    kind: PendingKind,
}

struct Control {
    id: ServerId,
    spec: ServerSpec,
    sink: Sink,
    shared: Arc<Mutex<Shared>>,
    rx: Receiver<Cmd>,
    tx: Sender<Cmd>,
    epoch: u32,
    proc: Option<Proc>,
    info: Option<ServerInfo>,
    encoding: Encoding,
    sync: SyncCaps,
    next_id: i64,
    pending: HashMap<i64, Pending>,
    /// 開いている文書（URI → 版と本文の写し）。位置の変換に使う。
    docs: HashMap<String, (i32, DocText)>,
    /// 文書ごとの診断（サーバーが押し出したもの・こちらが取りに行ったもの。位置は変換済み）。
    pushed: HashMap<String, Vec<lsp_types::Diagnostic>>,
    pulled: HashMap<String, Vec<lsp_types::Diagnostic>>,
    /// 取りに行く診断（LSP 3.17 の `textDocument/diagnostic`）の予定（編集が止まってから少し待つ）。
    pull_due: HashMap<String, Instant>,
    /// 初期化を待つ間に届いたコマンド。
    queued: VecDeque<Cmd>,
}

const TICK: Duration = Duration::from_millis(50);
/// 編集が止まってから診断を取りに行くまで。
const PULL_DELAY: Duration = Duration::from_millis(250);
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);
const EXIT_WAIT: Duration = Duration::from_secs(1);
const STDERR_LINES: usize = 20;

enum Phase {
    Stop(StopReason),
    Dead(String),
}

impl Control {
    fn set_state(&self, state: ServerState) {
        {
            let mut s = lock(&self.shared);
            s.state = state.clone();
            s.info = self.info.clone();
        }
        (self.sink)(Event::State {
            id: self.id,
            kind: self.spec.kind,
            state,
            info: self.info.clone(),
        });
    }

    fn run(mut self) {
        self.set_state(ServerState::Starting);
        let mut tried: Vec<String> = Vec::new();
        let mut failure: Option<String> = None;
        let candidates = self.spec.candidates.clone();
        let mut started = false;
        for cand in &candidates {
            let program = match resolve(
                cand,
                &self.spec.search_dirs,
                self.spec.home.as_deref(),
                self.spec.root.as_deref(),
            ) {
                Ok(p) => p,
                Err(why) => {
                    tried.push(format!("{} ({why})", cand.program));
                    continue;
                }
            };
            if let Err(e) = self.launch(&program, &cand.args) {
                failure = Some(format!("{}: {e}", program.display()));
                continue;
            }
            match self.initialize() {
                Ok(()) => {
                    started = true;
                    break;
                }
                Err(Abort::Shutdown(reason)) => {
                    self.kill();
                    self.fail_all(RequestError::NotRunning);
                    self.set_state(ServerState::Stopped(reason));
                    return;
                }
                Err(Abort::Failed(e)) => {
                    let tail = self.stderr_tail();
                    self.kill();
                    failure = Some(if tail.is_empty() {
                        format!("{}: {e}", program.display())
                    } else {
                        format!("{}: {e}: {tail}", program.display())
                    });
                }
            }
        }
        if !started {
            self.fail_all(RequestError::NotRunning);
            let state = match failure {
                Some(message) => ServerState::Failed { message },
                None => ServerState::NotInstalled { tried },
            };
            self.set_state(state);
            self.drain_until_shutdown();
            return;
        }
        self.set_state(ServerState::Ready);
        while let Some(cmd) = self.queued.pop_front() {
            if let Some(phase) = self.handle(cmd) {
                return self.finish(phase);
            }
        }
        loop {
            let phase = match self.rx.recv_timeout(TICK) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                // 窓口が落とされた（アプリの終了）
                Err(RecvTimeoutError::Disconnected) => Some(Phase::Stop(StopReason::Requested)),
            };
            if let Some(p) = phase {
                return self.finish(p);
            }
            self.expire();
            self.run_pulls();
            if let Some(p) = &mut self.proc
                && let Ok(Some(status)) = p.child.try_wait()
            {
                let msg = format!("exited ({status})");
                return self.finish(Phase::Dead(msg));
            }
        }
    }

    fn finish(mut self, phase: Phase) {
        match phase {
            Phase::Stop(reason) => {
                self.set_state(ServerState::Stopping);
                self.graceful_shutdown();
                self.fail_all(RequestError::NotRunning);
                self.set_state(ServerState::Stopped(reason));
            }
            Phase::Dead(why) => {
                // 標準エラーの最後を少し待ってから読む
                std::thread::sleep(Duration::from_millis(50));
                let tail = self.stderr_tail();
                self.kill();
                self.fail_all(RequestError::NotRunning);
                let message = if tail.is_empty() {
                    why
                } else {
                    format!("{why}: {tail}")
                };
                self.set_state(ServerState::Crashed { message });
                self.drain_until_shutdown();
            }
        }
    }

    /// 止まった後に届くコマンドに答える（補完は `NotRunning`）。窓口が落とされたら終わる。
    fn drain_until_shutdown(&mut self) {
        while let Ok(cmd) = self.rx.recv() {
            match cmd {
                Cmd::Completion { reply, .. } => reply(Err(RequestError::NotRunning)),
                Cmd::Shutdown(_) => return,
                _ => {}
            }
        }
    }

    fn launch(&mut self, program: &Path, args: &[String]) -> std::io::Result<()> {
        self.epoch += 1;
        let epoch = self.epoch;
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let cwd = self
            .spec
            .root
            .clone()
            .or_else(|| self.spec.home.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        cmd.current_dir(cwd);
        if let Ok(path) = std::env::join_paths(&self.spec.search_dirs) {
            cmd.env("PATH", path);
        }
        // gateway のトークン等を子へ渡さない（端末と同じ方針。S4d-notes §2）
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("TERACLAW_") {
                cmd.env(k, "");
            }
        }
        for (k, v) in &self.spec.env {
            cmd.env(k, v);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            // 止めるときに、サーバーが起動した子（tsserver・cargo 等）もまとめて止めるため
            cmd.process_group(0);
        }
        let mut child = cmd.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        let stderr_pipe = child.stderr.take();
        // 書き込み
        let (wtx, wrx) = mpsc::channel::<Value>();
        let _ = std::thread::Builder::new()
            .name("lsp-writer".into())
            .spawn(move || writer_loop(stdin, wrx));
        // 読み取り
        let tx = self.tx.clone();
        let _ = std::thread::Builder::new()
            .name("lsp-reader".into())
            .spawn(move || {
                let mut r = BufReader::new(stdout);
                loop {
                    match read_message(&mut r) {
                        Ok(msg) => {
                            if tx.send(Cmd::Incoming { epoch, msg }).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Cmd::ReaderClosed {
                                epoch,
                                why: e.to_string(),
                            });
                            return;
                        }
                    }
                }
            });
        // 標準エラー（最後の数行だけ）
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(mut err) = stderr_pipe {
            let tail2 = tail.clone();
            let _ = std::thread::Builder::new()
                .name("lsp-stderr".into())
                .spawn(move || {
                    let mut buf = [0u8; 4096];
                    let mut line = Vec::new();
                    while let Ok(n) = err.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        for &b in &buf[..n] {
                            if b == b'\n' {
                                push_tail(&tail2, &line);
                                line.clear();
                            } else if line.len() < 2000 {
                                line.push(b);
                            }
                        }
                    }
                    if !line.is_empty() {
                        push_tail(&tail2, &line);
                    }
                });
        }
        self.proc = Some(Proc {
            child,
            writer: wtx,
            stderr: tail,
            program: program.to_path_buf(),
        });
        Ok(())
    }

    fn stderr_tail(&self) -> String {
        let Some(p) = &self.proc else {
            return String::new();
        };
        let t = p.stderr.lock().unwrap_or_else(|e| e.into_inner());
        let lines: Vec<&str> = t.iter().rev().take(3).map(String::as_str).collect();
        let mut v: Vec<&str> = lines.into_iter().rev().collect();
        v.retain(|l| !l.trim().is_empty());
        v.join(" / ")
    }

    fn send(&self, msg: Value) {
        if let Some(p) = &self.proc {
            let _ = p.writer.send(msg);
        }
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        kind: PendingKind,
        timeout: Duration,
    ) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(
            id,
            Pending {
                deadline: Instant::now() + timeout,
                kind,
            },
        );
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    fn initialize(&mut self) -> Result<(), Abort> {
        let root_uri = self.spec.root.as_deref().map(path_to_uri);
        let folders = match (&self.spec.root, &root_uri) {
            (Some(r), Some(u)) => json!([{
                "uri": u,
                "name": r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            }]),
            _ => Value::Null,
        };
        let params = json!({
            "processId": std::process::id(),
            "clientInfo": {"name": "teraclaw", "version": env!("CARGO_PKG_VERSION")},
            "locale": "en",
            "rootPath": self.spec.root.as_ref().map(|r| r.to_string_lossy().into_owned()),
            "rootUri": root_uri,
            "workspaceFolders": folders,
            "initializationOptions": self.spec.initialization_options,
            "capabilities": client_capabilities(),
            "trace": "off"
        });
        let timeout = self.spec.init_timeout;
        let init_id = self.request("initialize", params, PendingKind::Initialize, timeout);
        let deadline = Instant::now() + timeout;
        let epoch = self.epoch;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.pending.remove(&init_id);
                return Err(Abort::Failed("no response to initialize".into()));
            }
            match self.rx.recv_timeout(left.min(TICK)) {
                Ok(Cmd::Incoming { epoch: g, msg }) if g == epoch => {
                    if msg.get("id").and_then(Value::as_i64) == Some(init_id)
                        && msg.get("method").is_none()
                    {
                        self.pending.remove(&init_id);
                        if let Some(err) = msg.get("error") {
                            return Err(Abort::Failed(format!("initialize failed: {err}")));
                        }
                        self.apply_capabilities(msg.get("result").unwrap_or(&Value::Null));
                        self.notify("initialized", json!({}));
                        if self
                            .spec
                            .settings
                            .as_object()
                            .is_some_and(|o| !o.is_empty())
                        {
                            self.notify(
                                "workspace/didChangeConfiguration",
                                json!({"settings": self.spec.settings}),
                            );
                        }
                        return Ok(());
                    }
                    // 初期化の間のサーバーからの要求（進み具合の作成等）にも答える
                    self.handle_incoming(msg);
                }
                Ok(Cmd::ReaderClosed { epoch: g, why }) if g == epoch => {
                    // 標準エラーを読み終える時間を少し与える
                    std::thread::sleep(Duration::from_millis(100));
                    let status = self
                        .proc
                        .as_mut()
                        .and_then(|p| p.child.try_wait().ok().flatten())
                        .map(|s| s.to_string());
                    return Err(Abort::Failed(match status {
                        Some(s) => format!("exited before initializing ({s})"),
                        None => format!("closed its output before initializing ({why})"),
                    }));
                }
                Ok(Cmd::Incoming { .. } | Cmd::ReaderClosed { .. }) => {}
                Ok(Cmd::Shutdown(reason)) => return Err(Abort::Shutdown(reason)),
                Ok(other) => self.queued.push_back(other),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Abort::Shutdown(StopReason::Requested));
                }
            }
        }
    }

    fn apply_capabilities(&mut self, result: &Value) {
        let caps = result.get("capabilities").unwrap_or(&Value::Null);
        self.encoding = Encoding::from_lsp(caps.get("positionEncoding").and_then(Value::as_str));
        let completion = caps.get("completionProvider").filter(|v| !v.is_null());
        let trigger_characters = completion
            .and_then(|c| c.get("triggerCharacters"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let sync = caps.get("textDocumentSync");
        self.sync = match sync {
            Some(Value::Number(n)) => SyncCaps {
                no_change: n.as_u64() == Some(0),
                pull: false,
                save: false,
                save_include_text: false,
            },
            Some(Value::Object(o)) => {
                let save = o.get("save");
                SyncCaps {
                    no_change: o.get("change").and_then(Value::as_u64) == Some(0),
                    pull: false,
                    save: match save {
                        Some(Value::Bool(b)) => *b,
                        Some(Value::Object(_)) => true,
                        _ => false,
                    },
                    save_include_text: save
                        .and_then(|s| s.get("includeText"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                }
            }
            _ => SyncCaps::default(),
        };
        self.sync.pull = caps.get("diagnosticProvider").is_some_and(|v| !v.is_null());
        let program = self
            .proc
            .as_ref()
            .map(|p| p.program.clone())
            .unwrap_or_default();
        let server_info = result.get("serverInfo");
        let name = server_info
            .and_then(|s| s.get("name"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                program
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| self.spec.kind.label().to_owned())
            });
        self.info = Some(ServerInfo {
            name,
            version: server_info
                .and_then(|s| s.get("version"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            pid: self.proc.as_ref().map_or(0, |p| p.child.id()),
            program,
            encoding: self.encoding,
            completion: completion.is_some(),
            trigger_characters,
        });
    }

    /// 1 つのコマンドを処理する。止める・落ちたときは段階を返す。
    fn handle(&mut self, cmd: Cmd) -> Option<Phase> {
        match cmd {
            Cmd::Doc(op) => self.doc(op),
            Cmd::Completion {
                uri,
                pos,
                trigger,
                reply,
            } => self.completion(uri, pos, trigger, reply),
            Cmd::Incoming { epoch, msg } if epoch == self.epoch => self.handle_incoming(msg),
            Cmd::Incoming { .. } => {}
            Cmd::ReaderClosed { epoch, why } if epoch == self.epoch => {
                let status = self
                    .proc
                    .as_mut()
                    .and_then(|p| {
                        // 終わるまで少し待つ（出力を閉じた直後は終了の状態がまだ無いことがある）
                        for _ in 0..10 {
                            if let Ok(Some(s)) = p.child.try_wait() {
                                return Some(s);
                            }
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        None
                    })
                    .map(|s| format!("exited ({s})"));
                return Some(Phase::Dead(status.unwrap_or(why)));
            }
            Cmd::ReaderClosed { .. } => {}
            Cmd::Shutdown(reason) => return Some(Phase::Stop(reason)),
        }
        None
    }

    fn doc(&mut self, op: DocOp) {
        match op {
            DocOp::Open {
                uri,
                language_id,
                version,
                text,
            } => {
                self.notify(
                    "textDocument/didOpen",
                    json!({"textDocument": {
                        "uri": uri, "languageId": language_id, "version": version, "text": &*text
                    }}),
                );
                self.schedule_pull(&uri, Duration::ZERO);
                self.docs.insert(uri, (version, DocText::new(text)));
            }
            DocOp::Change { uri, version, text } => {
                if !self.sync.no_change {
                    // 全文の同期（範囲を書かない変更は全文の置き換え。LSP 3.17）
                    self.notify(
                        "textDocument/didChange",
                        json!({
                            "textDocument": {"uri": uri, "version": version},
                            "contentChanges": [{"text": &*text}]
                        }),
                    );
                }
                self.schedule_pull(&uri, PULL_DELAY);
                self.docs.insert(uri, (version, DocText::new(text)));
            }
            DocOp::Save { uri } => {
                if self.sync.save {
                    let mut params = json!({"textDocument": {"uri": uri}});
                    if self.sync.save_include_text
                        && let Some((_, d)) = self.docs.get(&uri)
                    {
                        params["text"] = Value::String(d.text().to_string());
                    }
                    self.notify("textDocument/didSave", params);
                }
            }
            DocOp::Close { uri } => {
                self.notify(
                    "textDocument/didClose",
                    json!({"textDocument": {"uri": uri}}),
                );
                self.docs.remove(&uri);
                self.pushed.remove(&uri);
                self.pulled.remove(&uri);
                self.pull_due.remove(&uri);
            }
        }
    }

    fn completion(
        &mut self,
        uri: String,
        pos: Position,
        trigger: Option<String>,
        reply: CompletionReply,
    ) {
        let completion = self.info.as_ref().is_some_and(|i| i.completion);
        let Some((_, doc)) = self.docs.get(&uri) else {
            reply(Ok(CompletionResponse::Array(Vec::new())));
            return;
        };
        if !completion {
            reply(Ok(CompletionResponse::Array(Vec::new())));
            return;
        }
        let server_pos = doc.to_units(pos, self.encoding);
        let is_trigger = trigger.as_ref().is_some_and(|t| {
            self.info
                .as_ref()
                .is_some_and(|i| i.trigger_characters.contains(t))
        });
        let context = if is_trigger {
            json!({"triggerKind": 2, "triggerCharacter": trigger})
        } else {
            json!({"triggerKind": 1})
        };
        // 同じ文書の前の補完の要求は取り消す（打つたびに求めるので、古いものは要らない）
        let stale: Vec<i64> = self
            .pending
            .iter()
            .filter(|(_, p)| matches!(&p.kind, PendingKind::Completion { uri: u, .. } if *u == uri))
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            if let Some(Pending {
                kind: PendingKind::Completion { reply, .. },
                ..
            }) = self.pending.remove(&id)
            {
                self.notify("$/cancelRequest", json!({"id": id}));
                reply(Err(RequestError::Cancelled));
            }
        }
        let params = json!({
            "textDocument": {"uri": uri},
            "position": {"line": server_pos.line, "character": server_pos.character},
            "context": context
        });
        let timeout = self.spec.request_timeout;
        self.request(
            "textDocument/completion",
            params,
            PendingKind::Completion { uri, reply },
            timeout,
        );
    }

    fn handle_incoming(&mut self, msg: Value) {
        let method = msg.get("method").and_then(Value::as_str).map(str::to_owned);
        let id = msg.get("id").cloned();
        match (method, id) {
            // 応答
            (None, Some(id)) => {
                let Some(id) = id.as_i64() else { return };
                let Some(p) = self.pending.remove(&id) else {
                    return;
                };
                match p.kind {
                    PendingKind::Completion { uri, reply } => {
                        reply(self.completion_result(&uri, &msg));
                    }
                    PendingKind::Diagnostic { uri, version } => {
                        self.pull_result(uri, version, &msg)
                    }
                    PendingKind::Initialize | PendingKind::Shutdown => {}
                }
            }
            // サーバーからの要求
            (Some(method), Some(id)) => {
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                let result = self.answer(&method, &params);
                let reply = match result {
                    Ok(v) => json!({"jsonrpc": "2.0", "id": id, "result": v}),
                    Err((code, message)) => json!({
                        "jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}
                    }),
                };
                self.send(reply);
            }
            // 通知
            (Some(method), None) => {
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                self.notification(&method, params);
            }
            (None, None) => {}
        }
    }

    /// サーバーからの要求に答える。ファイルの書き換え（`workspace/applyEdit`）は受けない。
    fn answer(&mut self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        match method {
            "workspace/configuration" => {
                let items = params.get("items").and_then(Value::as_array);
                let out: Vec<Value> = items
                    .map(|a| {
                        a.iter()
                            .map(|it| {
                                lookup(
                                    &self.spec.settings,
                                    it.get("section").and_then(Value::as_str),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(Value::Array(out))
            }
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create" => Ok(Value::Null),
            // 診断を取り直せ（rust-analyzer が索引の後に送る）
            "workspace/diagnostic/refresh" => {
                let uris: Vec<String> = self.docs.keys().cloned().collect();
                for u in uris {
                    self.schedule_pull(&u, Duration::ZERO);
                }
                Ok(Value::Null)
            }
            "workspace/workspaceFolders" => Ok(
                match (&self.spec.root, self.spec.root.as_deref().map(path_to_uri)) {
                    (Some(r), Some(u)) => json!([{
                        "uri": u,
                        "name": r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                    }]),
                    _ => Value::Null,
                },
            ),
            "window/showMessageRequest" => {
                self.message_event(params);
                Ok(Value::Null)
            }
            "workspace/applyEdit" => Ok(json!({
                "applied": false,
                "failureReason": "teraclaw does not apply edits requested by language servers"
            })),
            "window/showDocument" => Ok(json!({"success": false})),
            _ => Err((-32601, format!("method not supported: {method}"))),
        }
    }

    fn notification(&mut self, method: &str, params: Value) {
        match method {
            "textDocument/publishDiagnostics" => {
                let Ok(p) = serde_json::from_value::<lsp_types::PublishDiagnosticsParams>(params)
                else {
                    return;
                };
                let uri = p.uri.as_str().to_owned();
                // 開いている文書のものだけを出す
                let Some((_, doc)) = self.docs.get(&uri) else {
                    return;
                };
                let enc = self.encoding;
                let diagnostics: Vec<lsp_types::Diagnostic> = p
                    .diagnostics
                    .into_iter()
                    .take(2000)
                    .map(|mut d| {
                        d.range = convert_range(doc, d.range, enc);
                        d
                    })
                    .collect();
                self.pushed.insert(uri.clone(), diagnostics);
                self.emit_diagnostics(&uri, p.version);
            }
            "window/showMessage" => self.message_event(&params),
            _ => {} // logMessage・$/progress・telemetry 等は読み捨てる
        }
    }

    fn message_event(&self, params: &Value) {
        let kind = params.get("type").and_then(Value::as_u64).unwrap_or(4);
        if kind > 2 {
            return; // 情報・記録は出さない
        }
        let text: String = params
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .chars()
            .filter(|c| !c.is_control() || *c == ' ')
            .take(300)
            .collect();
        (self.sink)(Event::Message {
            id: self.id,
            kind: self.spec.kind,
            error: kind == 1,
            text,
        });
    }

    /// 押し出された診断と取りに行った診断を合わせて出す（同じ範囲・同じ文のものは 1 つに）。
    fn emit_diagnostics(&self, uri: &str, version: Option<i32>) {
        let Some(path) = uri_to_path(uri) else { return };
        let mut all: Vec<lsp_types::Diagnostic> = Vec::new();
        for d in self
            .pushed
            .get(uri)
            .into_iter()
            .chain(self.pulled.get(uri))
            .flatten()
        {
            if !all
                .iter()
                .any(|x| x.range == d.range && x.message == d.message)
            {
                all.push(d.clone());
            }
        }
        (self.sink)(Event::Diagnostics {
            id: self.id,
            path,
            version,
            diagnostics: all,
        });
    }

    fn schedule_pull(&mut self, uri: &str, delay: Duration) {
        if self.sync.pull {
            self.pull_due.insert(uri.to_owned(), Instant::now() + delay);
        }
    }

    /// 予定の時刻が来た文書の診断を取りに行く（同じ文書の前の要求は取り消す）。
    fn run_pulls(&mut self) {
        if self.pull_due.is_empty() {
            return;
        }
        let now = Instant::now();
        let due: Vec<String> = self
            .pull_due
            .iter()
            .filter(|(_, t)| **t <= now)
            .map(|(u, _)| u.clone())
            .collect();
        for uri in due {
            self.pull_due.remove(&uri);
            let Some((version, _)) = self.docs.get(&uri) else {
                continue;
            };
            let version = *version;
            let stale: Vec<i64> = self
                .pending
                .iter()
                .filter(
                    |(_, p)| matches!(&p.kind, PendingKind::Diagnostic { uri: u, .. } if *u == uri),
                )
                .map(|(id, _)| *id)
                .collect();
            for id in stale {
                self.pending.remove(&id);
                self.notify("$/cancelRequest", json!({"id": id}));
            }
            let timeout = self.spec.request_timeout.max(Duration::from_secs(30));
            self.request(
                "textDocument/diagnostic",
                json!({"textDocument": {"uri": uri}}),
                PendingKind::Diagnostic { uri, version },
                timeout,
            );
        }
    }

    fn pull_result(&mut self, uri: String, version: i32, msg: &Value) {
        if let Some(err) = msg.get("error") {
            // 取り消された・サーバーがまだ準備中: 頼まれたら少し後に取り直す
            let retrigger = err
                .get("data")
                .and_then(|d| d.get("retriggerRequest"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if retrigger {
                self.schedule_pull(&uri, Duration::from_millis(500));
            }
            return;
        }
        // 求めた後に文書が変わっていれば捨てる（変わったときに取り直しの予定が入っている）
        let Some((current, doc)) = self.docs.get(&uri) else {
            return;
        };
        if *current != version {
            return;
        }
        let result = msg.get("result").unwrap_or(&Value::Null);
        if result.get("kind").and_then(Value::as_str) != Some("full") {
            return; // "unchanged" は前のまま
        }
        let items: Vec<lsp_types::Diagnostic> = result
            .get("items")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let enc = self.encoding;
        let items = items
            .into_iter()
            .take(2000)
            .map(|mut d| {
                d.range = convert_range(doc, d.range, enc);
                d
            })
            .collect();
        self.pulled.insert(uri.clone(), items);
        self.emit_diagnostics(&uri, Some(version));
    }

    fn completion_result(
        &self,
        uri: &str,
        msg: &Value,
    ) -> Result<CompletionResponse, RequestError> {
        if let Some(err) = msg.get("error") {
            let m = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("error");
            return Err(RequestError::Server(m.to_owned()));
        }
        let result = msg.get("result").cloned().unwrap_or(Value::Null);
        if result.is_null() {
            return Ok(CompletionResponse::Array(Vec::new()));
        }
        let resp: CompletionResponse =
            serde_json::from_value(result).map_err(|e| RequestError::Invalid(e.to_string()))?;
        let (mut items, mut incomplete) = match resp {
            CompletionResponse::Array(a) => (a, false),
            CompletionResponse::List(l) => (l.items, l.is_incomplete),
        };
        if items.len() > MAX_COMPLETION_ITEMS {
            items.truncate(MAX_COMPLETION_ITEMS);
            incomplete = true;
        }
        if let Some((_, doc)) = self.docs.get(uri) {
            let enc = self.encoding;
            for it in &mut items {
                match &mut it.text_edit {
                    Some(CompletionTextEdit::Edit(e)) => e.range = convert_range(doc, e.range, enc),
                    Some(CompletionTextEdit::InsertAndReplace(e)) => {
                        e.insert = convert_range(doc, e.insert, enc);
                        e.replace = convert_range(doc, e.replace, enc);
                    }
                    None => {}
                }
                if let Some(edits) = &mut it.additional_text_edits {
                    for e in edits {
                        e.range = convert_range(doc, e.range, enc);
                    }
                }
            }
        }
        Ok(CompletionResponse::List(lsp_types::CompletionList {
            is_incomplete: incomplete,
            items,
        }))
    }

    /// 時間の上限を過ぎた要求を取り消す。
    fn expire(&mut self) {
        let now = Instant::now();
        let late: Vec<i64> = self
            .pending
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in late {
            if let Some(p) = self.pending.remove(&id) {
                if let PendingKind::Completion { reply, .. } = p.kind {
                    reply(Err(RequestError::Timeout));
                }
                self.notify("$/cancelRequest", json!({"id": id}));
            }
        }
    }

    fn fail_all(&mut self, err: RequestError) {
        for (_, p) in self.pending.drain() {
            if let PendingKind::Completion { reply, .. } = p.kind {
                reply(Err(err.clone()));
            }
        }
        for cmd in self.queued.drain(..) {
            if let Cmd::Completion { reply, .. } = cmd {
                reply(Err(err.clone()));
            }
        }
    }

    /// `shutdown` の要求 → 応答（2 秒まで）→ `exit` → 終わるのを待つ（1 秒まで）→ 残りを止める。
    fn graceful_shutdown(&mut self) {
        if self.proc.is_none() {
            return;
        }
        let id = self.request(
            "shutdown",
            Value::Null,
            PendingKind::Shutdown,
            SHUTDOWN_WAIT,
        );
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let epoch = self.epoch;
        while Instant::now() < deadline {
            match self.rx.recv_timeout(TICK) {
                Ok(Cmd::Incoming { epoch: g, msg }) if g == epoch => {
                    if msg.get("id").and_then(Value::as_i64) == Some(id)
                        && msg.get("method").is_none()
                    {
                        break;
                    }
                    if msg.get("method").is_some() && msg.get("id").is_some() {
                        self.handle_incoming(msg);
                    }
                }
                Ok(Cmd::ReaderClosed { epoch: g, .. }) if g == epoch => break,
                Ok(Cmd::Completion { reply, .. }) => reply(Err(RequestError::NotRunning)),
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.pending.remove(&id);
        self.notify("exit", Value::Null);
        let deadline = Instant::now() + EXIT_WAIT;
        while Instant::now() < deadline {
            if let Some(p) = &mut self.proc
                && let Ok(Some(_)) = p.child.try_wait()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.kill();
    }

    /// プロセスグループごと止めて片づける（既に終わっていれば、残った子だけ）。
    fn kill(&mut self) {
        if let Some(mut p) = self.proc.take() {
            #[cfg(unix)]
            {
                if let Some(pid) = rustix::process::Pid::from_raw(p.child.id() as i32) {
                    let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
                }
            }
            let _ = p.child.kill();
            let _ = p.child.wait();
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.kill();
    }
}

enum Abort {
    Shutdown(StopReason),
    Failed(String),
}

fn convert_range(doc: &DocText, r: Range, enc: Encoding) -> Range {
    Range::new(doc.to_chars(r.start, enc), doc.to_chars(r.end, enc))
}

fn push_tail(tail: &Mutex<VecDeque<String>>, line: &[u8]) {
    let mut t = tail.lock().unwrap_or_else(|e| e.into_inner());
    t.push_back(String::from_utf8_lossy(line).into_owned());
    while t.len() > STDERR_LINES {
        t.pop_front();
    }
}

fn writer_loop(stdin: ChildStdin, rx: Receiver<Value>) {
    let mut w = BufWriter::new(stdin);
    while let Ok(msg) = rx.recv() {
        if write_message(&mut w, &msg).is_err() {
            return;
        }
    }
    let _ = w.flush();
}

/// クライアントの能力（`initialize` の `capabilities`）。JSON で書く（`lsp-types` の構造体は機能の
/// 有無で項目が増えるので、構造体の式で作ると版・機能の組み合わせで壊れる）。
pub fn client_capabilities() -> Value {
    json!({
        "general": { "positionEncodings": ["utf-8", "utf-16"] },
        "textDocument": {
            "synchronization": {
                "dynamicRegistration": false, "didSave": true,
                "willSave": false, "willSaveWaitUntil": false
            },
            "completion": {
                "dynamicRegistration": false,
                "contextSupport": true,
                "completionItem": {
                    "snippetSupport": false,
                    "deprecatedSupport": true,
                    "labelDetailsSupport": true,
                    "insertReplaceSupport": true,
                    "documentationFormat": ["plaintext", "markdown"]
                },
                "completionItemKind": { "valueSet": (1..=25).collect::<Vec<u32>>() }
            },
            "publishDiagnostics": {
                "relatedInformation": false,
                "versionSupport": true,
                "codeDescriptionSupport": true,
                "tagSupport": { "valueSet": [1, 2] }
            },
            "diagnostic": { "dynamicRegistration": false, "relatedDocumentSupport": false }
        },
        "workspace": {
            "configuration": true,
            "workspaceFolders": true,
            "applyEdit": false,
            "didChangeConfiguration": { "dynamicRegistration": false },
            "diagnostics": { "refreshSupport": true }
        },
        "window": { "workDoneProgress": false }
    })
}
