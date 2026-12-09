//! teraclaw のバックエンド: ZeroClaw gateway（REST `/api/*`・WebSocket `/ws/chat`）のアダプター。
//!
//! - [`wire`] — REST の応答・WebSocket のフレームの型とコアの型への変換（純粋な関数）
//! - [`http`] — REST の接続（`ureq`、同期）。[`teraclaw_core::Backend`] の実装 [`ZeroClawBackend`]
//! - [`ws`] — WebSocket の接続（`tungstenite`、同期）。[`teraclaw_core::ChatChannel`] の実装 [`ZeroClawChat`]
//! - [`caps`] — ZeroClaw の機能（対応表）
//! - [`config`] — 接続の設定（環境変数と OS の資格情報保管庫から）
//!
//! API の記録と対応表は docs/s0/zeroclaw/notes.md。

pub mod caps;
pub mod config;
pub mod credentials;
pub mod http;
pub mod pairing;
pub mod wire;
pub mod ws;

pub use caps::zeroclaw_capabilities;
pub use config::ZeroClawConfig;
pub use http::ZeroClawBackend;
pub use ws::ZeroClawChat;
