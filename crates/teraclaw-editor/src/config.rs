//! エディタの設定ファイル（S4c。R-028・R-029・R-031）。設定フォルダの `settings.json` の `editor` の節。
//!
//! ```json
//! {
//!   "editor": {
//!     "theme_file": "~/Github/matlab-themes/zed/MATLAB.json",
//!     "theme": { "light": "LightMATLAB", "dark": "DarkMATLAB" },
//!     "font_family": "Menlo",
//!     "font_size": 13,
//!     "line_height": 1.5,
//!     "autosave": "on_focus_change"
//!   }
//! }
//! ```
//!
//! - どの項目も省略できる。読めない値は既定に戻し、理由を [`EditorConfig::warnings`] に入れる
//!   （起動を止めない）。ファイルが無ければすべて既定
//! - `theme_file` は 1 つか配列。`~` は HOME、相対パスは設定フォルダから。省略すると設定フォルダの
//!   `themes/` の `*.json` を全部見る
//! - `autosave` は Zed の設定と同じ書き方: `"off"`・`"on_focus_change"`（既定。Q20）・
//!   `"on_window_change"`・`{"after_delay": {"milliseconds": 1000}}`
//! - 画面での設定（S6）はまだ無い。変えたら再起動で反映する（読み直しは S6）

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::autosave::AutosaveMode;
use crate::theme::ThemeChoice;

/// 設定ファイルの名前（設定フォルダの直下）。
pub const SETTINGS_FILE: &str = "settings.json";

pub const MIN_FONT_SIZE: f32 = 6.0;
pub const MAX_FONT_SIZE: f32 = 72.0;
pub const MIN_LINE_HEIGHT: f32 = 1.0;
pub const MAX_LINE_HEIGHT: f32 = 3.0;
const MIN_DELAY_MS: u64 = 100;
const MAX_DELAY_MS: u64 = 600_000;

/// エディタの設定（読み込んだ結果）。既定はすべて Kit の既定・自動保存は「フォーカスが外れたら」。
#[derive(Clone, Debug, PartialEq, Default)]
pub struct EditorConfig {
    /// テーマのファイル（明示されたもの。空なら [`EditorConfig::theme_files`] が `themes/` を探す）。
    pub theme_files: Vec<PathBuf>,
    pub theme: ThemeChoice,
    /// `None` は Kit の既定（Menlo 等の等幅）。
    pub font_family: Option<String>,
    /// `None` は Kit の既定（13 px）。
    pub font_size: Option<f32>,
    /// 字の大きさに対する倍率。`None` は Kit の既定（1.5）。
    pub line_height: Option<f32>,
    pub autosave: AutosaveMode,
    /// 読んだファイル（無ければ `None`）。
    pub source: Option<PathBuf>,
    pub warnings: Vec<String>,
}

/// `~` と設定フォルダからの相対パスを解く。
pub fn expand_path(s: &str, config_dir: &Path, home: Option<&Path>) -> PathBuf {
    if s == "~" {
        if let Some(h) = home {
            return h.to_path_buf();
        }
    } else if let Some(rest) = s.strip_prefix("~/")
        && let Some(h) = home
    {
        return h.join(rest);
    }
    let p = PathBuf::from(s);
    if p.is_absolute() {
        p
    } else {
        config_dir.join(p)
    }
}

impl EditorConfig {
    /// 設定フォルダの `settings.json` を読む（バックグラウンドか、窓を開く前に呼ぶ。小さな JSON）。
    pub fn load(config_dir: &Path) -> Self {
        let path = config_dir.join(SETTINGS_FILE);
        let home = std::env::var_os("HOME").map(PathBuf::from);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let mut c = Self::parse(&text, config_dir, home.as_deref());
                c.source = Some(path);
                c
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => Self {
                warnings: vec![format!("Cannot read {}: {e}", path.display())],
                ..Self::default()
            },
        }
    }

    /// 文字列から読む（試験しやすいよう、HOME を引数で受ける）。
    pub fn parse(text: &str, config_dir: &Path, home: Option<&Path>) -> Self {
        let mut c = Self::default();
        let root: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                c.warnings.push(format!(
                    "settings.json is not valid JSON ({e}); using defaults."
                ));
                return c;
            }
        };
        let Some(ed) = root.get("editor") else {
            return c;
        };
        let Some(ed) = ed.as_object() else {
            c.warnings
                .push("\"editor\" in settings.json must be an object; using defaults.".into());
            return c;
        };
        let mut warnings: Vec<String> = Vec::new();
        let mut warn = |m: String| warnings.push(m);
        // テーマのファイル
        match ed.get("theme_file") {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) => c.theme_files.push(expand_path(s, config_dir, home)),
            Some(Value::Array(a)) => {
                for v in a {
                    match v.as_str() {
                        Some(s) => c.theme_files.push(expand_path(s, config_dir, home)),
                        None => warn("editor.theme_file entries must be strings.".into()),
                    }
                }
            }
            Some(_) => warn("editor.theme_file must be a path or a list of paths.".into()),
        }
        // テーマの名前（明暗ごと）
        match ed.get("theme") {
            None | Some(Value::Null) => {}
            Some(Value::Object(o)) => {
                for (key, slot) in [("light", &mut c.theme.light), ("dark", &mut c.theme.dark)] {
                    match o.get(key) {
                        None => {}
                        Some(Value::String(s)) if !s.trim().is_empty() => *slot = s.trim().into(),
                        Some(_) => warn(format!("editor.theme.{key} must be a theme name.")),
                    }
                }
            }
            Some(_) => warn(
                "editor.theme must be {\"light\": \"…\", \"dark\": \"…\"}; using LightMATLAB / DarkMATLAB."
                    .into(),
            ),
        }
        // 字体
        match ed.get("font_family") {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if !s.trim().is_empty() => {
                c.font_family = Some(s.trim().to_owned())
            }
            Some(_) => warn("editor.font_family must be a font name.".into()),
        }
        c.font_size = number(
            ed.get("font_size"),
            "editor.font_size",
            MIN_FONT_SIZE,
            MAX_FONT_SIZE,
            &mut warn,
        );
        c.line_height = number(
            ed.get("line_height"),
            "editor.line_height",
            MIN_LINE_HEIGHT,
            MAX_LINE_HEIGHT,
            &mut warn,
        );
        // 自動保存
        match ed.get("autosave") {
            None | Some(Value::Null) => {}
            Some(v) => match parse_autosave(v) {
                Some(m) => c.autosave = m,
                None => warn(
                    "editor.autosave must be \"off\", \"on_focus_change\", \"on_window_change\" or {\"after_delay\": {\"milliseconds\": N}}; using on_focus_change."
                        .into(),
                ),
            },
        }
        c.warnings = warnings;
        c
    }

    /// 読むテーマのファイル: 明示されたもの、無ければ設定フォルダの `themes/*.json`（名前順）。
    pub fn theme_files(&self, config_dir: &Path) -> Vec<PathBuf> {
        if !self.theme_files.is_empty() {
            return self.theme_files.clone();
        }
        let dir = config_dir.join("themes");
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "json") && p.is_file())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
    }
}

fn number(
    v: Option<&Value>,
    key: &str,
    min: f32,
    max: f32,
    warn: &mut impl FnMut(String),
) -> Option<f32> {
    match v {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_f64() {
            Some(n) if n.is_finite() => {
                let n = n as f32;
                if n < min || n > max {
                    warn(format!(
                        "{key} {n} is out of range; using {}.",
                        n.clamp(min, max)
                    ));
                }
                Some(n.clamp(min, max))
            }
            _ => {
                warn(format!("{key} must be a number; using the default."));
                None
            }
        },
    }
}

fn parse_autosave(v: &Value) -> Option<AutosaveMode> {
    match v {
        Value::String(s) => match s.as_str() {
            "off" => Some(AutosaveMode::Off),
            "on_focus_change" => Some(AutosaveMode::OnFocusChange),
            "on_window_change" => Some(AutosaveMode::OnWindowChange),
            _ => None,
        },
        Value::Object(o) => {
            let ms = o
                .get("after_delay")?
                .get("milliseconds")?
                .as_u64()?
                .clamp(MIN_DELAY_MS, MAX_DELAY_MS);
            Some(AutosaveMode::AfterDelay(Duration::from_millis(ms)))
        }
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    const HOME: &str = "/Users/u";

    fn parse(text: &str) -> EditorConfig {
        EditorConfig::parse(text, Path::new("/cfg"), Some(Path::new(HOME)))
    }

    #[test]
    fn missing_file_and_empty_object_are_defaults() {
        let tmp = TempDir::new("config-missing");
        let c = EditorConfig::load(&tmp.0);
        assert_eq!(c, EditorConfig::default());
        assert_eq!(c.autosave, AutosaveMode::OnFocusChange);
        assert_eq!(parse("{}"), EditorConfig::default());
    }

    #[test]
    fn reads_every_field() {
        let c = parse(
            r#"{"editor": {
                "theme_file": "~/Github/matlab-themes/zed/MATLAB.json",
                "theme": {"light": "LightMATLAB", "dark": "Other Dark"},
                "font_family": " Monaco ",
                "font_size": 15,
                "line_height": 1.8,
                "autosave": {"after_delay": {"milliseconds": 1500}}
            }, "unknown": 1}"#,
        );
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        assert_eq!(
            c.theme_files,
            vec![PathBuf::from(
                "/Users/u/Github/matlab-themes/zed/MATLAB.json"
            )]
        );
        assert_eq!(c.theme.dark, "Other Dark");
        assert_eq!(c.font_family.as_deref(), Some("Monaco"));
        assert_eq!(c.font_size, Some(15.0));
        assert_eq!(c.line_height, Some(1.8));
        assert_eq!(
            c.autosave,
            AutosaveMode::AfterDelay(Duration::from_millis(1500))
        );
        assert_eq!(
            parse(r#"{"editor":{"autosave":"off"}}"#).autosave,
            AutosaveMode::Off
        );
        assert_eq!(
            parse(r#"{"editor":{"autosave":"on_window_change"}}"#).autosave,
            AutosaveMode::OnWindowChange
        );
    }

    #[test]
    fn bad_values_warn_and_fall_back() {
        let c = parse(
            r#"{"editor": {"font_size": 200, "line_height": "tall", "autosave": "sometimes",
                "theme": "Dark", "theme_file": 3, "font_family": ""}}"#,
        );
        assert_eq!(c.font_size, Some(MAX_FONT_SIZE));
        assert_eq!(c.line_height, None);
        assert_eq!(c.autosave, AutosaveMode::OnFocusChange);
        assert_eq!(c.theme, ThemeChoice::default());
        assert!(c.theme_files.is_empty());
        assert_eq!(c.font_family, None);
        assert_eq!(c.warnings.len(), 6, "{:?}", c.warnings);
        let broken = parse("{ not json");
        assert_eq!(broken.warnings.len(), 1);
        assert_eq!(broken.autosave, AutosaveMode::OnFocusChange);
        // 遅延の上下限
        assert_eq!(
            parse(r#"{"editor":{"autosave":{"after_delay":{"milliseconds":1}}}}"#).autosave,
            AutosaveMode::AfterDelay(Duration::from_millis(MIN_DELAY_MS))
        );
    }

    #[test]
    fn paths_expand_home_and_config_dir() {
        let cfg = Path::new("/cfg");
        let home = Some(Path::new(HOME));
        assert_eq!(
            expand_path("~/a.json", cfg, home),
            PathBuf::from("/Users/u/a.json")
        );
        assert_eq!(
            expand_path("themes/a.json", cfg, home),
            PathBuf::from("/cfg/themes/a.json")
        );
        assert_eq!(
            expand_path("/abs.json", cfg, home),
            PathBuf::from("/abs.json")
        );
        assert_eq!(
            expand_path("~/a.json", cfg, None),
            PathBuf::from("/cfg/~/a.json")
        );
        let c = parse(r#"{"editor":{"theme_file":["a.json","~/b.json"]}}"#);
        assert_eq!(
            c.theme_files,
            vec![
                PathBuf::from("/cfg/a.json"),
                PathBuf::from("/Users/u/b.json")
            ]
        );
    }

    #[test]
    fn theme_files_default_to_the_themes_folder() {
        let tmp = TempDir::new("config-themes");
        let dir = tmp.0.join("themes");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.json"), "{}").unwrap();
        std::fs::write(dir.join("a.json"), "{}").unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        let c = EditorConfig::default();
        assert_eq!(
            c.theme_files(&tmp.0),
            vec![dir.join("a.json"), dir.join("b.json")]
        );
        std::fs::write(
            tmp.0.join(SETTINGS_FILE),
            r#"{"editor":{"theme_file":"custom.json","font_size":14}}"#,
        )
        .unwrap();
        let c = EditorConfig::load(&tmp.0);
        assert_eq!(c.source, Some(tmp.0.join(SETTINGS_FILE)));
        assert_eq!(c.theme_files(&tmp.0), vec![tmp.0.join("custom.json")]);
        assert_eq!(c.font_size, Some(14.0));
    }
}
