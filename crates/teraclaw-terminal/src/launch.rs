//! 端末を開くときの決めごと: どのシェルを、どのフォルダで、どの環境変数で起動するか。
//! どれも純粋な関数にして単体テストする（実際の PTY の起動は [`crate::session`]）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 起動するプログラム。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl ShellSpec {
    /// 任意のプログラム（試験・設定用）。
    pub fn new(program: impl Into<PathBuf>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
        }
    }

    /// 空白で区切った指定（`/bin/sh -i` 等）を読む。先頭が絶対パスでなければ `None`。
    pub fn parse(spec: &str) -> Option<Self> {
        let mut parts = spec.split_whitespace();
        let program = PathBuf::from(parts.next()?);
        if !program.is_absolute() {
            return None;
        }
        Some(Self {
            program,
            args: parts.map(str::to_owned).collect(),
        })
    }
}

/// 利用者のログインシェルを決める。`env_shell` は環境変数 `SHELL` の値。
///
/// - `SHELL` が絶対パスで、実行できるファイルがあればそれを `-l`（ログインシェル）で起動する。
///   Finder から開いたアプリは `PATH` が短いので、ログインシェルにして `/etc/zprofile` 等で整える
///   （macOS の Terminal と同じ考え方。Terminal は `login` を経由するが、ここでは子のプロセスを
///   シェルそのものにして、前面のプロセスの判定を単純にする）。
/// - 無ければ `fallbacks` を順に試す（macOS の既定は `/bin/zsh`）。
pub fn login_shell(env_shell: Option<&str>, fallbacks: &[&str]) -> ShellSpec {
    let usable = |p: &Path| p.is_absolute() && p.is_file();
    let program = env_shell
        .map(PathBuf::from)
        .filter(|p| usable(p))
        .or_else(|| fallbacks.iter().map(PathBuf::from).find(|p| usable(p)))
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    ShellSpec {
        program,
        args: vec!["-l".into()],
    }
}

/// 既定の候補（OS ごと）。
pub const DEFAULT_SHELLS: &[&str] = if cfg!(target_os = "macos") {
    &["/bin/zsh", "/bin/bash", "/bin/sh"]
} else {
    &["/bin/bash", "/bin/sh"]
};

/// 起動フォルダを決める（Q20・S4-plan §10 の 8）: F で選んでいるフォルダ → 選んでいる会話の
/// プロジェクトのフォルダ → ホーム。フォルダとして存在しない候補は飛ばす。
pub fn start_dir(files_root: Option<&Path>, project_dir: Option<&Path>, home: &Path) -> PathBuf {
    [files_root, project_dir]
        .into_iter()
        .flatten()
        .find(|p| p.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.to_path_buf())
}

/// 子のプロセスへ渡す環境変数の上書き（親の環境は引き継がれる。alacritty_terminal は環境変数を
/// 足すことしかできないので、渡したくない変数は空にする）。
///
/// - `TERM=xterm-256color`、`COLORTERM=truecolor`、`TERM_PROGRAM=teraclaw`（＋版）
/// - `TERACLAW_` で始まる変数は空にする（gateway のトークン `TERACLAW_ZEROCLAW_TOKEN` 等を、端末で
///   動くプログラムへ漏らさない）
/// - 文字の形式の指定（`LANG`・`LC_ALL`・`LC_CTYPE`）が 1 つも無ければ `LANG=en_US.UTF-8`
///   （Finder から開いたアプリには無いことがあり、シェルの行編集で日本語が崩れるため）
pub fn child_env<'a>(
    parent: impl IntoIterator<Item = (&'a str, &'a str)>,
    version: &str,
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut has_locale = false;
    for (k, v) in parent {
        if k.starts_with("TERACLAW_") {
            out.insert(k.to_owned(), String::new());
        }
        if matches!(k, "LANG" | "LC_ALL" | "LC_CTYPE") && !v.is_empty() {
            has_locale = true;
        }
    }
    out.insert("TERM".into(), "xterm-256color".into());
    out.insert("COLORTERM".into(), "truecolor".into());
    out.insert("TERM_PROGRAM".into(), "teraclaw".into());
    out.insert("TERM_PROGRAM_VERSION".into(), version.to_owned());
    if !has_locale {
        out.insert("LANG".into(), "en_US.UTF-8".into());
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn shell_from_env_or_fallback() {
        // 実在する /bin/sh を SHELL に（利用者のシェルの設定は読まない。パスを見るだけ）
        let s = login_shell(Some("/bin/sh"), &[]);
        assert_eq!(s.program, PathBuf::from("/bin/sh"));
        assert_eq!(s.args, vec!["-l".to_owned()]);
        // 相対パス・存在しないものは使わず、候補へ
        let s = login_shell(Some("zsh"), &["/nonexistent/shell", "/bin/sh"]);
        assert_eq!(s.program, PathBuf::from("/bin/sh"));
        let s = login_shell(None, &["/nonexistent/shell"]);
        assert_eq!(s.program, PathBuf::from("/bin/sh"));
    }

    #[test]
    fn parse_spec() {
        let s = ShellSpec::parse("/bin/sh -i").unwrap();
        assert_eq!(s.program, PathBuf::from("/bin/sh"));
        assert_eq!(s.args, vec!["-i".to_owned()]);
        assert_eq!(ShellSpec::parse("sh -i"), None);
        assert_eq!(ShellSpec::parse("   "), None);
    }

    #[test]
    fn start_dir_order() {
        let tmp = std::env::temp_dir();
        let missing = tmp.join("teraclaw-terminal-no-such-dir-xyz");
        let home = Path::new("/");
        assert_eq!(start_dir(Some(&tmp), None, home), tmp);
        assert_eq!(start_dir(Some(&missing), Some(&tmp), home), tmp);
        assert_eq!(start_dir(None, Some(&missing), home), PathBuf::from("/"));
        assert_eq!(start_dir(None, None, home), PathBuf::from("/"));
    }

    #[test]
    fn env_hides_teraclaw_secrets_and_sets_term() {
        let parent = [
            ("TERACLAW_ZEROCLAW_TOKEN", "fake-token-for-test"),
            ("PATH", "/usr/bin"),
            ("TERACLAW_DEMO", "1"),
        ];
        let env = child_env(parent, "0.0.0");
        assert_eq!(env.get("TERACLAW_ZEROCLAW_TOKEN").unwrap(), "");
        assert_eq!(env.get("TERACLAW_DEMO").unwrap(), "");
        assert!(
            !env.contains_key("PATH"),
            "ほかの変数は親のまま（上書きしない）"
        );
        assert_eq!(env.get("TERM").unwrap(), "xterm-256color");
        assert_eq!(env.get("TERM_PROGRAM").unwrap(), "teraclaw");
        assert_eq!(env.get("LANG").unwrap(), "en_US.UTF-8");
        let env = child_env([("LC_CTYPE", "ja_JP.UTF-8")], "0.0.0");
        assert!(
            !env.contains_key("LANG"),
            "文字の形式の指定があれば足さない"
        );
    }
}
