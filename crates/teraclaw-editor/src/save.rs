//! 安全な保存と、直前の保存の取り消し（PLAN §5: 計画 → プレビュー → 記録 → 実行 → 取り消し）。
//!
//! 1. 計画: 書く先を決める（シンボリックリンクはたどって、リンク先の実体に書く。リンク自体は
//!    通常のファイルに置き換えない）。親のフォルダが無い・フォルダである等はここで止める。
//! 2. 衝突の判定: 今のディスクの内容（大きさとハッシュ）を、開いた時点・前回の保存の時点の
//!    基準と比べる。違えば**書かずに** [`SaveError::Conflict`] を返す（画面が Reload /
//!    Overwrite / Cancel を選ばせる）。読み取り専用・ロックはエラーで返す。
//! 3. 記録: 保存の前の内容を [`History`] に書く（書けなければ保存しない）。
//! 4. 実行: 同じフォルダの一時ファイル（呼び出しごとに違う名前）に書き、元の権限（mode）を付け、
//!    fsync → rename。フォルダも fsync する。途中で失敗したら一時ファイルと記録を消し、元の
//!    ファイルは変わらない。
//! 5. 取り消し: [`revert_last`] が記録から保存の前の内容を戻す（戻す前にも衝突を調べ、戻すのも
//!    保存として記録する）。
//!
//! 自動保存（S4c）: 記録の種類が [`RecordKind::AutoSave`] で、同じファイルの最新の記録も自動保存、
//! ディスクがその自動保存で書いた内容のまま、最後の書き込みから [`MERGE_IDLE`] 以内・最初の書き込み
//! から [`MERGE_SPAN`] 以内なら、新しい記録を作らずにその記録の「保存した内容」だけを更新する
//! （保存の前の内容は最初の自動保存の前のまま。Revert Last Save で、続けての自動保存の前に戻る）。
//!
//! 守れないこと（docs/steps/S4a-notes.md）: rename で書き換えるので、ハードリンクは切れ、
//! 拡張属性・ACL・所有者は引き継がない（権限の mode だけ引き継ぐ）。

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::document::{Baseline, is_locked, read_disk};
use crate::history::{History, Record, RecordKind, now_ms};

/// 続けての自動保存を 1 件の記録にまとめる間隔（最後の書き込みからの時間）。
pub const MERGE_IDLE_MS: u64 = 5 * 60 * 1000;
/// 1 件にまとめる長さの上限（最初の書き込みからの時間。長い編集でも 30 分ごとに戻れる点を残す）。
pub const MERGE_SPAN_MS: u64 = 30 * 60 * 1000;
/// [`MERGE_IDLE_MS`] の別名（文書用）。
pub const MERGE_IDLE: std::time::Duration = std::time::Duration::from_millis(MERGE_IDLE_MS);
/// [`MERGE_SPAN_MS`] の別名（文書用）。
pub const MERGE_SPAN: std::time::Duration = std::time::Duration::from_millis(MERGE_SPAN_MS);

/// 保存の方法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveMode {
    /// 基準と違えば書かない（普通の保存）。
    CheckConflict,
    /// 外部の変更を承知で上書きする（その内容も記録に残す）。
    Overwrite,
}

/// 外部の変更。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conflict {
    /// 基準と内容が違う。
    Modified { disk: Baseline },
    /// ファイルが消えた。
    Deleted,
}

/// 保存の失敗（どれもディスクの内容は変えていない）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError {
    Conflict(Conflict),
    ReadOnly(PathBuf),
    Locked(PathBuf),
    ParentMissing(PathBuf),
    NotAFile(PathBuf),
    /// 保存の前の内容を記録できなかった（記録できないときは保存しない）。
    Record(String),
    Io {
        stage: &'static str,
        message: String,
    },
    /// 取り消せる保存の記録が無い。
    NothingToRevert,
    /// 直前の保存の前にはファイルが無かった（戻す内容が無い）。
    NoContentToRestore,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Conflict(Conflict::Modified { .. }) => {
                write!(f, "The file changed on disk since it was opened.")
            }
            SaveError::Conflict(Conflict::Deleted) => {
                write!(f, "The file was deleted on disk since it was opened.")
            }
            SaveError::ReadOnly(p) => write!(f, "Cannot save: {} is read-only.", p.display()),
            SaveError::Locked(p) => write!(f, "Cannot save: {} is locked.", p.display()),
            SaveError::ParentMissing(p) => {
                write!(f, "Cannot save: the folder {} does not exist.", p.display())
            }
            SaveError::NotAFile(p) => {
                write!(f, "Cannot save: {} is not a regular file.", p.display())
            }
            SaveError::Record(e) => {
                write!(f, "Not saved: could not record the previous content ({e}).")
            }
            SaveError::Io { stage, message } => {
                write!(
                    f,
                    "Not saved ({stage} failed): {message}. The file on disk is unchanged."
                )
            }
            SaveError::NothingToRevert => {
                write!(f, "There is no recorded save of this file to revert.")
            }
            SaveError::NoContentToRestore => {
                write!(
                    f,
                    "The file did not exist before the last save, so there is nothing to restore."
                )
            }
        }
    }
}

impl std::error::Error for SaveError {}

/// 保存の結果。
#[derive(Clone, Debug)]
pub struct Saved {
    /// 実際に書いたファイル（リンクをたどった先）。
    pub target: PathBuf,
    /// 新しい基準（次の保存の衝突の判定に使う）。
    pub baseline: Baseline,
    /// 記録（索引）を書けなかったときの知らせ（保存そのものは済んでいる）。
    pub record_warning: Option<String>,
    pub record: Option<Record>,
    /// 続けての自動保存として、前の記録にまとめた（新しい記録を作っていない）。
    pub merged: bool,
}

/// 保存の依頼。
#[derive(Clone, Copy, Debug)]
pub struct SaveRequest<'a> {
    pub path: &'a Path,
    pub bytes: &'a [u8],
    /// 開いた時点・前回の保存の時点の内容。
    pub expected: &'a Baseline,
    pub mode: SaveMode,
    pub kind: RecordKind,
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// シンボリックリンクをたどった先のパス（リンク先が無くてもその場所を返す）。
pub fn resolve_target(path: &Path) -> io::Result<PathBuf> {
    let mut p = path.to_path_buf();
    for _ in 0..40 {
        match fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                let link = fs::read_link(&p)?;
                p = if link.is_absolute() {
                    link
                } else {
                    p.parent().unwrap_or(Path::new("/")).join(link)
                };
            }
            _ => return Ok(p),
        }
    }
    Err(io::Error::other("too many levels of symbolic links"))
}

/// 保存する（バックグラウンドのスレッドで呼ぶ）。
pub fn save(req: SaveRequest<'_>, history: &History) -> Result<Saved, SaveError> {
    save_at(req, history, now_ms())
}

/// 自動保存をまとめてよい記録（同じファイルの最新の記録が自動保存で、ディスクがその内容のまま、
/// 時間の範囲内）。
fn mergeable_autosave(
    history: &History,
    target: &Path,
    disk: &Baseline,
    now: u64,
) -> Option<Record> {
    let r = history.latest_for(target).ok()??;
    let fresh = now.saturating_sub(r.last_write_ms()) <= MERGE_IDLE_MS
        && now.saturating_sub(r.time_ms) <= MERGE_SPAN_MS;
    (r.kind == RecordKind::AutoSave
        && r.after_hash == disk.hash
        && r.after_size == disk.size
        && fresh)
        .then_some(r)
}

/// [`save`] の本体（試験で時刻を渡す）。
fn save_at(req: SaveRequest<'_>, history: &History, now: u64) -> Result<Saved, SaveError> {
    // 1. 計画
    let target = resolve_target(req.path).map_err(|e| SaveError::Io {
        stage: "resolving the link",
        message: e.to_string(),
    })?;
    let parent = target
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if !parent.is_dir() {
        return Err(SaveError::ParentMissing(parent));
    }
    let meta = match fs::metadata(&target) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(SaveError::Io {
                stage: "reading the file",
                message: e.to_string(),
            });
        }
    };
    if meta.as_ref().is_some_and(|m| !m.is_file()) {
        return Err(SaveError::NotAFile(target));
    }
    // 2. 衝突の判定
    let disk = match meta {
        Some(_) => read_disk(&target).map_err(|e| SaveError::Io {
            stage: "reading the file",
            message: e.to_string(),
        })?,
        None => None,
    };
    if req.mode == SaveMode::CheckConflict {
        match &disk {
            None => return Err(SaveError::Conflict(Conflict::Deleted)),
            Some((b, _)) if !b.same_content(req.expected) => {
                return Err(SaveError::Conflict(Conflict::Modified { disk: b.clone() }));
            }
            Some(_) => {}
        }
    }
    if let Some(m) = &meta {
        if is_locked(m) {
            return Err(SaveError::Locked(target));
        }
        if m.permissions().readonly() {
            return Err(SaveError::ReadOnly(target));
        }
    }
    // 3a. 続けての自動保存: 記録を作らず、前の自動保存の記録を更新する
    let merge = match (&disk, req.kind) {
        (Some((b, _)), RecordKind::AutoSave) => mergeable_autosave(history, &target, b, now),
        _ => None,
    };
    if let Some(rec) = merge {
        write_replace(&target, req.bytes, meta.as_ref())?;
        let modified = fs::metadata(&target).ok().and_then(|m| m.modified().ok());
        let baseline = Baseline::of(req.bytes, modified);
        let (record, record_warning) = match history.amend(&rec.id, req.bytes) {
            Ok(r) => (Some(r), None),
            Err(e) => (
                None,
                Some(format!(
                    "Saved, but the save history could not be updated: {e}"
                )),
            ),
        };
        return Ok(Saved {
            target,
            baseline,
            record_warning,
            record,
            merged: true,
        });
    }
    // 3. 記録（保存の前の内容）
    let staged = history
        .stage(disk.as_ref().map(|(_, bytes)| bytes.as_slice()))
        .map_err(|e| SaveError::Record(e.to_string()))?;
    // 4. 実行
    if let Err(e) = write_replace(&target, req.bytes, meta.as_ref()) {
        history.discard(staged);
        return Err(e);
    }
    let modified = fs::metadata(&target).ok().and_then(|m| m.modified().ok());
    let baseline = Baseline::of(req.bytes, modified);
    let (record, record_warning) = match history.commit(staged, &target, req.kind, req.bytes) {
        Ok(r) => (Some(r), None),
        Err(e) => (
            None,
            Some(format!(
                "Saved, but the save history could not be updated: {e}"
            )),
        ),
    };
    Ok(Saved {
        target,
        baseline,
        record_warning,
        record,
        merged: false,
    })
}

/// 一時ファイル → 権限 → fsync → rename → フォルダの fsync。失敗したら一時ファイルを消す。
fn write_replace(
    target: &Path,
    bytes: &[u8],
    meta: Option<&fs::Metadata>,
) -> Result<(), SaveError> {
    let dir = target.parent().unwrap_or(Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let tmp = dir.join(format!(
        ".{name}.teraclaw-{}-{}.tmp",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let io_err = |stage: &'static str| {
        move |e: io::Error| SaveError::Io {
            stage,
            message: e.to_string(),
        }
    };
    let result = (|| -> Result<(), SaveError> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(io_err("creating a temporary file"))?;
        fail_point("write")?;
        f.write_all(bytes).map_err(io_err("writing"))?;
        if let Some(m) = meta {
            fs::set_permissions(&tmp, m.permissions()).map_err(io_err("copying permissions"))?;
        }
        f.sync_all().map_err(io_err("syncing"))?;
        drop(f);
        fail_point("rename")?;
        fs::rename(&tmp, target).map_err(io_err("replacing the file"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        return result;
    }
    // rename をディスクに残す（失敗しても内容は書けているので無視する）
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// 取り消しの結果（戻した内容は、画面の文書を作り直すのに使う）。
#[derive(Clone, Debug)]
pub struct Reverted {
    pub saved: Saved,
    pub bytes: Vec<u8>,
}

/// `path` の直前の保存を取り消す（記録の「保存の前の内容」を書き戻す）。今のディスクの内容が
/// その保存で書いた内容と違えば、`mode` が `CheckConflict` のとき書かずに衝突を返す。
pub fn revert_last(path: &Path, mode: SaveMode, history: &History) -> Result<Reverted, SaveError> {
    let target = resolve_target(path).map_err(|e| SaveError::Io {
        stage: "resolving the link",
        message: e.to_string(),
    })?;
    let record = history
        .latest_for(&target)
        .map_err(|e| SaveError::Record(e.to_string()))?
        .ok_or(SaveError::NothingToRevert)?;
    let before = history
        .read_before(&record)
        .map_err(|e| SaveError::Record(e.to_string()))?
        .ok_or(SaveError::NoContentToRestore)?;
    let expected = Baseline {
        size: record.after_size,
        hash: record.after_hash.clone(),
        modified: None,
    };
    let saved = save(
        SaveRequest {
            path: &target,
            bytes: &before,
            expected: &expected,
            mode,
            kind: RecordKind::Revert,
        },
        history,
    )?;
    Ok(Reverted {
        saved,
        bytes: before,
    })
}

// ---- 試験用の失敗の差し込み（途中で失敗しても元のファイルが残ることを試す） ----

#[cfg(test)]
thread_local! {
    static FAIL_AT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn fail_point(stage: &'static str) -> Result<(), SaveError> {
    if FAIL_AT.with(|f| f.get()) == Some(stage) {
        return Err(SaveError::Io {
            stage,
            message: "injected failure".into(),
        });
    }
    Ok(())
}

#[cfg(not(test))]
#[inline]
fn fail_point(_stage: &'static str) -> Result<(), SaveError> {
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::document::{OpenLimits, decode, open};
    use crate::test_util::TempDir;

    fn setup(tag: &str) -> (TempDir, History) {
        let tmp = TempDir::new(tag);
        let h = History::new(tmp.0.join("config/history"));
        (tmp, h)
    }

    fn base(path: &Path) -> Baseline {
        read_disk(path).unwrap().unwrap().0
    }

    fn save_text(
        path: &Path,
        text: &[u8],
        expected: &Baseline,
        h: &History,
    ) -> Result<Saved, SaveError> {
        save(
            SaveRequest {
                path,
                bytes: text,
                expected,
                mode: SaveMode::CheckConflict,
                kind: RecordKind::Save,
            },
            h,
        )
    }

    /// 一時フォルダの中のファイル（`.tmp` の残りが無いかも見る）。
    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn saves_records_and_reverts() {
        let (tmp, h) = setup("save-basic");
        let p = tmp.0.join("work/a.txt");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "v1\n").unwrap();
        let b1 = base(&p);
        let s = save_text(&p, b"v2\n", &b1, &h).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"v2\n");
        assert!(s.record_warning.is_none());
        assert_eq!(
            names(p.parent().unwrap()),
            ["a.txt"],
            "一時ファイルが残らない"
        );
        // 新しい基準で続けて保存できる
        let s2 = save_text(&p, b"v3\n", &s.baseline, &h).unwrap();
        // 直前の保存を取り消すと v2 に戻る
        let r = revert_last(&p, SaveMode::CheckConflict, &h).unwrap();
        assert_eq!(r.bytes, b"v2\n");
        assert_eq!(fs::read(&p).unwrap(), b"v2\n");
        // 取り消しも記録されるので、もう一度取り消すと v3 に戻る（戻しの戻し）
        revert_last(&p, SaveMode::CheckConflict, &h).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"v3\n");
        assert_eq!(h.records().unwrap().len(), 4);
        assert_eq!(s2.target, fs::canonicalize(&p).unwrap());
    }

    #[test]
    fn external_change_is_a_conflict_and_nothing_is_written() {
        let (tmp, h) = setup("save-conflict");
        let p = tmp.0.join("a.txt");
        fs::write(&p, "mine\n").unwrap();
        let b = base(&p);
        fs::write(&p, "theirs\n").unwrap();
        let err = save_text(&p, b"edited\n", &b, &h).unwrap_err();
        assert!(matches!(
            err,
            SaveError::Conflict(Conflict::Modified { .. })
        ));
        assert_eq!(fs::read(&p).unwrap(), b"theirs\n", "外の変更は残る");
        assert!(h.records().unwrap().is_empty());
        // 上書きを選ぶと書き、上書きされた外の内容も記録に残る
        let s = save(
            SaveRequest {
                path: &p,
                bytes: b"edited\n",
                expected: &b,
                mode: SaveMode::Overwrite,
                kind: RecordKind::Overwrite,
            },
            &h,
        )
        .unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"edited\n");
        let rec = s.record.unwrap();
        assert_eq!(rec.kind, RecordKind::Overwrite);
        assert_eq!(h.read_before(&rec).unwrap().unwrap(), b"theirs\n");
    }

    #[test]
    fn same_content_with_new_mtime_is_not_a_conflict() {
        let (tmp, h) = setup("save-touch");
        let p = tmp.0.join("a.txt");
        fs::write(&p, "same\n").unwrap();
        let b = base(&p);
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&p, "same\n").unwrap(); // 同じ内容で書き直す（更新時刻だけ変わる）
        assert!(save_text(&p, b"new\n", &b, &h).is_ok());
    }

    #[test]
    fn deleted_file_is_a_conflict() {
        let (tmp, h) = setup("save-deleted");
        let p = tmp.0.join("a.txt");
        fs::write(&p, "x").unwrap();
        let b = base(&p);
        fs::remove_file(&p).unwrap();
        assert_eq!(
            save_text(&p, b"y", &b, &h).unwrap_err(),
            SaveError::Conflict(Conflict::Deleted)
        );
        assert!(!p.exists(), "勝手に作らない");
        // 上書きを選べば作り直す（記録の前の内容は「無かった」）
        let s = save(
            SaveRequest {
                path: &p,
                bytes: b"y",
                expected: &b,
                mode: SaveMode::Overwrite,
                kind: RecordKind::Overwrite,
            },
            &h,
        )
        .unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"y");
        assert_eq!(h.read_before(&s.record.unwrap()).unwrap(), None);
        assert_eq!(
            revert_last(&p, SaveMode::CheckConflict, &h).unwrap_err(),
            SaveError::NoContentToRestore
        );
    }

    #[cfg(unix)]
    #[test]
    fn permissions_are_kept_and_read_only_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let (tmp, h) = setup("save-perm");
        let p = tmp.0.join("run.sh");
        fs::write(&p, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o750)).unwrap();
        let b = base(&p);
        save_text(&p, b"#!/bin/sh\necho hi\n", &b, &h).unwrap();
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o750, "権限を引き継ぐ");

        let ro = tmp.0.join("ro.txt");
        fs::write(&ro, "keep").unwrap();
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o444)).unwrap();
        let b = base(&ro);
        assert!(matches!(
            save_text(&ro, b"changed", &b, &h).unwrap_err(),
            SaveError::ReadOnly(_)
        ));
        assert_eq!(fs::read(&ro).unwrap(), b"keep");
        assert!(
            h.records().unwrap().len() == 1,
            "読み取り専用では記録も増えない"
        );
        let opened = open(&ro, OpenLimits::default()).unwrap();
        assert_eq!(
            opened.read_only,
            Some(crate::document::ReadOnlyReason::NoWritePermission)
        );
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn locked_file_is_refused() {
        let (tmp, h) = setup("save-lock");
        let p = tmp.0.join("locked.txt");
        fs::write(&p, "keep").unwrap();
        let ok = std::process::Command::new("chflags")
            .arg("uchg")
            .arg(&p)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let b = base(&p);
        let err = save_text(&p, b"changed", &b, &h).unwrap_err();
        let _ = std::process::Command::new("chflags")
            .arg("nouchg")
            .arg(&p)
            .status();
        assert!(matches!(err, SaveError::Locked(_)), "{err:?}");
        assert_eq!(fs::read(&p).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_target_is_written_and_link_is_kept() {
        let (tmp, h) = setup("save-link");
        let real = tmp.0.join("real/target.txt");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "old").unwrap();
        let link = tmp.0.join("link.txt");
        std::os::unix::fs::symlink("real/target.txt", &link).unwrap();
        let b = base(&link);
        let s = save_text(&link, b"new", &b, &h).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "リンクのまま"
        );
        assert_eq!(fs::read(&real).unwrap(), b"new");
        assert_eq!(s.target, real);
        // 記録はリンク先の名前で引ける（リンクからでも取り消せる）
        revert_last(&link, SaveMode::CheckConflict, &h).unwrap();
        assert_eq!(fs::read(&real).unwrap(), b"old");
    }

    #[test]
    fn missing_parent_is_an_error() {
        let (tmp, h) = setup("save-parent");
        let p = tmp.0.join("gone/a.txt");
        let b = Baseline::of(b"", None);
        assert!(matches!(
            save(
                SaveRequest {
                    path: &p,
                    bytes: b"x",
                    expected: &b,
                    mode: SaveMode::Overwrite,
                    kind: RecordKind::Save,
                },
                &h
            )
            .unwrap_err(),
            SaveError::ParentMissing(_)
        ));
        assert!(!tmp.0.join("gone").exists());
    }

    #[test]
    fn failure_midway_leaves_the_original() {
        for stage in ["write", "rename"] {
            let (tmp, h) = setup(&format!("save-fail-{stage}"));
            let p = tmp.0.join("a.txt");
            fs::write(&p, "original\n").unwrap();
            let b = base(&p);
            FAIL_AT.with(|f| f.set(Some(stage)));
            let err = save_text(&p, b"new\n", &b, &h).unwrap_err();
            FAIL_AT.with(|f| f.set(None));
            assert!(matches!(err, SaveError::Io { .. }), "{err:?}");
            assert_eq!(fs::read(&p).unwrap(), b"original\n");
            assert_eq!(names(&tmp.0), ["a.txt", "config"], "一時ファイルが残らない");
            assert!(h.records().unwrap().is_empty(), "記録は増えない");
            let blobs = tmp.0.join("config/history/blobs");
            assert_eq!(fs::read_dir(&blobs).map(|d| d.count()).unwrap_or(0), 0);
        }
    }

    #[test]
    fn revert_checks_for_changes_after_our_save() {
        let (tmp, h) = setup("save-revert-conflict");
        let p = tmp.0.join("a.txt");
        fs::write(&p, "v1").unwrap();
        let b = base(&p);
        save_text(&p, b"v2", &b, &h).unwrap();
        fs::write(&p, "agent edit").unwrap();
        assert!(matches!(
            revert_last(&p, SaveMode::CheckConflict, &h).unwrap_err(),
            SaveError::Conflict(Conflict::Modified { .. })
        ));
        assert_eq!(fs::read(&p).unwrap(), b"agent edit");
        // 上書きを選べば戻す（エージェントの変更も記録に残る）
        revert_last(&p, SaveMode::Overwrite, &h).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"v1");
        let last = h
            .latest_for(&fs::canonicalize(&p).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(h.read_before(&last).unwrap().unwrap(), b"agent edit");
        assert_eq!(
            revert_last(&tmp.0.join("never.txt"), SaveMode::CheckConflict, &h).unwrap_err(),
            SaveError::NothingToRevert
        );
    }

    #[test]
    fn line_endings_survive_a_save_round_trip() {
        let (tmp, h) = setup("save-crlf");
        let p = tmp.0.join("win.txt");
        fs::write(&p, "a\r\nb\r\n").unwrap();
        let o = open(&p, OpenLimits::default()).unwrap();
        let edited = format!("{}c\n", o.text); // 打った改行は LF
        save_text(&p, &o.format.encode(&edited), &o.baseline, &h).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"a\r\nb\r\nc\r\n");
        let back = decode(&fs::read(&p).unwrap(), None, OpenLimits::default()).unwrap();
        assert_eq!(back.format, o.format);
    }

    #[test]
    fn japanese_nfc_and_nfd_names_are_kept() {
        let (tmp, h) = setup("save-ja");
        // 「が」の NFC（U+304C）と NFD（か U+304B ＋ 濁点 U+3099）
        let nfc = "メモが.md";
        let nfd = "メモか\u{3099}.md";
        for name in [nfc, nfd] {
            let dir = tmp.0.join(if name == nfc { "nfc" } else { "nfd" });
            fs::create_dir_all(&dir).unwrap();
            let p = dir.join(name);
            fs::write(&p, "本文\n").unwrap();
            let o = open(&p, OpenLimits::default()).unwrap();
            let edited = format!("{}追記\n", o.text);
            save_text(&p, &o.format.encode(&edited), &o.baseline, &h).unwrap();
            let listed = names(&dir);
            assert_eq!(listed.len(), 1, "同じ名前のファイルが 1 つだけ: {listed:?}");
            assert_eq!(
                fs::read_to_string(dir.join(&listed[0])).unwrap(),
                "本文\n追記\n"
            );
            revert_last(&p, SaveMode::CheckConflict, &h).unwrap();
            assert_eq!(fs::read_to_string(&p).unwrap(), "本文\n");
        }
    }

    #[test]
    fn history_limit_applies_through_saves() {
        let (tmp, mut h) = setup("save-limit");
        h.max_per_file = 3;
        let p = tmp.0.join("a.txt");
        fs::write(&p, "0").unwrap();
        let mut b = base(&p);
        for i in 1..=6 {
            b = save_text(&p, i.to_string().as_bytes(), &b, &h)
                .unwrap()
                .baseline;
        }
        let recs = h.records().unwrap();
        assert_eq!(recs.len(), 3);
        assert_eq!(h.read_before(&recs[0]).unwrap().unwrap(), b"3");
    }

    fn autosave_at(
        path: &Path,
        text: &[u8],
        expected: &Baseline,
        h: &History,
        now: u64,
    ) -> Result<Saved, SaveError> {
        save_at(
            SaveRequest {
                path,
                bytes: text,
                expected,
                mode: SaveMode::CheckConflict,
                kind: RecordKind::AutoSave,
            },
            h,
            now,
        )
    }

    #[test]
    fn consecutive_autosaves_share_one_record() {
        let (tmp, h) = setup("autosave-merge");
        let p = tmp.0.join("a.txt");
        fs::write(&p, "v0\n").unwrap();
        let now = now_ms();
        let s1 = autosave_at(&p, b"v1\n", &base(&p), &h, now).unwrap();
        assert!(!s1.merged);
        let s2 = autosave_at(&p, b"v2\n", &s1.baseline, &h, now + 1_000).unwrap();
        assert!(s2.merged);
        let s3 = autosave_at(&p, b"v3\n", &s2.baseline, &h, now + 2_000).unwrap();
        assert!(s3.merged);
        let recs = h.records().unwrap();
        assert_eq!(recs.len(), 1, "続けての自動保存は 1 件");
        assert_eq!(recs[0].kind, RecordKind::AutoSave);
        assert_eq!(recs[0].after_hash, crate::document::hash_hex(b"v3\n"));
        assert!(recs[0].updated_ms.is_some());
        assert_eq!(
            h.read_before(&recs[0]).unwrap().as_deref(),
            Some(&b"v0\n"[..]),
            "保存の前の内容は最初の自動保存の前"
        );
        // Revert Last Save は続けての自動保存の前（v0）に戻る
        let r = revert_last(&p, SaveMode::CheckConflict, &h).unwrap();
        assert_eq!(r.bytes, b"v0\n");
        assert_eq!(fs::read(&p).unwrap(), b"v0\n");
        assert_eq!(names(&tmp.0), ["a.txt", "config"], "一時ファイルが残らない");
    }

    #[test]
    fn manual_saves_and_time_gaps_start_new_records() {
        let (tmp, h) = setup("autosave-split");
        let p = tmp.0.join("a.txt");
        fs::write(&p, "v0\n").unwrap();
        let now = now_ms();
        let s1 = autosave_at(&p, b"v1\n", &base(&p), &h, now).unwrap();
        // ⌘S は自動保存にまとめない
        let s2 = save_text(&p, b"v2\n", &s1.baseline, &h).unwrap();
        assert!(!s2.merged);
        // ⌘S の後の自動保存は新しい記録
        let s3 = autosave_at(&p, b"v3\n", &s2.baseline, &h, now + 1_000).unwrap();
        assert!(!s3.merged);
        // 間が空いたら新しい記録
        let s4 = autosave_at(&p, b"v4\n", &s3.baseline, &h, now + MERGE_IDLE_MS + 60_000).unwrap();
        assert!(!s4.merged);
        // 長く続いた（最初から 30 分を超えた）ら新しい記録
        let s5 = autosave_at(&p, b"v5\n", &s4.baseline, &h, now_ms() + MERGE_SPAN_MS + 1).unwrap();
        assert!(!s5.merged);
        let kinds: Vec<RecordKind> = h.records().unwrap().iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                RecordKind::AutoSave,
                RecordKind::Save,
                RecordKind::AutoSave,
                RecordKind::AutoSave,
                RecordKind::AutoSave
            ]
        );
    }

    #[test]
    fn autosave_never_writes_over_external_changes() {
        let (tmp, h) = setup("autosave-conflict");
        let p = tmp.0.join("a.txt");
        fs::write(&p, "v0\n").unwrap();
        let now = now_ms();
        let s1 = autosave_at(&p, b"v1\n", &base(&p), &h, now).unwrap();
        // 外で書き換えられた
        fs::write(&p, "external\n").unwrap();
        let e = autosave_at(&p, b"v2\n", &s1.baseline, &h, now + 1_000).unwrap_err();
        assert!(matches!(e, SaveError::Conflict(Conflict::Modified { .. })));
        assert_eq!(fs::read(&p).unwrap(), b"external\n");
        assert_eq!(h.records().unwrap().len(), 1, "記録も増えない");
        // 消された
        fs::remove_file(&p).unwrap();
        let e = autosave_at(&p, b"v2\n", &s1.baseline, &h, now + 2_000).unwrap_err();
        assert_eq!(e, SaveError::Conflict(Conflict::Deleted));
        assert!(!p.exists(), "消されたファイルを作り直さない");
    }

    #[test]
    fn autosave_after_revert_is_a_new_record() {
        let (tmp, h) = setup("autosave-revert");
        let p = tmp.0.join("a.txt");
        fs::write(&p, "v0\n").unwrap();
        let now = now_ms();
        autosave_at(&p, b"v1\n", &base(&p), &h, now).unwrap();
        let r = revert_last(&p, SaveMode::CheckConflict, &h).unwrap();
        let s = autosave_at(&p, b"v2\n", &r.saved.baseline, &h, now + 1_000).unwrap();
        assert!(!s.merged, "最新の記録は取り消し（Revert）なのでまとめない");
        // 取り消しの取り消しもできる（v2 → v0）
        let r2 = revert_last(&p, SaveMode::CheckConflict, &h).unwrap();
        assert_eq!(r2.bytes, b"v0\n");
    }
}
