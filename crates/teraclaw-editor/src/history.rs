//! 保存の記録（保存の前の内容を残し、「Revert Last Save」で戻せるようにする。PLAN §5）。
//!
//! 置き場所は設定フォルダの `history/`（既定 `~/.config/teraclaw/history/`。プロジェクトの
//! フォルダの中には何も作らない）。
//!
//! - `index.jsonl`: 1 行 1 件の JSON（JSON Lines）。保存が終わってから追記する。壊れた行は飛ばす。
//! - `blobs/<id>`: 保存の前のファイルの内容（そのままのバイト列）。保存の**前に**書く。
//!
//! 上限は 1 ファイル 20 版・合計 200 MB（Q20 の決定）。超えたら古いものから消す。
//!
//! 出自: file-classifier（`~/Github/file-classifier`、MIT、利用者のリポジトリ）の
//! `crates/fc-core/src/journal.rs`（v1.15.0、0917185）の型（JSON Lines の追記・壊れた行を飛ばす
//! 読み込み・時刻からの ID）を写して、保存の記録に合わせて直した（本文の保管・上限・刈り込みを足した）。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// 1 ファイルあたりに残す版の数。
pub const DEFAULT_MAX_PER_FILE: usize = 20;
/// 記録の合計の上限（本文の大きさの合計）。
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 200 * 1024 * 1024;
/// 索引に書かれずに残った本文（保存の途中で落ちたもの）を消すまでの時間。
const ORPHAN_GRACE_SECS: u64 = 3600;

const INDEX: &str = "index.jsonl";
const BLOBS: &str = "blobs";

/// 記録の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordKind {
    /// 普通の保存（⌘S）。
    Save,
    /// 外部の変更を上書きした保存。
    Overwrite,
    /// 「Revert Last Save」による書き戻し。
    Revert,
    /// 差分のタブの「Revert Hunk」（塊だけを HEAD に戻した。S4b）。
    RevertHunk,
    /// 自動保存（S4c）。続けての自動保存は 1 件の記録にまとめる（保存の前の内容は最初の 1 回の
    /// 前のまま、保存した内容だけを更新する。[`History::amend`]）。
    AutoSave,
}

/// 記録の 1 件（1 回の保存）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    /// UNIX 時刻（ミリ秒）。
    pub time_ms: u64,
    /// 書いたファイル（リンクをたどった先の実体のパス）。
    pub path: PathBuf,
    pub kind: RecordKind,
    /// 保存の前の内容の大きさ・ハッシュ。保存の前にファイルが無かったら `None`（本文も無い）。
    pub before_size: Option<u64>,
    pub before_hash: Option<String>,
    /// 保存した内容の大きさ・ハッシュ（取り消しの前の衝突の判定に使う）。
    pub after_size: u64,
    pub after_hash: String,
    /// 続けての自動保存でまとめたとき、最後に更新した時刻（UNIX ミリ秒）。S4b までの記録には無い。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<u64>,
}

impl Record {
    /// 最後に書いた時刻（まとめた自動保存なら最後の 1 回）。
    pub fn last_write_ms(&self) -> u64 {
        self.updated_ms.unwrap_or(self.time_ms)
    }
}

/// 保存の前に書いた本文（まだ索引に載っていない）。
#[derive(Debug)]
pub struct Staged {
    id: String,
    blob: Option<PathBuf>,
    before_size: Option<u64>,
    before_hash: Option<String>,
}

/// 保存の記録の保管庫。
#[derive(Clone, Debug)]
pub struct History {
    dir: PathBuf,
    pub max_per_file: usize,
    pub max_total_bytes: u64,
}

static SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl History {
    /// `config_dir/history` を使う。
    pub fn in_config_dir(config_dir: &Path) -> Self {
        Self::new(config_dir.join("history"))
    }

    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            max_per_file: DEFAULT_MAX_PER_FILE,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join(INDEX)
    }

    fn blob_path(&self, id: &str) -> PathBuf {
        self.dir.join(BLOBS).join(id)
    }

    /// 保存の前の内容を書く（索引にはまだ載せない）。`before` が `None` ならファイルが無かった。
    pub fn stage(&self, before: Option<&[u8]>) -> io::Result<Staged> {
        let id = format!(
            "{}-{}-{}",
            now_ms(),
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let Some(bytes) = before else {
            return Ok(Staged {
                id,
                blob: None,
                before_size: None,
                before_hash: None,
            });
        };
        let blobs = self.dir.join(BLOBS);
        fs::create_dir_all(&blobs)?;
        let path = self.blob_path(&id);
        let write = || -> io::Result<()> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            f.write_all(bytes)?;
            f.sync_all()
        };
        if let Err(e) = write() {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        Ok(Staged {
            id,
            blob: Some(path),
            before_size: Some(bytes.len() as u64),
            before_hash: Some(crate::document::hash_hex(bytes)),
        })
    }

    /// 保存に失敗したときに、書いた本文を消す。
    pub fn discard(&self, staged: Staged) {
        if let Some(p) = staged.blob {
            let _ = fs::remove_file(p);
        }
    }

    /// 保存が終わったので索引に載せ、上限を超えた古いものを消す。
    pub fn commit(
        &self,
        staged: Staged,
        path: &Path,
        kind: RecordKind,
        after: &[u8],
    ) -> io::Result<Record> {
        let record = Record {
            id: staged.id,
            time_ms: now_ms(),
            path: path.to_path_buf(),
            kind,
            before_size: staged.before_size,
            before_hash: staged.before_hash,
            after_size: after.len() as u64,
            after_hash: crate::document::hash_hex(after),
            updated_ms: None,
        };
        let mut line = serde_json::to_string(&record).map_err(io::Error::other)?;
        line.push('\n');
        fs::create_dir_all(&self.dir)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.index_path())?;
        file.write_all(line.as_bytes())?;
        file.sync_all()?;
        self.prune()?;
        Ok(record)
    }

    /// 記録 `id` の「保存した内容」を `after` に書き換える（続けての自動保存をまとめる。S4c）。
    /// 保存の前の内容（本文）は変えない。索引は一時ファイル → rename で書き直す。
    pub fn amend(&self, id: &str, after: &[u8]) -> io::Result<Record> {
        let mut records = self.records()?;
        let Some(r) = records.iter_mut().find(|r| r.id == id) else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no save record {id}"),
            ));
        };
        r.after_size = after.len() as u64;
        r.after_hash = crate::document::hash_hex(after);
        r.updated_ms = Some(now_ms().max(r.time_ms));
        let updated = r.clone();
        let mut text = String::new();
        for r in &records {
            text.push_str(&serde_json::to_string(r).map_err(io::Error::other)?);
            text.push('\n');
        }
        write_atomic(&self.index_path(), text.as_bytes())?;
        Ok(updated)
    }

    /// 全件（古い順）。壊れた行（書き込みの途中で落ちた等）は飛ばす。
    pub fn records(&self) -> io::Result<Vec<Record>> {
        let text = match fs::read_to_string(self.index_path()) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect())
    }

    /// `path` の最新の記録。
    pub fn latest_for(&self, path: &Path) -> io::Result<Option<Record>> {
        Ok(self.records()?.into_iter().rev().find(|r| r.path == path))
    }

    /// 記録の保存の前の内容（ファイルが無かったなら `None`）。
    pub fn read_before(&self, record: &Record) -> io::Result<Option<Vec<u8>>> {
        if record.before_size.is_none() {
            return Ok(None);
        }
        fs::read(self.blob_path(&record.id)).map(Some)
    }

    /// 上限（1 ファイル N 版・合計の大きさ）を超えた古い記録と、索引に無い古い本文を消す。
    pub fn prune(&self) -> io::Result<()> {
        let records = self.records()?;
        let mut keep = vec![true; records.len()];
        // 1 ファイルあたり新しい N 件
        let mut per_file: std::collections::HashMap<&Path, usize> = Default::default();
        for (i, r) in records.iter().enumerate().rev() {
            let n = per_file.entry(r.path.as_path()).or_default();
            *n += 1;
            if *n > self.max_per_file {
                keep[i] = false;
            }
        }
        // 合計の大きさ（新しい方から数えて、超えたら古いものを落とす）
        let mut total = 0u64;
        for (i, r) in records.iter().enumerate().rev() {
            if !keep[i] {
                continue;
            }
            total += r.before_size.unwrap_or(0);
            if total > self.max_total_bytes {
                keep[i] = false;
            }
        }
        let changed = keep.iter().any(|k| !k);
        if changed {
            let mut text = String::new();
            for (r, k) in records.iter().zip(&keep) {
                if *k {
                    text.push_str(&serde_json::to_string(r).map_err(io::Error::other)?);
                    text.push('\n');
                }
            }
            write_atomic(&self.index_path(), text.as_bytes())?;
            for (r, k) in records.iter().zip(&keep) {
                if !*k {
                    let _ = fs::remove_file(self.blob_path(&r.id));
                }
            }
        }
        // 索引に無い本文（保存の途中で落ちたもの）は、時間が経っていれば消す
        let live: std::collections::HashSet<&str> = records
            .iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(r, _)| r.id.as_str())
            .collect();
        if let Ok(dir) = fs::read_dir(self.dir.join(BLOBS)) {
            let now = SystemTime::now();
            for item in dir.flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                if live.contains(name.as_str()) {
                    continue;
                }
                let old = item
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| now.duration_since(t).ok())
                    .is_some_and(|d| d.as_secs() > ORPHAN_GRACE_SECS);
                if old {
                    let _ = fs::remove_file(item.path());
                }
            }
        }
        Ok(())
    }

    /// 記録の本文の合計の大きさ（計測・表示用）。
    pub fn total_bytes(&self) -> io::Result<u64> {
        Ok(self
            .records()?
            .iter()
            .map(|r| r.before_size.unwrap_or(0))
            .sum())
    }
}

/// 一時ファイル → sync → rename（索引の書き直し用）。
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(
        ".{}.tmp-{}-{}",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let write = || -> io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn stage_commit_and_read_back() {
        let tmp = TempDir::new("hist");
        let h = History::new(tmp.0.join("history"));
        let file = tmp.0.join("a.txt");
        let s = h.stage(Some(b"before")).unwrap();
        let rec = h.commit(s, &file, RecordKind::Save, b"after").unwrap();
        assert_eq!(h.latest_for(&file).unwrap(), Some(rec.clone()));
        assert_eq!(
            h.read_before(&rec).unwrap().as_deref(),
            Some(&b"before"[..])
        );
        assert_eq!(rec.after_size, 5);
        // 無かったファイル
        let s = h.stage(None).unwrap();
        let rec2 = h.commit(s, &file, RecordKind::Overwrite, b"x").unwrap();
        assert_eq!(h.read_before(&rec2).unwrap(), None);
        // 壊れた行は飛ばす
        OpenOptions::new()
            .append(true)
            .open(h.index_path())
            .unwrap()
            .write_all(b"{\"id\":")
            .unwrap();
        assert_eq!(h.records().unwrap().len(), 2);
    }

    #[test]
    fn discard_removes_the_staged_blob() {
        let tmp = TempDir::new("hist-discard");
        let h = History::new(tmp.0.join("history"));
        let s = h.stage(Some(b"x")).unwrap();
        let blob = s.blob.clone().unwrap();
        assert!(blob.exists());
        h.discard(s);
        assert!(!blob.exists());
        assert!(h.records().unwrap().is_empty());
    }

    #[test]
    fn keeps_twenty_versions_per_file() {
        let tmp = TempDir::new("hist-per-file");
        let h = History::new(tmp.0.join("history"));
        let a = tmp.0.join("a.txt");
        let b = tmp.0.join("b.txt");
        for i in 0..25u8 {
            let s = h.stage(Some(&[i])).unwrap();
            h.commit(s, &a, RecordKind::Save, b"z").unwrap();
        }
        let s = h.stage(Some(b"b0")).unwrap();
        h.commit(s, &b, RecordKind::Save, b"z").unwrap();
        let recs = h.records().unwrap();
        let of_a: Vec<_> = recs.iter().filter(|r| r.path == a).collect();
        assert_eq!(of_a.len(), 20);
        // 残ったのは新しい 20 版（内容 5..25）
        assert_eq!(h.read_before(of_a[0]).unwrap().unwrap(), vec![5u8]);
        assert_eq!(recs.iter().filter(|r| r.path == b).count(), 1);
        let blobs = fs::read_dir(tmp.0.join("history/blobs")).unwrap().count();
        assert_eq!(blobs, 21, "消した記録の本文も消える");
    }

    #[test]
    fn total_size_limit_drops_oldest_across_files() {
        let tmp = TempDir::new("hist-total");
        let mut h = History::new(tmp.0.join("history"));
        h.max_total_bytes = 25;
        for (i, name) in ["a", "b", "c", "d"].iter().enumerate() {
            let s = h.stage(Some(&[i as u8; 10])).unwrap();
            h.commit(s, &tmp.0.join(name), RecordKind::Save, b"z")
                .unwrap();
        }
        let recs = h.records().unwrap();
        let names: Vec<_> = recs
            .iter()
            .map(|r| r.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["c", "d"], "合計 25 バイトに収まる新しいものだけ");
        assert!(h.total_bytes().unwrap() <= 25);
    }
}
