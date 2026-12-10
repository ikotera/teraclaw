//! teraclaw のファイルの木のコア（GUI・OS 非依存。S4a）。
//!
//! - [`listing`] — フォルダの中身の一覧（隠し項目・`.gitignore` の印、常に出さない項目、自然順）
//! - [`ignore`] — `.gitignore` の判定
//! - [`tree`] — 遅延読み込みの木の状態（展開・選択・キー操作）
//! - [`folders`] — フォルダのタブと、展開の状態の復元のための読み込み
//! - [`git`] — Git の状態の取得（`git` コマンド。読み取りだけ。S4b）
//! - [`watch`] — ファイルの監視の範囲と、出来事のまとめ方（S4b）
//! - [`ops`] — 木でのファイル操作（新規・名前の変更・移動・ゴミ箱）の計画・実行・記録・取り消し（S4c）
//! - [`scan`]・[`fuzzy`] — ⌘P の候補の走査とあいまい一致（S4c）
//!
//! file-classifier（MIT、利用者のリポジトリ）の `tree.rs`・`listing.rs` を写して直した
//! （各ファイルの先頭に出自を書いた）。設計は docs/steps/S4a-notes.md。

pub mod folders;
pub mod fuzzy;
pub mod git;
pub mod ignore;
pub mod listing;
pub mod ops;
pub mod scan;
pub mod tree;
pub mod watch;

pub use folders::{FolderTabs, Loaded, folder_label, load_tree, relative_path};
pub use listing::{Entry, EntryKind, ListOptions, list_dir};
pub use tree::{KeyResult, Row, Tree};

/// 単体テスト用の一時フォルダ（Drop で消す）。
#[cfg(test)]
pub(crate) mod test_util {
    use std::path::PathBuf;

    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        #[allow(clippy::unwrap_used)]
        pub(crate) fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let p = std::env::temp_dir().join(format!(
                "teraclaw-files-test-{tag}-{}-{t}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&p).unwrap();
            // macOS の一時フォルダは /var → /private/var のリンクなので、実体のパスにそろえる
            Self(std::fs::canonicalize(&p).unwrap())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
