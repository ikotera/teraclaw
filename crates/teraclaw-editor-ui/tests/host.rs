//! 別のホストからの再利用の試験（S4f。R-048・Q24）。
//!
//! この試験は teraclaw のアプリとは別のクレート（結合試験は外のクレートとしてビルドされ、公開 API
//! しか使えない）で、teranote のような小さなホストを模す。teraclaw の会話・横断管理・gateway・端末・
//! `teraclaw-core` は使わない。データは一時フォルダの架空のファイルと架空の Git リポジトリだけで、
//! 利用者のファイル・設定・窓には触れない（GPUI の試験用の窓。画面には出ない）。
//!
//! 確かめること: ファイルを開く・編集・保存（保存の記録を含む）、外の変更との衝突で上書きしない、
//! 自動保存、Markdown のプレビューとソースの往復、テーマの導入と外観の切り替え、Git の差分の塊の
//! 取り消しとその取り消し（⌘Z と同じ処理）。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use teraclaw_editor_ui::teraclaw_editor::{AutosaveMode, History, ThemePair, theme::parse_family};
use teraclaw_editor_ui::{DiffView, EditorPanel, EditorStyle, theme};

// ---- 一時フォルダの架空のデータ ----

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "teraclaw-editor-ui-host-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        Self {
            dir: std::fs::canonicalize(&dir).unwrap(),
        }
    }

    fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    /// 保存の記録の置き場所（ホストが決める。ここでは一時フォルダの中）。
    fn history(&self) -> History {
        History::new(self.dir.join("history"))
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.work().join(rel);
        std::fs::write(&p, text).unwrap();
        p
    }

    /// 利用者の Git の設定・フックを読まない git（架空の作者で commit する）。
    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .args([
                "-c",
                "user.name=Host Test",
                "-c",
                "user.email=host@example.invalid",
            ])
            .args(args)
            .current_dir(self.work())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("git is needed for the diff test");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 架空のテーマの族（Zed の形式。名前も色も架空）。
const HOST_THEMES: &str = r##"{
  "name": "Host",
  "author": "test",
  "themes": [
    {"name": "HostLight", "appearance": "light", "style": {
      "editor.background": "#fafafaff", "editor.foreground": "#101010ff",
      "syntax": {"comment": {"color": "#00aa00ff"}, "keyword": {"color": "#aa00aaff"}}}},
    {"name": "HostDark", "appearance": "dark", "style": {
      "editor.background": "#101010ff", "editor.foreground": "#eeeeeeff",
      "syntax": {"comment": {"color": "#55dd55ff"}, "keyword": {"color": "#dd55ddff"}}}}
  ]
}"##;

fn host_themes() -> ThemePair {
    let defs = parse_family(HOST_THEMES, Path::new("/host-themes.json")).unwrap();
    ThemePair {
        light: defs.iter().find(|d| d.name == "HostLight").cloned(),
        dark: defs.iter().find(|d| d.name == "HostDark").cloned(),
        warnings: Vec::new(),
    }
}

// ---- ホストの立ち上げ（teranote 等が起動時に行うことと同じ） ----

fn start_host(
    cx: &mut TestAppContext,
    history: Option<History>,
) -> (Entity<EditorPanel>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        teraclaw_editor_ui::init(cx);
        let warnings = theme::install(&host_themes(), cx);
        assert!(warnings.is_empty(), "{warnings:?}");
    });
    cx.add_window_view(|window, cx| EditorPanel::new(history, false, None, None, window, cx))
}

/// 裏の処理（読み込み・保存・git）を進めながら、`done` が成り立つまで待つ。
fn settle_until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..200 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    panic!("timed out waiting for: {what}");
}

fn open(panel: &Entity<EditorPanel>, cx: &mut VisualTestContext, path: &Path, root: &Path) {
    let (p, r) = (path.to_path_buf(), root.to_path_buf());
    panel.update_in(cx, |e, window, cx| {
        e.open_file(p, Some(r), false, true, window, cx)
    });
    settle_until(cx, "the file to load", |cx| {
        panel.read_with(cx, |e, cx| e.active_text(cx).is_some())
    });
}

fn disk(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

// ---- 試験 ----

#[gpui_kit::test]
fn host_opens_edits_and_saves_and_keeps_conflict_protection(cx: &mut TestAppContext) {
    let sb = Sandbox::new("save");
    let file = sb.write("main.rs", "fn main() {}\n");
    let (panel, cx) = start_host(cx, Some(sb.history()));
    open(&panel, cx, &file, &sb.work());
    panel.read_with(cx, |e, cx| {
        assert_eq!(e.active_path(), Some(file.as_path()));
        assert_eq!(e.active_text(cx).as_deref(), Some("fn main() {}\n"));
        let st = e.status(cx).expect("status of the loaded tab");
        assert_eq!(st.language, "Rust");
        assert!(!e.active_is_dirty());
    });

    // 編集して保存（S4a の安全な保存。記録はホストが渡した一時フォルダに残る）
    panel.update_in(cx, |e, window, cx| e.type_text("// edited\n", window, cx));
    assert!(panel.read_with(cx, |e, _| e.active_is_dirty()));
    panel.update_in(cx, |e, _, cx| e.save_active(cx));
    settle_until(cx, "the save", |cx| {
        panel.read_with(cx, |e, _| !e.active_is_dirty())
    });
    assert!(disk(&file).contains("// edited"), "{}", disk(&file));
    assert!(sb.dir.join("history").is_dir(), "the save history is kept");

    // 外で書き換えられたファイルは、保存しても上書きしない（衝突の帯を出す）
    std::fs::write(&file, "// changed outside\n").unwrap();
    panel.update_in(cx, |e, window, cx| e.type_text("// mine\n", window, cx));
    panel.update_in(cx, |e, _, cx| e.save_active(cx));
    settle_until(cx, "the conflict banner", |cx| {
        panel.read_with(cx, |e, _| e.active_banner() == Some("save_conflict"))
    });
    assert_eq!(disk(&file), "// changed outside\n");
}

#[gpui_kit::test]
fn host_autosaves_when_the_window_is_deactivated(cx: &mut TestAppContext) {
    let sb = Sandbox::new("autosave");
    let file = sb.write("note.txt", "first\n");
    let (panel, cx) = start_host(cx, Some(sb.history()));
    panel.update(cx, |e, _| {
        e.configure(EditorStyle::default(), AutosaveMode::OnWindowChange)
    });
    open(&panel, cx, &file, &sb.work());
    panel.update_in(cx, |e, window, cx| e.type_text("auto ", window, cx));
    panel.update_in(cx, |e, _, cx| e.autosave_window_deactivated(cx));
    settle_until(cx, "the autosave", |cx| {
        panel.read_with(cx, |e, _| !e.active_is_dirty())
    });
    assert!(disk(&file).contains("auto "), "{}", disk(&file));
}

#[gpui_kit::test]
fn host_toggles_the_markdown_preview_and_back(cx: &mut TestAppContext) {
    let sb = Sandbox::new("markdown");
    let mut md = String::from("# Fictional notes\n\n");
    for i in 0..60 {
        md.push_str(&format!("Paragraph {i} of an imaginary document.\n\n"));
    }
    let file = sb.write("notes.md", &md);
    let (panel, cx) = start_host(cx, Some(sb.history()));
    open(&panel, cx, &file, &sb.work());
    assert_eq!(
        panel.read_with(cx, |e, cx| e.status(cx).map(|s| s.language)),
        Some("Markdown")
    );
    // ⌘⇧V と同じ処理（キーの割り当ては teraclaw_editor_ui::init が入れる）
    panel.update_in(cx, |e, window, cx| e.toggle_markdown(window, cx));
    settle_until(cx, "the preview", |cx| {
        panel.read_with(cx, |e, _| e.is_showing_markdown_preview())
    });
    panel.update_in(cx, |e, window, cx| e.toggle_markdown(window, cx));
    cx.run_until_parked();
    panel.read_with(cx, |e, cx| {
        assert!(!e.is_showing_markdown_preview());
        // プレビューは読み取り専用で、本文を変えない
        assert_eq!(e.active_text(cx).as_deref(), Some(md.as_str()));
        assert!(!e.active_is_dirty());
    });
}

#[gpui_kit::test]
fn host_installs_a_theme_that_follows_the_appearance(cx: &mut TestAppContext) {
    let (_panel, cx) = start_host(cx, None);
    cx.update(|window, cx| Theme::change(ThemeMode::Dark, Some(window), cx));
    let dark = cx.update(|_, cx| theme::describe(cx));
    assert!(dark.contains("mode=dark"), "{dark}");
    assert!(dark.contains("highlight=HostDark"), "{dark}");
    assert!(dark.contains("editor_bg=#101010ff"), "{dark}");
    cx.update(|window, cx| Theme::change(ThemeMode::Light, Some(window), cx));
    let light = cx.update(|_, cx| theme::describe(cx));
    assert!(light.contains("highlight=HostLight"), "{light}");
    assert!(light.contains("comment=#00aa00ff"), "{light}");
}

#[gpui_kit::test]
fn host_reverts_a_git_hunk_and_undoes_it(cx: &mut TestAppContext) {
    let sb = Sandbox::new("git");
    let lines: Vec<String> = (1..=30).map(|i| format!("line {i}")).collect();
    let original = lines.join("\n") + "\n";
    let file = sb.write("story.txt", &original);
    sb.git(&["init", "-q"]);
    sb.git(&["add", "story.txt"]);
    sb.git(&["commit", "-q", "-m", "fictional commit"]);
    // 離れた 2 か所を変える（塊が 2 つ）
    let mut changed = lines.clone();
    changed[1] = "line 2 (edited)".into();
    changed[27] = "line 28 (edited)".into();
    let modified = changed.join("\n") + "\n";
    std::fs::write(&file, &modified).unwrap();

    let (panel, cx) = start_host(cx, Some(sb.history()));
    let (f, root) = (file.clone(), sb.work());
    let diff: Entity<DiffView> = panel.update_in(cx, |e, window, cx| {
        e.open_diff(f, None, Some(root), window, cx)
    });
    settle_until(cx, "the diff", |cx| {
        diff.read_with(cx, |d, _| d.hunk_count().is_some())
    });
    assert_eq!(diff.read_with(cx, |d, _| d.hunk_count()), Some(2));

    // 1 つ目の塊を戻す（確認の帯の「Revert Hunk」と同じ処理）
    diff.update_in(cx, |d, window, cx| d.revert(0, window, cx));
    settle_until(cx, "the hunk revert", |cx| {
        diff.read_with(cx, |d, _| !d.is_busy() && d.hunk_count() == Some(1))
    });
    let after = disk(&file);
    assert!(
        after.contains("line 2\n") && !after.contains("line 2 (edited)"),
        "{after}"
    );
    assert!(after.contains("line 28 (edited)"), "{after}");

    // ⌘Z（差分のタブの Undo）と同じ処理で戻す
    diff.update_in(cx, |d, window, cx| d.undo_last(window, cx));
    settle_until(cx, "the undo", |cx| {
        diff.read_with(cx, |d, _| !d.is_busy() && d.hunk_count() == Some(2))
    });
    assert_eq!(disk(&file), modified);
}
