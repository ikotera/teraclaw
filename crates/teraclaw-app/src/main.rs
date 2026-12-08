//! teraclaw の GUI（GPUI＋GPUI Kit）。
//!
//! - 引数なし: 横断管理の画面（S2。A オーバービュー・B セッション管理・G ステータスバーと、C〜F の枠）
//! - `teraclaw measure <empty|list|stream|editor>`: S0 の計測用の画面（`scripts/s0_gpui_measure.py` が使う）
//! - `teraclaw --version`: 版を出して終わる
//!
//! 横断管理の画面の環境変数は [`app::settings`] の先頭に一覧がある。

// GPUI の derive（データを持つ Action）が `gpui::` の名前で展開されるため、GPUI Kit を
// `gpui` の名前でも参照できるようにする（gpui-kit の説明どおりの使い方）。
extern crate gpui_kit as gpui;

mod app;
mod app_nap;
mod assets;
mod chat_conn;
mod data;
mod demo;
mod demo_chat;
mod dummy;
mod measure;
mod panic_log;
mod stats;

use std::time::Instant;

fn main() {
    let started = Instant::now();
    panic_log::install();
    // Finder から起動したときに付くことがある `-psn_…` は無視する
    let mut args = std::env::args().skip(1).filter(|a| !a.starts_with("-psn_"));
    match args.next().as_deref() {
        None => app::run(started),
        Some("measure") => measure::run(args.next(), started),
        Some("--version" | "-V") => println!("teraclaw {}", teraclaw_core::VERSION),
        Some(other) => {
            eprintln!(
                "teraclaw: unknown argument “{other}”\nUsage: teraclaw [measure <empty|list|stream|editor>] [--version]"
            );
            std::process::exit(2);
        }
    }
}
