//! 会話のタブ1つ分の接続（UI のスレッドの外）。
//!
//! タブごとに OS のスレッドを1本立て、コアの [`ChatChannel`]（WebSocket）と [`Backend`]（REST）を
//! そのスレッドで呼ぶ。UI には出来事（[`ConnUpdate`]）だけをチャンネルで渡す。UI のスレッドでは
//! 通信しない。
//!
//! - 新しい会話は、最初の依頼を送るときに接続する（接続しただけで gateway が空の会話を作るため）。
//!   接続の後、gateway の名前を題名（最初の発言の先頭）に変える（`?name=` は新しい会話では保存
//!   されない。docs/steps/S3-notes.md）。
//! - 既存の会話は、まず履歴を読み（REST）、UI から [`ConnCommand::Connect`]（タブを表示した）が
//!   来たら接続する。
//! - 切れたら状態を知らせて繋ぎ直す（1・2・5・10・30 秒）。繋ぎ直したら履歴を取り直し、gateway が
//!   動作中と言えば「別の接続で実行中」とし、終わるまで 3 秒ごとに問い合わせる。
//! - 出来事を待つ間は 200 ms ごとに目を覚まし、UI からの指示を見る（WebSocket の読み取りと指示の
//!   待ち合わせを、unsafe・非同期ランタイムなしで1本のスレッドにまとめるため）。接続していない
//!   ときは指示が来るまで眠る。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use teraclaw_core::model::{ApprovalDecision, HistoryItem, OpenChat, SessionId};
use teraclaw_core::transcript::auto_title;
use teraclaw_core::{Backend, BackendError, BackendEvent, ChatChannel};

/// 出来事を待つ間に指示を見る間隔。
pub const POLL: Duration = Duration::from_millis(200);
/// 繋ぎ直す間隔（回数ごと。最後の値を繰り返す）。
const BACKOFF_SECS: [u64; 5] = [1, 2, 5, 10, 30];
/// 別の接続で実行中の会話が終わったかを問い合わせる間隔。
const ELSEWHERE_POLL: Duration = Duration::from_secs(3);
/// 接続していて実行中でないときの目覚ましの間隔。gateway は待機中に ping 以外を送らないので、
/// 指示（送信など）を待ちながら、この間隔でだけ接続を読む（待機中の CPU を減らす）。
pub const IDLE_POLL: Duration = Duration::from_secs(2);

/// UI → 接続のスレッド。
#[derive(Clone, Debug)]
pub enum ConnCommand {
    /// 接続する（タブを表示した）。既に接続していれば何もしない。
    Connect,
    /// 依頼を送る（未接続なら接続してから）。
    Send(String),
    /// 承認の要求に答える。
    Answer {
        request_id: String,
        decision: ApprovalDecision,
    },
    /// 実行中の依頼を取り消す（REST）。
    Abort,
    /// 履歴を取り直す。
    Reload,
}

/// 接続の状態（タブの帯・入力欄の上に出す）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnState {
    /// 未接続（新しい会話でまだ送っていない、または表示していない）。
    NotConnected,
    Connecting,
    Connected,
    /// 切れた。`retry_in` 秒後に繋ぎ直す。
    Reconnecting {
        reason: String,
        retry_in: u64,
    },
}

impl ConnState {
    pub fn label(&self) -> &'static str {
        match self {
            ConnState::NotConnected => "Not connected",
            ConnState::Connecting => "Connecting…",
            ConnState::Connected => "Connected",
            ConnState::Reconnecting { .. } => "Reconnecting…",
        }
    }
}

/// 接続のスレッド → UI。
#[derive(Clone, Debug)]
pub enum ConnUpdate {
    /// 履歴（取り直したときも）。`running` は gateway が動作中と言ったか（分からなければ `None`）。
    History {
        items: Vec<HistoryItem>,
        running: Option<bool>,
    },
    /// 履歴を読めなかった。
    HistoryFailed(String),
    State(ConnState),
    /// 新しい会話の ID が決まった（`title` は gateway に付けた名前）。
    SessionStarted {
        session_id: SessionId,
        title: Option<String>,
    },
    /// 名前の変更の結果（失敗したら理由）。
    Renamed(Result<String, String>),
    /// 会話の出来事（自分の送信を含む）。
    Event(BackendEvent),
    /// 依頼を送れなかった（入力を消さない）。
    SendFailed {
        text: String,
        error: String,
    },
    /// 承認・取り消しなどの操作に失敗した。
    ActionFailed(String),
    /// 別の接続で実行中だった会話が終わった（このあと履歴が来る）。
    ElsewhereFinished,
}

/// 接続の指定。
#[derive(Clone)]
pub struct ConnSpec {
    pub backend: Arc<dyn Backend>,
    /// 既存の会話の ID（新しい会話は `None`）。
    pub session_id: Option<SessionId>,
    pub agent: Option<String>,
    pub cwd: Option<PathBuf>,
    /// 新しい会話に付ける題名（`None` なら最初の発言から作る）。
    pub title: Option<String>,
}

/// 接続のスレッドとの口。落とすとスレッドは接続を閉じて終わる（gateway のターンは止まらない）。
pub struct ConnHandle {
    commands: mpsc::Sender<ConnCommand>,
    pub updates: smol::channel::Receiver<ConnUpdate>,
}

impl ConnHandle {
    /// 指示を送る（スレッドが終わっていれば `false`）。
    pub fn send(&self, cmd: ConnCommand) -> bool {
        self.commands.send(cmd).is_ok()
    }
}

/// 接続のスレッドを始める。
pub fn start(spec: ConnSpec) -> ConnHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel::<ConnCommand>();
    let (up_tx, up_rx) = smol::channel::unbounded::<ConnUpdate>();
    let name = format!(
        "teraclaw-chat-{}",
        spec.session_id
            .as_ref()
            .map(|s| s.as_str().chars().take(8).collect::<String>())
            .unwrap_or_else(|| "new".into())
    );
    let spawned = std::thread::Builder::new().name(name).spawn(move || {
        let mut w = Worker {
            spec,
            updates: up_tx,
            chan: None,
            retry: None,
            attempt: 0,
            elsewhere_poll: None,
            busy: false,
            fast_until: None,
            want_connected: false,
        };
        w.run(cmd_rx);
    });
    if let Err(e) = spawned {
        eprintln!("teraclaw: could not start a chat thread: {e}");
    }
    ConnHandle {
        commands: cmd_tx,
        updates: up_rx,
    }
}

struct Worker {
    spec: ConnSpec,
    updates: smol::channel::Sender<ConnUpdate>,
    chan: Option<Box<dyn ChatChannel>>,
    /// 繋ぎ直す時刻。
    retry: Option<Instant>,
    attempt: usize,
    /// 別の接続で実行中の会話を次に問い合わせる時刻。
    elsewhere_poll: Option<Instant>,
    /// 接続を保つべきか（表示した・送った後）。
    want_connected: bool,
    /// 実行中のターンがあるか（出来事から判断する）。無ければ接続を読む間隔を空ける。
    busy: bool,
    /// この時刻までは実行中と同じ間隔で読む（繋いだ直後）。
    fast_until: Option<Instant>,
}

/// 繋いだ直後に短い間隔で読む長さ。
const FAST_AFTER_CONNECT: Duration = Duration::from_secs(3);

/// 出来事から、実行中かどうかを決める（変わらなければ `None`）。
fn busy_after(ev: &BackendEvent) -> Option<bool> {
    match ev {
        BackendEvent::RequestSent { .. }
        | BackendEvent::Chunk { .. }
        | BackendEvent::Thinking { .. }
        | BackendEvent::ToolCallStarted { .. }
        | BackendEvent::ToolCallFinished { .. } => Some(true),
        // 承認を待つ間、gateway は何も送らない（答えを送ったら実行中に戻す）
        BackendEvent::ApprovalRequested(_) => Some(false),
        BackendEvent::Completed { .. } | BackendEvent::Error { .. } | BackendEvent::Aborted => {
            Some(false)
        }
        _ => None,
    }
}

/// 接続が切れたことを表すエラーか（繋ぎ直す）。
fn is_disconnect(e: &BackendError) -> bool {
    matches!(e, BackendError::Closed | BackendError::Connection(_))
}

impl Worker {
    /// UI へ送る。UI が閉じていれば `false`。
    fn emit(&self, u: ConnUpdate) -> bool {
        self.updates.send_blocking(u).is_ok()
    }

    fn run(&mut self, commands: mpsc::Receiver<ConnCommand>) {
        if self.spec.session_id.is_some() {
            self.load_history();
        } else {
            self.emit(ConnUpdate::State(ConnState::NotConnected));
        }
        loop {
            // 1. 指示を全部処理する
            loop {
                match commands.try_recv() {
                    Ok(cmd) => {
                        if !self.handle(cmd) {
                            return self.shutdown();
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return self.shutdown(),
                }
            }
            // 2. 出来事を待つ（接続していれば）。していなければ、指示か繋ぎ直しの時刻まで眠る
            if self.chan.is_some() {
                let busy = self.busy || self.fast_until.is_some_and(|t| Instant::now() < t);
                if !busy {
                    // 待機中: 指示を待つ（来ればすぐ起きる）。IDLE_POLL ごとに接続を読んで ping・切断を処理する
                    let wait = self
                        .elsewhere_poll
                        .map(|t| t.saturating_duration_since(Instant::now()).min(IDLE_POLL))
                        .unwrap_or(IDLE_POLL);
                    match commands.recv_timeout(wait) {
                        Ok(cmd) => {
                            if !self.handle(cmd) {
                                return self.shutdown();
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return self.shutdown(),
                    }
                }
                let wait = if busy { POLL } else { Duration::from_millis(1) };
                let result = self
                    .chan
                    .as_mut()
                    .map(|c| c.next_event(Some(wait)))
                    .unwrap_or(Ok(None));
                match result {
                    Ok(Some(ev)) => {
                        if let Some(b) = busy_after(&ev) {
                            self.busy = b;
                        }
                        if !self.emit(ConnUpdate::Event(ev)) {
                            return self.shutdown();
                        }
                    }
                    Ok(None) => {}
                    Err(e) => self.lost(&e),
                }
                self.poll_elsewhere();
            } else {
                let wait = [self.retry, self.elsewhere_poll]
                    .into_iter()
                    .flatten()
                    .min()
                    .map(|t| t.saturating_duration_since(Instant::now()));
                let got = match wait {
                    Some(d) => commands.recv_timeout(d),
                    None => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match got {
                    Ok(cmd) => {
                        if !self.handle(cmd) {
                            return self.shutdown();
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return self.shutdown(),
                }
                if self.retry.is_some_and(|t| t <= Instant::now()) {
                    self.retry = None;
                    if self.connect(None).is_ok() {
                        self.load_history();
                    }
                }
                self.poll_elsewhere();
            }
        }
    }

    fn shutdown(&mut self) {
        if let Some(mut c) = self.chan.take() {
            let _ = c.close();
        }
    }

    /// 指示を1つ処理する。続けるなら `true`。
    fn handle(&mut self, cmd: ConnCommand) -> bool {
        match cmd {
            ConnCommand::Connect => {
                self.want_connected = true;
                if self.chan.is_none() && self.spec.session_id.is_some() && self.retry.is_none() {
                    let _ = self.connect(None);
                }
                true
            }
            ConnCommand::Reload => {
                self.load_history();
                true
            }
            ConnCommand::Send(text) => {
                self.want_connected = true;
                if self.chan.is_none() {
                    let title = if self.spec.session_id.is_none() {
                        self.spec.title.clone().or_else(|| auto_title(&text))
                    } else {
                        None
                    };
                    if let Err(e) = self.connect(title) {
                        return self.emit(ConnUpdate::SendFailed {
                            text,
                            error: e.to_string(),
                        });
                    }
                }
                let result = match self.chan.as_mut() {
                    Some(c) => c.send_request(&text),
                    None => Err(BackendError::Closed),
                };
                match result {
                    Ok(ev) => {
                        self.busy = true;
                        self.emit(ConnUpdate::Event(ev))
                    }
                    Err(e) => {
                        let ok = self.emit(ConnUpdate::SendFailed {
                            text,
                            error: e.to_string(),
                        });
                        if is_disconnect(&e) {
                            self.lost(&e);
                        }
                        ok
                    }
                }
            }
            ConnCommand::Answer {
                request_id,
                decision,
            } => {
                let result = match self.chan.as_mut() {
                    Some(c) => c.respond_approval(&request_id, decision),
                    None => Err(BackendError::Closed),
                };
                match result {
                    Ok(ev) => {
                        self.busy = true;
                        self.emit(ConnUpdate::Event(ev))
                    }
                    Err(e) => self.emit(ConnUpdate::ActionFailed(format!(
                        "Could not send the approval: {e}"
                    ))),
                }
            }
            ConnCommand::Abort => {
                let Some(id) = self.spec.session_id.clone() else {
                    return true;
                };
                match self.spec.backend.abort(&id) {
                    Ok(teraclaw_core::model::AbortOutcome::Aborted) => {
                        // 接続していれば gateway が aborted を送る。していなければ自分で出す
                        if self.chan.is_none() {
                            self.elsewhere_poll = None;
                            return self.emit(ConnUpdate::Event(BackendEvent::Aborted));
                        }
                        true
                    }
                    Ok(teraclaw_core::model::AbortOutcome::NothingRunning) => {
                        self.emit(ConnUpdate::ActionFailed("Nothing is running".into()))
                    }
                    Err(e) => self.emit(ConnUpdate::ActionFailed(format!("Could not stop: {e}"))),
                }
            }
        }
    }

    /// 接続する。新しい会話なら ID を UI に知らせ、gateway の名前を `title` にする。
    fn connect(&mut self, title: Option<String>) -> Result<(), BackendError> {
        self.emit(ConnUpdate::State(ConnState::Connecting));
        let request = OpenChat {
            session_id: self.spec.session_id.clone(),
            agent: self.spec.agent.clone(),
            cwd: self.spec.cwd.clone(),
            title: title.clone(),
        };
        match self.spec.backend.open_chat(&request) {
            Ok(chan) => {
                let new = self.spec.session_id.is_none();
                if new {
                    let Some(id) = chan.session_id().cloned() else {
                        let mut chan = chan;
                        let _ = chan.close();
                        let e = BackendError::Protocol(
                            "The gateway did not report a session ID".into(),
                        );
                        self.emit(ConnUpdate::State(ConnState::NotConnected));
                        return Err(e);
                    };
                    self.spec.session_id = Some(id.clone());
                    self.emit(ConnUpdate::SessionStarted {
                        session_id: id.clone(),
                        title: title.clone(),
                    });
                    if let Some(t) = title {
                        let r = self
                            .spec
                            .backend
                            .rename_session(&id, &t)
                            .map(|()| t)
                            .map_err(|e| e.to_string());
                        self.emit(ConnUpdate::Renamed(r));
                    }
                }
                self.chan = Some(chan);
                self.attempt = 0;
                self.retry = None;
                // 繋いだ直後は、gateway が続けて送るもの（承認の要求など）をすぐ読む
                self.fast_until = Some(Instant::now() + FAST_AFTER_CONNECT);
                self.emit(ConnUpdate::State(ConnState::Connected));
                Ok(())
            }
            Err(e) => {
                if self.spec.session_id.is_some() && is_disconnect(&e) {
                    self.schedule_retry(&e);
                } else {
                    self.emit(ConnUpdate::State(ConnState::NotConnected));
                    self.emit(ConnUpdate::ActionFailed(format!("Could not connect: {e}")));
                }
                Err(e)
            }
        }
    }

    fn schedule_retry(&mut self, e: &BackendError) {
        let secs = BACKOFF_SECS
            .get(self.attempt)
            .or(BACKOFF_SECS.last())
            .copied()
            .unwrap_or(30);
        self.attempt = self.attempt.saturating_add(1);
        self.retry = Some(Instant::now() + Duration::from_secs(secs));
        self.emit(ConnUpdate::State(ConnState::Reconnecting {
            reason: e.to_string(),
            retry_in: secs,
        }));
    }

    /// 接続が切れた。
    fn lost(&mut self, e: &BackendError) {
        self.busy = false;
        if let Some(mut c) = self.chan.take() {
            let _ = c.close();
        }
        if self.want_connected {
            self.schedule_retry(e);
        } else {
            self.emit(ConnUpdate::State(ConnState::NotConnected));
        }
    }

    /// 履歴を読み、動作中かを問い合わせる。
    fn load_history(&mut self) {
        let Some(id) = self.spec.session_id.clone() else {
            return;
        };
        match self.spec.backend.session_transcript(&id) {
            Ok(items) => {
                let running = self.spec.backend.session_running(&id).ok().flatten();
                self.elsewhere_poll =
                    (running == Some(true)).then(|| Instant::now() + ELSEWHERE_POLL);
                self.emit(ConnUpdate::History { items, running });
            }
            Err(e) => {
                self.emit(ConnUpdate::HistoryFailed(e.to_string()));
            }
        }
    }

    /// 別の接続で実行中の会話が終わったかを問い合わせる。終わったら履歴を取り直す。
    fn poll_elsewhere(&mut self) {
        let Some(at) = self.elsewhere_poll else {
            return;
        };
        if at > Instant::now() {
            return;
        }
        let Some(id) = self.spec.session_id.clone() else {
            self.elsewhere_poll = None;
            return;
        };
        match self.spec.backend.session_running(&id) {
            Ok(Some(true)) => self.elsewhere_poll = Some(Instant::now() + ELSEWHERE_POLL),
            Ok(_) => {
                self.elsewhere_poll = None;
                self.emit(ConnUpdate::ElsewhereFinished);
                self.load_history();
            }
            Err(_) => self.elsewhere_poll = Some(Instant::now() + ELSEWHERE_POLL * 3),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use teraclaw_core::model::ApprovalDecision;
    use teraclaw_core::{Backend, BackendEvent};

    use super::{ConnCommand, ConnSpec, ConnState, ConnUpdate, start};
    use crate::demo::{DemoBackend, DemoOptions};

    fn recv(h: &super::ConnHandle, within: Duration) -> Option<ConnUpdate> {
        let deadline = Instant::now() + within;
        loop {
            if let Ok(u) = h.updates.try_recv() {
                return Some(u);
            }
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 条件に合う更新が来るまで読む（来なければ失敗）。
    fn wait_for(
        h: &super::ConnHandle,
        within: Duration,
        mut f: impl FnMut(&ConnUpdate) -> bool,
    ) -> Vec<ConnUpdate> {
        let deadline = Instant::now() + within;
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            if let Some(u) = recv(h, Duration::from_millis(50)) {
                let hit = f(&u);
                seen.push(u);
                if hit {
                    return seen;
                }
            }
        }
        panic!("待っていた更新が来なかった: {seen:#?}");
    }

    fn demo() -> Arc<dyn Backend> {
        Arc::new(DemoBackend::with_options(
            true,
            DemoOptions {
                stream_cps: 50_000.0,
                skip_approval: false,
                step_ms: 1,
                summary_only: false,
            },
        ))
    }

    #[test]
    fn new_chat_connects_on_first_send_names_itself_and_runs_the_script() {
        let h = start(ConnSpec {
            backend: demo(),
            session_id: None,
            agent: None,
            cwd: None,
            title: None,
        });
        // 送るまで接続しない
        wait_for(&h, Duration::from_secs(2), |u| {
            matches!(u, ConnUpdate::State(ConnState::NotConnected))
        });
        assert!(h.send(ConnCommand::Send("テストの依頼\n2 行目".into())));
        let seen = wait_for(&h, Duration::from_secs(5), |u| {
            matches!(u, ConnUpdate::Event(BackendEvent::ApprovalRequested(_)))
        });
        let started = seen.iter().find_map(|u| match u {
            ConnUpdate::SessionStarted { title, .. } => Some(title.clone()),
            _ => None,
        });
        assert_eq!(started, Some(Some("テストの依頼 2 行目".into())));
        assert!(seen.iter().any(|u| matches!(u, ConnUpdate::Renamed(Ok(_)))));
        assert!(seen.iter().any(|u| matches!(
            u,
            ConnUpdate::Event(BackendEvent::RequestSent { content }) if content == "テストの依頼\n2 行目"
        )));
        let request_id = seen
            .iter()
            .find_map(|u| match u {
                ConnUpdate::Event(BackendEvent::ApprovalRequested(r)) => Some(r.request_id.clone()),
                _ => None,
            })
            .unwrap();
        h.send(ConnCommand::Answer {
            request_id,
            decision: ApprovalDecision::Approve,
        });
        wait_for(&h, Duration::from_secs(10), |u| {
            matches!(u, ConnUpdate::Event(BackendEvent::Completed { .. }))
        });
    }

    #[test]
    fn abort_while_waiting_for_approval() {
        let h = start(ConnSpec {
            backend: demo(),
            session_id: None,
            agent: None,
            cwd: None,
            title: Some("abort".into()),
        });
        h.send(ConnCommand::Send("止める".into()));
        wait_for(&h, Duration::from_secs(5), |u| {
            matches!(u, ConnUpdate::Event(BackendEvent::ApprovalRequested(_)))
        });
        h.send(ConnCommand::Abort);
        wait_for(&h, Duration::from_secs(5), |u| {
            matches!(u, ConnUpdate::Event(BackendEvent::Aborted))
        });
    }

    #[test]
    fn existing_chat_loads_history_then_connects_when_shown() {
        let backend = demo();
        let id = backend
            .list_sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.title.as_deref() == Some(crate::demo::LONG_TITLE))
            .unwrap()
            .id;
        let h = start(ConnSpec {
            backend,
            session_id: Some(id),
            agent: None,
            cwd: None,
            title: None,
        });
        let seen = wait_for(&h, Duration::from_secs(5), |u| {
            matches!(u, ConnUpdate::History { .. })
        });
        match seen.last() {
            Some(ConnUpdate::History { items, .. }) => {
                assert!(items.len() >= 400, "{}", items.len())
            }
            other => panic!("{other:?}"),
        }
        h.send(ConnCommand::Connect);
        wait_for(&h, Duration::from_secs(5), |u| {
            matches!(u, ConnUpdate::State(ConnState::Connected))
        });
    }
}
