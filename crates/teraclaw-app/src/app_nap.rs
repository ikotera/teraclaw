//! macOS の App Nap を止める（計測用の選択肢 `TERACLAW_NO_APP_NAP=1`）。
//!
//! 窓が前面に無いアプリは、macOS がタイマーをまとめて間引く（App Nap・タイマーの合体）。
//! 流し込みの刻みが遅れるかを切り分けるため、利用者の操作による処理として activity を宣言する。

/// activity を始め、プロセスの終わりまで保つ。macOS 以外では何もしない。
pub fn disable() {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
        let reason = NSString::from_str("teraclaw S0 measurement");
        let activity = NSProcessInfo::processInfo()
            .beginActivityWithOptions_reason(NSActivityOptions::UserInitiated, &reason);
        // プロセスの終わりまで activity を保つ（解放すると App Nap に戻る）
        std::mem::forget(activity);
    }
}
