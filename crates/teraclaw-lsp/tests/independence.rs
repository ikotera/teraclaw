//! 設計の制約の検査（R-048）: 言語サーバーのクライアントのコアは、teraclaw の他のクレートにも、
//! GUI にも依存しない（teranote でも同じクレートを使えるようにするため）。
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

#[test]
fn lsp_core_depends_on_no_teraclaw_crate_nor_gui() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps = normal_deps(&manifest);
    assert!(deps.contains(&"lsp-types".to_owned()), "{deps:?}");
    for d in &deps {
        assert!(
            !d.starts_with("teraclaw"),
            "teraclaw-lsp must stay independent: {d}"
        );
        assert!(
            !d.starts_with("gpui"),
            "teraclaw-lsp must not depend on the GUI: {d}"
        );
    }
    // 非同期の実行環境も持ち込まない（スレッドで同期に読み書きする。S1 の方針）
    for banned in ["tokio", "async-std", "smol", "futures"] {
        assert!(!deps.contains(&banned.to_owned()), "{banned}");
    }
}

#[test]
fn sources_do_not_reach_into_other_crates() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for e in std::fs::read_dir(src).unwrap() {
        let p = e.unwrap().path();
        let text = std::fs::read_to_string(&p).unwrap();
        for line in text.lines() {
            let l = line.trim_start();
            assert!(
                !(l.starts_with("use teraclaw") || l.contains("teraclaw_core::")),
                "{}: {l}",
                p.display()
            );
        }
    }
}
