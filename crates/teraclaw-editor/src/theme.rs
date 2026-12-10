//! エディタの配色（R-028。S4c）: Zed のテーマの JSON（テーマの族）を読み、GPUI Kit の構文の色の形
//! （`HighlightThemeStyle`。Zed の `style` と同じキー名）に渡せる JSON に整える。
//!
//! - 原本は利用者の `matlab-themes/zed/MATLAB.json`（LightMATLAB / DarkMATLAB。S4-plan §6）
//! - Kit の型には依存しない（このクレートは GUI 非依存）。画面が `serde_json::from_value` で Kit の
//!   型に読む
//! - Kit の `SyntaxColors` は `comment_doc` に名前の付け替えが無く、JSON の `comment.doc` を読まない。
//!   ここで `comment_doc` に移す
//! - Kit に無い構文のキー（`function.builtin` 等）は、Kit が「`.` の前の親の名前」で塗る。
//!   [`unsupported_syntax`] で一覧にし、色が変わるものを [`fallback_changes`] で出す

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// テーマの明暗。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    pub fn label(self) -> &'static str {
        match self {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }
}

/// テーマの族の中の 1 つ。
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeDef {
    pub name: String,
    pub appearance: Appearance,
    /// Kit の `HighlightThemeStyle` に読ませる JSON（`style` を整えたもの）。
    pub style: Value,
    /// どのファイルから読んだか。
    pub source: PathBuf,
}

/// テーマの読み込みの失敗。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeError {
    Read {
        path: PathBuf,
        message: String,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
    /// 形が Zed のテーマの族でない（`themes` の配列が無い等）。
    Shape {
        path: PathBuf,
        message: String,
    },
}

impl fmt::Display for ThemeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThemeError::Read { path, message } => {
                write!(
                    f,
                    "Cannot read the theme file {}: {message}",
                    path.display()
                )
            }
            ThemeError::Parse { path, message } => {
                write!(
                    f,
                    "The theme file {} is not valid JSON: {message}",
                    path.display()
                )
            }
            ThemeError::Shape { path, message } => {
                write!(
                    f,
                    "The theme file {} is not a Zed theme: {message}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for ThemeError {}

/// Kit 0.13.0 の `SyntaxColors` が読むキー（serde の名前。41 個）。
pub const KIT_SYNTAX_KEYS: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "comment_doc",
    "constant",
    "constructor",
    "embedded",
    "emphasis",
    "emphasis.strong",
    "enum",
    "function",
    "hint",
    "keyword",
    "label",
    "link_text",
    "link_uri",
    "number",
    "operator",
    "predictive",
    "preproc",
    "primary",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.list_marker",
    "punctuation.special",
    "string",
    "string.escape",
    "string.regex",
    "string.special",
    "string.special.symbol",
    "tag",
    "tag.doctype",
    "text.code.span",
    "text.literal",
    "title",
    "type",
    "variable",
    "variable.special",
    "variant",
];

/// Zed のテーマの族（`{name, author, themes: [{name, appearance, style}]}`）の文字列を読む。
pub fn parse_family(text: &str, source: &Path) -> Result<Vec<ThemeDef>, ThemeError> {
    let root: Value = serde_json::from_str(text).map_err(|e| ThemeError::Parse {
        path: source.to_path_buf(),
        message: e.to_string(),
    })?;
    let shape = |m: &str| ThemeError::Shape {
        path: source.to_path_buf(),
        message: m.to_owned(),
    };
    let themes = root
        .get("themes")
        .and_then(Value::as_array)
        .ok_or_else(|| shape("there is no \"themes\" array"))?;
    let mut out = Vec::new();
    for (i, t) in themes.iter().enumerate() {
        let name = t
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| shape(&format!("theme {i} has no name")))?;
        let appearance = match t.get("appearance").and_then(Value::as_str) {
            Some("dark") => Appearance::Dark,
            Some("light") => Appearance::Light,
            other => {
                return Err(shape(&format!(
                    "theme \"{name}\" has an unknown appearance {other:?}"
                )));
            }
        };
        let style = t
            .get("style")
            .and_then(Value::as_object)
            .ok_or_else(|| shape(&format!("theme \"{name}\" has no style")))?;
        out.push(ThemeDef {
            name: name.to_owned(),
            appearance,
            style: Value::Object(normalize_style(style)),
            source: source.to_path_buf(),
        });
    }
    Ok(out)
}

/// ファイルを読む（バックグラウンドのスレッドで呼ぶ）。
pub fn load_family(path: &Path) -> Result<Vec<ThemeDef>, ThemeError> {
    let text = std::fs::read_to_string(path).map_err(|e| ThemeError::Read {
        path: path.to_path_buf(),
        message: e.to_string(),
    })?;
    parse_family(&text, path)
}

/// Kit に渡す形に整える: `syntax` の `comment.doc` を `comment_doc` に移す（`comment_doc` が既に
/// あればそちらを残す）。ほかのキーはそのまま（Kit は知らないキーを捨てる）。
fn normalize_style(style: &Map<String, Value>) -> Map<String, Value> {
    let mut out = style.clone();
    if let Some(Value::Object(syntax)) = out.get_mut("syntax")
        && let Some(doc) = syntax.remove("comment.doc")
    {
        syntax.entry("comment_doc").or_insert(doc);
    }
    out
}

/// `syntax` の中で Kit が読まないキー（親の色で塗られるか、塗られない）。
pub fn unsupported_syntax(def: &ThemeDef) -> Vec<String> {
    let Some(syntax) = def.style.get("syntax").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut keys: Vec<String> = syntax
        .keys()
        .filter(|k| !KIT_SYNTAX_KEYS.contains(&k.as_str()))
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// Kit の代用（`a.b.c` → `a`。Kit の `SyntaxColors::style` は最初の `.` の前だけを見る。親も無い
/// キーは色が付かず、エディタの文字の色 `editor.foreground` になる）で色が変わるキー:
/// (キー, テーマの色, 実際に塗られる色。分からなければ `None`)。
pub fn fallback_changes(def: &ThemeDef) -> Vec<(String, String, Option<String>)> {
    let Some(syntax) = def.style.get("syntax").and_then(Value::as_object) else {
        return Vec::new();
    };
    let color = |k: &str| {
        syntax
            .get(k)
            .and_then(|v| v.get("color"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let foreground = def
        .style
        .get("editor.foreground")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut out = Vec::new();
    for key in unsupported_syntax(def) {
        let Some(own) = color(&key) else { continue };
        let parent = key
            .split('.')
            .next()
            .filter(|p| *p != key && KIT_SYNTAX_KEYS.contains(p));
        let painted = match parent {
            Some(p) => color(p).or_else(|| foreground.clone()),
            None => foreground.clone(),
        };
        if painted.as_deref() != Some(own.as_str()) {
            out.push((key, own, painted));
        }
    }
    out
}

/// 明暗ごとに使うテーマの名前。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeChoice {
    pub light: String,
    pub dark: String,
}

impl Default for ThemeChoice {
    fn default() -> Self {
        Self {
            light: "LightMATLAB".into(),
            dark: "DarkMATLAB".into(),
        }
    }
}

/// 読み込んだテーマの組（見つからなかった側は `None`。Kit の既定の色のまま）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemePair {
    pub light: Option<ThemeDef>,
    pub dark: Option<ThemeDef>,
    /// 画面に出す知らせ（見つからない・読めない）。
    pub warnings: Vec<String>,
}

/// `files` を順に読み、`choice` の名前のテーマを明暗ごとに選ぶ（先に見つかったもの）。名前が
/// 合っても明暗が違うものは使わない。
pub fn resolve_pair(files: &[PathBuf], choice: &ThemeChoice) -> ThemePair {
    let mut pair = ThemePair::default();
    let mut all: Vec<ThemeDef> = Vec::new();
    for f in files {
        match load_family(f) {
            Ok(mut defs) => all.append(&mut defs),
            Err(e) => pair.warnings.push(e.to_string()),
        }
    }
    let pick = |name: &str, want: Appearance| {
        all.iter()
            .find(|d| d.name == name && d.appearance == want)
            .cloned()
    };
    pair.light = pick(&choice.light, Appearance::Light);
    pair.dark = pick(&choice.dark, Appearance::Dark);
    for (name, side, found) in [
        (&choice.light, "light", pair.light.is_some()),
        (&choice.dark, "dark", pair.dark.is_some()),
    ] {
        if !found {
            pair.warnings.push(format!(
                "Theme \"{name}\" ({side}) was not found; using the default colors."
            ));
        }
    }
    pair
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    /// 利用者の MATLAB.json（非公開）から必要なところだけを抜き出した小さな写し。色は原本どおり。
    pub(crate) const MINI: &str = r##"{
      "$schema": "https://zed.dev/schema/themes/v0.2.0.json",
      "name": "MATLAB",
      "author": "test",
      "themes": [
        {
          "name": "LightMATLAB",
          "appearance": "light",
          "style": {
            "editor.background": "#ffffffff",
            "editor.foreground": "#000000ff",
            "editor.subheader.background": "#f5f5f5ff",
            "syntax": {
              "comment": {"color": "#228b22ff", "font_style": null, "font_weight": null},
              "comment.doc": {"color": "#228b22ff", "font_style": null, "font_weight": null},
              "function": {"color": "#0000ffff", "font_style": null, "font_weight": null},
              "function.builtin": {"color": "#0000ffff", "font_style": null, "font_weight": null},
              "keyword": {"color": "#0e00ffff", "font_style": null, "font_weight": 700}
            }
          }
        },
        {
          "name": "DarkMATLAB",
          "appearance": "dark",
          "style": {
            "editor.background": "#1e1e1eff",
            "editor.foreground": "#d4d4d4ff",
            "syntax": {
              "comment": {"color": "#786b76ff", "font_style": "italic", "font_weight": null},
              "comment.doc": {"color": "#786b76ff", "font_style": null, "font_weight": null},
              "function": {"color": "#a5ad77ff", "font_style": null, "font_weight": null},
              "function.builtin": {"color": "#be8d64ff", "font_style": null, "font_weight": null},
              "type": {"color": "#a5ad77ff", "font_style": null, "font_weight": null},
              "type.builtin": {"color": "#8370beff", "font_style": null, "font_weight": null},
              "module": {"color": "#c0817cff", "font_style": null, "font_weight": null},
              "string": {"color": "#d69d85ff", "font_style": null, "font_weight": null}
            }
          }
        }
      ]
    }"##;

    fn mini() -> Vec<ThemeDef> {
        parse_family(MINI, Path::new("/mini.json")).unwrap()
    }

    #[test]
    fn reads_both_themes_and_moves_comment_doc() {
        let defs = mini();
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[0].name, "LightMATLAB");
        assert_eq!(defs[0].appearance, Appearance::Light);
        assert_eq!(defs[1].appearance, Appearance::Dark);
        let syntax = defs[1].style["syntax"].as_object().unwrap();
        assert!(!syntax.contains_key("comment.doc"));
        assert_eq!(syntax["comment_doc"]["color"], "#786b76ff");
        // editor.* は残す（Kit が読むものだけ使われる）
        assert_eq!(defs[0].style["editor.background"], "#ffffffff");
    }

    #[test]
    fn lists_unsupported_keys_and_color_changes() {
        let defs = mini();
        assert_eq!(unsupported_syntax(&defs[0]), vec!["function.builtin"]);
        // Light: function.builtin は親（function）と同じ色なので差なし
        assert!(fallback_changes(&defs[0]).is_empty());
        let dark = fallback_changes(&defs[1]);
        assert_eq!(
            dark,
            vec![
                (
                    "function.builtin".to_owned(),
                    "#be8d64ff".to_owned(),
                    Some("#a5ad77ff".to_owned())
                ),
                (
                    "module".to_owned(),
                    "#c0817cff".to_owned(),
                    Some("#d4d4d4ff".to_owned())
                ),
                (
                    "type.builtin".to_owned(),
                    "#8370beff".to_owned(),
                    Some("#a5ad77ff".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn bad_files_are_errors_not_panics() {
        let p = Path::new("/x.json");
        assert!(matches!(
            parse_family("{", p),
            Err(ThemeError::Parse { .. })
        ));
        assert!(matches!(
            parse_family("{}", p),
            Err(ThemeError::Shape { .. })
        ));
        let no_appearance = r#"{"themes":[{"name":"A","style":{}}]}"#;
        assert!(matches!(
            parse_family(no_appearance, p),
            Err(ThemeError::Shape { .. })
        ));
        let no_style = r#"{"themes":[{"name":"A","appearance":"dark"}]}"#;
        assert!(matches!(
            parse_family(no_style, p),
            Err(ThemeError::Shape { .. })
        ));
    }

    #[test]
    fn resolve_pair_picks_by_name_and_appearance() {
        let tmp = TempDir::new("theme");
        let f = tmp.0.join("MATLAB.json");
        std::fs::write(&f, MINI).unwrap();
        let missing = tmp.0.join("missing.json");
        let pair = resolve_pair(&[missing, f.clone()], &ThemeChoice::default());
        assert_eq!(pair.light.as_ref().unwrap().name, "LightMATLAB");
        assert_eq!(pair.dark.as_ref().unwrap().name, "DarkMATLAB");
        assert_eq!(pair.dark.as_ref().unwrap().source, f);
        // 読めないファイルは知らせに出し、ほかのファイルで続ける
        assert_eq!(pair.warnings.len(), 1);
        assert!(pair.warnings[0].contains("missing.json"));
        // 明暗が合わない名前は使わない
        let swapped = ThemeChoice {
            light: "DarkMATLAB".into(),
            dark: "LightMATLAB".into(),
        };
        let pair = resolve_pair(&[f], &swapped);
        assert!(pair.light.is_none() && pair.dark.is_none());
        assert_eq!(pair.warnings.len(), 2);
    }

    /// 利用者の原本があれば、全部のテーマが読めて、Kit に無いキーが計画書（§6）の 10 個と同じこと
    /// （読むだけ。無い環境では何もしない）。
    #[test]
    fn users_matlab_json_if_present() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let p = PathBuf::from(home).join("Github/matlab-themes/zed/MATLAB.json");
        if !p.exists() {
            return;
        }
        let defs = load_family(&p).unwrap();
        assert_eq!(defs.len(), 2);
        for d in &defs {
            assert_eq!(
                unsupported_syntax(d),
                vec![
                    "function.builtin",
                    "function.call",
                    "function.method",
                    "function.method.call",
                    "function.special",
                    "module",
                    "namespace",
                    "type.builtin",
                    "variable.parameter"
                ],
                "{}",
                d.name
            );
        }
        // LightMATLAB は親（親が無ければ文字の色）と同じ色なので差なし。DarkMATLAB は 5 つが変わる
        let light = defs.iter().find(|d| d.name == "LightMATLAB").unwrap();
        assert!(fallback_changes(light).is_empty());
        let dark = defs.iter().find(|d| d.name == "DarkMATLAB").unwrap();
        let keys: Vec<String> = fallback_changes(dark).into_iter().map(|c| c.0).collect();
        assert_eq!(
            keys,
            [
                "function.builtin",
                "module",
                "namespace",
                "type.builtin",
                "variable.parameter"
            ]
        );
    }
}
