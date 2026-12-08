//! 設定ファイルの安全な書き込み（一時ファイル → sync → rename）。
//!
//! 途中で落ちても元のファイルは壊れない。`projects.json`・`archive.json`・`ui-state.json` が使う。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::project::StoreError;

/// `path` に `text`（末尾に改行を足す）を書く。フォルダが無ければ作る。
/// 一時ファイルの名前の通し番号。
static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), StoreError> {
    let dir = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&dir).map_err(|source| StoreError::Io {
        path: dir.clone(),
        source,
    })?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "teraclaw".into());
    // 同じファイルへの書き込みが同時に走っても一時ファイルがぶつからないよう、呼び出しごとに番号を変える
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp-{}-{seq}", std::process::id()));
    let write = || -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        Ok(())
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&tmp);
        return Err(StoreError::Io {
            path: tmp,
            source: e,
        });
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        StoreError::Io {
            path: path.to_path_buf(),
            source: e,
        }
    })
}

/// `path` を読む。無ければ `Ok(None)`。UTF-8 でなければ [`StoreError::Corrupt`]。
pub(crate) fn read_optional(path: &Path) -> Result<Option<String>, StoreError> {
    match fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Err(StoreError::Corrupt {
            path: path.to_path_buf(),
            reason: "not UTF-8".into(),
        }),
        Err(source) => Err(StoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// JSON を読み、`version` を確かめる。`max_version` より新しければ [`StoreError::UnsupportedVersion`]。
pub(crate) fn parse_versioned<T: serde::de::DeserializeOwned>(
    path: &Path,
    text: &str,
    max_version: u32,
) -> Result<T, StoreError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| StoreError::Corrupt {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| StoreError::Corrupt {
            path: path.to_path_buf(),
            reason: "missing version".into(),
        })?;
    let version = u32::try_from(version).unwrap_or(u32::MAX);
    if version > max_version {
        return Err(StoreError::UnsupportedVersion {
            path: path.to_path_buf(),
            found: version,
        });
    }
    serde_json::from_value(value).map_err(|e| StoreError::Corrupt {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })
}

/// 単体テスト用の一時フォルダ（Drop で消す）。利用者の ~/.config/teraclaw は使わない。
#[cfg(test)]
pub(crate) struct TempDir(pub PathBuf);

#[cfg(test)]
impl TempDir {
    #[allow(clippy::unwrap_used)]
    pub(crate) fn new(tag: &str) -> Self {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "teraclaw-core-test-{tag}-{}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{TempDir, write_atomic};

    /// 同じファイルへの同時の書き込みが失敗しない（S3 で、タブの保存が重なって失敗した）。
    #[test]
    fn concurrent_atomic_writes_do_not_collide() {
        let dir = TempDir::new("atomic");
        let path = dir.0.join("state.json");
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || write_atomic(&path, &format!("{{\"n\":{i}}}")))
            })
            .collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .starts_with("{\"n\":")
        );
    }
}
