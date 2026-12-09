//! 文書の読み込みの判定（大きさ・バイナリ・UTF-8）、改行と BOM の保持、内容の基準（ハッシュ）。
//!
//! エディタに渡す本文と、ファイルに書くバイト列の間の変換をここで行う:
//!
//! - 改行が全部 CRLF のファイル: エディタには LF で渡し、保存で CRLF に戻す（エディタで打った
//!   改行・貼り付けた CRLF も CRLF にそろう）。
//! - 改行が全部 LF のファイル: そのまま（打った改行は LF）。
//! - 混在（LF と CRLF、単独の CR を含む）: 一切変えずにそのまま渡し、そのまま書く（勝手にそろえない）。
//! - UTF-8 の BOM: 外して渡し、保存で付け直す。
//! - 末尾の改行: 本文の一部として扱うので、有っても無くても保たれる。

use std::fmt;
use std::io;
use std::path::Path;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// 開ける大きさの上限（PLAN §5、S4-plan §3.1）。
pub const DEFAULT_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// 編集できる行数の上限。これを超えるファイルは読み取り専用で開く（docs/steps/S4a-notes.md の
/// 実測で決めた）。
pub const DEFAULT_MAX_EDITABLE_LINES: usize = 50_000;
/// バイナリの判定で NUL を探す先頭の長さ（git と同じ 8,000 バイト）。
const BINARY_PROBE: usize = 8_000;

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// 開くときの上限。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenLimits {
    pub max_bytes: u64,
    pub max_editable_lines: usize,
}

impl Default for OpenLimits {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            max_editable_lines: DEFAULT_MAX_EDITABLE_LINES,
        }
    }
}

/// 改行の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
    /// LF と CRLF の混在、または単独の CR を含む（変えずに保つ）。
    Mixed,
}

impl LineEnding {
    /// 本文の改行を調べる。改行が無ければ LF。
    pub fn detect(text: &str) -> Self {
        let bytes = text.as_bytes();
        let (mut lf, mut crlf, mut lone_cr) = (0usize, 0usize, 0usize);
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                    crlf += 1;
                    i += 2;
                    continue;
                }
                b'\r' => lone_cr += 1,
                b'\n' => lf += 1,
                _ => {}
            }
            i += 1;
        }
        match (lf, crlf, lone_cr) {
            (_, 0, 0) => LineEnding::Lf,
            (0, _, 0) => LineEnding::Crlf,
            _ => LineEnding::Mixed,
        }
    }

    /// ステータスバーの表記。
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::Crlf => "CRLF",
            LineEnding::Mixed => "Mixed",
        }
    }
}

/// ファイルの書式（改行と BOM）。開いたときの形を覚え、保存で同じ形に戻す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextFormat {
    pub line_ending: LineEnding,
    pub bom: bool,
}

impl TextFormat {
    /// ファイルの本文（BOM を外したもの）→ エディタに渡す本文。
    pub fn to_editor(self, file_text: String) -> String {
        match self.line_ending {
            LineEnding::Crlf => file_text.replace("\r\n", "\n"),
            LineEnding::Lf | LineEnding::Mixed => file_text,
        }
    }

    /// エディタの本文 → ファイルに書くバイト列。
    pub fn encode(self, editor_text: &str) -> Vec<u8> {
        let body = match self.line_ending {
            // 貼り付けた CRLF も一度 LF にしてから、すべて CRLF にそろえる
            LineEnding::Crlf => editor_text.replace("\r\n", "\n").replace('\n', "\r\n"),
            LineEnding::Lf | LineEnding::Mixed => editor_text.to_owned(),
        };
        let mut out = Vec::with_capacity(body.len() + 3);
        if self.bom {
            out.extend_from_slice(UTF8_BOM);
        }
        out.extend_from_slice(body.as_bytes());
        out
    }
}

/// 内容の基準（開いた時点・保存した時点のディスクの内容）。外部の変更は大きさと内容のハッシュで
/// 判定する（更新時刻は表示と手掛かりだけに使う。内容が同じなら「変更なし」）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Baseline {
    pub size: u64,
    /// SHA-256（16 進）。
    pub hash: String,
    pub modified: Option<SystemTime>,
}

impl Baseline {
    pub fn of(bytes: &[u8], modified: Option<SystemTime>) -> Self {
        Self {
            size: bytes.len() as u64,
            hash: hash_hex(bytes),
            modified,
        }
    }

    /// 内容が同じか（更新時刻は比べない）。
    pub fn same_content(&self, other: &Baseline) -> bool {
        self.size == other.size && self.hash == other.hash
    }
}

/// SHA-256 の 16 進。
pub fn hash_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// 今のディスクの内容（リンクはたどる）。無ければ `Ok(None)`。
pub fn read_disk(path: &Path) -> io::Result<Option<(Baseline, Vec<u8>)>> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let modified = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
            Ok(Some((Baseline::of(&bytes, modified), bytes)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// 外部の変更の調べの結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiskCheck {
    Unchanged,
    /// 内容が変わった（今の内容とその基準）。
    Changed {
        baseline: Baseline,
        bytes: Vec<u8>,
    },
    Deleted,
}

/// 開いた後に外で変わったかを調べる（タブを選んだとき・窓が前面に戻ったとき）。大きさと
/// 更新時刻が基準と同じなら読まずに「変わっていない」とする（毎回全部を読まないため）。違えば
/// 読んで内容のハッシュで比べる（保存の直前の判定は常に内容で比べる。[`crate::save`]）。
pub fn check_disk(path: &Path, baseline: &Baseline) -> io::Result<DiskCheck> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(DiskCheck::Deleted),
        Err(e) => return Err(e),
    };
    let modified = meta.modified().ok();
    if meta.len() == baseline.size && modified.is_some() && modified == baseline.modified {
        return Ok(DiskCheck::Unchanged);
    }
    match read_disk(path)? {
        None => Ok(DiskCheck::Deleted),
        Some((b, _)) if b.same_content(baseline) => Ok(DiskCheck::Unchanged),
        Some((b, bytes)) => Ok(DiskCheck::Changed { baseline: b, bytes }),
    }
}

/// 読み取り専用で開く理由。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadOnlyReason {
    /// 行数が上限を超える。
    TooManyLines { lines: usize, limit: usize },
    /// ファイルに書き込みの権限が無い。
    NoWritePermission,
    /// ロックされている（macOS の uchg 等）。
    Locked,
}

impl fmt::Display for ReadOnlyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadOnlyReason::TooManyLines { lines, limit } => write!(
                f,
                "Read-only: this file has {} lines (editing is limited to {} lines).",
                group_digits(*lines as u64),
                group_digits(*limit as u64)
            ),
            ReadOnlyReason::NoWritePermission => {
                write!(
                    f,
                    "Read-only: you do not have permission to write this file."
                )
            }
            ReadOnlyReason::Locked => write!(f, "Read-only: this file is locked."),
        }
    }
}

/// 開いた文書。
#[derive(Clone, Debug)]
pub struct Opened {
    /// エディタに渡す本文。
    pub text: String,
    pub format: TextFormat,
    pub baseline: Baseline,
    /// 行数（`wc -l` と同じく改行の数。末尾に改行が無ければ最後の行も数える）。
    pub lines: usize,
    pub read_only: Option<ReadOnlyReason>,
}

/// 開かない理由。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    NotFound,
    NotAFile,
    TooLarge { size: u64, limit: u64 },
    Binary,
    NotUtf8 { utf16: bool },
    Io(String),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::NotFound => write!(f, "The file no longer exists."),
            OpenError::NotAFile => write!(f, "This is not a regular file."),
            OpenError::TooLarge { size, limit } => write!(
                f,
                "This file is too large to open ({}; the limit is {}).",
                format_bytes(*size),
                format_bytes(*limit)
            ),
            OpenError::Binary => write!(
                f,
                "This file looks binary (it contains NUL bytes), so it is not opened."
            ),
            OpenError::NotUtf8 { utf16: true } => {
                write!(
                    f,
                    "This file is UTF-16 text. Only UTF-8 is supported, so it is not opened."
                )
            }
            OpenError::NotUtf8 { utf16: false } => write!(
                f,
                "This file is not valid UTF-8 text, so it is not opened (it is never saved with replaced characters)."
            ),
            OpenError::Io(e) => write!(f, "Cannot read the file: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// ファイルを開く（バックグラウンドのスレッドで呼ぶ）。リンクはたどる。
pub fn open(path: &Path, limits: OpenLimits) -> Result<Opened, OpenError> {
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => OpenError::NotFound,
        _ => OpenError::Io(e.to_string()),
    })?;
    if !meta.is_file() {
        return Err(OpenError::NotAFile);
    }
    if meta.len() > limits.max_bytes {
        return Err(OpenError::TooLarge {
            size: meta.len(),
            limit: limits.max_bytes,
        });
    }
    let bytes = std::fs::read(path).map_err(|e| OpenError::Io(e.to_string()))?;
    let mut opened = decode(&bytes, meta.modified().ok(), limits)?;
    if opened.read_only.is_none() {
        opened.read_only = write_protection(&meta);
    }
    Ok(opened)
}

/// バイト列を文書にする（開く・読み直す・保存の取り消しで共通）。
pub fn decode(
    bytes: &[u8],
    modified: Option<SystemTime>,
    limits: OpenLimits,
) -> Result<Opened, OpenError> {
    if bytes.len() as u64 > limits.max_bytes {
        return Err(OpenError::TooLarge {
            size: bytes.len() as u64,
            limit: limits.max_bytes,
        });
    }
    if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
        return Err(OpenError::NotUtf8 { utf16: true });
    }
    let probe = &bytes[..bytes.len().min(BINARY_PROBE)];
    if probe.contains(&0) {
        return Err(OpenError::Binary);
    }
    let bom = bytes.starts_with(UTF8_BOM);
    let body = if bom { &bytes[UTF8_BOM.len()..] } else { bytes };
    let file_text = std::str::from_utf8(body)
        .map_err(|_| OpenError::NotUtf8 { utf16: false })?
        .to_owned();
    let line_ending = LineEnding::detect(&file_text);
    let format = TextFormat { line_ending, bom };
    let text = format.to_editor(file_text);
    let lines = count_lines(&text);
    let read_only = (lines > limits.max_editable_lines).then_some(ReadOnlyReason::TooManyLines {
        lines,
        limit: limits.max_editable_lines,
    });
    Ok(Opened {
        text,
        format,
        baseline: Baseline::of(bytes, modified),
        lines,
        read_only,
    })
}

/// 行数（改行の数。末尾に改行の無い最後の行も 1 行と数える。空なら 0）。
pub fn count_lines(text: &str) -> usize {
    let n = text.bytes().filter(|&b| b == b'\n').count();
    if text.is_empty() || text.ends_with('\n') {
        n
    } else {
        n + 1
    }
}

/// 書き込みの権限が無い・ロックされている。
pub fn write_protection(meta: &std::fs::Metadata) -> Option<ReadOnlyReason> {
    if is_locked(meta) {
        return Some(ReadOnlyReason::Locked);
    }
    meta.permissions()
        .readonly()
        .then_some(ReadOnlyReason::NoWritePermission)
}

/// macOS のロック（uchg・schg）と追記だけ（uappnd・sappnd）。ほかの OS では常に `false`。
#[cfg(target_os = "macos")]
pub fn is_locked(meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt as _;
    // sys/stat.h: UF_IMMUTABLE 0x2、UF_APPEND 0x4、SF_IMMUTABLE 0x20000、SF_APPEND 0x40000
    const LOCK_FLAGS: u32 = 0x2 | 0x4 | 0x20000 | 0x40000;
    meta.st_flags() & LOCK_FLAGS != 0
}

#[cfg(not(target_os = "macos"))]
pub fn is_locked(_meta: &std::fs::Metadata) -> bool {
    false
}

/// 3 桁ごとの区切り（50,000）。
pub fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// バイト数の表示（1024 進。エディタの上限の表示用）。
pub fn format_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} bytes");
    }
    let kb = n as f64 / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KB");
    }
    format!("{:.1} MB", kb / 1024.0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn limits() -> OpenLimits {
        OpenLimits::default()
    }

    #[test]
    fn line_endings_are_detected() {
        assert_eq!(LineEnding::detect("a\nb\n"), LineEnding::Lf);
        assert_eq!(LineEnding::detect("no newline"), LineEnding::Lf);
        assert_eq!(LineEnding::detect("a\r\nb\r\n"), LineEnding::Crlf);
        assert_eq!(LineEnding::detect("a\r\nb\n"), LineEnding::Mixed);
        assert_eq!(LineEnding::detect("a\rb"), LineEnding::Mixed);
    }

    #[test]
    fn crlf_round_trips_and_typed_newlines_follow_the_file() {
        let bytes = "一行目\r\n二行目\r\n".as_bytes();
        let o = decode(bytes, None, limits()).unwrap();
        assert_eq!(o.text, "一行目\n二行目\n");
        assert_eq!(o.format.line_ending, LineEnding::Crlf);
        assert_eq!(
            o.format.encode(&o.text),
            bytes,
            "そのまま保存すると元と同じ"
        );
        // エディタで打った改行（LF）と、貼り付けた CRLF も CRLF にそろう
        let edited = format!("{}三行目\n四\r\n", o.text);
        assert_eq!(
            o.format.encode(&edited),
            "一行目\r\n二行目\r\n三行目\r\n四\r\n".as_bytes()
        );
    }

    #[test]
    fn lf_and_mixed_are_kept_as_is() {
        let lf = decode(b"a\nb", None, limits()).unwrap();
        assert_eq!(lf.format.encode("a\nb\nc"), b"a\nb\nc");
        let mixed_bytes = b"a\r\nb\nc\rd\n";
        let m = decode(mixed_bytes, None, limits()).unwrap();
        assert_eq!(m.format.line_ending, LineEnding::Mixed);
        assert_eq!(m.text.as_bytes(), mixed_bytes, "混在はそろえない");
        assert_eq!(m.format.encode(&m.text), mixed_bytes);
    }

    #[test]
    fn trailing_newline_is_preserved_either_way() {
        for bytes in [&b"x\n"[..], &b"x"[..], &b"x\r\n"[..], &b""[..]] {
            let o = decode(bytes, None, limits()).unwrap();
            assert_eq!(o.format.encode(&o.text), bytes);
        }
        assert_eq!(decode(b"a\nb\n", None, limits()).unwrap().lines, 2);
        assert_eq!(decode(b"a\nb", None, limits()).unwrap().lines, 2);
        assert_eq!(decode(b"", None, limits()).unwrap().lines, 0);
        assert_eq!(decode(b"a\r\nb\r\n", None, limits()).unwrap().lines, 2);
    }

    #[test]
    fn bom_is_removed_for_editing_and_restored() {
        let bytes = b"\xEF\xBB\xBFhello\r\n";
        let o = decode(bytes, None, limits()).unwrap();
        assert!(o.format.bom);
        assert_eq!(o.text, "hello\n");
        assert_eq!(o.format.encode(&o.text), bytes);
    }

    #[test]
    fn binary_non_utf8_and_large_are_refused() {
        assert_eq!(
            decode(b"PNG\0\x01", None, limits()).unwrap_err(),
            OpenError::Binary
        );
        assert_eq!(
            decode(b"caf\xE9", None, limits()).unwrap_err(),
            OpenError::NotUtf8 { utf16: false }
        );
        assert_eq!(
            decode(b"\xFF\xFEa\0", None, limits()).unwrap_err(),
            OpenError::NotUtf8 { utf16: true }
        );
        let small = OpenLimits {
            max_bytes: 4,
            ..limits()
        };
        assert!(matches!(
            decode(b"12345", None, small),
            Err(OpenError::TooLarge { size: 5, limit: 4 })
        ));
        // 日本語は UTF-8 として開ける
        assert!(decode("日本語".as_bytes(), None, limits()).is_ok());
    }

    #[test]
    fn many_lines_open_read_only() {
        let few = OpenLimits {
            max_editable_lines: 3,
            ..limits()
        };
        assert!(decode(b"1\n2\n3\n", None, few).unwrap().read_only.is_none());
        let o = decode(b"1\n2\n3\n4\n", None, few).unwrap();
        assert_eq!(
            o.read_only,
            Some(ReadOnlyReason::TooManyLines { lines: 4, limit: 3 })
        );
        assert!(o.read_only.unwrap().to_string().contains("4 lines"));
    }

    #[test]
    fn baseline_compares_content_not_time() {
        let a = Baseline::of(b"abc", None);
        let b = Baseline::of(b"abc", Some(SystemTime::now()));
        assert!(a.same_content(&b));
        assert!(!a.same_content(&Baseline::of(b"abd", None)));
        assert_eq!(a.hash.len(), 64);
    }

    #[test]
    fn check_disk_detects_changes_and_deletion() {
        let tmp = crate::test_util::TempDir::new("check-disk");
        let p = tmp.0.join("a.txt");
        std::fs::write(&p, "one").unwrap();
        let o = open(&p, limits()).unwrap();
        assert_eq!(check_disk(&p, &o.baseline).unwrap(), DiskCheck::Unchanged);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "one").unwrap(); // 同じ内容（更新時刻だけ変わる）
        assert_eq!(check_disk(&p, &o.baseline).unwrap(), DiskCheck::Unchanged);
        std::fs::write(&p, "two!").unwrap();
        assert!(matches!(
            check_disk(&p, &o.baseline).unwrap(),
            DiskCheck::Changed { ref bytes, .. } if bytes == b"two!"
        ));
        std::fs::remove_file(&p).unwrap();
        assert_eq!(check_disk(&p, &o.baseline).unwrap(), DiskCheck::Deleted);
    }

    #[test]
    fn digits_and_bytes() {
        assert_eq!(group_digits(50_000), "50,000");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1_234_567), "1,234,567");
        assert_eq!(format_bytes(20 * 1024 * 1024), "20.0 MB");
    }
}
