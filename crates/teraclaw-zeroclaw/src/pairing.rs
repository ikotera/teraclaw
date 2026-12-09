//! ペアリング専用の同期 HTTP。相手の本文や HTTP ライブラリのエラーは外に出さない。
use crate::{config::GatewayAuth, credentials::OsCredentials};
use serde_json::Value;
use std::time::Duration;
use teraclaw_core::{SecretString, credentials::CredentialStore as _};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairError {
    MissingCode,
    InvalidCode,
    RateLimited(Option<u64>),
    Unreachable,
    InvalidResponse,
    Rejected(u16),
}
impl std::fmt::Display for PairError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingCode => f.write_str("Enter the pairing code."),
            Self::InvalidCode => f.write_str(
                "The pairing code is invalid or expired. Generate a new code and try again.",
            ),
            Self::RateLimited(Some(seconds)) => write!(
                f,
                "Too many pairing attempts. Try again in {seconds} seconds."
            ),
            Self::RateLimited(None) => {
                f.write_str("Too many pairing attempts. Wait before trying again.")
            }
            Self::Unreachable => f.write_str(
                "Could not contact the gateway. Check that it is running and reachable.",
            ),
            Self::InvalidResponse => {
                f.write_str("The gateway returned an invalid pairing response.")
            }
            Self::Rejected(status) => write!(f, "The gateway rejected pairing (HTTP {status})."),
        }
    }
}

pub fn interpret_pair_response(
    status: u16,
    body: &str,
    retry_after: Option<u64>,
) -> Result<SecretString, PairError> {
    match status {
        403 => Err(PairError::InvalidCode),
        429 => Err(PairError::RateLimited(retry_after.or_else(|| {
            serde_json::from_str::<Value>(body)
                .ok()?
                .get("retry_after")?
                .as_u64()
        }))),
        200 => {
            let v: Value = serde_json::from_str(body).map_err(|_| PairError::InvalidResponse)?;
            if v["paired"].as_bool() != Some(true) {
                return Err(PairError::InvalidResponse);
            }
            v["token"]
                .as_str()
                .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic()))
                .map(SecretString::new)
                .ok_or(PairError::InvalidResponse)
        }
        status => Err(PairError::Rejected(status)),
    }
}

pub fn exchange(auth: &GatewayAuth, code: &SecretString) -> Result<SecretString, PairError> {
    let code = code.expose().trim();
    if code.is_empty() {
        return Err(PairError::MissingCode);
    }
    if !code.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(PairError::InvalidCode);
    }
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(3)))
        .build()
        .new_agent();
    let mut response = agent
        .post(format!("{}/pair", auth.base_url()))
        .header("X-Pairing-Code", code)
        .header("Accept", "application/json")
        .send_empty()
        .map_err(|_| PairError::Unreachable)?;
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.parse().ok());
    if !matches!(status, 200 | 429) || retry_after.is_some() && status == 429 {
        return interpret_pair_response(status, "", retry_after);
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(16 * 1024)
        .read_to_string();
    match body {
        Ok(body) => interpret_pair_response(status, &body, retry_after),
        Err(_) if status == 429 => Err(PairError::RateLimited(retry_after)),
        Err(_) => Err(PairError::InvalidResponse),
    }
}

/// 一度きりのコードを使った後の保管失敗は、交換失敗と区別する。
pub fn pair_and_save(auth: &GatewayAuth, code: &SecretString) -> Result<SecretString, String> {
    let store = OsCredentials::from_env().map_err(|e| e.to_string())?;
    let token = exchange(auth, code).map_err(|e| e.to_string())?;
    store.set(&auth.account(), &token).map_err(|_| "Paired, but the OS credential store did not save the token. Check access and generate a new pairing code.".to_owned())?;
    Ok(token)
}

pub fn forget(auth: &GatewayAuth) -> Result<(), teraclaw_core::credentials::CredentialError> {
    OsCredentials::from_env()?.delete(&auth.account())
}
