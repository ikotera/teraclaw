//! gateway に依存しない共通の窓口（バックエンドの trait）。
//!
//! ## 非同期ランタイムに依存しない形
//! trait は同期（呼ぶと結果が返るまで待つ）にした。tokio などのランタイムをコアに持ち込まず、
//! GUI は自分のバックグラウンドのスレッド（または自分のランタイムの `spawn_blocking`）から呼ぶ。
//! 会話の出来事は [`ChatChannel::next_event`] で待ち時間を指定して1件ずつ受け取る。
//! UI のスレッドから直接呼ばないこと（ネットワークを待つため）。

use std::time::Duration;

use crate::capability::{Capabilities, Feature};
use crate::event::BackendEvent;
use crate::model::{
    AbortOutcome, ApprovalDecision, BackendInfo, ConfigEntry, HistoryItem, Message, OpenChat,
    QuotaReport, Role, ScheduledJob, SearchHit, Session, SessionId, Skill,
};

/// 窓口のエラー。秘密（トークン）を文言に含めない。
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("This gateway does not support “{}”", .0.label())]
    Unsupported(Feature),
    #[error("Authentication failed (the token is missing or invalid)")]
    Unauthorized,
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Cannot connect to the gateway: {0}")]
    Connection(String),
    #[error("The gateway returned an error (HTTP {status}): {message}")]
    Http { status: u16, message: String },
    #[error("Cannot parse the gateway response: {0}")]
    Protocol(String),
    #[error("The session connection was closed")]
    Closed,
    #[error("Missing or invalid configuration: {0}")]
    Config(String),
}

/// gateway の窓口。アダプター（`teraclaw-zeroclaw` など）が実装する。
///
/// 対応していない機能の関数は [`BackendError::Unsupported`] を返す（既定の実装）。
/// 画面は [`Backend::capabilities`] を見て、無い機能を最初から隠す。
pub trait Backend: Send + Sync {
    /// バックエンドの種類（例 `"zeroclaw"`）。[`Session::backend`] と同じ値。
    fn kind(&self) -> &str;

    /// 持っている機能。起動時に1回呼ぶ想定（ネットワークを使わない実装が望ましい）。
    fn capabilities(&self) -> Capabilities;

    /// gateway の素性（版・エージェント・健康状態）。
    fn info(&self) -> Result<BackendInfo, BackendError>;

    /// 会話の一覧（空の会話も含めて返す。除くかどうかは集計側で決める）。
    fn list_sessions(&self) -> Result<Vec<Session>, BackendError>;

    /// 動作中の会話の ID。
    fn running_sessions(&self) -> Result<Vec<SessionId>, BackendError> {
        Err(BackendError::Unsupported(Feature::RunningState))
    }

    /// 会話の履歴。
    fn session_history(&self, _id: &SessionId) -> Result<Vec<Message>, BackendError> {
        Err(BackendError::Unsupported(Feature::SessionHistory))
    }

    /// 会話の履歴を表示用の項目に分けたもの。既定の実装は [`Self::session_history`] の発言を
    /// そのまま並べる（道具の呼び出しを分けない）。本文に道具の呼び出しが埋め込まれる gateway の
    /// アダプターは上書きして分ける。
    fn session_transcript(&self, id: &SessionId) -> Result<Vec<HistoryItem>, BackendError> {
        Ok(self
            .session_history(id)?
            .into_iter()
            .map(|m| match m.role {
                Role::User => HistoryItem::User {
                    text: m.content,
                    time_label: None,
                },
                Role::Assistant => HistoryItem::Assistant { text: m.content },
                Role::System => HistoryItem::Other {
                    role: "system".into(),
                    text: m.content,
                },
                Role::Tool => HistoryItem::ToolResult {
                    call_id: None,
                    name: None,
                    output: m.content,
                    success: None,
                },
                Role::Other(role) => HistoryItem::Other {
                    role,
                    text: m.content,
                },
            })
            .collect())
    }

    /// 会話の表示名を変える。
    fn rename_session(&self, _id: &SessionId, _name: &str) -> Result<(), BackendError> {
        Err(BackendError::Unsupported(Feature::SessionList))
    }

    /// 1つの会話が動作中か（`None` は分からない）。既定の実装は動作中の一覧から探す。
    fn session_running(&self, id: &SessionId) -> Result<Option<bool>, BackendError> {
        match self.running_sessions() {
            Ok(ids) => Ok(Some(ids.contains(id))),
            Err(BackendError::Unsupported(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 実行中の依頼を取り消す。
    fn abort(&self, _id: &SessionId) -> Result<AbortOutcome, BackendError> {
        Err(BackendError::Unsupported(Feature::Abort))
    }

    /// スキルの一覧。
    fn list_skills(&self) -> Result<Vec<Skill>, BackendError> {
        Err(BackendError::Unsupported(Feature::Skills))
    }

    /// 定期実行の一覧。
    fn list_scheduled_jobs(&self) -> Result<Vec<ScheduledJob>, BackendError> {
        Err(BackendError::Unsupported(Feature::ScheduledJobs))
    }

    /// 設定の読み取り（`prefix` で絞る）。秘密の項目は値を返さない。
    fn read_config(&self, _prefix: Option<&str>) -> Result<Vec<ConfigEntry>, BackendError> {
        Err(BackendError::Unsupported(Feature::ConfigRead))
    }

    /// 枠の残量とトークン。
    fn quota(&self) -> Result<QuotaReport, BackendError> {
        Err(BackendError::Unsupported(Feature::QuotaRemaining))
    }

    /// 会話の全文検索。
    fn search(&self, _query: &str) -> Result<Vec<SearchHit>, BackendError> {
        Err(BackendError::Unsupported(Feature::FullTextSearch))
    }

    /// 会話を開く（新規または再開）。依頼の送信・承認・出来事の受け取りは返した窓口で行う。
    fn open_chat(&self, _request: &OpenChat) -> Result<Box<dyn ChatChannel>, BackendError> {
        Err(BackendError::Unsupported(Feature::SendRequest))
    }
}

/// 1つの会話への接続（依頼の送信・承認への応答・出来事の受け取り）。
pub trait ChatChannel: Send {
    /// 会話の ID（gateway が知らせる前は `None`）。
    fn session_id(&self) -> Option<&SessionId>;

    /// 依頼を送る。状態の集計に流し込むための出来事（[`BackendEvent::RequestSent`]）を返す。
    fn send_request(&mut self, content: &str) -> Result<BackendEvent, BackendError>;

    /// 承認の要求に応答する。[`BackendEvent::ApprovalAnswered`] を返す。
    fn respond_approval(
        &mut self,
        request_id: &str,
        decision: ApprovalDecision,
    ) -> Result<BackendEvent, BackendError>;

    /// 次の出来事を待つ。`timeout` までに来なければ `Ok(None)`（`None` は来るまで待つ）。
    /// 接続が閉じたら [`BackendError::Closed`]。
    fn next_event(
        &mut self,
        timeout: Option<Duration>,
    ) -> Result<Option<BackendEvent>, BackendError>;

    /// 接続を閉じる（gateway 側のターンは止まらない。止めるなら [`Backend::abort`]）。
    fn close(&mut self) -> Result<(), BackendError>;
}
