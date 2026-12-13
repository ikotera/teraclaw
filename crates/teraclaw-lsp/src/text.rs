//! 文字の位置の変換。
//!
//! - LSP の `Position.character` の単位はサーバーと決める（`positionEncoding`。LSP 3.17）。既定は
//!   UTF-16 の符号単位。クライアントは `general.positionEncodings` で UTF-8 を先に申し出て、サーバーが
//!   選んだものに従う（選ばなければ UTF-16）
//! - GPUI Kit のエディタの `Position.character` は**文字（Unicode のスカラー値）の数**
//!   （`RopeExt::position_to_offset`）。このクレートの外に出す位置はすべてこの「文字の桁」にそろえる
//! - 行の区切りは `\n`（エディタは改行を LF にそろえて持つ。docs/steps/S4a-notes.md）。行の末尾の `\r`
//!   は行の中身として数える
//! - 範囲の外・文字の途中（UTF-16 のサロゲートの間、UTF-8 の途中）を指す位置は、手前の文字の境目に丸める

use lsp_types::Position;

/// サーバーと決めた位置の単位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
    Utf32,
}

impl Encoding {
    /// `InitializeResult.capabilities.positionEncoding` の値から（無い・知らない値は UTF-16）。
    pub fn from_lsp(v: Option<&str>) -> Self {
        match v {
            Some("utf-8") => Self::Utf8,
            Some("utf-32") => Self::Utf32,
            _ => Self::Utf16,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16 => "utf-16",
            Self::Utf32 => "utf-32",
        }
    }

    fn units(self, c: char) -> u32 {
        match self {
            Self::Utf8 => c.len_utf8() as u32,
            Self::Utf16 => c.len_utf16() as u32,
            Self::Utf32 => 1,
        }
    }
}

/// 行の中の「文字の桁」→ サーバーの単位。行の長さを超えたら行末。
pub fn chars_to_units(line: &str, char_col: u32, enc: Encoding) -> u32 {
    line.chars()
        .take(char_col as usize)
        .map(|c| enc.units(c))
        .sum()
}

/// 行の中のサーバーの単位 → 「文字の桁」。文字の途中を指したら、その文字の手前。
pub fn units_to_chars(line: &str, units: u32, enc: Encoding) -> u32 {
    let mut used = 0u32;
    let mut chars = 0u32;
    for c in line.chars() {
        let u = enc.units(c);
        if used + u > units {
            break;
        }
        used += u;
        chars += 1;
    }
    chars
}

/// 文書の本文と行の始まりの表（サーバーへ送った版の写し）。
#[derive(Clone, Debug)]
pub struct DocText {
    text: std::sync::Arc<str>,
    /// 各行の始まりのバイト位置。
    line_starts: Vec<usize>,
}

impl DocText {
    pub fn new(text: std::sync::Arc<str>) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self { text, line_starts }
    }

    pub fn text(&self) -> &std::sync::Arc<str> {
        &self.text
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// 行の中身（`\n` を除く）。範囲の外は空。
    pub fn line(&self, line: u32) -> &str {
        let i = line as usize;
        let Some(&start) = self.line_starts.get(i) else {
            return "";
        };
        let end = self
            .line_starts
            .get(i + 1)
            .map_or(self.text.len(), |&e| e - 1);
        &self.text[start..end]
    }

    /// 「文字の桁」の位置 → サーバーの単位の位置。
    pub fn to_units(&self, pos: Position, enc: Encoding) -> Position {
        let line = self.clamp_line(pos.line);
        Position::new(line, chars_to_units(self.line(line), pos.character, enc))
    }

    /// サーバーの単位の位置 → 「文字の桁」の位置（範囲の外は最後の行の末尾に丸める）。
    pub fn to_chars(&self, pos: Position, enc: Encoding) -> Position {
        if pos.line as usize >= self.line_count() {
            let last = (self.line_count() - 1) as u32;
            return Position::new(last, self.line(last).chars().count() as u32);
        }
        Position::new(
            pos.line,
            units_to_chars(self.line(pos.line), pos.character, enc),
        )
    }

    fn clamp_line(&self, line: u32) -> u32 {
        line.min((self.line_count() - 1) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn units_for_ascii_japanese_and_emoji() {
        let line = "a日😀b";
        // 文字の桁: a=0 日=1 😀=2 b=3
        assert_eq!(chars_to_units(line, 3, Encoding::Utf16), 1 + 1 + 2);
        assert_eq!(chars_to_units(line, 3, Encoding::Utf8), 1 + 3 + 4);
        assert_eq!(chars_to_units(line, 3, Encoding::Utf32), 3);
        assert_eq!(units_to_chars(line, 4, Encoding::Utf16), 3);
        assert_eq!(units_to_chars(line, 8, Encoding::Utf8), 3);
        // 行末を超える
        assert_eq!(chars_to_units(line, 99, Encoding::Utf16), 5);
        assert_eq!(units_to_chars(line, 99, Encoding::Utf16), 4);
    }

    #[test]
    fn positions_inside_a_character_round_down() {
        let line = "😀x";
        // UTF-16 の 1 はサロゲートの間 → 絵文字の手前
        assert_eq!(units_to_chars(line, 1, Encoding::Utf16), 0);
        // UTF-8 の 2 は絵文字の途中
        assert_eq!(units_to_chars(line, 2, Encoding::Utf8), 0);
        assert_eq!(units_to_chars(line, 4, Encoding::Utf8), 1);
    }

    #[test]
    fn doc_text_lines_and_conversion() {
        let d = DocText::new(Arc::from("fn main() {\n    let 名前 = \"😀x\";\n}\n"));
        assert_eq!(d.line_count(), 4);
        assert_eq!(d.line(1), "    let 名前 = \"😀x\";");
        assert_eq!(d.line(3), "");
        assert_eq!(d.line(9), "");
        // x の位置: 文字の桁 15（"    let 名前 = \"" の 14 文字＋😀）
        let x = d.line(1).chars().position(|c| c == 'x').unwrap_or(0) as u32;
        let p16 = d.to_units(Position::new(1, x), Encoding::Utf16);
        assert_eq!(p16, Position::new(1, x + 1)); // 😀 が 2 単位
        let p8 = d.to_units(Position::new(1, x), Encoding::Utf8);
        assert_eq!(p8, Position::new(1, x + 2 * 2 + 3)); // 名前 で +4、😀 で +3
        assert_eq!(d.to_chars(p16, Encoding::Utf16), Position::new(1, x));
        assert_eq!(d.to_chars(p8, Encoding::Utf8), Position::new(1, x));
        // 範囲の外の行は最後の行の末尾へ
        assert_eq!(
            d.to_chars(Position::new(50, 3), Encoding::Utf16),
            Position::new(3, 0)
        );
        assert_eq!(
            d.to_units(Position::new(50, 3), Encoding::Utf16),
            Position::new(3, 0)
        );
    }

    #[test]
    fn crlf_keeps_carriage_return_in_the_line() {
        let d = DocText::new(Arc::from("a\r\nb"));
        assert_eq!(d.line(0), "a\r");
        assert_eq!(d.line(1), "b");
    }

    #[test]
    fn encoding_from_server_value() {
        assert_eq!(Encoding::from_lsp(Some("utf-8")), Encoding::Utf8);
        assert_eq!(Encoding::from_lsp(Some("utf-16")), Encoding::Utf16);
        assert_eq!(Encoding::from_lsp(None), Encoding::Utf16);
        assert_eq!(Encoding::from_lsp(Some("latin1")), Encoding::Utf16);
    }
}
