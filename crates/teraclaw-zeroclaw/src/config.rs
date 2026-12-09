//! 接続の設定（接続先・ベアラートークン・エージェント）。トークンは保存しない。

use teraclaw_core::{BackendError, SecretString};

/// 接続先の環境変数（既定 [`DEFAULT_URL`]）。
pub const URL_ENV: &str = "TERACLAW_ZEROCLAW_URL";
/// ベアラートークンの環境変数（ペアリングで得たもの）。
pub const TOKEN_ENV: &str = "TERACLAW_ZEROCLAW_TOKEN";
/// エージェントの別名の環境変数（既定 [`DEFAULT_AGENT`]）。
pub const AGENT_ENV: &str = "TERACLAW_ZEROCLAW_AGENT";
/// 既定の接続先。
pub const DEFAULT_URL: &str = "http://127.0.0.1:42617";
/// 既定のエージェントの別名。
pub const DEFAULT_AGENT: &str = "main";

/// ZeroClaw gateway への接続の設定。Debug はトークンを伏せる（[`SecretString`]）。
#[derive(Clone)]
pub struct ZeroClawConfig {
    /// `http://host:port`（末尾の `/` なし）。
    base_url: String,
    token: SecretString,
    /// スキルの一覧・会話を開くときのエージェントの別名。
    pub agent: String,
}

impl std::fmt::Debug for ZeroClawConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZeroClawConfig")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .field("agent", &self.agent)
            .finish()
    }
}

impl ZeroClawConfig {
    /// 設定を作る。接続先は `http://` だけを受け付ける（TLS は未対応。既定は 127.0.0.1 だけ）。
    pub fn new(
        base_url: &str,
        token: SecretString,
        agent: impl Into<String>,
    ) -> Result<Self, BackendError> {
        let base_url = normalize_url(base_url)?;
        if token.is_empty() {
            return Err(BackendError::Config(format!(
                "The bearer token is empty. Set {TOKEN_ENV} to the token obtained by pairing"
            )));
        }
        let agent = agent.into();
        if agent.trim().is_empty() {
            return Err(BackendError::Config("The agent alias is empty".into()));
        }
        Ok(Self {
            base_url,
            token,
            agent,
        })
    }

    /// 環境変数（`TERACLAW_ZEROCLAW_URL`・`TERACLAW_ZEROCLAW_TOKEN`・`TERACLAW_ZEROCLAW_AGENT`）から作る。
    pub fn from_env() -> Result<Self, BackendError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// [`Self::from_env`] の中身（環境変数の読み方を引数で受ける。単体テスト用）。
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, BackendError> {
        let auth = GatewayAuth::from_lookup(lookup)?;
        auth.config(auth.env_token.clone())
            .ok_or_else(|| BackendError::Config(format!("{TOKEN_ENV} is not set")))?
    }

    /// 接続先（秘密を含まない）。
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// WebSocket の接続先（`ws://host:port`）。
    pub fn ws_base_url(&self) -> String {
        format!("ws://{}", self.base_url.trim_start_matches("http://"))
    }

    /// `host:port`。
    pub fn authority(&self) -> &str {
        self.base_url.trim_start_matches("http://")
    }

    /// `Authorization` ヘッダーの値（送る直前だけ作る）。
    pub(crate) fn bearer_header(&self) -> String {
        format!("Bearer {}", self.token.expose())
    }
}

fn normalize_url(url: &str) -> Result<String, BackendError> {
    let base = url.trim().trim_end_matches('/');
    let parsed = base.parse::<ureq::http::Uri>().ok();
    if !base.starts_with("http://")
        || parsed.as_ref().is_none_or(|u| {
            u.host().is_none_or(str::is_empty)
                || !matches!(u.path(), "" | "/")
                || u.query().is_some()
        })
        || base.contains(['@', '#'])
    {
        return Err(BackendError::Config(format!(
            "{URL_ENV} must be in the form http://host:port (no path or user name)"
        )));
    }
    Ok(base.to_owned())
}

/// 同じ URL をキーにして、GUI と CLI が同じ項目を使う。
#[derive(Clone)]
pub struct GatewayAuth {
    base_url: String,
    agent: String,
    env_token: Option<SecretString>,
}

impl GatewayAuth {
    pub fn from_env() -> Result<Self, BackendError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, BackendError> {
        let base_url = normalize_url(
            &lookup(URL_ENV)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_URL.into()),
        )?;
        let agent = lookup(AGENT_ENV)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_AGENT.into());
        let env_token = lookup(TOKEN_ENV)
            .filter(|t| !t.trim().is_empty())
            .map(|t| SecretString::new(t.trim()));
        Ok(Self {
            base_url,
            agent,
            env_token,
        })
    }
    pub fn has_override(&self) -> bool {
        self.env_token.is_some()
    }
    pub fn account(&self) -> String {
        format!("zeroclaw:{}", self.base_url)
    }
    pub fn base_url(&self) -> &str {
        &self.base_url
    }
    pub fn resolve(
        &self,
        store: &dyn teraclaw_core::credentials::CredentialStore,
    ) -> Result<Option<SecretString>, teraclaw_core::credentials::CredentialError> {
        if let Some(token) = &self.env_token {
            return Ok(Some(token.clone()));
        }
        Ok(store
            .get(&self.account())?
            .filter(|token| !token.is_empty()))
    }
    pub fn resolve_config(&self) -> Result<Option<ZeroClawConfig>, AuthError> {
        let token = if let Some(token) = &self.env_token {
            Some(token.clone())
        } else {
            self.resolve(&crate::credentials::OsCredentials::from_env()?)?
        };
        self.config(token).transpose().map_err(AuthError::Config)
    }
    pub fn connection_config(&self, token: SecretString) -> Result<ZeroClawConfig, BackendError> {
        ZeroClawConfig::new(&self.base_url, token, self.agent.clone())
    }

    fn config(&self, token: Option<SecretString>) -> Option<Result<ZeroClawConfig, BackendError>> {
        token.map(|token| self.connection_config(token))
    }
}

#[derive(Debug)]
pub enum AuthError {
    Config(BackendError),
    Store(teraclaw_core::credentials::CredentialError),
}
impl From<teraclaw_core::credentials::CredentialError> for AuthError {
    fn from(err: teraclaw_core::credentials::CredentialError) -> Self {
        Self::Store(err)
    }
}
impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config(e) => e.fmt(f),
            Self::Store(e) => e.fmt(f),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::HashMap;

    use super::{TOKEN_ENV, URL_ENV, ZeroClawConfig};

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn defaults_and_redaction() {
        let c = ZeroClawConfig::from_lookup(env(&[(TOKEN_ENV, "zc_topsecret")])).unwrap();
        assert_eq!(c.base_url(), "http://127.0.0.1:42617");
        assert_eq!(c.ws_base_url(), "ws://127.0.0.1:42617");
        assert_eq!(c.agent, "main");
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("topsecret"), "{dbg}");
    }

    #[test]
    fn rejects_bad_settings_without_leaking_token() {
        let err = ZeroClawConfig::from_lookup(env(&[])).unwrap_err();
        assert!(err.to_string().contains(TOKEN_ENV));
        for url in [
            "https://x:1",
            "127.0.0.1:42617",
            "http://",
            "http://a:1/path",
        ] {
            let err =
                ZeroClawConfig::from_lookup(env(&[(TOKEN_ENV, "zc_topsecret"), (URL_ENV, url)]))
                    .unwrap_err();
            assert!(!err.to_string().contains("topsecret"), "{err}");
        }
        let c = ZeroClawConfig::from_lookup(env(&[
            (TOKEN_ENV, "t"),
            (URL_ENV, "http://localhost:9999/"),
        ]))
        .unwrap();
        assert_eq!(c.base_url(), "http://localhost:9999");
        assert_eq!(c.authority(), "localhost:9999");
    }
}
