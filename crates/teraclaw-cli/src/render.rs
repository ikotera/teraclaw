//! 表の組み立て（端末の表示幅を考えて桁をそろえる）。

use teraclaw_core::aggregate::{Overview, SessionRow};
use teraclaw_core::project::Project;
use teraclaw_core::{Capabilities, SessionState};

/// 端末での表示幅（全角の文字は 2）。記号（▶◆ など）は 1 とみなす。
pub fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

fn char_width(c: char) -> usize {
    let u = u32::from(c);
    let wide = matches!(u,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD);
    if c.is_control() {
        0
    } else if wide {
        2
    } else {
        1
    }
}

fn pad(s: &str, width: usize) -> String {
    let w = display_width(s);
    let mut out = s.to_owned();
    out.extend(std::iter::repeat_n(' ', width.saturating_sub(w)));
    out
}

/// 表を組み立てる（各行の末尾の空白は削る）。
pub fn table(header: &[&str], rows: &[Vec<String>]) -> String {
    let cols = header.len();
    let mut widths: Vec<usize> = header.iter().map(|h| display_width(h)).collect();
    for r in rows {
        for (i, cell) in r.iter().enumerate().take(cols) {
            widths[i] = widths[i].max(display_width(cell));
        }
    }
    let line = |cells: Vec<&str>| -> String {
        let s: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| pad(c, widths[i]))
            .collect();
        s.join("  ").trim_end().to_owned()
    };
    let mut out = vec![line(header.to_vec())];
    for r in rows {
        out.push(line(r.iter().map(String::as_str).collect()));
    }
    out.join("\n")
}

/// 会話の一覧の表。
pub fn sessions_table(rows: &[SessionRow]) -> String {
    let body: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                format!("{} {}", r.state.symbol(), r.state.label()),
                r.project_label().to_owned(),
                r.session
                    .updated_at
                    .map(|t| t.format_short_utc())
                    .unwrap_or_else(|| "-".into()),
                r.session.message_count.to_string(),
                r.session.agent.clone().unwrap_or_else(|| "-".into()),
                r.session.display_title().to_owned(),
            ]
        })
        .collect();
    table(
        &[
            "State",
            "Project",
            "Updated (UTC)",
            "Msgs",
            "Agent",
            "Session",
        ],
        &body,
    )
}

/// 件数の1行（例 “Running 1 / Needs Approval 0 / Error 0 (5 total, excluding 3 empty)”）。
pub fn counts_line(ov: &Overview) -> String {
    let c = &ov.total;
    let mut s = format!(
        "{} {} / {} {} / {} {} ({} total",
        SessionState::Running.label(),
        c.running,
        SessionState::AwaitingApproval.label(),
        c.awaiting_approval,
        SessionState::Error.label(),
        c.error,
        c.total
    );
    if ov.hidden_empty > 0 {
        s.push_str(&format!(", excluding {} empty", ov.hidden_empty));
    }
    s.push(')');
    s
}

/// プロジェクトごとの件数の表。
pub fn projects_overview(ov: &Overview) -> String {
    let body: Vec<Vec<String>> = ov
        .by_project
        .iter()
        .map(|(name, c)| {
            vec![
                name.clone(),
                c.running.to_string(),
                c.awaiting_approval.to_string(),
                c.error.to_string(),
                c.total.to_string(),
            ]
        })
        .collect();
    table(
        &["Project", "Running", "Needs Approval", "Error", "Total"],
        &body,
    )
}

/// プロジェクトの一覧の表。
pub fn projects_table(projects: &[Project], counts: &[usize]) -> String {
    let body: Vec<Vec<String>> = projects
        .iter()
        .zip(counts.iter().chain(std::iter::repeat(&0)))
        .map(|(p, n)| {
            vec![
                p.name.clone(),
                n.to_string(),
                p.folder.display().to_string(),
            ]
        })
        .collect();
    table(&["Name", "Sessions", "Folder"], &body)
}

/// 機能の一覧（対応・一部・未対応と、その注記）。
pub fn capabilities_table(caps: &Capabilities) -> String {
    let body: Vec<Vec<String>> = caps
        .iter_all()
        .map(|(f, s)| {
            vec![
                f.label().to_owned(),
                s.label().to_owned(),
                s.note().unwrap_or("").to_owned(),
            ]
        })
        .collect();
    table(&["Feature", "Support", "Notes"], &body)
}

#[cfg(test)]
mod tests {
    use super::{display_width, table};

    #[test]
    fn widths() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("未分類"), 6);
        assert_eq!(display_width("▶ 動作中"), 8);
        assert_eq!(display_width("ｱ"), 1);
    }

    #[test]
    fn columns_align_with_wide_chars() {
        let t = table(
            &["状態", "名"],
            &[
                vec!["承認待ち".into(), "a".into()],
                vec!["ok".into(), "b".into()],
            ],
        );
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "状態      名");
        assert_eq!(lines[1], "承認待ち  a");
        assert_eq!(lines[2], "ok        b");
    }
}
