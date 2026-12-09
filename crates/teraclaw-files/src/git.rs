//! Git の状態の取得（S4b）。`git` コマンドを子プロセスで呼び、機械向けの出力を解釈する。
//!
//! 出自: file-classifier（`~/Github/file-classifier`、MIT、利用者のリポジトリ）の
//! `crates/fc-core/src/git_sync.rs`（v1.15.0、0917185）の `run_git_with_input`・`toplevel` を写して
//! 直した。出力をバイト列で受ける（`-z` の NUL 区切りと、UTF-8 でないパスのため）、
//! `--no-optional-locks`・`-c core.fsmonitor=false` を足す、試験のために環境を差し替えられる形
//! （[`Git`]）にした。commit・push の部分は写していない。
//!
//! 守ること:
//! - 引数は配列で渡す（シェルを通さない）。パスは `--literal-pathspecs` で文字どおりに扱う
//! - 時間の上限を付け、過ぎたら子プロセスを止める。出力は別のスレッドで読む（詰まらない）
//! - 端末のプロンプトを出さない（`GIT_TERMINAL_PROMPT=0`）
//! - インデックスのロックを取らない読み取りにする（`--no-optional-locks`・`GIT_OPTIONAL_LOCKS=0`。
//!   `git status` がインデックスを書き換えないので、ファイルの監視が自分の出来事で回り続けない）
//! - **リポジトリの状態を変える操作（add・commit・checkout・reset・stash・push 等）は呼ばない**。
//!   ここにあるのは rev-parse・status・ls-tree・cat-file だけ

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `git status` の時間の上限（数千ファイルのリポジトリでも通常は 1 秒未満）。
pub const STATUS_LIMIT: Duration = Duration::from_secs(15);
/// そのほかの呼び出しの時間の上限。
pub const SHORT_LIMIT: Duration = Duration::from_secs(8);
/// 一覧に出す変更の上限（これを超えた分は数だけ数える）。
pub const MAX_ENTRIES: usize = 20_000;

/// git を呼ぶ方法（プログラムと、足す環境変数）。
#[derive(Clone, Debug)]
pub struct Git {
    pub program: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

impl Default for Git {
    fn default() -> Self {
        Self {
            program: PathBuf::from("git"),
            env: Vec::new(),
        }
    }
}

impl Git {
    /// 利用者・システムの git の設定を読まない呼び方（単体テスト用。グローバルの設定を変えずに
    /// 結果を一定にする）。
    pub fn isolated() -> Self {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        Self {
            program: PathBuf::from("git"),
            env: vec![
                ("GIT_CONFIG_GLOBAL".into(), null.into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ],
        }
    }
}

/// git の呼び出しの失敗。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitError {
    /// `git` が見つからない。
    NotInstalled,
    /// 時間の上限を過ぎた（子プロセスは止めた）。
    TimedOut {
        secs: u64,
    },
    /// git がエラーで終わった。
    Failed {
        code: i32,
        message: String,
    },
    Io(String),
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::NotInstalled => {
                write!(f, "Git is not installed (the git command was not found).")
            }
            GitError::TimedOut { secs } => write!(f, "Git did not finish within {secs} seconds."),
            GitError::Failed { code, message } => {
                if message.is_empty() {
                    write!(f, "Git failed (exit code {code}).")
                } else {
                    write!(f, "Git failed: {message}")
                }
            }
            GitError::Io(e) => write!(f, "Could not run Git: {e}"),
        }
    }
}

impl std::error::Error for GitError {}

/// git の出力。
#[derive(Clone, Debug)]
pub struct GitOutput {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Git {
    /// `dir` で git を動かす（読み取りだけの呼び出しに使う）。
    pub fn run(&self, dir: &Path, args: &[&OsStr], limit: Duration) -> Result<GitOutput, GitError> {
        let mut cmd = Command::new(&self.program);
        cmd.arg("--no-optional-locks")
            .arg("--literal-pathspecs")
            .args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            // エラーの文言を英語にそろえる（画面に出すため。解釈には使わない）
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                GitError::NotInstalled
            } else {
                GitError::Io(e.to_string())
            }
        })?;
        // 出力が多くても詰まらないよう、別のスレッドで読む
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        let out_thread = std::thread::spawn(move || {
            let mut v = Vec::new();
            if let Some(o) = stdout.as_mut() {
                let _ = o.read_to_end(&mut v);
            }
            v
        });
        let err_thread = std::thread::spawn(move || {
            let mut v = Vec::new();
            if let Some(e) = stderr.as_mut() {
                let _ = e.read_to_end(&mut v);
            }
            String::from_utf8_lossy(&v).trim().to_owned()
        });
        let started = Instant::now();
        let mut wait = Duration::from_millis(1);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => return Err(GitError::Io(e.to_string())),
            }
            if started.elapsed() > limit {
                let _ = child.kill();
                let _ = child.wait();
                return Err(GitError::TimedOut {
                    secs: limit.as_secs(),
                });
            }
            std::thread::sleep(wait);
            // 短い呼び出しを待ちすぎないよう、待ち時間は少しずつ伸ばす（最大 20 ms）
            wait = (wait * 2).min(Duration::from_millis(20));
        };
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        Ok(GitOutput {
            code: status.code().unwrap_or(-1),
            stdout,
            stderr,
        })
    }

    fn run_ok(&self, dir: &Path, args: &[&OsStr], limit: Duration) -> Result<Vec<u8>, GitError> {
        let out = self.run(dir, args, limit)?;
        if out.code != 0 {
            return Err(GitError::Failed {
                code: out.code,
                message: first_line(&out.stderr),
            });
        }
        Ok(out.stdout)
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").trim().to_owned()
}

fn os(s: &str) -> &OsStr {
    OsStr::new(s)
}

// ---- リポジトリの検出 ----

/// リポジトリの場所。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoInfo {
    /// 作業ツリーの一番上。
    pub top: PathBuf,
    /// `.git` の実体（ワークツリー・サブモジュールでは別の場所）。
    pub git_dir: PathBuf,
}

/// `dir` を含むリポジトリを調べる。リポジトリでなければ `Ok(None)`。
pub fn repo_info(git: &Git, dir: &Path) -> Result<Option<RepoInfo>, GitError> {
    let out = git.run(
        dir,
        &[
            os("rev-parse"),
            os("--show-toplevel"),
            os("--absolute-git-dir"),
        ],
        SHORT_LIMIT,
    )?;
    if out.code != 0 {
        // リポジトリの外（128）。ベアリポジトリの中も作業ツリーが無いので対象外
        return Ok(None);
    }
    let mut lines = out
        .stdout
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l))
        .filter(|l| !l.is_empty());
    let (Some(top), Some(git_dir)) = (lines.next(), lines.next()) else {
        return Ok(None);
    };
    Ok(Some(RepoInfo {
        top: path_from_bytes(top),
        git_dir: path_from_bytes(git_dir),
    }))
}

// ---- 状態（git status --porcelain=v2 -z --branch） ----

/// ブランチと上流との差。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchInfo {
    /// 今のコミット。まだコミットが無ければ `None`。
    pub oid: Option<String>,
    /// ブランチ名。切り離された HEAD なら `None`。
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

impl BranchInfo {
    /// 画面の表記（ブランチ名、無ければ短いコミット）。
    pub fn label(&self) -> String {
        match (&self.head, &self.oid) {
            (Some(h), _) => h.clone(),
            (None, Some(oid)) => format!("{} (detached)", oid.get(..7).unwrap_or(oid)),
            (None, None) => "(no commits)".into(),
        }
    }
}

/// 変更の種類（画面の印）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Change {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    /// 種類の変更（ファイル ⇄ リンク等）。
    TypeChanged,
    Untracked,
    /// 衝突（マージの途中）。
    Conflicted,
}

impl Change {
    /// 状態の印（`git status -s` に合わせる。衝突は `U`）。
    pub fn mark(self) -> &'static str {
        match self {
            Change::Modified => "M",
            Change::Added => "A",
            Change::Deleted => "D",
            Change::Renamed => "R",
            Change::Copied => "C",
            Change::TypeChanged => "T",
            Change::Untracked => "?",
            Change::Conflicted => "U",
        }
    }

    /// 状態の名前（画面のヒント）。
    pub fn label(self) -> &'static str {
        match self {
            Change::Modified => "Modified",
            Change::Added => "Added",
            Change::Deleted => "Deleted",
            Change::Renamed => "Renamed",
            Change::Copied => "Copied",
            Change::TypeChanged => "Type Changed",
            Change::Untracked => "Untracked",
            Change::Conflicted => "Conflict",
        }
    }
}

/// 変更の 1 件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusEntry {
    /// リポジトリの一番上からの相対パス（`/` 区切り）。
    pub path: PathBuf,
    /// 名前の変更・複製の元（相対）。
    pub orig_path: Option<PathBuf>,
    /// porcelain の `XY`（`.` は変更なし。未追跡は `??`）。
    pub index: char,
    pub worktree: char,
    pub change: Change,
    /// サブモジュール。
    pub submodule: bool,
}

impl StatusEntry {
    /// インデックス（ステージ済み）に変更がある。
    pub fn staged(&self) -> bool {
        !matches!(self.index, '.' | '?' | '!')
    }
}

/// `git status` の結果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: BranchInfo,
    pub entries: Vec<StatusEntry>,
    /// [`MAX_ENTRIES`] を超えて一覧から外した数。
    pub omitted: usize,
}

impl Status {
    pub fn count(&self, change: Change) -> usize {
        self.entries.iter().filter(|e| e.change == change).count()
    }

    pub fn total(&self) -> usize {
        self.entries.len() + self.omitted
    }
}

/// リポジトリの状態を取る。
pub fn status(git: &Git, top: &Path) -> Result<Status, GitError> {
    let out = git.run_ok(
        top,
        &[
            os("status"),
            os("--porcelain=v2"),
            os("-z"),
            os("--branch"),
            os("--untracked-files=all"),
            os("--renames"),
            os("--ignore-submodules=dirty"),
        ],
        STATUS_LIMIT,
    )?;
    Ok(parse_status(&out))
}

/// `git status --porcelain=v2 -z --branch` の出力を解釈する。知らない行は飛ばす。
pub fn parse_status(out: &[u8]) -> Status {
    let mut st = Status::default();
    let mut records = out.split(|&b| b == 0).peekable();
    while let Some(rec) = records.next() {
        if rec.is_empty() {
            continue;
        }
        match rec[0] {
            b'#' => parse_header(rec, &mut st.branch),
            b'1' => {
                // 1 XY sub mH mI mW hH hI path
                if let Some((xy, sub, path)) = fields(rec, 8) {
                    push(&mut st, entry_from(xy, sub, path, None));
                }
            }
            b'2' => {
                // 2 XY sub mH mI mW hH hI Xscore path NUL origPath
                let orig = records.next().map(path_from_bytes);
                if let Some((xy, sub, path)) = fields(rec, 9) {
                    push(&mut st, entry_from(xy, sub, path, orig));
                }
            }
            b'u' => {
                // u XY sub m1 m2 m3 mW h1 h2 h3 path
                if let Some((xy, sub, path)) = fields(rec, 10) {
                    let (index, worktree) = xy_chars(xy);
                    push(
                        &mut st,
                        StatusEntry {
                            path,
                            orig_path: None,
                            index,
                            worktree,
                            change: Change::Conflicted,
                            submodule: sub.first() == Some(&b'S'),
                        },
                    );
                }
            }
            b'?' => {
                if let Some(p) = rec.get(2..) {
                    push(
                        &mut st,
                        StatusEntry {
                            path: path_from_bytes(p),
                            orig_path: None,
                            index: '?',
                            worktree: '?',
                            change: Change::Untracked,
                            submodule: false,
                        },
                    );
                }
            }
            _ => {}
        }
    }
    st
}

fn push(st: &mut Status, e: StatusEntry) {
    if st.entries.len() < MAX_ENTRIES {
        st.entries.push(e);
    } else {
        st.omitted += 1;
    }
}

/// 空白で区切られた先頭の `n` 個のフィールドの後をパスとして返す（パスは空白を含みうる）。
/// 戻り値は (XY, sub, パス)。
fn fields(rec: &[u8], n: usize) -> Option<(&[u8], &[u8], PathBuf)> {
    let mut parts = rec.splitn(n + 1, |&b| b == b' ');
    let _kind = parts.next()?;
    let xy = parts.next()?;
    let sub = parts.next()?;
    for _ in 3..n {
        parts.next()?;
    }
    let path = parts.next()?;
    if path.is_empty() {
        return None;
    }
    Some((xy, sub, path_from_bytes(path)))
}

fn xy_chars(xy: &[u8]) -> (char, char) {
    let c = |i: usize| xy.get(i).map(|&b| b as char).unwrap_or('.');
    (c(0), c(1))
}

fn entry_from(xy: &[u8], sub: &[u8], path: PathBuf, orig: Option<PathBuf>) -> StatusEntry {
    let (index, worktree) = xy_chars(xy);
    // 作業ツリーの変更を優先し、無ければインデックスの変更で決める
    let pick = if worktree != '.' { worktree } else { index };
    let change = match (index, pick) {
        ('R', 'D') | ('C', 'D') => Change::Deleted,
        ('R', _) => Change::Renamed,
        ('C', _) => Change::Copied,
        (_, 'A') => Change::Added,
        (_, 'D') => Change::Deleted,
        (_, 'T') => Change::TypeChanged,
        _ => Change::Modified,
    };
    StatusEntry {
        path,
        orig_path: orig,
        index,
        worktree,
        change,
        submodule: sub.first() == Some(&b'S'),
    }
}

fn parse_header(rec: &[u8], b: &mut BranchInfo) {
    let s = String::from_utf8_lossy(rec);
    let Some(rest) = s.strip_prefix("# ") else {
        return;
    };
    let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
    match key {
        "branch.oid" => b.oid = (value != "(initial)").then(|| value.to_owned()),
        "branch.head" => b.head = (value != "(detached)").then(|| value.to_owned()),
        "branch.upstream" => b.upstream = Some(value.to_owned()),
        "branch.ab" => {
            for part in value.split(' ') {
                if let Some(n) = part.strip_prefix('+') {
                    b.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    b.behind = n.parse().unwrap_or(0);
                }
            }
        }
        _ => {}
    }
}

// ---- HEAD の内容 ----

/// HEAD にあるファイルの内容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeadBlob {
    /// HEAD に無い（未追跡・追加・まだコミットが無い）。
    Missing,
    /// 通常のファイル（実行属性を含む）とシンボリックリンク（中身はリンク先の文字列）。
    Blob { bytes: Vec<u8>, mode: String },
    /// 上限より大きい（読んでいない）。
    TooLarge { size: u64 },
    /// サブモジュール等、ファイルでない。
    NotAFile,
}

/// `HEAD:<rel>` の内容を読む（`rel` はリポジトリの一番上からの相対パス）。`max_bytes` を超える
/// ものは読まない。フィルター（改行の変換・LFS 等）は通さない（外部のコマンドを動かさないため）。
pub fn head_blob(git: &Git, top: &Path, rel: &Path, max_bytes: u64) -> Result<HeadBlob, GitError> {
    // ls-tree -l -z HEAD -- <rel> → "<mode> <type> <oid> <size>\t<path>\0"
    let mut args: Vec<&OsStr> = vec![
        os("ls-tree"),
        os("-l"),
        os("-z"),
        os("--full-tree"),
        os("HEAD"),
        os("--"),
    ];
    let rel_os = git_path_arg(rel);
    args.push(&rel_os);
    let out = git.run(top, &args, SHORT_LIMIT)?;
    if out.code != 0 {
        // まだコミットが無い（HEAD が無い）
        return Ok(HeadBlob::Missing);
    }
    let Some(rec) = out.stdout.split(|&b| b == 0).find(|r| !r.is_empty()) else {
        return Ok(HeadBlob::Missing);
    };
    let Some(tab) = rec.iter().position(|&b| b == b'\t') else {
        return Ok(HeadBlob::Missing);
    };
    let meta = String::from_utf8_lossy(&rec[..tab]);
    let mut it = meta.split_whitespace();
    let (Some(mode), Some(kind), Some(oid), size) = (it.next(), it.next(), it.next(), it.next())
    else {
        return Ok(HeadBlob::Missing);
    };
    if kind != "blob" {
        return Ok(HeadBlob::NotAFile);
    }
    let size: u64 = size.and_then(|s| s.parse().ok()).unwrap_or(0);
    if size > max_bytes {
        return Ok(HeadBlob::TooLarge { size });
    }
    let bytes = git.run_ok(top, &[os("cat-file"), os("blob"), os(oid)], SHORT_LIMIT)?;
    Ok(HeadBlob::Blob {
        bytes,
        mode: mode.to_owned(),
    })
}

/// git に渡すパス（Windows でも `/` 区切り）。
fn git_path_arg(rel: &Path) -> OsString {
    if cfg!(windows) {
        OsString::from(rel.to_string_lossy().replace('\\', "/"))
    } else {
        rel.as_os_str().to_owned()
    }
}

/// git の出力のパス（バイト列）をパスにする。Unix では UTF-8 でないパスもそのまま保つ。
#[cfg(unix)]
pub fn path_from_bytes(b: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(b))
}

/// git の出力のパス（バイト列）をパスにする（Windows の git は UTF-8 で出す）。
#[cfg(not(unix))]
pub fn path_from_bytes(b: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(b).replace('/', "\\"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::fs;

    /// 試験用のリポジトリを作る git（利用者の設定を読まず、名前とメールはその場で渡す）。
    fn sh(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=teraclaw test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn repo(tag: &str) -> TempDir {
        let t = TempDir::new(tag);
        sh(&t.0, &["init", "-q"]);
        t
    }

    fn find<'a>(st: &'a Status, p: &str) -> &'a StatusEntry {
        st.entries
            .iter()
            .find(|e| e.path == Path::new(p))
            .unwrap_or_else(|| panic!("{p} not in {:?}", st.entries))
    }

    #[test]
    fn parses_headers_and_all_kinds() {
        let out = b"# branch.oid 0123456789abcdef\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -3\0\
1 .M N... 100644 100644 100644 aa bb src/a b.rs\0\
1 A. N... 000000 100644 100644 00 cc new.txt\0\
2 R. N... 100644 100644 100644 aa aa R100 to name.rs\0from name.rs\0\
u UU N... 100644 100644 100644 100644 a b c conflict.rs\0\
? \xe6\x97\xa5\xe6\x9c\xac/\xe3\x83\x95\xe3\x82\xa1\xe3\x82\xa4\xe3\x83\xab.md\0\
1 .D N... 100644 100644 000000 aa aa gone.rs\0";
        let st = parse_status(out);
        assert_eq!(st.branch.head.as_deref(), Some("main"));
        assert_eq!(st.branch.upstream.as_deref(), Some("origin/main"));
        assert_eq!((st.branch.ahead, st.branch.behind), (2, 3));
        assert_eq!(st.entries.len(), 6);
        assert_eq!(find(&st, "src/a b.rs").change, Change::Modified);
        assert!(!find(&st, "src/a b.rs").staged());
        assert_eq!(find(&st, "new.txt").change, Change::Added);
        assert!(find(&st, "new.txt").staged());
        let r = find(&st, "to name.rs");
        assert_eq!(r.change, Change::Renamed);
        assert_eq!(r.orig_path.as_deref(), Some(Path::new("from name.rs")));
        assert_eq!(find(&st, "conflict.rs").change, Change::Conflicted);
        assert_eq!(find(&st, "日本/ファイル.md").change, Change::Untracked);
        assert_eq!(find(&st, "gone.rs").change, Change::Deleted);
        assert_eq!(Change::Conflicted.mark(), "U");
    }

    #[test]
    fn initial_and_detached_heads() {
        let st = parse_status(b"# branch.oid (initial)\0# branch.head main\0");
        assert_eq!(st.branch.oid, None);
        assert_eq!(st.branch.label(), "main");
        let st = parse_status(b"# branch.oid 0123456789ab\0# branch.head (detached)\0");
        assert_eq!(st.branch.head, None);
        assert_eq!(st.branch.label(), "0123456 (detached)");
    }

    #[test]
    fn entry_limit_counts_the_rest() {
        let mut out = Vec::new();
        for i in 0..(MAX_ENTRIES + 5) {
            out.extend_from_slice(format!("? f{i}\0").as_bytes());
        }
        let st = parse_status(&out);
        assert_eq!(st.entries.len(), MAX_ENTRIES);
        assert_eq!(st.omitted, 5);
        assert_eq!(st.total(), MAX_ENTRIES + 5);
    }

    #[test]
    fn not_a_repository_is_none() {
        let t = TempDir::new("git-none");
        assert_eq!(repo_info(&Git::isolated(), &t.0).unwrap(), None);
    }

    #[test]
    fn real_repository_status_and_head_blob() {
        let t = repo("git-real");
        let d = &t.0;
        fs::write(d.join("keep.txt"), "one\ntwo\n").unwrap();
        fs::write(d.join("old name.txt"), "rename me\n").unwrap();
        fs::create_dir_all(d.join("日本語")).unwrap();
        fs::write(d.join("日本語/メモ 1.md"), "あ\n").unwrap();
        fs::write(d.join("del.txt"), "x\n").unwrap();
        sh(d, &["add", "-A"]);
        sh(d, &["commit", "-q", "-m", "first"]);

        let git = Git::isolated();
        // まだ変更が無い
        let info = repo_info(&git, &d.join("日本語")).unwrap().unwrap();
        assert_eq!(fs::canonicalize(&info.top).unwrap(), *d);
        assert!(info.git_dir.ends_with(".git"));
        let st = status(&git, d).unwrap();
        assert!(st.entries.is_empty(), "{:?}", st.entries);
        assert_eq!(st.branch.head.as_deref(), Some("main"));

        // 変更・名前の変更（ステージ）・削除・未追跡（日本語と空白）
        fs::write(d.join("keep.txt"), "one\nTWO\n").unwrap();
        sh(d, &["mv", "old name.txt", "new name.txt"]);
        fs::remove_file(d.join("del.txt")).unwrap();
        fs::write(d.join("日本語/新しい ファイル.txt"), "い\n").unwrap();
        let st = status(&git, d).unwrap();
        assert_eq!(find(&st, "keep.txt").change, Change::Modified);
        let r = find(&st, "new name.txt");
        assert_eq!(r.change, Change::Renamed);
        assert_eq!(r.orig_path.as_deref(), Some(Path::new("old name.txt")));
        assert_eq!(find(&st, "del.txt").change, Change::Deleted);
        assert_eq!(
            find(&st, "日本語/新しい ファイル.txt").change,
            Change::Untracked
        );

        // HEAD の内容
        let b = head_blob(&git, d, Path::new("keep.txt"), 1 << 20).unwrap();
        assert_eq!(
            b,
            HeadBlob::Blob {
                bytes: b"one\ntwo\n".to_vec(),
                mode: "100644".into()
            }
        );
        let b = head_blob(&git, d, Path::new("日本語/メモ 1.md"), 1 << 20).unwrap();
        assert!(matches!(b, HeadBlob::Blob { ref bytes, .. } if bytes == "あ\n".as_bytes()));
        assert_eq!(
            head_blob(&git, d, Path::new("日本語/新しい ファイル.txt"), 1 << 20).unwrap(),
            HeadBlob::Missing
        );
        assert_eq!(
            head_blob(&git, d, Path::new("keep.txt"), 3).unwrap(),
            HeadBlob::TooLarge { size: 8 }
        );
        // `*` 等はパスの指定として広がらない（--literal-pathspecs）
        assert_eq!(
            head_blob(&git, d, Path::new("*.txt"), 1 << 20).unwrap(),
            HeadBlob::Missing
        );
    }

    #[test]
    fn status_does_not_write_the_index() {
        let t = repo("git-nolock");
        let d = &t.0;
        fs::write(d.join("a.txt"), "a\n").unwrap();
        sh(d, &["add", "-A"]);
        sh(d, &["commit", "-q", "-m", "first"]);
        // 更新時刻だけを変えると、普通の `git status` はインデックスを書き直す
        let index = d.join(".git/index");
        let before = fs::metadata(&index).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        fs::write(d.join("a.txt"), "a\n").unwrap();
        let st = status(&Git::isolated(), d).unwrap();
        assert!(st.entries.is_empty());
        let after = fs::metadata(&index).unwrap().modified().unwrap();
        assert_eq!(before, after, "git status rewrote the index");
    }

    #[test]
    fn conflicts_are_detected() {
        let t = repo("git-conflict");
        let d = &t.0;
        fs::write(d.join("c.txt"), "base\n").unwrap();
        sh(d, &["add", "-A"]);
        sh(d, &["commit", "-q", "-m", "base"]);
        sh(d, &["checkout", "-q", "-b", "other"]);
        fs::write(d.join("c.txt"), "other\n").unwrap();
        sh(d, &["commit", "-q", "-am", "other"]);
        sh(d, &["checkout", "-q", "main"]);
        fs::write(d.join("c.txt"), "mine\n").unwrap();
        sh(d, &["commit", "-q", "-am", "mine"]);
        // マージは衝突で失敗する（終了コード 1）ので、結果は見ない
        let _ = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .arg("-C")
            .arg(d)
            .args(["merge", "-q", "other"])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        let st = status(&Git::isolated(), d).unwrap();
        assert_eq!(find(&st, "c.txt").change, Change::Conflicted);
    }

    #[test]
    fn timeout_stops_the_child() {
        // git の代わりに、引数を無視して眠るだけのスクリプトを動かし、時間の上限で止まることを確かめる
        let t = TempDir::new("git-timeout");
        let script = t.0.join("slow-git.sh");
        fs::write(&script, "#!/bin/sh\nsleep 5\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let git = Git {
            program: script,
            env: Vec::new(),
        };
        let started = Instant::now();
        let r = git.run(&t.0, &[os("status")], Duration::from_millis(300));
        assert!(matches!(r, Err(GitError::TimedOut { .. })), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(3));
        let missing = Git {
            program: PathBuf::from("/nonexistent/git-for-teraclaw"),
            env: Vec::new(),
        };
        assert_eq!(
            missing.run(&t.0, &[], SHORT_LIMIT).unwrap_err(),
            GitError::NotInstalled
        );
    }
}
