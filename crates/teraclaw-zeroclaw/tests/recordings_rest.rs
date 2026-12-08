//! REST の記録（S0 の実物）を型へ変換する単体テスト。
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::{recording, rest, rest_path};
use teraclaw_core::model::{AbortOutcome, Role};
use teraclaw_core::{BackendError, Timestamp};
use teraclaw_zeroclaw::wire::{self, RemoteState};

fn ok_body(text: &str) -> serde_json::Value {
    let (status, body) = rest(text);
    wire::interpret_response(status, &body).expect("2xx の記録")
}

#[test]
fn sessions_list_from_recording() {
    let v = ok_body(recording!("rest_50_sessions_after.json"));
    let parsed = wire::parse_sessions(&v).unwrap();
    assert_eq!(parsed.skipped, 0);
    let s = &parsed.items;
    assert_eq!(s.len(), 8);
    assert!(s.iter().all(|x| x.backend == "zeroclaw"));
    assert!(s.iter().all(|x| x.agent.as_deref() == Some("main")));
    // 一覧に name は出ない（notes §5）
    assert!(s.iter().all(|x| x.title.is_none()));
    assert!(s.iter().all(|x| x.tokens.is_none()));
    let first = &s[0];
    assert_eq!(first.id.as_str(), "66b9ba13-446e-4e20-910c-dc5a021bf984");
    assert_eq!(first.message_count, 6);
    assert_eq!(
        first.updated_at,
        Timestamp::parse_rfc3339("2026-12-08T11:06:08.767242+00:00")
    );
    // 接続しただけの空の会話が3件ある（notes §4）
    assert_eq!(s.iter().filter(|x| x.is_empty()).count(), 3);
}

#[test]
fn sessions_list_tolerates_broken_items() {
    let v = serde_json::json!({
        "sessions": [
            {"session_id": "ok-1", "message_count": 2, "last_activity": "2026-12-08T11:00:00+00:00"},
            {"message_count": 3},                                  // ID が無い → 飛ばす
            {"session_id": 42},                                   // 型違い → 飛ばす
            {"session_id": "ok-2", "message_count": null, "last_activity": "not a date", "extra": {"new": true}},
        ]
    });
    let parsed = wire::parse_sessions(&v).unwrap();
    assert_eq!(parsed.skipped, 2);
    let ids: Vec<&str> = parsed.items.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["ok-1", "ok-2"]);
    assert_eq!(parsed.items[1].message_count, 0);
    assert_eq!(parsed.items[1].updated_at, None);
    // sessions が無い・null でも落ちない
    assert!(
        wire::parse_sessions(&serde_json::json!({}))
            .unwrap()
            .items
            .is_empty()
    );
    assert!(matches!(
        wire::parse_sessions(&serde_json::json!({"sessions": "x"})),
        Err(BackendError::Protocol(_))
    ));
}

#[test]
fn running_sessions_from_recording() {
    let v = ok_body(recording!("rest_17_sessions_running.json"));
    assert!(wire::parse_running(&v).unwrap().is_empty());
}

#[test]
fn messages_from_recording() {
    let v = ok_body(recording!("rest_51_session_messages_two_turns.json"));
    let m = wire::parse_messages(&v).unwrap().items;
    assert_eq!(m.len(), 8);
    assert_eq!(m[0].role, Role::User);
    assert_eq!(m[1].role, Role::Assistant);
    assert!(m[0].content.starts_with("<本文は伏せた"));
    assert!(m.iter().all(|x| x.created_at.is_some()));

    let v = ok_body(recording!("rest_53_session_messages_aborted.json"));
    assert_eq!(wire::parse_messages(&v).unwrap().items.len(), 4);
    let v = ok_body(recording!("rest_55_session_messages_cwd.json"));
    assert!(!wire::parse_messages(&v).unwrap().items.is_empty());
}

#[test]
fn session_state_and_404() {
    let v = ok_body(recording!("rest_52_session_state_idle.json"));
    assert_eq!(wire::parse_session_state(&v), RemoteState::Idle);
    let v = ok_body(recording!("rest_54_session_state_aborted.json"));
    assert_eq!(wire::parse_session_state(&v), RemoteState::Idle);
    assert_eq!(
        wire::parse_session_state(&serde_json::json!({"state": "awaiting_approval"})),
        RemoteState::Other
    );

    let (status, body) = rest(recording!("rest_61_session_state_unknown_404.json"));
    match wire::interpret_response(status, &body) {
        Err(BackendError::NotFound(msg)) => assert_eq!(msg, "Session not found"),
        other => panic!("404 のはず: {other:?}"),
    }
}

#[test]
fn unauthorized_and_errors() {
    let (status, body) = rest(recording!("rest_01_status_noauth_401.json"));
    assert!(matches!(
        wire::interpret_response(status, &body),
        Err(BackendError::Unauthorized)
    ));
    let (status, body) = rest(recording!("rest_02_pair_wrong_code_403.json"));
    assert!(matches!(
        wire::interpret_response(status, &body),
        Err(BackendError::Unauthorized)
    ));
    let (status, body) = rest(recording!("rest_36_personality.json"));
    assert_eq!(status, 400);
    assert!(matches!(
        wire::interpret_response(status, &body),
        Err(BackendError::Http { status: 400, .. })
    ));
    // 長い本文は切り詰める
    let long = "x".repeat(10_000);
    match wire::interpret_response(500, &long) {
        Err(BackendError::Http { message, .. }) => assert!(message.chars().count() <= 201),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        wire::interpret_response(200, "<html>"),
        Err(BackendError::Protocol(_))
    ));
}

#[test]
fn abort_from_recording() {
    let v = ok_body(recording!("ws_03_abort_during_approval_abort_http.json"));
    assert_eq!(wire::parse_abort(&v).unwrap(), AbortOutcome::Aborted);
    assert_eq!(
        wire::parse_abort(&serde_json::json!({"status": "no_active_response"})).unwrap(),
        AbortOutcome::NothingRunning
    );
    assert!(wire::parse_abort(&serde_json::json!({})).is_err());
}

#[test]
fn status_health_agents_from_recording() {
    for name in [
        recording!("rest_12_status.json"),
        recording!("rest_13_status_agent_main.json"),
        recording!("rest_62_status_after.json"),
    ] {
        let st = wire::parse_status(&ok_body(name));
        assert_eq!(st.version.as_deref(), Some("0.9.0"));
        assert!(wire::is_tested_version(st.version.as_deref().unwrap()));
    }
    assert!(!wire::is_tested_version("0.10.0"));
    let h = ok_body(recording!("rest_00_health_noauth.json"));
    assert_eq!(wire::parse_health(&h).as_deref(), Some("ok"));
    let a = ok_body(recording!("rest_14_agents_available.json"));
    assert_eq!(wire::parse_agents(&a).unwrap(), ["main"]);
    // 形が違っても落ちない
    assert!(
        wire::parse_status(&serde_json::json!({"version": 9}))
            .version
            .is_none()
    );
}

#[test]
fn skills_from_recording() {
    let v = ok_body(recording!("rest_26_agent_skills.json"));
    let skills = wire::parse_skills(&v).unwrap().items;
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "zeroclaw-docs");
    assert_eq!(skills[0].origin.as_deref(), Some("built-in"));
    assert_eq!(skills[0].editable, Some(false));
    assert!(rest_path(recording!("rest_26_agent_skills.json")).ends_with("/main/skills"));
    // origin がオブジェクトでも読む
    let v = serde_json::json!({"skills": [{"name": "p", "origin": {"plugin": "x"}}]});
    let s = wire::parse_skills(&v).unwrap().items;
    assert_eq!(s[0].origin.as_deref(), Some("{\"plugin\":\"x\"}"));
}

#[test]
fn cron_from_recording_and_source_shape() {
    let v = ok_body(recording!("rest_21_cron.json"));
    assert!(wire::parse_cron_jobs(&v).unwrap().items.is_empty());
    // 実物のジョブは未記録。形はソース（zeroclaw-runtime/src/cron/types.rs）から作った例
    let v = serde_json::json!({"jobs": [
        {"id": "j1", "name": "朝の要約", "expression": "0 7 * * *",
         "schedule": {"kind": "cron", "expr": "0 7 * * *", "tz": "Asia/Tokyo"},
         "enabled": true, "agent_alias": "main",
         "next_run": "2026-12-09T22:00:00Z", "last_run": null, "last_status": null},
        {"id": "j2", "schedule": {"kind": "every", "every_ms": 60000}, "enabled": false, "agent_alias": ""},
        {"name": "ID が無い"}
    ]});
    let p = wire::parse_cron_jobs(&v).unwrap();
    assert_eq!(p.skipped, 1);
    assert_eq!(p.items[0].schedule, "cron 0 7 * * * (Asia/Tokyo)");
    assert!(p.items[0].next_run.is_some());
    assert_eq!(p.items[1].schedule, "every 60s");
    assert_eq!(p.items[1].agent, None);
    assert!(!p.items[1].enabled);
}

#[test]
fn config_list_never_keeps_secret_values() {
    // /api/config/list の実物は未記録（設定は読まない方針だった）。形はソース（api_config.rs の ListEntry）から
    let v = serde_json::json!({"entries": [
        {"path": "gateway.port", "category": "gateway", "kind": "integer", "type_hint": "u16",
         "value": "42617", "populated": true, "is_secret": false},
        {"path": "providers.models.anthropic.api_key", "category": "x", "kind": "string",
         "type_hint": "Option<String>", "value": "should-not-appear", "populated": true, "is_secret": true},
        {"category": "path が無い"}
    ]});
    let p = wire::parse_config_list(&v).unwrap();
    assert_eq!(p.skipped, 1);
    assert_eq!(p.items[0].value.as_deref(), Some("42617"));
    assert!(p.items[1].secret);
    assert_eq!(p.items[1].value, None);
}
