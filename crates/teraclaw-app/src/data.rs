//! データの取得（UI のスレッドの外）。
//!
//! コアの [`Backend`] は同期なので、専用の OS のスレッドを1本立てて呼び、結果（[`Snapshot`]）だけを
//! チャンネルで UI に渡す。中身が前回と同じなら送らない（UI は描き直さない）。
//!
//! 取り直しの間隔: 接続できているとき 窓が前面 5 秒・裏 30 秒、接続できないとき 前面 10 秒・裏 30 秒
//! （静かに繋ぎ直す）。窓が前面に戻ったときと、手動の更新（⌘R）ではすぐに取り直す。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use teraclaw_core::capability::{Capabilities, Feature};
use teraclaw_core::model::{BackendInfo, QuotaReport, Session, SessionId};
use teraclaw_core::{Backend, BackendError, LiveState, Timestamp};

/// 接続の状態（G ステータスバー・A オーバービューに出す）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conn {
    /// 最初の取得の前。
    Connecting,
    Connected,
    /// デモ（gateway に繋いでいない）。
    Demo,
    /// 繋がらない（理由）。
    Offline(String),
    /// 認証の失敗（トークンが無効）。
    AuthFailed,
    /// トークンが設定されていない。
    NoToken,
    /// 設定の誤り（接続先の形など）。
    ConfigError(String),
    CredentialError(String),
}

impl Conn {
    /// 短い表示。
    pub fn label(&self) -> &'static str {
        match self {
            Conn::Connecting => "Connecting…",
            Conn::Connected => "Connected",
            Conn::Demo => "Demo",
            Conn::Offline(_) => "Disconnected",
            Conn::AuthFailed => "Authentication Failed",
            Conn::NoToken => "Token Not Set",
            Conn::ConfigError(_) => "Configuration Error",
            Conn::CredentialError(_) => "Credential Store Unavailable",
        }
    }

    /// 詳しい説明（ツールチップ・A に出す。秘密は含まない）。
    pub fn detail(&self) -> Option<String> {
        match self {
            Conn::Offline(reason) | Conn::ConfigError(reason) | Conn::CredentialError(reason) => Some(reason.clone()),
            Conn::AuthFailed => Some("The gateway rejected the token. Pair again, or check TERACLAW_ZEROCLAW_TOKEN if set.".into()),
            Conn::NoToken => Some("Pair with the gateway to connect.".into()),
            _ => None,
        }
    }

    pub fn offer_pairing(&self) -> bool {
        matches!(
            self,
            Self::NoToken | Self::AuthFailed | Self::CredentialError(_)
        )
    }

    /// 一覧を取れている（デモを含む）か。
    pub fn is_ok(&self) -> bool {
        matches!(self, Conn::Connected | Conn::Demo)
    }
}

/// 取得の結果（UI に渡す）。
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub conn: Conn,
    pub info: Option<BackendInfo>,
    pub caps: Capabilities,
    /// 枠の残量（未対応なら `None`。取得の失敗は `Some(Err)`）。
    pub quota: Option<Result<QuotaReport, String>>,
    /// 最後に取れた会話の一覧（取れなくなっても前回の分を残す）。
    pub sessions: Arc<Vec<Session>>,
    /// 動作中の会話（問い合わせられない gateway では `None`）。
    pub running: Option<Arc<HashSet<SessionId>>>,
    /// 接続中の会話の状態（S2 ではデモだけが持つ。本物は S3 で会話の接続から作る）。
    pub live: Arc<HashMap<SessionId, LiveState>>,
    /// 最後に一覧が取れた時刻。
    pub fetched_at: Option<Timestamp>,
}

impl Snapshot {
    /// 取得の時刻を除いて同じか（同じなら UI に送らない＝描き直さない）。
    pub fn same_content(&self, other: &Snapshot) -> bool {
        self.conn == other.conn
            && self.info == other.info
            && self.caps == other.caps
            && self.quota == other.quota
            && self.sessions == other.sessions
            && self.running == other.running
            && self.live == other.live
    }
}

/// 取得のスレッドへの指示。
#[derive(Clone, Copy, Debug)]
pub enum Command {
    /// すぐ取り直す（⌘R）。
    Refresh,
    /// 窓が前面（`true`）か裏（`false`）か。前面に戻ったらすぐ取り直す。
    Foreground(bool),
}

/// 取得の元。
pub enum Source {
    Demo(crate::demo::DemoBackend),
    Gateway(Box<dyn Backend>),
    /// 取得できない（トークン未設定・設定の誤り）。状態だけを1回送る。
    Unavailable(Conn),
}

/// 取得のスレッドとの口。`commands` を落とすとスレッドは終わる。
pub struct Worker {
    pub commands: mpsc::Sender<Command>,
    pub snapshots: smol::channel::Receiver<Snapshot>,
}

/// 取り直しの間隔。
pub fn interval(conn_ok: bool, foreground: bool) -> Duration {
    match (conn_ok, foreground) {
        (true, true) => Duration::from_secs(5),
        (false, true) => Duration::from_secs(10),
        (_, false) => Duration::from_secs(30),
    }
}

/// gateway のエラーを接続の状態にする。
pub fn classify(err: &BackendError) -> Conn {
    match err {
        BackendError::Unauthorized => Conn::AuthFailed,
        BackendError::Config(m) => Conn::ConfigError(m.clone()),
        other => Conn::Offline(other.to_string()),
    }
}

struct Fetcher {
    backend: Box<dyn Backend>,
    demo: bool,
    caps: Capabilities,
    last: Snapshot,
}

impl Fetcher {
    fn fetch(&mut self) -> Snapshot {
        let mut next = self.last.clone();
        // 素性（版）は、繋がっていなかった後に取り直す
        if !next.conn.is_ok() || next.info.is_none() {
            match self.backend.info() {
                Ok(info) => next.info = Some(info),
                Err(e) => {
                    next.conn = classify(&e);
                    return next;
                }
            }
        }
        match self.backend.list_sessions() {
            Ok(list) => {
                if *next.sessions != list {
                    next.sessions = Arc::new(list);
                }
                next.fetched_at = Some(Timestamp::now());
            }
            Err(e) => {
                next.conn = classify(&e);
                next.info = None;
                return next;
            }
        }
        next.running = match self.backend.running_sessions() {
            Ok(ids) => {
                let set: HashSet<SessionId> = ids.into_iter().collect();
                match &next.running {
                    Some(prev) if **prev == set => next.running.clone(),
                    _ => Some(Arc::new(set)),
                }
            }
            Err(BackendError::Unsupported(_)) => None,
            Err(e) => {
                next.conn = classify(&e);
                return next;
            }
        };
        next.quota = if self.caps.has(Feature::QuotaRemaining) {
            Some(self.backend.quota().map_err(|e| e.to_string()))
        } else {
            None
        };
        next.conn = if self.demo {
            Conn::Demo
        } else {
            Conn::Connected
        };
        next
    }
}

/// 取得のスレッドを始める。
pub fn start(source: Source) -> Worker {
    let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
    let (snap_tx, snap_rx) = smol::channel::bounded::<Snapshot>(4);
    let empty = |conn: Conn, caps: Capabilities, live| Snapshot {
        conn,
        info: None,
        caps,
        quota: None,
        sessions: Arc::new(Vec::new()),
        running: None,
        live: Arc::new(live),
        fetched_at: None,
    };
    let (backend, demo, live): (Box<dyn Backend>, bool, HashMap<SessionId, LiveState>) =
        match source {
            Source::Demo(d) => {
                let live = d.live_states();
                (Box::new(d), true, live)
            }
            Source::Gateway(b) => (b, false, HashMap::new()),
            Source::Unavailable(conn) => {
                let snap = empty(conn, Capabilities::new(), HashMap::new());
                let _ = snap_tx.try_send(snap);
                return Worker {
                    commands: cmd_tx,
                    snapshots: snap_rx,
                };
            }
        };
    let caps = backend.capabilities();
    let mut fetcher = Fetcher {
        backend,
        demo,
        caps: caps.clone(),
        last: empty(Conn::Connecting, caps, live),
    };
    let spawned = std::thread::Builder::new()
        .name("teraclaw-fetch".into())
        .spawn(move || {
            let mut foreground = true;
            let mut force = true;
            loop {
                let snap = fetcher.fetch();
                if force || !snap.same_content(&fetcher.last) {
                    if snap_tx.send_blocking(snap.clone()).is_err() {
                        return; // UI が閉じた
                    }
                    fetcher.last = snap;
                }
                force = false;
                let fetched = Instant::now();
                loop {
                    let wait = interval(fetcher.last.conn.is_ok(), foreground)
                        .saturating_sub(fetched.elapsed());
                    if wait.is_zero() {
                        break;
                    }
                    match cmd_rx.recv_timeout(wait) {
                        Ok(Command::Refresh) => {
                            force = true;
                            break;
                        }
                        Ok(Command::Foreground(f)) => {
                            let back = f && !foreground;
                            foreground = f;
                            if back {
                                break;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("teraclaw: could not start the fetch thread: {e}");
    }
    Worker {
        commands: cmd_tx,
        snapshots: snap_rx,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::Duration;

    use teraclaw_core::BackendError;

    use super::{Command, Conn, Source, classify, interval, start};
    use crate::demo::DemoBackend;

    #[test]
    fn intervals_and_errors() {
        assert_eq!(interval(true, true), Duration::from_secs(5));
        assert_eq!(interval(false, true), Duration::from_secs(10));
        assert_eq!(interval(true, false), Duration::from_secs(30));
        assert_eq!(classify(&BackendError::Unauthorized), Conn::AuthFailed);
        assert!(matches!(
            classify(&BackendError::Connection("x".into())),
            Conn::Offline(_)
        ));
    }

    #[test]
    fn demo_worker_sends_once_until_refresh() {
        let w = start(Source::Demo(DemoBackend::new(true)));
        let first = smol::block_on(w.snapshots.recv()).unwrap();
        assert_eq!(first.conn, Conn::Demo);
        assert_eq!(first.sessions.len(), 3_050);
        assert!(first.quota.is_some());
        // 変わらなければ送らない
        assert!(w.snapshots.try_recv().is_err());
        w.commands.send(Command::Refresh).unwrap();
        let again = smol::block_on(w.snapshots.recv()).unwrap();
        assert!(again.same_content(&first));
        assert!(again.fetched_at >= first.fetched_at);
    }

    #[test]
    fn fetch_time_alone_is_not_a_change() {
        let w = start(Source::Demo(DemoBackend::new(false)));
        let a = smol::block_on(w.snapshots.recv()).unwrap();
        let mut b = a.clone();
        b.fetched_at = Some(teraclaw_core::Timestamp::from_unix_micros(0));
        assert!(a.same_content(&b));
        b.conn = Conn::Offline("x".into());
        assert!(!a.same_content(&b));
    }

    #[test]
    fn pairing_offer_covers_missing_rejected_and_unreadable_credentials() {
        assert!(Conn::NoToken.offer_pairing());
        assert!(Conn::AuthFailed.offer_pairing());
        assert!(Conn::CredentialError("Denied".into()).offer_pairing());
        assert!(!Conn::Connected.offer_pairing());
        assert!(!Conn::Demo.offer_pairing());
    }

    #[test]
    fn unavailable_sends_state_once() {
        let w = start(Source::Unavailable(Conn::NoToken));
        let s = smol::block_on(w.snapshots.recv()).unwrap();
        assert_eq!(s.conn, Conn::NoToken);
        assert!(s.sessions.is_empty());
    }
}
