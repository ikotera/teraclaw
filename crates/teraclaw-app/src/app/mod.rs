//! 横断管理の画面（S2）: 窓の枠（A〜G）、A オーバービュー、B セッション管理、G ステータスバー。
//! C〜F は枠だけ（中身は S3・S4）。
//!
//! 構成: [`settings`]（環境変数）、[`workspace`]（窓全体の状態・データ・境界のドラッグ・操作）、
//! [`sessions`]（B の描画）、[`chrome`]（A・G・C〜F の枠・状態の印）。

pub mod chrome;
pub mod sessions;
pub mod settings;
pub mod workspace;

use std::path::PathBuf;
use std::time::Instant;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;

use teraclaw_core::listing::ListFacet;
use teraclaw_core::project::config_dir;
use teraclaw_core::ui_state::{UiState, WindowRect};
use teraclaw_zeroclaw::ZeroClawConfig;

use crate::data::{self, Conn, Source};
use crate::demo::DemoBackend;
use settings::{Appearance, Settings};
use workspace::{Stores, Workspace};

actions!(
    teraclaw,
    [
        Quit,
        CloseWindow,
        MinimizeWindow,
        ZoomWindow,
        About,
        Refresh,
        FocusSearch,
        FocusList,
        SelectNext,
        SelectPrev,
        ToggleSort,
        SortUpdated,
        SortProject,
        Undo,
        ToggleArchive,
        CopySessionId,
        Unassign,
    ]
);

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
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-r", Refresh, Some("Workspace")),
        KeyBinding::new("cmd-f", FocusSearch, Some("Workspace")),
        KeyBinding::new("cmd-z", Undo, Some("SessionList")),
        KeyBinding::new("down", SelectNext, Some("SessionList")),
        KeyBinding::new("up", SelectPrev, Some("SessionList")),
        // 検索欄から一覧へ戻る
        KeyBinding::new("escape", FocusList, Some("SearchBox")),
    ]);
}

fn set_menus(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "teraclaw".into(),
            items: vec![
                MenuItem::action("About teraclaw", About),
                MenuItem::separator(),
                MenuItem::action("Quit teraclaw", Quit),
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
                MenuItem::separator(),
                MenuItem::action("Sort by Updated", SortUpdated),
                MenuItem::action("Sort by Project", SortProject),
            ],
            disabled: false,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", MinimizeWindow),
                MenuItem::action("Zoom", ZoomWindow),
                MenuItem::separator(),
                MenuItem::action("Close", CloseWindow),
            ],
            disabled: false,
        },
    ]);
}

/// 取得の元を決める（トークンは環境変数から読み、保存しない）。
fn source(settings: &Settings) -> (Source, Option<DemoBackend>) {
    if settings.demo {
        let d = DemoBackend::new(settings.demo_quota);
        // 偽のバックエンドの複製（プロジェクトの割り当ての元）を UI 側にも持つ
        let for_ui = DemoBackend::new(settings.demo_quota);
        return (Source::Demo(d), Some(for_ui));
    }
    match ZeroClawConfig::from_env() {
        Ok(cfg) => (
            Source::Gateway(Box::new(teraclaw_zeroclaw::ZeroClawBackend::new(cfg))),
            None,
        ),
        Err(e) => {
            let has_token = std::env::var(teraclaw_zeroclaw::config::TOKEN_ENV)
                .is_ok_and(|t| !t.trim().is_empty());
            let conn = if has_token {
                Conn::ConfigError(e.to_string())
            } else {
                Conn::NoToken
            };
            (Source::Unavailable(conn), None)
        }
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
    let (source, demo) = source(&settings);
    let stores = Stores::load(dir.clone(), demo.as_ref(), &settings);

    gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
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
                let ws = cx.new(|cx| {
                    Workspace::new(settings2, stores, ui_state, worker, started, window, cx)
                });
                // 起動直後からキー操作とメニューが効くよう、最初の描画の後で一覧にフォーカスを置く
                let list_focus = ws.read(cx).list_focus.clone();
                window.defer(cx, move |window, cx| window.focus(&list_focus, cx));
                ws
            })
            .detach_and_log_err(cx);
            if focus {
                cx.activate(true);
            }
        });
}
