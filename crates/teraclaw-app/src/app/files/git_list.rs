//! F の Git タブの描画（S4b）: ブランチと上流との差、変更の一覧（衝突・変更・未追跡の 3 つの区分。
//! 状態の印は色と文字の両方で区別する）、件数。一覧は見えている行だけ描く（`uniform_list`）。

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_files::git::{Change, GitError, Status, StatusEntry};

use super::{FilesPanel, TREE_ROW_H, placeholder_owned};
use crate::app::chrome::{TEXT, TEXT_SMALL, placeholder};

/// 一覧の 1 行。
#[derive(Clone, Debug)]
pub enum GitRow {
    /// 区分の見出し（名前と件数）。
    Header(&'static str, usize),
    Entry(StatusEntry),
}

/// 状態から一覧の行を作る（衝突 → 変更 → 未追跡。各区分の中はパスの順）。
pub(super) fn build_rows(st: &Status) -> Vec<GitRow> {
    let mut conflicts: Vec<&StatusEntry> = Vec::new();
    let mut changes: Vec<&StatusEntry> = Vec::new();
    let mut untracked: Vec<&StatusEntry> = Vec::new();
    for e in &st.entries {
        match e.change {
            Change::Conflicted => conflicts.push(e),
            Change::Untracked => untracked.push(e),
            _ => changes.push(e),
        }
    }
    let mut rows = Vec::with_capacity(st.entries.len() + 3);
    for (title, mut list) in [
        ("Conflicts", conflicts),
        ("Changes", changes),
        ("Untracked", untracked),
    ] {
        if list.is_empty() {
            continue;
        }
        list.sort_by(|a, b| a.path.cmp(&b.path));
        rows.push(GitRow::Header(title, list.len()));
        rows.extend(list.into_iter().cloned().map(GitRow::Entry));
    }
    rows
}

/// 状態の印の色（文字でも区別するので、色は補助）。
fn mark_color(change: Change, cx: &App) -> Hsla {
    let t = cx.theme();
    match change {
        Change::Modified | Change::TypeChanged => t.warning,
        Change::Added | Change::Untracked => t.success,
        Change::Deleted | Change::Conflicted => t.danger,
        Change::Renamed | Change::Copied => t.info,
    }
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn parent_label(p: &Path) -> String {
    p.parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl FilesPanel {
    fn render_git_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(v) = self.active_view() else {
            return div().h(px(TREE_ROW_H)).into_any_element();
        };
        let Some(row) = v.git.rows.get(ix) else {
            return div().h(px(TREE_ROW_H)).into_any_element();
        };
        match row {
            GitRow::Header(title, n) => h_flex()
                .id(("git-header", ix))
                .h(px(TREE_ROW_H))
                .w_full()
                .px_2()
                .gap_1()
                .items_center()
                .text_size(px(TEXT_SMALL))
                .text_color(t.muted_foreground)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(*title))
                .child(div().child(format!("{n}")))
                .into_any_element(),
            GitRow::Entry(e) => {
                let selected = v.git.selected.as_deref() == Some(e.path.as_path());
                let color = mark_color(e.change, cx);
                let name = file_name(&e.path);
                let dir = parent_label(&e.path);
                let deleted = e.change == Change::Deleted;
                h_flex()
                    .id(("git-row", ix))
                    .h(px(TREE_ROW_H))
                    .w_full()
                    .pl_2()
                    .pr_2()
                    .gap_1p5()
                    .items_center()
                    .text_size(px(TEXT))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(t.list_active))
                    .when(!selected, |d| d.hover(|s| s.bg(t.list_hover)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.click_git_row(ix, window, cx)
                    }))
                    .child(
                        // 状態の印: 文字＋色（色だけに頼らない。R-034 と同じ考え方）
                        div()
                            .flex_none()
                            .w(px(16.))
                            .h(px(16.))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(color.opacity(0.16))
                            .text_color(color)
                            .text_size(px(TEXT_SMALL))
                            .font_weight(FontWeight::BOLD)
                            .child(e.change.mark()),
                    )
                    .child(
                        // 狭い区画では名前も縮める（「staged」の印を押し出さない）
                        div()
                            .min_w_0()
                            .max_w(relative(0.7))
                            .truncate()
                            .text_color(if deleted {
                                t.muted_foreground
                            } else {
                                t.foreground
                            })
                            .when(deleted, |d| d.line_through())
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_SMALL))
                            .text_color(t.muted_foreground)
                            .child(match &e.orig_path {
                                Some(o) => format!("← {}", o.display()),
                                None => dir,
                            }),
                    )
                    .when(e.staged() && e.worktree == '.', |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(TEXT_SMALL - 1.0))
                                .text_color(t.muted_foreground)
                                .child("staged"),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn render_branch_bar(&self, st: &Status, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let b = &st.branch;
        let n = st.total();
        h_flex()
            .h(px(26.))
            .flex_none()
            .w_full()
            .px_2()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(t.border)
            .text_size(px(TEXT_SMALL + 1.0))
            .child(
                svg()
                    .path("icons/git-branch.svg")
                    .size(px(13.))
                    .flex_none()
                    .text_color(t.muted_foreground),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(t.foreground)
                    .child(b.label()),
            )
            .when(b.upstream.is_some(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_color(t.muted_foreground)
                        .child(format!("↑{} ↓{}", b.ahead, b.behind)),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.muted_foreground)
                    .child(match n {
                        0 => "No changes".to_owned(),
                        1 => "1 change".to_owned(),
                        n => format!("{n} changes"),
                    }),
            )
    }

    pub(super) fn render_git(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(v) = self.active_view() else {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(placeholder(
                    "No folder open",
                    "Open a folder to see its Git changes.",
                    cx,
                ))
                .into_any_element();
        };
        let g = &v.git;
        if let Some(e) = &g.error {
            let title = match e {
                GitError::NotInstalled => "Git is not available",
                _ => "Cannot read the Git status",
            };
            return placeholder_owned(title, e.to_string(), cx).into_any_element();
        }
        if !g.detected {
            return placeholder("Loading…", "", cx).into_any_element();
        }
        if g.info.is_none() {
            return placeholder(
                "Not a Git repository",
                "This folder is not inside a Git repository.",
                cx,
            )
            .into_any_element();
        }
        let Some(st) = &g.status else {
            return placeholder("Loading…", "", cx).into_any_element();
        };
        let bar = self.render_branch_bar(st, cx);
        let body: AnyElement = if g.rows.is_empty() {
            placeholder("No changes", "The working tree matches HEAD.", cx).into_any_element()
        } else {
            uniform_list(
                "git-list",
                g.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                    range
                        .map(|ix| this.render_git_row(ix, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&g.scroll)
            .flex_1()
            .min_h_0()
            .into_any_element()
        };
        let t = cx.theme().clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .child(bar)
            .child(body)
            .when(st.omitted > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px_2()
                        .py_1()
                        .text_size(px(TEXT_SMALL))
                        .text_color(t.muted_foreground)
                        .child(format!("{} more changes are not listed.", st.omitted)),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{GitRow, build_rows};
    use teraclaw_files::git::parse_status;

    #[test]
    fn rows_are_grouped_and_sorted() {
        let st = parse_status(
            b"# branch.head main\0? z.txt\0\
1 .M N... 100644 100644 100644 a b src/b.rs\0\
u UU N... 100644 100644 100644 100644 a b c c.rs\0\
1 .M N... 100644 100644 100644 a b a.rs\0? a.txt\0",
        );
        let rows = build_rows(&st);
        let shape: Vec<String> = rows
            .iter()
            .map(|r| match r {
                GitRow::Header(t, n) => format!("{t}:{n}"),
                GitRow::Entry(e) => format!("{}{}", e.change.mark(), e.path.display()),
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                "Conflicts:1",
                "Uc.rs",
                "Changes:2",
                "Ma.rs",
                "Msrc/b.rs",
                "Untracked:2",
                "?a.txt",
                "?z.txt"
            ]
        );
    }
}
