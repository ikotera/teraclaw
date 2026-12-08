//! デモ用の偽のバックエンド（`TERACLAW_DEMO=1`）。gateway に繋がず、画面の確認と計測に使う。
//!
//! 3 つのプロジェクトに各 1,000 件の会話（日本語の題名、状態は全種類）と、未分類 30 件・
//! 空の会話 20 件（既定では一覧に出ない）を作る。内容は決まった種から作るので毎回同じ
//! （時刻だけは起動時刻からの相対）。コアの [`Backend`] を実装する。

use std::collections::HashMap;

use teraclaw_core::capability::{Capabilities, Feature};
use teraclaw_core::model::{
    ApprovalRequest, BackendInfo, QuotaReport, QuotaWindow, Session, SessionId,
};
use teraclaw_core::{Backend, BackendError, BackendEvent, LiveState, ProjectStore, Timestamp};

use crate::dummy::Lcg;

/// デモのバックエンドの種類（会話の `backend`）。
pub const DEMO_KIND: &str = "demo";
/// デモのプロジェクト（名前、フォルダ）。
pub const DEMO_PROJECTS: [(&str, &str); 3] = [
    ("teraclaw", "/Users/demo/Github/teraclaw"),
    ("zeroclaw-fork", "/Users/demo/Github/zeroclaw"),
    ("家計簿アプリ", "/Users/demo/Github/kakeibo"),
];
/// プロジェクトごとの会話の数。
pub const PER_PROJECT: usize = 1_000;
const UNASSIGNED: usize = 30;
const EMPTY: usize = 20;

/// 偽のバックエンド。
pub struct DemoBackend {
    sessions: Vec<Session>,
    running: Vec<SessionId>,
    live: HashMap<SessionId, LiveState>,
    /// 会話 → プロジェクト（ProjectStore に入れる）。
    assignments: Vec<(SessionId, &'static str)>,
    quota: bool,
}

const VERBS: [&str; 16] = [
    "設計の相談",
    "不具合の調査",
    "テストを足す",
    "性能の計測",
    "リファクタリング",
    "README の更新",
    "依存の更新",
    "画面の調整",
    "API の確認",
    "ビルドの修正",
    "ログの読み方",
    "型エラーの解消",
    "計画の見直し",
    "レビューの指摘への対応",
    "移行の手順",
    "日本語入力の確認",
];
const OBJECTS: [&str; 14] = [
    "一覧の並べ替え",
    "ペアリング",
    "WebSocket の再接続",
    "設定の保存",
    "アーカイブ",
    "ステータスバー",
    "月次の集計",
    "CSV の取り込み",
    "スキルの自己改善",
    "承認の流れ",
    "cron のジョブ",
    "メモリの上限",
    "アイコンの作成",
    "エラーの表示",
];

fn uuid_like(rng: &mut Lcg) -> String {
    let mut s = String::with_capacity(36);
    for (i, len) in [8usize, 4, 4, 4, 12].iter().enumerate() {
        if i > 0 {
            s.push('-');
        }
        for _ in 0..*len {
            let d = rng.below(16) as u32;
            s.push(char::from_digit(d, 16).unwrap_or('0'));
        }
    }
    s
}

impl DemoBackend {
    /// `quota`: 枠の残量に対応しているふりをするか（`TERACLAW_DEMO_QUOTA=0` で偽）。
    pub fn new(quota: bool) -> Self {
        let now = Timestamp::now().unix_micros();
        let mut rng = Lcg::new(20_261_208);
        let mut sessions = Vec::new();
        let mut running = Vec::new();
        let mut live = HashMap::new();
        let mut assignments = Vec::new();
        let total = DEMO_PROJECTS.len() * PER_PROJECT + UNASSIGNED + EMPTY;
        for n in 0..total {
            let id = SessionId::new(uuid_like(&mut rng));
            let project = if n < DEMO_PROJECTS.len() * PER_PROJECT {
                DEMO_PROJECTS.get(n % DEMO_PROJECTS.len()).map(|p| p.0)
            } else {
                None
            };
            let empty = n >= total - EMPTY;
            // 状態: 動作中 2%・承認待ち 1.5%・エラー 3%・完了 25%・止めた 5%・残りは待機
            let roll = rng.below(1000);
            let (state_kind, recent) = match roll {
                _ if empty => (0, false),
                0..20 => (1, true),
                20..35 => (2, true),
                35..65 => (3, false),
                65..315 => (4, false),
                315..365 => (5, false),
                _ => (0, false),
            };
            // 更新時刻: 新しいものほど多い（2 乗で偏らせる）。動作中・承認待ちは 30 分以内
            let age_secs: i64 = if recent {
                rng.below(1_800) as i64
            } else {
                let u = rng.below(10_000) as f64 / 10_000.0;
                (u * u * 120.0 * 86_400.0) as i64
            };
            let updated = Timestamp::from_unix_micros(now - age_secs * 1_000_000);
            let title = if rng.below(100) < 4 {
                None
            } else {
                Some(format!("{}：{}", rng.pick(&OBJECTS), rng.pick(&VERBS)))
            };
            let message_count = if empty { 0 } else { 1 + rng.below(240) as u64 };
            sessions.push(Session {
                id: id.clone(),
                backend: DEMO_KIND.into(),
                title,
                agent: Some("main".into()),
                created_at: Some(Timestamp::from_unix_micros(
                    updated.unix_micros() - rng.below(86_400) as i64 * 1_000_000,
                )),
                updated_at: Some(updated),
                message_count,
                model: None,
                tokens: None,
            });
            if let Some(p) = project {
                assignments.push((id.clone(), p));
            }
            let events: Vec<BackendEvent> = match state_kind {
                1 => {
                    running.push(id.clone());
                    Vec::new()
                }
                2 => vec![
                    BackendEvent::RequestSent {
                        content: String::new(),
                    },
                    BackendEvent::ApprovalRequested(ApprovalRequest {
                        request_id: format!("req-{n}"),
                        tool: "shell".into(),
                        summary: "cargo test".into(),
                        timeout_secs: Some(120),
                    }),
                ],
                3 => vec![BackendEvent::Error {
                    code: Some("DEMO".into()),
                    message: "Demo error".into(),
                }],
                4 => vec![BackendEvent::Completed {
                    full_response: None,
                    model: None,
                    usage: None,
                }],
                5 => vec![BackendEvent::Aborted],
                _ => Vec::new(),
            };
            if !events.is_empty() {
                live.insert(id, LiveState::from_events(&events));
            }
        }
        Self {
            sessions,
            running,
            live,
            assignments,
            quota,
        }
    }

    /// 接続中の会話の状態（本物の gateway では S3 で開いた会話の WebSocket から作る）。
    pub fn live_states(&self) -> HashMap<SessionId, LiveState> {
        self.live.clone()
    }

    /// デモのプロジェクトと割り当てを入れた保管庫（保存はしない。呼び出し側が保存しないこと）。
    pub fn project_store(&self, dir: &std::path::Path) -> ProjectStore {
        let mut store = ProjectStore::empty(dir);
        for (name, folder) in DEMO_PROJECTS {
            let _ = store.add_project(name, std::path::Path::new(folder));
        }
        for (id, p) in &self.assignments {
            let _ = store.assign(DEMO_KIND, id.as_str(), p);
        }
        store
    }
}

impl Backend for DemoBackend {
    fn kind(&self) -> &str {
        DEMO_KIND
    }

    fn capabilities(&self) -> Capabilities {
        let caps = Capabilities::new()
            .supported(Feature::SessionList)
            .supported(Feature::RunningState);
        if self.quota {
            caps.supported(Feature::QuotaRemaining)
        } else {
            caps.unsupported(Feature::QuotaRemaining, "Demo (TERACLAW_DEMO_QUOTA=0)")
        }
    }

    fn info(&self) -> Result<BackendInfo, BackendError> {
        Ok(BackendInfo {
            kind: DEMO_KIND.into(),
            endpoint: "(demo; not connected)".into(),
            version: Some(teraclaw_core::VERSION.into()),
            version_tested: true,
            agents: vec!["main".into()],
            health: Some("ok".into()),
            uptime_seconds: None,
        })
    }

    fn list_sessions(&self) -> Result<Vec<Session>, BackendError> {
        Ok(self.sessions.clone())
    }

    fn running_sessions(&self) -> Result<Vec<SessionId>, BackendError> {
        Ok(self.running.clone())
    }

    fn quota(&self) -> Result<QuotaReport, BackendError> {
        if !self.quota {
            return Err(BackendError::Unsupported(Feature::QuotaRemaining));
        }
        Ok(QuotaReport {
            windows: vec![
                QuotaWindow {
                    name: "5 hours".into(),
                    used_fraction: Some(0.42),
                    resets_at: None,
                },
                QuotaWindow {
                    name: "Week".into(),
                    used_fraction: Some(0.18),
                    resets_at: None,
                },
            ],
            tokens: None,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;

    use teraclaw_core::aggregate::build_rows;
    use teraclaw_core::listing::{ListFacet, ListQuery, build_list};
    use teraclaw_core::{Backend, SessionState};

    use super::{DEMO_PROJECTS, DemoBackend, PER_PROJECT};

    #[test]
    fn demo_has_every_state_and_projects() {
        let d = DemoBackend::new(true);
        let sessions = d.list_sessions().unwrap();
        assert_eq!(sessions.len(), DEMO_PROJECTS.len() * PER_PROJECT + 50);
        let running: HashSet<_> = d.running_sessions().unwrap().into_iter().collect();
        let store = d.project_store(Path::new("/nonexistent-teraclaw-demo"));
        let rows = build_rows(sessions, Some(&running), &d.live_states(), &store);
        for s in SessionState::ALL {
            assert!(rows.iter().any(|r| r.state == s), "{s:?} is missing");
        }
        let v = build_list(&rows, &[], &ListQuery::default());
        assert_eq!(v.facet_counts.all, 3_030);
        assert_eq!(v.overview.hidden_empty, 20);
        assert!(v.facet_counts.get(ListFacet::AwaitingApproval) > 0);
        assert_eq!(
            v.overview.by_project.get("家計簿アプリ").map(|c| c.total),
            Some(PER_PROJECT)
        );
    }
}
