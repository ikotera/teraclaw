//! F の Files のフォルダのタブ（複数のフォルダ。R-017・R-024）と、木の読み込み（展開の状態の復元）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::listing::{Entry, ListOptions, list_dir};

/// 開いているフォルダのタブ（左から順）と選択中のタブ。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderTabs {
    pub roots: Vec<PathBuf>,
    pub active: Option<usize>,
}

impl FolderTabs {
    /// フォルダを足して選ぶ（既に開いていればそれを選ぶ）。位置を返す。
    pub fn add(&mut self, root: PathBuf) -> usize {
        let root = normalize(root);
        let ix = match self.roots.iter().position(|r| *r == root) {
            Some(ix) => ix,
            None => {
                self.roots.push(root);
                self.roots.len() - 1
            }
        };
        self.active = Some(ix);
        ix
    }

    /// タブを閉じる。選択は右隣（無ければ左隣）へ移る。
    pub fn remove(&mut self, ix: usize) -> Option<PathBuf> {
        if ix >= self.roots.len() {
            return None;
        }
        let removed = self.roots.remove(ix);
        self.active = match self.active {
            _ if self.roots.is_empty() => None,
            Some(a) if a > ix => Some(a - 1),
            Some(a) if a == ix => Some(ix.min(self.roots.len() - 1)),
            other => other,
        };
        Some(removed)
    }

    pub fn active_root(&self) -> Option<&Path> {
        self.active
            .and_then(|i| self.roots.get(i))
            .map(PathBuf::as_path)
    }
}

/// 末尾の区切り・`.` を除く（同じフォルダを二重に開かないため）。リンクはたどらない。
pub fn normalize(p: PathBuf) -> PathBuf {
    p.components().collect()
}

/// タブに出すフォルダの名前（最後の部分。無ければパス全体）。
pub fn folder_label(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())
}

/// `root` からの相対パス（`/` 区切り）。`root` の外なら `None`。
pub fn relative_path(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    Some(crate::ignore::path_to_slash(rel))
}

/// 木の読み込みの結果（ルートの中身と、展開していたフォルダの中身）。
#[derive(Debug, Default)]
pub struct Loaded {
    pub root: Vec<Entry>,
    pub children: Vec<(PathBuf, Vec<Entry>)>,
}

/// フォルダ `root` の中身と、`expanded`（親が先。ルートの中の絶対パス）の中身を読む。
/// バックグラウンドのスレッドで呼ぶ。読めないフォルダ・もう無いフォルダは飛ばす。
pub fn load_tree(root: &Path, expanded: &[PathBuf], opts: ListOptions) -> std::io::Result<Loaded> {
    let root_entries = list_dir(root, root, opts, false)?;
    // 展開したフォルダの .gitignore の印（子を読むときに親の印を渡す）
    let mut ignored: HashMap<PathBuf, bool> = root_entries
        .iter()
        .filter(|e| e.is_dir())
        .map(|e| (e.path.clone(), e.ignored))
        .collect();
    let mut children = Vec::new();
    for dir in expanded {
        if !dir.starts_with(root) || dir == root {
            continue;
        }
        let Some(&parent_ignored) = ignored.get(dir) else {
            continue;
        };
        let Ok(kids) = list_dir(root, dir, opts, parent_ignored) else {
            continue;
        };
        for k in kids.iter().filter(|e| e.is_dir()) {
            ignored.insert(k.path.clone(), k.ignored);
        }
        children.push((dir.clone(), kids));
    }
    Ok(Loaded {
        root: root_entries,
        children,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use crate::tree::Tree;
    use std::collections::HashSet;
    use std::fs;

    #[test]
    fn tabs_add_dedupe_remove() {
        let mut t = FolderTabs::default();
        assert_eq!(t.add(PathBuf::from("/a")), 0);
        assert_eq!(t.add(PathBuf::from("/b/")), 1);
        assert_eq!(
            t.add(PathBuf::from("/a/.")),
            0,
            "同じフォルダは二重に開かない"
        );
        assert_eq!(t.active, Some(0));
        assert_eq!(t.roots.len(), 2);
        t.active = Some(1);
        assert_eq!(t.remove(0), Some(PathBuf::from("/a")));
        assert_eq!(t.active, Some(0));
        assert_eq!(t.active_root(), Some(Path::new("/b")));
        t.remove(0);
        assert_eq!(t.active, None);
        assert_eq!(t.remove(3), None);
    }

    #[test]
    fn labels_and_relative_paths() {
        assert_eq!(
            folder_label(Path::new("/Users/me/プロジェクト")),
            "プロジェクト"
        );
        assert_eq!(
            relative_path(Path::new("/r"), Path::new("/r/src/main.rs")).as_deref(),
            Some("src/main.rs")
        );
        assert_eq!(relative_path(Path::new("/r"), Path::new("/x/y")), None);
    }

    #[test]
    fn load_tree_restores_expanded_folders() {
        let tmp = TempDir::new("folders");
        let r = &tmp.0;
        fs::create_dir_all(r.join("src/app")).unwrap();
        fs::create_dir_all(r.join("target/debug")).unwrap();
        fs::write(r.join("src/app/main.rs"), "").unwrap();
        fs::write(r.join("target/debug/bin"), "").unwrap();
        fs::write(r.join(".gitignore"), "target/\n").unwrap();
        let expanded = vec![
            r.join("src"),
            r.join("src/app"),
            r.join("target"),
            r.join("gone"),
            PathBuf::from("/elsewhere"),
        ];
        let loaded = load_tree(r, &expanded, ListOptions::default()).unwrap();
        assert_eq!(loaded.children.len(), 3);
        let target = &loaded.children[2];
        assert!(
            target.1.iter().all(|e| e.ignored),
            "除外のフォルダの中身も除外"
        );
        let mut tree = Tree::default();
        tree.restore(loaded.root, loaded.children, HashSet::new(), None);
        let names: Vec<_> = tree
            .rows
            .iter()
            .map(|row| (row.depth, row.entry.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                (0, "src"),
                (1, "app"),
                (2, "main.rs"),
                (0, "target"),
                (1, "debug"),
                (0, ".gitignore"),
            ]
        );
    }
}
