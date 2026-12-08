//! WebSocket `/ws/chat` の接続（`tungstenite`、同期）。[`teraclaw_core::ChatChannel`] を実装する。
//!
//! 1つの接続＝1つの会話。認証は `Authorization: Bearer` ヘッダー（URL にトークンを載せない）。
//! サブプロトコル `zeroclaw.v1` を要求する（gateway は要求されたときだけ返す）。

use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use teraclaw_core::model::{ApprovalDecision, OpenChat, SessionId};
use teraclaw_core::{BackendError, BackendEvent, ChatChannel};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::protocol::WebSocket;
use tungstenite::{Error as WsError, Message as WsMessage};

use crate::config::ZeroClawConfig;
use crate::wire::{self, percent_encode};

/// サブプロトコル。
pub const WS_PROTOCOL: &str = "zeroclaw.v1";
/// 端末名（`connect` フレーム）。
pub const DEVICE_NAME: &str = "teraclaw";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// 書き込みの上限時間。
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// `/ws/chat` のパスとクエリを組み立てる（トークンは含めない）。
pub fn chat_path(agent: &str, request: &OpenChat) -> String {
    let mut q = vec![format!("agent={}", percent_encode(agent))];
    if let Some(id) = &request.session_id {
        q.push(format!("session_id={}", percent_encode(id.as_str())));
    }
    if let Some(name) = request.title.as_deref().filter(|n| !n.is_empty()) {
        q.push(format!("name={}", percent_encode(name)));
    }
    if let Some(cwd) = &request.cwd {
        q.push(format!("cwd={}", percent_encode(&cwd.to_string_lossy())));
    }
    format!("/ws/chat?{}", q.join("&"))
}

/// ZeroClaw の会話の接続。
pub struct ZeroClawChat {
    socket: WebSocket<TcpStream>,
    session_id: Option<SessionId>,
    /// `session_id` を知るために先読みした出来事（`next_event` で順に返す）。
    pending: std::collections::VecDeque<BackendEvent>,
}

impl std::fmt::Debug for ZeroClawChat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZeroClawChat")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

fn map_ws_error(e: WsError) -> BackendError {
    match e {
        WsError::ConnectionClosed | WsError::AlreadyClosed => BackendError::Closed,
        WsError::Io(io) => BackendError::Connection(io.to_string()),
        WsError::Http(resp) => {
            let status = resp.status().as_u16();
            let body = resp
                .body()
                .as_deref()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            match status {
                401 | 403 => BackendError::Unauthorized,
                _ => BackendError::Http {
                    status,
                    message: body.chars().take(200).collect(),
                },
            }
        }
        other => BackendError::Protocol(other.to_string()),
    }
}

fn is_timeout(e: &WsError) -> bool {
    matches!(e, WsError::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

impl ZeroClawChat {
    /// 接続して `connect` フレームを送り、`session_start` を待つ（最大 `CONNECT_TIMEOUT`）。
    pub fn connect(config: &ZeroClawConfig, request: &OpenChat) -> Result<Self, BackendError> {
        let agent = request.agent.as_deref().unwrap_or(&config.agent);
        let url = format!("{}{}", config.ws_base_url(), chat_path(agent, request));
        let addr = config
            .authority()
            .to_socket_addrs()
            .map_err(|e| BackendError::Connection(e.to_string()))?
            .next()
            .ok_or_else(|| BackendError::Connection("Could not resolve the host name".into()))?;
        let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
            .map_err(|e| BackendError::Connection(e.to_string()))?;
        stream
            .set_read_timeout(Some(CONNECT_TIMEOUT))
            .and_then(|()| stream.set_write_timeout(Some(WRITE_TIMEOUT)))
            .map_err(|e| BackendError::Connection(e.to_string()))?;

        let mut req = url
            .as_str()
            .into_client_request()
            .map_err(|e| BackendError::Config(format!("Invalid WebSocket URL: {e}")))?;
        let auth = HeaderValue::from_str(&config.bearer_header()).map_err(|_| {
            BackendError::Config(
                "The token contains characters that cannot be used in a header".into(),
            )
        })?;
        req.headers_mut().insert("Authorization", auth);
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_static(WS_PROTOCOL),
        );
        let (socket, _resp) = tungstenite::client(req, stream).map_err(|e| match e {
            tungstenite::HandshakeError::Failure(e) => map_ws_error(e),
            tungstenite::HandshakeError::Interrupted(_) => {
                BackendError::Connection("WebSocket handshake timed out".into())
            }
        })?;
        let mut chat = Self {
            socket,
            session_id: request.session_id.clone(),
            pending: Default::default(),
        };
        // cwd はクエリで渡した（S0 の記録 ws_06 と同じ）。connect には端末名だけを載せる
        chat.write_text(wire::encode_connect(DEVICE_NAME, None))?;
        // session_start（最初のフレーム）を待って ID を知る
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            match chat.read_event(Some(left))? {
                Some(ev) => {
                    let started = matches!(ev, BackendEvent::SessionStarted { .. });
                    chat.pending.push_back(ev);
                    if started {
                        break;
                    }
                }
                None => break,
            }
        }
        Ok(chat)
    }

    fn write_text(&mut self, text: String) -> Result<(), BackendError> {
        self.socket
            .send(WsMessage::text(text))
            .map_err(map_ws_error)
    }

    /// gateway から1件読む（`timeout` までに無ければ `None`）。ping には自動で pong を返す。
    fn read_event(
        &mut self,
        timeout: Option<Duration>,
    ) -> Result<Option<BackendEvent>, BackendError> {
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            let left = match deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(None);
                    }
                    Some(left)
                }
                None => None,
            };
            self.socket
                .get_mut()
                .set_read_timeout(left)
                .map_err(|e| BackendError::Connection(e.to_string()))?;
            match self.socket.read() {
                Ok(WsMessage::Text(text)) => {
                    let ev = wire::decode_frame(text.as_str());
                    if let BackendEvent::SessionStarted { session_id, .. } = &ev {
                        self.session_id = Some(session_id.clone());
                    }
                    return Ok(Some(ev));
                }
                Ok(WsMessage::Close(_)) => return Err(BackendError::Closed),
                Ok(WsMessage::Ping(_)) => {
                    // 自動の pong を送り出す
                    match self.socket.flush() {
                        Ok(()) => {}
                        Err(e) if is_timeout(&e) => {}
                        Err(e) => return Err(map_ws_error(e)),
                    }
                }
                Ok(_) => {}
                Err(e) if is_timeout(&e) => return Ok(None),
                Err(e) => return Err(map_ws_error(e)),
            }
        }
    }
}

impl ChatChannel for ZeroClawChat {
    fn session_id(&self) -> Option<&SessionId> {
        self.session_id.as_ref()
    }

    fn send_request(&mut self, content: &str) -> Result<BackendEvent, BackendError> {
        self.write_text(wire::encode_message(content))?;
        Ok(BackendEvent::RequestSent {
            content: content.to_owned(),
        })
    }

    fn respond_approval(
        &mut self,
        request_id: &str,
        decision: ApprovalDecision,
    ) -> Result<BackendEvent, BackendError> {
        self.write_text(wire::encode_approval(request_id, decision))?;
        Ok(BackendEvent::ApprovalAnswered {
            request_id: request_id.to_owned(),
            decision,
        })
    }

    fn next_event(
        &mut self,
        timeout: Option<Duration>,
    ) -> Result<Option<BackendEvent>, BackendError> {
        if let Some(ev) = self.pending.pop_front() {
            return Ok(Some(ev));
        }
        self.read_event(timeout)
    }

    fn close(&mut self) -> Result<(), BackendError> {
        match self.socket.close(None) {
            Ok(()) | Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {}
            Err(e) if is_timeout(&e) => {}
            Err(e) => return Err(map_ws_error(e)),
        }
        // 閉じる手順を少しだけ進める（gateway の close を待ち切らない）
        let _ = self
            .socket
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(200)));
        let _ = self.socket.read();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use teraclaw_core::model::{OpenChat, SessionId};

    use super::chat_path;

    #[test]
    fn path_has_no_token_and_encodes_values() {
        let p = chat_path(
            "main",
            &OpenChat {
                session_id: Some(SessionId::new("abc-1")),
                agent: None,
                cwd: Some(PathBuf::from("/Users/x/My Project")),
                title: Some("日本語".into()),
            },
        );
        assert!(p.starts_with("/ws/chat?agent=main&session_id=abc-1&name=%E6%97%A5"));
        assert!(p.ends_with("&cwd=%2FUsers%2Fx%2FMy%20Project"));
        assert!(!p.contains("token"));
    }
}
