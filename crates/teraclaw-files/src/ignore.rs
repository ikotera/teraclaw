//! `.gitignore` の判定（木で薄く出す／出さないを決めるだけ。ファイルの操作には使わない）。
//!
//! 対応する書き方（git の gitignore(5) の主なもの）: 空行と `#` の行は無視、`\#`・`\!` の
//! エスケープ、`!` で取り消し、末尾の `/` でフォルダだけ、途中か先頭に `/` があればその
//! `.gitignore` のフォルダからの位置で比べ、無ければどの深さの名前とも比べる。`*`・`?`・
//! `[a-z]`・`[!a-z]`・`**`（`**/x`、`x/**`、`a/**/b`）。
//!
//! 対応しないもの（木の表示には影響が小さい）: 利用者全体の除外（`core.excludesFile`）、
//! 入れ子の git リポジトリの境界、末尾の空白のエスケープ。親のフォルダが除外されていれば
//! 中身も除外とみなす（git と同じ。呼び出し側が `parent_ignored` で渡す）。

use std::path::{Path, PathBuf};

/// 1 行の規則。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    tokens: Vec<Tok>,
    negate: bool,
    dir_only: bool,
    /// `/` を含む（`.gitignore` のフォルダからの相対パス全体と比べる）。
    anchored: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Lit(char),
    /// `?`（`/` 以外の 1 文字）。
    One,
    /// `*`（`/` 以外の 0 文字以上）。
    Star,
    /// `**/`（空か、`/` で終わる任意の並び）。
    AnyDirs,
    /// `/**`（末尾。`/` と任意の並び）、または単独の `**`（任意の並び）。
    AnyRest,
    Class {
        negate: bool,
        ranges: Vec<(char, char)>,
    },
}

/// 1 つの `.gitignore`（そのフォルダの規則）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IgnoreFile {
    /// この規則のフォルダ（ルートからの相対。ルートなら空）。
    base: PathBuf,
    rules: Vec<Rule>,
}

impl IgnoreFile {
    /// `.gitignore` の本文を読む。`base` はこのファイルのフォルダ（木のルートからの相対）。
    pub fn parse(base: impl Into<PathBuf>, text: &str) -> Self {
        let rules = text.lines().filter_map(parse_line).collect();
        Self {
            base: base.into(),
            rules,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

fn parse_line(line: &str) -> Option<Rule> {
    let line = line.trim_end_matches(['\r', ' ', '\t']);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (negate, rest) = match line.strip_prefix('!') {
        Some(r) => (true, r),
        None => (
            false,
            line.strip_prefix('\\').map_or(line, |r| {
                // `\#`・`\!` は文字そのもの
                if r.starts_with('#') || r.starts_with('!') {
                    r
                } else {
                    line
                }
            }),
        ),
    };
    let (dir_only, rest) = match rest.strip_suffix('/') {
        Some(r) => (true, r),
        None => (false, rest),
    };
    if rest.is_empty() {
        return None;
    }
    let anchored = rest.contains('/');
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    Some(Rule {
        tokens: tokenize(rest),
        negate,
        dir_only,
        anchored,
    })
}

fn tokenize(p: &str) -> Vec<Tok> {
    let chars: Vec<char> = p.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' if chars.get(i + 1) == Some(&'*') => {
                let at_start = i == 0 || chars[i - 1] == '/';
                let next = chars.get(i + 2);
                if at_start && next == Some(&'/') {
                    // `**/`
                    out.push(Tok::AnyDirs);
                    i += 3;
                } else if at_start && next.is_none() {
                    // 末尾の `/**` か単独の `**`: 直前の `/` は残して、その後の任意の並び
                    out.push(Tok::AnyRest);
                    i += 2;
                } else {
                    out.push(Tok::Star);
                    i += 2;
                }
            }
            '*' => {
                out.push(Tok::Star);
                i += 1;
            }
            '?' => {
                out.push(Tok::One);
                i += 1;
            }
            '\\' if i + 1 < chars.len() => {
                out.push(Tok::Lit(chars[i + 1]));
                i += 2;
            }
            '[' => match parse_class(&chars, i) {
                Some((tok, next)) => {
                    out.push(tok);
                    i = next;
                }
                None => {
                    out.push(Tok::Lit('['));
                    i += 1;
                }
            },
            _ => {
                out.push(Tok::Lit(c));
                i += 1;
            }
        }
    }
    out
}

/// `[...]` を読む。閉じが無ければ `None`（`[` を文字として扱う）。
fn parse_class(chars: &[char], start: usize) -> Option<(Tok, usize)> {
    let mut i = start + 1;
    let negate = matches!(chars.get(i), Some('!' | '^'));
    if negate {
        i += 1;
    }
    let mut ranges = Vec::new();
    let mut first = true;
    while i < chars.len() {
        let c = chars[i];
        if c == ']' && !first {
            return Some((Tok::Class { negate, ranges }, i + 1));
        }
        first = false;
        if chars.get(i + 1) == Some(&'-') && chars.get(i + 2).is_some_and(|&e| e != ']') {
            ranges.push((c, chars[i + 2]));
            i += 3;
        } else {
            ranges.push((c, c));
            i += 1;
        }
    }
    None
}

fn match_tokens(toks: &[Tok], text: &[char]) -> bool {
    match toks.first() {
        None => text.is_empty(),
        Some(Tok::Lit(c)) => text.first() == Some(c) && match_tokens(&toks[1..], &text[1..]),
        Some(Tok::One) => {
            text.first().is_some_and(|&c| c != '/') && match_tokens(&toks[1..], &text[1..])
        }
        Some(Tok::Class { negate, ranges }) => text.first().is_some_and(|&c| {
            c != '/'
                && ranges.iter().any(|&(a, b)| a <= c && c <= b) != *negate
                && match_tokens(&toks[1..], &text[1..])
        }),
        Some(Tok::Star) => {
            let rest = &toks[1..];
            let mut i = 0;
            loop {
                if match_tokens(rest, &text[i..]) {
                    return true;
                }
                if i >= text.len() || text[i] == '/' {
                    return false;
                }
                i += 1;
            }
        }
        Some(Tok::AnyDirs) => {
            let rest = &toks[1..];
            if match_tokens(rest, text) {
                return true;
            }
            // `/` の直後から続きを比べる
            text.iter()
                .enumerate()
                .filter(|(_, c)| **c == '/')
                .any(|(i, _)| match_tokens(rest, &text[i + 1..]))
        }
        Some(Tok::AnyRest) => {
            let rest = &toks[1..];
            (0..=text.len()).any(|i| match_tokens(rest, &text[i..]))
        }
    }
}

impl Rule {
    /// `rel`（規則のフォルダからの相対。区切りは `/`）・`name`（最後の部分）が当たるか。
    fn matches(&self, rel: &[char], name: &[char], is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        if self.anchored {
            match_tokens(&self.tokens, rel)
        } else {
            match_tokens(&self.tokens, name)
        }
    }
}

/// ルートから、あるフォルダまでの `.gitignore` の積み重ね。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IgnoreStack {
    files: Vec<IgnoreFile>,
}

impl IgnoreStack {
    pub fn new(files: Vec<IgnoreFile>) -> Self {
        Self {
            files: files.into_iter().filter(|f| !f.is_empty()).collect(),
        }
    }

    /// 木のルート `root` から `dir`（`root` の中）までの `.gitignore` と、ルートの
    /// `.git/info/exclude` を読む。読めないファイルは無いものとして扱う。
    pub fn load(root: &Path, dir: &Path) -> Self {
        let mut files = Vec::new();
        if let Ok(text) = std::fs::read_to_string(root.join(".git").join("info").join("exclude")) {
            files.push(IgnoreFile::parse(PathBuf::new(), &text));
        }
        let rel = dir.strip_prefix(root).unwrap_or(Path::new(""));
        let mut cur = PathBuf::new();
        let mut dirs = vec![PathBuf::new()];
        for comp in rel.components() {
            cur.push(comp);
            dirs.push(cur.clone());
        }
        for d in dirs {
            if let Ok(text) = std::fs::read_to_string(root.join(&d).join(".gitignore")) {
                files.push(IgnoreFile::parse(d, &text));
            }
        }
        Self::new(files)
    }

    /// `rel`（ルートからの相対パス）が除外されるか。後に書いた規則・深いフォルダの規則が勝つ。
    pub fn is_ignored(&self, rel: &Path, is_dir: bool) -> bool {
        let mut ignored = false;
        for f in &self.files {
            let Ok(sub) = rel.strip_prefix(&f.base) else {
                continue;
            };
            let sub_s: Vec<char> = path_to_slash(sub).chars().collect();
            if sub_s.is_empty() {
                continue;
            }
            let name: Vec<char> = sub
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
                .chars()
                .collect();
            for r in &f.rules {
                if r.matches(&sub_s, &name, is_dir) {
                    ignored = !r.negate;
                }
            }
        }
        ignored
    }
}

/// パスを `/` 区切りの文字列にする（Windows でも同じ形で比べるため）。
pub fn path_to_slash(p: &Path) -> String {
    let mut s = String::new();
    for (i, c) in p.components().enumerate() {
        if i > 0 {
            s.push('/');
        }
        s.push_str(&c.as_os_str().to_string_lossy());
    }
    s
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn stack(text: &str) -> IgnoreStack {
        IgnoreStack::new(vec![IgnoreFile::parse("", text)])
    }

    #[test]
    fn basic_names_and_dirs() {
        let s = stack("target/\n*.log\n# comment\n\nnode_modules\n!keep.log\n");
        assert!(s.is_ignored(Path::new("target"), true));
        assert!(
            !s.is_ignored(Path::new("target"), false),
            "末尾 / はフォルダだけ"
        );
        assert!(
            s.is_ignored(Path::new("a/b/target"), true),
            "/ を含まない規則はどの深さにも当たる"
        );
        assert!(s.is_ignored(Path::new("x.log"), false));
        assert!(s.is_ignored(Path::new("dir/y.log"), false));
        assert!(!s.is_ignored(Path::new("keep.log"), false), "! で取り消す");
        assert!(s.is_ignored(Path::new("web/node_modules"), true));
        assert!(!s.is_ignored(Path::new("src/main.rs"), false));
    }

    #[test]
    fn anchored_and_double_star() {
        let s = stack("/build\ndocs/*.tmp\n**/cache\nlogs/**\na/**/z\n");
        assert!(s.is_ignored(Path::new("build"), true));
        assert!(
            !s.is_ignored(Path::new("sub/build"), true),
            "先頭の / はルートだけ"
        );
        assert!(s.is_ignored(Path::new("docs/a.tmp"), false));
        assert!(
            !s.is_ignored(Path::new("docs/sub/a.tmp"), false),
            "* は / をまたがない"
        );
        assert!(s.is_ignored(Path::new("cache"), true));
        assert!(s.is_ignored(Path::new("x/y/cache"), true));
        assert!(s.is_ignored(Path::new("logs/2026/a.txt"), false));
        assert!(!s.is_ignored(Path::new("logs"), true), "logs/** は中身だけ");
        assert!(s.is_ignored(Path::new("a/z"), false));
        assert!(s.is_ignored(Path::new("a/b/c/z"), false));
    }

    #[test]
    fn classes_and_escapes() {
        let s = stack("file[0-9].txt\n[!a]bc\n\\#hash\nq?.md\n");
        assert!(s.is_ignored(Path::new("file7.txt"), false));
        assert!(!s.is_ignored(Path::new("filex.txt"), false));
        assert!(s.is_ignored(Path::new("xbc"), false));
        assert!(!s.is_ignored(Path::new("abc"), false));
        assert!(s.is_ignored(Path::new("#hash"), false));
        assert!(s.is_ignored(Path::new("q1.md"), false));
        assert!(!s.is_ignored(Path::new("q12.md"), false));
    }

    #[test]
    fn nested_gitignore_applies_below_its_folder() {
        let s = IgnoreStack::new(vec![
            IgnoreFile::parse("", "*.o\n"),
            IgnoreFile::parse("web", "dist\n!a.o\n"),
        ]);
        assert!(s.is_ignored(Path::new("web/dist"), true));
        assert!(
            !s.is_ignored(Path::new("dist"), true),
            "web の規則は web の中だけ"
        );
        assert!(!s.is_ignored(Path::new("web/a.o"), false), "深い規則が勝つ");
        assert!(s.is_ignored(Path::new("b.o"), false));
        assert!(s.is_ignored(Path::new("名前/日本語.o"), false));
    }

    #[test]
    fn loads_from_disk() {
        let dir = std::env::temp_dir().join(format!(
            "teraclaw-files-ignore-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join(".gitignore"), "*.tmp\n").unwrap();
        std::fs::write(dir.join("sub/.gitignore"), "local\n").unwrap();
        let s = IgnoreStack::load(&dir, &dir.join("sub"));
        assert!(s.is_ignored(Path::new("sub/a.tmp"), false));
        assert!(s.is_ignored(Path::new("sub/local"), false));
        assert!(!s.is_ignored(Path::new("sub/main.rs"), false));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
