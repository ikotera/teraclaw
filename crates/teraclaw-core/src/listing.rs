//! セッション管理（GUI の B）の一覧の組み立て: 区分（すべて・動作中・承認待ち・エラー・アーカイブ）、
//! 検索、並べ替え、プロジェクト順の見出し、区分ごとの件数。GUI に依存しない。

use serde::{Deserialize, Serialize};

use crate::aggregate::{Overview, SessionRow, SortOrder, StateCounts, cmp_rows};
use crate::model::Session;
use crate::state::SessionState;

/// 一覧の区分（絞り込み）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListFacet {
    /// アーカイブ以外のすべて。
    #[default]
    All,
    Running,
    AwaitingApproval,
    Error,
    /// アーカイブした会話だけ。
    Archived,
}

impl ListFacet {
    /// 画面の並び順。
    pub const ALL: [ListFacet; 5] = [
        ListFacet::All,
        ListFacet::Running,
        ListFacet::AwaitingApproval,
        ListFacet::Error,
        ListFacet::Archived,
    ];

    /// 狭い場所（A のタイル・B の区分のボタン）用の短い表示。
    pub fn short_label(self) -> &'static str {
        match self {
            ListFacet::AwaitingApproval => "Approval",
            other => other.label(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ListFacet::All => "All",
            ListFacet::Running => "Running",
            ListFacet::AwaitingApproval => "Needs Approval",
            ListFacet::Error => "Error",
            ListFacet::Archived => "Archived",
        }
    }

    /// 文字列（環境変数・保存の形）から読む。
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "all" => ListFacet::All,
            "running" => ListFacet::Running,
            "approval" | "awaiting_approval" => ListFacet::AwaitingApproval,
            "error" => ListFacet::Error,
            "archived" | "archive" => ListFacet::Archived,
            _ => return None,
        })
    }

    /// 区分に入るか（`archived` はその行がアーカイブ済みか）。
    pub fn admits(self, state: SessionState, archived: bool) -> bool {
        match self {
            ListFacet::Archived => archived,
            _ if archived => false,
            ListFacet::All => true,
            ListFacet::Running => state == SessionState::Running,
            ListFacet::AwaitingApproval => state == SessionState::AwaitingApproval,
            ListFacet::Error => state == SessionState::Error,
        }
    }
}

/// 一覧の条件。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListQuery {
    pub facet: ListFacet,
    pub sort: SortOrder,
    /// 題名・プロジェクト名・ID の部分一致（大文字小文字を区別しない）。空なら絞らない。
    pub text: String,
    /// 空の会話（発言 0 件で動いていない）も出すか。
    pub include_empty: bool,
}

/// 一覧の1項目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListItem {
    /// プロジェクト順のときの見出し（プロジェクト名と、その下に並ぶ行の数）。
    Header { label: String, count: usize },
    /// 行（`rows` の添字）。
    Row(usize),
}

/// 区分ごとの件数（空の会話を除く）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FacetCounts {
    pub all: usize,
    pub running: usize,
    pub awaiting_approval: usize,
    pub error: usize,
    pub archived: usize,
}

impl FacetCounts {
    pub fn get(&self, facet: ListFacet) -> usize {
        match facet {
            ListFacet::All => self.all,
            ListFacet::Running => self.running,
            ListFacet::AwaitingApproval => self.awaiting_approval,
            ListFacet::Error => self.error,
            ListFacet::Archived => self.archived,
        }
    }
}

/// 組み立てた一覧。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListView {
    pub items: Vec<ListItem>,
    /// 見出しを除いた行の数。
    pub row_count: usize,
    pub facet_counts: FacetCounts,
    /// アーカイブ以外の件数（A オーバービュー）。
    pub overview: Overview,
}

impl ListView {
    /// 行の添字 → 一覧の位置。
    pub fn position_of(&self, row_index: usize) -> Option<usize> {
        self.items
            .iter()
            .position(|i| *i == ListItem::Row(row_index))
    }

    /// `from`（一覧の位置）から `step` だけ動いた先の行の位置。見出しは飛ばす。
    /// `from` が `None` なら最初（`step > 0`）か最後の行。端では止まる。
    pub fn step_row(&self, from: Option<usize>, step: isize) -> Option<usize> {
        let rows: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| matches!(it, ListItem::Row(_)))
            .map(|(pos, _)| pos)
            .collect();
        if rows.is_empty() {
            return None;
        }
        let Some(from) = from else {
            return if step >= 0 { rows.first() } else { rows.last() }.copied();
        };
        // from 以下で一番近い行の順位
        let rank = rows.iter().rposition(|&p| p <= from);
        let target = match rank {
            Some(r) => r as isize + step,
            None => {
                if step > 0 {
                    step - 1
                } else {
                    0
                }
            }
        };
        let last = rows.len() as isize - 1;
        rows.get(target.clamp(0, last) as usize).copied()
    }
}

/// 一覧の表示名: 題名が無ければ ID の先頭 8 文字（文字単位で切る）。
pub fn short_title(session: &Session) -> String {
    match session.title.as_deref().map(str::trim) {
        Some(t) if !t.is_empty() => t.to_owned(),
        _ => session.id.as_str().chars().take(8).collect(),
    }
}

fn matches_text(row: &SessionRow, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let hay = [
        row.session.title.as_deref().unwrap_or(""),
        row.project_label(),
        row.session.id.as_str(),
    ];
    hay.iter().any(|h| h.to_lowercase().contains(needle))
}

/// 一覧を組み立てる。`archived[i]` は `rows[i]` がアーカイブ済みか（長さが違えば足りない分は偽）。
pub fn build_list(rows: &[SessionRow], archived: &[bool], q: &ListQuery) -> ListView {
    let is_archived = |i: usize| archived.get(i).copied().unwrap_or(false);
    let needle = q.text.trim().to_lowercase();
    let mut counts = FacetCounts::default();
    let mut overview = Overview::default();
    let mut picked: Vec<usize> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let arch = is_archived(i);
        if !q.include_empty && row.is_empty_idle() {
            if !arch {
                overview.hidden_empty += 1;
            }
            continue;
        }
        if arch {
            counts.archived += 1;
        } else {
            counts.all += 1;
            match row.state {
                SessionState::Running => counts.running += 1,
                SessionState::AwaitingApproval => counts.awaiting_approval += 1,
                SessionState::Error => counts.error += 1,
                _ => {}
            }
            overview.total.add(row.state);
            overview
                .by_project
                .entry(row.project_label().to_owned())
                .or_insert_with(StateCounts::default)
                .add(row.state);
        }
        if q.facet.admits(row.state, arch) && matches_text(row, &needle) {
            picked.push(i);
        }
    }
    picked.sort_by(|&a, &b| {
        let (Some(ra), Some(rb)) = (rows.get(a), rows.get(b)) else {
            return std::cmp::Ordering::Equal;
        };
        cmp_rows(q.sort, ra, rb)
    });
    let row_count = picked.len();
    let mut items = Vec::with_capacity(row_count + 8);
    match q.sort {
        SortOrder::Updated => items.extend(picked.into_iter().map(ListItem::Row)),
        SortOrder::Project => {
            let mut current: Option<(String, usize)> = None; // (見出し, items の中の見出しの位置)
            for i in picked {
                let label = rows
                    .get(i)
                    .map(|r| r.project_label().to_owned())
                    .unwrap_or_default();
                let same = current.as_ref().is_some_and(|(l, _)| *l == label);
                if !same {
                    items.push(ListItem::Header {
                        label: label.clone(),
                        count: 0,
                    });
                    current = Some((label, items.len() - 1));
                }
                if let Some((_, h)) = &current
                    && let Some(ListItem::Header { count, .. }) = items.get_mut(*h)
                {
                    *count += 1;
                }
                items.push(ListItem::Row(i));
            }
        }
    }
    ListView {
        items,
        row_count,
        facet_counts: counts,
        overview,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{ListFacet, ListItem, ListQuery, build_list, short_title};
    use crate::aggregate::{SessionRow, SortOrder};
    use crate::model::{Session, SessionId};
    use crate::state::SessionState;
    use crate::time::Timestamp;

    fn row(
        id: &str,
        title: Option<&str>,
        project: Option<&str>,
        state: SessionState,
        minute: i64,
        count: u64,
    ) -> SessionRow {
        SessionRow {
            session: Session {
                id: SessionId::new(id),
                backend: "fake".into(),
                title: title.map(str::to_owned),
                agent: None,
                created_at: None,
                updated_at: Some(Timestamp::from_unix_micros(minute * 60_000_000)),
                message_count: count,
                model: None,
                tokens: None,
            },
            project: project.map(str::to_owned),
            state,
        }
    }

    fn rows() -> Vec<SessionRow> {
        use SessionState::*;
        vec![
            row("a1", Some("設計の相談"), Some("teraclaw"), Running, 10, 4),
            row(
                "b2",
                Some("Bug fix"),
                Some("zeroclaw"),
                AwaitingApproval,
                30,
                2,
            ),
            row("c3", None, None, Error, 20, 3),
            row("d4", Some("古い話"), Some("teraclaw"), Completed, 5, 8),
            row("e5", Some("空"), Some("teraclaw"), Idle, 50, 0),
            row("f6", Some("片付け済み"), Some("zeroclaw"), Idle, 40, 1),
        ]
    }

    fn ids(rows: &[SessionRow], items: &[ListItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                ListItem::Header { label, count } => format!("[{label}:{count}]"),
                ListItem::Row(r) => rows[*r].session.id.to_string(),
            })
            .collect()
    }

    #[test]
    fn facets_counts_and_empty_rows() {
        let rows = rows();
        let archived = [false, false, false, false, false, true];
        let q = ListQuery::default();
        let v = build_list(&rows, &archived, &q);
        // 更新順（新しい順）。空の e5 とアーカイブの f6 は出ない
        assert_eq!(ids(&rows, &v.items), ["b2", "c3", "a1", "d4"]);
        assert_eq!(v.row_count, 4);
        assert_eq!(v.facet_counts.all, 4);
        assert_eq!(v.facet_counts.get(ListFacet::Running), 1);
        assert_eq!(v.facet_counts.get(ListFacet::AwaitingApproval), 1);
        assert_eq!(v.facet_counts.get(ListFacet::Error), 1);
        assert_eq!(v.facet_counts.get(ListFacet::Archived), 1);
        assert_eq!(v.overview.total.total, 4);
        assert_eq!(v.overview.total.attention(), 3);
        assert_eq!(v.overview.hidden_empty, 1);

        let only = |facet| {
            let v = build_list(
                &rows,
                &archived,
                &ListQuery {
                    facet,
                    ..ListQuery::default()
                },
            );
            ids(&rows, &v.items)
        };
        assert_eq!(only(ListFacet::Running), ["a1"]);
        assert_eq!(only(ListFacet::AwaitingApproval), ["b2"]);
        assert_eq!(only(ListFacet::Error), ["c3"]);
        assert_eq!(only(ListFacet::Archived), ["f6"]);

        let with_empty = build_list(
            &rows,
            &archived,
            &ListQuery {
                include_empty: true,
                ..ListQuery::default()
            },
        );
        assert_eq!(ids(&rows, &with_empty.items)[0], "e5");
    }

    #[test]
    fn project_order_has_headers_with_counts() {
        let rows = rows();
        let q = ListQuery {
            sort: SortOrder::Project,
            ..ListQuery::default()
        };
        let v = build_list(&rows, &[], &q);
        assert_eq!(
            ids(&rows, &v.items),
            [
                "[teraclaw:2]",
                "a1",
                "d4",
                "[zeroclaw:2]",
                "f6",
                "b2",
                "[Unassigned:1]",
                "c3"
            ]
        );
        assert_eq!(v.row_count, 5);
        assert_eq!(v.position_of(2), Some(7));
        // 見出しを飛ばして上下に動く
        assert_eq!(v.step_row(None, 1), Some(1));
        assert_eq!(v.step_row(None, -1), Some(7));
        assert_eq!(v.step_row(Some(2), 1), Some(4));
        assert_eq!(v.step_row(Some(4), -1), Some(2));
        assert_eq!(v.step_row(Some(7), 1), Some(7), "最後で止まる");
        assert_eq!(v.step_row(Some(1), -1), Some(1), "最初で止まる");
        assert_eq!(
            v.step_row(Some(0), 1),
            Some(1),
            "見出しの位置からは直後の行"
        );
        assert_eq!(v.step_row(Some(3), 1), Some(4));
    }

    #[test]
    fn search_matches_title_project_and_id() {
        let rows = rows();
        let find = |text: &str| {
            let v = build_list(
                &rows,
                &[],
                &ListQuery {
                    text: text.into(),
                    ..ListQuery::default()
                },
            );
            let mut got = ids(&rows, &v.items);
            got.sort();
            got
        };
        assert_eq!(find("相談"), ["a1"]);
        assert_eq!(find("ZEROCLAW"), ["b2", "f6"]);
        assert_eq!(find("bug"), ["b2"]);
        assert_eq!(find("c3"), ["c3"]);
        assert_eq!(find("Unassigned"), ["c3"]);
        assert_eq!(find("  "), ["a1", "b2", "c3", "d4", "f6"]);
        assert!(find("見つからない").is_empty());
    }

    #[test]
    fn titles_fall_back_to_id_prefix_by_chars() {
        let mut r = rows().remove(2).session;
        r.id = SessionId::new("会話ID日本語の長いID-xyz");
        assert_eq!(short_title(&r), "会話ID日本語の");
        r.title = Some("  ".into());
        assert_eq!(short_title(&r), "会話ID日本語の");
        r.title = Some("題".into());
        assert_eq!(short_title(&r), "題");
    }

    #[test]
    fn facet_parse() {
        for f in ListFacet::ALL {
            let s = serde_json::to_string(&f).unwrap();
            assert_eq!(ListFacet::parse(s.trim_matches('"')), Some(f));
        }
        assert_eq!(
            ListFacet::parse("approval"),
            Some(ListFacet::AwaitingApproval)
        );
        assert_eq!(ListFacet::parse("x"), None);
    }
}
