//! 言語とサーバーの対応、プロジェクトの根のフォルダ、起動するコマンドの決め方。
//!
//! 安全の方針（docs/steps/S4e-notes.md §2）:
//!
//! - コマンドは**ワークスペースの中から探さない**。相対パスのコマンドは拒み、`PATH` の相対の項目
//!   （`.`・空）とプロジェクトの根の中の項目は飛ばす（`node_modules/.bin` 等をワークスペースが差し替えて
//!   任意のコマンドを動かすのを防ぐ）。プロジェクトに置いた設定ファイルからコマンドを読むこともしない
//! - Finder から開いたアプリは `PATH` が `/usr/bin:/bin:/usr/sbin:/sbin` だけなので、利用者の道具の置き場
//!   （`~/.cargo/bin`・`~/.local/bin`・`/opt/homebrew/bin`・`/usr/local/bin`）も探す。子の `PATH` も同じ並び
//!   にする（`#!/usr/bin/env node` のサーバーが node を見つけられるように）

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// 言語サーバーの種類（同じ根のフォルダでは、種類ごとに 1 つ）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServerKind {
    Rust,
    Python,
    /// TypeScript と JavaScript（TSX・JSX を含む）を 1 つのサーバーで扱う。
    TypeScript,
}

impl ServerKind {
    pub const ALL: [ServerKind; 3] = [Self::Rust, Self::Python, Self::TypeScript];

    /// 画面の表記（英語。R-042）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Python => "Python",
            Self::TypeScript => "TypeScript",
        }
    }

    /// `settings.json` の `lsp` の中の名前。
    pub fn key(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Python => "python",
            Self::TypeScript => "typescript",
        }
    }

    fn markers(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &["Cargo.toml"],
            Self::Python => &[
                "pyproject.toml",
                "pyrightconfig.json",
                "setup.py",
                "setup.cfg",
                "requirements.txt",
            ],
            Self::TypeScript => &["tsconfig.json", "jsconfig.json", "package.json"],
        }
    }
}

/// ファイルの拡張子 → サーバーの種類と LSP の `languageId`。対象外は `None`。
pub fn classify(path: &Path) -> Option<(ServerKind, &'static str)> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    Some(match ext.as_str() {
        "rs" => (ServerKind::Rust, "rust"),
        "py" | "pyi" => (ServerKind::Python, "python"),
        "ts" | "mts" | "cts" => (ServerKind::TypeScript, "typescript"),
        "tsx" => (ServerKind::TypeScript, "typescriptreact"),
        "js" | "mjs" | "cjs" => (ServerKind::TypeScript, "javascript"),
        "jsx" => (ServerKind::TypeScript, "javascriptreact"),
        _ => return None,
    })
}

/// 実体のパス（シンボリックリンクを解いたパス）。まだ無いファイル・フォルダは、存在する最も近い祖先を
/// 解いて残りを足す（残りの部分は存在しないのでリンクを含まない）。許可の境界の判定に使う。
pub fn real_path(path: &Path) -> PathBuf {
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(cur) {
            let mut out = real;
            for c in rest.iter().rev() {
                out.push(c);
            }
            return out;
        }
        match (cur.file_name(), cur.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                cur = parent;
            }
            // 解けない（相対パス・`..` を含む等）: 空を返す（どのフォルダの中とも判定されない）
            _ => return PathBuf::new(),
        }
    }
}

/// ファイルの根のフォルダ（サーバーの `rootUri`）。`None` は根を持たない（1 ファイルだけの）扱い。
///
/// - Rust: Git のリポジトリの中で最も上の `Cargo.toml` のフォルダ（ワークスペースの全体を 1 つの
///   サーバーで見る）。無ければ `None`（rust-analyzer は `Cargo.toml` の無いファイルを扱えない）
/// - Python・TypeScript: 最も近い目印（`pyproject.toml`・`tsconfig.json`・`package.json` 等）のフォルダ。
///   無ければ Git のリポジトリの根、それも無ければ `None`
/// - ホームのフォルダそのもの・`/` は根にしない（ホーム全体を読ませない）
pub fn find_root(file: &Path, kind: ServerKind, home: Option<&Path>) -> Option<PathBuf> {
    let start = file.parent()?;
    let mut nearest: Option<PathBuf> = None;
    let mut highest: Option<PathBuf> = None;
    let mut git_root: Option<PathBuf> = None;
    for dir in start.ancestors() {
        if Some(dir) == home || dir.parent().is_none() {
            break;
        }
        if kind.markers().iter().any(|m| dir.join(m).is_file()) {
            if nearest.is_none() {
                nearest = Some(dir.to_path_buf());
            }
            highest = Some(dir.to_path_buf());
        }
        if dir.join(".git").exists() {
            git_root = Some(dir.to_path_buf());
            break;
        }
    }
    match kind {
        ServerKind::Rust => highest,
        _ => nearest.or(git_root),
    }
}

/// 起動するコマンドの候補（1 つ）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    /// 名前（`PATH` 等で探す）、絶対パス、または `~/` で始まるパス。最後の部分に `*` を 1 つ書くと、
    /// 合うもののうち名前が最も大きい（日付なら最も新しい）実行ファイルを選ぶ。
    pub program: String,
    pub args: Vec<String>,
}

impl CommandSpec {
    pub fn new(program: &str, args: &[&str]) -> Self {
        Self {
            program: program.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        }
    }
}

/// 既定のコマンドの候補（順に試す。見つからない・初期化の前に終わったものは次へ）。
///
/// - TypeScript は vtsls だけ（TypeScript を自分で同梱し、ワークスペースの `node_modules/typescript` を
///   既定で使わない）。typescript-language-server はワークスペースの TypeScript を優先して動かすので、
///   既定には入れない（使うなら `settings.json` で明示する）
/// - macOS では、Zed が導入済みのサーバー（`~/Library/Application Support/Zed/languages/`）も最後に試す
///   （このアプリは何も導入しない。読むだけ）
pub fn default_candidates(kind: ServerKind) -> Vec<CommandSpec> {
    let mut v = match kind {
        ServerKind::Rust => vec![CommandSpec::new("rust-analyzer", &[])],
        ServerKind::Python => vec![
            CommandSpec::new("basedpyright-langserver", &["--stdio"]),
            CommandSpec::new("pyright-langserver", &["--stdio"]),
        ],
        ServerKind::TypeScript => vec![CommandSpec::new("vtsls", &["--stdio"])],
    };
    if cfg!(target_os = "macos") {
        const ZED: &str = "~/Library/Application Support/Zed/languages";
        v.push(match kind {
            ServerKind::Rust => {
                CommandSpec::new(&format!("{ZED}/rust-analyzer/rust-analyzer-*"), &[])
            }
            ServerKind::Python => CommandSpec::new(
                &format!("{ZED}/basedpyright/node_modules/.bin/basedpyright-langserver"),
                &["--stdio"],
            ),
            ServerKind::TypeScript => CommandSpec::new(
                &format!("{ZED}/vtsls/node_modules/.bin/vtsls"),
                &["--stdio"],
            ),
        });
    }
    v
}

/// コマンドを探す場所（`PATH` の絶対の項目でプロジェクトの根の外のもの → 利用者の道具の置き場）。
pub fn search_dirs(
    path_var: Option<&OsStr>,
    home: Option<&Path>,
    root: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if p.is_absolute() && !root.is_some_and(|r| p.starts_with(r)) && !out.contains(&p) {
            out.push(p);
        }
    };
    if let Some(pv) = path_var {
        for p in std::env::split_paths(pv) {
            push(p);
        }
    }
    if let Some(h) = home {
        push(h.join(".cargo/bin"));
        push(h.join(".local/bin"));
    }
    push(PathBuf::from("/opt/homebrew/bin"));
    push(PathBuf::from("/usr/local/bin"));
    out
}

/// コマンドを実行ファイルのパスに解く。見つからない理由を英語で返す（画面に出す）。
pub fn resolve(
    spec: &CommandSpec,
    dirs: &[PathBuf],
    home: Option<&Path>,
    root: Option<&Path>,
) -> Result<PathBuf, String> {
    let prog = spec.program.as_str();
    let path = if let Some(rest) = prog.strip_prefix("~/") {
        match home {
            Some(h) => h.join(rest),
            None => return Err("HOME is not set".into()),
        }
    } else if Path::new(prog).is_absolute() {
        PathBuf::from(prog)
    } else if prog.contains('/') || prog.contains('\\') || prog.is_empty() {
        return Err("relative command paths are not allowed".into());
    } else {
        // 名前: 探す場所を順に
        return dirs
            .iter()
            .map(|d| d.join(prog))
            .find(|p| is_executable(p))
            .ok_or_else(|| "not found".into());
    };
    let path = expand_star(&path)?;
    if root.is_some_and(|r| path.starts_with(r)) {
        return Err("commands inside the project folder are not run".into());
    }
    if is_executable(&path) {
        Ok(path)
    } else {
        Err("not found".into())
    }
}

/// 最後の部分の `*` を、合うもののうち名前が最も大きい実行ファイルに置き換える。
fn expand_star(path: &Path) -> Result<PathBuf, String> {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return Ok(path.to_path_buf());
    };
    let Some((pre, post)) = name.split_once('*') else {
        return Ok(path.to_path_buf());
    };
    let dir = path.parent().unwrap_or(Path::new("/"));
    let mut best: Option<String> = None;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.len() >= pre.len() + post.len()
                && n.starts_with(pre)
                && n.ends_with(post)
                && is_executable(&e.path())
                && best.as_ref().is_none_or(|b| n > *b)
            {
                best = Some(n);
            }
        }
    }
    best.map(|b| dir.join(b)).ok_or_else(|| "not found".into())
}

/// 実行できるファイルか（シンボリックリンクは先を見る）。
pub fn is_executable(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else {
        return false;
    };
    if !m.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn touch(p: &Path, exec: bool) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = if exec { 0o755 } else { 0o644 };
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    #[test]
    fn classify_by_extension() {
        assert_eq!(
            classify(Path::new("a/main.rs")),
            Some((ServerKind::Rust, "rust"))
        );
        assert_eq!(
            classify(Path::new("x.PY")),
            Some((ServerKind::Python, "python"))
        );
        assert_eq!(
            classify(Path::new("c.tsx")),
            Some((ServerKind::TypeScript, "typescriptreact"))
        );
        assert_eq!(
            classify(Path::new("c.mjs")),
            Some((ServerKind::TypeScript, "javascript"))
        );
        assert_eq!(
            classify(Path::new("c.jsx")),
            Some((ServerKind::TypeScript, "javascriptreact"))
        );
        assert_eq!(classify(Path::new("m.m")), None);
        assert_eq!(classify(Path::new("README.md")), None);
        assert_eq!(classify(Path::new("Makefile")), None);
    }

    #[test]
    fn roots_follow_markers_and_stop_at_the_repository() {
        let t = TempDir::new("roots");
        let repo = t.0.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        touch(&repo.join("Cargo.toml"), false);
        touch(&repo.join("crates/a/Cargo.toml"), false);
        touch(&repo.join("crates/a/src/lib.rs"), false);
        touch(&repo.join("web/package.json"), false);
        touch(&repo.join("web/src/app.ts"), false);
        touch(&repo.join("tools/x.py"), false);
        // 外側（リポジトリの上）の目印は見ない
        touch(&t.0.join("Cargo.toml"), false);
        let f = |p: &str, k| find_root(&repo.join(p), k, None);
        assert_eq!(
            f("crates/a/src/lib.rs", ServerKind::Rust),
            Some(repo.clone())
        );
        assert_eq!(
            f("web/src/app.ts", ServerKind::TypeScript),
            Some(repo.join("web"))
        );
        // 目印が無ければリポジトリの根
        assert_eq!(f("tools/x.py", ServerKind::Python), Some(repo.clone()));
        // Cargo.toml の無い Rust のファイルは根なし
        let loose = t.0.join("loose");
        touch(&loose.join("a.rs"), false);
        assert_eq!(
            find_root(&loose.join("a.rs"), ServerKind::Rust, Some(&t.0)),
            None
        );
        // ホームのフォルダは根にしない
        touch(&t.0.join("pyproject.toml"), false);
        assert_eq!(
            find_root(&loose.join("b.py"), ServerKind::Python, Some(&t.0)),
            None
        );
    }

    #[test]
    fn resolution_never_uses_the_workspace() {
        let t = TempDir::new("resolve");
        let root = t.0.join("proj");
        let bin = t.0.join("bin");
        touch(&bin.join("rust-analyzer"), true);
        touch(&root.join("node_modules/.bin/vtsls"), true);
        touch(&root.join("evil"), true);
        let path_var = std::env::join_paths([
            root.join("node_modules/.bin"),
            PathBuf::from("."),
            PathBuf::from(""),
            bin.clone(),
        ])
        .unwrap();
        let dirs = search_dirs(Some(&path_var), None, Some(&root));
        assert!(dirs.contains(&bin));
        assert!(
            !dirs
                .iter()
                .any(|d| d.starts_with(&root) || !d.is_absolute()),
            "{dirs:?}"
        );
        let r = |p: &str| resolve(&CommandSpec::new(p, &[]), &dirs, None, Some(&root));
        assert_eq!(r("rust-analyzer"), Ok(bin.join("rust-analyzer")));
        assert_eq!(r("vtsls"), Err("not found".into()));
        assert_eq!(
            r("./evil"),
            Err("relative command paths are not allowed".into())
        );
        assert_eq!(
            r("node_modules/.bin/vtsls"),
            Err("relative command paths are not allowed".into())
        );
        let inside = root.join("evil").to_string_lossy().into_owned();
        assert_eq!(
            r(&inside),
            Err("commands inside the project folder are not run".into())
        );
    }

    #[test]
    fn home_paths_and_star_pick_the_newest_executable() {
        let t = TempDir::new("star");
        let d = t.0.join("Zed/languages/rust-analyzer");
        touch(&d.join("rust-analyzer-2026-11-01"), true);
        touch(&d.join("rust-analyzer-2026-12-07"), true);
        touch(&d.join("rust-analyzer-2026-12-07.metadata"), false);
        let spec = CommandSpec::new("~/Zed/languages/rust-analyzer/rust-analyzer-*", &[]);
        assert_eq!(
            resolve(&spec, &[], Some(&t.0), None),
            Ok(d.join("rust-analyzer-2026-12-07"))
        );
        let none = CommandSpec::new("~/Zed/nothing-*", &[]);
        assert!(resolve(&none, &[], Some(&t.0), None).is_err());
        // 実行できないファイルは選ばない
        touch(&t.0.join("plain"), false);
        assert!(resolve(&CommandSpec::new("~/plain", &[]), &[], Some(&t.0), None).is_err());
    }

    #[test]
    fn defaults_never_include_typescript_language_server() {
        for k in ServerKind::ALL {
            let c = default_candidates(k);
            assert!(!c.is_empty());
            assert!(
                !c.iter()
                    .any(|s| s.program.contains("typescript-language-server"))
            );
            // 既定の候補は名前か ~/ で始まる（相対パスを含まない）
            assert!(
                c.iter()
                    .all(|s| !s.program.contains('/') || s.program.starts_with("~/"))
            );
        }
    }
}
