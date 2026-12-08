//! WebSocket の記録（S0 の実物）をフレーム → 出来事 → 状態へ変換する単体テスト。
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{Line, recording, ws_events, ws_lines};
use teraclaw_core::model::{ApprovalDecision, SessionId};
use teraclaw_core::{BackendEvent, LiveState, SessionState};
use teraclaw_zeroclaw::wire;

/// 出来事を1つずつ当て、各時点の状態を返す。
fn states(events: &[BackendEvent]) -> Vec<SessionState> {
    let mut s = LiveState::new();
    events
        .iter()
        .map(|e| {
            s = s.clone().apply(e);
            s.state
        })
        .collect()
}

/// 状態の列から、連続する同じ状態をまとめる。
fn transitions(states: &[SessionState]) -> Vec<SessionState> {
    let mut v: Vec<SessionState> = Vec::new();
    for s in states {
        if v.last() != Some(s) {
            v.push(*s);
        }
    }
    v
}

#[test]
fn every_received_frame_is_known() {
    // 記録にある gateway のフレームは全部、未知にならずに変換できる
    for text in [
        recording!("ws_01_two_turns.jsonl"),
        recording!("ws_02_approve.jsonl"),
        recording!("ws_03_abort_during_approval.jsonl"),
        recording!("ws_04_resume_connect.jsonl"),
        recording!("ws_06_cwd_multi_tool.jsonl"),
    ] {
        for line in ws_lines(text) {
            if let Line::Recv(ev, raw) = line {
                assert!(
                    !matches!(ev, BackendEvent::Unknown { .. }),
                    "未知になった: {raw}"
                );
            }
        }
    }
}

#[test]
fn ws01_two_turns_with_auto_denied_approval() {
    let events = ws_events(recording!("ws_01_two_turns.jsonl"));
    match &events[0] {
        BackendEvent::SessionStarted {
            session_id,
            resumed,
            message_count,
            title,
        } => {
            assert_eq!(
                session_id,
                &SessionId::new("4596120e-d8cc-418e-96f7-f0f964aeaa1b")
            );
            assert!(!resumed);
            assert_eq!(*message_count, Some(0));
            assert_eq!(title.as_deref(), Some("probe-s0-1"));
        }
        other => panic!("{other:?}"),
    }
    // 1ターン目: 道具なしで完了。2ターン目: 承認待ち → 120 秒で自動拒否（tool_call が来る）→ 完了
    assert_eq!(
        transitions(&states(&events)),
        [
            SessionState::Idle,
            SessionState::Running,
            SessionState::Completed,
            SessionState::Running,
            SessionState::AwaitingApproval,
            SessionState::Running,
            SessionState::Completed,
        ]
    );
    let last = LiveState::from_events(&events);
    assert_eq!(last.turns_completed, 2);
    assert!(last.pending_approvals.is_empty());
    assert!(last.open_tool_calls.is_empty());
    // 自動拒否の結果は文言だけ（成否の項目は無い）
    let denied = events.iter().find_map(|e| match e {
        BackendEvent::ToolCallFinished {
            output, success, ..
        } if output.starts_with("Tool call not executed") => Some(*success),
        _ => None,
    });
    assert_eq!(denied, Some(None));
}

#[test]
fn ws01_done_has_no_usage() {
    // claude_cli はトークンが null、usage_by_provider は全部 0。偽の 0 を使用量にしない
    let events = ws_events(recording!("ws_01_two_turns.jsonl"));
    let done: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            BackendEvent::Completed {
                full_response,
                model,
                usage,
            } => Some((full_response.clone(), model.clone(), usage.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(done.len(), 2);
    assert_eq!(done[0].0.as_deref(), Some("2です。"));
    assert_eq!(done[0].1.as_deref(), Some("sonnet"));
    assert!(done.iter().all(|d| d.2.is_none()));
}

#[test]
fn ws02_approve_flow() {
    let events = ws_events(recording!("ws_02_approve.jsonl"));
    let approval = events.iter().find_map(|e| match e {
        BackendEvent::ApprovalRequested(r) => Some(r.clone()),
        _ => None,
    });
    let approval = approval.expect("承認の要求がある");
    assert_eq!(approval.tool, "shell");
    assert_eq!(approval.summary, "approved: false, command: ls | head -3");
    assert_eq!(approval.timeout_secs, Some(120));
    // S0 の gateway（ZeroClaw 0.9.0）は引数の全文を送らない（古い形）
    assert_eq!(approval.arguments, None);
    assert!(!approval.arguments_truncated);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ApprovalAnswered { request_id, decision: ApprovalDecision::Approve }
            if *request_id == approval.request_id
    )));
    assert_eq!(
        transitions(&states(&events)),
        [
            SessionState::Idle,
            SessionState::Running,
            SessionState::AwaitingApproval,
            SessionState::Running,
            SessionState::Completed,
        ]
    );
    // 承認後の tool_call の args に approved:true が入る
    let args = events.iter().find_map(|e| match e {
        BackendEvent::ToolCallStarted { args, .. } => Some(args.clone()),
        _ => None,
    });
    assert_eq!(args.unwrap()["approved"], serde_json::json!(true));
}

#[test]
fn ws03_abort_during_approval() {
    let events = ws_events(recording!("ws_03_abort_during_approval.jsonl"));
    assert_eq!(
        transitions(&states(&events)),
        [
            SessionState::Idle,
            SessionState::Running,
            SessionState::AwaitingApproval,
            SessionState::Aborted,
        ]
    );
    let last = LiveState::from_events(&events);
    assert!(last.pending_approvals.is_empty());
    // 取り消しの後に依頼を送れば動作中へ戻る
    let again = last.apply(&BackendEvent::RequestSent {
        content: "もう一度".into(),
    });
    assert_eq!(again.state, SessionState::Running);
}

#[test]
fn ws04_resume_keeps_idle() {
    let events = ws_events(recording!("ws_04_resume_connect.jsonl"));
    assert!(matches!(
        events[0],
        BackendEvent::SessionStarted {
            resumed: true,
            message_count: Some(8),
            ..
        }
    ));
    assert_eq!(LiveState::from_events(&events).state, SessionState::Idle);
}

#[test]
fn ws06_multi_tool_calls_pair_up() {
    let events = ws_events(recording!("ws_06_cwd_multi_tool.jsonl"));
    let calls = events
        .iter()
        .filter(|e| matches!(e, BackendEvent::ToolCallStarted { .. }))
        .count();
    let results = events
        .iter()
        .filter(|e| matches!(e, BackendEvent::ToolCallFinished { .. }))
        .count();
    assert_eq!((calls, results), (3, 3));
    // 途中の時点では、開いている呼び出しが追える
    let mut s = LiveState::new();
    let mut max_open = 0;
    for e in &events {
        s = s.apply(e);
        max_open = max_open.max(s.open_tool_calls.len());
    }
    assert_eq!(max_open, 1);
    assert_eq!(s.state, SessionState::Completed);
    assert!(s.open_tool_calls.is_empty());
}

#[test]
fn ws05_handshake_frames() {
    let v: serde_json::Value = serde_json::from_str(recording!("ws_05_handshakes.json")).unwrap();
    let case = |label: &str| -> Vec<BackendEvent> {
        v.as_array()
            .unwrap()
            .iter()
            .find(|c| c["label"] == label)
            .unwrap()["frames"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["payload"].as_str())
            .map(wire::decode_frame)
            .collect()
    };
    // 存在しない cwd: 接続直後に INVALID_CWD → エラー
    let ev = case("invalid_cwd");
    let s = LiveState::from_events(&ev);
    assert_eq!(s.state, SessionState::Error);
    assert_eq!(
        s.last_error.as_ref().and_then(|e| e.code.as_deref()),
        Some("INVALID_CWD")
    );
    // 最初のフレームの型違い: code の無い error
    let ev = case("bad_first_frame_type");
    match ev.last() {
        Some(BackendEvent::Error { code, message }) => {
            assert!(code.is_none());
            assert!(message.contains("Unsupported message type"));
        }
        other => panic!("{other:?}"),
    }
    // トークンを query で渡しても session_start は同じ形
    assert!(matches!(
        case("query_token")[0],
        BackendEvent::SessionStarted { .. }
    ));
}

#[test]
fn unknown_and_broken_frames_are_kept() {
    // 未知の種類
    match wire::decode_frame(r#"{"type":"skill_changed","name":"x","action":"patch"}"#) {
        BackendEvent::Unknown { frame_type, raw } => {
            assert_eq!(frame_type.as_deref(), Some("skill_changed"));
            assert_eq!(raw["name"], "x");
        }
        other => panic!("{other:?}"),
    }
    // 必須の項目が欠けた既知の種類
    for text in [
        r#"{"type":"chunk"}"#,
        r#"{"type":"tool_call","id":"1"}"#,
        r#"{"type":"approval_request","tool":"shell"}"#,
        r#"{"type":"session_start"}"#,
        r#"{"type":"tool_result","id":"1"}"#,
    ] {
        assert!(
            matches!(
                wire::decode_frame(text),
                BackendEvent::Unknown {
                    frame_type: Some(_),
                    ..
                }
            ),
            "{text}"
        );
    }
    // JSON でない・type が無い・type が文字列でない
    for text in ["not json", "[1,2]", r#"{"content":"x"}"#, r#"{"type":5}"#] {
        assert!(
            matches!(
                wire::decode_frame(text),
                BackendEvent::Unknown {
                    frame_type: None,
                    ..
                }
            ),
            "{text}"
        );
    }
    // 知らせ（状態に影響しない）
    let ev = wire::decode_frame(
        r#"{"type":"history_trimmed","dropped_messages":4,"dropped_turns":2,"kept_turns":3,"reason":"budget"}"#,
    );
    assert!(matches!(&ev, BackendEvent::Notice { notice, .. } if notice == "history_trimmed"));
    let s = LiveState::new()
        .apply(&BackendEvent::RequestSent {
            content: "x".into(),
        })
        .apply(&ev);
    assert_eq!(s.state, SessionState::Running);
    // 余分な項目・数値の output は読める
    let ev = wire::decode_frame(r#"{"type":"tool_result","id":"1","output":{"a":1},"new":true}"#);
    assert!(matches!(&ev, BackendEvent::ToolCallFinished { output, .. } if output == "{\"a\":1}"));
}

#[test]
fn client_frames_round_trip() {
    let m = wire::encode_message("こんにちは");
    let v: serde_json::Value = serde_json::from_str(&m).unwrap();
    assert_eq!(
        wire::decode_client_frame(&v),
        Some(BackendEvent::RequestSent {
            content: "こんにちは".into()
        })
    );
    for (d, s) in [
        (ApprovalDecision::Approve, "approve"),
        (ApprovalDecision::ApproveAlways, "always"),
        (ApprovalDecision::Deny, "deny"),
    ] {
        let v: serde_json::Value = serde_json::from_str(&wire::encode_approval("r1", d)).unwrap();
        assert_eq!(v["decision"], s);
        assert_eq!(v["type"], "approval_response");
        assert_eq!(
            wire::decode_client_frame(&v),
            Some(BackendEvent::ApprovalAnswered {
                request_id: "r1".into(),
                decision: d
            })
        );
    }
    // 記録の送信フレームと同じ形
    for line in ws_lines(recording!("ws_02_approve.jsonl")) {
        if let Line::Send(_, raw) = line
            && raw["type"] == "approval_response"
        {
            let ours: serde_json::Value = serde_json::from_str(&wire::encode_approval(
                raw["request_id"].as_str().unwrap(),
                ApprovalDecision::Approve,
            ))
            .unwrap();
            assert_eq!(ours, raw);
        }
    }
    let c: serde_json::Value =
        serde_json::from_str(&wire::encode_connect("teraclaw", Some("/tmp"))).unwrap();
    assert_eq!(c["type"], "connect");
    assert_eq!(c["cwd"], "/tmp");
}
