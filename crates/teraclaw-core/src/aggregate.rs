//! 全プロジェクトの会話の一覧（行の組み立て・絞り込み・並べ替え・件数の集計）。

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::backend::{Backend, BackendError};
use crate::model::{Session, SessionId};
use crate::project::{ProjectStore, UNASSIGNED_LABEL};
use crate::state::{LiveState, SessionState, effective_state};

/// 一覧の1行。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionRow {
    pub session: Session,
    /// プロジェクトの名前（未分類は `None`）。
    pub project: Option<String>,
    pub state: SessionState,
}

impl SessionRow {
    /// 表示用のプロジェクト名（未分類は「未分類」）。
    pub fn project_label(&self) -> &str {
        self.project.as_deref().unwrap_or(UNASSIGNED_LABEL)
    }

    /// 一覧から除く空の会話か（発言 0 件で、動いてもいない）。
    pub fn is_empty_idle(&self) -> bool {
        self.session.is_empty() && self.state == SessionState::Idle
    }
}

/// 並べ替えの順。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    /// 更新時刻の新しい順。
    #[default]
    Updated,
    /// プロジェクト名の順（未分類は最後）、同じプロジェクトの中は更新時刻の新しい順。
    Project,
}

impl SortOrder {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "updated" => Some(SortOrder::Updated),
            "project" => Some(SortOrder::Project),
            _ => None,
        }
    }
}

/// プロジェクトでの絞り込み。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectFilter {
    Named(String),
    Unassigned,
}

/// 一覧の絞り込み。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowFilter {
    pub project: Option<ProjectFilter>,
    /// 空なら全部の状態。
    pub states: Vec<SessionState>,
    /// 空の会話（発言 0 件）も出すか。
    pub include_empty: bool,
    /// 題名・ID・エージェント名に含まれる文字（大文字小文字を区別しない）。
    pub text: Option<String>,
}

impl RowFilter {
    pub fn matches(&self, row: &SessionRow) -> bool {
        if !self.include_empty && row.is_empty_idle() {
            return false;
        }
        match &self.project {
            Some(ProjectFilter::Named(name)) if row.project.as_deref() != Some(name.as_str()) => {
                return false;
            }
            Some(ProjectFilter::Unassigned) if row.project.is_some() => return false,
            _ => {}
        }
        if !self.states.is_empty() && !self.states.contains(&row.state) {
            return false;
        }
        if let Some(text) = self
            .text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            let needle = text.to_lowercase();
            let hay = [
                row.session.title.as_deref(),
                Some(row.session.id.as_str()),
                row.session.agent.as_deref(),
                row.project.as_deref(),
            ];
            if !hay
                .iter()
                .flatten()
                .any(|h| h.to_lowercase().contains(&needle))
            {
                return false;
            }
        }
        true
    }
}

/// 会話の一覧から行を作る。
///
/// - `running`: gateway に問い合わせた動作中の会話（問い合わせられなければ `None`）
/// - `live`: 接続中の会話の状態
pub fn build_rows(
    sessions: Vec<Session>,
    running: Option<&HashSet<SessionId>>,
    live: &HashMap<SessionId, LiveState>,
    store: &ProjectStore,
) -> Vec<SessionRow> {
    let index = store.assignment_index();
    sessions
        .into_iter()
        .map(|session| {
            let remote = running.map(|r| r.contains(&session.id));
            let state = effective_state(live.get(&session.id), remote);
            let project = index
                .get(&(session.backend.as_str(), session.id.as_str()))
                .map(|p| (*p).to_owned());
            SessionRow {
                session,
                project,
                state,
            }
        })
        .collect()
}

/// 絞り込む。
pub fn filter_rows(rows: Vec<SessionRow>, filter: &RowFilter) -> Vec<SessionRow> {
    rows.into_iter().filter(|r| filter.matches(r)).collect()
}

pub(crate) fn cmp_updated_desc(a: &SessionRow, b: &SessionRow) -> Ordering {
    // 時刻の無いものは最後。同じ時刻なら ID で安定させる
    let ka = a.session.updated_at.or(a.session.created_at);
    let kb = b.session.updated_at.or(b.session.created_at);
    match (ka, kb) {
        (Some(x), Some(y)) => y.cmp(&x),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
    .then_with(|| a.session.id.cmp(&b.session.id))
}

/// 2 行の順序（`order` の並べ方）。
pub fn cmp_rows(order: SortOrder, a: &SessionRow, b: &SessionRow) -> Ordering {
    match order {
        SortOrder::Updated => cmp_updated_desc(a, b),
        SortOrder::Project => {
            let pa = a.project.as_deref();
            let pb = b.project.as_deref();
            match (pa, pb) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            }
            .then_with(|| cmp_updated_desc(a, b))
        }
    }
}

/// 並べ替える（安定）。
pub fn sort_rows(rows: &mut [SessionRow], order: SortOrder) {
    rows.sort_by(|a, b| cmp_rows(order, a, b));
}

/// 状態ごとの件数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateCounts {
    pub running: usize,
    pub awaiting_approval: usize,
    pub error: usize,
    pub completed: usize,
    pub aborted: usize,
    pub idle: usize,
    pub total: usize,
}

impl StateCounts {
    pub fn add(&mut self, state: SessionState) {
        self.total += 1;
        match state {
            SessionState::Running => self.running += 1,
            SessionState::AwaitingApproval => self.awaiting_approval += 1,
            SessionState::Error => self.error += 1,
            SessionState::Completed => self.completed += 1,
            SessionState::Aborted => self.aborted += 1,
            SessionState::Idle => self.idle += 1,
        }
    }

    pub fn get(&self, state: SessionState) -> usize {
        match state {
            SessionState::Running => self.running,
            SessionState::AwaitingApproval => self.awaiting_approval,
            SessionState::Error => self.error,
            SessionState::Completed => self.completed,
            SessionState::Aborted => self.aborted,
            SessionState::Idle => self.idle,
        }
    }

    /// 目を向けるべき件数（動作中・承認待ち・エラー）。
    pub fn attention(&self) -> usize {
        self.running + self.awaiting_approval + self.error
    }
}

/// 全プロジェクトの件数（A オーバービュー・B サイドバーの印の元）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overview {
    pub total: StateCounts,
    /// プロジェクトごと（キーはプロジェクト名、未分類は「未分類」）。
    pub by_project: BTreeMap<String, StateCounts>,
    /// 一覧から除いた空の会話の数。
    pub hidden_empty: usize,
}

/// 件数を数える。`rows` は絞り込み前（空の会話を含む）でもよい。`include_empty` が偽なら
/// 空の会話は数えず `hidden_empty` に入れる。
pub fn summarize(rows: &[SessionRow], include_empty: bool) -> Overview {
    let mut ov = Overview::default();
    for row in rows {
        if !include_empty && row.is_empty_idle() {
            ov.hidden_empty += 1;
            continue;
        }
        ov.total.add(row.state);
        ov.by_project
            .entry(row.project_label().to_owned())
            .or_default()
            .add(row.state);
    }
    ov
}

/// バックエンドに問い合わせて行を作る（一覧＋動作中）。動作中を問い合わせられない gateway
/// では `running` を使わない。
pub fn collect_rows(
    backend: &dyn Backend,
    store: &ProjectStore,
    live: &HashMap<SessionId, LiveState>,
) -> Result<Vec<SessionRow>, BackendError> {
    let sessions = backend.list_sessions()?;
    let running = match backend.running_sessions() {
        Ok(ids) => Some(ids.into_iter().collect::<HashSet<_>>()),
        Err(BackendError::Unsupported(_)) => None,
        Err(e) => return Err(e),
    };
    Ok(build_rows(sessions, running.as_ref(), live, store))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::Path;

    use super::{
        ProjectFilter, RowFilter, SortOrder, build_rows, collect_rows, filter_rows, sort_rows,
        summarize,
    };
    use crate::backend::{Backend, BackendError};
    use crate::capability::{Capabilities, Feature};
    use crate::event::BackendEvent;
    use crate::model::{ApprovalRequest, BackendInfo, Session, SessionId};
    use crate::project::ProjectStore;
    use crate::state::{LiveState, SessionState};
    use crate::time::Timestamp;

    fn session(id: &str, updated: &str, count: u64) -> Session {
        Session {
            id: SessionId::new(id),
            backend: "fake".into(),
            title: Some(format!("title-{id}")),
            agent: Some("main".into()),
            created_at: None,
            updated_at: Timestamp::parse_rfc3339(updated),
            message_count: count,
            model: None,
            tokens: None,
        }
    }

    fn store() -> ProjectStore {
        let mut s = ProjectStore::empty(Path::new("/nonexistent-teraclaw-test"));
        s.add_project("beta", Path::new("/p/beta")).unwrap();
        s.add_project("alpha", Path::new("/p/alpha")).unwrap();
        s.assign("fake", "a", "beta").unwrap();
        s.assign("fake", "b", "alpha").unwrap();
        s.assign("fake", "c", "beta").unwrap();
        s
    }

    fn sessions() -> Vec<Session> {
        vec![
            session("a", "2026-12-08T10:00:00Z", 4),
            session("b", "2026-12-08T12:00:00Z", 2),
            session("c", "2026-12-08T11:00:00Z", 6),
            session("d", "2026-12-08T13:00:00Z", 2),
            session("empty", "2026-12-08T14:00:00Z", 0),
        ]
    }

    fn live() -> HashMap<SessionId, LiveState> {
        let waiting = LiveState::from_events(&[
            BackendEvent::RequestSent {
                content: "x".into(),
            },
            BackendEvent::ApprovalRequested(ApprovalRequest {
                request_id: "r".into(),
                tool: "shell".into(),
                summary: "ls".into(),
                arguments: None,
                arguments_truncated: false,
                timeout_secs: None,
            }),
        ]);
        let failed = LiveState::from_events(&[BackendEvent::Error {
            code: None,
            message: "boom".into(),
        }]);
        HashMap::from([
            (SessionId::new("a"), waiting),
            (SessionId::new("d"), failed),
        ])
    }

    #[test]
    fn rows_states_and_projects() {
        let running: HashSet<SessionId> = [SessionId::new("c")].into();
        let rows = build_rows(sessions(), Some(&running), &live(), &store());
        let by_id = |id: &str| rows.iter().find(|r| r.session.id.as_str() == id).unwrap();
        assert_eq!(by_id("a").state, SessionState::AwaitingApproval);
        assert_eq!(by_id("b").state, SessionState::Idle);
        assert_eq!(by_id("c").state, SessionState::Running);
        assert_eq!(by_id("d").state, SessionState::Error);
        assert_eq!(by_id("a").project.as_deref(), Some("beta"));
        assert_eq!(by_id("d").project_label(), "Unassigned");

        let ov = summarize(&rows, false);
        assert_eq!(ov.total.total, 4);
        assert_eq!(ov.hidden_empty, 1);
        assert_eq!(
            (ov.total.running, ov.total.awaiting_approval, ov.total.error),
            (1, 1, 1)
        );
        assert_eq!(ov.total.attention(), 3);
        assert_eq!(ov.by_project.get("beta").map(|c| c.total), Some(2));
        assert_eq!(ov.by_project.get("Unassigned").map(|c| c.error), Some(1));
        assert_eq!(summarize(&rows, true).total.total, 5);
    }

    #[test]
    fn sorting() {
        let mut rows = build_rows(sessions(), None, &HashMap::new(), &store());
        sort_rows(&mut rows, SortOrder::Updated);
        let ids: Vec<&str> = rows.iter().map(|r| r.session.id.as_str()).collect();
        assert_eq!(ids, ["empty", "d", "b", "c", "a"]);
        sort_rows(&mut rows, SortOrder::Project);
        let ids: Vec<&str> = rows.iter().map(|r| r.session.id.as_str()).collect();
        // alpha → beta（新しい順）→ 未分類（新しい順）
        assert_eq!(ids, ["b", "c", "a", "empty", "d"]);
    }

    #[test]
    fn filtering() {
        let rows = build_rows(sessions(), None, &live(), &store());
        let f = |filter: RowFilter| -> Vec<String> {
            let mut v: Vec<String> = filter_rows(rows.clone(), &filter)
                .into_iter()
                .map(|r| r.session.id.to_string())
                .collect();
            v.sort();
            v
        };
        assert_eq!(f(RowFilter::default()), ["a", "b", "c", "d"]);
        assert_eq!(
            f(RowFilter {
                include_empty: true,
                ..RowFilter::default()
            }),
            ["a", "b", "c", "d", "empty"]
        );
        assert_eq!(
            f(RowFilter {
                project: Some(ProjectFilter::Named("beta".into())),
                ..RowFilter::default()
            }),
            ["a", "c"]
        );
        assert_eq!(
            f(RowFilter {
                project: Some(ProjectFilter::Unassigned),
                ..RowFilter::default()
            }),
            ["d"]
        );
        assert_eq!(
            f(RowFilter {
                states: vec![SessionState::AwaitingApproval, SessionState::Error],
                ..RowFilter::default()
            }),
            ["a", "d"]
        );
        assert_eq!(
            f(RowFilter {
                text: Some("TITLE-B".into()),
                ..RowFilter::default()
            }),
            ["b"]
        );
    }

    /// 動作中を問い合わせられない gateway の偽物。
    struct Minimal;

    impl Backend for Minimal {
        fn kind(&self) -> &str {
            "fake"
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities::new().supported(Feature::SessionList)
        }
        fn info(&self) -> Result<BackendInfo, BackendError> {
            Err(BackendError::Unsupported(Feature::SessionList))
        }
        fn list_sessions(&self) -> Result<Vec<Session>, BackendError> {
            Ok(sessions())
        }
    }

    #[test]
    fn collect_with_minimal_backend() {
        let backend = Minimal;
        let rows = collect_rows(&backend, &store(), &HashMap::new()).unwrap();
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().all(|r| r.state == SessionState::Idle));
        assert!(matches!(
            backend.quota(),
            Err(BackendError::Unsupported(Feature::QuotaRemaining))
        ));
        assert!(matches!(
            backend.search("x"),
            Err(BackendError::Unsupported(Feature::FullTextSearch))
        ));
    }
}
