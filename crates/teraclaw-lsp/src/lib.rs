//! teraclaw の言語サーバーのクライアントのコア（S4e。GUI・teraclaw の他のクレートに依存しない。R-048）。
//!
//! - [`framing`] — `Content-Length` の枠組みの読み書き
//! - [`text`] — 文字の位置の変換（サーバーの UTF-8 / UTF-16 ⇄ エディタの「文字の桁」）
//! - [`uri`] — パス ⇄ `file:` の URI
//! - [`spec`] — 言語 → サーバーの種類、根のフォルダ、コマンドの探し方（ワークスペースの中を探さない）
//! - [`config`] — `settings.json` の `lsp` の節
//! - [`client`] — 1 つのサーバーのプロセス・送受信・状態（制御のスレッド。呼び出し側は待たない）
//! - [`manager`] — 文書の割り当て、同時に動かす数の上限（既定 2）、使われないときの停止（既定 10 分）
//!
//! 対象は診断と補完（`initialize`・`initialized`・`didOpen`・`didChange`（全文）・`didSave`・`didClose`・
//! `publishDiagnostics`・`completion`・`shutdown`・`exit`）。設計と試験の結果は docs/steps/S4e-notes.md。

pub mod client;
pub mod config;
pub mod framing;
pub mod manager;
pub mod spec;
pub mod text;
pub mod uri;

/// LSP の型（GPUI Kit と同じ版。アプリはこれを通して Kit の補完・診断の型に渡す）。
pub use lsp_types;

pub use client::{
    Client, CompletionReply, Event, RequestError, ServerId, ServerInfo, ServerSpec, ServerState,
    Sink, StopReason,
};
pub use config::{LspConfig, ServerConfig};
pub use manager::{Attach, Manager, ServerKey, ServerStatus};
pub use spec::{CommandSpec, ServerKind, classify};
pub use text::Encoding;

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
            let p = std::env::temp_dir().join(format!(
                "teraclaw-lsp-test-{tag}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&p);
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
