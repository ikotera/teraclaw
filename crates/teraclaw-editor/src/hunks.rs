//! 差分の塊（hunk）と、塊ごとの取り消し（S4b。PLAN §5: 計画 → プレビュー → 記録 → 実行 → 取り消し）。
//!
//! - 計画: HEAD の内容（基準）と作業ツリーの内容を行で比べ、`git diff` と同じく前後 3 行の文脈で
//!   塊に分ける（`similar` の Myers 法。時間の上限付き）
//! - プレビュー: 塊の行（文脈・消した行・足した行）を返す（[`FileDiff::hunk_lines`]）。画面は
//!   GPUI Kit の差分の部品に [`FileDiff::to_patch`] の unified diff を渡して出す
//! - 記録・実行: [`revert_hunk_on_disk`] が「その塊だけを基準に戻した内容」を計算し、S4a の安全な
//!   保存（衝突の検出・保存の前の内容の記録・一時ファイル → rename）で書く
//! - 取り消し: [`undo_revert`] が、その記録が今も最新なら S4a の「直前の保存の取り消し」で戻す
//!
//! 改行: 行は改行の文字を含めて比べる（ファイル末尾の改行の有無も差になる。git と同じ）。
//! 基準が LF だけで作業ツリーが CRLF だけのとき（Windows の `core.autocrlf`）は、基準を CRLF に
//! そろえてから比べる（そうしないと全行が差になる）。git のフィルター（LFS 等）は通さない。

use std::fmt::Write as _;
use std::ops::Range;
use std::path::Path;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline, group_diff_ops};

use crate::document::Baseline;
use crate::history::{History, RecordKind};
use crate::save::{
    Reverted, SaveError, SaveMode, SaveRequest, Saved, resolve_target, revert_last, save,
};

/// 前後の文脈の行数（`git diff` の既定と同じ）。
pub const CONTEXT_LINES: usize = 3;

/// 差分を作る上限。
#[derive(Clone, Copy, Debug)]
pub struct DiffLimits {
    /// 片側の大きさの上限（超えたら内容を出さない）。
    pub max_bytes: u64,
    /// 片側の行数の上限。
    pub max_lines: usize,
    /// 差分の計算の時間の上限（超えたら粗い差分になる。結果は正しい）。
    pub timeout: Duration,
}

impl Default for DiffLimits {
    fn default() -> Self {
        Self {
            max_bytes: 8 * 1024 * 1024,
            max_lines: 200_000,
            timeout: Duration::from_secs(2),
        }
    }
}

/// 差分を作れなかった理由、または作った差分。
#[derive(Clone, Debug)]
pub enum DiffOutcome {
    Text(FileDiff),
    /// NUL を含む（バイナリ）。
    Binary,
    /// 大きすぎる（バイト数・行数）。
    TooLarge {
        bytes: u64,
        lines: usize,
    },
    /// UTF-8 でない。
    NotUtf8,
}

/// 塊の行の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Removed,
    Added,
}

/// 1 つの塊。行の番号は 0 から。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// 基準の行の範囲（文脈を含む）。
    pub old: Range<usize>,
    /// 作業ツリーの行の範囲（文脈を含む）。
    pub new: Range<usize>,
    pub removed: usize,
    pub added: usize,
    /// 行の並び（種類と、基準または作業ツリーの行の番号）。
    rows: Vec<(LineKind, usize)>,
}

impl Hunk {
    /// 塊の最後の行（差分の表示で「Revert Hunk」を置く行）: 作業ツリーの行なら `true` と 1 からの
    /// 行の番号、消した行なら `false` と基準の行の番号。
    pub fn last_line(&self) -> (bool, usize) {
        match self.rows.last() {
            Some((LineKind::Removed, i)) => (false, i + 1),
            Some((_, i)) => (true, i + 1),
            None => (true, self.new.start + 1),
        }
    }

    /// 変わった行だけの作業ツリーの範囲（1 から。画面の「lines a–b」）。足した行が無い
    /// （消しただけ）ときは、消した位置の直前の行。
    pub fn changed_new_lines(&self) -> (usize, usize) {
        let added: Vec<usize> = self
            .rows
            .iter()
            .filter(|(k, _)| *k == LineKind::Added)
            .map(|(_, i)| *i)
            .collect();
        match (added.first(), added.last()) {
            (Some(a), Some(b)) => (a + 1, b + 1),
            _ => {
                // 消しただけ: 直前の文脈の行
                let before = self
                    .rows
                    .iter()
                    .take_while(|(k, _)| *k != LineKind::Removed)
                    .filter(|(k, _)| *k == LineKind::Context)
                    .count();
                let at = self.new.start + before;
                (at, at)
            }
        }
    }
}

/// 1 つのファイルの差分。
#[derive(Clone, Debug)]
pub struct FileDiff {
    base: String,
    work: String,
    base_lines: Vec<Range<usize>>,
    work_lines: Vec<Range<usize>>,
    hunks: Vec<Hunk>,
    /// 基準（HEAD）にファイルが無い。
    pub base_missing: bool,
    /// 作業ツリーにファイルが無い（消された）。
    pub work_missing: bool,
    /// 基準の改行を CRLF にそろえて比べた。
    pub crlf_adjusted: bool,
}

/// 行の範囲（改行の文字を含む）。
fn line_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            out.push(start..i + 1);
            start = i + 1;
        }
    }
    if start < text.len() {
        out.push(start..text.len());
    }
    out
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|&b| b == 0)
}

/// 改行がすべて LF（CRLF を含まない）。
fn only_lf(text: &str) -> bool {
    text.contains('\n') && !text.contains("\r\n")
}

/// 改行がすべて CRLF。
fn only_crlf(text: &str) -> bool {
    let crlf = text.matches("\r\n").count();
    crlf > 0 && crlf == text.matches('\n').count()
}

/// 差分を作る。`base` は HEAD の内容（無ければ `None`）、`work` は作業ツリーの内容（消されて
/// いれば `None`）。
pub fn compute(base: Option<&[u8]>, work: Option<&[u8]>, limits: &DiffLimits) -> DiffOutcome {
    let b = base.unwrap_or_default();
    let w = work.unwrap_or_default();
    if is_binary(b) || is_binary(w) {
        return DiffOutcome::Binary;
    }
    let bytes = b.len().max(w.len()) as u64;
    if bytes > limits.max_bytes {
        return DiffOutcome::TooLarge { bytes, lines: 0 };
    }
    let (Ok(b), Ok(w)) = (std::str::from_utf8(b), std::str::from_utf8(w)) else {
        return DiffOutcome::NotUtf8;
    };
    let crlf_adjusted = base.is_some() && work.is_some() && only_lf(b) && only_crlf(w);
    let base_text = if crlf_adjusted {
        b.replace('\n', "\r\n")
    } else {
        b.to_owned()
    };
    let work_text = w.to_owned();
    let base_lines = line_ranges(&base_text);
    let work_lines = line_ranges(&work_text);
    let lines = base_lines.len().max(work_lines.len());
    if lines > limits.max_lines {
        return DiffOutcome::TooLarge { bytes, lines };
    }
    let old: Vec<&str> = base_lines.iter().map(|r| &base_text[r.clone()]).collect();
    let new: Vec<&str> = work_lines.iter().map(|r| &work_text[r.clone()]).collect();
    let deadline = Instant::now() + limits.timeout;
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(deadline));
    let hunks = group_diff_ops(ops, CONTEXT_LINES)
        .into_iter()
        .filter_map(|group| hunk_of(&group))
        .collect();
    DiffOutcome::Text(FileDiff {
        base: base_text,
        work: work_text,
        base_lines,
        work_lines,
        hunks,
        base_missing: base.is_none(),
        work_missing: work.is_none(),
        crlf_adjusted,
    })
}

fn hunk_of(group: &[DiffOp]) -> Option<Hunk> {
    let first = group.first()?;
    let last = group.last()?;
    let old = first.old_range().start..last.old_range().end;
    let new = first.new_range().start..last.new_range().end;
    let mut rows = Vec::new();
    let (mut removed, mut added) = (0, 0);
    for op in group {
        match *op {
            DiffOp::Equal { new_index, len, .. } => {
                rows.extend((new_index..new_index + len).map(|i| (LineKind::Context, i)));
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                rows.extend((old_index..old_index + old_len).map(|i| (LineKind::Removed, i)));
                removed += old_len;
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                rows.extend((new_index..new_index + new_len).map(|i| (LineKind::Added, i)));
                added += new_len;
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                rows.extend((old_index..old_index + old_len).map(|i| (LineKind::Removed, i)));
                rows.extend((new_index..new_index + new_len).map(|i| (LineKind::Added, i)));
                removed += old_len;
                added += new_len;
            }
        }
    }
    (removed + added > 0).then_some(Hunk {
        old,
        new,
        removed,
        added,
        rows,
    })
}

impl FileDiff {
    pub fn hunks(&self) -> &[Hunk] {
        &self.hunks
    }

    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }

    pub fn additions(&self) -> usize {
        self.hunks.iter().map(|h| h.added).sum()
    }

    pub fn deletions(&self) -> usize {
        self.hunks.iter().map(|h| h.removed).sum()
    }

    fn base_line(&self, i: usize) -> &str {
        self.base_lines.get(i).map_or("", |r| &self.base[r.clone()])
    }

    fn work_line(&self, i: usize) -> &str {
        self.work_lines.get(i).map_or("", |r| &self.work[r.clone()])
    }

    /// 塊の行（プレビュー用。改行の文字を含む）。
    pub fn hunk_lines(&self, ix: usize) -> Vec<(LineKind, &str)> {
        let Some(h) = self.hunks.get(ix) else {
            return Vec::new();
        };
        h.rows
            .iter()
            .map(|&(k, i)| {
                let text = match k {
                    LineKind::Removed => self.base_line(i),
                    LineKind::Context | LineKind::Added => self.work_line(i),
                };
                (k, text)
            })
            .collect()
    }

    /// 塊を取り消せない理由（取り消せるなら `None`）。
    pub fn revert_blocker(&self) -> Option<&'static str> {
        if self.base_missing {
            Some(
                "This file is not in HEAD, so there is nothing to go back to. Reverting would empty the file.",
            )
        } else if self.work_missing {
            Some(
                "This file was deleted from the working tree. Restoring deleted files is not supported here.",
            )
        } else {
            None
        }
    }

    /// `ix` の塊だけを基準に戻した、作業ツリーの新しい内容。
    pub fn reverted(&self, ix: usize) -> Option<Vec<u8>> {
        let h = self.hunks.get(ix)?;
        let offset = |lines: &[Range<usize>], i: usize, len: usize| -> usize {
            lines.get(i).map_or(len, |r| r.start)
        };
        let w_start = offset(&self.work_lines, h.new.start, self.work.len());
        let w_end = offset(&self.work_lines, h.new.end, self.work.len());
        let b_start = offset(&self.base_lines, h.old.start, self.base.len());
        let b_end = offset(&self.base_lines, h.old.end, self.base.len());
        let mut out = Vec::with_capacity(self.work.len() + (b_end - b_start));
        out.extend_from_slice(&self.work.as_bytes()[..w_start]);
        out.extend_from_slice(&self.base.as_bytes()[b_start..b_end]);
        out.extend_from_slice(&self.work.as_bytes()[w_end..]);
        Some(out)
    }

    /// GPUI Kit の差分の部品に渡す unified diff（`label` はファイルのパスの表記）。
    pub fn to_patch(&self, label: &str) -> String {
        let mut s = String::new();
        let old = if self.base_missing {
            "/dev/null".to_owned()
        } else {
            format!("a/{label}")
        };
        let new = if self.work_missing {
            "/dev/null".to_owned()
        } else {
            format!("b/{label}")
        };
        let _ = writeln!(s, "--- {old}");
        let _ = writeln!(s, "+++ {new}");
        for (ix, h) in self.hunks.iter().enumerate() {
            let _ = writeln!(
                s,
                "@@ -{} +{} @@",
                fmt_range(h.old.start, h.old.len()),
                fmt_range(h.new.start, h.new.len())
            );
            for (kind, text) in self.hunk_lines(ix) {
                let prefix = match kind {
                    LineKind::Context => ' ',
                    LineKind::Removed => '-',
                    LineKind::Added => '+',
                };
                let body = text.strip_suffix('\n');
                let shown = body.unwrap_or(text);
                let shown = shown.strip_suffix('\r').unwrap_or(shown);
                s.push(prefix);
                s.push_str(shown);
                s.push('\n');
                if body.is_none() {
                    s.push_str("\\ No newline at end of file\n");
                }
            }
        }
        s
    }
}

/// `@@` の範囲の表記（git と同じ。長さ 0 のときは直前の行の番号）。
fn fmt_range(start: usize, len: usize) -> String {
    match len {
        0 => format!("{start},0"),
        1 => format!("{}", start + 1),
        _ => format!("{},{}", start + 1, len),
    }
}

// ---- ディスクへの適用と取り消し ----

/// 塊の取り消しの失敗。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HunkError {
    /// 塊の番号が無い。
    NoSuchHunk,
    /// 取り消せない（HEAD に無い・消されたファイル）。
    NotRevertible(&'static str),
    Save(SaveError),
    /// 取り消しの取り消し: その記録の後に別の保存がある。
    NotLatest,
}

impl std::fmt::Display for HunkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HunkError::NoSuchHunk => {
                write!(f, "The hunk no longer exists. The diff was refreshed.")
            }
            HunkError::NotRevertible(why) => write!(f, "{why}"),
            HunkError::Save(e) => write!(f, "{e}"),
            HunkError::NotLatest => write!(
                f,
                "Cannot undo: the file was saved again after the hunk was reverted. Use File › Revert Last Save… to go back one save at a time."
            ),
        }
    }
}

impl std::error::Error for HunkError {}

/// `ix` の塊だけを HEAD の内容に戻して、ファイルに書く。`expected` は差分を作ったときの作業ツリーの
/// 内容の基準（その後に外で変わっていたら書かずに衝突を返す）。保存の前の内容は記録に残り、
/// [`undo_revert`]・「Revert Last Save」で戻せる。
pub fn revert_hunk_on_disk(
    path: &Path,
    diff: &FileDiff,
    ix: usize,
    expected: &Baseline,
    history: &History,
) -> Result<Saved, HunkError> {
    if let Some(why) = diff.revert_blocker() {
        return Err(HunkError::NotRevertible(why));
    }
    let bytes = diff.reverted(ix).ok_or(HunkError::NoSuchHunk)?;
    save(
        SaveRequest {
            path,
            bytes: &bytes,
            expected,
            mode: SaveMode::CheckConflict,
            kind: RecordKind::RevertHunk,
        },
        history,
    )
    .map_err(HunkError::Save)
}

/// 塊の取り消しを取り消す（⌘Z）。`record_id` はその取り消しの記録。記録が今も `path` の最新で、
/// ディスクがその保存の直後のままのときだけ戻す。
pub fn undo_revert(path: &Path, record_id: &str, history: &History) -> Result<Reverted, HunkError> {
    let target = resolve_target(path).map_err(|e| {
        HunkError::Save(SaveError::Io {
            stage: "resolving the link",
            message: e.to_string(),
        })
    })?;
    let latest = history
        .latest_for(&target)
        .map_err(|e| HunkError::Save(SaveError::Record(e.to_string())))?;
    if latest.as_ref().map(|r| r.id.as_str()) != Some(record_id) {
        return Err(HunkError::NotLatest);
    }
    revert_last(&target, SaveMode::CheckConflict, history).map_err(HunkError::Save)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::document::read_disk;
    use crate::save::Conflict;
    use crate::test_util::TempDir;
    use std::fs;

    fn diff(base: &str, work: &str) -> FileDiff {
        match compute(
            Some(base.as_bytes()),
            Some(work.as_bytes()),
            &DiffLimits::default(),
        ) {
            DiffOutcome::Text(d) => d,
            other => panic!("{other:?}"),
        }
    }

    fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    #[test]
    fn two_hunks_revert_independently() {
        let base = lines(30);
        let work = base
            .replace("line 3\n", "LINE 3\nextra\n")
            .replace("line 25\n", "");
        let d = diff(&base, &work);
        assert_eq!(d.hunks().len(), 2);
        assert_eq!((d.hunks()[0].removed, d.hunks()[0].added), (1, 2));
        assert_eq!((d.hunks()[1].removed, d.hunks()[1].added), (1, 0));
        assert_eq!(d.hunks()[0].changed_new_lines(), (3, 4));
        // 1 つ目だけ戻すと、2 つ目の変更は残る
        let r0 = String::from_utf8(d.reverted(0).unwrap()).unwrap();
        assert_eq!(r0, base.replace("line 25\n", ""));
        // 2 つ目だけ戻す
        let r1 = String::from_utf8(d.reverted(1).unwrap()).unwrap();
        assert_eq!(r1, base.replace("line 3\n", "LINE 3\nextra\n"));
        // 1 つ目を戻した後に作り直して 2 つ目も戻すと、基準と同じ
        let d2 = diff(&base, &r0);
        assert_eq!(d2.hunks().len(), 1);
        assert_eq!(String::from_utf8(d2.reverted(0).unwrap()).unwrap(), base);
        assert!(d.reverted(2).is_none());
    }

    #[test]
    fn identical_has_no_hunks() {
        let d = diff("a\nb\n", "a\nb\n");
        assert!(d.is_empty());
        assert_eq!(d.to_patch("x"), "--- a/x\n+++ b/x\n");
    }

    #[test]
    fn missing_final_newline_and_insert_at_edges() {
        let d = diff("a\nb\n", "a\nb");
        assert_eq!(d.hunks().len(), 1);
        assert_eq!(d.reverted(0).unwrap(), b"a\nb\n");
        assert!(
            d.to_patch("f")
                .contains("+b\n\\ No newline at end of file\n")
        );
        // 先頭と末尾への追加
        let d = diff("m\n", "top\nm\nbottom\n");
        assert_eq!(d.hunks().len(), 1);
        assert_eq!(d.reverted(0).unwrap(), b"m\n");
        let base = lines(20);
        let work = format!("top\n{base}bottom\n");
        let d = diff(&base, &work);
        assert_eq!(d.hunks().len(), 2);
        assert_eq!(
            String::from_utf8(d.reverted(1).unwrap()).unwrap(),
            format!("top\n{base}")
        );
        assert_eq!(
            String::from_utf8(d.reverted(0).unwrap()).unwrap(),
            format!("{base}bottom\n")
        );
    }

    #[test]
    fn japanese_and_crlf_are_kept() {
        let d = diff("あいう\r\nえお\r\n", "あいう\r\n変更\r\n");
        assert_eq!(d.reverted(0).unwrap(), "あいう\r\nえお\r\n".as_bytes());
        let p = d.to_patch("日本 語.md");
        assert!(p.starts_with("--- a/日本 語.md\n+++ b/日本 語.md\n@@ -1,2 +1,2 @@\n"));
        assert!(p.contains("-えお\n+変更\n"), "{p}");
        // HEAD が LF・作業ツリーが CRLF（autocrlf）なら、そろえて比べる
        let d = diff("a\nb\nc\n", "a\r\nB\r\nc\r\n");
        assert!(d.crlf_adjusted);
        assert_eq!(d.hunks().len(), 1);
        assert_eq!((d.hunks()[0].removed, d.hunks()[0].added), (1, 1));
        assert_eq!(d.reverted(0).unwrap(), b"a\r\nb\r\nc\r\n");
    }

    #[test]
    fn untracked_deleted_binary_and_limits() {
        let d = match compute(None, Some(b"x\ny\n"), &DiffLimits::default()) {
            DiffOutcome::Text(d) => d,
            other => panic!("{other:?}"),
        };
        assert!(d.base_missing);
        assert_eq!(d.additions(), 2);
        assert!(d.revert_blocker().is_some());
        assert!(
            d.to_patch("n")
                .starts_with("--- /dev/null\n+++ b/n\n@@ -0,0 +1,2 @@\n+x\n+y\n")
        );
        let d = match compute(Some(b"x\n"), None, &DiffLimits::default()) {
            DiffOutcome::Text(d) => d,
            other => panic!("{other:?}"),
        };
        assert!(d.work_missing && d.revert_blocker().is_some());
        assert!(
            d.to_patch("g")
                .contains("+++ /dev/null\n@@ -1 +0,0 @@\n-x\n")
        );
        assert!(matches!(
            compute(Some(b"a\0b"), Some(b"a"), &DiffLimits::default()),
            DiffOutcome::Binary
        ));
        assert!(matches!(
            compute(
                Some(&[0xff, 0xfe, b'a']),
                Some(b"a"),
                &DiffLimits::default()
            ),
            DiffOutcome::NotUtf8
        ));
        let small = DiffLimits {
            max_bytes: 4,
            ..DiffLimits::default()
        };
        assert!(matches!(
            compute(Some(b"12345"), Some(b"1"), &small),
            DiffOutcome::TooLarge { .. }
        ));
        let few = DiffLimits {
            max_lines: 2,
            ..DiffLimits::default()
        };
        assert!(matches!(
            compute(Some(b"1\n2\n3\n"), Some(b"1\n"), &few),
            DiffOutcome::TooLarge { lines: 3, .. }
        ));
    }

    #[test]
    fn hunk_lines_show_what_is_restored() {
        let d = diff("a\nb\nc\n", "a\nX\nc\n");
        let rows = d.hunk_lines(0);
        assert_eq!(
            rows,
            vec![
                (LineKind::Context, "a\n"),
                (LineKind::Removed, "b\n"),
                (LineKind::Added, "X\n"),
                (LineKind::Context, "c\n"),
            ]
        );
    }

    fn setup(tag: &str, base: &str, work: &str) -> (TempDir, std::path::PathBuf, History) {
        let tmp = TempDir::new(tag);
        let file = tmp.0.join("ファイル 1.txt");
        fs::write(&file, work).unwrap();
        let history = History::new(tmp.0.join("config/history"));
        let _ = base;
        (tmp, file, history)
    }

    #[test]
    fn revert_on_disk_then_undo_restores_the_file() {
        let base = lines(30);
        let work = base
            .replace("line 3\n", "LINE 3\n")
            .replace("line 25\n", "LINE 25\n");
        let (_tmp, file, history) = setup("hunk-undo", &base, &work);
        let (baseline, bytes) = read_disk(&file).unwrap().unwrap();
        let d = diff(&base, std::str::from_utf8(&bytes).unwrap());
        let saved = revert_hunk_on_disk(&file, &d, 1, &baseline, &history).unwrap();
        let after = fs::read_to_string(&file).unwrap();
        assert_eq!(after, base.replace("line 3\n", "LINE 3\n"));
        let rec = saved.record.unwrap();
        assert_eq!(rec.kind, RecordKind::RevertHunk);
        // 記録には取り消す前の内容が残る
        assert_eq!(history.read_before(&rec).unwrap().unwrap(), work.as_bytes());
        // ⌘Z: 元の作業ツリーの内容に戻る
        let undone = undo_revert(&file, &rec.id, &history).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), work);
        assert_eq!(undone.bytes, work.as_bytes());
        // もう最新ではない（取り消しも記録された）ので、同じ記録では戻せない
        assert_eq!(
            undo_revert(&file, &rec.id, &history).unwrap_err(),
            HunkError::NotLatest
        );
        // 取り消しの取り消しは Revert Last Save（記録の最新を戻す）でできる
        revert_last(&file, SaveMode::CheckConflict, &history).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), after);
        // フォルダに一時ファイルが残らない
        let names: Vec<String> = fs::read_dir(file.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    }

    #[test]
    fn changed_since_the_diff_is_a_conflict() {
        let base = "a\nb\nc\n";
        let (_tmp, file, history) = setup("hunk-conflict", base, "a\nX\nc\n");
        let (baseline, bytes) = read_disk(&file).unwrap().unwrap();
        let d = diff(base, std::str::from_utf8(&bytes).unwrap());
        // 差分を作った後に、エージェントが書き換えた
        fs::write(&file, "a\nX\nc\nmore\n").unwrap();
        let err = revert_hunk_on_disk(&file, &d, 0, &baseline, &history).unwrap_err();
        assert!(matches!(
            err,
            HunkError::Save(SaveError::Conflict(Conflict::Modified { .. }))
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), "a\nX\nc\nmore\n");
        assert!(history.records().unwrap().is_empty());
    }

    #[test]
    fn undo_refuses_after_a_later_save_or_change() {
        let base = "a\nb\nc\n";
        let (_tmp, file, history) = setup("hunk-later", base, "a\nX\nc\n");
        let (baseline, bytes) = read_disk(&file).unwrap().unwrap();
        let d = diff(base, std::str::from_utf8(&bytes).unwrap());
        let rec = revert_hunk_on_disk(&file, &d, 0, &baseline, &history)
            .unwrap()
            .record
            .unwrap();
        // 外で書き換えられた: 戻さずに衝突
        fs::write(&file, "edited outside\n").unwrap();
        let err = undo_revert(&file, &rec.id, &history).unwrap_err();
        assert!(matches!(err, HunkError::Save(SaveError::Conflict(_))));
        assert_eq!(fs::read_to_string(&file).unwrap(), "edited outside\n");
    }

    #[test]
    fn untracked_file_is_not_reverted() {
        let (_tmp, file, history) = setup("hunk-untracked", "", "new\n");
        let (baseline, bytes) = read_disk(&file).unwrap().unwrap();
        let d = match compute(None, Some(&bytes), &DiffLimits::default()) {
            DiffOutcome::Text(d) => d,
            other => panic!("{other:?}"),
        };
        assert!(matches!(
            revert_hunk_on_disk(&file, &d, 0, &baseline, &history),
            Err(HunkError::NotRevertible(_))
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), "new\n");
    }
}
