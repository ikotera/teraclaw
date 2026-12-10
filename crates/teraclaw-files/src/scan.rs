//! ⌘P の候補の走査（S4c）: 開いているフォルダのタブの中のファイルを、`.gitignore` を守って集める。
//!
//! - 全体の常駐の索引は持たない（principles.md）。⌘P を開いたときにバックグラウンドで 1 回だけ走査する
//! - `.gitignore` の対象・`.git` 等の常に出さない項目は入れない。隠し項目（`.github` 等）は入れる
//!   （Zed のファイルの選び方に合わせた。推測）
//! - リンクはたどらない（木と同じ）。大きなフォルダで止まらないよう、件数と時間に上限を設ける

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::listing::{EntryKind, ListOptions, list_dir};

/// 走査の上限。
#[derive(Clone, Copy, Debug)]
pub struct ScanLimits {
    pub max_files: usize,
    pub max_time: Duration,
}

impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            max_files: 50_000,
            max_time: Duration::from_secs(3),
        }
    }
}

/// 走査の結果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scanned {
    /// ルートからの相対パス（区切りは `/`）。幅優先の順。
    pub files: Vec<String>,
    /// 上限で止めた。
    pub truncated: bool,
    /// 読めなかったフォルダの数。
    pub unreadable: usize,
}

/// `root` の中のファイルを集める（バックグラウンドのスレッドで呼ぶ）。
pub fn scan(root: &Path, limits: ScanLimits) -> Scanned {
    let started = Instant::now();
    let opts = ListOptions { hide_dimmed: false };
    let mut out = Scanned::default();
    let mut queue: VecDeque<PathBuf> = VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        if started.elapsed() > limits.max_time {
            out.truncated = true;
            break;
        }
        let Ok(entries) = list_dir(root, &dir, opts, false) else {
            out.unreadable += 1;
            continue;
        };
        for e in entries {
            if e.ignored {
                continue;
            }
            match e.kind {
                EntryKind::Dir => queue.push_back(e.path),
                EntryKind::File | EntryKind::Symlink { target_dir: false } => {
                    if let Ok(rel) = e.path.strip_prefix(root) {
                        out.files.push(rel.to_string_lossy().replace('\\', "/"));
                    }
                    if out.files.len() >= limits.max_files {
                        out.truncated = true;
                        return out;
                    }
                }
                EntryKind::Symlink { target_dir: true } => {}
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::fs;

    #[test]
    fn collects_files_and_skips_ignored() {
        let tmp = TempDir::new("scan");
        let r = &tmp.0;
        fs::create_dir_all(r.join("src/app")).unwrap();
        fs::create_dir_all(r.join("target/debug")).unwrap();
        fs::create_dir_all(r.join(".git")).unwrap();
        fs::create_dir_all(r.join(".github")).unwrap();
        fs::write(r.join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::write(r.join("README.md"), "").unwrap();
        fs::write(r.join("src/app/main.rs"), "").unwrap();
        fs::write(r.join("src/日本語.md"), "").unwrap();
        fs::write(r.join("target/debug/big"), "").unwrap();
        fs::write(r.join("x.log"), "").unwrap();
        fs::write(r.join(".git/HEAD"), "").unwrap();
        fs::write(r.join(".github/ci.yml"), "").unwrap();
        let s = scan(r, ScanLimits::default());
        let mut files = s.files.clone();
        files.sort();
        assert_eq!(
            files,
            [
                ".github/ci.yml",
                ".gitignore",
                "README.md",
                "src/app/main.rs",
                "src/日本語.md"
            ]
        );
        assert!(!s.truncated);
    }

    #[test]
    fn stops_at_the_file_limit() {
        let tmp = TempDir::new("scan-limit");
        for i in 0..30 {
            fs::write(tmp.0.join(format!("f{i}.txt")), "").unwrap();
        }
        let s = scan(
            &tmp.0,
            ScanLimits {
                max_files: 10,
                max_time: Duration::from_secs(5),
            },
        );
        assert_eq!(s.files.len(), 10);
        assert!(s.truncated);
    }

    #[test]
    fn symlinked_folders_are_not_followed() {
        let tmp = TempDir::new("scan-link");
        fs::create_dir_all(tmp.0.join("real")).unwrap();
        fs::write(tmp.0.join("real/a.txt"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(tmp.0.join("real"), tmp.0.join("loop")).unwrap();
        let s = scan(&tmp.0, ScanLimits::default());
        assert_eq!(s.files, ["real/a.txt"]);
    }
}
