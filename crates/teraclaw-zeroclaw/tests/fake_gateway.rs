//! 記録した応答を返す偽の gateway（127.0.0.1 の空きポート、HTTP と WebSocket を同じポートで）で、
//! 実際の送受信（ureq・tungstenite）を確かめる。本物の gateway もモデルも使わない。
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use common::{Line, recording, rest, ws_lines};
use teraclaw_core::aggregate::collect_rows;
use teraclaw_core::model::{AbortOutcome, ApprovalDecision, OpenChat, SessionId};
use teraclaw_core::{
    Backend, BackendError, BackendEvent, Feature, LiveState, ProjectStore, SecretString,
    SessionState,
};
use teraclaw_zeroclaw::{ZeroClawBackend, ZeroClawConfig};
use tungstenite::Message as WsMessage;
use tungstenite::handshake::server::{Request, Response};
use tungstenite::http::HeaderValue;

const TOKEN: &str = "test-token-do-not-print";

struct Fake {
    port: u16,
    /// 受け取った要求の記録（パスと、認証ヘッダーが正しかったか）。
    seen: Arc<Mutex<Vec<(String, bool)>>>,
    /// WebSocket で受け取ったテキストフレーム。
    ws_received: Arc<Mutex<Vec<serde_json::Value>>>,
    /// WebSocket の接続要求のパス。
    ws_paths: Arc<Mutex<Vec<String>>>,
}

fn routes() -> HashMap<String, (u16, String)> {
    let mut m = HashMap::new();
    let mut add = |path: &str, rec: &str| {
        m.insert(path.to_owned(), rest(rec));
    };
    add("/health", recording!("rest_10_health.json"));
    add("/api/status", recording!("rest_12_status.json"));
    add(
        "/api/agents/available",
        recording!("rest_14_agents_available.json"),
    );
    add("/api/sessions", recording!("rest_50_sessions_after.json"));
    add(
        "/api/sessions/4596120e-d8cc-418e-96f7-f0f964aeaa1b/messages",
        recording!("rest_51_session_messages_two_turns.json"),
    );
    add(
        "/api/sessions/c22b7e15-ba76-432d-a537-75c8f7e874a6/abort",
        recording!("ws_03_abort_during_approval_abort_http.json"),
    );
    add(
        "/api/sessions/does-not-exist/messages",
        recording!("rest_61_session_state_unknown_404.json"),
    );
    add(
        "/api/agents/main/skills",
        recording!("rest_26_agent_skills.json"),
    );
    add("/api/cron", recording!("rest_21_cron.json"));
    // 動作中の一覧は、記録（空）の代わりに1件入れて状態の反映を確かめる
    m.insert(
        "/api/sessions/running".to_owned(),
        (
            200,
            r#"{"sessions":[{"session_id":"9f39fddb-8662-42ee-a601-a7c076b4d991"}]}"#.to_owned(),
        ),
    );
    m
}

fn serve_http(mut stream: TcpStream, fake_seen: &Mutex<Vec<(String, bool)>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut auth_ok = false;
    let mut pair_code = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            if k.eq_ignore_ascii_case("authorization") {
                auth_ok = v.trim() == format!("Bearer {TOKEN}");
            }
            if k.eq_ignore_ascii_case("x-pairing-code") {
                pair_code = Some(v.trim().to_owned());
            }
        }
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("")
        .to_owned();
    fake_seen.lock().unwrap().push((path.clone(), auth_ok));
    let (status, body) = if path == "/pair" && request_line.starts_with("POST ") && !auth_ok {
        match pair_code.as_deref() {
            Some("fixture-valid") => rest(recording!("rest_04_pair_ok.json")),
            Some("fixture-limited") => (429, r#"{"retry_after":3}"#.into()),
            _ => rest(recording!("rest_02_pair_wrong_code_403.json")),
        }
    } else if path != "/health" && !auth_ok {
        rest(recording!("rest_01_status_noauth_401.json"))
    } else {
        routes()
            .remove(&path)
            .unwrap_or((404, r#"{"error":"no route in fake"}"#.to_owned()))
    };
    let resp = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

/// ws_02（承認して実行）の gateway 側を再生する。
fn serve_ws(
    stream: TcpStream,
    received: &Mutex<Vec<serde_json::Value>>,
    paths: &Mutex<Vec<String>>,
) {
    let callback = |req: &Request, mut resp: Response| {
        paths.lock().unwrap().push(req.uri().to_string());
        let auth = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok());
        if auth != Some(&format!("Bearer {TOKEN}")) {
            let mut r =
                tungstenite::handshake::server::ErrorResponse::new(Some("Unauthorized".into()));
            *r.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
            return Err(r);
        }
        let proto = req
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if proto.split(',').any(|p| p.trim() == "zeroclaw.v1") {
            resp.headers_mut().insert(
                "sec-websocket-protocol",
                HeaderValue::from_static("zeroclaw.v1"),
            );
        }
        Ok(resp)
    };
    let Ok(mut ws) = tungstenite::accept_hdr(stream, callback) else {
        return;
    };
    let script: Vec<serde_json::Value> = ws_lines(recording!("ws_02_approve.jsonl"))
        .into_iter()
        .filter_map(|l| match l {
            Line::Recv(_, raw) => Some(raw),
            Line::Send(..) => None,
        })
        .collect();
    let send = |ws: &mut tungstenite::WebSocket<TcpStream>, v: &serde_json::Value| {
        ws.send(WsMessage::text(v.to_string())).unwrap();
    };
    let recv_text = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Option<serde_json::Value> {
        loop {
            match ws.read() {
                Ok(WsMessage::Text(t)) => {
                    let v: serde_json::Value = serde_json::from_str(t.as_str()).unwrap();
                    received.lock().unwrap().push(v.clone());
                    return Some(v);
                }
                Ok(WsMessage::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    };
    // connect → session_start・connected
    recv_text(&mut ws);
    send(&mut ws, &script[0]);
    send(&mut ws, &script[1]);
    // message → ping・approval_request
    recv_text(&mut ws);
    ws.send(WsMessage::Ping(Vec::new().into())).unwrap();
    send(&mut ws, &script[2]);
    // approval_response → tool_call・tool_result・chunk・done
    recv_text(&mut ws);
    for v in &script[3..] {
        send(&mut ws, v);
    }
    // 閉じるまで待つ
    let _ = recv_text(&mut ws);
}

fn start() -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let ws_received = Arc::new(Mutex::new(Vec::new()));
    let ws_paths = Arc::new(Mutex::new(Vec::new()));
    let (s, r, p) = (seen.clone(), ws_received.clone(), ws_paths.clone());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let (s, r, p) = (s.clone(), r.clone(), p.clone());
            thread::spawn(move || {
                let mut head = [0u8; 64];
                let n = stream.peek(&mut head).unwrap_or(0);
                if head[..n].starts_with(b"GET /ws/chat") {
                    serve_ws(stream, &r, &p);
                } else {
                    serve_http(stream, &s);
                }
            });
        }
    });
    Fake {
        port,
        seen,
        ws_received,
        ws_paths,
    }
}

fn backend(fake: &Fake, token: &str) -> ZeroClawBackend {
    let cfg = ZeroClawConfig::new(
        &format!("http://127.0.0.1:{}", fake.port),
        SecretString::new(token),
        "main",
    )
    .unwrap();
    ZeroClawBackend::new(cfg)
}

#[test]
fn rest_calls_against_fake_gateway() {
    let fake = start();
    let b = backend(&fake, TOKEN);

    let info = b.info().unwrap();
    assert_eq!(info.version.as_deref(), Some("0.9.0"));
    assert!(info.version_tested);
    assert_eq!(info.agents, ["main"]);
    assert_eq!(info.health.as_deref(), Some("ok"));

    let sessions = b.list_sessions().unwrap();
    assert_eq!(sessions.len(), 8);
    let hist = b
        .session_history(&SessionId::new("4596120e-d8cc-418e-96f7-f0f964aeaa1b"))
        .unwrap();
    assert_eq!(hist.len(), 8);
    assert!(matches!(
        b.session_history(&SessionId::new("does-not-exist")),
        Err(BackendError::NotFound(_))
    ));
    assert_eq!(
        b.abort(&SessionId::new("c22b7e15-ba76-432d-a537-75c8f7e874a6"))
            .unwrap(),
        AbortOutcome::Aborted
    );
    assert_eq!(b.list_skills().unwrap().len(), 1);
    assert!(b.list_scheduled_jobs().unwrap().is_empty());
    assert!(matches!(
        b.quota(),
        Err(BackendError::Unsupported(Feature::QuotaRemaining))
    ));

    // 一覧の組み立て（空の会話を除き、動作中を反映）
    let dir = std::env::temp_dir().join(format!("teraclaw-fake-{}", std::process::id()));
    let mut store = ProjectStore::empty(&dir);
    store
        .add_project("teraclaw", std::path::Path::new("/u/teraclaw"))
        .unwrap();
    store
        .assign(
            "zeroclaw",
            "66b9ba13-446e-4e20-910c-dc5a021bf984",
            "teraclaw",
        )
        .unwrap();
    let rows = collect_rows(&b, &store, &HashMap::new()).unwrap();
    let ov = teraclaw_core::aggregate::summarize(&rows, false);
    assert_eq!(ov.hidden_empty, 3);
    assert_eq!(ov.total.total, 5);
    assert_eq!(ov.total.running, 1);
    assert_eq!(ov.by_project.get("teraclaw").map(|c| c.total), Some(1));

    // すべての要求に正しいトークンが付いていた（/health は認証なし）
    let seen = fake.seen.lock().unwrap();
    assert!(seen.iter().all(|(p, ok)| *ok || p == "/health"), "{seen:?}");
}

#[test]
fn wrong_token_is_unauthorized_and_not_printed() {
    let fake = start();
    let b = backend(&fake, "wrong-secret-value");
    let err = b.list_sessions().unwrap_err();
    assert!(matches!(err, BackendError::Unauthorized));
    assert!(!err.to_string().contains("wrong-secret-value"));
    assert!(!format!("{b:?}").contains("wrong-secret-value"));
    let err = b.open_chat(&OpenChat::default()).err().unwrap();
    assert!(matches!(err, BackendError::Unauthorized), "{err:?}");
}

#[test]
fn connection_refused_is_reported() {
    // 使っていないポート（bind して閉じる）
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = ZeroClawConfig::new(
        &format!("http://127.0.0.1:{port}"),
        SecretString::new(TOKEN),
        "main",
    )
    .unwrap();
    let err = ZeroClawBackend::new(cfg).list_sessions().unwrap_err();
    assert!(matches!(err, BackendError::Connection(_)), "{err:?}");
    assert!(!err.to_string().contains(TOKEN));
}

#[test]
fn websocket_approve_flow_against_fake_gateway() {
    let fake = start();
    let b = backend(&fake, TOKEN);
    let mut chat = b
        .open_chat(&OpenChat {
            session_id: None,
            agent: None,
            cwd: Some("/Users/x/My Project".into()),
            title: Some("probe".into()),
        })
        .unwrap();
    assert_eq!(
        chat.session_id().map(SessionId::as_str),
        Some("9f39fddb-8662-42ee-a601-a7c076b4d991")
    );
    let mut state = LiveState::new();
    let timeout = Some(Duration::from_secs(5));
    // session_start・connected
    while let Some(ev) = chat.next_event(Some(Duration::from_millis(300))).unwrap() {
        state = state.apply(&ev);
        if matches!(ev, BackendEvent::Connected) {
            break;
        }
    }
    state = state.apply(&chat.send_request("シェルで ls を実行して").unwrap());
    assert_eq!(state.state, SessionState::Running);
    let req = loop {
        let ev = chat.next_event(timeout).unwrap().expect("承認の要求が来る");
        state = state.apply(&ev);
        if let BackendEvent::ApprovalRequested(r) = ev {
            break r;
        }
    };
    assert_eq!(state.state, SessionState::AwaitingApproval);
    state = state.apply(
        &chat
            .respond_approval(&req.request_id, ApprovalDecision::Approve)
            .unwrap(),
    );
    assert_eq!(state.state, SessionState::Running);
    loop {
        let ev = chat.next_event(timeout).unwrap().expect("完了まで届く");
        state = state.apply(&ev);
        if matches!(ev, BackendEvent::Completed { .. }) {
            break;
        }
    }
    assert_eq!(state.state, SessionState::Completed);
    // 待ち時間の切れは None
    assert!(
        chat.next_event(Some(Duration::from_millis(100)))
            .unwrap()
            .is_none()
    );
    chat.close().unwrap();

    // gateway が受け取ったフレームは記録の送信と同じ形
    let got = fake.ws_received.lock().unwrap().clone();
    assert_eq!(got[0]["type"], "connect");
    assert_eq!(
        got[1],
        serde_json::json!({"type": "message", "content": "シェルで ls を実行して"})
    );
    assert_eq!(got[2]["type"], "approval_response");
    assert_eq!(got[2]["request_id"], req.request_id.as_str());
    assert_eq!(got[2]["decision"], "approve");
    // 接続の URL にトークンが無く、cwd・name が載っている
    let paths = fake.ws_paths.lock().unwrap().clone();
    assert_eq!(paths.len(), 1);
    assert!(!paths[0].contains(TOKEN));
    assert!(paths[0].contains("agent=main"));
    assert!(paths[0].contains("cwd=%2FUsers%2Fx%2FMy%20Project"));
    assert!(paths[0].contains("name=probe"));
}

#[test]
fn unknown_paths_from_fake_are_errors_not_panics() {
    let fake = start();
    let b = backend(&fake, TOKEN);
    // 偽物に無い経路は 404 → NotFound
    assert!(matches!(
        b.read_config(None),
        Err(BackendError::NotFound(_))
    ));
    let mut buf = Vec::new();
    // 生の HTTP でも偽物が動いていることを確かめる
    let mut s = TcpStream::connect(("127.0.0.1", fake.port)).unwrap();
    s.write_all(b"GET /health HTTP/1.1\r\nhost: x\r\n\r\n")
        .unwrap();
    s.read_to_end(&mut buf).unwrap();
    assert!(String::from_utf8_lossy(&buf).starts_with("HTTP/1.1 200"));
}

#[test]
fn exchanges_pair_code_via_http_and_redacts_errors() {
    use teraclaw_zeroclaw::{
        config::{GatewayAuth, URL_ENV},
        pairing::{PairError, exchange},
    };
    let fake = start();
    let addr = format!("http://127.0.0.1:{}", fake.port);
    let auth = GatewayAuth::from_lookup(|key| (key == URL_ENV).then(|| addr.clone())).unwrap();
    let token = exchange(&auth, &SecretString::new("fixture-valid")).unwrap();
    assert_eq!(token.expose(), "<REDACTED>");
    let code = SecretString::new("fixture-invalid");
    let error = exchange(&auth, &code).unwrap_err();
    assert_eq!(error, PairError::InvalidCode);
    assert!(!format!("{code:?} {error:?} {error}").contains(code.expose()));
    assert_eq!(
        exchange(&auth, &SecretString::new("fixture-limited")),
        Err(PairError::RateLimited(Some(3)))
    );
    assert_eq!(
        fake.seen.lock().unwrap().as_slice(),
        &[
            ("/pair".into(), false),
            ("/pair".into(), false),
            ("/pair".into(), false)
        ]
    );
}
