//! Markdown のソース ⇄ プレビューの切り替え（R-030。S4c）の、GUI に依存しない補助。
//!
//! - プレビューは GPUI Kit の `TextView`（読み取り専用）。位置の対応は Kit の
//!   `RenderedText::range_for_source`（ソースの範囲 → 表示の範囲）と
//!   `TextViewState::source_offset_for_point`（表示の位置 → ソースの位置）を使う
//! - Kit の `range_for_source` は、何も描かれないソース（空行・見出しの `#`・コードの囲み等）だけの
//!   範囲では `None` を返す。ここで「カーソルの位置 → 試す範囲の順」を作る

use std::ops::Range;
use std::path::Path;

/// Markdown として扱う拡張子か。
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "md" | "markdown" | "mdown" | "mkd" | "mkdn"))
}

/// `offset` 以下で最も近い文字の境目。
pub fn floor_boundary(text: &str, offset: usize) -> usize {
    let mut i = offset.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// `offset` のある行の先頭。
pub fn line_start(text: &str, offset: usize) -> usize {
    let o = floor_boundary(text, offset);
    text[..o].rfind('\n').map_or(0, |i| i + 1)
}

/// `offset` のある行の末尾（改行の前）。
pub fn line_end(text: &str, offset: usize) -> usize {
    let o = floor_boundary(text, offset);
    text[o..].find('\n').map_or(text.len(), |i| o + i)
}

/// プレビューで見せる位置を探すために、Kit の `range_for_source` に順に渡す範囲。
///
/// 1. カーソルから行末まで、2. カーソルのある行全体、3. 次の行から最大 `lookahead` 行先までの各行、
/// 4. 前の行へ最大 `lookahead` 行。どれも空でない範囲だけを返す（Kit は空の範囲を受け付けない）。
pub fn reveal_candidates(text: &str, offset: usize, lookahead: usize) -> Vec<Range<usize>> {
    let o = floor_boundary(text, offset);
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut push = |r: Range<usize>| {
        if r.start < r.end && !out.contains(&r) {
            out.push(r);
        }
    };
    let (ls, le) = (line_start(text, o), line_end(text, o));
    push(o..le);
    push(ls..le);
    // 次の行へ
    let mut pos = le;
    for _ in 0..lookahead {
        if pos >= text.len() {
            break;
        }
        let s = pos + 1;
        let e = line_end(text, s);
        push(s..e);
        pos = e;
    }
    // 前の行へ
    let mut pos = ls;
    for _ in 0..lookahead {
        if pos == 0 {
            break;
        }
        let e = pos - 1;
        let s = line_start(text, e);
        push(s..e);
        pos = s;
    }
    out
}

/// 編集中のプレビューの入れ替えをまとめる間隔（ミリ秒）。
pub const PREVIEW_DEBOUNCE_MS: u64 = 250;

/// プレビューからソースへ戻るときに、カーソルをどこへ置くか（`None` は元の位置のまま）。
///
/// - `original`: プレビューを開いたときのソースのカーソル
/// - `interacted`: プレビューを開いている間に、利用者がプレビューをスクロール・クリックしたか
/// - `cursor_visible`: 元のカーソルの位置が、いまプレビューの見えている所に描かれているか
/// - `top_hit`: プレビューの上端に見えている所のソースの位置
///
/// 利用者がプレビューを動かしていなければ、元のカーソルを動かさない（開いたときの位置合わせが済んで
/// いなくても、先頭へ飛ばさない）。動かしていても、元の位置がまだ見えていれば動かさない。
pub fn cursor_after_preview(
    original: usize,
    interacted: bool,
    cursor_visible: bool,
    top_hit: Option<usize>,
) -> Option<usize> {
    if !interacted || cursor_visible {
        return None;
    }
    top_hit.filter(|&h| h != original)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_extensions() {
        assert!(is_markdown(Path::new("a/README.md")));
        assert!(is_markdown(Path::new("x.MarkDown")));
        assert!(!is_markdown(Path::new("x.rs")));
        assert!(!is_markdown(Path::new("md")));
    }

    #[test]
    fn line_bounds_respect_char_boundaries() {
        let t = "# 見出し\n\n本文の行\n";
        // 「見」の途中のバイトを指しても、文字の境目にそろえる
        assert_eq!(floor_boundary(t, 3), 2);
        assert_eq!(line_start(t, 5), 0);
        assert_eq!(line_end(t, 5), "# 見出し".len());
        let body = t.find("本文").expect("本文 is in the text");
        assert_eq!(line_start(t, body + 3), body);
        assert_eq!(line_end(t, body), body + "本文の行".len());
        assert_eq!(floor_boundary(t, 999), t.len());
    }

    #[test]
    fn candidates_skip_empty_and_walk_both_ways() {
        let t = "# A\n\nbody\n\n```\ncode\n```\n";
        // 空行（5 バイト目、1 行目と body の間）にカーソル: 空の範囲は出さず、次の行・前の行を試す
        let c = reveal_candidates(t, 4, 3);
        assert!(c.iter().all(|r| r.start < r.end));
        assert_eq!(&t[c[0].clone()], "body");
        assert!(c.iter().any(|r| &t[r.clone()] == "# A"));
        // 行の途中: まずカーソルから行末
        let c = reveal_candidates(t, 7, 1);
        assert_eq!(&t[c[0].clone()], "dy");
        assert_eq!(&t[c[1].clone()], "body");
        // 末尾・空の文書でも落ちない
        assert!(reveal_candidates("", 0, 3).is_empty());
        let end = reveal_candidates(t, t.len(), 2);
        assert!(end.iter().all(|r| r.end <= t.len()));
    }

    #[test]
    fn returning_to_source_keeps_the_cursor_unless_the_preview_was_moved() {
        // プレビューを動かしていない（隠れた窓で位置合わせが済まず、上端が先頭のままでも）: 動かさない
        assert_eq!(cursor_after_preview(1054, false, false, Some(5)), None);
        assert_eq!(cursor_after_preview(1054, false, true, Some(900)), None);
        // 動かしたが、元の位置がまだ見えている: 動かさない
        assert_eq!(cursor_after_preview(1054, true, true, Some(900)), None);
        // 動かして元の位置が見えない: 上端に見えている所へ
        assert_eq!(
            cursor_after_preview(1054, true, false, Some(300)),
            Some(300)
        );
        // 上端の位置が取れない: 動かさない
        assert_eq!(cursor_after_preview(1054, true, false, None), None);
        assert_eq!(cursor_after_preview(1054, true, false, Some(1054)), None);
    }
}
