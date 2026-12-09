//! フォルダの中身の一覧（1 回の走査、lstat）。
//!
//! 出自: file-classifier（`~/Github/file-classifier`、MIT、利用者のリポジトリ）の
//! `crates/fc-core/src/listing.rs`（v1.15.0、0917185）を写して直した。タグ・自動タグ・SMB の
//! 名前の扱いを除き、隠し項目・`.gitignore` の対象の印、常に出さない項目（Zed の
//! `file_scan_exclusions` の既定と同じ）、フォルダを先にした自然順の並べ替えを足した。

use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::ignore::IgnoreStack;

/// 常に出さない名前（Zed の `file_scan_exclusions` の既定）。
pub const ALWAYS_EXCLUDED: &[&str] = &[
    ".git",
    ".svn",
    ".hg",
    ".jj",
    "CVS",
    ".DS_Store",
    "Thumbs.db",
    ".classpath",
    ".settings",
];

/// 一覧の 1 項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    /// ファイル名（UTF-8 でない部分は置換文字）。
    pub name: String,
    pub kind: EntryKind,
    /// ファイルの大きさ（バイト）。フォルダは `None`。
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    /// 名前が `.` で始まる。
    pub hidden: bool,
    /// `.gitignore` の対象（親が対象なら子も対象）。
    pub ignored: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    /// シンボリックリンク。`target_dir` はリンク先がフォルダか（木では開かない。たどると
    /// ループやルートの外に出るため）。
    Symlink {
        target_dir: bool,
    },
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }

    /// エディタで開ける候補（ファイルか、ファイルを指すリンク）。
    pub fn is_file_like(&self) -> bool {
        matches!(
            self.kind,
            EntryKind::File | EntryKind::Symlink { target_dir: false }
        )
    }

    /// 薄く出す（隠し項目か `.gitignore` の対象）。
    pub fn dimmed(&self) -> bool {
        self.hidden || self.ignored
    }
}

/// 一覧の出し方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ListOptions {
    /// 隠し項目と `.gitignore` の対象を出さない（既定は薄く出す。Zed と同じ）。
    pub hide_dimmed: bool,
}

/// 木のルート `root` の中のフォルダ `dir` の中身を、フォルダを先にした自然順で返す。
/// `parent_ignored` は `dir` 自身が `.gitignore` の対象か（中身もすべて対象になる）。
pub fn list_dir(
    root: &Path,
    dir: &Path,
    opts: ListOptions,
    parent_ignored: bool,
) -> io::Result<Vec<Entry>> {
    let ignore = if parent_ignored {
        IgnoreStack::default()
    } else {
        IgnoreStack::load(root, dir)
    };
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        if ALWAYS_EXCLUDED.contains(&name.as_str()) {
            continue;
        }
        // DirEntry::metadata は lstat（リンクをたどらない）
        let Ok(meta) = item.metadata() else { continue };
        let path = item.path();
        let kind = if meta.file_type().is_symlink() {
            EntryKind::Symlink {
                target_dir: std::fs::metadata(&path).is_ok_and(|m| m.is_dir()),
            }
        } else if meta.is_dir() {
            EntryKind::Dir
        } else {
            EntryKind::File
        };
        let hidden = name.starts_with('.');
        let ignored = parent_ignored || {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            ignore.is_ignored(rel, kind == EntryKind::Dir)
        };
        if opts.hide_dimmed && (hidden || ignored) {
            continue;
        }
        entries.push(Entry {
            size: (kind != EntryKind::Dir).then_some(meta.len()),
            modified: meta.modified().ok(),
            path,
            name,
            kind,
            hidden,
            ignored,
        });
    }
    entries.sort_by(compare_entries);
    Ok(entries)
}

/// フォルダ（とフォルダを指すリンク）を先に、名前は自然順（Zed・Finder と同じく大文字小文字を
/// 区別せず、数字の並びは数として比べる）。
pub fn compare_entries(a: &Entry, b: &Entry) -> Ordering {
    let dir_like = |e: &Entry| {
        matches!(
            e.kind,
            EntryKind::Dir | EntryKind::Symlink { target_dir: true }
        )
    };
    match (dir_like(a), dir_like(b)) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => natural_cmp(&a.name, &b.name).then_with(|| a.name.cmp(&b.name)),
    }
}

/// 名前の比較（大文字小文字を区別せず、数字の並びは数として比べる）。
///
/// 出自: file-classifier の `crates/fc-app/src/tree.rs` の `natural_cmp`（そのまま）。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(c);
                        it.next();
                    }
                    n
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (m2, n2) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let ord = m2.len().cmp(&n2.len()).then_with(|| m2.cmp(n2));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// 1 つのパスの項目（木のルートに使う）。
pub fn entry_for(path: &Path) -> Option<Entry> {
    let meta = path.symlink_metadata().ok()?;
    let kind = if meta.file_type().is_symlink() {
        EntryKind::Symlink {
            target_dir: path.is_dir(),
        }
    } else if meta.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    Some(Entry {
        hidden: name.starts_with('.'),
        name,
        kind,
        size: (kind != EntryKind::Dir).then_some(meta.len()),
        modified: meta.modified().ok(),
        path: path.to_path_buf(),
        ignored: false,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::fs;

    #[test]
    fn lists_dirs_first_in_natural_order_with_flags() {
        let tmp = TempDir::new("listing");
        let r = &tmp.0;
        fs::write(r.join("b10.txt"), "1").unwrap();
        fs::write(r.join("b9.txt"), "12").unwrap();
        fs::write(r.join("A.md"), "").unwrap();
        fs::write(r.join(".env"), "").unwrap();
        fs::write(r.join(".DS_Store"), "").unwrap();
        fs::create_dir(r.join(".git")).unwrap();
        fs::create_dir(r.join("src")).unwrap();
        fs::create_dir(r.join("target")).unwrap();
        fs::write(r.join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::write(r.join("x.log"), "").unwrap();
        let list = list_dir(r, r, ListOptions::default(), false).unwrap();
        let names: Vec<_> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "src",
                "target",
                ".env",
                ".gitignore",
                "A.md",
                "b9.txt",
                "b10.txt",
                "x.log"
            ]
        );
        let get = |n: &str| list.iter().find(|e| e.name == n).unwrap();
        assert!(get("target").ignored && !get("src").ignored);
        assert!(get(".env").hidden && get(".env").dimmed());
        assert!(get("x.log").ignored);
        assert_eq!(get("b9.txt").size, Some(2));
        assert_eq!(get("src").size, None);

        let hidden = list_dir(r, r, ListOptions { hide_dimmed: true }, false).unwrap();
        let names: Vec<_> = hidden.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["src", "A.md", "b9.txt", "b10.txt"]);
    }

    #[test]
    fn children_of_ignored_folder_are_ignored() {
        let tmp = TempDir::new("listing-ign");
        let r = &tmp.0;
        fs::create_dir_all(r.join("target/debug")).unwrap();
        fs::write(r.join("target/debug/app"), "").unwrap();
        let list = list_dir(r, &r.join("target"), ListOptions::default(), true).unwrap();
        assert!(list.iter().all(|e| e.ignored));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed_as_folders() {
        let tmp = TempDir::new("listing-link");
        let r = &tmp.0;
        fs::create_dir(r.join("real")).unwrap();
        fs::write(r.join("file.txt"), "x").unwrap();
        std::os::unix::fs::symlink(r.join("real"), r.join("link-dir")).unwrap();
        std::os::unix::fs::symlink(r.join("file.txt"), r.join("link-file")).unwrap();
        let list = list_dir(r, r, ListOptions::default(), false).unwrap();
        let get = |n: &str| list.iter().find(|e| e.name == n).unwrap();
        assert_eq!(
            get("link-dir").kind,
            EntryKind::Symlink { target_dir: true }
        );
        assert!(!get("link-dir").is_dir());
        assert!(get("link-file").is_file_like());
    }

    #[test]
    fn japanese_names_sort_and_survive() {
        let tmp = TempDir::new("listing-ja");
        let r = &tmp.0;
        fs::write(r.join("日本語のメモ.md"), "").unwrap();
        fs::write(r.join("2章.md"), "").unwrap();
        fs::write(r.join("10章.md"), "").unwrap();
        let list = list_dir(r, r, ListOptions::default(), false).unwrap();
        let names: Vec<_> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["2章.md", "10章.md", "日本語のメモ.md"]);
    }

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("file2", "File10"), Ordering::Less);
        assert_eq!(natural_cmp("a", "B"), Ordering::Less);
        assert_eq!(natural_cmp("x01", "x1"), Ordering::Equal);
    }
}
