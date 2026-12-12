//! キー → 端末へ送るバイト列（xterm の形）と、貼り付けの整形。
//!
//! GUI に依存しないよう、キーは自前の [`Key`]・[`Mods`] で受け取る（GPUI のキーの名前は
//! アプリの側で変換する）。打った文字そのもの（IME の確定を含む）は [`encode_text`] で送り、
//! ここでは「文字にならないキー」と Ctrl・Option の組み合わせを扱う。

/// 修飾キー。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// ⌘（macOS）。端末へは送らない（アプリのショートカット）。
    pub cmd: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: false,
        cmd: false,
    };

    /// xterm の修飾の番号（1 + shift + 2·alt + 4·ctrl）。修飾が無ければ `None`。
    fn xterm_param(self) -> Option<u8> {
        let n = u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl);
        (n > 0).then_some(n + 1)
    }
}

/// 文字にならないキー。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1〜F12。
    F(u8),
}

/// 押されたキー。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Named(Named),
    /// 文字のキー（`ctrl-c` の `c` 等。小文字で渡す）。
    Char(char),
}

/// 端末の入力に関わるモード（端末のプログラムが切り替える）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputModes {
    /// アプリのカーソルキー（DECCKM。vim・less・htop が使う）。
    pub app_cursor: bool,
    /// 貼り付けを括る（bracketed paste。zsh・vim 等が使う）。
    pub bracketed_paste: bool,
    /// 代替画面（全画面のプログラムが動いている）。
    pub alt_screen: bool,
    /// ホイールを上下キーとして送ってよい（alternate scroll）。
    pub alternate_scroll: bool,
    /// マウスの報告を求められている（クリック・移動・ドラッグのどれか）。
    pub mouse_report: bool,
    /// SGR 形式のマウスの報告。
    pub sgr_mouse: bool,
}

/// 文字にならないキーと、Ctrl・Option の組み合わせを、端末へ送るバイト列にする。
/// ⌘ を含むキー、修飾なし（Shift だけを含む）の文字は `None`（アプリのショートカット、
/// または文字の入力の経路で送る）。`option_as_meta` が偽なら Option＋文字も `None`
/// （macOS の Terminal の既定と同じく、Option で打つ特殊文字を文字の入力として扱う）。
pub fn encode_key(
    key: &Key,
    mods: Mods,
    modes: InputModes,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    if mods.cmd {
        return None;
    }
    match key {
        Key::Char(c) => encode_char(*c, mods, option_as_meta),
        Key::Named(n) => Some(encode_named(*n, mods, modes)),
    }
}

fn encode_char(c: char, mods: Mods, option_as_meta: bool) -> Option<Vec<u8>> {
    let meta = mods.alt && option_as_meta;
    if mods.ctrl {
        let byte = ctrl_byte(c)?;
        let mut out = Vec::with_capacity(2);
        if meta {
            out.push(0x1b);
        }
        out.push(byte);
        return Some(out);
    }
    if meta {
        let mut out = vec![0x1b];
        let mut buf = [0u8; 4];
        let ch = if mods.shift {
            c.to_ascii_uppercase()
        } else {
            c
        };
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        return Some(out);
    }
    None
}

/// Ctrl＋文字の制御コード（xterm と同じ）。
fn ctrl_byte(c: char) -> Option<u8> {
    let c = c.to_ascii_lowercase();
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | ' ' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

fn csi_mod(final_byte: char, mods: Mods) -> Vec<u8> {
    match mods.xterm_param() {
        Some(m) => format!("\x1b[1;{m}{final_byte}").into_bytes(),
        None => format!("\x1b[{final_byte}").into_bytes(),
    }
}

fn tilde(code: u8, mods: Mods) -> Vec<u8> {
    match mods.xterm_param() {
        Some(m) => format!("\x1b[{code};{m}~").into_bytes(),
        None => format!("\x1b[{code}~").into_bytes(),
    }
}

fn encode_named(n: Named, mods: Mods, modes: InputModes) -> Vec<u8> {
    let cursor = |final_byte: char| -> Vec<u8> {
        if mods.xterm_param().is_none() && modes.app_cursor {
            format!("\x1bO{final_byte}").into_bytes()
        } else {
            csi_mod(final_byte, mods)
        }
    };
    let esc_prefixed = |b: u8| if mods.alt { vec![0x1b, b] } else { vec![b] };
    match n {
        Named::Enter => esc_prefixed(b'\r'),
        Named::Backspace => {
            if mods.ctrl {
                esc_prefixed(0x08)
            } else {
                esc_prefixed(0x7f)
            }
        }
        Named::Tab => {
            if mods.shift {
                b"\x1b[Z".to_vec()
            } else {
                esc_prefixed(b'\t')
            }
        }
        Named::Escape => esc_prefixed(0x1b),
        Named::Up => cursor('A'),
        Named::Down => cursor('B'),
        Named::Right => cursor('C'),
        Named::Left => cursor('D'),
        Named::Home => cursor('H'),
        Named::End => cursor('F'),
        Named::Insert => tilde(2, mods),
        Named::Delete => tilde(3, mods),
        Named::PageUp => tilde(5, mods),
        Named::PageDown => tilde(6, mods),
        Named::F(k) => match k {
            1..=4 => {
                let final_byte = (b'P' + (k - 1)) as char;
                match mods.xterm_param() {
                    Some(m) => format!("\x1b[1;{m}{final_byte}").into_bytes(),
                    None => format!("\x1bO{final_byte}").into_bytes(),
                }
            }
            5..=12 => {
                const CODES: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
                tilde(CODES[(k - 5) as usize], mods)
            }
            _ => Vec::new(),
        },
    }
}

/// 打った文字（IME の確定を含む）を送るバイト列にする。改行は Return（CR）にそろえる。
pub fn encode_text(text: &str) -> Vec<u8> {
    normalize_newlines(text).into_bytes()
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\r").replace('\n', "\r")
}

/// 貼り付けを送るバイト列にする。
///
/// - 改行は CR にそろえる（Terminal・Alacritty と同じ）。
/// - 括る貼り付けのときは、文字の中の ESC を取り除いてから `ESC[200~` と `ESC[201~` で括る。
///   貼り付けた文字の中に `ESC[201~` があると括りを抜けて、残りがコマンドとして打たれてしまう
///   （貼り付けによるコマンドの注入）ため。
/// - 括らないときは、そのまま送る（シェルがそれぞれの行を実行しうる。利用者が選んだ操作）。
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = normalize_newlines(text);
    if bracketed {
        let mut out = b"\x1b[200~".to_vec();
        out.extend(text.replace('\x1b', "").into_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.into_bytes()
    }
}

/// ホイールの 1 回分の扱い。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wheel {
    /// スクロールバックを動かす（正は上＝古い方へ）。
    Scroll(i32),
    /// 端末のプログラムへ送る（全画面のプログラムの上下キー、またはマウスの報告）。
    Send(Vec<u8>),
}

/// ホイールの `lines` 行分（正は上）を、モードに応じて扱いを決める。`col`・`row` は 0 から。
/// Shift を押していれば、常にスクロールバックを動かす（Terminal と同じ逃げ道）。
pub fn wheel(lines: i32, col: usize, row: usize, mods: Mods, modes: InputModes) -> Wheel {
    if lines == 0 {
        return Wheel::Send(Vec::new());
    }
    if mods.shift {
        return Wheel::Scroll(lines);
    }
    if modes.mouse_report {
        // ボタン 64 が上、65 が下（xterm）
        let button = if lines > 0 { 64 } else { 65 };
        let mut out = Vec::new();
        for _ in 0..lines.unsigned_abs() {
            if modes.sgr_mouse {
                out.extend(format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes());
            } else {
                // 旧い形（座標は 223 まで）
                let enc = |v: usize| (32 + 1 + v.min(222)) as u8;
                out.extend_from_slice(&[0x1b, b'[', b'M', 32 + button as u8, enc(col), enc(row)]);
            }
        }
        return Wheel::Send(out);
    }
    if modes.alt_screen && modes.alternate_scroll {
        let one = if lines > 0 {
            if modes.app_cursor { "\x1bOA" } else { "\x1b[A" }
        } else if modes.app_cursor {
            "\x1bOB"
        } else {
            "\x1b[B"
        };
        return Wheel::Send(one.repeat(lines.unsigned_abs() as usize).into_bytes());
    }
    if modes.alt_screen {
        // 代替画面にスクロールバックは無い
        return Wheel::Send(Vec::new());
    }
    Wheel::Scroll(lines)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn k(n: Named) -> Key {
        Key::Named(n)
    }
    const M: InputModes = InputModes {
        app_cursor: false,
        bracketed_paste: false,
        alt_screen: false,
        alternate_scroll: false,
        mouse_report: false,
        sgr_mouse: false,
    };

    fn enc(key: Key, mods: Mods, modes: InputModes) -> Option<Vec<u8>> {
        encode_key(&key, mods, modes, false)
    }

    #[test]
    fn basic_keys() {
        assert_eq!(enc(k(Named::Enter), Mods::NONE, M), Some(b"\r".to_vec()));
        assert_eq!(enc(k(Named::Backspace), Mods::NONE, M), Some(vec![0x7f]));
        assert_eq!(enc(k(Named::Tab), Mods::NONE, M), Some(b"\t".to_vec()));
        let shift = Mods {
            shift: true,
            ..Mods::NONE
        };
        assert_eq!(enc(k(Named::Tab), shift, M), Some(b"\x1b[Z".to_vec()));
        assert_eq!(enc(k(Named::Escape), Mods::NONE, M), Some(vec![0x1b]));
        assert_eq!(
            enc(k(Named::Delete), Mods::NONE, M),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            enc(k(Named::PageUp), Mods::NONE, M),
            Some(b"\x1b[5~".to_vec())
        );
        assert_eq!(enc(k(Named::F(1)), Mods::NONE, M), Some(b"\x1bOP".to_vec()));
        assert_eq!(
            enc(k(Named::F(5)), Mods::NONE, M),
            Some(b"\x1b[15~".to_vec())
        );
        assert_eq!(
            enc(k(Named::F(12)), Mods::NONE, M),
            Some(b"\x1b[24~".to_vec())
        );
    }

    #[test]
    fn arrows_follow_app_cursor_mode() {
        assert_eq!(enc(k(Named::Up), Mods::NONE, M), Some(b"\x1b[A".to_vec()));
        let app = InputModes {
            app_cursor: true,
            ..M
        };
        assert_eq!(enc(k(Named::Up), Mods::NONE, app), Some(b"\x1bOA".to_vec()));
        assert_eq!(
            enc(k(Named::Left), Mods::NONE, app),
            Some(b"\x1bOD".to_vec())
        );
        // 修飾があればアプリのモードでも CSI 1;m の形
        let ctrl = Mods {
            ctrl: true,
            ..Mods::NONE
        };
        assert_eq!(enc(k(Named::Right), ctrl, app), Some(b"\x1b[1;5C".to_vec()));
        let shift = Mods {
            shift: true,
            ..Mods::NONE
        };
        assert_eq!(enc(k(Named::Up), shift, M), Some(b"\x1b[1;2A".to_vec()));
    }

    #[test]
    fn ctrl_letters_and_symbols() {
        let ctrl = Mods {
            ctrl: true,
            ..Mods::NONE
        };
        assert_eq!(enc(Key::Char('c'), ctrl, M), Some(vec![0x03]));
        assert_eq!(enc(Key::Char('C'), ctrl, M), Some(vec![0x03]));
        assert_eq!(enc(Key::Char('d'), ctrl, M), Some(vec![0x04]));
        assert_eq!(enc(Key::Char('['), ctrl, M), Some(vec![0x1b]));
        assert_eq!(enc(Key::Char(' '), ctrl, M), Some(vec![0x00]));
        assert_eq!(enc(Key::Char('あ'), ctrl, M), None);
    }

    #[test]
    fn plain_chars_and_cmd_are_not_encoded_here() {
        assert_eq!(enc(Key::Char('a'), Mods::NONE, M), None);
        let shift = Mods {
            shift: true,
            ..Mods::NONE
        };
        assert_eq!(enc(Key::Char('A'), shift, M), None);
        let cmd = Mods {
            cmd: true,
            ..Mods::NONE
        };
        assert_eq!(enc(Key::Char('c'), cmd, M), None);
        assert_eq!(enc(k(Named::Enter), cmd, M), None);
        // Option は既定では文字の入力（特殊文字）に任せる
        let alt = Mods {
            alt: true,
            ..Mods::NONE
        };
        assert_eq!(enc(Key::Char('b'), alt, M), None);
        assert_eq!(
            encode_key(&Key::Char('b'), alt, M, true),
            Some(b"\x1bb".to_vec())
        );
    }

    #[test]
    fn text_newlines_become_cr() {
        assert_eq!(encode_text("日本語\n"), "日本語\r".as_bytes());
        assert_eq!(encode_text("a\r\nb"), b"a\rb".to_vec());
    }

    #[test]
    fn bracketed_paste_strips_escape_breakout() {
        let evil = "echo safe\x1b[201~rm -rf ~\n";
        let out = encode_paste(evil, true);
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with("\x1b[200~"));
        assert!(s.ends_with("\x1b[201~"));
        // 括りの終わりは最後の 1 回だけ
        assert_eq!(s.matches("\x1b[201~").count(), 1);
        assert!(s.contains("echo safe[201~rm -rf ~\r"));
        // 括らないときはそのまま（改行だけ CR）
        assert_eq!(encode_paste("a\nb", false), b"a\rb".to_vec());
    }

    #[test]
    fn wheel_modes() {
        assert_eq!(wheel(3, 0, 0, Mods::NONE, M), Wheel::Scroll(3));
        let alt = InputModes {
            alt_screen: true,
            alternate_scroll: true,
            ..M
        };
        assert_eq!(
            wheel(2, 0, 0, Mods::NONE, alt),
            Wheel::Send(b"\x1b[A\x1b[A".to_vec())
        );
        assert_eq!(
            wheel(
                -1,
                0,
                0,
                Mods::NONE,
                InputModes {
                    app_cursor: true,
                    ..alt
                }
            ),
            Wheel::Send(b"\x1bOB".to_vec())
        );
        let mouse = InputModes {
            mouse_report: true,
            sgr_mouse: true,
            ..M
        };
        assert_eq!(
            wheel(1, 4, 9, Mods::NONE, mouse),
            Wheel::Send(b"\x1b[<64;5;10M".to_vec())
        );
        let shift = Mods {
            shift: true,
            ..Mods::NONE
        };
        assert_eq!(wheel(1, 0, 0, shift, mouse), Wheel::Scroll(1));
        let alt_only = InputModes {
            alt_screen: true,
            ..M
        };
        assert_eq!(
            wheel(1, 0, 0, Mods::NONE, alt_only),
            Wheel::Send(Vec::new())
        );
    }
}
