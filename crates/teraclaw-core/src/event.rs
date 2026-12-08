//! gateway から届く（または自分が送った）出来事。状態の集計（`state`）の入力になる。

use serde::{Deserialize, Serialize};

use crate::model::{ApprovalDecision, ApprovalRequest, SessionId, TokenUsage};

/// 会話の出来事。gateway ごとのメッセージは、アダプターがこの形に変換する。
///
/// `RequestSent` と `ApprovalAnswered` は自分（teraclaw）が送ったことを表す出来事で、
/// [`crate::backend::ChatChannel`] の送信の関数が返す。状態の集計に一緒に流し込む。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackendEvent {
    /// 会話が始まった（再開を含む）。
    SessionStarted {
        session_id: SessionId,
        resumed: bool,
        message_count: Option<u64>,
        title: Option<String>,
    },
    /// 接続の確立の通知。
    Connected,
    /// 依頼を送った（自分の送信）。
    RequestSent { content: String },
    /// 応答の本文の流し込み（1回分）。
    Chunk { text: String },
    /// 思考の流し込み。
    Thinking { text: String },
    /// 道具の呼び出しの開始。
    ToolCallStarted {
        call_id: Option<String>,
        name: String,
        args: serde_json::Value,
    },
    /// 道具の呼び出しの結果。`success` は gateway が出さなければ `None`。
    ToolCallFinished {
        call_id: Option<String>,
        name: Option<String>,
        output: String,
        success: Option<bool>,
    },
    /// 承認の要求。
    ApprovalRequested(ApprovalRequest),
    /// 承認に応答した（自分の送信）。
    ApprovalAnswered {
        request_id: String,
        decision: ApprovalDecision,
    },
    /// 1ターンの完了。
    Completed {
        full_response: Option<String>,
        model: Option<String>,
        /// 使用量。gateway が出さなければ `None`（全部 0 の偽の値は入れない）。
        usage: Option<TokenUsage>,
    },
    /// エラー。
    Error {
        code: Option<String>,
        message: String,
    },
    /// 取り消された。
    Aborted,
    /// 状態には影響しない知らせ（履歴の切り詰め・モデルの代替・計画・cron の結果など）。
    Notice {
        notice: String,
        detail: serde_json::Value,
    },
    /// 解釈できなかったメッセージ（未知の種類・項目の欠け）。中身をそのまま保持する。
    Unknown {
        /// メッセージの種類の名前（読めれば）。
        frame_type: Option<String>,
        raw: serde_json::Value,
    },
}
