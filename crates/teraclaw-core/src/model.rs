//! gateway に依存しないデータモデル（会話・発言・スキル・定期実行・設定・枠）。
//!
//! どの gateway のアダプターも、自分の形をこれらの型に変換して返す。gateway に無い項目は
//! `Option` の `None`（または空）で表す。

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// 会話の ID（gateway が採番した文字列をそのまま持つ）。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SessionId({})", self.0)
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 会話（一覧の1行の元になる情報）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    /// どのバックエンドの会話か（例 `"zeroclaw"`）。プロジェクトの対応のキーにも使う。
    pub backend: String,
    /// 表示名（gateway に名前が無ければ `None`）。
    pub title: Option<String>,
    /// gateway 側のエージェントの別名（ZeroClaw の `agent_alias`）。
    pub agent: Option<String>,
    pub created_at: Option<Timestamp>,
    /// 最後に動きがあった時刻（並べ替えに使う）。
    pub updated_at: Option<Timestamp>,
    /// 保存済みの発言の数（0 は接続しただけの空の会話）。
    pub message_count: u64,
    /// 使ったモデル（gateway が一覧に出さなければ `None`）。
    pub model: Option<String>,
    /// 使ったトークン（gateway が出さなければ `None`。ZeroClaw の claude_cli では常に `None`）。
    pub tokens: Option<TokenUsage>,
}

impl Session {
    /// 空の会話（発言 0 件）か。
    pub fn is_empty(&self) -> bool {
        self.message_count == 0
    }

    /// 表示用の名前（名前が無ければ ID）。
    pub fn display_title(&self) -> &str {
        self.title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(self.id.as_str())
    }
}

/// 発言の役割。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    System,
    Tool,
    /// gateway が返した未知の役割（そのまま保持する）。
    Other(String),
}

impl Role {
    /// gateway の文字列から変換する（未知は `Other`）。
    pub fn parse(s: &str) -> Self {
        match s {
            "user" => Self::User,
            "assistant" => Self::Assistant,
            "system" => Self::System,
            "tool" => Self::Tool,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// 会話の履歴の1発言。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
    pub created_at: Option<Timestamp>,
}

/// 会話の履歴を表示用に分けた1項目（[`crate::Backend::session_transcript`] が返す）。
///
/// gateway の履歴は役割と本文だけのこともあり（ZeroClaw）、道具の呼び出しが本文に埋め込まれて
/// いる。アダプターがそれを分けてこの形にする。分けられないものは `User`・`Assistant` の本文のまま。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryItem {
    /// 利用者の発言（gateway が足した前置きは除いたもの）。
    User {
        text: String,
        /// 送った時刻の表示（gateway の前置きから読めたときだけ。例 `2026-12-08 20:01`）。
        time_label: Option<String>,
    },
    /// 応答の本文。
    Assistant { text: String },
    /// 道具の呼び出し（履歴には ID が無いことがある）。
    ToolCall {
        call_id: Option<String>,
        name: String,
        args: serde_json::Value,
    },
    /// 道具の結果（`call_id` が無ければ、直前の呼び出しと順に対にする）。
    ToolResult {
        call_id: Option<String>,
        name: Option<String>,
        output: String,
        success: Option<bool>,
    },
    /// その他（システムの発言・未知の役割）。
    Other { role: String, text: String },
}

/// トークンと費用。gateway が出さない項目は `None`。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cached_input: Option<u64>,
    pub total: Option<u64>,
    pub cost_usd: Option<f64>,
}

impl TokenUsage {
    /// どの項目も無い（gateway が使用量を出していない）か。
    pub fn is_unknown(&self) -> bool {
        self.input.is_none()
            && self.output.is_none()
            && self.cached_input.is_none()
            && self.total.is_none()
            && self.cost_usd.is_none()
    }
}

/// 承認の要求。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub request_id: String,
    /// 承認を求めている道具の名前（例 `shell`）。
    pub tool: String,
    /// 実行される内容の要約（gateway が秘密を伏せた文字列。ZeroClaw は `arguments_summary`）。
    pub summary: String,
    /// 引数の全文（gateway が送れば）。値を切らない（秘密らしいキーの値は gateway が `[redacted]` にする）。
    /// ZeroClaw フォーク ikotera-v0.8.0 以降の `arguments`。古い gateway では `None`。
    #[serde(default)]
    pub arguments: Option<serde_json::Value>,
    /// 全文が gateway の上限（64 KB）を超えて切られたか（`arguments_truncated`）。
    #[serde(default)]
    pub arguments_truncated: bool,
    /// 未回答のまま自動で拒否されるまでの秒数（gateway が出せば）。
    pub timeout_secs: Option<u64>,
}

/// 承認への応答。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    /// 今回だけ承認する。
    Approve,
    /// 以後この道具を自動で承認する（持続の範囲は gateway 次第）。
    ApproveAlways,
    /// 拒否する。
    Deny,
}

/// スキル（一覧の1項目）。本文は含まない。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// 出自（例 `built-in`・`workspace`）。
    pub origin: Option<String>,
    pub editable: Option<bool>,
}

/// 定期実行の1件。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScheduledJob {
    pub id: String,
    pub name: Option<String>,
    /// 予定の表現（cron の式・「毎 N 秒」・「日時」などを文字にしたもの）。
    pub schedule: String,
    pub enabled: bool,
    pub agent: Option<String>,
    pub next_run: Option<Timestamp>,
    pub last_run: Option<Timestamp>,
    pub last_status: Option<String>,
}

/// 設定の1項目（読み取り専用）。秘密の項目は値を持たない。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConfigEntry {
    /// 設定のパス（例 `gateway.port`）。
    pub path: String,
    /// 値を文字にしたもの。秘密の項目・未設定は `None`。
    pub value: Option<String>,
    pub secret: bool,
    /// 値が設定されているか。
    pub populated: bool,
}

/// 枠（Claude Max など）の残量とトークンの集計。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QuotaReport {
    pub windows: Vec<QuotaWindow>,
    pub tokens: Option<TokenUsage>,
}

/// 枠の1区切り（例「5 時間」「週」）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub name: String,
    /// 使った割合（0.0〜1.0）。
    pub used_fraction: Option<f64>,
    pub resets_at: Option<Timestamp>,
}

/// 全文検索の1件。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub session_id: SessionId,
    pub snippet: String,
}

/// gateway の素性（版・エージェント・状態）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BackendInfo {
    /// バックエンドの種類（例 `"zeroclaw"`）。
    pub kind: String,
    /// 接続先（秘密を含まない形。例 `http://127.0.0.1:42617`）。
    pub endpoint: String,
    /// gateway の版（例 `0.9.0`）。
    pub version: Option<String>,
    /// 対応表で確かめた版か（未確認の版は画面・CLI で明示する）。
    pub version_tested: bool,
    /// 使えるエージェントの別名。
    pub agents: Vec<String>,
    /// gateway の健康状態（`ok` など）。
    pub health: Option<String>,
    pub uptime_seconds: Option<u64>,
}

/// 会話を開く（または再開する）ときの指定。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenChat {
    /// 既存の会話を再開するなら ID。`None` なら新しい会話。
    pub session_id: Option<SessionId>,
    /// エージェントの別名（`None` ならアダプターの既定）。
    pub agent: Option<String>,
    /// 作業フォルダ（プロジェクトのフォルダ）。
    pub cwd: Option<PathBuf>,
    /// 表示名。
    pub title: Option<String>,
}

/// 取り消しの結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AbortOutcome {
    /// 実行中の依頼を止めた。
    Aborted,
    /// 止める依頼が無かった。
    NothingRunning,
}
