//! 拡張子・ファイル名 → 構文の色分けの言語（GPUI Kit の言語の名前）と、画面の表記。
//!
//! GPUI Kit は機能（`tree-sitter-<言語>`）を有効にした言語だけを色分けする。ここでは名前を
//! 決めるだけで、有効にした言語の一覧はアプリの Cargo.toml にある（docs/steps/S4a-notes.md）。
//! MATLAB は Kit に無いので、アプリが `tree-sitter-matlab` の文法と [`MATLAB_HIGHLIGHTS`] を
//! Kit の言語の登録簿に足す（S4e）。

use std::path::Path;

/// 言語。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    /// GPUI Kit の言語の名前（`EditorState::language` に渡す）。色分けしないものは `"text"`。
    pub id: &'static str,
    /// ステータスバーの表記。
    pub label: &'static str,
}

pub const PLAIN: Language = Language {
    id: "text",
    label: "Plain Text",
};

const BY_EXT: &[(&str, &str, &str)] = &[
    ("rs", "rust", "Rust"),
    ("py", "python", "Python"),
    ("pyi", "python", "Python"),
    ("js", "javascript", "JavaScript"),
    ("mjs", "javascript", "JavaScript"),
    ("cjs", "javascript", "JavaScript"),
    ("jsx", "javascript", "JavaScript"),
    ("ts", "typescript", "TypeScript"),
    ("mts", "typescript", "TypeScript"),
    ("cts", "typescript", "TypeScript"),
    ("tsx", "tsx", "TSX"),
    ("json", "json", "JSON"),
    ("jsonc", "json", "JSON"),
    ("toml", "toml", "TOML"),
    ("yaml", "yaml", "YAML"),
    ("yml", "yaml", "YAML"),
    ("md", "markdown", "Markdown"),
    ("markdown", "markdown", "Markdown"),
    ("sh", "bash", "Shell Script"),
    ("bash", "bash", "Shell Script"),
    ("zsh", "bash", "Shell Script"),
    ("html", "html", "HTML"),
    ("htm", "html", "HTML"),
    ("css", "css", "CSS"),
    ("scss", "css", "CSS"),
    ("sql", "sql", "SQL"),
    ("diff", "diff", "Diff"),
    ("patch", "diff", "Diff"),
    ("mk", "make", "Makefile"),
    ("c", "c", "C"),
    ("h", "c", "C"),
    ("cpp", "cpp", "C++"),
    ("go", "go", "Go"),
    ("swift", "swift", "Swift"),
    ("m", "matlab", "MATLAB"),
    ("txt", "text", "Plain Text"),
];

const BY_NAME: &[(&str, &str, &str)] = &[
    ("Makefile", "make", "Makefile"),
    ("makefile", "make", "Makefile"),
    ("GNUmakefile", "make", "Makefile"),
    ("Cargo.lock", "toml", "TOML"),
    (".bashrc", "bash", "Shell Script"),
    (".zshrc", "bash", "Shell Script"),
    (".profile", "bash", "Shell Script"),
];

/// MATLAB の色分けの規則（tree-sitter の問い合わせ。文法は tree-sitter-matlab 1.3.4。S4e）。
pub const MATLAB_HIGHLIGHTS: &str = include_str!("matlab_highlights.scm");

/// パスから言語を決める（分からなければ [`PLAIN`]）。
pub fn language_for(path: &Path) -> Language {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    if let Some((_, id, label)) = BY_NAME.iter().find(|(n, _, _)| *n == name) {
        return Language { id, label };
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    BY_EXT
        .iter()
        .find(|(e, _, _)| *e == ext)
        .map(|(_, id, label)| Language { id, label })
        .unwrap_or(PLAIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_by_extension_and_name() {
        assert_eq!(language_for(Path::new("src/main.rs")).id, "rust");
        assert_eq!(language_for(Path::new("a/B.PY")).label, "Python");
        assert_eq!(language_for(Path::new("Makefile")).id, "make");
        assert_eq!(language_for(Path::new("x.tsx")).id, "tsx");
        assert_eq!(language_for(Path::new("メモ.md")).id, "markdown");
        assert_eq!(language_for(Path::new("noext")), PLAIN);
        assert_eq!(language_for(Path::new("a.unknown")), PLAIN);
        assert_eq!(language_for(Path::new("solver.m")).id, "matlab");
        assert_eq!(language_for(Path::new("solver.m")).label, "MATLAB");
    }
}
