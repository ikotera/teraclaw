//! S0 の記録（docs/s0/zeroclaw/recordings/）を読む補助。記録のファイルは書き換えない
//! （include_str! で読み込むだけ）。
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use serde_json::Value;
use teraclaw_core::BackendEvent;
use teraclaw_zeroclaw::wire;

macro_rules! recording {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/s0/zeroclaw/recordings/",
            $name
        ))
    };
}
pub(crate) use recording;

/// REST の記録 → (状態コード, 本文の JSON 文字列)。
pub fn rest(text: &str) -> (u16, String) {
    let v: Value = serde_json::from_str(text).expect("記録が JSON");
    let status = v["response"]["status"].as_u64().expect("status") as u16;
    let body = v["response"]["body"].to_string();
    (status, body)
}

/// REST の記録 → 要求のパス。
pub fn rest_path(text: &str) -> String {
    let v: Value = serde_json::from_str(text).expect("記録が JSON");
    v["request"]["path"].as_str().expect("path").to_owned()
}

/// WebSocket の記録の1行。
#[derive(Debug)]
pub enum Line {
    /// gateway からのフレーム（変換後）と元の JSON。
    Recv(BackendEvent, Value),
    /// クライアントが送ったフレーム（`message`・`approval_response` は出来事に変換、他は None）。
    Send(Option<BackendEvent>, Value),
}

/// WebSocket の記録（jsonl）を読み、送受信のフレームだけを順に返す（ping・メモは除く）。
pub fn ws_lines(text: &str) -> Vec<Line> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l).expect("各行が JSON");
            let frame = v.get("frame").cloned().unwrap_or(Value::Null);
            match v["dir"].as_str() {
                Some("recv") => Some(Line::Recv(wire::decode_value(frame.clone()), frame)),
                Some("send") => Some(Line::Send(wire::decode_client_frame(&frame), frame)),
                _ => None,
            }
        })
        .collect()
}

/// 状態の集計に流す出来事の列（受信＋自分の送信）。
pub fn ws_events(text: &str) -> Vec<BackendEvent> {
    ws_lines(text)
        .into_iter()
        .filter_map(|l| match l {
            Line::Recv(ev, _) => Some(ev),
            Line::Send(ev, _) => ev,
        })
        .collect()
}

/// 出来事と、接続からの経過秒（記録の `t`）。
pub fn ws_timed_events(text: &str) -> Vec<(f64, BackendEvent)> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l).expect("各行が JSON");
            let t = v["t"].as_f64().unwrap_or(0.0);
            let frame = v.get("frame").cloned().unwrap_or(Value::Null);
            let ev = match v["dir"].as_str() {
                Some("recv") => Some(wire::decode_value(frame)),
                Some("send") => wire::decode_client_frame(&frame),
                _ => None,
            }?;
            Some((t, ev))
        })
        .collect()
}
