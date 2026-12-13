//! 横断管理の画面（S2）: 窓の枠（A〜G）、A オーバービュー、B セッション管理、G ステータスバー。
//! C〜F は枠だけ（中身は S3・S4）。
//!
//! 構成: [`settings`]（環境変数）、[`workspace`]（窓全体の状態・データ・境界のドラッグ・操作）、
//! [`sessions`]（B の描画）、[`chrome`]（A・G・C〜F の枠・状態の印）。

pub mod chat;
pub mod chrome;
pub mod file_finder;
pub mod files;
mod gateway_auth;
pub mod sessions;
pub mod settings;
pub mod terminal_panel;
pub mod terminal_view;
mod watcher;
pub mod workspace;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;

use teraclaw_core::listing::ListFacet;
use teraclaw_core::project::config_dir;
use teraclaw_core::ui_state::{UiState, WindowRect};
use teraclaw_zeroclaw::{
    ZeroClawBackend, ZeroClawConfig,
    config::{AuthError, GatewayAuth},
};

use crate::data::{self, Conn, Source};
use crate::demo::DemoBackend;
use settings::{Appearance, Settings};
use workspace::{Stores, Workspace};

// D のエディタ・差分・テーマ・言語サーバーの接続は共有クレート `teraclaw-editor-ui`（S4f。R-048・Q24）の
// 公開 API を使う。ここで再エクスポートし、ほかのモジュールからは `super::editor` 等で参照する
pub use teraclaw_editor_ui::theme as editor_theme;
pub use teraclaw_editor_ui::{ToggleMarkdownPreview, Undo, editor, lsp_bridge};

actions!(
    teraclaw,
    [
        Quit,
        CloseWindow,
        MinimizeWindow,
        ZoomWindow,
        About,
        Refresh,
        PairWithGateway,
        ForgetGatewayToken,
        FocusSearch,
        FocusList,
        SelectNext,
        SelectPrev,
        ToggleSort,
        SortUpdated,
        SortProject,
        ToggleArchive,
        CopySessionId,
        Unassign,
        NewChat,
        CloseTab,
        StopTurn,
        OpenSelected,
        NextApproval,
        // S4a: F の Files と D のエディタ
        Save,
        RevertLastSave,
        OpenFolder,
        RevealInFinder,
        CopyPath,
        CopyRelativePath,
        ToggleHiddenFiles,
        ShowProjectInFiles,
        TreeNext,
        TreePrev,
        TreeExpand,
        TreeCollapse,
        TreeOpen,
        // S4c: ⌘P、Markdown のプレビュー、木でのファイル操作
        FindFile,
        NewFile,
        NewFolder,
        RenameItem,
        TrashItem,
        CancelEdit,
        FinderNext,
        FinderPrev,
        FinderOpen,
        FinderClose,
        // S4d: E ターミナル
        NewTerminal,
        NewTerminalHere,
    ]
);

/// 新しい会話のプロジェクトを選ぶ（`None` は未分類）。
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = teraclaw, no_json)]
pub struct SetNewChatProject {
    pub project: Option<String>,
}

/// 新しい会話のエージェントの別名を選ぶ。
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = teraclaw, no_json)]
pub struct SetNewChatAgent {
    pub agent: String,
}

/// 右クリックメニューの「プロジェクトへ割り当て」。
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = teraclaw, no_json)]
pub struct AssignProject {
    pub project: String,
}

/// 区分（絞り込み）を選ぶ。
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = teraclaw, no_json)]
pub struct SetFacet {
    pub facet: ListFacet,
}

/// 窓の最小の大きさ。
pub const MIN_WINDOW: (f32, f32) = (800.0, 500.0);

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        // ⌘W はタブがあればタブを閉じ、無ければ窓を閉じる（Workspace の CloseTab）
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-n", NewChat, None),
        KeyBinding::new("cmd-.", StopTurn, Some("Chat")),
        KeyBinding::new("cmd-shift-a", NextApproval, None),
        KeyBinding::new("enter", OpenSelected, Some("SessionList")),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-r", Refresh, Some("Workspace")),
        KeyBinding::new("cmd-f", FocusSearch, Some("Workspace")),
        KeyBinding::new("cmd-z", Undo, Some("SessionList")),
        KeyBinding::new("down", SelectNext, Some("SessionList")),
        KeyBinding::new("up", SelectPrev, Some("SessionList")),
        // 検索欄から一覧へ戻る
        KeyBinding::new("escape", FocusList, Some("SearchBox")),
        // S4a: ⌘S は選んでいるエディタのタブを保存する。⌘W はフォーカスのある区画のタブを閉じる
        // （エディタ・Files にフォーカスがあればその区画の CloseTab が先に受け取る）
        KeyBinding::new("cmd-s", Save, None),
        KeyBinding::new("cmd-o", OpenFolder, None),
        KeyBinding::new("down", TreeNext, Some("FileTree")),
        KeyBinding::new("up", TreePrev, Some("FileTree")),
        KeyBinding::new("right", TreeExpand, Some("FileTree")),
        KeyBinding::new("left", TreeCollapse, Some("FileTree")),
        KeyBinding::new("enter", TreeOpen, Some("FileTree")),
        KeyBinding::new("cmd-alt-c", CopyPath, Some("FileTree")),
        KeyBinding::new("cmd-alt-shift-c", CopyRelativePath, Some("FileTree")),
        KeyBinding::new("cmd-alt-r", RevealInFinder, Some("FileTree")),
        // S4b の差分のタブの ⌘Z と S4c の ⌘⇧V（Markdown）は、共有クレートの `init` が入れる
        // S4c: ⌘P（ファイルを名前で開く）
        KeyBinding::new("cmd-p", FindFile, None),
        KeyBinding::new("up", FinderPrev, Some("FileFinder")),
        KeyBinding::new("down", FinderNext, Some("FileFinder")),
        KeyBinding::new("enter", FinderOpen, Some("FileFinder")),
        KeyBinding::new("escape", FinderClose, Some("FileFinder")),
        // S4c: 木でのファイル操作（Zed のプロジェクトパネルと同じキー）。⌘Z は直前の操作を戻す
        KeyBinding::new("cmd-n", NewFile, Some("FileTree")),
        KeyBinding::new("cmd-alt-n", NewFolder, Some("FileTree")),
        KeyBinding::new("f2", RenameItem, Some("FileTree")),
        KeyBinding::new("cmd-backspace", TrashItem, Some("FileTree")),
        KeyBinding::new("cmd-z", Undo, Some("FileTree")),
        KeyBinding::new("escape", CancelEdit, Some("FileTree")),
        // S4d: E ターミナル。⌃` は新しい端末（VS Code・Zed の端末の開閉と同じキー）、端末の区画の中の
        // ⌘T は同じフォルダで新しい端末。端末の中の割り当ては terminal_view::bind_keys
        KeyBinding::new("ctrl-`", NewTerminal, None),
        KeyBinding::new("cmd-t", NewTerminalHere, Some("TerminalPanel")),
    ]);
    terminal_view::bind_keys(cx);
}

fn set_menus(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "teraclaw".into(),
            items: vec![
                MenuItem::action("About teraclaw", About),
                MenuItem::separator(),
                MenuItem::action("Pair with Gateway…", PairWithGateway),
                MenuItem::action("Forget Gateway Token", ForgetGatewayToken),
                MenuItem::separator(),
                MenuItem::action("Quit teraclaw", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Chat", NewChat),
                MenuItem::action("Open Folder…", OpenFolder),
                MenuItem::action("Go to File…", FindFile),
                MenuItem::action("New Terminal", NewTerminal),
                MenuItem::separator(),
                MenuItem::action("Save", Save),
                MenuItem::action("Revert Last Save…", RevertLastSave),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
            ],
            disabled: false,
        },
        Menu {
            name: "Edit".into(),
            items: vec![MenuItem::action("Undo", Undo)],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Refresh", Refresh),
                MenuItem::action("Search", FocusSearch),
                MenuItem::action("Toggle Hidden and Ignored Files", ToggleHiddenFiles),
                MenuItem::action("Toggle Markdown Preview", ToggleMarkdownPreview),
                MenuItem::separator(),
                MenuItem::action("Sort by Updated", SortUpdated),
                MenuItem::action("Sort by Project", SortProject),
                MenuItem::separator(),
                MenuItem::action("Go to Next Approval", NextApproval),
                MenuItem::action("Stop", StopTurn),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", MinimizeWindow),
                MenuItem::action("Zoom", ZoomWindow),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
            disabled: false,
        },
    ]);
}

/// 取得の元（一覧のスレッド用）と、会話の画面が使うバックエンド。
pub struct Sources {
    pub fetch: Source,
    pub demo: Option<DemoBackend>,
    /// 会話のタブが使うバックエンド（使えなければ `None`）。
    pub chat: Option<Arc<dyn teraclaw_core::Backend>>,
    /// 会話の画面を使えない理由（トークン未設定など）。
    pub chat_unavailable: Option<String>,
}

/// 起動時はデモか待機状態。製品の資格情報は窓を出してから別スレッドで読む。
fn source(settings: &Settings) -> Sources {
    if settings.demo {
        let d =
            DemoBackend::with_options(settings.demo_quota, crate::demo::DemoOptions::from_env());
        // 偽のバックエンドの複製（プロジェクトの割り当ての元）を UI 側にも持つ
        let for_ui = DemoBackend::new(settings.demo_quota);
        // 会話のタブは一覧のスレッドと同じ動的な状態（新しい会話・名前）を共有する
        let chat: Arc<dyn teraclaw_core::Backend> = Arc::new(d.clone());
        return Sources {
            fetch: Source::Demo(d),
            demo: Some(for_ui),
            chat: Some(chat),
            chat_unavailable: None,
        };
    }
    unavailable(Conn::Connecting)
}

fn unavailable(conn: Conn) -> Sources {
    let reason = conn.detail();
    Sources {
        fetch: Source::Unavailable(conn),
        demo: None,
        chat: None,
        chat_unavailable: reason,
    }
}

fn gateway_source(result: Result<Option<ZeroClawConfig>, AuthError>) -> Sources {
    match result {
        Ok(Some(cfg)) => {
            let backend = ZeroClawBackend::new(cfg);
            Sources {
                chat: Some(Arc::new(ZeroClawBackend::new(backend.config().clone()))),
                fetch: Source::Gateway(Box::new(backend)),
                demo: None,
                chat_unavailable: None,
            }
        }
        Ok(None) => unavailable(Conn::NoToken),
        Err(AuthError::Store(e)) => unavailable(Conn::CredentialError(e.to_string())),
        Err(AuthError::Config(e)) => unavailable(Conn::ConfigError(e.to_string())),
    }
}

/// 窓の位置と大きさ（保存した値・`TERACLAW_UI_WINDOW`・既定の順）。
fn window_bounds(settings: &Settings, saved: Option<WindowRect>, cx: &App) -> WindowBounds {
    if let Some((w, h)) = settings.window {
        let b = Bounds::centered(
            None,
            size(px(w.max(MIN_WINDOW.0)), px(h.max(MIN_WINDOW.1))),
            cx,
        );
        return WindowBounds::Windowed(b);
    }
    let displays: Vec<(f32, f32, f32, f32)> = cx
        .displays()
        .iter()
        .map(|d| {
            let b = d.bounds();
            (
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            )
        })
        .collect();
    if let Some(r) = saved.and_then(|r| r.usable(&displays, MIN_WINDOW)) {
        let b = Bounds::new(point(px(r.x), px(r.y)), size(px(r.width), px(r.height)));
        return if r.maximized {
            WindowBounds::Maximized(b)
        } else {
            WindowBounds::Windowed(b)
        };
    }
    WindowBounds::Windowed(Bounds::centered(None, size(px(1200.), px(800.)), cx))
}

/// テーマの組から端末の配色を作る（テーマが無い側は既定の色）。
fn terminal_palettes(pair: &teraclaw_editor::ThemePair) -> terminal_view::TerminalPalettes {
    let mut p = terminal_view::TerminalPalettes::default();
    if let Some(def) = &pair.light {
        p.light = teraclaw_terminal::Palette::from_zed_style(&def.style, &p.light).0;
    }
    if let Some(def) = &pair.dark {
        p.dark = teraclaw_terminal::Palette::from_zed_style(&def.style, &p.dark).0;
    }
    p
}

/// 横断管理の画面を開く。
pub fn run(started: Instant) {
    let settings = Settings::from_env();
    if settings.no_app_nap {
        crate::app_nap::disable();
    }
    // 設定フォルダと保存した状態は、窓を開く前に読む（小さな JSON。UI の描画が始まる前）
    let dir: Option<PathBuf> = match config_dir() {
        Ok(d) => Some(d),
        Err(e) => {
            eprintln!("teraclaw: {e}");
            None
        }
    };
    let (ui_state, warn) = dir
        .as_deref()
        .map(UiState::load_or_default)
        .unwrap_or_else(|| (UiState::default(), None));
    if let Some(w) = warn {
        eprintln!("teraclaw: {w}");
    }
    let auth = (!settings.demo).then(GatewayAuth::from_env);
    let sources = source(&settings);
    let stores = Stores::load(dir.clone(), sources.demo.as_ref(), &settings);
    // エディタのテーマ（S4c）: 小さな JSON を窓を開く前に読む（ui-state と同じ扱い）
    let theme_pair = dir
        .as_deref()
        .map_or_else(teraclaw_editor::ThemePair::default, |d| {
            teraclaw_editor::theme::resolve_pair(
                &stores.editor.theme_files(d),
                &stores.editor.theme,
            )
        });
    let chat_backend = sources.chat;
    let chat_unavailable = sources.chat_unavailable;
    let source = sources.fetch;

    gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // 共有クレートの初期化（S4f）: MATLAB の色分け（S4e。Kit に無い言語）と、エディタ・差分の
            // タブのキーの割り当て
            teraclaw_editor_ui::init(cx);
            let mut theme_warnings = editor_theme::install(&theme_pair, cx);
            // 端末の配色（S4d）: 同じテーマの `terminal.ansi.*`。無いキーは既定の色
            cx.set_global(terminal_palettes(&theme_pair));
            theme_warnings.extend(theme_pair.warnings.iter().cloned());
            bind_keys(cx);
            set_menus(cx);
            cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let worker = data::start(source);
            let bounds = window_bounds(&settings, ui_state.window, cx);
            let focus = !settings.background;
            let options = WindowOptions {
                window_bounds: Some(bounds),
                window_min_size: Some(size(px(MIN_WINDOW.0), px(MIN_WINDOW.1))),
                // 標準のタイトルバー（透明にしない）。ツールバーをタイトルバーに置かないので、
                // 連打で窓が拡大する問題（透明タイトルバーの誤ズーム）は起きない
                titlebar: Some(TitlebarOptions {
                    title: Some("teraclaw".into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                focus,
                ..Default::default()
            };
            let appearance = settings.appearance;
            let settings2 = settings.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                match appearance {
                    Some(Appearance::Light) => Theme::change(ThemeMode::Light, Some(window), cx),
                    Some(Appearance::Dark) => Theme::change(ThemeMode::Dark, Some(window), cx),
                    None => Theme::sync_system_appearance(Some(window), cx),
                }
                if settings2.files.log {
                    eprintln!(
                        "TERACLAW_STAT editor_theme when=start {}",
                        editor_theme::describe(cx)
                    );
                }
                let ws = cx.new(|cx| {
                    Workspace::new(
                        settings2,
                        stores,
                        ui_state,
                        worker,
                        (chat_backend, chat_unavailable),
                        started,
                        theme_warnings,
                        window,
                        cx,
                    )
                });
                // 起動直後からキー操作とメニューが効くよう、最初の描画の後で一覧にフォーカスを置く
                let list_focus = ws.read(cx).list_focus.clone();
                let ws_for_start = ws.clone();
                window.defer(cx, move |window, cx| {
                    window.focus(&list_focus, cx);
                    ws_for_start.update(cx, |ws, cx| ws.start_gateway_auth(auth, window, cx));
                });
                ws
            })
            .detach_and_log_err(cx);
            if focus {
                cx.activate(true);
            }
        });
}
