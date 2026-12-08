//! S3.1: 承認の要求の引数の全文（ZeroClaw フォーク ikotera-v0.8.0 の `arguments`）。
//!
//! 記録は docs/steps/S3/recordings/ の 2 つ。どちらも一時の gateway（`--config-dir` の一時フォルダ）と、
//! `<tool_call>` を返す偽のモデルで、同じ依頼（80 字を超える shell のコマンド＋秘密らしいキー）を
//! 送って取った（承認は deny で答え、コマンドは実行していない）。
//! - `ws_s31_approval_full.jsonl`: ikotera-v0.8.0 のバイナリ（新しい形。`arguments` あり）
//! - `ws_s31_approval_summary_only.jsonl`: ikotera-v0.6.0 のバイナリ（古い形。要約だけ）
#![allow(clippy::unwrap_used, clippy::expect_used)]

// 記録の読み方は S0 と同じ（recording! マクロは使わない）
#[allow(unused_macros, unused_imports)]
mod common;

use common::ws_lines;
use serde_json::Value;
use teraclaw_core::BackendEvent;
use teraclaw_core::model::ApprovalRequest;
use teraclaw_core::transcript::{ApprovalContent, ItemBody, REDACTED, Transcript};
use teraclaw_core::{Timestamp, transcript};
use teraclaw_zeroclaw::wire;

const FULL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/steps/S3/recordings/ws_s31_approval_full.jsonl"
));
const SUMMARY_ONLY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/steps/S3/recordings/ws_s31_approval_summary_only.jsonl"
));

/// 偽のモデルが出したコマンド（82 字目以降が要約では切られる）。
const COMMAND: &str = "find . -name '*.log' -mtime +7 -print0 | xargs -0 rm -f && du -sh ./logs ./tmp ./cache && echo 'teraclaw S3.1: the whole command is visible before approval'";

fn approval(text: &str) -> (ApprovalRequest, Value) {
    ws_lines(text)
        .into_iter()
        .find_map(|l| match l {
            common::Line::Recv(BackendEvent::ApprovalRequested(r), raw) => Some((r, raw)),
            _ => None,
        })
        .expect("承認の要求がある")
}

fn card(req: &ApprovalRequest) -> ApprovalContent {
    let mut t = Transcript::default();
    t.apply(
        &BackendEvent::ApprovalRequested(req.clone()),
        Timestamp::from_unix_micros(0),
    );
    t.items()
        .iter()
        .find_map(|it| match &it.body {
            ItemBody::Approval(a) => Some(a.content()),
            _ => None,
        })
        .expect("承認のカードがある")
}

#[test]
fn new_gateway_sends_the_whole_command() {
    let (req, raw) = approval(FULL);
    // 記録の形: 既存の項目はそのまま、arguments と arguments_truncated が足された
    assert_eq!(raw["type"], "approval_request");
    assert_eq!(raw["arguments_truncated"], false);
    assert!(req.summary.ends_with('…'), "要約は今までどおり切られる");
    assert!(!req.summary.contains("before approval"));
    let args = req.arguments.as_ref().expect("全文がある");
    assert_eq!(args["command"], COMMAND);
    assert_eq!(args["api_token"], REDACTED, "秘密らしい値は伏せたまま");
    assert!(!raw.to_string().contains("tok-should-not-leak"));
    assert!(!req.arguments_truncated);

    match card(&req) {
        ApprovalContent::Full {
            rows,
            truncated,
            redacted,
        } => {
            assert!(!truncated);
            assert!(redacted);
            assert_eq!(rows[0].key.as_deref(), Some("command"));
            assert_eq!(rows[0].value, COMMAND, "カードには全文");
            assert!(rows.iter().all(|r| r.key.as_deref() != Some("approved")));
            assert!(rows.iter().any(|r| r.key.as_deref() == Some("api_token")));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn old_gateway_keeps_the_summary_and_the_warning() {
    let (req, raw) = approval(SUMMARY_ONLY);
    assert!(raw.get("arguments").is_none());
    assert_eq!(req.arguments, None);
    assert!(!req.arguments_truncated);
    // 同じ依頼でも、古い gateway の要約は新しい gateway と同じ文字列
    let (new_req, _) = approval(FULL);
    assert_eq!(req.summary, new_req.summary);
    assert_eq!(
        card(&req),
        ApprovalContent::Summary {
            text: req.summary.clone(),
            shortened: true,
        }
    );
}

#[test]
fn truncated_arguments_are_flagged() {
    let frame = serde_json::json!({
        "type": "approval_request",
        "request_id": "r1",
        "tool": "file_write",
        "arguments_summary": "content: yyyy…, path: big.txt",
        "arguments": {"path": "big.txt", "content": "yyyy…"},
        "arguments_truncated": true,
        "timeout_secs": 120,
    });
    let BackendEvent::ApprovalRequested(req) = wire::decode_value(frame) else {
        panic!("承認の要求として読める");
    };
    assert!(req.arguments_truncated);
    assert!(matches!(
        transcript::approval_content(&req),
        ApprovalContent::Full {
            truncated: true,
            redacted: false,
            ..
        }
    ));
    // 全文が null なら古い形と同じ扱い
    let BackendEvent::ApprovalRequested(req) = wire::decode_value(serde_json::json!({
        "type": "approval_request", "request_id": "r2", "tool": "shell",
        "arguments_summary": "command: ls", "arguments": null,
    })) else {
        panic!("承認の要求として読める");
    };
    assert_eq!(req.arguments, None);
}
