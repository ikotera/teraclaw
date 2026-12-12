//! 設計の制約の検査（R-048）: 端末とエディタのコアは、teraclaw の他のクレートに依存しない。
//! teranote（エディタを独立させたアプリ）でも同じクレートを使えるようにするため。
#![allow(clippy::unwrap_used)]

use std::path::Path;

/// `[dependencies]` 系の節にある依存の名前を集める（`[dev-dependencies]` は含めない）。
fn normal_deps(manifest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_deps = false;
    for line in manifest.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_deps = l == "[dependencies]"
                || (l.starts_with("[target.") && l.ends_with(".dependencies]"));
            continue;
        }
        if in_deps
            && !l.starts_with('#')
            && let Some((name, _)) = l.split_once('=')
        {
            out.push(name.trim().to_owned());
        }
    }
    out
}

fn manifest(crate_dir: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(crate_dir);
    std::fs::read_to_string(root.join("Cargo.toml")).unwrap()
}

#[test]
fn terminal_core_depends_on_no_teraclaw_crate() {
    let deps = normal_deps(&manifest("teraclaw-terminal"));
    assert!(deps.contains(&"alacritty_terminal".to_owned()), "{deps:?}");
    let own: Vec<_> = deps.iter().filter(|d| d.starts_with("teraclaw")).collect();
    assert!(
        own.is_empty(),
        "teraclaw-terminal must stay independent: {own:?}"
    );
}

#[test]
fn editor_core_depends_on_no_teraclaw_crate_nor_terminal() {
    let deps = normal_deps(&manifest("teraclaw-editor"));
    let own: Vec<_> = deps.iter().filter(|d| d.starts_with("teraclaw")).collect();
    assert!(
        own.is_empty(),
        "teraclaw-editor must stay independent: {own:?}"
    );
    assert!(!deps.contains(&"alacritty_terminal".to_owned()));
}

#[test]
fn parser_reads_sections() {
    let m = "[package]\nname = \"x\"\n[dependencies]\na = \"1\"\n# c = 1\n[target.'cfg(unix)'.dependencies]\nb = \"1\"\n[dev-dependencies]\nd = \"1\"\n";
    assert_eq!(normal_deps(m), vec!["a".to_owned(), "b".to_owned()]);
}
