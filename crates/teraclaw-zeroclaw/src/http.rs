//! REST の接続（`ureq`、同期）。[`teraclaw_core::Backend`] を実装する。

use std::time::Duration;

use serde_json::Value;
use teraclaw_core::model::{
    AbortOutcome, BackendInfo, ConfigEntry, HistoryItem, Message, OpenChat, ScheduledJob, Session,
    SessionId, Skill,
};
use teraclaw_core::{Backend, BackendError, Capabilities, ChatChannel};

use crate::caps::zeroclaw_capabilities;
use crate::config::ZeroClawConfig;
use crate::wire::{self, BACKEND_KIND, RemoteState, percent_encode};
use crate::ws::ZeroClawChat;

/// 応答の本文の上限（`/api/tools` が約 55 KB。余裕を見て 16 MB）。
const BODY_LIMIT: u64 = 16 * 1024 * 1024;
/// 1回の問い合わせの上限時間。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// ZeroClaw gateway のアダプター。
pub struct ZeroClawBackend {
    config: ZeroClawConfig,
    agent: ureq::Agent,
}

impl std::fmt::Debug for ZeroClawBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZeroClawBackend")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl ZeroClawBackend {
    pub fn new(config: ZeroClawConfig) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .build()
            .new_agent();
        Self { config, agent }
    }

    pub fn config(&self) -> &ZeroClawConfig {
        &self.config
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.config.base_url(), path)
    }

    fn finish(
        &self,
        result: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Value, BackendError> {
        let mut resp = result.map_err(map_ureq_error)?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_string()
            .map_err(map_ureq_error)?;
        wire::interpret_response(status, &body)
    }

    /// 認証付きの GET。
    pub fn get_json(&self, path: &str) -> Result<Value, BackendError> {
        let req = self
            .agent
            .get(self.url(path))
            .header("Authorization", self.config.bearer_header())
            .header("Accept", "application/json");
        self.finish(req.call())
    }

    /// 認証なしの GET（`/health`）。
    fn get_json_noauth(&self, path: &str) -> Result<Value, BackendError> {
        let req = self
            .agent
            .get(self.url(path))
            .header("Accept", "application/json");
        self.finish(req.call())
    }

    /// 認証付きの本文なしの POST。
    fn post_empty(&self, path: &str) -> Result<Value, BackendError> {
        let req = self
            .agent
            .post(self.url(path))
            .header("Authorization", self.config.bearer_header())
            .header("Accept", "application/json");
        self.finish(req.send_empty())
    }

    /// 認証付きの JSON 本文の PUT。
    fn put_json(&self, path: &str, body: String) -> Result<Value, BackendError> {
        let req = self
            .agent
            .put(self.url(path))
            .header("Authorization", self.config.bearer_header())
            .header("Accept", "application/json")
            .header("Content-Type", "application/json");
        self.finish(req.send(body))
    }

    /// 1つの会話が動作中か（`GET /api/sessions/{id}/state`）。
    pub fn session_state(&self, id: &SessionId) -> Result<RemoteState, BackendError> {
        let v = self.get_json(&format!(
            "/api/sessions/{}/state",
            percent_encode(id.as_str())
        ))?;
        Ok(wire::parse_session_state(&v))
    }
}

/// ureq のエラー → 窓口のエラー。ureq の文言には URL が入るが、トークンはヘッダーにだけ
/// 載せているので文言に出ない。
fn map_ureq_error(e: ureq::Error) -> BackendError {
    match e {
        ureq::Error::Io(io) => BackendError::Connection(io.to_string()),
        ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => {
            BackendError::Connection(e.to_string())
        }
        ureq::Error::Timeout(_) => BackendError::Connection(format!("Timed out ({e})")),
        other => BackendError::Protocol(other.to_string()),
    }
}

impl Backend for ZeroClawBackend {
    fn kind(&self) -> &str {
        BACKEND_KIND
    }

    fn capabilities(&self) -> Capabilities {
        zeroclaw_capabilities()
    }

    fn info(&self) -> Result<BackendInfo, BackendError> {
        let health = self.get_json_noauth("/health")?;
        let status = wire::parse_status(&self.get_json("/api/status")?);
        let agents = wire::parse_agents(&self.get_json("/api/agents/available")?)?;
        let version_tested = status
            .version
            .as_deref()
            .is_some_and(wire::is_tested_version);
        Ok(BackendInfo {
            kind: BACKEND_KIND.to_owned(),
            endpoint: self.config.base_url().to_owned(),
            version: status.version,
            version_tested,
            agents,
            health: wire::parse_health(&health),
            uptime_seconds: status.uptime_seconds,
        })
    }

    fn list_sessions(&self) -> Result<Vec<Session>, BackendError> {
        Ok(wire::parse_sessions(&self.get_json("/api/sessions")?)?.items)
    }

    fn running_sessions(&self) -> Result<Vec<SessionId>, BackendError> {
        wire::parse_running(&self.get_json("/api/sessions/running")?)
    }

    fn session_history(&self, id: &SessionId) -> Result<Vec<Message>, BackendError> {
        let v = self.get_json(&format!(
            "/api/sessions/{}/messages",
            percent_encode(id.as_str())
        ))?;
        Ok(wire::parse_messages(&v)?.items)
    }

    fn session_transcript(&self, id: &SessionId) -> Result<Vec<HistoryItem>, BackendError> {
        Ok(wire::history_items(&self.session_history(id)?))
    }

    fn rename_session(&self, id: &SessionId, name: &str) -> Result<(), BackendError> {
        self.put_json(
            &format!("/api/sessions/{}", percent_encode(id.as_str())),
            wire::encode_rename(name),
        )
        .map(|_| ())
    }

    fn session_running(&self, id: &SessionId) -> Result<Option<bool>, BackendError> {
        match self.session_state(id)? {
            RemoteState::Running => Ok(Some(true)),
            RemoteState::Idle | RemoteState::Error => Ok(Some(false)),
            RemoteState::Other => Ok(None),
        }
    }

    fn abort(&self, id: &SessionId) -> Result<AbortOutcome, BackendError> {
        let v = self.post_empty(&format!(
            "/api/sessions/{}/abort",
            percent_encode(id.as_str())
        ))?;
        wire::parse_abort(&v)
    }

    fn list_skills(&self) -> Result<Vec<Skill>, BackendError> {
        let v = self.get_json(&format!(
            "/api/agents/{}/skills",
            percent_encode(&self.config.agent)
        ))?;
        Ok(wire::parse_skills(&v)?.items)
    }

    fn list_scheduled_jobs(&self) -> Result<Vec<ScheduledJob>, BackendError> {
        Ok(wire::parse_cron_jobs(&self.get_json("/api/cron")?)?.items)
    }

    fn read_config(&self, prefix: Option<&str>) -> Result<Vec<ConfigEntry>, BackendError> {
        let path = match prefix {
            Some(p) => format!("/api/config/list?prefix={}", percent_encode(p)),
            None => "/api/config/list".to_owned(),
        };
        Ok(wire::parse_config_list(&self.get_json(&path)?)?.items)
    }

    fn open_chat(&self, request: &OpenChat) -> Result<Box<dyn ChatChannel>, BackendError> {
        Ok(Box::new(ZeroClawChat::connect(&self.config, request)?))
    }
}
