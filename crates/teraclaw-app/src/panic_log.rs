//! パニックの内容と場所をファイルに追記する（file-classifier の `install_panic_log` を移した。R-041）。
//!
//! macOS では、OS からの呼び出し（キー・IME・メニューの処理）の中のパニックは巻き戻せずに即座に
//! 強制終了になり、クラッシュレポートに理由が残らない。そのため、標準のフックの前に書き残す。
//! 保存先: macOS は `~/Library/Logs/teraclaw/panic.log`、ほかの OS は `<設定フォルダ>/logs/panic.log`。

use std::io::Write as _;
use std::path::PathBuf;

fn log_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Logs/teraclaw"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        teraclaw_core::project::config_dir()
            .ok()
            .map(|d| d.join("logs"))
    }
}

/// フックを入れる（起動の最初に1回）。
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = log_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let backtrace = std::backtrace::Backtrace::force_capture();
            let now = teraclaw_core::Timestamp::now().to_rfc3339();
            let text = format!(
                "[{now}] teraclaw v{} {info}\n{backtrace}\n",
                teraclaw_core::VERSION
            );
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("panic.log"))
            {
                let _ = f.write_all(text.as_bytes());
            }
        }
        default(info);
    }));
}
