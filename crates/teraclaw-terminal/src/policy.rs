//! 端末の出力が求める「ホスト（この Mac・アプリ）への操作」の扱いの方針。
//!
//! 端末で動くプログラム（または `cat` したファイル・リモートの出力）は、エスケープシーケンスで
//! クリップボードの書き換え・読み出し（OSC 52）、題名の変更、色の問い合わせなどを求められる。
//! **端末の出力でホストの操作を自動で実行しない**（S4d の安全策）ため、ここで種類ごとに扱いを
//! 決め、単体テストで固定する。
//!
//! - クリップボードの書き換え・読み出し: 拒否（読み出しを許すと、クリップボードの中身が
//!   プログラムへ漏れる。書き換えを許すと、利用者が貼り付ける内容を差し替えられる）。数だけ数える。
//! - 題名: 表示だけに使う（制御文字を取り除き、長さを切る）。
//! - 色・大きさの問い合わせ、端末からの応答（DA・DSR 等）: PTY へ返すだけ（ホストの操作ではない）。
//! - ベル: 表示の印だけ（音は鳴らさない）。
//! - リンク（OSC 8）・作業フォルダの通知（OSC 7）: そもそも何もしない（開かない・移らない）。

/// 出力の求めの種類（alacritty_terminal の `Event` を、GUI に依存しない形にしたもの）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Redraw,
    Title,
    ResetTitle,
    ClipboardStore,
    ClipboardLoad,
    ColorQuery,
    SizeQuery,
    TerminalReply,
    Bell,
    CursorBlink,
    MouseCursor,
    ChildExit,
    Exit,
}

/// 扱い。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// 画面を描き直す。
    Redraw,
    /// 題名（表示だけ）を変える。
    ShowTitle,
    /// PTY へ応答を書く（ホストの操作ではない）。
    ReplyToPty,
    /// 表示の印だけ（ベル）。
    Indicate,
    /// 拒否して数える。
    Deny,
    /// 子のプロセスが終わった。
    Exited,
    /// 何もしない。
    Ignore,
}

/// 方針（変えられるのはここだけ）。
pub fn decide(req: Request) -> Decision {
    match req {
        Request::Redraw => Decision::Redraw,
        Request::Title | Request::ResetTitle => Decision::ShowTitle,
        Request::ClipboardStore | Request::ClipboardLoad => Decision::Deny,
        Request::ColorQuery | Request::SizeQuery | Request::TerminalReply => Decision::ReplyToPty,
        Request::Bell => Decision::Indicate,
        Request::ChildExit | Request::Exit => Decision::Exited,
        Request::CursorBlink | Request::MouseCursor => Decision::Ignore,
    }
}

/// 題名に使える形にする（制御文字を除き、前後の空白を落とし、80 文字で切る）。
pub fn sanitize_title(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    cleaned.trim().chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_operations_are_never_auto_executed() {
        assert_eq!(decide(Request::ClipboardStore), Decision::Deny);
        assert_eq!(decide(Request::ClipboardLoad), Decision::Deny);
        // 応答は PTY へ返すだけ、ベルは印だけ
        assert_eq!(decide(Request::TerminalReply), Decision::ReplyToPty);
        assert_eq!(decide(Request::ColorQuery), Decision::ReplyToPty);
        assert_eq!(decide(Request::Bell), Decision::Indicate);
        assert_eq!(decide(Request::Title), Decision::ShowTitle);
        assert_eq!(decide(Request::ChildExit), Decision::Exited);
    }

    #[test]
    fn titles_are_sanitized() {
        assert_eq!(sanitize_title("  vim\x07 main.rs \x1b "), "vim main.rs");
        assert_eq!(sanitize_title(&"あ".repeat(200)).chars().count(), 80);
    }
}
