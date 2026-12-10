//! teraclaw のエディタのコア（GUI 非依存。S4a）。
//!
//! - [`document`] — 読み込みの判定（大きさ・バイナリ・UTF-8・行数）、改行と BOM の保持、内容の基準
//! - [`save`] — 安全な保存（衝突の判定・記録・一時ファイル → rename）と直前の保存の取り消し
//! - [`history`] — 保存の記録（設定フォルダの `history/`。1 ファイル 20 版・合計 200 MB）
//! - [`language`] — 拡張子 → 色分けの言語
//! - [`hunks`] — 差分の塊と、塊ごとの取り消し・その取り消し（S4b）
//! - [`theme`] — Zed のテーマの JSON（LightMATLAB / DarkMATLAB）を Kit の構文の色の形に整える（S4c）
//! - [`config`] — 設定ファイル（`settings.json` の `editor`: テーマ・字体・行間・自動保存。S4c）
//! - [`autosave`] — 自動保存してよいかの判定（S4c）
//! - [`markdown`] — Markdown のソースとプレビューの位置の対応の補助（S4c）
//!
//! 設計は docs/steps/S4a-notes.md。

pub mod autosave;
pub mod config;
pub mod document;
pub mod history;
pub mod hunks;
pub mod language;
pub mod markdown;
pub mod save;
pub mod theme;

pub use autosave::{AutosaveMode, Skip as AutosaveSkip, TabFacts, Trigger as AutosaveTrigger};
pub use config::EditorConfig;
pub use document::{
    Baseline, DiskCheck, LineEnding, OpenError, OpenLimits, Opened, ReadOnlyReason, TextFormat,
    check_disk, decode, open,
};
pub use history::{History, Record, RecordKind};
pub use hunks::{DiffLimits, DiffOutcome, FileDiff, Hunk, HunkError, LineKind};
pub use language::{Language, language_for};
pub use save::{Conflict, Reverted, SaveError, SaveMode, SaveRequest, Saved, revert_last, save};
pub use theme::{ThemeChoice, ThemeDef, ThemePair};

/// 単体テスト用の一時フォルダ（Drop で消す）。利用者の ~/.config/teraclaw は使わない。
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
                "teraclaw-editor-test-{tag}-{}-{t}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(std::fs::canonicalize(&p).unwrap())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
