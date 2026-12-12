//! 端末のコア（GUI 非依存・teraclaw の他のクレートに非依存。S4d）。
//!
//! - [`session`] — 1 つの端末: PTY の起動と終了、読み書きのスレッド、端末の状態、選択、前面の
//!   プロセスの判定（閉じる前の確認）
//! - [`snapshot`] — 端末の状態から描画用の行の写し（文字・色・属性の連続）を作る
//! - [`keys`] — キー → バイト列、貼り付けの整形（括る貼り付けの注入を防ぐ）、ホイール
//! - [`palette`] — ANSI の 16 色・256 色・24 bit の色、Zed のテーマの `terminal.ansi.*`
//! - [`policy`] — 端末の出力が求めるホストへの操作（クリップボード等）を自動で実行しない方針
//! - [`launch`] — ログインシェル・起動フォルダ・子のプロセスの環境変数の決め方
//! - [`throttle`] — 出力が続くときの描き直しの間引き
//!
//! 端末の中身は `alacritty_terminal`（Apache-2.0）。画面（GPUI）は teraclaw-app の
//! `terminal_view.rs` で、このクレートの写しだけを見て描く。設計は docs/steps/S4d-notes.md。

pub mod keys;
pub mod launch;
pub mod palette;
pub mod policy;
pub mod session;
pub mod snapshot;
pub mod throttle;

pub use keys::{InputModes, Key, Mods, Named};
pub use launch::{ShellSpec, child_env, login_shell, start_dir};
pub use palette::{Palette, Rgb};
pub use session::{Foreground, Notice, SelectKind, Session, SessionOptions};
pub use snapshot::{Cursor, CursorKind, Row, Run, Snapshot, Style};
pub use throttle::{Next, Throttle};
