//! 端末の色（ANSI の 16 色・前景・背景・カーソル・選択）と、端末の色の指定（名前・256 色・24 bit）
//! から実際の色への変換。
//!
//! 色の原本は Zed のテーマの `style` の `terminal.ansi.*`（LightMATLAB / DarkMATLAB。S4c で読んで
//! いる JSON と同じもの）。teraclaw の他のクレートに依存しないよう、ここでは `serde_json::Value`
//! だけを受け取る。

use alacritty_terminal::vte::ansi::{Color, NamedColor};
use serde_json::Value;

/// 8 bit の RGB。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// `#rrggbb` / `#rrggbbaa` / `#rgb` を読む（不透明度は捨てる）。
    pub fn parse_hex(s: &str) -> Option<Self> {
        let h = s.trim().strip_prefix('#')?;
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        match h.len() {
            6 | 8 => Some(Self::new(byte(0)?, byte(2)?, byte(4)?)),
            3 => {
                let n = |i: usize| {
                    let v = u8::from_str_radix(h.get(i..i + 1)?, 16).ok()?;
                    Some(v * 17)
                };
                Some(Self::new(n(0)?, n(1)?, n(2)?))
            }
            _ => None,
        }
    }

    /// 2 色を混ぜる（`t` = 0 で self、1 で other）。DIM の文字に使う。
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Rgb::new(m(self.r, other.r), m(self.g, other.g), m(self.b, other.b))
    }

    fn from_vte(c: alacritty_terminal::vte::ansi::Rgb) -> Self {
        Self::new(c.r, c.g, c.b)
    }

    pub fn to_vte(self) -> alacritty_terminal::vte::ansi::Rgb {
        alacritty_terminal::vte::ansi::Rgb {
            r: self.r,
            g: self.g,
            b: self.b,
        }
    }
}

/// 端末の配色。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    /// 0〜7 が通常、8〜15 が明るい色（black, red, green, yellow, blue, magenta, cyan, white）。
    pub ansi: [Rgb; 16],
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
}

/// Zed のテーマの `terminal.ansi.*` の名前（16 色の順）。
const ZED_ANSI_KEYS: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

impl Palette {
    /// 明るい外観の既定（macOS の Terminal の「Basic」に近い色。テーマが無いときに使う）。
    pub fn default_light() -> Self {
        Self {
            ansi: [
                Rgb::new(0x00, 0x00, 0x00),
                Rgb::new(0x99, 0x00, 0x00),
                Rgb::new(0x00, 0xa6, 0x00),
                Rgb::new(0x99, 0x99, 0x00),
                Rgb::new(0x00, 0x00, 0xb2),
                Rgb::new(0xb2, 0x00, 0xb2),
                Rgb::new(0x00, 0xa6, 0xb2),
                Rgb::new(0xbf, 0xbf, 0xbf),
                Rgb::new(0x66, 0x66, 0x66),
                Rgb::new(0xe5, 0x00, 0x00),
                Rgb::new(0x00, 0xd9, 0x00),
                Rgb::new(0xe5, 0xe5, 0x00),
                Rgb::new(0x00, 0x00, 0xff),
                Rgb::new(0xe5, 0x00, 0xe5),
                Rgb::new(0x00, 0xe5, 0xe5),
                Rgb::new(0xe5, 0xe5, 0xe5),
            ],
            foreground: Rgb::new(0x1f, 0x1f, 0x1f),
            background: Rgb::new(0xff, 0xff, 0xff),
            cursor: Rgb::new(0x3a, 0x3a, 0x3a),
            selection: Rgb::new(0xb4, 0xd5, 0xfe),
        }
    }

    /// 暗い外観の既定。
    pub fn default_dark() -> Self {
        let mut p = Self::default_light();
        p.ansi[0] = Rgb::new(0x2e, 0x2e, 0x2e);
        p.ansi[4] = Rgb::new(0x3b, 0x8e, 0xea);
        p.ansi[12] = Rgb::new(0x6c, 0xb6, 0xff);
        p.foreground = Rgb::new(0xd9, 0xd9, 0xd9);
        p.background = Rgb::new(0x1e, 0x1e, 0x1e);
        p.cursor = Rgb::new(0xd9, 0xd9, 0xd9);
        p.selection = Rgb::new(0x3f, 0x63, 0x8b);
        p
    }

    /// Zed のテーマの `style`（`terminal.ansi.red` 等）から読む。無いキーは `base` の色のまま。
    /// 戻り値の 2 つ目は見つからなかった・読めなかったキー（画面には出さず、記録用）。
    pub fn from_zed_style(style: &Value, base: &Palette) -> (Palette, Vec<String>) {
        let mut p = base.clone();
        let mut missing = Vec::new();
        let mut read = |key: String, slot: &mut Rgb| match style.get(&key).and_then(Value::as_str) {
            Some(s) => match Rgb::parse_hex(s) {
                Some(c) => *slot = c,
                None => missing.push(key),
            },
            None => missing.push(key),
        };
        for (i, name) in ZED_ANSI_KEYS.iter().enumerate() {
            read(format!("terminal.ansi.{name}"), &mut p.ansi[i]);
        }
        read("terminal.foreground".into(), &mut p.foreground);
        read("terminal.background".into(), &mut p.background);
        // カーソル・選択は端末専用のキーが無いことが多いので、エディタの色を順に探す
        let cursor = ["terminal.ansi.cursor", "editor.foreground"]
            .iter()
            .find_map(|k| {
                style
                    .get(*k)
                    .and_then(Value::as_str)
                    .and_then(Rgb::parse_hex)
            });
        if let Some(c) = cursor {
            p.cursor = c;
        }
        let selection = [
            "terminal.selection.background",
            "editor.document_highlight.read_background",
            "element.selected",
        ]
        .iter()
        .find_map(|k| {
            style
                .get(*k)
                .and_then(Value::as_str)
                .and_then(Rgb::parse_hex)
        });
        if let Some(c) = selection {
            p.selection = c;
        }
        (p, missing)
    }

    /// 256 色の番号の色（0〜15 は配色、16〜231 は 6×6×6 の立方体、232〜255 は灰色の段階）。
    pub fn indexed(&self, i: u8) -> Rgb {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let i = i - 16;
                let step = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                Rgb::new(step(i / 36), step((i / 6) % 6), step(i % 6))
            }
            _ => {
                let v = 8 + (i - 232) * 10;
                Rgb::new(v, v, v)
            }
        }
    }

    /// 名前の色。
    pub fn named(&self, c: NamedColor) -> Rgb {
        let n = c as usize;
        match c {
            NamedColor::Foreground | NamedColor::BrightForeground => self.foreground,
            NamedColor::Background => self.background,
            NamedColor::Cursor => self.cursor,
            NamedColor::DimForeground => self.foreground.mix(self.background, 0.35),
            NamedColor::DimBlack
            | NamedColor::DimRed
            | NamedColor::DimGreen
            | NamedColor::DimYellow
            | NamedColor::DimBlue
            | NamedColor::DimMagenta
            | NamedColor::DimCyan
            | NamedColor::DimWhite => {
                let base = n - NamedColor::DimBlack as usize;
                self.ansi[base.min(7)].mix(self.background, 0.35)
            }
            _ if n < 16 => self.ansi[n],
            _ => self.foreground,
        }
    }

    /// 端末の色の指定を色に直す。`overrides` は端末のプログラムが OSC 4/10/11 で変えた色
    /// （`Term::colors()`。番号は `NamedColor` と同じ）。
    pub fn resolve(&self, c: Color, overrides: &dyn Fn(usize) -> Option<Rgb>) -> Rgb {
        match c {
            Color::Spec(rgb) => Rgb::from_vte(rgb),
            Color::Indexed(i) => overrides(i as usize).unwrap_or_else(|| self.indexed(i)),
            Color::Named(n) => overrides(n as usize).unwrap_or_else(|| self.named(n)),
        }
    }

    /// OSC 4/10/11/12 の問い合わせに返す色（番号は `NamedColor` と同じ）。
    pub fn by_index(&self, i: usize) -> Rgb {
        match i {
            0..=255 => self.indexed(i as u8),
            256 => self.foreground,
            257 => self.background,
            258 => self.cursor,
            _ => self.foreground,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_forms() {
        assert_eq!(Rgb::parse_hex("#ff8000"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(Rgb::parse_hex("#ff800080"), Some(Rgb::new(255, 128, 0)));
        assert_eq!(Rgb::parse_hex("#f80"), Some(Rgb::new(255, 136, 0)));
        assert_eq!(Rgb::parse_hex("ff8000"), None);
        assert_eq!(Rgb::parse_hex("#zz0000"), None);
        assert_eq!(Rgb::parse_hex("#ff80"), None);
    }

    #[test]
    fn indexed_cube_and_gray() {
        let p = Palette::default_light();
        assert_eq!(p.indexed(1), p.ansi[1]);
        assert_eq!(p.indexed(16), Rgb::new(0, 0, 0));
        assert_eq!(p.indexed(196), Rgb::new(255, 0, 0));
        assert_eq!(p.indexed(231), Rgb::new(255, 255, 255));
        assert_eq!(p.indexed(232), Rgb::new(8, 8, 8));
        assert_eq!(p.indexed(255), Rgb::new(238, 238, 238));
    }

    #[test]
    fn resolve_prefers_overrides_and_spec() {
        let p = Palette::default_dark();
        let none = |_: usize| None;
        assert_eq!(p.resolve(Color::Named(NamedColor::Red), &none), p.ansi[1]);
        assert_eq!(
            p.resolve(Color::Named(NamedColor::BrightBlue), &none),
            p.ansi[12]
        );
        assert_eq!(
            p.resolve(Color::Named(NamedColor::Foreground), &none),
            p.foreground
        );
        let spec = alacritty_terminal::vte::ansi::Rgb { r: 1, g: 2, b: 3 };
        assert_eq!(p.resolve(Color::Spec(spec), &none), Rgb::new(1, 2, 3));
        let ov = |i: usize| (i == 1).then_some(Rgb::new(9, 9, 9));
        assert_eq!(p.resolve(Color::Indexed(1), &ov), Rgb::new(9, 9, 9));
        // DIM は背景に寄せる
        let dim = p.resolve(Color::Named(NamedColor::DimRed), &none);
        assert_ne!(dim, p.ansi[1]);
    }

    #[test]
    fn zed_style_reads_terminal_keys() {
        let style = serde_json::json!({
            "terminal.ansi.red": "#c00000ff",
            "terminal.ansi.bright_white": "#fafafa",
            "terminal.foreground": "#101010",
            "terminal.background": "#fffff0",
            "terminal.ansi.green": "not a color",
        });
        let base = Palette::default_light();
        let (p, missing) = Palette::from_zed_style(&style, &base);
        assert_eq!(p.ansi[1], Rgb::new(0xc0, 0, 0));
        assert_eq!(p.ansi[15], Rgb::new(0xfa, 0xfa, 0xfa));
        assert_eq!(p.foreground, Rgb::new(0x10, 0x10, 0x10));
        assert_eq!(p.background, Rgb::new(0xff, 0xff, 0xf0));
        // 読めない値・無いキーは元の色のまま、記録に残る
        assert_eq!(p.ansi[2], base.ansi[2]);
        assert!(missing.contains(&"terminal.ansi.green".to_owned()));
        assert!(missing.contains(&"terminal.ansi.black".to_owned()));
        assert!(!missing.contains(&"terminal.ansi.red".to_owned()));
    }
}
