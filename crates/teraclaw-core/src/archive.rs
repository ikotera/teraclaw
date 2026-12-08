//! 会話のアーカイブ（一覧から外して別の場所に置く）。gateway に無いので teraclaw が持つ。
//!
//! 保存先は `<設定フォルダ>/archive.json`（[`crate::project::config_dir`]）。保存は一時ファイル
//! → rename。壊れたファイルは [`StoreError::Corrupt`] を返し、上書きしない。会話の記録そのものは
//! gateway に残り、アーカイブは表示の区分だけ（消さない。戻せる）。

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::model::Session;
use crate::project::StoreError;

/// アーカイブのファイル名。
pub const ARCHIVE_FILE: &str = "archive.json";
/// ファイルの形式の版。
pub const ARCHIVE_FORMAT_VERSION: u32 = 1;

/// 会話を一意に指す鍵（バックエンドの種類＋会話の ID）。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SessionKey {
    pub backend: String,
    pub session_id: String,
}

impl SessionKey {
    pub fn new(backend: impl Into<String>, session_id: impl Into<String>) -> Self {
        Self {
            backend: backend.into(),
            session_id: session_id.into(),
        }
    }

    pub fn of(session: &Session) -> Self {
        Self::new(session.backend.clone(), session.id.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ArchiveFile {
    version: u32,
    #[serde(default)]
    archived: BTreeSet<SessionKey>,
}

/// アーカイブした会話の集合。
#[derive(Clone, Debug)]
pub struct ArchiveStore {
    /// `None` なら保存しない（デモ用。メモリの中だけ）。
    path: Option<PathBuf>,
    archived: BTreeSet<SessionKey>,
}

impl ArchiveStore {
    /// 空の保管庫（保存先だけ決める）。
    pub fn empty(dir: &Path) -> Self {
        Self {
            path: Some(dir.join(ARCHIVE_FILE)),
            archived: BTreeSet::new(),
        }
    }

    /// 保存しない保管庫（デモ用）。
    pub fn in_memory() -> Self {
        Self {
            path: None,
            archived: BTreeSet::new(),
        }
    }

    /// `dir/archive.json` を読む。無ければ空。
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        let path = dir.join(ARCHIVE_FILE);
        let Some(text) = fsutil::read_optional(&path)? else {
            return Ok(Self::empty(dir));
        };
        let file: ArchiveFile = fsutil::parse_versioned(&path, &text, ARCHIVE_FORMAT_VERSION)?;
        Ok(Self {
            path: Some(path),
            archived: file.archived,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn is_archived(&self, key: &SessionKey) -> bool {
        self.archived.contains(key)
    }

    pub fn len(&self) -> usize {
        self.archived.len()
    }

    pub fn is_empty(&self) -> bool {
        self.archived.is_empty()
    }

    /// アーカイブに入れる（`true`）・戻す（`false`）。変わったら `true`。
    pub fn set_archived(&mut self, key: &SessionKey, archived: bool) -> bool {
        if archived {
            self.archived.insert(key.clone())
        } else {
            self.archived.remove(key)
        }
    }

    /// 保存する（保存先が無ければ何もしない）。
    pub fn save(&self) -> Result<(), StoreError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let file = ArchiveFile {
            version: ARCHIVE_FORMAT_VERSION,
            archived: self.archived.clone(),
        };
        let json = serde_json::to_string_pretty(&file).map_err(|e| StoreError::Io {
            path: path.clone(),
            source: io::Error::other(e),
        })?;
        fsutil::write_atomic(path, &json)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    use super::{ARCHIVE_FILE, ArchiveStore, SessionKey};
    use crate::fsutil::TempDir;
    use crate::project::StoreError;

    #[test]
    fn round_trip_and_toggle() {
        let d = TempDir::new("archive");
        let mut s = ArchiveStore::open(&d.0).unwrap();
        assert!(s.is_empty());
        let k = SessionKey::new("zeroclaw", "abc-日本語");
        assert!(s.set_archived(&k, true));
        assert!(!s.set_archived(&k, true), "同じ操作は変化なし");
        s.save().unwrap();
        let s2 = ArchiveStore::open(&d.0).unwrap();
        assert!(s2.is_archived(&k));
        assert!(!s2.is_archived(&SessionKey::new("other", "abc-日本語")));
        let mut s3 = s2.clone();
        assert!(s3.set_archived(&k, false));
        s3.save().unwrap();
        assert!(!ArchiveStore::open(&d.0).unwrap().is_archived(&k));
        // 一時ファイルが残らない
        let names: Vec<String> = fs::read_dir(&d.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [ARCHIVE_FILE]);
    }

    #[test]
    fn corrupt_and_newer_files_are_not_overwritten() {
        let d = TempDir::new("archive-bad");
        let p = d.0.join(ARCHIVE_FILE);
        fs::write(&p, "{ not json").unwrap();
        assert!(matches!(
            ArchiveStore::open(&d.0),
            Err(StoreError::Corrupt { .. })
        ));
        fs::write(&p, r#"{"version": 99, "archived": []}"#).unwrap();
        assert!(matches!(
            ArchiveStore::open(&d.0),
            Err(StoreError::UnsupportedVersion { found: 99, .. })
        ));
        fs::write(&p, r#"{"archived": []}"#).unwrap();
        assert!(matches!(
            ArchiveStore::open(&d.0),
            Err(StoreError::Corrupt { .. })
        ));
    }

    #[test]
    fn in_memory_does_not_write() {
        let mut s = ArchiveStore::in_memory();
        s.set_archived(&SessionKey::new("demo", "1"), true);
        s.save().unwrap();
        assert!(s.path().is_none());
        assert_eq!(s.len(), 1);
    }
}
