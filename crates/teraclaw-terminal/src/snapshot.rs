//! 端末の状態（alacritty_terminal の `Term`）から、描画用の行の写しを作る。
//!
//! 画面の側は写しだけを見て描く（端末の状態の鍵を描画の間じゅう握らない）。1 行は「同じ見た目の
//! 文字の連続」（[`Run`]）の列で、全角の文字（2 桁）の連続は別の `Run` にする（画面は桁の幅を
//! 固定して描くので、全角と半角を同じ `Run` に混ぜない）。既定の背景の空白だけの連続は省く。

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode, point_to_viewport};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

use crate::keys::InputModes;
use crate::palette::{Palette, Rgb};

/// 文字の見た目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// 範囲選択の中。
    pub selected: bool,
}

/// 同じ見た目の文字の連続。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// 始まりの桁（0 から）。
    pub col: usize,
    /// 占める桁の数（全角は 1 文字 2 桁）。
    pub cells: usize,
    pub text: String,
    /// 全角の文字の連続か。
    pub wide: bool,
    pub style: Style,
}

/// 1 行。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub runs: Vec<Run>,
}

impl Row {
    /// 桁の位置を保った文字列（省いた空白も埋める。試験と確認用）。
    pub fn text(&self) -> String {
        let mut out = String::new();
        let mut col = 0;
        for r in &self.runs {
            while col < r.col {
                out.push(' ');
                col += 1;
            }
            out.push_str(&r.text);
            col += r.cells;
        }
        out.trim_end().to_owned()
    }
}

/// カーソルの形。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Block,
    Underline,
    Beam,
    Hollow,
}

/// 見えているカーソル。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub line: usize,
    pub col: usize,
    pub wide: bool,
    pub kind: CursorKind,
}

/// 描画用の写し。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub cols: usize,
    pub lines: usize,
    pub rows: Vec<Row>,
    pub cursor: Option<Cursor>,
    /// スクロールバックを何行さかのぼって見ているか（0 は最新）。
    pub display_offset: usize,
    /// スクロールバックの行数。
    pub history: usize,
    pub modes: InputModes,
    pub background: Rgb,
}

impl Snapshot {
    /// 画面の全文（行を改行でつなぐ。試験と確認用）。
    pub fn text(&self) -> String {
        self.rows
            .iter()
            .map(Row::text)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// 端末のモードから入力に関わるものを取り出す。
pub fn input_modes(mode: TermMode) -> InputModes {
    InputModes {
        app_cursor: mode.contains(TermMode::APP_CURSOR),
        bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        alt_screen: mode.contains(TermMode::ALT_SCREEN),
        alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
        mouse_report: mode.intersects(TermMode::MOUSE_MODE),
        sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
    }
}

/// 太字を明るい色で描く（macOS の Terminal の既定と同じ）。
fn brighten(c: Color) -> Color {
    match c {
        Color::Named(n) if (n as usize) < 8 => Color::Named(n.to_bright()),
        Color::Indexed(i) if i < 8 => Color::Indexed(i + 8),
        other => other,
    }
}

/// 写しを作る。`focused` が偽なら、カーソルを中抜きの四角で描く（Terminal と同じ）。
pub fn snapshot<T: EventListener>(term: &Term<T>, palette: &Palette, focused: bool) -> Snapshot {
    let content = term.renderable_content();
    let cols = term.columns();
    let lines = term.screen_lines();
    let display_offset = content.display_offset;
    let colors = content.colors;
    let overrides = |i: usize| {
        if i < alacritty_terminal::term::color::COUNT {
            colors[i].map(|c| Rgb::new(c.r, c.g, c.b))
        } else {
            None
        }
    };
    let default_bg = overrides(NamedColor::Background as usize).unwrap_or(palette.background);
    let selection = content.selection;
    let cursor_shape = content.cursor.shape;
    let cursor_point = content.cursor.point;

    let mut rows: Vec<Row> = vec![Row::default(); lines];
    let mut cursor_wide = false;
    for indexed in content.display_iter {
        let Some(vp) = point_to_viewport(display_offset, indexed.point) else {
            continue;
        };
        if vp.line >= lines {
            continue;
        }
        let cell = indexed.cell;
        let flags = cell.flags;
        if flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        if indexed.point == cursor_point {
            cursor_wide = flags.contains(Flags::WIDE_CHAR);
        }
        let wide = flags.contains(Flags::WIDE_CHAR);
        let mut fg_c = cell.fg;
        if flags.contains(Flags::BOLD) {
            fg_c = brighten(fg_c);
        }
        let mut fg = palette.resolve(fg_c, &overrides);
        let mut bg = match cell.bg {
            Color::Named(NamedColor::Background) => default_bg,
            other => palette.resolve(other, &overrides),
        };
        if flags.contains(Flags::DIM) {
            fg = fg.mix(bg, 0.35);
        }
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        let selected =
            selection.is_some_and(|s| s.contains_cell(&indexed, cursor_point, cursor_shape));
        if selected {
            bg = palette.selection;
        }
        let style = Style {
            fg,
            bg,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            underline: flags.intersects(Flags::ALL_UNDERLINES),
            strike: flags.contains(Flags::STRIKEOUT),
            selected,
        };
        let mut text = String::new();
        if flags.contains(Flags::HIDDEN) || flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
            text.push(' ');
        } else {
            text.push(if cell.c == '\t' { ' ' } else { cell.c });
            if let Some(zw) = cell.zerowidth() {
                text.extend(zw.iter());
            }
        }
        let width = if wide { 2 } else { 1 };
        let col = vp.column.0;
        let blank =
            text == " " && bg == default_bg && !style.underline && !style.strike && !selected;
        let row = &mut rows[vp.line];
        let joins = row.runs.last().is_some_and(|last| {
            last.style == style && last.wide == wide && last.col + last.cells == col
        });
        // 既定の背景の空白は、直前の連続に続くときだけ足す（単語ごとに分かれないように）
        if blank && !joins {
            continue;
        }
        match row.runs.last_mut() {
            Some(last)
                if last.style == style && last.wide == wide && last.col + last.cells == col =>
            {
                last.text.push_str(&text);
                last.cells += width;
            }
            _ => row.runs.push(Run {
                col,
                cells: width,
                text,
                wide,
                style,
            }),
        }
    }

    // 連続の末尾の空白を落とす（描かなくてよい）
    for row in &mut rows {
        for run in &mut row.runs {
            if !run.wide
                && !run.style.selected
                && !run.style.underline
                && !run.style.strike
                && run.style.bg == default_bg
            {
                let trimmed = run.text.trim_end_matches(' ').len();
                let dropped = run.text.len() - trimmed;
                run.text.truncate(trimmed);
                run.cells -= dropped;
            }
        }
        row.runs.retain(|r| r.cells > 0);
    }

    let cursor = (|| {
        let kind = match cursor_shape {
            CursorShape::Hidden => return None,
            _ if !focused => CursorKind::Hollow,
            CursorShape::Block => CursorKind::Block,
            CursorShape::Underline => CursorKind::Underline,
            CursorShape::Beam => CursorKind::Beam,
            CursorShape::HollowBlock => CursorKind::Hollow,
        };
        let vp = point_to_viewport(display_offset, cursor_point)?;
        (vp.line < lines).then_some(Cursor {
            line: vp.line,
            col: vp.column.0,
            wide: cursor_wide,
            kind,
        })
    })();

    Snapshot {
        cols,
        lines,
        rows,
        cursor,
        display_offset,
        history: term.history_size(),
        modes: input_modes(*term.mode()),
        background: default_bg,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn term_with(bytes: &[u8], cols: usize, lines: usize) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(cols, lines), VoidListener);
        let mut parser: Processor<StdSyncHandler> = Processor::new();
        parser.advance(&mut term, bytes);
        term
    }

    #[test]
    fn plain_text_and_cursor() {
        let t = term_with(b"hello\r\nworld", 20, 4);
        let s = snapshot(&t, &Palette::default_light(), true);
        assert_eq!(s.rows[0].text(), "hello");
        assert_eq!(s.rows[1].text(), "world");
        assert_eq!(
            s.cursor,
            Some(Cursor {
                line: 1,
                col: 5,
                wide: false,
                kind: CursorKind::Block
            })
        );
        let unfocused = snapshot(&t, &Palette::default_light(), false);
        assert_eq!(unfocused.cursor.unwrap().kind, CursorKind::Hollow);
    }

    #[test]
    fn colors_and_attributes_split_runs() {
        let p = Palette::default_light();
        let t = term_with(
            b"a\x1b[31mR\x1b[1;4mB\x1b[0m\x1b[38;5;196mX\x1b[48;2;1;2;3mY",
            20,
            2,
        );
        let s = snapshot(&t, &p, true);
        let runs = &s.rows[0].runs;
        assert_eq!(runs.len(), 5, "{runs:?}");
        assert_eq!(runs[0].style.fg, p.foreground);
        assert_eq!(runs[1].text, "R");
        assert_eq!(runs[1].style.fg, p.ansi[1]);
        // 太字は明るい色、下線
        assert_eq!(runs[2].style.fg, p.ansi[9]);
        assert!(runs[2].style.bold && runs[2].style.underline);
        assert_eq!(runs[3].style.fg, Rgb::new(255, 0, 0));
        assert_eq!(runs[4].style.bg, Rgb::new(1, 2, 3));
    }

    #[test]
    fn inverse_swaps_colors() {
        let p = Palette::default_dark();
        let t = term_with(b"\x1b[7mI", 10, 1);
        let s = snapshot(&t, &p, true);
        let r = &s.rows[0].runs[0];
        assert_eq!(r.style.fg, p.background);
        assert_eq!(r.style.bg, p.foreground);
    }

    #[test]
    fn wide_chars_are_separate_runs_with_two_cells() {
        let t = term_with("a日本b".as_bytes(), 20, 1);
        let s = snapshot(&t, &Palette::default_light(), true);
        let runs = &s.rows[0].runs;
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert_eq!((runs[0].col, runs[0].cells, runs[0].wide), (0, 1, false));
        assert_eq!(runs[1].text, "日本");
        assert_eq!((runs[1].col, runs[1].cells, runs[1].wide), (1, 4, true));
        assert_eq!((runs[2].col, runs[2].text.as_str()), (5, "b"));
        assert_eq!(s.rows[0].text(), "a日本b");
    }

    #[test]
    fn hidden_cursor_mode() {
        let t = term_with(b"x\x1b[?25l", 10, 1);
        let s = snapshot(&t, &Palette::default_light(), true);
        assert_eq!(s.cursor, None);
    }

    #[test]
    fn modes_are_reported() {
        let t = term_with(
            b"\x1b[?1h\x1b[?2004h\x1b[?1049h\x1b[?1000h\x1b[?1006h",
            10,
            2,
        );
        let m = snapshot(&t, &Palette::default_light(), true).modes;
        assert!(m.app_cursor && m.bracketed_paste && m.alt_screen && m.mouse_report && m.sgr_mouse);
    }
}
