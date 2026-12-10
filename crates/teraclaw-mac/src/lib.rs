//! macOS 固有の処理（PLAN §8.1）。今は木のファイル操作（S4c）のゴミ箱だけ。
//!
//! 出自: file-classifier（`~/Github/file-classifier`、MIT、利用者のリポジトリ）の
//! `crates/fc-mac/src/lib.rs` の `move_to_trash`（v1.15.0）を写し、`teraclaw_files::ops::Trash` の
//! 実装にした。

use std::path::{Path, PathBuf};

use teraclaw_files::ops::Trash;

/// OS のゴミ箱（Finder の「ゴミ箱に入れる」と同じ）。ゴミ箱の中のパスを返すので、取り消しはそこから
/// 元の場所へ rename で戻せる。macOS 以外では使えない（エラーを返す）。
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemTrash;

impl Trash for SystemTrash {
    fn trash(&self, path: &Path) -> Result<PathBuf, String> {
        move_to_trash(path)
    }
}

/// ゴミ箱へ移す。成功したら、ゴミ箱の中でのパスを返す。ゴミ箱を持たないボリューム（一部の
/// ネットワークの共有など）ではエラーになる。
#[cfg(target_os = "macos")]
pub fn move_to_trash(path: &Path) -> Result<PathBuf, String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let mut resulting = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
        .map_err(|e| e.localizedDescription().to_string())?;
    resulting
        .and_then(|u| u.path())
        .map(|p| PathBuf::from(p.to_string()))
        .ok_or_else(|| "the location in the Trash is unknown".to_owned())
}

#[cfg(not(target_os = "macos"))]
pub fn move_to_trash(_path: &Path) -> Result<PathBuf, String> {
    Err("the Trash is not supported on this platform yet".to_owned())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use teraclaw_files::ops::{Journal, Request, perform, plan, undo};

    /// 実際のゴミ箱を使うので既定では流さない（`cargo test -p teraclaw-mac -- --ignored`）。
    /// 一時フォルダのファイルをゴミ箱に入れ、取り消しでゴミ箱から元へ戻す（ゴミ箱に何も残さない）。
    #[test]
    #[ignore = "uses the real Trash"]
    fn real_trash_round_trip() {
        let dir = std::env::temp_dir().join(format!("teraclaw-mac-trash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        let f = dir.join("teraclaw-trash-test.txt");
        std::fs::write(&f, "trash me").unwrap();
        let journal = Journal::in_config_dir(&dir.join(".config"));
        let done = perform(
            &plan(&Request::Trash { path: f.clone() }).unwrap(),
            &SystemTrash,
            &journal,
        )
        .unwrap()
        .done;
        assert!(!f.exists());
        assert!(done.to.exists(), "{}", done.to.display());
        eprintln!("trashed to {}", done.to.display());
        undo(&done, &journal).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"trash me");
        assert!(!done.to.exists(), "ゴミ箱に残らない");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
