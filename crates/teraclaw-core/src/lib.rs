//! teraclaw のコア（GUI・OS・ネットワーク非依存）。
//!
//! - [`model`] — 会話・発言・スキル・定期実行・設定・枠のデータモデル
//! - [`event`] — 会話の出来事（流し込み・道具・承認・完了・エラー・取り消し）
//! - [`capability`] — 機能の問い合わせ（gateway に無い機能は「未対応」）
//! - [`backend`] — gateway に依存しない共通の窓口（`Backend`・`ChatChannel` の trait）
//! - [`state`] — 出来事の列から会話の状態を決める状態機械
//! - [`aggregate`] — 全プロジェクトの一覧の組み立て・絞り込み・並べ替え・件数
//! - [`project`] — プロジェクト（名前＋フォルダ）と会話の対応の保存
//! - [`time`]・[`secret`] — 時刻（相対の表示を含む）、秘密の文字列
//! - [`listing`] — セッション管理の一覧（区分・検索・並べ替え・プロジェクトの見出し）
//! - [`archive`]・[`edit`] — アーカイブの保存と、割り当て・アーカイブの取り消し
//! - [`ui_state`] — 画面の配置（列の幅・区画の比・窓）と開いているタブの保存
//! - [`transcript`] — 会話の表示用のモデル（履歴＋出来事 → 画面に並べる項目）、題名の自動付け
//!
//! 設計の要点は docs/steps/S1-notes.md・S2-notes.md・S3-notes.md。

pub mod aggregate;
pub mod archive;
pub mod backend;
pub mod capability;
pub mod credentials;
pub mod edit;
pub mod event;
mod fsutil;
pub mod listing;
pub mod model;
pub mod project;
pub mod secret;
pub mod state;
pub mod time;
pub mod transcript;
pub mod ui_state;

pub use aggregate::{Overview, RowFilter, SessionRow, SortOrder, StateCounts};
pub use archive::{ArchiveStore, SessionKey};
pub use backend::{Backend, BackendError, ChatChannel};
pub use capability::{Capabilities, Feature, Support};
pub use edit::{EditJournal, SessionEdit};
pub use event::BackendEvent;
pub use listing::{ListFacet, ListItem, ListQuery, ListView};
pub use model::{Session, SessionId};
pub use project::{ProjectStore, StoreError};
pub use secret::SecretString;
pub use state::{LiveState, SessionState};
pub use time::Timestamp;
pub use transcript::{Item, ItemBody, Transcript};

/// ワークスペースの版（Cargo.toml の `[workspace.package] version`）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_semver() {
        let parts: Vec<&str> = VERSION.split('.').collect();
        assert_eq!(parts.len(), 3, "版は MAJOR.MINOR.PATCH の形: {VERSION}");
        assert!(
            parts.iter().all(|p| p.parse::<u64>().is_ok()),
            "数字でない部分がある: {VERSION}"
        );
    }
}
