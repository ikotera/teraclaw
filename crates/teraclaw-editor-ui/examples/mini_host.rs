//! 別のホスト（teranote 等）から共有クレートを使う最小の例（S4f。開発者向け）。
//!
//! ```bash
//! cargo run -p teraclaw-editor-ui --example mini_host -- <開くファイル> [--diff]
//! ```
//!
//! - 窓を 1 つ開き、エディタの区画にファイルを開く（`--diff` なら HEAD との差分のタブ）
//! - ⌘S の保存・⌘⇧V の Markdown のプレビュー・差分のタブの ⌘Z はこの部品の中で効く（保存は
//!   ホストのメニューから `save_active` を呼ぶ形。この例では ⌘S を直接割り当てる）
//! - 保存の記録は一時フォルダ（`$TMPDIR/teraclaw-editor-ui-mini-host/history`）に置く
//! - テーマは Kit の既定の色（LightMATLAB 等を使うなら `teraclaw_editor::theme::resolve_pair` で読んで
//!   `theme::install` に渡す）。言語サーバーはつながない（`EditorPanel::set_lsp` を呼ばない）
//!
//! teraclaw の会話・横断管理・gateway・端末・`teraclaw-core` は使わない。

use std::path::PathBuf;

use gpui_kit::component::theme::Theme;
use gpui_kit::*;

use teraclaw_editor_ui::teraclaw_editor::{History, ThemePair};
use teraclaw_editor_ui::{EditorEvent, EditorPanel, theme};

actions!(mini_host, [SaveFile]);

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(path) = args.next().map(PathBuf::from) else {
        eprintln!("usage: mini_host <file> [--diff]");
        std::process::exit(2);
    };
    let diff = args.any(|a| a == "--diff");
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let root = path.parent().map(PathBuf::from);
    let history = History::new(std::env::temp_dir().join("teraclaw-editor-ui-mini-host/history"));

    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        // MATLAB の色分けとこの部品のキー（⌘⇧V・差分の ⌘Z）
        teraclaw_editor_ui::init(cx);
        for w in theme::install(&ThemePair::default(), cx) {
            eprintln!("mini_host: {w}");
        }
        cx.bind_keys([KeyBinding::new("cmd-s", SaveFile, None)]);
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("mini_host".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
            let panel = cx.new(|cx| EditorPanel::new(Some(history), false, None, None, window, cx));
            // この部品からホストへの知らせ（帯の文言・タブの変化）。ここでは標準エラーに出すだけ
            cx.subscribe(&panel, |_, ev: &EditorEvent, _| {
                if let EditorEvent::Notice(m) = ev {
                    eprintln!("mini_host: {m}");
                }
            })
            .detach();
            panel.update(cx, |p, cx| {
                if diff {
                    p.open_diff(path, None, root, window, cx);
                } else {
                    p.open_file(path, root, false, true, window, cx);
                }
            });
            let save = panel.downgrade();
            cx.on_action(move |_: &SaveFile, cx: &mut App| {
                let _ = save.update(cx, |p, cx| p.save_active(cx));
            });
            panel
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
