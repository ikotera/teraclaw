//! ZeroClaw gateway の REST の応答と WebSocket のフレームの型、コアの型への変換。
//! ネットワークを使わない純粋な関数だけを置く（S0 の記録で単体テストする）。
//!
//! 方針: gateway の応答は信用しない。項目の欠けは `None`・既定値で受け、1件が壊れていても
//! 他の件は読む。WebSocket の未知の種類・必須の項目が欠けたフレームは
//! [`BackendEvent::Unknown`] として中身を保持する。

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use teraclaw_core::model::{
    AbortOutcome, ApprovalDecision, ApprovalRequest, ConfigEntry, Message, Role, ScheduledJob,
    Session, SessionId, Skill, TokenUsage,
};
use teraclaw_core::{BackendError, BackendEvent, Timestamp};

/// バックエンドの種類の名前（[`Session::backend`]）。
pub const BACKEND_KIND: &str = "zeroclaw";

/// 対応表（記録・単体テストで確かめた gateway の版）。docs/s0/zeroclaw/notes.md。
pub const TESTED_VERSIONS: &[&str] = &["0.9.0"];

/// 確かめた版か。
pub fn is_tested_version(version: &str) -> bool {
    TESTED_VERSIONS.contains(&version.trim())
}

// ───────────── REST: 状態コードと本文の解釈 ─────────────

/// エラーの本文 `{"error": "..."}`。
#[derive(Deserialize)]
struct ErrorBody {
    error: Option<String>,
}

/// エラーの文言に載せる本文の上限（長い本文・道具の出力をそのまま出さない）。
const ERROR_SNIPPET_CHARS: usize = 200;

fn error_message(body: &str) -> String {
    let msg = serde_json::from_str::<ErrorBody>(body)
        .ok()
        .and_then(|b| b.error)
        .unwrap_or_else(|| body.trim().to_owned());
    let mut out: String = msg.chars().take(ERROR_SNIPPET_CHARS).collect();
    if msg.chars().count() > ERROR_SNIPPET_CHARS {
        out.push('…');
    }
    out
}

/// 状態コードと本文から JSON を取り出す。401 → 認証、404 → 見つからない、その他の 4xx/5xx → HTTP。
pub fn interpret_response(status: u16, body: &str) -> Result<Value, BackendError> {
    match status {
        200..=299 => serde_json::from_str(body)
            .map_err(|e| BackendError::Protocol(format!("Response is not JSON: {e}"))),
        401 | 403 => Err(BackendError::Unauthorized),
        404 => Err(BackendError::NotFound(error_message(body))),
        _ => Err(BackendError::Http {
            status,
            message: error_message(body),
        }),
    }
}

fn opt_ts(s: Option<&str>) -> Option<Timestamp> {
    s.and_then(Timestamp::parse_rfc3339)
}

/// `{"<key>": [...]}` の配列を1件ずつ読む。読めない件は飛ばし、その数を返す。
fn parse_items<T: DeserializeOwned>(
    value: &Value,
    key: &str,
) -> Result<(Vec<T>, usize), BackendError> {
    let items = match value.get(key) {
        Some(Value::Array(items)) => items,
        Some(Value::Null) | None => return Ok((Vec::new(), 0)),
        Some(_) => {
            return Err(BackendError::Protocol(format!("`{key}` is not an array")));
        }
    };
    let mut out = Vec::with_capacity(items.len());
    let mut skipped = 0;
    for item in items {
        match T::deserialize(item) {
            Ok(v) => out.push(v),
            Err(_) => skipped += 1,
        }
    }
    Ok((out, skipped))
}

// ───────────── REST: 会話 ─────────────

/// `GET /api/sessions` の1件。
#[derive(Debug, Deserialize)]
pub struct WireSession {
    pub session_id: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub last_activity: Option<String>,
    #[serde(default)]
    pub message_count: Option<u64>,
    #[serde(default)]
    pub agent_alias: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl WireSession {
    pub fn into_session(self) -> Session {
        Session {
            id: SessionId::new(self.session_id),
            backend: BACKEND_KIND.to_owned(),
            title: self.name.filter(|n| !n.trim().is_empty()),
            agent: self.agent_alias,
            created_at: opt_ts(self.created_at.as_deref()),
            updated_at: opt_ts(self.last_activity.as_deref())
                .or_else(|| opt_ts(self.created_at.as_deref())),
            message_count: self.message_count.unwrap_or(0),
            // claude_cli は使用量を出さない（notes §5）。一覧にはモデルもトークンも無い
            model: None,
            tokens: None,
        }
    }
}

/// 一覧の結果（読めずに飛ばした件数つき）。
#[derive(Debug)]
pub struct Parsed<T> {
    pub items: Vec<T>,
    pub skipped: usize,
}

/// `GET /api/sessions` → 会話の一覧。
pub fn parse_sessions(value: &Value) -> Result<Parsed<Session>, BackendError> {
    let (items, skipped) = parse_items::<WireSession>(value, "sessions")?;
    Ok(Parsed {
        items: items
            .into_iter()
            .filter(|s| !s.session_id.is_empty())
            .map(WireSession::into_session)
            .collect(),
        skipped,
    })
}

#[derive(Deserialize)]
struct WireRunning {
    session_id: String,
}

/// `GET /api/sessions/running` → 動作中の会話の ID。
pub fn parse_running(value: &Value) -> Result<Vec<SessionId>, BackendError> {
    let (items, _) = parse_items::<WireRunning>(value, "sessions")?;
    Ok(items
        .into_iter()
        .map(|r| SessionId::new(r.session_id))
        .collect())
}

#[derive(Deserialize)]
struct WireMessage {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

/// `GET /api/sessions/{id}/messages` → 履歴。道具の呼び出しは含まれない（gateway の制限）。
pub fn parse_messages(value: &Value) -> Result<Parsed<Message>, BackendError> {
    let (items, skipped) = parse_items::<WireMessage>(value, "messages")?;
    Ok(Parsed {
        items: items
            .into_iter()
            .map(|m| Message {
                role: Role::parse(m.role.as_deref().unwrap_or("")),
                content: m.content.unwrap_or_default(),
                created_at: opt_ts(m.created_at.as_deref()),
            })
            .collect(),
        skipped,
    })
}

/// `GET /api/sessions/{id}/state` の `state`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteState {
    Idle,
    Running,
    /// 未知の値（将来 `awaiting_approval` などが足される想定）。
    Other,
}

/// `GET /api/sessions/{id}/state` → 動作中か。
pub fn parse_session_state(value: &Value) -> RemoteState {
    match value.get("state").and_then(Value::as_str) {
        Some("idle") => RemoteState::Idle,
        Some("running") => RemoteState::Running,
        _ => RemoteState::Other,
    }
}

/// `POST /api/sessions/{id}/abort` → 結果。
pub fn parse_abort(value: &Value) -> Result<AbortOutcome, BackendError> {
    match value.get("status").and_then(Value::as_str) {
        Some("aborted") => Ok(AbortOutcome::Aborted),
        Some("no_active_response") => Ok(AbortOutcome::NothingRunning),
        other => Err(BackendError::Protocol(format!(
            "Unknown abort response: {other:?}"
        ))),
    }
}

// ───────────── REST: 素性・スキル・定期実行・設定 ─────────────

/// `GET /api/status` の必要な分。
#[derive(Debug, Default, Deserialize)]
pub struct WireStatus {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub uptime_seconds: Option<u64>,
    #[serde(default)]
    pub model_provider: Option<String>,
    #[serde(default)]
    pub paired: Option<bool>,
}

pub fn parse_status(value: &Value) -> WireStatus {
    WireStatus::deserialize(value).unwrap_or_default()
}

/// `GET /health` の `status`（`ok` など）。
pub fn parse_health(value: &Value) -> Option<String> {
    value
        .get("status")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[derive(Deserialize)]
struct WireAgent {
    alias: String,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

/// `GET /api/agents/available` → 有効なエージェントの別名。
pub fn parse_agents(value: &Value) -> Result<Vec<String>, BackendError> {
    let (items, _) = parse_items::<WireAgent>(value, "agents")?;
    Ok(items
        .into_iter()
        .filter(|a| a.enabled)
        .map(|a| a.alias)
        .collect())
}

#[derive(Deserialize)]
struct WireSkill {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    origin: Option<Value>,
    #[serde(default)]
    editable: Option<bool>,
}

/// `GET /api/agents/{alias}/skills` → スキルの一覧。`origin` は文字列以外（プラグイン等の
/// オブジェクト）も来うるので、文字にして持つ。
pub fn parse_skills(value: &Value) -> Result<Parsed<Skill>, BackendError> {
    let (items, skipped) = parse_items::<WireSkill>(value, "skills")?;
    Ok(Parsed {
        items: items
            .into_iter()
            .map(|s| Skill {
                name: s.name,
                description: s.description.unwrap_or_default(),
                origin: s.origin.map(|o| match o {
                    Value::String(s) => s,
                    other => other.to_string(),
                }),
                editable: s.editable,
            })
            .collect(),
        skipped,
    })
}

#[derive(Deserialize)]
struct WireCronJob {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    expression: Option<String>,
    #[serde(default)]
    schedule: Option<Value>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    agent_alias: Option<String>,
    #[serde(default)]
    next_run: Option<String>,
    #[serde(default)]
    last_run: Option<String>,
    #[serde(default)]
    last_status: Option<String>,
}

/// 予定（`schedule: {kind: cron|at|every, ...}`）を文字にする。形はソース
/// （`zeroclaw-runtime/src/cron/types.rs` の `Schedule`）から。実物は未記録。
fn describe_schedule(expression: Option<&str>, schedule: Option<&Value>) -> String {
    let kind = schedule.and_then(|s| s.get("kind")).and_then(Value::as_str);
    match (kind, schedule) {
        (Some("cron"), Some(s)) => {
            let expr = s.get("expr").and_then(Value::as_str).unwrap_or("");
            match s.get("tz").and_then(Value::as_str) {
                Some(tz) => format!("cron {expr} ({tz})"),
                None => format!("cron {expr}"),
            }
        }
        (Some("at"), Some(s)) => {
            format!("at {}", s.get("at").and_then(Value::as_str).unwrap_or("?"))
        }
        (Some("every"), Some(s)) => match s.get("every_ms").and_then(Value::as_u64) {
            Some(ms) => format!("every {}s", ms / 1000),
            None => "every ?".into(),
        },
        _ => expression.unwrap_or("").to_owned(),
    }
}

/// `GET /api/cron` → 定期実行の一覧。
pub fn parse_cron_jobs(value: &Value) -> Result<Parsed<ScheduledJob>, BackendError> {
    let (items, skipped) = parse_items::<WireCronJob>(value, "jobs")?;
    Ok(Parsed {
        items: items
            .into_iter()
            .map(|j| ScheduledJob {
                schedule: describe_schedule(j.expression.as_deref(), j.schedule.as_ref()),
                id: j.id,
                name: j.name,
                enabled: j.enabled,
                agent: j.agent_alias.filter(|a| !a.is_empty()),
                next_run: opt_ts(j.next_run.as_deref()),
                last_run: opt_ts(j.last_run.as_deref()),
                last_status: j.last_status,
            })
            .collect(),
        skipped,
    })
}

#[derive(Deserialize)]
struct WireConfigEntry {
    path: String,
    #[serde(default)]
    value: Option<Value>,
    #[serde(default)]
    populated: bool,
    #[serde(default)]
    is_secret: bool,
}

/// `GET /api/config/list` → 設定の項目。秘密の項目は値を捨てる（gateway も返さないが念のため）。
/// 形はソース（`zeroclaw-gateway/src/api_config.rs` の `ListEntry`）から。実物は未記録。
pub fn parse_config_list(value: &Value) -> Result<Parsed<ConfigEntry>, BackendError> {
    let (items, skipped) = parse_items::<WireConfigEntry>(value, "entries")?;
    Ok(Parsed {
        items: items
            .into_iter()
            .map(|e| ConfigEntry {
                value: if e.is_secret {
                    None
                } else {
                    e.value.map(|v| match v {
                        Value::String(s) => s,
                        other => other.to_string(),
                    })
                },
                path: e.path,
                secret: e.is_secret,
                populated: e.populated,
            })
            .collect(),
        skipped,
    })
}

// ───────────── WebSocket: gateway → クライアント ─────────────

#[derive(Deserialize)]
struct FSessionStart {
    session_id: String,
    #[serde(default)]
    resumed: bool,
    #[serde(default)]
    message_count: Option<u64>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct FContent {
    content: String,
}

#[derive(Deserialize)]
struct FToolCall {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize)]
struct FToolResult {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    output: Value,
    #[serde(default)]
    success: Option<bool>,
}

#[derive(Deserialize)]
struct FApproval {
    request_id: String,
    tool: String,
    #[serde(default)]
    arguments_summary: Option<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
struct FDone {
    #[serde(default)]
    full_response: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    tokens_used: Option<u64>,
    #[serde(default)]
    cost_usd: Option<f64>,
}

#[derive(Deserialize)]
struct FError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

/// 状態に影響しない知らせとして扱う種類（形はソースから。claude_cli では実物が来なかった）。
const NOTICE_TYPES: &[&str] = &[
    "history_trimmed",
    "safeguard_fallback",
    "plan",
    "cron_result",
    "agent_start",
    "agent_end",
];

fn unknown(frame_type: Option<&str>, raw: Value) -> BackendEvent {
    BackendEvent::Unknown {
        frame_type: frame_type.map(str::to_owned),
        raw,
    }
}

/// `T` として読めたら `f` で変換し、読めなければ未知として保持する。
fn decode_as<T: DeserializeOwned>(
    ty: &str,
    raw: Value,
    f: impl FnOnce(T) -> BackendEvent,
) -> BackendEvent {
    match T::deserialize(&raw) {
        Ok(v) => f(v),
        Err(_) => unknown(Some(ty), raw),
    }
}

/// gateway のテキストフレーム（JSON）→ 出来事。読めないものは [`BackendEvent::Unknown`]。
pub fn decode_frame(text: &str) -> BackendEvent {
    let raw: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return unknown(None, Value::String(text.to_owned())),
    };
    decode_value(raw)
}

/// JSON の値 → 出来事。
pub fn decode_value(raw: Value) -> BackendEvent {
    let Some(ty) = raw.get("type").and_then(Value::as_str).map(str::to_owned) else {
        return unknown(None, raw);
    };
    match ty.as_str() {
        "session_start" => decode_as::<FSessionStart>(&ty, raw, |f| BackendEvent::SessionStarted {
            session_id: SessionId::new(f.session_id),
            resumed: f.resumed,
            message_count: f.message_count,
            title: f.name,
        }),
        "connected" => BackendEvent::Connected,
        "chunk" => decode_as::<FContent>(&ty, raw, |f| BackendEvent::Chunk { text: f.content }),
        "thinking" => {
            decode_as::<FContent>(&ty, raw, |f| BackendEvent::Thinking { text: f.content })
        }
        "tool_call" => decode_as::<FToolCall>(&ty, raw, |f| BackendEvent::ToolCallStarted {
            call_id: f.id,
            name: f.name,
            args: f.args,
        }),
        "tool_result" => decode_as::<FToolResult>(&ty, raw, |f| BackendEvent::ToolCallFinished {
            call_id: f.id,
            name: f.name,
            output: match f.output {
                Value::String(s) => s,
                Value::Null => String::new(),
                other => other.to_string(),
            },
            success: f.success,
        }),
        "approval_request" => decode_as::<FApproval>(&ty, raw, |f| {
            BackendEvent::ApprovalRequested(ApprovalRequest {
                request_id: f.request_id,
                tool: f.tool,
                summary: f.arguments_summary.unwrap_or_default(),
                timeout_secs: f.timeout_secs,
            })
        }),
        "done" => decode_as::<FDone>(&ty, raw, |f| {
            // claude_cli はトークンを null で返し、usage_by_provider は全部 0（偽の値）。
            // 偽の 0 を使用量として出さないよう、上位の項目が全部 null なら「不明」にする
            let usage = TokenUsage {
                input: f.input_tokens,
                output: f.output_tokens,
                cached_input: None,
                total: f.tokens_used,
                cost_usd: f.cost_usd,
            };
            BackendEvent::Completed {
                full_response: f.full_response,
                model: f.model,
                usage: (!usage.is_unknown()).then_some(usage),
            }
        }),
        "aborted" => BackendEvent::Aborted,
        "error" => decode_as::<FError>(&ty, raw, |f| BackendEvent::Error {
            code: f.code,
            message: f.message.unwrap_or_default(),
        }),
        t if NOTICE_TYPES.contains(&t) => BackendEvent::Notice {
            notice: ty.clone(),
            detail: raw,
        },
        _ => unknown(Some(&ty), raw),
    }
}

// ───────────── WebSocket: クライアント → gateway ─────────────

/// 最初のフレーム `connect`（端末名と作業フォルダ）。
pub fn encode_connect(device_name: &str, cwd: Option<&str>) -> String {
    let mut v = serde_json::json!({ "type": "connect", "device_name": device_name });
    if let (Some(cwd), Some(obj)) = (cwd, v.as_object_mut()) {
        obj.insert("cwd".into(), Value::String(cwd.to_owned()));
    }
    v.to_string()
}

/// 依頼 `message`。
pub fn encode_message(content: &str) -> String {
    serde_json::json!({ "type": "message", "content": content }).to_string()
}

/// 承認への応答 `approval_response`。
pub fn encode_approval(request_id: &str, decision: ApprovalDecision) -> String {
    let decision = match decision {
        ApprovalDecision::Approve => "approve",
        ApprovalDecision::ApproveAlways => "always",
        ApprovalDecision::Deny => "deny",
    };
    serde_json::json!({
        "type": "approval_response",
        "request_id": request_id,
        "decision": decision,
    })
    .to_string()
}

/// クライアントが送ったフレーム → 自分の送信の出来事（記録の再生・状態の集計用）。
/// `message` → [`BackendEvent::RequestSent`]、`approval_response` → [`BackendEvent::ApprovalAnswered`]。
/// それ以外（`connect` 等）は `None`。
pub fn decode_client_frame(raw: &Value) -> Option<BackendEvent> {
    match raw.get("type").and_then(Value::as_str)? {
        "message" => Some(BackendEvent::RequestSent {
            content: raw
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        }),
        "approval_response" => {
            let decision = match raw.get("decision").and_then(Value::as_str)? {
                "approve" => ApprovalDecision::Approve,
                "always" => ApprovalDecision::ApproveAlways,
                "deny" => ApprovalDecision::Deny,
                _ => return None,
            };
            Some(BackendEvent::ApprovalAnswered {
                request_id: raw.get("request_id").and_then(Value::as_str)?.to_owned(),
                decision,
            })
        }
        _ => None,
    }
}

/// URL のクエリ・パスに載せる値を百分率符号化する（RFC 3986 の非予約文字以外）。
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
