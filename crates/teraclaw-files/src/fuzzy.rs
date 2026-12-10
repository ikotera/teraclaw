//! ⌘P（ファイルを名前で開く。S4c）のあいまい一致: 打った文字が、相対パスの中にこの順で現れるか
//! （部分列）を調べ、点数を付ける。大文字と小文字は区別しない。
//!
//! 点数の考え方（Zed・VS Code のファイルの選び方に近づけた。推測を含む）:
//! - ファイル名の中で一致するほど高い（パスのフォルダの部分より名前を重く見る）
//! - 続けて一致する文字、語の頭（`/`・`_`・`-`・`.`・空白の後、小文字 → 大文字の境目）での一致が高い
//! - 短いパスが少し高い
//!
//! 依存を持たない（`nucleo-matcher` は MPL-2.0 のため使わない。S4-plan §7.5）。

/// 一致の結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i64,
    /// 一致した文字の位置（`path` の `char` の番号）。強調の表示に使う。
    pub positions: Vec<usize>,
}

fn is_boundary(prev: Option<char>, cur: char) -> bool {
    match prev {
        None => true,
        Some(p) => {
            matches!(p, '/' | '_' | '-' | '.' | ' ' | '\\')
                || (p.is_lowercase() && cur.is_uppercase())
                || (!p.is_alphanumeric() && cur.is_alphanumeric())
        }
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// `query` が `path`（相対パス、区切りは `/`）に部分列として現れれば点数を返す。空の `query` は
/// すべてに 0 点で一致する。
pub fn score(query: &str, path: &str) -> Option<Match> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(lower)
        .collect();
    if q.is_empty() {
        return Some(Match {
            score: 0,
            positions: Vec::new(),
        });
    }
    let chars: Vec<char> = path.chars().collect();
    let name_start = chars.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
    // 2 通りに探して高い方: (a) 前から貪欲に、(b) 最後の文字をファイル名の中に置くよう後ろから
    let forward = greedy(&q, &chars, 0)?;
    let mut best = (rate(&forward, &chars, name_start), forward);
    if let Some(back) = backward(&q, &chars) {
        let s = rate(&back, &chars, name_start);
        if s > best.0 {
            best = (s, back);
        }
    }
    // (c) ファイル名だけで一致するなら、名前の中から前へ
    if name_start > 0
        && let Some(in_name) = greedy(&q, &chars, name_start)
    {
        let s = rate(&in_name, &chars, name_start);
        if s > best.0 {
            best = (s, in_name);
        }
    }
    Some(Match {
        score: best.0,
        positions: best.1,
    })
}

fn greedy(q: &[char], chars: &[char], from: usize) -> Option<Vec<usize>> {
    let mut pos = Vec::with_capacity(q.len());
    let mut i = from;
    for &qc in q {
        while i < chars.len() && lower(chars[i]) != qc {
            i += 1;
        }
        if i >= chars.len() {
            return None;
        }
        pos.push(i);
        i += 1;
    }
    Some(pos)
}

/// 後ろから一致させ、なるべく後ろ（ファイル名の側）に寄せる。
fn backward(q: &[char], chars: &[char]) -> Option<Vec<usize>> {
    let mut pos = vec![0; q.len()];
    let mut i = chars.len();
    for (k, &qc) in q.iter().enumerate().rev() {
        loop {
            if i == 0 {
                return None;
            }
            i -= 1;
            if lower(chars[i]) == qc {
                pos[k] = i;
                break;
            }
        }
    }
    Some(pos)
}

fn rate(pos: &[usize], chars: &[char], name_start: usize) -> i64 {
    let mut s: i64 = 0;
    for (k, &p) in pos.iter().enumerate() {
        s += 10;
        if p >= name_start {
            s += 12;
        }
        if is_boundary(p.checked_sub(1).map(|i| chars[i]), chars[p]) {
            s += 15;
        }
        if k > 0 && pos[k - 1] + 1 == p {
            s += 18;
        } else if k > 0 {
            // 離れているほど少し下げる
            s -= ((p - pos[k - 1]) as i64).min(20);
        }
    }
    // ファイル名の先頭からの一致
    if pos.first() == Some(&name_start) {
        s += 20;
    }
    // 短いパスを少し上に
    s - (chars.len() as i64) / 4
}

/// `paths` から `query` に一致するものを点数の高い順に最大 `limit` 件（同点は短いパス・名前順）。
pub fn top<'a>(query: &str, paths: &'a [String], limit: usize) -> Vec<(&'a str, Match)> {
    let mut out: Vec<(&str, Match)> = paths
        .iter()
        .filter_map(|p| score(query, p).map(|m| (p.as_str(), m)))
        .collect();
    out.sort_by(|a, b| {
        b.1.score
            .cmp(&a.1.score)
            .then(a.0.len().cmp(&b.0.len()))
            .then(a.0.cmp(b.0))
    });
    out.truncate(limit);
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn subsequence_case_insensitive() {
        assert!(score("wsp", "crates/app/src/workspace.rs").is_some());
        assert!(score("WSP", "crates/app/src/workspace.rs").is_some());
        assert!(score("xyz", "crates/app/src/workspace.rs").is_none());
        assert!(score("sw", "ws").is_none(), "順番が違えば一致しない");
        let m = score("", "a/b").unwrap();
        assert_eq!(m.score, 0);
        // 空白は無視（「edit rs」と打っても editor.rs）
        assert!(score("edit rs", "src/editor.rs").is_some());
    }

    #[test]
    fn file_names_and_word_starts_rank_first() {
        let list = paths(&[
            "docs/editor-notes/readme.md",
            "crates/teraclaw-app/src/app/editor.rs",
            "crates/teraclaw-editor/src/lib.rs",
            "scripts/e_d_i_t_o_r.py",
        ]);
        let r = top("editor", &list, 10);
        assert_eq!(r[0].0, "crates/teraclaw-app/src/app/editor.rs");
        let list2 = paths(&["src/assets/very/deep/a.rs", "src/save.rs"]);
        let r = top("save", &list2, 10);
        assert_eq!(r[0].0, "src/save.rs");
        // 語の頭（camelCase・_）
        let list3 = paths(&["src/flip.rs", "src/FilesPanel.rs", "src/files_panel.rs"]);
        let r = top("fp", &list3, 10);
        assert_ne!(r[0].0, "src/flip.rs");
    }

    #[test]
    fn positions_point_at_matched_chars_including_japanese() {
        let m = score("メモ", "docs/日本語/メモ.md").unwrap();
        let chars: Vec<char> = "docs/日本語/メモ.md".chars().collect();
        let got: String = m.positions.iter().map(|&i| chars[i]).collect();
        assert_eq!(got, "メモ");
        assert!(m.positions.iter().all(|&i| i >= 9), "ファイル名の側を指す");
    }

    #[test]
    fn top_limits_and_orders_ties() {
        let list = paths(&["b/x.rs", "a/x.rs", "x.rs", "zzz"]);
        let r = top("x", &list, 2);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].0, "x.rs");
        let all = top("", &list, 10);
        assert_eq!(all.len(), 4);
    }
}
