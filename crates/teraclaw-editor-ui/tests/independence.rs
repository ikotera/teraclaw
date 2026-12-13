//! 設計の制約の検査（S4f。R-048・Q24）: エディタ系の画面の共有クレートは、会話・横断管理・gateway・
//! 端末・`teraclaw-core`・`teraclaw-app` に、通常の依存でも推移的な依存でも依存しない。teraclaw の
//! アプリは同じ部品を自分で持たず（複製しない）、このクレートの公開 API を使う。
//!
//! 依存グラフは `cargo metadata`（Cargo.lock のとおり。`--locked`）の解決結果から、通常の依存と
//! ビルドの依存（`[dev-dependencies]` は含めない）を、すべての対象の OS についてたどる。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// 共有クレートが依存してよい teraclaw のクレート（どれも GUI・teraclaw 非依存のコア）。
const ALLOWED_OWN: [&str; 3] = ["teraclaw-editor", "teraclaw-files", "teraclaw-lsp"];

/// 共有クレートの依存グラフに現れてはならないもの（会話・横断管理・gateway・端末・アプリ・
/// 鍵の保管）。
const BANNED: [&str; 10] = [
    "teraclaw-core",
    "teraclaw-zeroclaw",
    "teraclaw-cli",
    "teraclaw-terminal",
    "teraclaw-mac",
    "teraclaw-app",
    "alacritty_terminal",
    "keyring",
    "tungstenite",
    "ureq",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn metadata() -> Value {
    let out = std::process::Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--manifest-path",
        ])
        .arg(workspace_root().join("Cargo.toml"))
        .output()
        .expect("cargo metadata を起動できない");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// `root` の名前のパッケージから、通常・ビルドの依存をたどって届くパッケージの名前。
fn reachable(meta: &Value, root: &str) -> BTreeSet<String> {
    let packages = meta["packages"].as_array().unwrap();
    let name_of: HashMap<&str, &str> = packages
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    let root_id = packages
        .iter()
        .find(|p| p["name"] == root)
        .and_then(|p| p["id"].as_str())
        .unwrap_or_else(|| panic!("{root} is not in the workspace"));
    let nodes: HashMap<&str, &Value> = meta["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["id"].as_str().unwrap(), n))
        .collect();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut stack = vec![root_id];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        for dep in nodes[id]["deps"].as_array().unwrap() {
            // dep_kinds の kind: null = 通常、"build" = ビルド、"dev" = 試験だけ（含めない）
            let used = dep["dep_kinds"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k["kind"].is_null() || k["kind"] == "build");
            if used {
                stack.push(dep["pkg"].as_str().unwrap());
            }
        }
    }
    seen.remove(root_id);
    seen.iter().map(|id| name_of[id].to_owned()).collect()
}

#[test]
fn shared_ui_crate_reaches_no_conversation_gateway_terminal_or_app_crate() {
    let meta = metadata();
    let deps = reachable(&meta, "teraclaw-editor-ui");
    // 実際にたどれていること（Kit とエディタのコアが入っている）
    for must in ["gpui-kit", "teraclaw-editor", "teraclaw-lsp"] {
        assert!(deps.contains(must), "{must} is missing: {deps:?}");
    }
    for banned in BANNED {
        assert!(
            !deps.contains(banned),
            "teraclaw-editor-ui must not depend on {banned} (directly or transitively)"
        );
    }
    let own: Vec<&String> = deps.iter().filter(|d| d.starts_with("teraclaw")).collect();
    for d in &own {
        assert!(
            ALLOWED_OWN.contains(&d.as_str()),
            "unexpected teraclaw crate in the shared UI crate: {d}"
        );
    }
}

#[test]
fn teraclaw_app_uses_the_shared_ui_crate() {
    let meta = metadata();
    let deps = reachable(&meta, "teraclaw-app");
    assert!(deps.contains("teraclaw-editor-ui"), "{deps:?}");
}

/// 切り出した部品がアプリの中に残っていない（複製していない）こと。
#[test]
fn app_keeps_no_copy_of_the_moved_views() {
    let app = workspace_root().join("crates/teraclaw-app/src");
    for f in [
        "app/editor.rs",
        "app/diff_view.rs",
        "app/editor_theme.rs",
        "app/languages.rs",
        "app/lsp_bridge.rs",
    ] {
        assert!(!app.join(f).exists(), "{f} must live in teraclaw-editor-ui");
    }
    let mut stack = vec![app];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            for def in [
                "struct EditorPanel",
                "struct DiffView",
                "struct LspHub",
                "struct EditorStyle",
                "fn register_extra_languages",
            ] {
                assert!(
                    !text.contains(def),
                    "{} defines `{def}`; use teraclaw-editor-ui instead",
                    p.display()
                );
            }
        }
    }
}

/// 共有クレートのソース（試験を除く）が、teraclaw の会話・横断管理・端末・アプリの型に手を伸ばしていないこと。
#[test]
fn sources_do_not_reach_into_host_crates() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for e in std::fs::read_dir(src).unwrap() {
        let p = e.unwrap().path();
        let text = std::fs::read_to_string(&p).unwrap();
        // 試験のモジュール（検査の文字列そのものを含む）は除く
        let body = text.split("#[cfg(test)]").next().unwrap_or(&text);
        for line in body.lines() {
            let l = line.trim_start();
            if l.starts_with("//") {
                continue;
            }
            for banned in [
                "teraclaw_core",
                "teraclaw_zeroclaw",
                "teraclaw_terminal",
                "teraclaw_mac",
                "teraclaw_app",
            ] {
                assert!(!l.contains(banned), "{}: {l}", p.display());
            }
        }
    }
}
