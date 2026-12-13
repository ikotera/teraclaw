//! エディタの配色と字体（S4c。R-028・R-031。S4f で共有クレートへ移した）。
//!
//! - 配色: 設定ファイルで指定した Zed のテーマ（既定は LightMATLAB / DarkMATLAB）を、GPUI Kit の
//!   `Theme` の `light_theme`・`dark_theme`（`ThemeConfig`）の `highlight` に入れる。Kit の
//!   `Theme::change` は、外観が変わるたびにそのモードの `ThemeConfig` を当て直し、`highlight` があれば
//!   構文の色を差し替える（gpui-component 0.13.0 の `theme/mod.rs` の `edit` と `schema.rs` の
//!   `apply_config` で確認）。ホスト（teraclaw のアプリ等）が外観の変化で `Theme::sync_system_appearance` を呼べば、
//!   ライト・ダークの切り替えにそのまま追従する
//! - 窓のほかの部分（パネル・タブの色）は Kit の既定のまま（窓全体のテーマは S6）
//! - テーマが見つからない側にも Kit の既定の構文の色を明示して入れる（入れないと、反対の外観で当てた
//!   色が残る。`apply_config` は `highlight` が `None` のとき構文の色を替えないため）
//! - 字体・行間は [`EditorStyle`] として D のエディタが `Editor` に当てる

use std::rc::Rc;

use gpui_kit::component::highlighter::{HighlightTheme, HighlightThemeStyle};
use gpui_kit::component::theme::{Theme, ThemeConfig, ThemeRegistry};
use gpui_kit::*;

use teraclaw_editor::{ThemeDef, ThemePair};

/// エディタの字体・字の大きさ・行間（設定ファイルの `editor`。`None` は Kit の既定）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditorStyle {
    pub font_family: Option<SharedString>,
    pub font_size: Option<f32>,
    pub line_height: Option<f32>,
}

impl EditorStyle {
    pub fn from_config(c: &teraclaw_editor::EditorConfig) -> Self {
        Self {
            font_family: c.font_family.clone().map(SharedString::from),
            font_size: c.font_size,
            line_height: c.line_height,
        }
    }
}

/// Zed のテーマ（[`ThemeDef`]）を Kit の構文の色に読む。
pub fn kit_style(def: &ThemeDef) -> Result<HighlightThemeStyle, String> {
    serde_json::from_value(def.style.clone())
        .map_err(|e| format!("Theme \"{}\" cannot be used: {e}", def.name))
}

/// 明暗の `ThemeConfig` に構文の色を入れたもの（Kit の既定の `ThemeConfig` を元にする）。
pub fn configs(
    pair: &ThemePair,
    base_light: &ThemeConfig,
    base_dark: &ThemeConfig,
) -> (ThemeConfig, ThemeConfig, Vec<String>) {
    let mut warnings = Vec::new();
    let mut one = |def: Option<&ThemeDef>, base: &ThemeConfig, fallback: HighlightThemeStyle| {
        let mut cfg = base.clone();
        let style = match def.map(kit_style) {
            Some(Ok(s)) => {
                if let Some(d) = def {
                    cfg.name = d.name.clone().into();
                }
                s
            }
            Some(Err(e)) => {
                warnings.push(e);
                fallback
            }
            None => fallback,
        };
        cfg.highlight = Some(style);
        cfg
    };
    let light = one(
        pair.light.as_ref(),
        base_light,
        HighlightTheme::default_light().style.clone(),
    );
    let dark = one(
        pair.dark.as_ref(),
        base_dark,
        HighlightTheme::default_dark().style.clone(),
    );
    (light, dark, warnings)
}

/// Kit の `Theme` に入れる（`gpui_kit::init` の後、`Theme::change`・`sync_system_appearance` の前に
/// 呼ぶ）。知らせを返す。
pub fn install(pair: &ThemePair, cx: &mut App) -> Vec<String> {
    let reg = ThemeRegistry::global(cx);
    let (light, dark, warnings) = configs(
        pair,
        reg.default_light_theme().as_ref(),
        reg.default_dark_theme().as_ref(),
    );
    Theme::update(cx, |t| {
        t.light_theme = Rc::new(light);
        t.dark_theme = Rc::new(dark);
    });
    warnings
}

/// 記録用: 今の構文の色のテーマの名前と、エディタの背景・文字・コメントの色。
pub fn describe(cx: &App) -> String {
    use gpui_kit::component::ActiveTheme as _;
    let t = cx.theme();
    let h = &t.highlight_theme;
    let hex = |c: Option<Hsla>| {
        c.map_or_else(
            || "none".to_owned(),
            |c| {
                let r: Rgba = c.into();
                let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                format!("#{:02x}{:02x}{:02x}{:02x}", b(r.r), b(r.g), b(r.b), b(r.a))
            },
        )
    };
    let comment = h.style.syntax.style("comment").and_then(|s| s.color);
    let keyword = h.style.syntax.style("keyword").and_then(|s| s.color);
    format!(
        "mode={} highlight={} editor_bg={} editor_fg={} comment={} keyword={}",
        if t.is_dark() { "dark" } else { "light" },
        h.name,
        hex(h.style.editor_background),
        hex(h.style.editor_foreground),
        hex(comment),
        hex(keyword),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    // `use super::*` は gpui の test 属性まで取り込むので個別に（S4b の気づき）
    use super::{configs, kit_style};
    use gpui_kit::FontWeight;
    use gpui_kit::component::highlighter::HighlightTheme;
    use gpui_kit::component::theme::{Theme, ThemeConfig, ThemeMode};
    use std::path::Path;
    use std::rc::Rc;
    use teraclaw_editor::ThemePair;

    const MINI: &str = r##"{"themes":[
      {"name":"LightMATLAB","appearance":"light","style":{
        "editor.background":"#ffffffff","editor.foreground":"#000000ff",
        "syntax":{"comment":{"color":"#228b22ff","font_style":null,"font_weight":null},
                  "comment.doc":{"color":"#228b22ff","font_style":null,"font_weight":null},
                  "keyword":{"color":"#0e00ffff","font_style":null,"font_weight":700},
                  "function.builtin":{"color":"#0000ffff","font_style":null,"font_weight":null}}}},
      {"name":"DarkMATLAB","appearance":"dark","style":{
        "editor.background":"#1e1e1eff","editor.foreground":"#d5d5d5ff",
        "syntax":{"comment":{"color":"#786b76ff","font_style":"italic","font_weight":null},
                  "keyword":{"color":"#c586c0ff","font_style":null,"font_weight":null}}}}]}"##;

    fn pair() -> ThemePair {
        let defs = teraclaw_editor::theme::parse_family(MINI, Path::new("/mini.json")).unwrap();
        ThemePair {
            light: defs.iter().find(|d| d.name == "LightMATLAB").cloned(),
            dark: defs.iter().find(|d| d.name == "DarkMATLAB").cloned(),
            warnings: Vec::new(),
        }
    }

    fn base(mode: ThemeMode) -> ThemeConfig {
        let mut c = ThemeConfig::default();
        c.mode = mode;
        c
    }

    #[test]
    fn zed_style_reads_into_kit_including_comment_doc_and_weights() {
        let p = pair();
        let s = kit_style(p.light.as_ref().unwrap()).unwrap();
        assert!(s.editor_background.is_some());
        let doc = s.syntax.style("comment.doc").unwrap();
        assert_eq!(doc.color, s.syntax.style("comment").unwrap().color);
        assert_eq!(
            s.syntax.style("keyword").unwrap().font_weight,
            Some(FontWeight::BOLD)
        );
        // Kit に無いキーは親（function）に代わる。function が無ければ色なし
        assert!(s.syntax.style("function.builtin").is_none());
    }

    /// `Theme::change` が外観の切り替えで行うこと（そのモードの `ThemeConfig` を `apply_config`）を
    /// なぞり、構文の色が LightMATLAB ⇄ DarkMATLAB で入れ替わることを確かめる。
    #[test]
    fn appearance_switch_swaps_the_highlight_theme() {
        let (light, dark, warnings) =
            configs(&pair(), &base(ThemeMode::Light), &base(ThemeMode::Dark));
        assert!(warnings.is_empty());
        let mut theme = Theme::default();
        let (light, dark) = (Rc::new(light), Rc::new(dark));
        theme.light_theme = light.clone();
        theme.dark_theme = dark.clone();
        theme.apply_config(&dark);
        assert_eq!(theme.highlight_theme.name, "DarkMATLAB");
        assert!(theme.is_dark());
        let dark_bg = theme.highlight_theme.style.editor_background;
        theme.apply_config(&light);
        assert_eq!(theme.highlight_theme.name, "LightMATLAB");
        assert!(!theme.is_dark());
        assert_ne!(theme.highlight_theme.style.editor_background, dark_bg);
        theme.apply_config(&dark);
        assert_eq!(theme.highlight_theme.name, "DarkMATLAB");
    }

    /// 片方のテーマが無いときも、その外観では Kit の既定の構文の色に戻る（反対側の色が残らない）。
    #[test]
    fn missing_side_falls_back_to_kit_default() {
        let mut p = pair();
        p.light = None;
        let (light, dark, _) = configs(&p, &base(ThemeMode::Light), &base(ThemeMode::Dark));
        let mut theme = Theme::default();
        theme.apply_config(&Rc::new(dark));
        assert_eq!(theme.highlight_theme.name, "DarkMATLAB");
        theme.apply_config(&Rc::new(light));
        assert_eq!(
            theme.highlight_theme.style,
            HighlightTheme::default_light().style
        );
    }
}
