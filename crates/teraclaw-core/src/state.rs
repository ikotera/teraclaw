//! 会話の状態の集計（状態機械）。出来事の列から会話の状態を決める純粋な関数。
//!
//! 規則（docs/steps/S1-notes.md §3）:
//! - 依頼を送る・流し込みが届く → 動作中
//! - 承認の要求 → 承認待ち（応答するか、gateway が自動で拒否して道具の結果が届くまで）
//! - 完了 → 完了、取り消し → 止めた、エラー → エラー（次の依頼で動作中へ戻る）
//! - 会話の開始・未知の出来事・知らせ → 状態を変えない

use serde::{Deserialize, Serialize};

use crate::event::BackendEvent;
use crate::model::ApprovalRequest;

/// 会話の状態。
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// 動作中。
    Running,
    /// 承認待ち。
    AwaitingApproval,
    /// エラーで終わった。
    Error,
    /// 完了（最後のターンが終わった）。
    Completed,
    /// 止めた（取り消した）。
    Aborted,
    /// 待機（何も動いていない。完了・止めたかどうかは分からない）。
    #[default]
    Idle,
}

impl SessionState {
    /// すべての状態（表示の順）。
    pub const ALL: [SessionState; 6] = [
        SessionState::AwaitingApproval,
        SessionState::Running,
        SessionState::Error,
        SessionState::Completed,
        SessionState::Aborted,
        SessionState::Idle,
    ];

    /// 日本語の名前。
    pub fn label(self) -> &'static str {
        match self {
            SessionState::Running => "Running",
            SessionState::AwaitingApproval => "Needs Approval",
            SessionState::Error => "Error",
            SessionState::Completed => "Done",
            SessionState::Aborted => "Stopped",
            SessionState::Idle => "Idle",
        }
    }

    /// 色に頼らず形で区別する印（R-034）。
    pub fn symbol(self) -> &'static str {
        match self {
            SessionState::Running => "▶",
            SessionState::AwaitingApproval => "◆",
            SessionState::Error => "✖",
            SessionState::Completed => "✔",
            SessionState::Aborted => "■",
            SessionState::Idle => "○",
        }
    }

    /// 文字列（`running` 等。CLI の引数・JSON と同じ）から読む。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "running" => SessionState::Running,
            "awaiting_approval" => SessionState::AwaitingApproval,
            "error" => SessionState::Error,
            "completed" => SessionState::Completed,
            "aborted" => SessionState::Aborted,
            "idle" => SessionState::Idle,
            _ => return None,
        })
    }

    /// ターンが動いていない（終わった・止めた・待機）か。
    pub fn is_settled(self) -> bool {
        matches!(
            self,
            SessionState::Error
                | SessionState::Completed
                | SessionState::Aborted
                | SessionState::Idle
        )
    }
}

/// 最後のエラー。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastError {
    pub code: Option<String>,
    pub message: String,
}

/// 接続中の会話の状態（出来事の列を畳み込んだもの）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveState {
    pub state: SessionState,
    /// 未回答の承認の要求（到着順）。
    pub pending_approvals: Vec<ApprovalRequest>,
    /// 結果がまだ届いていない道具の呼び出し（`call_id`。無ければ道具の名前）。
    pub open_tool_calls: Vec<String>,
    pub last_error: Option<LastError>,
    /// 完了したターンの数。
    pub turns_completed: u32,
    /// このアプリが接続して出来事を受け取っている会話か。真なら、一覧の取得結果（動作中かどうか）
    /// より、この状態を優先して一覧に出す（[`effective_state`]）。
    #[serde(default)]
    pub attached: bool,
}

impl LiveState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 出来事を1つ当てた次の状態を返す（純粋な関数。`self` を消費する）。
    #[must_use]
    pub fn apply(mut self, event: &BackendEvent) -> Self {
        match event {
            BackendEvent::RequestSent { .. } => {
                self.state = SessionState::Running;
                self.pending_approvals.clear();
                self.open_tool_calls.clear();
                self.last_error = None;
            }
            BackendEvent::Chunk { .. } | BackendEvent::Thinking { .. } => {
                // 承認の要求の後に本文が来たら、要求は自動で拒否されたか片付いている
                self.pending_approvals.clear();
                self.state = SessionState::Running;
            }
            BackendEvent::ToolCallStarted { call_id, name, .. } => {
                // 承認の要求は tool_call より先に来る。tool_call が来たら承認待ちは終わった
                // （承認された・自動で拒否された のどちらでも。ZeroClaw は1つずつ承認を求める）
                self.pending_approvals.clear();
                self.open_tool_calls
                    .push(call_id.clone().unwrap_or_else(|| name.clone()));
                self.state = SessionState::Running;
            }
            BackendEvent::ToolCallFinished { call_id, name, .. } => {
                let key = call_id.clone().or_else(|| name.clone());
                if let Some(key) = key
                    && let Some(pos) = self.open_tool_calls.iter().position(|k| *k == key)
                {
                    self.open_tool_calls.remove(pos);
                }
                self.pending_approvals.clear();
                self.state = SessionState::Running;
            }
            BackendEvent::ApprovalRequested(req) => {
                if !self
                    .pending_approvals
                    .iter()
                    .any(|p| p.request_id == req.request_id)
                {
                    self.pending_approvals.push(req.clone());
                }
                self.state = SessionState::AwaitingApproval;
            }
            BackendEvent::ApprovalAnswered { request_id, .. } => {
                self.pending_approvals
                    .retain(|p| &p.request_id != request_id);
                if self.pending_approvals.is_empty() && self.state == SessionState::AwaitingApproval
                {
                    self.state = SessionState::Running;
                }
            }
            BackendEvent::Completed { .. } => {
                self.state = SessionState::Completed;
                self.pending_approvals.clear();
                self.open_tool_calls.clear();
                self.turns_completed = self.turns_completed.saturating_add(1);
            }
            BackendEvent::Aborted => {
                self.state = SessionState::Aborted;
                self.pending_approvals.clear();
                self.open_tool_calls.clear();
            }
            BackendEvent::Error { code, message } => {
                self.state = SessionState::Error;
                self.pending_approvals.clear();
                self.open_tool_calls.clear();
                self.last_error = Some(LastError {
                    code: code.clone(),
                    message: message.clone(),
                });
            }
            BackendEvent::SessionStarted { .. }
            | BackendEvent::Connected
            | BackendEvent::Notice { .. }
            | BackendEvent::Unknown { .. } => {}
        }
        self
    }

    /// 出来事の列を最初から畳み込む。
    pub fn from_events<'a>(events: impl IntoIterator<Item = &'a BackendEvent>) -> Self {
        events.into_iter().fold(Self::new(), Self::apply)
    }
}

/// 一覧に出す状態を決める。
///
/// - `live`: 接続中の会話の状態（無ければ `None`）
/// - `remote_running`: gateway に問い合わせた「動作中」（分からなければ `None`）
///
/// 接続中の状態を優先する。このアプリが接続している会話（`attached`）は、その状態をそのまま出す
/// （承認待ち・エラー・完了・止めたは、一覧の取得結果では分からないため）。接続していない記録だけの
/// 状態が終わっている（完了など）のに gateway が動作中と言うなら、別の端末が依頼を送ったとみなして
/// 動作中にする。
pub fn effective_state(live: Option<&LiveState>, remote_running: Option<bool>) -> SessionState {
    match (live, remote_running) {
        (Some(l), _) if l.attached => l.state,
        (Some(l), Some(true)) if l.state.is_settled() => SessionState::Running,
        (Some(l), _) => l.state,
        (None, Some(true)) => SessionState::Running,
        (None, _) => SessionState::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::{LiveState, SessionState, effective_state};
    use crate::event::BackendEvent;
    use crate::model::{ApprovalDecision, ApprovalRequest};

    fn approval(id: &str) -> BackendEvent {
        BackendEvent::ApprovalRequested(ApprovalRequest {
            request_id: id.into(),
            tool: "shell".into(),
            summary: "command: date".into(),
            arguments: None,
            arguments_truncated: false,
            timeout_secs: Some(120),
        })
    }

    fn sent() -> BackendEvent {
        BackendEvent::RequestSent {
            content: "x".into(),
        }
    }

    #[test]
    fn approve_flow() {
        let events = [
            sent(),
            approval("a"),
            BackendEvent::ApprovalAnswered {
                request_id: "a".into(),
                decision: ApprovalDecision::Approve,
            },
        ];
        let mut s = LiveState::new();
        let mut seen = Vec::new();
        for e in &events {
            s = s.apply(e);
            seen.push(s.state);
        }
        assert_eq!(
            seen,
            [
                SessionState::Running,
                SessionState::AwaitingApproval,
                SessionState::Running
            ]
        );
        assert!(s.pending_approvals.is_empty());
    }

    #[test]
    fn answering_unknown_request_keeps_waiting() {
        let s = LiveState::from_events(&[
            sent(),
            approval("a"),
            BackendEvent::ApprovalAnswered {
                request_id: "other".into(),
                decision: ApprovalDecision::Deny,
            },
        ]);
        assert_eq!(s.state, SessionState::AwaitingApproval);
        assert_eq!(s.pending_approvals.len(), 1);
    }

    #[test]
    fn error_then_new_request_runs_again() {
        let s = LiveState::from_events(&[
            sent(),
            BackendEvent::Error {
                code: Some("SESSION_QUEUE_FULL".into()),
                message: "full".into(),
            },
        ]);
        assert_eq!(s.state, SessionState::Error);
        assert!(s.last_error.is_some());
        let s = s.apply(&sent());
        assert_eq!(s.state, SessionState::Running);
        assert!(s.last_error.is_none());
    }

    #[test]
    fn unknown_events_do_not_change_state() {
        let s = LiveState::from_events(&[
            sent(),
            BackendEvent::Unknown {
                frame_type: Some("brand_new".into()),
                raw: serde_json::Value::Null,
            },
        ]);
        assert_eq!(s.state, SessionState::Running);
    }

    #[test]
    fn effective_state_rules() {
        let done = LiveState {
            state: SessionState::Completed,
            ..LiveState::default()
        };
        let waiting = LiveState {
            state: SessionState::AwaitingApproval,
            ..LiveState::default()
        };
        assert_eq!(effective_state(None, None), SessionState::Idle);
        assert_eq!(effective_state(None, Some(false)), SessionState::Idle);
        assert_eq!(effective_state(None, Some(true)), SessionState::Running);
        assert_eq!(
            effective_state(Some(&done), Some(false)),
            SessionState::Completed
        );
        assert_eq!(
            effective_state(Some(&done), Some(true)),
            SessionState::Running
        );
        assert_eq!(
            effective_state(Some(&waiting), Some(true)),
            SessionState::AwaitingApproval
        );
    }

    #[test]
    fn attached_state_wins_over_the_list() {
        let done = LiveState {
            state: SessionState::Completed,
            attached: true,
            ..LiveState::default()
        };
        assert_eq!(
            effective_state(Some(&done), Some(true)),
            SessionState::Completed
        );
        let waiting = LiveState {
            state: SessionState::AwaitingApproval,
            attached: true,
            ..LiveState::default()
        };
        assert_eq!(
            effective_state(Some(&waiting), Some(false)),
            SessionState::AwaitingApproval
        );
    }

    #[test]
    fn parse_round_trip() {
        for s in SessionState::ALL {
            let json = serde_json::to_string(&s).unwrap_or_default();
            let name = json.trim_matches('"');
            assert_eq!(SessionState::parse(name), Some(s));
        }
    }
}
