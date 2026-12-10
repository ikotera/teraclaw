//! 木でのファイル操作（S4c。R-024・R-041）: 新しいファイル・新しいフォルダ・名前の変更・移動・
//! ゴミ箱と、その取り消し（⌘Z）。PLAN §5 の「計画 → プレビュー → 記録 → 実行 → 取り消し」。
//!
//! 1. 計画（[`plan`]）: 名前の検証、元が在るか、移す先に同じ名前が無いか、自分の中へ移さないか、
//!    移す先がフォルダか。ここで止まったものはディスクに何もしない
//! 2. プレビュー: 画面が計画を見せる（ゴミ箱だけは確認を出す。Finder・Zed と同じ）
//! 3. 予定の記録（[`perform`] の最初）: 何をどこからどこへ動かすかを記録（[`OpLog`]。既定は設定
//!    フォルダの `file-ops/journal.jsonl`）に 1 行足し、ディスクに届くまで待つ（`fsync`。macOS は
//!    `F_FULLFSYNC`）。**これに失敗したらディスクを一切変えずに止める**
//! 4. 実行: どの操作も既存の項目を上書きしない原子的な操作だけで行う
//!    - 新規: 「無ければ作る」（`create_new`・`create_dir`）
//!    - 名前の変更・移動・取り消しでの復元（ゴミ箱からの戻しを含む）・試験用のゴミ箱
//!      （[`FolderTrash`]）: [`rename_noreplace`]（macOS は `renameatx_np(RENAME_EXCL)`、Linux は
//!      `renameat2(RENAME_NOREPLACE)`。`rustix` の安全なバインディングで、unsafe を書かない）。
//!      移す先に何かあればカーネルが断る（確かめてから rename する間の隙が無い）。これを持たない OS・
//!      ファイルシステムでは [`OpError::Unsupported`] で失敗する（上書きしうる rename に戻さない）
//!    - ゴミ箱: OS のゴミ箱（[`Trash`]。macOS は `teraclaw-mac` の `NSFileManager`）
//!    - ボリュームをまたぐコピー＋削除はしない
//! 5. 完了の記録: 実行の後の場所と識別（デバイス・inode）を 1 行足す。これに失敗したら、変更は
//!    済んでいるが **取り消しの対象にしない**（[`Performed::record_error`]）
//! 6. 取り消し（[`undo`]）: 記録を読み、その操作が「完了の記録あり・取り消しの予定なし」のときだけ
//!    進む（予定だけで完了の無いもの＝途中で止まった操作は、状態が分からないので戻さない）。実行の後に
//!    誰かが触っていないかを確かめ、取り消しの予定を記録して同期し（失敗したら何もしない）、上書きしない
//!    操作で戻し、取り消しの完了を記録する
//!
//! 起動のときに、予定だけで完了の無い操作（途中で終わった操作）を [`Journal::unresolved`] で探し、画面で
//! 知らせてから [`JournalEntry::Abandoned`] を足して、取り消しの対象から外す。
//!
//! 残る限界: 新規ファイルの取り消しは、ファイルを同じフォルダの隠れた名前へ原子的に移して（その時点の
//! 中身を確かめてから）消す。移した後・消す前に、そのファイルを既に開いていたプロセスが書いた内容は
//! 失われうる（新規の空のファイルに限る）。
//!
//! 出自: file-classifier（`~/Github/file-classifier`、MIT、利用者のリポジトリ）の `fc-core/src/exec.rs`
//! の「実行 → 記録 → 取り消し（実行の後の状態を確かめてから戻す）」の型と、`fc-core/src/journal.rs` の
//! JSON Lines の記録を写して、単一の操作に簡単にし、予定の先書きを足した（計画の型 `plan.rs` はタグ用
//! なので写していない）。

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// 操作の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    NewFile,
    NewFolder,
    Rename,
    Move,
    Trash,
}

impl OpKind {
    pub fn label(self) -> &'static str {
        match self {
            OpKind::NewFile => "new_file",
            OpKind::NewFolder => "new_folder",
            OpKind::Rename => "rename",
            OpKind::Move => "move",
            OpKind::Trash => "trash",
        }
    }
}

/// 利用者の依頼。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    NewFile { dir: PathBuf, name: String },
    NewFolder { dir: PathBuf, name: String },
    Rename { path: PathBuf, new_name: String },
    Move { path: PathBuf, into: PathBuf },
    Trash { path: PathBuf },
}

/// 検証の済んだ計画（まだ何もしていない）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub kind: OpKind,
    /// 元（新規では `None`）。
    pub from: Option<PathBuf>,
    /// 先（ゴミ箱では元と同じ。実際の行き先は実行の後に分かる）。
    pub to: PathBuf,
    pub is_dir: bool,
    /// フォルダの中の項目の数（ゴミ箱の確認に出す。数えきれなければ上限で止めた数）。
    pub contents: Option<usize>,
}

/// 項目の識別（実行の後に誰かが入れ替えていないかを確かめる）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

/// 実行の前の予定（記録に先に書く）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub id: String,
    pub time_ms: u64,
    pub kind: OpKind,
    pub from: Option<PathBuf>,
    /// 予定の行き先（ゴミ箱では元と同じ。実際のゴミ箱の中の場所は完了の記録に書く）。
    pub to: PathBuf,
    pub is_dir: bool,
    /// 実行の前の元の識別。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<FileId>,
}

/// 実行の結果（取り消しの材料）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    pub id: String,
    pub time_ms: u64,
    pub kind: OpKind,
    /// 元（新規では `None`）。
    pub from: Option<PathBuf>,
    /// 実行の後の場所（ゴミ箱ではゴミ箱の中のパス）。
    pub to: PathBuf,
    pub is_dir: bool,
    /// 実行の後の識別（取れない OS では `None`。そのときは種類と在るかだけを確かめる）。
    pub file_id: Option<FileId>,
}

/// 失敗。どの段で止まったかに関わらず、ディスクを変えていないか、変えた分を戻せないときはその旨を言う。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpError {
    InvalidName(String),
    NotFound(PathBuf),
    AlreadyExists(PathBuf),
    NotAFolder(PathBuf),
    /// フォルダを自分の中へ移そうとした。
    IntoItself,
    /// 同じ場所へ移す（何もしない）。
    SameLocation,
    /// 別のボリュームへの移動（コピー＋削除はしない）。
    CrossDevice,
    /// 上書きしない rename をこの OS・ファイルシステムが持たない（何もしていない）。
    Unsupported(String),
    Io {
        stage: &'static str,
        message: String,
    },
    Trash(String),
    /// 取り消しの前に確かめたら、実行の後に変わっていた（戻していない）。
    Changed(String),
    /// 予定を記録できなかった（ディスクは何も変えていない）。
    Journal(String),
    /// 記録の上で取り消せない状態（完了の記録が無い、途中で止まった、取り消し済み等）。戻していない。
    NotUndoable(String),
    /// 途中で止まり、元にも戻せなかった（項目が `at` に残っている）。
    Stranded {
        at: PathBuf,
        message: String,
    },
}

impl OpError {
    /// ディスクを変えておらず、同じ操作をもう一度試してよい失敗か（取り消しの列に戻す判断）。
    pub fn nothing_changed(&self) -> bool {
        !matches!(self, OpError::Stranded { .. })
    }
}

impl fmt::Display for OpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = |p: &Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string())
        };
        match self {
            OpError::InvalidName(why) => write!(f, "Invalid name: {why}"),
            OpError::NotFound(p) => write!(f, "“{}” no longer exists.", name(p)),
            OpError::AlreadyExists(p) => write!(
                f,
                "An item named “{}” already exists in this location.",
                name(p)
            ),
            OpError::NotAFolder(p) => write!(f, "“{}” is not a folder.", name(p)),
            OpError::IntoItself => write!(f, "A folder cannot be moved into itself."),
            OpError::SameLocation => write!(f, "The item is already in this folder."),
            OpError::CrossDevice => write!(
                f,
                "Moving to another volume is not supported here. Use Finder to copy it."
            ),
            OpError::Unsupported(m) => write!(
                f,
                "This volume cannot rename without the risk of replacing another item ({m}). Nothing was changed."
            ),
            OpError::Io { stage, message } => write!(f, "Could not {stage}: {message}"),
            OpError::Trash(m) => write!(f, "Could not move to the Trash: {m}"),
            OpError::Changed(m) => write!(f, "Not undone: {m}"),
            OpError::Journal(m) => write!(
                f,
                "Could not record the file operation, so nothing was changed: {m}"
            ),
            OpError::NotUndoable(m) => write!(f, "Not undone: {m}"),
            OpError::Stranded { at, message } => write!(
                f,
                "The operation stopped halfway: {message} The item is at “{}”.",
                at.display()
            ),
        }
    }
}

impl std::error::Error for OpError {}

/// ゴミ箱。成功したらゴミ箱の中でのパスを返す（取り消しはそこから元へ戻す）。
pub trait Trash: Send + Sync {
    fn trash(&self, path: &Path) -> Result<PathBuf, String>;
}

/// フォルダをゴミ箱の代わりにする（試験用・`TERACLAW_TRASH_DIR`。同じボリュームの中で、上書きしない
/// rename で入れる。名前がぶつかったら「名前 2」…で試し直す）。
#[derive(Clone, Debug)]
pub struct FolderTrash {
    pub dir: PathBuf,
}

impl Trash for FolderTrash {
    fn trash(&self, path: &Path) -> Result<PathBuf, String> {
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let name = path
            .file_name()
            .ok_or_else(|| "no file name".to_owned())?
            .to_string_lossy()
            .into_owned();
        for _ in 0..1000 {
            let dest = unique_in(&self.dir, &name);
            match rename_noreplace(path, &dest) {
                Ok(()) => return Ok(dest),
                // 選んだ名前を誰かが先に使った: 次の名前で試す
                Err(RenameError::Exists) => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("could not find a free name in the trash folder".into())
    }
}

/// `dir` の中で `name` と重ならない名前（Finder と同じく「名前 2」「名前 3」…）。
pub fn unique_in(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 2.. {
        let p = dir.join(format!("{stem} {n}{ext}"));
        if fs::symlink_metadata(&p).is_err() {
            return p;
        }
    }
    first
}

/// 名前（1 つの項目の名前。パスの区切りを含まない）を確かめる。
pub fn validate_name(name: &str) -> Result<(), OpError> {
    let bad = |m: &str| Err(OpError::InvalidName(m.to_owned()));
    if name.trim().is_empty() {
        return bad("the name is empty.");
    }
    if name == "." || name == ".." {
        return bad("“.” and “..” cannot be used.");
    }
    if name.contains('/') {
        return bad("a name cannot contain “/”.");
    }
    if name.contains('\0') {
        return bad("a name cannot contain a NUL character.");
    }
    if name.len() > 255 {
        return bad("the name is longer than 255 bytes.");
    }
    Ok(())
}

fn file_id(meta: &fs::Metadata) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(FileId {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// 同じ項目か（識別が取れない OS では種類が同じなら同じとみなす）。
fn same_item(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    match (file_id(a), file_id(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a.file_type() == b.file_type(),
    }
}

/// フォルダの中身の数（上限で止める）。
fn count_contents(dir: &Path, limit: usize) -> usize {
    let mut n = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            n += 1;
            if n >= limit {
                return n;
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(e.path());
            }
        }
    }
    n
}

/// 確認に出す中身の数の上限。
pub const CONTENTS_LIMIT: usize = 10_000;

/// 依頼を検証して計画にする（ディスクは読むだけ）。
pub fn plan(req: &Request) -> Result<Plan, OpError> {
    match req {
        Request::NewFile { dir, name } | Request::NewFolder { dir, name } => {
            validate_name(name)?;
            let meta = fs::metadata(dir).map_err(|_| OpError::NotFound(dir.clone()))?;
            if !meta.is_dir() {
                return Err(OpError::NotAFolder(dir.clone()));
            }
            let to = dir.join(name);
            if fs::symlink_metadata(&to).is_ok() {
                return Err(OpError::AlreadyExists(to));
            }
            let is_dir = matches!(req, Request::NewFolder { .. });
            Ok(Plan {
                kind: if is_dir {
                    OpKind::NewFolder
                } else {
                    OpKind::NewFile
                },
                from: None,
                to,
                is_dir,
                contents: None,
            })
        }
        Request::Rename { path, new_name } => {
            validate_name(new_name)?;
            let meta = fs::symlink_metadata(path).map_err(|_| OpError::NotFound(path.clone()))?;
            let parent = path
                .parent()
                .ok_or_else(|| OpError::NotFound(path.clone()))?;
            let to = parent.join(new_name);
            if to == *path {
                return Err(OpError::SameLocation);
            }
            // 大文字と小文字だけの変更（大文字小文字を区別しないボリューム）は同じ項目なので重ならない
            if let Ok(existing) = fs::symlink_metadata(&to)
                && !same_item(&existing, &meta)
            {
                return Err(OpError::AlreadyExists(to));
            }
            Ok(Plan {
                kind: OpKind::Rename,
                from: Some(path.clone()),
                to,
                is_dir: meta.is_dir(),
                contents: None,
            })
        }
        Request::Move { path, into } => {
            let meta = fs::symlink_metadata(path).map_err(|_| OpError::NotFound(path.clone()))?;
            let into_meta = fs::metadata(into).map_err(|_| OpError::NotFound(into.clone()))?;
            if !into_meta.is_dir() {
                return Err(OpError::NotAFolder(into.clone()));
            }
            if path.parent() == Some(into.as_path()) {
                return Err(OpError::SameLocation);
            }
            // 自分の中へ（文字の上でも、リンクをたどった実体でも）
            if meta.is_dir() {
                let real_src = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                let real_into = fs::canonicalize(into).unwrap_or_else(|_| into.clone());
                if into.starts_with(path) || real_into.starts_with(&real_src) {
                    return Err(OpError::IntoItself);
                }
            }
            let name = path
                .file_name()
                .ok_or_else(|| OpError::NotFound(path.clone()))?;
            let to = into.join(name);
            if fs::symlink_metadata(&to).is_ok() {
                return Err(OpError::AlreadyExists(to));
            }
            Ok(Plan {
                kind: OpKind::Move,
                from: Some(path.clone()),
                to,
                is_dir: meta.is_dir(),
                contents: None,
            })
        }
        Request::Trash { path } => {
            let meta = fs::symlink_metadata(path).map_err(|_| OpError::NotFound(path.clone()))?;
            let is_dir = meta.is_dir();
            Ok(Plan {
                kind: OpKind::Trash,
                from: Some(path.clone()),
                to: path.clone(),
                is_dir,
                contents: is_dir.then(|| count_contents(path, CONTENTS_LIMIT)),
            })
        }
    }
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn new_id() -> String {
    format!(
        "{}-{}-{}",
        now_ms(),
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

fn io_err(stage: &'static str) -> impl Fn(io::Error) -> OpError {
    move |e| OpError::Io {
        stage,
        message: e.to_string(),
    }
}

/// [`rename_noreplace`] の失敗。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenameError {
    /// 移す先に既に何かある（何もしていない）。
    Exists,
    /// 元が無い。
    NotFound,
    /// 別のボリューム（何もしていない）。
    CrossDevice,
    /// 上書きしない rename をこの OS・ファイルシステムが持たない（何もしていない）。
    Unsupported(String),
    Other(String),
}

impl fmt::Display for RenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenameError::Exists => write!(f, "an item already exists at the destination"),
            RenameError::NotFound => write!(f, "the item no longer exists"),
            RenameError::CrossDevice => write!(f, "the destination is on another volume"),
            RenameError::Unsupported(m) | RenameError::Other(m) => write!(f, "{m}"),
        }
    }
}

/// 上書きしない rename（原子的。移す先に何かあれば [`RenameError::Exists`] で何もしない）。
///
/// macOS は `renameatx_np(.., RENAME_EXCL)`、Linux は `renameat2(.., RENAME_NOREPLACE)` を `rustix` の
/// 安全なバインディングで呼ぶ。持たない OS・ファイルシステムでは [`RenameError::Unsupported`]
/// （普通の rename には戻さない）。
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn rename_noreplace(from: &Path, to: &Path) -> Result<(), RenameError> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(|e| match e {
        Errno::EXIST => RenameError::Exists,
        Errno::NOENT => RenameError::NotFound,
        Errno::XDEV => RenameError::CrossDevice,
        // 関数が無い（古い OS）・フラグを受け付けないファイルシステム
        Errno::NOSYS | Errno::NOTSUP | Errno::OPNOTSUPP | Errno::INVAL => {
            RenameError::Unsupported(format!("no-replace rename is unavailable: {e}"))
        }
        e => RenameError::Other(io::Error::from(e).to_string()),
    })
}

/// 上書きしない rename を持たない OS（いまは Windows 等）: 何もせずに失敗する。
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn rename_noreplace(_from: &Path, _to: &Path) -> Result<(), RenameError> {
    Err(RenameError::Unsupported(
        "no-replace rename is not implemented on this OS".into(),
    ))
}

fn rename_op_err(e: RenameError, from: &Path, to: &Path, stage: &'static str) -> OpError {
    match e {
        RenameError::Exists => OpError::AlreadyExists(to.to_path_buf()),
        RenameError::NotFound => OpError::NotFound(from.to_path_buf()),
        RenameError::CrossDevice => OpError::CrossDevice,
        RenameError::Unsupported(m) => OpError::Unsupported(m),
        RenameError::Other(message) => OpError::Io { stage, message },
    }
}

/// 名前の変更・移動・戻し。`to` に `from` と同じ項目が見えるとき（大文字と小文字だけの変更を、
/// 区別しないボリュームで行う）は、同じフォルダの隠れた名前を経由する（どちらの段も上書きしない）。
fn move_item(from: &Path, to: &Path, op_id: &str, stage: &'static str) -> Result<(), OpError> {
    let src = fs::symlink_metadata(from).map_err(|_| OpError::NotFound(from.to_path_buf()))?;
    let case_only = fs::symlink_metadata(to).is_ok_and(|t| same_item(&t, &src));
    if !case_only {
        return rename_noreplace(from, to).map_err(|e| rename_op_err(e, from, to, stage));
    }
    let parent = from
        .parent()
        .ok_or_else(|| OpError::NotFound(from.to_path_buf()))?;
    let hold = parent.join(format!(".teraclaw-rename-{op_id}"));
    rename_noreplace(from, &hold).map_err(|e| rename_op_err(e, from, &hold, stage))?;
    match rename_noreplace(&hold, to) {
        Ok(()) => Ok(()),
        Err(e) => {
            let err = rename_op_err(e, &hold, to, stage);
            match rename_noreplace(&hold, from) {
                Ok(()) => Err(err),
                Err(back) => Err(OpError::Stranded {
                    at: hold,
                    message: format!("{err} It could not be put back either ({back})."),
                }),
            }
        }
    }
}

/// ディレクトリの項目の作成・名前の変更を、ディスクに届けるための同期（macOS は `F_FULLFSYNC`）。
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

fn sync_parent(path: &Path) {
    // 同期の失敗は、操作そのものの失敗にはしない（操作は済んでいる）
    if let Some(p) = path.parent() {
        let _ = sync_dir(p);
    }
}

/// 計画を実行する（記録の先書きなし。[`perform`] からだけ呼ぶ）。移す先の有無を先に確かめない
/// （確かめるのは [`plan`]。実行での守りは上書きしない操作そのもの）。
fn apply(plan: &Plan, op_id: &str, trash: &dyn Trash) -> Result<PathBuf, OpError> {
    match plan.kind {
        OpKind::NewFile => {
            let f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&plan.to)
                .map_err(|e| {
                    if e.kind() == io::ErrorKind::AlreadyExists {
                        OpError::AlreadyExists(plan.to.clone())
                    } else {
                        io_err("create the file")(e)
                    }
                })?;
            f.sync_all().map_err(io_err("create the file"))?;
            sync_parent(&plan.to);
            Ok(plan.to.clone())
        }
        OpKind::NewFolder => {
            fs::create_dir(&plan.to).map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    OpError::AlreadyExists(plan.to.clone())
                } else {
                    io_err("create the folder")(e)
                }
            })?;
            sync_parent(&plan.to);
            Ok(plan.to.clone())
        }
        OpKind::Rename | OpKind::Move => {
            let from = plan.from.as_ref().ok_or(OpError::SameLocation)?;
            move_item(from, &plan.to, op_id, "rename")?;
            sync_parent(&plan.to);
            if plan.kind == OpKind::Move {
                sync_parent(from);
            }
            Ok(plan.to.clone())
        }
        OpKind::Trash => {
            let from = plan.from.as_ref().ok_or(OpError::SameLocation)?;
            if fs::symlink_metadata(from).is_err() {
                return Err(OpError::NotFound(from.clone()));
            }
            trash.trash(from).map_err(OpError::Trash)
        }
    }
}

/// [`perform`] の結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Performed {
    pub done: Done,
    /// 完了を記録できなかった（変更は済んでいる）。`Some` のときは取り消しの列に積まない
    /// （記録の上でも取り消せない状態になっている）。
    pub record_error: Option<String>,
}

/// 予定を記録して同期し、実行し、完了を記録する（バックグラウンドのスレッドで呼ぶ）。
///
/// 予定を記録できなければ [`OpError::Journal`] で、ディスクは何も変えない。
pub fn perform(plan: &Plan, trash: &dyn Trash, log: &dyn OpLog) -> Result<Performed, OpError> {
    let id = new_id();
    let source_id = plan
        .from
        .as_ref()
        .and_then(|f| fs::symlink_metadata(f).ok())
        .and_then(|m| file_id(&m));
    let intent = Intent {
        id: id.clone(),
        time_ms: now_ms(),
        kind: plan.kind,
        from: plan.from.clone(),
        to: plan.to.clone(),
        is_dir: plan.is_dir,
        source_id,
    };
    log.append(&JournalEntry::Intent(intent))
        .map_err(|e| OpError::Journal(e.to_string()))?;
    let to = match apply(plan, &id, trash) {
        Ok(to) => to,
        Err(e) => {
            // 何も変えていない（Stranded を除く）。記録できなくても、予定だけの行は起動時に
            // 「途中で止まった」として知らせるだけで、取り消しの対象にはならない
            if e.nothing_changed() {
                let _ = log.append(&JournalEntry::Aborted {
                    id,
                    time_ms: now_ms(),
                });
            }
            return Err(e);
        }
    };
    let file_id = fs::symlink_metadata(&to).ok().and_then(|m| file_id(&m));
    let done = Done {
        id,
        time_ms: now_ms(),
        kind: plan.kind,
        from: plan.from.clone(),
        to,
        is_dir: plan.is_dir,
        file_id,
    };
    let record_error = log
        .append(&JournalEntry::Done(done.clone()))
        .err()
        .map(|e| e.to_string());
    Ok(Performed { done, record_error })
}

/// 取り消しの結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undone {
    /// 戻した後のパス（新規の取り消しでは `None`）。
    pub restored: Option<PathBuf>,
    /// 取り消しで消えたパス（新規の取り消し・移した先）。
    pub removed: PathBuf,
    /// 取り消しの完了を記録できなかった（戻すのは済んでいる。記録の上では二度と取り消さない）。
    pub record_error: Option<String>,
}

/// 取り消す。記録の上で取り消せる状態でなければ [`OpError::NotUndoable`]、実行の後に変わっていたら
/// [`OpError::Changed`]、取り消しの予定を記録できなければ [`OpError::Journal`]（どれも戻していない）。
pub fn undo(done: &Done, log: &dyn OpLog) -> Result<Undone, OpError> {
    match log.entries() {
        Ok(entries) => match op_state(&entries, &done.id) {
            OpState::Committed => {}
            other => return Err(OpError::NotUndoable(other.reason().into())),
        },
        Err(e) => return Err(OpError::Journal(format!("could not read the record: {e}"))),
    }
    check_before_undo(done)?;
    log.append(&JournalEntry::UndoIntent {
        id: done.id.clone(),
        time_ms: now_ms(),
    })
    .map_err(|e| OpError::Journal(e.to_string()))?;
    let result = reverse(done);
    match result {
        Ok((restored, removed)) => {
            let record_error = log
                .append(&JournalEntry::Undone {
                    id: done.id.clone(),
                    time_ms: now_ms(),
                })
                .err()
                .map(|e| e.to_string());
            Ok(Undone {
                restored,
                removed,
                record_error,
            })
        }
        Err(e) => {
            if e.nothing_changed() {
                let _ = log.append(&JournalEntry::UndoAborted {
                    id: done.id.clone(),
                    time_ms: now_ms(),
                });
            }
            Err(e)
        }
    }
}

fn base_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 取り消しの前の確かめ（ディスクは読むだけ）。
fn check_before_undo(done: &Done) -> Result<fs::Metadata, OpError> {
    let changed = OpError::Changed;
    let meta = fs::symlink_metadata(&done.to).map_err(|_| {
        changed(format!(
            "“{}” is no longer where it was {}.",
            base_name(&done.to),
            match done.kind {
                OpKind::Trash => "put in the Trash",
                OpKind::NewFile | OpKind::NewFolder => "created",
                _ => "moved",
            }
        ))
    })?;
    let replaced = || {
        changed(format!(
            "“{}” was replaced by another item.",
            base_name(&done.to)
        ))
    };
    if let (Some(want), Some(now)) = (done.file_id, file_id(&meta))
        && want != now
    {
        return Err(replaced());
    }
    if meta.is_dir() != done.is_dir {
        return Err(replaced());
    }
    match done.kind {
        OpKind::NewFile if meta.len() > 0 => Err(changed(format!(
            "“{}” has content now, so it was not removed.",
            base_name(&done.to)
        ))),
        OpKind::Rename | OpKind::Move | OpKind::Trash => {
            let from = done
                .from
                .as_ref()
                .ok_or_else(|| changed("no original location.".into()))?;
            if let Ok(existing) = fs::symlink_metadata(from)
                && !same_item(&existing, &meta)
            {
                return Err(changed(format!(
                    "another item named “{}” is now in the original location.",
                    base_name(from)
                )));
            }
            if !from.parent().is_some_and(Path::is_dir) {
                return Err(changed(format!(
                    "the original folder of “{}” no longer exists.",
                    base_name(from)
                )));
            }
            Ok(meta)
        }
        _ => Ok(meta),
    }
}

/// 戻す（上書きしない操作だけ）。戻した後のパスと、消えたパス。
fn reverse(done: &Done) -> Result<(Option<PathBuf>, PathBuf), OpError> {
    match done.kind {
        OpKind::NewFile => {
            // 同じフォルダの隠れた名前へ原子的に移し（その時点の項目を捕まえる）、移した物を確かめて
            // から消す。確かめて違えば元の名前へ戻す
            let parent = done
                .to
                .parent()
                .ok_or_else(|| OpError::NotFound(done.to.clone()))?;
            let hold = parent.join(format!(".teraclaw-undo-{}", done.id));
            rename_noreplace(&done.to, &hold)
                .map_err(|e| rename_op_err(e, &done.to, &hold, "remove the file"))?;
            let ok = fs::symlink_metadata(&hold).is_ok_and(|m| {
                m.is_file()
                    && m.len() == 0
                    && match (done.file_id, file_id(&m)) {
                        (Some(a), Some(b)) => a == b,
                        _ => true,
                    }
            });
            if !ok {
                let why = OpError::Changed(format!(
                    "“{}” was changed just before undo, so it was not removed.",
                    base_name(&done.to)
                ));
                return match rename_noreplace(&hold, &done.to) {
                    Ok(()) => Err(why),
                    Err(e) => Err(OpError::Stranded {
                        at: hold,
                        message: format!("{why} It could not be put back ({e})."),
                    }),
                };
            }
            fs::remove_file(&hold).map_err(|e| OpError::Stranded {
                at: hold.clone(),
                message: format!("Could not remove the file: {e}."),
            })?;
            sync_parent(&done.to);
            Ok((None, done.to.clone()))
        }
        OpKind::NewFolder => {
            // 空でなければ OS が断る（原子的）
            fs::remove_dir(&done.to).map_err(|e| {
                if e.kind() == io::ErrorKind::DirectoryNotEmpty {
                    OpError::Changed(format!(
                        "the folder “{}” is not empty now, so it was not removed.",
                        base_name(&done.to)
                    ))
                } else {
                    io_err("remove the folder")(e)
                }
            })?;
            sync_parent(&done.to);
            Ok((None, done.to.clone()))
        }
        OpKind::Rename | OpKind::Move | OpKind::Trash => {
            let from = done
                .from
                .as_ref()
                .ok_or_else(|| OpError::Changed("no original location.".into()))?;
            move_item(&done.to, from, &done.id, "move it back").map_err(|e| match e {
                OpError::AlreadyExists(_) => OpError::Changed(format!(
                    "another item named “{}” is now in the original location.",
                    base_name(from)
                )),
                e => e,
            })?;
            sync_parent(from);
            Ok((Some(from.clone()), done.to.clone()))
        }
    }
}

/// 記録の 1 行。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum JournalEntry {
    /// 実行の前の予定。
    Intent(Intent),
    /// 実行が済んだ。
    Done(Done),
    /// 実行が失敗し、何も変えていない。
    Aborted { id: String, time_ms: u64 },
    /// 取り消しの前の予定。
    UndoIntent { id: String, time_ms: u64 },
    /// 取り消しが済んだ。
    Undone { id: String, time_ms: u64 },
    /// 取り消しが失敗し、何も変えていない（もう一度取り消せる）。
    UndoAborted { id: String, time_ms: u64 },
    /// 途中で止まった操作を利用者に知らせ、取り消しの対象から外した。
    Abandoned { id: String, time_ms: u64 },
}

impl JournalEntry {
    fn id(&self) -> &str {
        match self {
            JournalEntry::Intent(i) => &i.id,
            JournalEntry::Done(d) => &d.id,
            JournalEntry::Aborted { id, .. }
            | JournalEntry::UndoIntent { id, .. }
            | JournalEntry::Undone { id, .. }
            | JournalEntry::UndoAborted { id, .. }
            | JournalEntry::Abandoned { id, .. } => id,
        }
    }
}

/// 記録から見た 1 つの操作の状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpState {
    /// 記録に無い（刈り込まれた等）。
    Unknown,
    /// 予定だけで完了の記録が無い（途中で止まった・完了を記録できなかった）。状態が分からない。
    Pending,
    /// 失敗して何も変えていない。
    Aborted,
    /// 完了の記録があり、取り消しの予定は無い（取り消せる）。
    Committed,
    /// 取り消しの予定だけで完了が無い。状態が分からない。
    UndoPending,
    Undone,
    Abandoned,
}

impl OpState {
    fn reason(self) -> &'static str {
        match self {
            OpState::Unknown => "the operation is not in the record.",
            OpState::Pending => {
                "the operation was not recorded as finished, so its state is unknown."
            }
            OpState::Aborted => "the operation did not change anything.",
            OpState::Committed => "",
            OpState::UndoPending => {
                "an earlier undo of this operation was not recorded as finished."
            }
            OpState::Undone => "the operation was already undone.",
            OpState::Abandoned => "the operation stopped halfway earlier and was set aside.",
        }
    }
}

/// 記録の行の列から、`id` の操作の状態を求める。
pub fn op_state(entries: &[JournalEntry], id: &str) -> OpState {
    let mut state = OpState::Unknown;
    for e in entries.iter().filter(|e| e.id() == id) {
        state = match (e, state) {
            (JournalEntry::Abandoned { .. }, _) => OpState::Abandoned,
            (_, OpState::Abandoned) => OpState::Abandoned,
            (JournalEntry::Intent(_), OpState::Unknown) => OpState::Pending,
            (JournalEntry::Intent(_), s) => s,
            (JournalEntry::Done(_), OpState::Unknown | OpState::Pending) => OpState::Committed,
            (JournalEntry::Done(_), s) => s,
            (JournalEntry::Aborted { .. }, OpState::Pending) => OpState::Aborted,
            (JournalEntry::Aborted { .. }, s) => s,
            (JournalEntry::UndoIntent { .. }, OpState::Committed) => OpState::UndoPending,
            // 完了の無い操作の取り消しの予定（刈り込みで完了の行が落ちた等）: 分からない
            (JournalEntry::UndoIntent { .. }, _) => OpState::UndoPending,
            (JournalEntry::Undone { .. }, OpState::UndoPending) => OpState::Undone,
            (JournalEntry::Undone { .. }, OpState::Unknown | OpState::Committed) => OpState::Undone,
            (JournalEntry::Undone { .. }, s) => s,
            (JournalEntry::UndoAborted { .. }, OpState::UndoPending) => OpState::Committed,
            (JournalEntry::UndoAborted { .. }, s) => s,
        };
    }
    state
}

/// 操作の記録（[`perform`]・[`undo`] が書く）。
pub trait OpLog: Send + Sync {
    /// 1 行を足し、ディスクに届くまで待つ。失敗したら `Err`（そのとき呼び出し側は先へ進まない）。
    fn append(&self, entry: &JournalEntry) -> io::Result<()>;
    /// 全件（古い順）。
    fn entries(&self) -> io::Result<Vec<JournalEntry>>;
}

/// 途中で止まった操作（予定・取り消しの予定だけで完了の無いもの）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unresolved {
    pub id: String,
    pub kind: Option<OpKind>,
    pub from: Option<PathBuf>,
    pub to: Option<PathBuf>,
    /// 取り消しの途中で止まった。
    pub during_undo: bool,
}

/// 操作の記録（設定フォルダの `file-ops/journal.jsonl`）。
#[derive(Clone, Debug)]
pub struct Journal {
    dir: PathBuf,
    /// これを超えたら古い行を落とす。
    pub max_entries: usize,
    /// 同じプロセスの中で書き込み・刈り込みを 1 つずつにする（複製しても共有する）。
    lock: Arc<Mutex<()>>,
}

impl Journal {
    pub fn in_config_dir(config_dir: &Path) -> Self {
        Self {
            dir: config_dir.join("file-ops"),
            max_entries: 1000,
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join("journal.jsonl")
    }

    fn append_locked(&self, entry: &JournalEntry) -> io::Result<()> {
        let mut line = serde_json::to_string(entry).map_err(io::Error::other)?;
        line.push('\n');
        let created_dir = !self.dir.is_dir();
        fs::create_dir_all(&self.dir)?;
        if created_dir && let Some(p) = self.dir.parent() {
            sync_dir(p)?;
        }
        let path = self.path();
        let created_file = !path.exists();
        let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
        f.write_all(line.as_bytes())?;
        f.sync_all()?;
        drop(f);
        if created_file {
            sync_dir(&self.dir)?;
        }
        Ok(())
    }

    /// 途中で止まった操作の一覧（起動のときに知らせる）。
    pub fn unresolved(&self) -> io::Result<Vec<Unresolved>> {
        let entries = self.entries()?;
        let mut ids: Vec<&str> = Vec::new();
        for e in &entries {
            if !ids.contains(&e.id()) {
                ids.push(e.id());
            }
        }
        Ok(ids
            .into_iter()
            .filter_map(|id| {
                let st = op_state(&entries, id);
                if !matches!(st, OpState::Pending | OpState::UndoPending) {
                    return None;
                }
                let intent = entries.iter().find_map(|e| match e {
                    JournalEntry::Intent(i) if i.id == id => Some(i.clone()),
                    _ => None,
                });
                let done = entries.iter().find_map(|e| match e {
                    JournalEntry::Done(d) if d.id == id => Some(d.clone()),
                    _ => None,
                });
                Some(Unresolved {
                    id: id.to_owned(),
                    kind: intent
                        .as_ref()
                        .map(|i| i.kind)
                        .or(done.as_ref().map(|d| d.kind)),
                    from: done
                        .as_ref()
                        .and_then(|d| d.from.clone())
                        .or(intent.as_ref().and_then(|i| i.from.clone())),
                    to: done
                        .as_ref()
                        .map(|d| d.to.clone())
                        .or(intent.as_ref().map(|i| i.to.clone())),
                    during_undo: st == OpState::UndoPending,
                })
            })
            .collect())
    }

    /// 途中で止まった操作を、取り消しの対象から外す（知らせた後に呼ぶ）。
    pub fn abandon(&self, id: &str) -> io::Result<()> {
        self.append(&JournalEntry::Abandoned {
            id: id.to_owned(),
            time_ms: now_ms(),
        })
    }

    fn trim(&self) -> io::Result<()> {
        let entries = self.entries()?;
        if entries.len() <= self.max_entries {
            return Ok(());
        }
        let keep = &entries[entries.len() - self.max_entries..];
        let mut text = String::new();
        for e in keep {
            text.push_str(&serde_json::to_string(e).map_err(io::Error::other)?);
            text.push('\n');
        }
        let tmp = self
            .dir
            .join(format!(".journal.jsonl.tmp-{}", std::process::id()));
        let mut f = File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        // 記録そのものは置き換えてよい（同じ名前の一時ファイルは自分のもの）
        fs::rename(&tmp, self.path())?;
        sync_dir(&self.dir)
    }
}

impl OpLog for Journal {
    fn append(&self, entry: &JournalEntry) -> io::Result<()> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        self.append_locked(entry)?;
        // 刈り込みの失敗は、足した行の失敗にはしない（行は既にディスクにある）
        let _ = self.trim();
        Ok(())
    }

    /// 全件（古い順）。壊れた行は飛ばす。
    fn entries(&self) -> io::Result<Vec<JournalEntry>> {
        match fs::read_to_string(self.path()) {
            Ok(t) => Ok(t
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }
}

/// パスが動いたときの書き換え: `path` が `from`（かその中）なら `to` の下の同じ場所に直す。
pub fn rebase(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::collections::BTreeMap;

    fn trash_of(tmp: &TempDir) -> FolderTrash {
        FolderTrash {
            dir: tmp.0.join(".test-trash"),
        }
    }

    fn event_name(e: &JournalEntry) -> &'static str {
        match e {
            JournalEntry::Intent(_) => "intent",
            JournalEntry::Done(_) => "done",
            JournalEntry::Aborted { .. } => "aborted",
            JournalEntry::UndoIntent { .. } => "undo_intent",
            JournalEntry::Undone { .. } => "undone",
            JournalEntry::UndoAborted { .. } => "undo_aborted",
            JournalEntry::Abandoned { .. } => "abandoned",
        }
    }

    type Hook = Box<dyn FnOnce() + Send>;

    /// 試験用の記録: 決めた種類の行で失敗する・決めた種類の行を書いた直後に割り込む（競合を決まった
    /// 時点で起こす）。
    struct TestLog {
        inner: Journal,
        fail: Mutex<Vec<&'static str>>,
        hook: Mutex<Option<(&'static str, Hook)>>,
    }

    impl TestLog {
        fn new(tmp: &TempDir) -> Self {
            Self {
                inner: Journal::in_config_dir(&tmp.0.join(".config")),
                fail: Mutex::new(Vec::new()),
                hook: Mutex::new(None),
            }
        }
        fn fail_on(&self, events: &[&'static str]) {
            *self.fail.lock().unwrap() = events.to_vec();
        }
        fn after(&self, event: &'static str, f: impl FnOnce() + Send + 'static) {
            *self.hook.lock().unwrap() = Some((event, Box::new(f)));
        }
        fn state(&self, id: &str) -> OpState {
            op_state(&self.inner.entries().unwrap(), id)
        }
    }

    impl OpLog for TestLog {
        fn append(&self, entry: &JournalEntry) -> io::Result<()> {
            let name = event_name(entry);
            if self.fail.lock().unwrap().contains(&name) {
                return Err(io::Error::other(format!("injected failure on {name}")));
            }
            self.inner.append(entry)?;
            let hook = {
                let mut h = self.hook.lock().unwrap();
                if h.as_ref().is_some_and(|(n, _)| *n == name) {
                    h.take()
                } else {
                    None
                }
            };
            if let Some((_, f)) = hook {
                f();
            }
            Ok(())
        }
        fn entries(&self) -> io::Result<Vec<JournalEntry>> {
            self.inner.entries()
        }
    }

    fn run(req: Request, t: &dyn Trash, log: &dyn OpLog) -> Result<Done, OpError> {
        let p = perform(&plan(&req)?, t, log)?;
        assert_eq!(p.record_error, None);
        Ok(p.done)
    }

    /// フォルダの中身の一覧（記録のフォルダ `.config` を除く）: 相対パス → 中身（フォルダは "<dir>"）。
    fn snapshot(root: &Path) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                if rel == ".config" {
                    continue;
                }
                if p.is_dir() {
                    out.insert(rel, "<dir>".into());
                    stack.push(p);
                } else {
                    out.insert(rel, fs::read_to_string(&p).unwrap_or_default());
                }
            }
        }
        out
    }

    #[test]
    fn names_are_validated() {
        assert!(validate_name("a.txt").is_ok());
        assert!(validate_name("新しいファイル.md").is_ok());
        assert!(validate_name(" spaced ").is_ok());
        for bad in ["", "  ", ".", "..", "a/b", "a\0b"] {
            assert!(
                matches!(validate_name(bad), Err(OpError::InvalidName(_))),
                "{bad:?}"
            );
        }
        assert!(validate_name(&"x".repeat(256)).is_err());
    }

    #[test]
    fn rename_noreplace_refuses_existing_files_and_folders() {
        let tmp = TempDir::new("ops-noreplace");
        fs::write(tmp.0.join("a"), "A").unwrap();
        fs::write(tmp.0.join("b"), "B").unwrap();
        assert_eq!(
            rename_noreplace(&tmp.0.join("a"), &tmp.0.join("b")),
            Err(RenameError::Exists)
        );
        // 普通の rename なら空のフォルダは置き換えられるが、置き換えない
        fs::create_dir(tmp.0.join("d1")).unwrap();
        fs::write(tmp.0.join("d1/x"), "x").unwrap();
        fs::create_dir(tmp.0.join("d2")).unwrap();
        assert_eq!(
            rename_noreplace(&tmp.0.join("d1"), &tmp.0.join("d2")),
            Err(RenameError::Exists)
        );
        assert_eq!(
            rename_noreplace(&tmp.0.join("missing"), &tmp.0.join("c")),
            Err(RenameError::NotFound)
        );
        let before = snapshot(&tmp.0);
        assert_eq!(before.get("a").map(String::as_str), Some("A"));
        assert_eq!(before.get("b").map(String::as_str), Some("B"));
        assert_eq!(before.get("d1/x").map(String::as_str), Some("x"));
        assert_eq!(before.get("d2").map(String::as_str), Some("<dir>"));
        rename_noreplace(&tmp.0.join("a"), &tmp.0.join("c")).unwrap();
        assert_eq!(fs::read_to_string(tmp.0.join("c")).unwrap(), "A");
        assert!(!tmp.0.join("a").exists());
    }

    #[test]
    fn new_file_and_folder_never_overwrite_and_undo_only_when_untouched() {
        let tmp = TempDir::new("ops-new");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        let d = run(
            Request::NewFile {
                dir: tmp.0.clone(),
                name: "a.txt".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        assert_eq!(fs::read(&d.to).unwrap(), b"");
        let again = plan(&Request::NewFile {
            dir: tmp.0.clone(),
            name: "a.txt".into(),
        });
        assert!(matches!(again, Err(OpError::AlreadyExists(_))));
        // 計画の後に誰かが作っても上書きしない（実行で止まる）
        let p = plan(&Request::NewFile {
            dir: tmp.0.clone(),
            name: "b.txt".into(),
        })
        .unwrap();
        fs::write(tmp.0.join("b.txt"), "someone").unwrap();
        assert!(matches!(
            perform(&p, &t, &log),
            Err(OpError::AlreadyExists(_))
        ));
        assert_eq!(fs::read(tmp.0.join("b.txt")).unwrap(), b"someone");
        undo(&d, &log).unwrap();
        assert!(!tmp.0.join("a.txt").exists());
        // 書いた後は取り消さない
        let d = run(
            Request::NewFile {
                dir: tmp.0.clone(),
                name: "c.txt".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        fs::write(&d.to, "content").unwrap();
        assert!(matches!(undo(&d, &log), Err(OpError::Changed(_))));
        assert_eq!(fs::read(&d.to).unwrap(), b"content");
        // フォルダ: 空なら取り消せる、中身があれば取り消さない（OS が断る）
        let f = run(
            Request::NewFolder {
                dir: tmp.0.clone(),
                name: "新しいフォルダ".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        assert!(f.is_dir && f.to.is_dir());
        fs::write(f.to.join("x"), "").unwrap();
        assert!(matches!(undo(&f, &log), Err(OpError::Changed(_))));
        assert_eq!(log.state(&f.id), OpState::Committed);
        fs::remove_file(f.to.join("x")).unwrap();
        undo(&f, &log).unwrap();
        assert!(!f.to.exists());
        assert!(matches!(
            plan(&Request::NewFile {
                dir: tmp.0.join("missing"),
                name: "x".into()
            }),
            Err(OpError::NotFound(_))
        ));
        assert!(matches!(
            plan(&Request::NewFile {
                dir: tmp.0.join("b.txt"),
                name: "x".into()
            }),
            Err(OpError::NotAFolder(_))
        ));
        // 隠れた名前の一時の項目が残っていない
        assert!(!snapshot(&tmp.0).keys().any(|k| k.contains(".teraclaw-")));
    }

    #[test]
    fn rename_refuses_collisions_and_undo_checks_both_ends() {
        let tmp = TempDir::new("ops-rename");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        fs::write(tmp.0.join("a.txt"), "A").unwrap();
        fs::write(tmp.0.join("b.txt"), "B").unwrap();
        assert!(matches!(
            plan(&Request::Rename {
                path: tmp.0.join("a.txt"),
                new_name: "b.txt".into()
            }),
            Err(OpError::AlreadyExists(_))
        ));
        assert!(matches!(
            plan(&Request::Rename {
                path: tmp.0.join("a.txt"),
                new_name: "a.txt".into()
            }),
            Err(OpError::SameLocation)
        ));
        let d = run(
            Request::Rename {
                path: tmp.0.join("a.txt"),
                new_name: "日本語 名前.txt".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        assert_eq!(fs::read(tmp.0.join("日本語 名前.txt")).unwrap(), b"A");
        fs::write(tmp.0.join("a.txt"), "new").unwrap();
        assert!(matches!(undo(&d, &log), Err(OpError::Changed(_))));
        fs::remove_file(tmp.0.join("a.txt")).unwrap();
        fs::remove_file(&d.to).unwrap();
        fs::write(&d.to, "replaced").unwrap();
        assert!(matches!(undo(&d, &log), Err(OpError::Changed(_))));
        assert_eq!(fs::read(&d.to).unwrap(), b"replaced");
        let d2 = run(
            Request::Rename {
                path: tmp.0.join("b.txt"),
                new_name: "c.txt".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        let u = undo(&d2, &log).unwrap();
        assert_eq!(u.restored, Some(tmp.0.join("b.txt")));
        assert_eq!(u.record_error, None);
        assert_eq!(fs::read(tmp.0.join("b.txt")).unwrap(), b"B");
        assert!(!tmp.0.join("c.txt").exists());
        // 二度目の取り消しはしない（記録の上で取り消し済み）
        assert!(matches!(undo(&d2, &log), Err(OpError::NotUndoable(_))));
        assert_eq!(log.state(&d2.id), OpState::Undone);
    }

    #[test]
    fn case_only_rename_and_its_undo() {
        let tmp = TempDir::new("ops-case");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        fs::write(tmp.0.join("readme.md"), "R").unwrap();
        let d = run(
            Request::Rename {
                path: tmp.0.join("readme.md"),
                new_name: "README.md".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        let names: Vec<String> = snapshot(&tmp.0).into_keys().collect();
        assert_eq!(names, vec!["README.md".to_owned()]);
        assert_eq!(log.state(&d.id), OpState::Committed);
        undo(&d, &log).unwrap();
        let names: Vec<String> = snapshot(&tmp.0).into_keys().collect();
        assert_eq!(names, vec!["readme.md".to_owned()]);
        assert_eq!(fs::read_to_string(tmp.0.join("readme.md")).unwrap(), "R");
    }

    #[test]
    fn move_checks_destination_and_self_nesting() {
        let tmp = TempDir::new("ops-move");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        let src = tmp.0.join("src");
        let dst = tmp.0.join("dst");
        fs::create_dir_all(src.join("inner")).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("f.rs"), "fn main(){}").unwrap();
        assert_eq!(
            plan(&Request::Move {
                path: src.clone(),
                into: src.join("inner")
            }),
            Err(OpError::IntoItself)
        );
        assert_eq!(
            plan(&Request::Move {
                path: src.join("f.rs"),
                into: src.clone()
            }),
            Err(OpError::SameLocation)
        );
        assert!(matches!(
            plan(&Request::Move {
                path: dst.clone(),
                into: src.join("f.rs")
            }),
            Err(OpError::NotAFolder(_))
        ));
        fs::write(dst.join("f.rs"), "other").unwrap();
        assert!(matches!(
            plan(&Request::Move {
                path: src.join("f.rs"),
                into: dst.clone()
            }),
            Err(OpError::AlreadyExists(_))
        ));
        fs::remove_file(dst.join("f.rs")).unwrap();
        let d = run(
            Request::Move {
                path: src.clone(),
                into: dst.clone(),
            },
            &t,
            &log,
        )
        .unwrap();
        assert!(dst.join("src/f.rs").exists());
        assert!(!src.exists());
        assert_eq!(
            rebase(&src.join("f.rs"), &src, &d.to),
            Some(dst.join("src/f.rs"))
        );
        assert_eq!(rebase(&src, &src, &d.to), Some(dst.join("src")));
        assert_eq!(rebase(&tmp.0.join("x"), &src, &d.to), None);
        undo(&d, &log).unwrap();
        assert!(src.join("f.rs").exists());
        assert!(!dst.join("src").exists());
    }

    #[test]
    fn trash_counts_contents_and_undo_restores() {
        let tmp = TempDir::new("ops-trash");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        let dir = tmp.0.join("folder");
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::write(dir.join("a/b/x.txt"), "x").unwrap();
        fs::write(dir.join("y.txt"), "y").unwrap();
        let p = plan(&Request::Trash { path: dir.clone() }).unwrap();
        assert_eq!(p.contents, Some(4));
        let d = perform(&p, &t, &log).unwrap().done;
        assert!(!dir.exists());
        assert!(d.to.starts_with(&t.dir));
        assert!(d.to.join("a/b/x.txt").exists());
        fs::create_dir_all(&dir).unwrap();
        let d2 = run(Request::Trash { path: dir.clone() }, &t, &log).unwrap();
        assert_ne!(d2.to, d.to);
        assert_eq!(d2.to.file_name().unwrap(), "folder 2");
        fs::create_dir_all(&dir).unwrap();
        assert!(matches!(undo(&d, &log), Err(OpError::Changed(_))));
        fs::remove_dir(&dir).unwrap();
        undo(&d, &log).unwrap();
        assert!(dir.join("a/b/x.txt").exists());
        assert!(matches!(
            plan(&Request::Trash {
                path: tmp.0.join("none")
            }),
            Err(OpError::NotFound(_))
        ));
    }

    /// 予定を記録できなければ、どの操作もディスクを一切変えない。
    #[test]
    fn intent_record_failure_changes_nothing() {
        let tmp = TempDir::new("ops-intent-fail");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        fs::create_dir(tmp.0.join("dir")).unwrap();
        fs::write(tmp.0.join("a.txt"), "A").unwrap();
        log.fail_on(&["intent"]);
        let before = snapshot(&tmp.0);
        let reqs = [
            Request::NewFile {
                dir: tmp.0.clone(),
                name: "n.txt".into(),
            },
            Request::NewFolder {
                dir: tmp.0.clone(),
                name: "nd".into(),
            },
            Request::Rename {
                path: tmp.0.join("a.txt"),
                new_name: "b.txt".into(),
            },
            Request::Move {
                path: tmp.0.join("a.txt"),
                into: tmp.0.join("dir"),
            },
            Request::Trash {
                path: tmp.0.join("a.txt"),
            },
        ];
        for req in reqs {
            let p = plan(&req).unwrap();
            let r = perform(&p, &t, &log);
            assert!(matches!(r, Err(OpError::Journal(_))), "{req:?}: {r:?}");
            assert_eq!(snapshot(&tmp.0), before, "{req:?}");
        }
        assert!(!t.dir.exists());
        assert!(log.inner.entries().unwrap().is_empty());
    }

    /// 完了を記録できなかった操作は、取り消しの対象にならない（記録の上でも取り消さない）。
    #[test]
    fn done_record_failure_is_never_undone() {
        let tmp = TempDir::new("ops-done-fail");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        fs::write(tmp.0.join("a.txt"), "A").unwrap();
        log.fail_on(&["done"]);
        let p = plan(&Request::Rename {
            path: tmp.0.join("a.txt"),
            new_name: "b.txt".into(),
        })
        .unwrap();
        let r = perform(&p, &t, &log).unwrap();
        assert!(r.record_error.is_some());
        assert_eq!(fs::read_to_string(tmp.0.join("b.txt")).unwrap(), "A");
        log.fail_on(&[]);
        assert_eq!(log.state(&r.done.id), OpState::Pending);
        let before = snapshot(&tmp.0);
        assert!(matches!(undo(&r.done, &log), Err(OpError::NotUndoable(_))));
        assert_eq!(snapshot(&tmp.0), before);
        let un = log.inner.unresolved().unwrap();
        assert_eq!(un.len(), 1);
        assert_eq!(un[0].id, r.done.id);
        assert!(!un[0].during_undo);
    }

    /// 予定を書いた後に止まった（実行の途中・完了の記録の前に終了した）操作は、起動の後に知らせ、
    /// 外した後も取り消さない。
    #[test]
    fn stopped_after_intent_is_reported_and_never_undone() {
        let tmp = TempDir::new("ops-crash");
        let log = TestLog::new(&tmp);
        fs::write(tmp.0.join("a.txt"), "A").unwrap();
        let id = "crash-1".to_owned();
        log.append(&JournalEntry::Intent(Intent {
            id: id.clone(),
            time_ms: 1,
            kind: OpKind::Rename,
            from: Some(tmp.0.join("a.txt")),
            to: tmp.0.join("b.txt"),
            is_dir: false,
            source_id: None,
        }))
        .unwrap();
        // 実行は済んだが、完了を書く前に終了した
        rename_noreplace(&tmp.0.join("a.txt"), &tmp.0.join("b.txt")).unwrap();
        let file_id = fs::symlink_metadata(tmp.0.join("b.txt"))
            .ok()
            .and_then(|m| file_id(&m));
        let guessed = Done {
            id: id.clone(),
            time_ms: 2,
            kind: OpKind::Rename,
            from: Some(tmp.0.join("a.txt")),
            to: tmp.0.join("b.txt"),
            is_dir: false,
            file_id,
        };
        // 再起動の後の記録だけを読む別の窓口でも同じ
        let journal = Journal::in_config_dir(&tmp.0.join(".config"));
        let un = journal.unresolved().unwrap();
        assert_eq!(un.len(), 1);
        assert_eq!(un[0].kind, Some(OpKind::Rename));
        assert_eq!(un[0].to, Some(tmp.0.join("b.txt")));
        assert!(matches!(
            undo(&guessed, &journal),
            Err(OpError::NotUndoable(_))
        ));
        journal.abandon(&id).unwrap();
        assert!(journal.unresolved().unwrap().is_empty());
        assert!(matches!(
            undo(&guessed, &journal),
            Err(OpError::NotUndoable(_))
        ));
        assert_eq!(fs::read_to_string(tmp.0.join("b.txt")).unwrap(), "A");
        assert!(!tmp.0.join("a.txt").exists());
    }

    /// 取り消しの予定を記録できなければ戻さない。完了を記録できなければ、二度と取り消さない。
    #[test]
    fn undo_records_before_and_after() {
        let tmp = TempDir::new("ops-undo-log");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        fs::write(tmp.0.join("a.txt"), "A").unwrap();
        let d = run(
            Request::Rename {
                path: tmp.0.join("a.txt"),
                new_name: "b.txt".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        log.fail_on(&["undo_intent"]);
        let before = snapshot(&tmp.0);
        assert!(matches!(undo(&d, &log), Err(OpError::Journal(_))));
        assert_eq!(snapshot(&tmp.0), before);
        assert_eq!(log.state(&d.id), OpState::Committed);
        log.fail_on(&["undone"]);
        let u = undo(&d, &log).unwrap();
        assert!(u.record_error.is_some());
        assert_eq!(fs::read_to_string(tmp.0.join("a.txt")).unwrap(), "A");
        log.fail_on(&[]);
        assert_eq!(log.state(&d.id), OpState::UndoPending);
        let after = snapshot(&tmp.0);
        assert!(matches!(undo(&d, &log), Err(OpError::NotUndoable(_))));
        assert_eq!(snapshot(&tmp.0), after);
        let un = log.inner.unresolved().unwrap();
        assert_eq!(un.len(), 1);
        assert!(un[0].during_undo);
    }

    /// 予定を記録してから実行するまでの間に、移す先に同じ名前ができても上書きしない。
    #[test]
    fn rename_and_move_never_replace_an_item_created_in_the_gap() {
        let tmp = TempDir::new("ops-race");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        fs::write(tmp.0.join("a.txt"), "A").unwrap();
        fs::create_dir(tmp.0.join("dir")).unwrap();
        // 名前の変更
        let p = plan(&Request::Rename {
            path: tmp.0.join("a.txt"),
            new_name: "b.txt".into(),
        })
        .unwrap();
        let b = tmp.0.join("b.txt");
        log.after("intent", move || fs::write(b, "other").unwrap());
        let r = perform(&p, &t, &log);
        assert!(matches!(r, Err(OpError::AlreadyExists(_))), "{r:?}");
        assert_eq!(fs::read_to_string(tmp.0.join("a.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(tmp.0.join("b.txt")).unwrap(), "other");
        // 移動（フォルダの中に同じ名前の空のフォルダができた場合も）
        fs::create_dir(tmp.0.join("sub")).unwrap();
        fs::write(tmp.0.join("sub/x"), "x").unwrap();
        let p = plan(&Request::Move {
            path: tmp.0.join("sub"),
            into: tmp.0.join("dir"),
        })
        .unwrap();
        let target = tmp.0.join("dir/sub");
        log.after("intent", move || fs::create_dir(target).unwrap());
        let r = perform(&p, &t, &log);
        assert!(matches!(r, Err(OpError::AlreadyExists(_))), "{r:?}");
        assert_eq!(fs::read_to_string(tmp.0.join("sub/x")).unwrap(), "x");
        assert!(tmp.0.join("dir/sub").is_dir());
        // どちらも「失敗して何も変えていない」と記録されている
        let entries = log.inner.entries().unwrap();
        assert_eq!(
            entries
                .iter()
                .filter(|e| matches!(e, JournalEntry::Aborted { .. }))
                .count(),
            2
        );
        assert!(log.inner.unresolved().unwrap().is_empty());
    }

    /// 取り消しの予定を記録してから戻すまでの間に、元の名前に別の項目ができても上書きしない
    /// （名前の変更・ゴミ箱からの戻し）。新規ファイルに書かれたら消さない。
    #[test]
    fn undo_never_replaces_an_item_created_in_the_gap() {
        let tmp = TempDir::new("ops-undo-race");
        let t = trash_of(&tmp);
        let log = TestLog::new(&tmp);
        fs::write(tmp.0.join("a.txt"), "A").unwrap();
        let d = run(
            Request::Rename {
                path: tmp.0.join("a.txt"),
                new_name: "c.txt".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        let a = tmp.0.join("a.txt");
        log.after("undo_intent", move || fs::write(a, "new").unwrap());
        assert!(matches!(undo(&d, &log), Err(OpError::Changed(_))));
        assert_eq!(fs::read_to_string(tmp.0.join("c.txt")).unwrap(), "A");
        assert_eq!(fs::read_to_string(tmp.0.join("a.txt")).unwrap(), "new");
        assert_eq!(log.state(&d.id), OpState::Committed);
        // ゴミ箱からの戻し
        fs::write(tmp.0.join("t.txt"), "T").unwrap();
        let d = run(
            Request::Trash {
                path: tmp.0.join("t.txt"),
            },
            &t,
            &log,
        )
        .unwrap();
        let orig = tmp.0.join("t.txt");
        log.after("undo_intent", move || fs::write(orig, "someone").unwrap());
        assert!(matches!(undo(&d, &log), Err(OpError::Changed(_))));
        assert_eq!(fs::read_to_string(&d.to).unwrap(), "T");
        assert_eq!(fs::read_to_string(tmp.0.join("t.txt")).unwrap(), "someone");
        // 新規ファイル: 取り消しの直前に書かれたら消さずに元の名前へ戻す
        let d = run(
            Request::NewFile {
                dir: tmp.0.clone(),
                name: "n.txt".into(),
            },
            &t,
            &log,
        )
        .unwrap();
        let n = tmp.0.join("n.txt");
        log.after("undo_intent", move || fs::write(n, "typed").unwrap());
        assert!(matches!(undo(&d, &log), Err(OpError::Changed(_))));
        assert_eq!(fs::read_to_string(tmp.0.join("n.txt")).unwrap(), "typed");
        assert!(!snapshot(&tmp.0).keys().any(|k| k.contains(".teraclaw-")));
        assert_eq!(log.state(&d.id), OpState::Committed);
    }

    #[test]
    fn folder_trash_never_replaces_items_in_the_trash() {
        let tmp = TempDir::new("ops-folder-trash");
        let t = trash_of(&tmp);
        fs::create_dir_all(&t.dir).unwrap();
        fs::write(t.dir.join("x.txt"), "old").unwrap();
        fs::write(tmp.0.join("x.txt"), "new").unwrap();
        let to = t.trash(&tmp.0.join("x.txt")).unwrap();
        assert_eq!(to, t.dir.join("x 2.txt"));
        assert_eq!(fs::read_to_string(t.dir.join("x.txt")).unwrap(), "old");
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
    }

    #[test]
    fn op_states_follow_the_record() {
        let i = |id: &str| {
            JournalEntry::Intent(Intent {
                id: id.into(),
                time_ms: 0,
                kind: OpKind::Rename,
                from: None,
                to: PathBuf::from("/x"),
                is_dir: false,
                source_id: None,
            })
        };
        let d = |id: &str| {
            JournalEntry::Done(Done {
                id: id.into(),
                time_ms: 0,
                kind: OpKind::Rename,
                from: None,
                to: PathBuf::from("/x"),
                is_dir: false,
                file_id: None,
            })
        };
        fn e(f: fn(String, u64) -> JournalEntry, id: &str) -> JournalEntry {
            f(id.into(), 0)
        }
        fn ui(id: String, time_ms: u64) -> JournalEntry {
            JournalEntry::UndoIntent { id, time_ms }
        }
        fn un(id: String, time_ms: u64) -> JournalEntry {
            JournalEntry::Undone { id, time_ms }
        }
        fn ua(id: String, time_ms: u64) -> JournalEntry {
            JournalEntry::UndoAborted { id, time_ms }
        }
        fn ab(id: String, time_ms: u64) -> JournalEntry {
            JournalEntry::Aborted { id, time_ms }
        }
        fn aban(id: String, time_ms: u64) -> JournalEntry {
            JournalEntry::Abandoned { id, time_ms }
        }
        assert_eq!(op_state(&[], "a"), OpState::Unknown);
        assert_eq!(op_state(&[i("a")], "a"), OpState::Pending);
        assert_eq!(op_state(&[i("a"), e(ab, "a")], "a"), OpState::Aborted);
        assert_eq!(op_state(&[i("a"), d("a")], "a"), OpState::Committed);
        // 予定の行の無い完了（S4c の初めの版の記録）も取り消せる
        assert_eq!(op_state(&[d("a")], "a"), OpState::Committed);
        assert_eq!(
            op_state(&[i("a"), d("a"), e(ui, "a")], "a"),
            OpState::UndoPending
        );
        assert_eq!(
            op_state(&[i("a"), d("a"), e(ui, "a"), e(ua, "a")], "a"),
            OpState::Committed
        );
        assert_eq!(
            op_state(&[i("a"), d("a"), e(ui, "a"), e(un, "a")], "a"),
            OpState::Undone
        );
        assert_eq!(
            op_state(&[i("a"), e(aban, "a"), d("a")], "a"),
            OpState::Abandoned
        );
        // ほかの操作の行は関係ない
        assert_eq!(op_state(&[i("b"), d("a")], "a"), OpState::Committed);
        // S4c の初めの版の行の形を読める
        let old = r#"{"event":"done","id":"1-2-3","time_ms":5,"kind":"rename","from":"/a","to":"/b","is_dir":false,"file_id":null}"#;
        let parsed: JournalEntry = serde_json::from_str(old).unwrap();
        assert_eq!(op_state(&[parsed], "1-2-3"), OpState::Committed);
    }

    #[test]
    fn journal_appends_reads_and_trims() {
        let tmp = TempDir::new("ops-journal");
        let mut j = Journal::in_config_dir(&tmp.0);
        j.max_entries = 3;
        let t = trash_of(&tmp);
        for i in 0..4 {
            run(
                Request::NewFolder {
                    dir: tmp.0.clone(),
                    name: format!("f{i}"),
                },
                &t,
                &j,
            )
            .unwrap();
        }
        j.append(&JournalEntry::Undone {
            id: "x".into(),
            time_ms: 1,
        })
        .unwrap();
        let e = j.entries().unwrap();
        assert_eq!(e.len(), 3);
        assert!(matches!(e.last(), Some(JournalEntry::Undone { .. })));
        let text = fs::read_to_string(j.path()).unwrap();
        assert!(text.contains("\"event\":\"done\""));
        assert!(text.contains("\"kind\":\"new_folder\""));
        assert!(
            !fs::read_dir(tmp.0.join("file-ops"))
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().contains(".tmp"))
        );
    }

    #[test]
    fn unique_names_follow_finder() {
        let tmp = TempDir::new("ops-unique");
        assert_eq!(unique_in(&tmp.0, "a.txt"), tmp.0.join("a.txt"));
        fs::write(tmp.0.join("a.txt"), "").unwrap();
        fs::write(tmp.0.join("a 2.txt"), "").unwrap();
        assert_eq!(unique_in(&tmp.0, "a.txt"), tmp.0.join("a 3.txt"));
        fs::write(tmp.0.join(".env"), "").unwrap();
        assert_eq!(unique_in(&tmp.0, ".env"), tmp.0.join(".env 2"));
    }
}
