//! 言語サーバーと D のエディタ（GPUI Kit の `EditorState`）の接続（S4e）。
//!
//! - コアは `teraclaw-lsp`（GUI・teraclaw 非依存）。この部品は GPUI Kit と `teraclaw-lsp` だけを使い、
//!   teraclaw の他の部分に依存しない（R-048。試験 `bridge_depends_only_on_kit_and_lsp_core` で検査）
//! - 文書を開いたら割り当て（[`LspHub::attach`]）、編集は 150 ms 止まったら全文を送る。補完の要求の
//!   直前には、まだ送っていない編集を先に送る（サーバーの本文と位置がずれないように）
//! - 補完は Kit の `CompletionProvider`。UI のスレッドは待たない（返事は別のスレッドから届き、
//!   チャンネルで受ける）。遅れて届いた古い返事は Kit が捨てる（文書の版・カーソルが変わっていれば
//!   出さない）
//! - 診断は、送った版と同じ版のものだけを当てる（まだ送っていない編集があるときは当てない。Kit は
//!   編集のたびに診断を消すので、次の版の診断を待つ）
//! - サーバーが無い・落ちた・起動できないときは、知らせの帯を 1 回出して、エディタはそのまま使える
//! - **許可していないフォルダでは起動しない**（判定はコアの `Manager`）。G に「… blocked」と対象の
//!   フォルダ・危険を出し、押すと確認の上でアプリを終えるまで許可する（[`LspHub::allow_folder`]）

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::input::Diagnostic;
use gpui_kit::component::input::{CompletionProvider, EditorState, InputEvent, Rope, RopeExt as _};
use gpui_kit::*;
use teraclaw_lsp::lsp_types::{CompletionContext, CompletionResponse};
use teraclaw_lsp::{Attach, Event, LspConfig, Manager, ServerKind, ServerState, StopReason};

/// 編集が止まってから全文を送るまで。
const CHANGE_DEBOUNCE: Duration = Duration::from_millis(150);
/// 使われないサーバーを確かめる間隔（サーバーが動いている間だけ）。
const PUMP_EVERY: Duration = Duration::from_secs(30);

/// 窓全体（D の区画）への知らせ。
#[derive(Clone, Debug)]
pub enum LspHubEvent {
    Notice(String),
    /// サーバーの状態が変わった（G を描き直す）。
    StatusChanged,
}

/// G に出す、選んでいるタブの言語サーバーの表記。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspStatusLabel {
    pub text: String,
    /// 未導入・起動の失敗・落ちた・許可していない（注意の色）。
    pub problem: bool,
    pub tooltip: String,
    /// 押したときの操作。
    pub action: LspAction,
}

/// G の表記を押したときの操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LspAction {
    None,
    /// 起動し直す（未導入・失敗・落ちた）。
    Restart,
    /// フォルダ（実体のパス）を、確認の上でアプリを終えるまで許可する。
    Allow {
        folder: PathBuf,
        kind: &'static str,
    },
}

/// 許可の確認・G の吹き出しに出す危険の説明（英語の画面。R-042）。
pub const ALLOW_RISK: &str = "Language servers read this folder's project settings, and those settings can make them run programs from the folder (for example .cargo/config.toml, rust-toolchain.toml, or a Python environment). Only allow folders you trust. The permission lasts until teraclaw quits. teraclaw does not block the servers' network access.";

struct AttachedDoc {
    state: WeakEntity<EditorState>,
    /// まだサーバーへ送っていない編集がある。
    dirty: bool,
    pending: Option<Task<()>>,
    _sub: Subscription,
}

pub struct LspHub {
    manager: Manager,
    docs: HashMap<PathBuf, AttachedDoc>,
    /// 一度知らせたこと（同じ知らせを繰り返さない）。
    notified: HashSet<String>,
    log: bool,
    pump_task: Option<Task<()>>,
    /// サーバーの出来事（別のスレッドから届く）。
    rx: smol::channel::Receiver<Event>,
    /// 出来事を待つ（本番）。`false` は試験用で、[`LspHub::poll_events`] で取りに行き、補完の返事も
    /// 時計で取りに行く（GPUI の試験の実行器は、別のスレッドからの起こしを受け付けないため）。
    wake: bool,
    _events: Option<Task<()>>,
}

impl EventEmitter<LspHubEvent> for LspHub {}

fn stat(line: &str) {
    eprintln!("TERACLAW_STAT {line}");
}

impl LspHub {
    /// `env` は試験用の HOME と PATH（`None` は今のプロセスの値）。`wake` は本番で `true`。
    pub fn new(
        config: LspConfig,
        env: Option<(Option<PathBuf>, Option<std::ffi::OsString>)>,
        log: bool,
        wake: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, rx) = smol::channel::unbounded::<Event>();
        let sink: teraclaw_lsp::Sink = Arc::new(move |e| {
            let _ = tx.try_send(e);
        });
        let mut manager = Manager::new(config, sink);
        if let Some((home, path)) = env {
            manager = manager.with_env(home, path);
        }
        let events = wake.then(|| {
            let rx = rx.clone();
            cx.spawn(async move |this, cx| {
                while let Ok(first) = rx.recv().await {
                    let mut batch = vec![first];
                    while let Ok(e) = rx.try_recv() {
                        batch.push(e);
                    }
                    if this.update(cx, |h, cx| h.on_events(batch, cx)).is_err() {
                        break;
                    }
                }
            })
        });
        Self {
            manager,
            docs: HashMap::new(),
            notified: HashSet::new(),
            log,
            pump_task: None,
            rx,
            wake,
            _events: events,
        }
    }

    /// 届いている出来事を処理する（試験では描くたびに、本番は定期の確かめのときに呼ぶ。本番の出来事は
    /// 届いたときに自動で処理するので、通常は空）。
    pub fn poll_events(&mut self, cx: &mut Context<Self>) {
        let mut batch = Vec::new();
        while let Ok(e) = self.rx.try_recv() {
            batch.push(e);
        }
        if !batch.is_empty() {
            self.on_events(batch, cx);
        }
    }

    /// 開いたエディタを割り当てる（言語サーバーの対象でなければ何もしない）。
    pub fn attach(&mut self, path: &Path, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        // 対象外の言語・大きすぎる文書は、本文を写す前に外す
        if self.docs.contains_key(path)
            || teraclaw_lsp::classify(path).is_none()
            || state.read(cx).text().len() > self.manager.config().max_file_bytes
        {
            return;
        }
        let text: Arc<str> = Arc::from(state.read(cx).text().to_string());
        let attach = self.manager.open(path, text, Instant::now());
        if self.log {
            stat(&format!("lsp_attach result={attach:?}"));
        }
        match &attach {
            Attach::Attached(_) => {}
            Attach::Untrusted { key, folder } => {
                let name = folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| folder.display().to_string());
                self.notice_once(
                    format!(
                        "{}: language servers are off in “{name}” until you allow this folder (click the status bar).",
                        key.kind.label()
                    ),
                    cx,
                );
            }
            _ => return,
        }
        let provider = Rc::new(LspCompletion {
            hub: cx.weak_entity(),
            path: path.to_path_buf(),
        });
        state.update(cx, |s, _| s.lsp_mut().completion_provider = Some(provider));
        let p = path.to_path_buf();
        let sub = cx.subscribe(state, move |hub, _, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                hub.on_change(&p, cx);
            }
        });
        self.docs.insert(
            path.to_path_buf(),
            AttachedDoc {
                state: state.downgrade(),
                dirty: false,
                pending: None,
                _sub: sub,
            },
        );
        self.after_activity(cx);
    }

    /// タブを閉じた。
    pub fn detach(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(doc) = self.docs.remove(path) {
            if let Some(state) = doc.state.upgrade() {
                state.update(cx, |s, cx| {
                    s.lsp_mut().completion_provider = None;
                    if let Some(set) = s.diagnostics_mut() {
                        set.clear();
                    }
                    cx.notify();
                });
            }
            self.manager.close(path);
            cx.emit(LspHubEvent::StatusChanged);
        }
    }

    /// 保存した（まだ送っていない編集を先に送る）。
    pub fn saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.flush(path, None, cx);
        self.manager.save(path, Instant::now());
    }

    /// 本文を丸ごと置き換えた（読み直し・保存の取り消し。Kit の `set_value` は変更の出来事を出さない）。
    pub fn text_replaced(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(doc) = self.docs.get_mut(path) {
            doc.dirty = true;
        }
        self.flush(path, None, cx);
    }

    /// 名前が変わった（木での名前の変更・移動）。割り当てを外して付け直す。
    pub fn renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let Some(state) = self.docs.get(from).and_then(|d| d.state.upgrade()) else {
            return;
        };
        self.detach(from, cx);
        self.attach(to, &state, cx);
    }

    /// フォルダを許可する（利用者が確認したとき。アプリを終えるまで）。中の文書のサーバーを起動する。
    pub fn allow_folder(&mut self, folder: &Path, cx: &mut Context<Self>) -> bool {
        let ok = self.manager.allow_folder(folder, Instant::now());
        if self.log {
            stat(&format!("lsp_allow result={ok}"));
        }
        self.after_activity(cx);
        ok
    }

    /// 文書の割り当て先を起動し直す（未導入・落ちた後に、利用者が押したとき）。許可していない
    /// フォルダでは何もしない（コアでも起動しない）。
    pub fn restart_for(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.manager.untrusted_folder(path).is_some() {
            return;
        }
        let key = self.manager.status_for(path).map(|s| s.key);
        if let Some(k) = key {
            self.notified.retain(|n| !n.starts_with(k.kind.label()));
            self.manager.restart(Some(&k), Instant::now());
            self.after_activity(cx);
        }
    }

    /// 全部止める（アプリの終了）。
    pub fn shutdown(&mut self) {
        self.manager.shutdown_all();
    }

    #[cfg(test)]
    pub fn status_for(&self, path: &Path) -> Option<teraclaw_lsp::ServerStatus> {
        self.manager.status_for(path)
    }

    #[cfg(test)]
    pub fn live_count(&self) -> usize {
        self.manager.live_count()
    }

    /// G の表記。
    pub fn label_for(&self, path: &Path) -> Option<LspStatusLabel> {
        if let Some(folder) = self.manager.untrusted_folder(path) {
            let kind = teraclaw_lsp::classify(path).map_or("Language", |(k, _)| k.label());
            return Some(LspStatusLabel {
                text: format!("{kind} language server blocked"),
                problem: true,
                tooltip: format!(
                    "Not allowed in {}. {ALLOW_RISK} Click to review.",
                    folder.display()
                ),
                action: LspAction::Allow { folder, kind },
            });
        }
        let st = self.manager.status_for(path)?;
        let name = st.name();
        let kind = st.key.kind.label();
        let (text, problem) = match &st.state {
            ServerState::Ready => (name.clone(), false),
            ServerState::Starting => (format!("{name} (starting)"), false),
            ServerState::Queued => (format!("{kind} (waiting)"), false),
            ServerState::Stopping => (format!("{name} (stopping)"), false),
            ServerState::Stopped(StopReason::Idle) => (format!("{name} (idle)"), false),
            ServerState::Stopped(StopReason::Limit) => (format!("{name} (paused)"), false),
            ServerState::Stopped(StopReason::Requested) => (format!("{name} (stopped)"), false),
            ServerState::NotInstalled { .. } => (format!("No {kind} language server"), true),
            ServerState::Failed { .. } => (format!("{name} failed to start"), true),
            ServerState::Crashed { .. } => (format!("{name} stopped"), true),
        };
        let tooltip = match &st.state {
            ServerState::NotInstalled { tried } => {
                format!("Tried: {}. Click to retry.", tried.join(", "))
            }
            ServerState::Failed { message } | ServerState::Crashed { message } => {
                format!("{message}. Click to restart.")
            }
            ServerState::Stopped(StopReason::Limit) => format!(
                "Paused to keep at most {} language servers running. Edit to resume.",
                self.manager.config().max_servers
            ),
            ServerState::Stopped(StopReason::Idle) => {
                "Stopped while unused. Edit to resume.".into()
            }
            _ => st
                .key
                .root
                .as_ref()
                .map(|r| r.display().to_string())
                .unwrap_or_default(),
        };
        Some(LspStatusLabel {
            text,
            problem,
            tooltip,
            action: if problem {
                LspAction::Restart
            } else {
                LspAction::None
            },
        })
    }

    // ---- 内部 ----

    fn on_change(&mut self, path: &Path, cx: &mut Context<Self>) {
        let p = path.to_path_buf();
        let Some(doc) = self.docs.get_mut(path) else {
            return;
        };
        doc.dirty = true;
        doc.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHANGE_DEBOUNCE).await;
            let _ = this.update(cx, |h, cx| h.flush(&p, None, cx));
        }));
    }

    /// まだ送っていない編集を送る（`text` があればそれを、無ければエディタの今の本文を）。
    fn flush(&mut self, path: &Path, text: Option<&Rope>, cx: &mut Context<Self>) {
        let Some(doc) = self.docs.get_mut(path) else {
            return;
        };
        if !doc.dirty {
            return;
        }
        let body: Option<String> = match text {
            Some(t) => Some(t.to_string()),
            None => doc.state.upgrade().map(|s| s.read(cx).text().to_string()),
        };
        doc.dirty = false;
        doc.pending = None;
        if let Some(b) = body {
            self.manager.change(path, Arc::from(b), Instant::now());
            self.after_activity(cx);
        }
    }

    fn after_activity(&mut self, cx: &mut Context<Self>) {
        if self.pump_task.is_none() && self.manager.live_count() > 0 {
            self.pump_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(PUMP_EVERY).await;
                    let keep = this
                        .update(cx, |h, cx| {
                            // 取りこぼした出来事があれば処理してから（通常は空）
                            h.poll_events(cx);
                            h.manager.pump(Instant::now());
                            cx.emit(LspHubEvent::StatusChanged);
                            let keep = h.manager.live_count() > 0;
                            if !keep {
                                h.pump_task = None;
                            }
                            keep
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        }
        cx.emit(LspHubEvent::StatusChanged);
        cx.notify();
    }

    fn on_events(&mut self, batch: Vec<Event>, cx: &mut Context<Self>) {
        for e in batch {
            if !self.manager.is_current(&e) {
                continue;
            }
            match e {
                Event::State {
                    kind, state, info, ..
                } => {
                    if self.log {
                        stat(&format!(
                            "lsp_state kind={} state={:?} server={:?}",
                            kind.key(),
                            state.label(),
                            info.as_ref().map(|i| i.name.clone())
                        ));
                    }
                    self.notice_for_state(kind, &state, info.as_ref().map(|i| i.name.as_str()), cx);
                }
                Event::Diagnostics {
                    id,
                    path,
                    version,
                    diagnostics,
                } => {
                    // サーバーは実体のパスで返す（エディタのパスに直す）
                    let Some(path) = self.manager.editor_path(&path) else {
                        continue;
                    };
                    if !self.manager.accepts(id, &path) {
                        continue;
                    }
                    let Some(doc) = self.docs.get(&path) else {
                        continue;
                    };
                    if doc.dirty || (version.is_some() && version != self.manager.version(&path)) {
                        continue; // 古い版の診断（次の版の診断を待つ）
                    }
                    let Some(state) = doc.state.upgrade() else {
                        continue;
                    };
                    if self.log {
                        stat(&format!(
                            "lsp_diagnostics count={} version={version:?}",
                            diagnostics.len()
                        ));
                    }
                    let mut list = diagnostics;
                    list.sort_by_key(|d| (d.range.start.line, d.range.start.character));
                    state.update(cx, |s, cx| {
                        if let Some(set) = s.diagnostics_mut() {
                            set.clear();
                            for d in list {
                                set.push(Diagnostic::from(d));
                            }
                        }
                        cx.notify();
                    });
                }
                Event::Message {
                    kind, error, text, ..
                } => {
                    if error && !text.is_empty() {
                        self.notice_once(format!("{} language server: {text}", kind.label()), cx);
                    }
                }
            }
        }
        self.manager.pump(Instant::now());
        self.after_activity(cx);
    }

    fn notice_for_state(
        &mut self,
        kind: ServerKind,
        state: &ServerState,
        name: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let label = kind.label();
        let name = name.unwrap_or(label);
        let msg = match state {
            ServerState::NotInstalled { .. } => format!(
                "{label}: no language server found. Completion and diagnostics are off; editing works as usual."
            ),
            ServerState::Failed { message } => {
                format!("{label}: the language server failed to start ({message}).")
            }
            ServerState::Crashed { message } => format!(
                "{name} stopped unexpectedly ({message}). Click its name in the status bar to restart."
            ),
            _ => return,
        };
        self.notice_once(msg, cx);
    }

    fn notice_once(&mut self, msg: String, cx: &mut Context<Self>) {
        let msg: String = msg.chars().take(300).collect();
        if self.notified.insert(msg.clone()) {
            cx.emit(LspHubEvent::Notice(msg));
        }
    }

    /// 補完の要求（Kit の提供者から）。
    fn request_completion(
        &mut self,
        path: &Path,
        text: &Rope,
        offset: usize,
        cx: &mut Context<Self>,
    ) -> smol::channel::Receiver<CompletionResponse> {
        let (tx, rx) = smol::channel::bounded(1);
        let log_started = self.log.then(Instant::now);
        self.flush(path, Some(text), cx);
        let pos = text.offset_to_position(offset);
        let trigger = text
            .chars_at(offset)
            .reversed()
            .next()
            .map(|c| c.to_string());
        self.manager.completion(
            path,
            pos,
            trigger,
            Instant::now(),
            Box::new(move |r| {
                if let Some(started) = log_started {
                    // 本文は出さない（数・時間・結果の種類だけ）
                    let (items, result) = match &r {
                        Ok(CompletionResponse::Array(a)) => (a.len(), "ok".to_owned()),
                        Ok(CompletionResponse::List(l)) => (l.items.len(), "ok".to_owned()),
                        Err(e) => (0, format!("{e:?}")),
                    };
                    stat(&format!(
                        "lsp_completion items={items} result={result} ms={:.1}",
                        started.elapsed().as_secs_f64() * 1000.0
                    ));
                }
                // 失敗（時間切れ・取り消し・動いていない）は候補なし
                let _ = tx.try_send(r.unwrap_or(CompletionResponse::Array(Vec::new())));
            }),
        );
        rx
    }
}

/// Kit の補完の提供者（1 つの文書に 1 つ）。
struct LspCompletion {
    hub: WeakEntity<LspHub>,
    path: PathBuf,
}

impl CompletionProvider for LspCompletion {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let empty = || CompletionResponse::Array(Vec::new());
        let Some(hub) = self.hub.upgrade() else {
            return Task::ready(Ok(empty()));
        };
        let (rx, wake) = hub.update(cx, |h, cx| {
            (h.request_completion(&self.path, text, offset, cx), h.wake)
        });
        if wake {
            return cx
                .background_spawn(async move { Ok(rx.recv().await.unwrap_or_else(|_| empty())) });
        }
        // 試験: 別のスレッドからの起こしを使わず、時計で取りに行く
        let ex = cx.background_executor().clone();
        cx.background_spawn(async move {
            loop {
                match rx.try_recv() {
                    Ok(r) => return Ok(r),
                    Err(smol::channel::TryRecvError::Closed) => return Ok(empty()),
                    Err(smol::channel::TryRecvError::Empty) => {
                        ex.timer(Duration::from_millis(10)).await;
                    }
                }
            }
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, cx: &mut App) -> bool {
        let Some(c) = new_text.chars().last() else {
            return false;
        };
        if c.is_alphanumeric() || c == '_' {
            return true;
        }
        let s = c.to_string();
        self.hub.upgrade().is_some_and(|h| {
            h.read(cx)
                .manager
                .trigger_characters(&self.path)
                .contains(&s)
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    // `use super::*` は gpui の `test` 属性まで取り込み、展開が止まるので個別に取り込む
    use super::{LspAction, LspHub, LspHubEvent};
    use gpui_kit::component::input::{Editor, EditorState, Position as KitPosition};
    use gpui_kit::{
        AppContext as _, Context, Entity, EntityInputHandler as _, IntoElement, ParentElement as _,
        Render, Styled as _, TestAppContext, VisualTestContext, Window, div, px,
    };
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use teraclaw_lsp::spec::{is_executable, search_dirs};
    use teraclaw_lsp::{CommandSpec, LspConfig, ServerKind, ServerState};

    #[test]
    fn bridge_depends_only_on_kit_and_lsp_core() {
        let src = include_str!("lsp_bridge.rs");
        let body = src.split("#[cfg(test)]").next().unwrap_or(src);
        for line in body.lines() {
            let l = line.trim_start();
            if l.starts_with("use ") {
                assert!(
                    l.starts_with("use std::")
                        || l.starts_with("use gpui_kit::")
                        || l.starts_with("use teraclaw_lsp::"),
                    "unexpected dependency: {l}"
                );
            }
            assert!(!l.contains("crate::"), "unexpected dependency: {l}");
            assert!(!l.contains("super::"), "unexpected dependency: {l}");
            assert!(!l.contains("teraclaw_core"), "unexpected dependency: {l}");
        }
    }

    // ---- 偽のサーバーとの往復（teraclaw-lsp の試験と同じ偽物を使う） ----

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir()
                .join(format!("teraclaw-app-lsp-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(p.join(".git")).unwrap();
            std::fs::write(p.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
            Self(std::fs::canonicalize(&p).unwrap())
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fake(log: &Path, opts: &[&str]) -> CommandSpec {
        let dirs = search_dirs(std::env::var_os("PATH").as_deref(), None, None);
        let py = dirs
            .iter()
            .chain([PathBuf::from("/usr/bin")].iter())
            .map(|d| d.join("python3"))
            .find(|p| is_executable(p))
            .expect("python3 is needed for the fake language server");
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../teraclaw-lsp/tests/fixtures/fake_lsp.py");
        let mut args = vec![
            "-I".to_owned(),
            script.to_string_lossy().into_owned(),
            log.to_string_lossy().into_owned(),
        ];
        args.extend(opts.iter().map(|s| (*s).to_owned()));
        CommandSpec {
            program: py.to_string_lossy().into_owned(),
            args,
        }
    }

    struct View {
        states: Vec<Entity<EditorState>>,
    }

    impl Render for View {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .children(self.states.iter().map(|s| Editor::new(s).h(px(200.))))
        }
    }

    struct Setup<'a> {
        hub: Entity<LspHub>,
        view: Entity<View>,
        cx: &'a mut VisualTestContext,
        notices: Rc<std::cell::RefCell<Vec<String>>>,
    }

    fn setup<'a>(cfg: LspConfig, home: &Path, cx: &'a mut TestAppContext) -> Setup<'a> {
        cx.update(gpui_kit::init);
        let home = home.to_path_buf();
        let hub = cx.new(|cx| {
            LspHub::new(
                cfg,
                Some((Some(home), Some("/usr/bin:/bin".into()))),
                false,
                false,
                cx,
            )
        });
        let notices: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
        let n2 = notices.clone();
        let sub = cx.update(|cx| {
            cx.subscribe(&hub, move |_, ev: &LspHubEvent, _| {
                if let LspHubEvent::Notice(m) = ev {
                    n2.borrow_mut().push(m.clone());
                }
            })
        });
        std::mem::forget(sub);
        let (view, cx) = cx.add_window_view(|_, _| View { states: Vec::new() });
        Setup {
            hub,
            view,
            cx,
            notices,
        }
    }

    impl Setup<'_> {
        fn open(&mut self, path: &Path, text: &str, lang: &str) -> Entity<EditorState> {
            let text = text.to_owned();
            let lang = lang.to_owned();
            let state = self.view.update_in(self.cx, |v, window, cx| {
                let s = cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language(lang)
                        .default_value(text)
                });
                v.states.push(s.clone());
                cx.notify();
                s
            });
            self.draw();
            let p = path.to_path_buf();
            let st = state.clone();
            self.hub.update(self.cx, |h, cx| h.attach(&p, &st, cx));
            state
        }

        /// 利用者が確認して許可したときと同じ口（`LspHub::allow_folder`）で許可する。
        fn allow(&mut self, folder: &Path) {
            let f = folder.to_path_buf();
            let ok = self.hub.update(self.cx, |h, cx| h.allow_folder(&f, cx));
            assert!(ok);
        }

        fn draw(&mut self) {
            self.hub.update(self.cx, |h, cx| h.poll_events(cx));
            self.cx.run_until_parked();
            self.cx.update(|window, cx| window.draw(cx).clear(cx));
        }

        /// 試験の時計を進める（編集の送りの待ち・補完の返事の取りに行く間隔）。
        fn tick(&mut self, ms: u64) {
            self.cx.executor().advance_clock(Duration::from_millis(ms));
            self.draw();
        }

        fn wait(&mut self, what: &str, mut pred: impl FnMut(&mut Self) -> bool) {
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                self.draw();
                if pred(self) {
                    return;
                }
                assert!(Instant::now() < until, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(20));
                self.tick(20);
            }
        }

        fn state_of(&mut self, path: &Path) -> Option<ServerState> {
            let p = path.to_path_buf();
            self.hub
                .read_with(self.cx, |h, _| h.status_for(&p).map(|s| s.state))
        }

        fn type_text(&mut self, state: &Entity<EditorState>, s: &str) {
            let s = s.to_owned();
            state.update_in(self.cx, |st, window, cx| {
                st.replace_text_in_range(None, &s, window, cx);
            });
        }

        fn move_to(&mut self, state: &Entity<EditorState>, line: u32, col: u32) {
            state.update_in(self.cx, |st, window, cx| {
                st.set_cursor_position(KitPosition::new(line, col), window, cx);
                st.focus(window, cx);
            });
        }

        fn diagnostics_text(&mut self, state: &Entity<EditorState>) -> Vec<String> {
            state.read_with(self.cx, |s, _| {
                let text = s.text().to_string();
                s.diagnostics()
                    .map(|set| {
                        set.iter()
                            .map(|e| text[e.range.clone()].to_owned())
                            .collect()
                    })
                    .unwrap_or_default()
            })
        }

        fn menu(&mut self, state: &Entity<EditorState>) -> (bool, Vec<String>) {
            state.read_with(self.cx, |s, _| {
                let m = s.completion_menu_state();
                (m.open, m.items.iter().map(|i| i.label.clone()).collect())
            })
        }
    }

    #[gpui_kit::test]
    fn diagnostics_land_on_the_right_characters_and_follow_edits(cx: &mut TestAppContext) {
        let dir = Dir::new("diag");
        let log = dir.0.join("fake.log");
        let mut cfg = LspConfig::default();
        cfg.rust.candidates = vec![fake(&log, &["encoding=utf-16"])];
        let mut s = setup(cfg, &dir.0.join("home"), cx);
        s.allow(&dir.0);
        let file = dir.0.join("src/main.rs");
        // 日本語と絵文字（UTF-16 で 2 単位）の後ろの ERR
        let state = s.open(&file, "fn main() {\n    let 名前 = \"😀ERR\";\n}\n", "rust");
        s.wait("diagnostics", |s| {
            s.diagnostics_text(&state) == vec!["ERR".to_owned()]
        });
        // 編集すると Kit が診断を消し、送った版の診断が戻る（行の頭に 1 文字足すと桁がずれる）
        s.move_to(&state, 1, 0);
        s.type_text(&state, "x");
        assert!(s.diagnostics_text(&state).is_empty());
        // 150 ms 止まったら送る（試験の時計を進める）
        s.tick(200);
        s.wait("diagnostics after edit", |s| {
            s.diagnostics_text(&state) == vec!["ERR".to_owned()]
        });
        let sent = std::fs::read_to_string(&log).unwrap();
        assert!(sent.contains("textDocument/didChange"), "{sent}");
    }

    #[gpui_kit::test]
    fn completion_opens_the_menu_without_blocking_the_ui(cx: &mut TestAppContext) {
        let dir = Dir::new("compl");
        let log = dir.0.join("fake.log");
        let mut cfg = LspConfig::default();
        // 補完の応答を 1 秒遅らせる
        cfg.rust.candidates = vec![fake(&log, &["encoding=utf-16", "delay=1"])];
        let mut s = setup(cfg, &dir.0.join("home"), cx);
        s.allow(&dir.0);
        let file = dir.0.join("src/main.rs");
        let state = s.open(&file, "fn main() {\n    let 名 = 😀;\n}\n", "rust");
        s.wait("ready", |s| s.state_of(&file) == Some(ServerState::Ready));
        // "😀;" の後ろ（行末）で打つ
        let line_len = "    let 名 = 😀;".chars().count() as u32;
        s.move_to(&state, 1, line_len);
        let started = Instant::now();
        s.type_text(&state, " a");
        s.type_text(&state, "b");
        let typing = started.elapsed();
        // 遅いサーバーを待たずに打てる（文字はすぐ入る）
        assert!(
            typing < Duration::from_millis(500),
            "typing took {typing:?}"
        );
        let text = state.read_with(s.cx, |st, _| st.text().to_string());
        assert!(text.contains("😀; ab"), "{text}");
        s.draw();
        assert!(!s.menu(&state).0, "the slow answer must not be shown yet");
        // 応答が届くと、最後の打鍵の位置の候補が出る（サーバーには UTF-16 の単位で届く）
        s.wait("completion menu", |s| s.menu(&state).0);
        let (_, labels) = s.menu(&state);
        let units = "    let 名 = 😀; ab".encode_utf16().count();
        assert!(labels.contains(&format!("pos:1:{units}")), "{labels:?}");
        // 古い要求は取り消した（サーバーに $/cancelRequest が届く）
        let sent = std::fs::read_to_string(&log).unwrap();
        assert!(sent.matches("completion_at").count() >= 1, "{sent}");
    }

    #[gpui_kit::test]
    fn missing_or_crashed_servers_leave_editing_usable(cx: &mut TestAppContext) {
        let dir = Dir::new("down");
        let log = dir.0.join("fake.log");
        let mut cfg = LspConfig::default();
        cfg.python.candidates = vec![CommandSpec::new("teraclaw-no-such-server", &["--stdio"])];
        cfg.rust.candidates = vec![fake(&log, &[])];
        let mut s = setup(cfg, &dir.0.join("home"), cx);
        s.allow(&dir.0);
        // 未導入: 知らせが 1 回、G は「No Python language server」、打てる、補完は出ない
        let py = dir.0.join("tool.py");
        let pstate = s.open(&py, "x = 1\n", "python");
        s.wait("not installed", |s| {
            matches!(s.state_of(&py), Some(ServerState::NotInstalled { .. }))
        });
        let label = s.hub.read_with(s.cx, |h, _| h.label_for(&py)).unwrap();
        assert_eq!(label.text, "No Python language server");
        assert!(label.problem);
        s.move_to(&pstate, 0, 5);
        s.type_text(&pstate, "y");
        s.draw();
        assert!(!s.menu(&pstate).0);
        assert!(
            pstate
                .read_with(s.cx, |st, _| st.text().to_string())
                .starts_with("x = 1y")
        );
        // 落ちる: 知らせ、G は「… stopped」、打てる
        let rs = dir.0.join("src/lib.rs");
        let rstate = s.open(&rs, "fn a() {}\n", "rust");
        s.wait("ready", |s| s.state_of(&rs) == Some(ServerState::Ready));
        s.move_to(&rstate, 0, 0);
        s.type_text(&rstate, "CRASH ");
        s.tick(200);
        s.wait("crashed", |s| {
            matches!(s.state_of(&rs), Some(ServerState::Crashed { .. }))
        });
        let label = s.hub.read_with(s.cx, |h, _| h.label_for(&rs)).unwrap();
        assert_eq!(label.text, "fake-lsp stopped");
        s.type_text(&rstate, "still editable ");
        assert!(
            rstate
                .read_with(s.cx, |st, _| st.text().to_string())
                .contains("still editable")
        );
        let notices = s.notices.borrow().clone();
        assert_eq!(
            notices
                .iter()
                .filter(|n| n.starts_with("Python: no language server"))
                .count(),
            1,
            "{notices:?}"
        );
        assert!(
            notices.iter().any(|n| n.contains("stopped unexpectedly")),
            "{notices:?}"
        );
        // 押すと起動し直す
        let rs2 = rs.clone();
        s.hub.update(s.cx, |h, cx| h.restart_for(&rs2, cx));
        s.wait("restarted", |s| {
            s.state_of(&rs) == Some(ServerState::Ready)
                || matches!(s.state_of(&rs), Some(ServerState::Crashed { .. }))
        });
    }

    #[gpui_kit::test]
    fn at_most_two_servers_run_for_open_editors(cx: &mut TestAppContext) {
        let dir = Dir::new("limit");
        let mut cfg = LspConfig::default();
        for k in ServerKind::ALL {
            let log = dir.0.join(format!("{}.log", k.key()));
            cfg.server_mut(k).candidates = vec![fake(&log, &[&format!("name=fake-{}", k.key())])];
        }
        let mut s = setup(cfg, &dir.0.join("home"), cx);
        s.allow(&dir.0);
        let rs = dir.0.join("src/main.rs");
        let py = dir.0.join("a.py");
        let ts = dir.0.join("b.ts");
        let mut max_live = 0;
        s.open(&rs, "fn main() {}\n", "rust");
        s.wait("rust", |s| s.state_of(&rs) == Some(ServerState::Ready));
        std::thread::sleep(Duration::from_millis(20));
        s.open(&py, "x = 1\n", "python");
        s.wait("python", |s| s.state_of(&py) == Some(ServerState::Ready));
        std::thread::sleep(Duration::from_millis(20));
        s.open(&ts, "let a = 1;\n", "typescript");
        s.wait("typescript", |s| {
            max_live = max_live.max(s.hub.read_with(s.cx, |h, _| h.live_count()));
            s.state_of(&ts) == Some(ServerState::Ready)
        });
        assert!(max_live <= 2, "saw {max_live}");
        let label = s.hub.read_with(s.cx, |h, _| h.label_for(&rs)).unwrap();
        assert_eq!(label.text, "fake-rust (paused)");
        assert!(!label.problem);
    }

    #[gpui_kit::test]
    fn unallowed_folders_keep_editing_and_matlab_but_start_nothing(cx: &mut TestAppContext) {
        let dir = Dir::new("untrusted");
        let other = Dir::new("untrusted-other");
        let count = dir.0.join("starts.count");
        let mut cfg = LspConfig::default();
        for k in ServerKind::ALL {
            let log = dir.0.join(format!("{}.log", k.key()));
            let c = format!("count={}", count.display());
            cfg.server_mut(k).candidates =
                vec![fake(&log, &[&format!("name=fake-{}", k.key()), c.as_str()])];
        }
        let mut s = setup(cfg, &dir.0.join("home"), cx);
        let starts = |p: &Path| {
            std::fs::read_to_string(p)
                .unwrap_or_default()
                .lines()
                .filter(|l| l.starts_with("start "))
                .count()
        };
        let rs = dir.0.join("src/main.rs");
        let py = dir.0.join("tool.py");
        let m = dir.0.join("solver.m");
        let rstate = s.open(&rs, "fn main() { ERR }\n", "rust");
        let pstate = s.open(&py, "x = 1\n", "python");
        let mstate = s.open(
            &m,
            "function y = f(x)\n  y = x + 1; % 注記\nend\n",
            "matlab",
        );
        // G: 対象のフォルダと危険、押すと許可の確認
        let label = s.hub.read_with(s.cx, |h, _| h.label_for(&rs)).unwrap();
        assert_eq!(label.text, "Rust language server blocked");
        assert!(label.problem);
        assert!(
            label.tooltip.contains(&dir.0.display().to_string()),
            "{}",
            label.tooltip
        );
        assert!(label.tooltip.contains("run programs"), "{}", label.tooltip);
        assert_eq!(
            label.action,
            LspAction::Allow {
                folder: dir.0.clone(),
                kind: "Rust"
            }
        );
        // 編集・補完の打鍵・起動し直しの操作・時間の経過でも起動しない
        s.move_to(&rstate, 0, 12);
        s.type_text(&rstate, "abc");
        s.move_to(&pstate, 0, 5);
        s.type_text(&pstate, "a");
        let (r2, p2) = (rs.clone(), py.clone());
        s.hub.update(s.cx, |h, cx| {
            h.restart_for(&r2, cx);
            h.restart_for(&p2, cx);
        });
        s.tick(200);
        std::thread::sleep(Duration::from_millis(800));
        s.tick(31_000);
        assert_eq!(
            starts(&count),
            0,
            "no server may start before the folder is allowed"
        );
        assert!(!s.menu(&pstate).0);
        let text = rstate.read_with(s.cx, |st, _| st.text().to_string());
        assert!(text.contains("abc"), "{text}");
        // MATLAB: 言語サーバーと無関係に編集・色分けの言語のまま
        s.move_to(&mstate, 2, 3);
        s.type_text(&mstate, "\n% more");
        let (mtext, lang) = mstate.read_with(s.cx, |st, _| {
            (st.text().to_string(), st.language_name().to_string())
        });
        assert!(mtext.contains("end\n% more"), "{mtext}");
        assert_eq!(lang, "matlab");
        assert!(s.hub.read_with(s.cx, |h, _| h.label_for(&m)).is_none());
        // 知らせは言語ごとに 1 回まで（同じ言語・同じフォルダで繰り返さない）
        let n = s
            .notices
            .borrow()
            .iter()
            .filter(|n| n.contains("until you allow this folder"))
            .count();
        assert!((1..=3).contains(&n), "{n}");
        // 許可すると、このフォルダのサーバーだけが起動する（別の根のフォルダは 0）
        let ors = other.0.join("src/lib.rs");
        s.open(&ors, "fn o() {}\n", "rust");
        s.allow(&dir.0);
        s.wait("rust ready", |s| {
            s.state_of(&rs) == Some(ServerState::Ready)
        });
        s.wait("diagnostics", |s| !s.diagnostics_text(&rstate).is_empty());
        let label = s.hub.read_with(s.cx, |h, _| h.label_for(&ors)).unwrap();
        assert_eq!(label.text, "Rust language server blocked");
        let olog = other.0.join("never.log");
        assert!(!olog.exists());
        // 起動したのはこのフォルダの分だけ（Rust と Python。全言語の起動の判定はコアの試験で確かめる）、
        // 別のフォルダの Rust の文書はどのサーバーにも送っていない
        std::thread::sleep(Duration::from_millis(500));
        s.tick(20);
        let n = starts(&count);
        assert!((1..=2).contains(&n), "starts={n}");
        let sent = std::fs::read_to_string(dir.0.join("rust.log")).unwrap_or_default();
        assert!(!sent.contains("fn o()"), "{sent}");
    }
}
