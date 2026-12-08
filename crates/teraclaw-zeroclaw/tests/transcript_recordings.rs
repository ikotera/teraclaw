//! 会話の表示用のモデル（`teraclaw_core::transcript`）を、S0 の実物の記録で確かめる。
//!
//! - WebSocket の記録（ws_*.jsonl）の出来事を、記録の時刻（`t`）で順に当てる
//! - 履歴（rest_51 など）は本文が伏せてあるため、gateway のソースの形で組み立てた本文の長さが
//!   記録の長さと一致することを確かめてから、それを分ける
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{recording, rest, ws_timed_events};
use serde_json::Value;
use teraclaw_core::model::{HistoryItem, Message, Role};
use teraclaw_core::transcript::{ApprovalStatus, ItemBody, ToolStatus, Transcript};
use teraclaw_core::{SessionState, Timestamp};
use teraclaw_zeroclaw::wire;

/// 記録を最初から当てた結果（記録の時刻を 2026-12-08T11:00:00Z からの経過とみなす）。
fn replay(text: &str) -> (Transcript, Vec<(f64, usize)>) {
    let base = 1_796_727_600_000_000i64; // 2026-12-08T11:00:00Z
    let mut t = Transcript::new();
    t.set_attached(true);
    let mut changes = Vec::new();
    for (sec, ev) in ws_timed_events(text) {
        let now = Timestamp::from_unix_micros(base + (sec * 1_000_000.0) as i64);
        if let Some(c) = t.apply(&ev, now) {
            changes.push((sec, c.from));
        }
    }
    (t, changes)
}

fn kinds(t: &Transcript) -> Vec<String> {
    t.items()
        .iter()
        .map(|it| match &it.body {
            ItemBody::User { .. } => "user".to_owned(),
            ItemBody::Assistant { .. } => "assistant".to_owned(),
            ItemBody::Thinking { .. } => "thinking".to_owned(),
            ItemBody::Tool(x) => format!("tool:{}:{:?}", x.name, x.status),
            ItemBody::Approval(a) => format!("approval:{:?}", a.status),
            ItemBody::Error { .. } => "error".to_owned(),
            ItemBody::Stopped => "stopped".to_owned(),
            ItemBody::Notice { .. } => "notice".to_owned(),
        })
        .collect()
}

#[test]
fn ws01_two_turns_and_auto_denied_approval() {
    let (t, _) = replay(recording!("ws_01_two_turns.jsonl"));
    assert_eq!(
        kinds(&t),
        [
            "user",
            "assistant",
            "user",
            "approval:TimedOut",
            "tool:shell:NotExecuted",
            "tool:glob_search:Done",
            "assistant",
        ]
    );
    assert!(!t.is_running());
    assert_eq!(t.live().state, SessionState::Completed);
    // 承認のカードは要求の全文と 120 秒の期限を持つ
    match &t.items()[3].body {
        ItemBody::Approval(a) => {
            assert_eq!(
                a.request.summary,
                "approved: false, command: ls | head -n 3"
            );
            assert_eq!(a.request.timeout_secs, Some(120));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn ws02_approved_shell_runs_and_answers() {
    let (t, _) = replay(recording!("ws_02_approve.jsonl"));
    assert_eq!(
        kinds(&t),
        ["user", "approval:Approved", "tool:shell:Done", "assistant"]
    );
    match &t.items()[2].body {
        ItemBody::Tool(x) => {
            assert_eq!(x.summary(), "ls | head -3");
            assert_eq!(
                x.output.as_deref(),
                Some("AGENTS.md\nHEARTBEAT.md\nIDENTITY.md\n")
            );
            assert!(x.args_text().contains("\"approved\": true"));
        }
        other => panic!("{other:?}"),
    }
    match &t.items()[3].body {
        ItemBody::Assistant { text, streaming } => {
            assert!(text.starts_with("`ls` の先頭3行"));
            assert!(!streaming);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn ws03_abort_while_waiting_for_approval() {
    let (t, _) = replay(recording!("ws_03_abort_during_approval.jsonl"));
    assert_eq!(kinds(&t), ["user", "approval:Cancelled", "stopped"]);
    assert_eq!(t.live().state, SessionState::Aborted);
    assert!(!t.is_running());
}

#[test]
fn ws04_resume_adds_nothing() {
    let (t, changes) = replay(recording!("ws_04_resume_connect.jsonl"));
    assert!(t.is_empty());
    assert!(changes.is_empty(), "接続の知らせでは描き直さない");
}

#[test]
fn ws06_multiple_tools_in_one_turn() {
    let (t, changes) = replay(recording!("ws_06_cwd_multi_tool.jsonl"));
    assert_eq!(
        kinds(&t),
        [
            "user",
            "tool:glob_search:Done",
            "tool:file_read:Done",
            "tool:file_read:Done",
            "assistant",
        ]
    );
    // 結果は開始の項目を書き換える（新しい項目を足さない）
    assert!(changes.iter().all(|(_, from)| *from < t.len()));
}

fn msg(role: Role, content: &str) -> Message {
    Message {
        role,
        content: content.to_owned(),
        created_at: None,
    }
}

/// 記録 rest_51（ws_01 の会話の履歴。本文は伏せてある）の各発言の文字数。
fn recorded_lengths() -> Vec<(String, usize)> {
    let (_, body) = rest(recording!("rest_51_session_messages_two_turns.json"));
    let v: Value = serde_json::from_str(&body).unwrap();
    v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            let role = m["role"].as_str().unwrap().to_owned();
            let c = m["content"].as_str().unwrap();
            // "<本文は伏せた: 60文字>" → 60
            let n: usize = c
                .trim_start_matches("<本文は伏せた: ")
                .trim_end_matches("文字>")
                .parse()
                .unwrap();
            (role, n)
        })
        .collect()
}

#[test]
fn history_format_from_source_matches_recorded_lengths_and_splits() {
    // ws_01 の会話を、gateway のソースの形（前置き・XML の道具の呼び出し・道具の結果）で
    // 組み立てる。時刻は記録の時刻（11:01:29Z）を +09:00 で書いたもの
    let user1 = "[CURRENT DATE & TIME: 2026-12-08 20:01:29 +09:00]\n\n1+1 は？一言で";
    let asst1 = "2です。";
    let user2 = "[CURRENT DATE & TIME: 2026-12-08 20:01:33 +09:00]\n\nカレントディレクトリのファイルを3つ挙げて";
    let asst2 = "<tool_call>\n{\"name\": \"shell\", \"arguments\": {\"command\": \"ls | head -n 3\"}}\n</tool_call>";
    let denied = "Tool call not executed: 'shell' requires approval and no operator decision was available, so the runtime denied it by policy. This was not a user's decision.";
    // 動いている版（ikotera-v0.6.0）の結果の行には status が無い（長さが記録と一致する形）
    let user3 = format!(
        "[Tool results]\n[Tool attachments: 0]\n<tool_result name=\"shell\">\n{denied}\n</tool_result>\n"
    );
    let glob_out = "AGENTS.md\nHEARTBEAT.md\nIDENTITY.md\nMEMORY.md\nSOUL.md\nTOOLS.md\nUSER.md\n\nTotal: 7 files";
    let user5 = format!(
        "[Tool results]\n[Tool attachments: 0]\n<tool_result name=\"glob_search\">\n{glob_out}\n</tool_result>\n"
    );
    let asst4 = "<tool_call>\n{\"name\": \"glob_search\", \"arguments\": {\"pattern\": \"*\"}}\n</tool_call>";
    let fin = "カレントディレクトリのファイルは、たとえばこの3つです 🦀\n\n- AGENTS.md\n- HEARTBEAT.md\n- IDENTITY.md\n\n（全部で7ファイルあり、他は MEMORY.md、SOUL.md、TOOLS.md、USER.md です。なお `ls` は承認が下りず実行できなかったので、glob検索の結果です。）";
    let lens = recorded_lengths();
    assert_eq!(lens.len(), 8);
    let built = [
        ("user", user1.chars().count()),
        ("assistant", asst1.chars().count()),
        ("user", user2.chars().count()),
        ("assistant", asst2.chars().count()),
        ("user", user3.chars().count()),
        ("user", user5.chars().count()),
        ("assistant", fin.chars().count()),
    ];
    // 記録の 1・2・3・4・5・7・8 番目（6 番目の応答は前置きの文が分からないので比べない）
    for ((role, n), idx) in built.iter().zip([0usize, 1, 2, 3, 4, 6, 7]) {
        assert_eq!(&lens[idx].0, role, "{idx} 番目の役割");
        assert_eq!(lens[idx].1, *n, "{idx} 番目の文字数（{role}）");
    }

    let items = wire::history_items(&[
        msg(Role::User, user1),
        msg(Role::Assistant, asst1),
        msg(Role::User, user2),
        msg(Role::Assistant, asst2),
        msg(Role::User, &user3),
        msg(Role::Assistant, &format!("glob で探します。\n{asst4}")),
        msg(Role::User, &user5),
        msg(Role::Assistant, fin),
    ]);
    assert_eq!(
        items[0],
        HistoryItem::User {
            text: "1+1 は？一言で".into(),
            time_label: Some("2026-12-08 20:01".into())
        }
    );
    let t = Transcript::from_history(&items);
    let k: Vec<String> = t
        .items()
        .iter()
        .map(|it| match &it.body {
            ItemBody::User { .. } => "user".to_owned(),
            ItemBody::Assistant { .. } => "assistant".to_owned(),
            ItemBody::Tool(x) => format!("tool:{}:{:?}", x.name, x.status),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        k,
        [
            "user",
            "assistant",
            "user",
            "tool:shell:NotExecuted",
            "assistant",
            "tool:glob_search:Done",
            "assistant",
        ]
    );
    match &t.items()[5].body {
        ItemBody::Tool(x) => {
            assert_eq!(x.output.as_deref(), Some(glob_out));
            assert_eq!(x.summary(), "*");
            assert_eq!(x.status, ToolStatus::Done);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn history_with_status_attribute_and_broken_tool_call() {
    // 新しい版の形（status="ok|error"）と、読めない tool_call（本文のまま残す）
    let items = wire::history_items(&[
        msg(
            Role::Assistant,
            "まず確認します。<tool_call>{\"name\":\"file_read\",\"arguments\":{\"path\":\"a.md\"}}</tool_call><tool_call>壊れた</tool_call>",
        ),
        msg(
            Role::User,
            "[Tool results]\n[Tool attachments: 0]\n<tool_result name=\"file_read\" status=\"error\">\nno such file\n</tool_result>\n",
        ),
    ]);
    assert_eq!(
        items,
        [
            HistoryItem::Assistant {
                text: "まず確認します。".into()
            },
            HistoryItem::ToolCall {
                call_id: None,
                name: "file_read".into(),
                args: serde_json::json!({"path": "a.md"}),
            },
            HistoryItem::Assistant {
                text: "<tool_call>壊れた</tool_call>".into()
            },
            HistoryItem::ToolResult {
                call_id: None,
                name: Some("file_read".into()),
                output: "no such file".into(),
                success: Some(false),
            },
        ]
    );
}

#[test]
fn preamble_is_removed_only_when_it_has_the_exact_shape() {
    let (t, label) = wire::strip_user_preamble(
        "[Memory context]\n- [from 2026-12-01] k: v\n[/Memory context]\n\n[CURRENT DATE & TIME: 2026-12-08 09:00:00 UTC]\n\n本文",
    );
    assert_eq!(t, "本文");
    assert_eq!(label.as_deref(), Some("2026-12-08 09:00"));
    // 利用者が同じ文字で始めた発言（閉じが無い）はそのまま
    let raw = "[CURRENT DATE & TIME: 自分で書いた";
    assert_eq!(wire::strip_user_preamble(raw), (raw, None));
    // 伏せた本文（記録）はそのまま通る
    let items = wire::history_items(&[msg(Role::User, "<本文は伏せた: 60文字>")]);
    assert_eq!(
        items,
        [HistoryItem::User {
            text: "<本文は伏せた: 60文字>".into(),
            time_label: None
        }]
    );
}

#[test]
fn approval_card_counts_down_from_the_arrival() {
    let (t, _) = replay(recording!("ws_02_approve.jsonl"));
    let card = t
        .items()
        .iter()
        .find_map(|it| match &it.body {
            ItemBody::Approval(a) => Some(a.clone()),
            _ => None,
        })
        .unwrap();
    let at = card.received_at;
    assert_eq!(card.remaining_secs(at), Some(120));
    assert_eq!(card.status, ApprovalStatus::Approved);
}

/// S3 で実物の gateway（ZeroClaw 0.9.0）から取った履歴（docs/steps/S3/recordings/rest_history_s3.json）。
/// 日時の前置きを外し、`<tool_call>` と `[Tool results]` を対にし、取り消したターンの
/// `[interrupted by user]` は応答として残る（gateway が保存した文字のまま）。
#[test]
fn s3_live_history_parses_into_tool_pairs() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/steps/S3/recordings/rest_history_s3.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let shell = wire::parse_messages(&doc["sessions"]["approved_shell"]).unwrap();
    let items = wire::history_items(&shell.items);
    let t = Transcript::from_history(&items);
    assert_eq!(kinds(&t), vec!["user", "tool:shell:Done", "assistant"]);
    match &t.items()[0].body {
        ItemBody::User { text, time_label } => {
            assert!(text.starts_with("teraclaw-s3-test: Run `echo hello`"), "{text}");
            assert!(!text.contains("CURRENT DATE"));
            assert_eq!(time_label.as_deref(), Some("2026-12-09 00:24"));
        }
        other => panic!("{other:?}"),
    }
    match &t.items()[1].body {
        ItemBody::Tool(x) => {
            assert_eq!(x.output.as_deref().map(str::trim), Some("hello"));
            assert_eq!(x.args["command"], "echo hello");
        }
        other => panic!("{other:?}"),
    }
    let aborted = wire::parse_messages(&doc["sessions"]["aborted"]).unwrap();
    let t = Transcript::from_history(&wire::history_items(&aborted.items));
    assert_eq!(kinds(&t), vec!["user", "assistant"]);
}
