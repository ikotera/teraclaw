//! 窓全体（[`Workspace`]）: データの受け取り、一覧の組み立て、選択、割り当て・アーカイブ・取り消し、
//! 境界のドラッグ、状態の保存、計測。描画は区画ごとに `sessions.rs`・`chrome.rs` に分けた。

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_core::aggregate::{SessionRow, SortOrder, build_rows};
use teraclaw_core::archive::{ArchiveStore, SessionKey};
use teraclaw_core::edit::{EditJournal, SessionEdit, Touched};
use teraclaw_core::listing::{ListFacet, ListItem, ListQuery, ListView, build_list};
use teraclaw_core::model::SessionId;
use teraclaw_core::project::ProjectStore;
use teraclaw_core::state::SessionState;
use teraclaw_core::ui_state::SavedTab;
use teraclaw_core::ui_state::{Boundary, PaneLayout, ResolvedLayout, UiState, WindowRect};
use teraclaw_core::{Backend, Timestamp};

use super::chat::{ChatEvent, ChatPanel};
use super::chrome::{self, STATUS_H, TAB_H};
use super::editor::{EditorEvent, EditorPanel, InitialEdit, Resolve, resolve_spec};
use super::editor_theme::{self, EditorStyle};
use super::file_finder::{FileFinder, FinderEvent};
use super::files::{FilesEvent, FilesPanel};
use super::settings::Settings;
use super::terminal_panel::{TerminalPanel, TerminalPanelEvent};
use super::watcher::FsWatch;
use super::{
    About, AssignProject, CloseTab, CloseWindow, CopySessionId, FocusList, FocusSearch,
    MinimizeWindow, NewChat, NextApproval, OpenFolder, OpenSelected, PairWithGateway, Refresh,
    RevertLastSave, Save, SelectNext, SelectPrev, SetFacet, ShowProjectInFiles, SortProject,
    SortUpdated, ToggleArchive, ToggleHiddenFiles, ToggleSort, Unassign, Undo, ZoomWindow,
};
use super::{FindFile, NewTerminal, ToggleMarkdownPreview};
use crate::data::{Command, Snapshot, Worker};
use crate::demo::DemoBackend;
use crate::stats::{self, FrameStats};

/// 一覧の1行の高さ。
pub const ROW_H: f32 = 44.0;

/// プロジェクト・アーカイブの保管庫。
pub struct Stores {
    pub dir: Option<PathBuf>,
    pub projects: ProjectStore,
    pub archive: ArchiveStore,
    /// 書き込んでよいか（デモ・読み込みの失敗では書かない）。
    pub persist_projects: bool,
    pub persist_archive: bool,
    pub warnings: Vec<String>,
    /// エディタの設定（`settings.json` の `editor`。S4c）。
    pub editor: teraclaw_editor::EditorConfig,
    /// 言語サーバーの設定（`settings.json` の `lsp`。S4e）。
    pub lsp: teraclaw_lsp::LspConfig,
}

/// `settings.json` の `lsp` の節を読む（読めない JSON はエディタの設定の側が知らせるので、ここは既定）。
fn load_lsp_config(dir: &Path) -> teraclaw_lsp::LspConfig {
    std::fs::read_to_string(dir.join(teraclaw_editor::config::SETTINGS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .map(|v| teraclaw_lsp::LspConfig::from_settings(&v))
        .unwrap_or_default()
}

impl Stores {
    /// 読み込む（窓を開く前に呼ぶ）。デモではデモの割り当てを使い、何も保存しない。
    pub fn load(dir: Option<PathBuf>, demo: Option<&DemoBackend>, settings: &Settings) -> Self {
        let nowhere = Path::new("/nonexistent-teraclaw");
        let base = dir.clone().unwrap_or_else(|| nowhere.to_path_buf());
        let editor = dir
            .as_deref()
            .map(teraclaw_editor::EditorConfig::load)
            .unwrap_or_default();
        let lsp = dir.as_deref().map(load_lsp_config).unwrap_or_default();
        if let Some(d) = demo {
            let mut archive = ArchiveStore::in_memory();
            if settings.demo_archived > 0
                && let Ok(list) = d.list_sessions()
            {
                for s in list.iter().take(settings.demo_archived) {
                    archive.set_archived(&SessionKey::of(s), true);
                }
            }
            return Self {
                dir,
                projects: d.project_store(nowhere),
                archive,
                persist_projects: false,
                persist_archive: false,
                warnings: Vec::new(),
                editor,
                lsp,
            };
        }
        let mut warnings = Vec::new();
        let (projects, persist_projects) = match ProjectStore::open(&base) {
            Ok(p) => (p, dir.is_some()),
            Err(e) => {
                warnings.push(e.to_string());
                (ProjectStore::empty(&base), false)
            }
        };
        let (archive, persist_archive) = match ArchiveStore::open(&base) {
            Ok(a) => (a, dir.is_some()),
            Err(e) => {
                warnings.push(e.to_string());
                (ArchiveStore::in_memory(), false)
            }
        };
        for w in &warnings {
            eprintln!("teraclaw: {w}(not saved for this run)");
        }
        Self {
            dir,
            projects,
            archive,
            persist_projects,
            persist_archive,
            warnings,
            editor,
            lsp,
        }
    }
}

/// 境界のドラッグの途中の状態。
struct Drag {
    boundary: Boundary,
    start: Point<Pixels>,
    layout: PaneLayout,
    resolved: ResolvedLayout,
}

/// 自動スクロールの計測（`TERACLAW_UI_AUTOSCROLL`）。
#[derive(Default)]
struct Measure {
    running: Option<Instant>,
    frames: FrameStats,
    render_started: Rc<Cell<Option<Instant>>>,
    work_ms: Rc<RefCell<Vec<f64>>>,
    first_render_done: bool,
}

pub struct Workspace {
    pub(super) settings: Settings,
    pub(super) focus: FocusHandle,
    pub list_focus: FocusHandle,
    pub(super) search: Entity<InputState>,
    pub(super) list_scroll: UniformListScrollHandle,
    // データ
    pub(super) snapshot: Option<Snapshot>,
    pub(super) rows: Rc<Vec<SessionRow>>,
    archived: Vec<bool>,
    pub(super) view: Rc<ListView>,
    pub(super) query: ListQuery,
    pub(super) selected: Option<SessionKey>,
    pub(super) selected_pos: Option<usize>,
    context_target: Option<SessionKey>,
    initial_select: Option<usize>,
    pub(super) now: Timestamp,
    // 保管庫と取り消し
    pub(super) stores: Stores,
    journal: EditJournal,
    // 画面
    pub(super) ui: UiState,
    drag: Option<Drag>,
    pub(super) notice: Option<SharedString>,
    notice_task: Option<Task<()>>,
    ui_save_task: Option<Task<()>>,
    commands: mpsc::Sender<Command>,
    snapshot_task: Task<()>,
    pub(super) auth: Option<teraclaw_zeroclaw::config::GatewayAuth>,
    pub(super) auth_busy: bool,

    measure: Measure,
    main_started: Instant,
    /// C チャット。
    pub chat: Entity<ChatPanel>,
    /// F の Files（S4a）。
    pub files: Entity<FilesPanel>,
    /// D のエディタ（S4a）。
    pub editor: Entity<EditorPanel>,
    /// E ターミナル（S4d）。
    pub terminal: Entity<TerminalPanel>,
    /// 起動時の指定（`TERACLAW_UI_OPEN` など）を当てたか。
    initial_chat_done: bool,
    /// 一覧が届いたので、次の描画で起動時の指定を当てる。
    pending_initial_chat: bool,
    /// 承認待ちのまま閉じる・終了することを利用者が確かめたか。
    close_confirmed: bool,
    /// 範囲を絞ったファイルの監視（S4b）。
    pub(super) watch: FsWatch,
    /// ⌘P（S4c）。
    finder: Option<(Entity<FileFinder>, Subscription)>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

fn stat(line: &str) {
    eprintln!("TERACLAW_STAT {line}");
}

fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn rect_of(bounds: WindowBounds) -> WindowRect {
    let (b, maximized) = match bounds {
        WindowBounds::Windowed(b) => (b, false),
        WindowBounds::Maximized(b) => (b, true),
        WindowBounds::Fullscreen(b) => (b, false),
    };
    WindowRect {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        width: f32::from(b.size.width),
        height: f32::from(b.size.height),
        maximized,
    }
}

impl Workspace {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        settings: Settings,
        stores: Stores,
        mut ui: UiState,
        worker: Worker,
        chat_src: (Option<Arc<dyn Backend>>, Option<String>),
        main_started: Instant,
        theme_warnings: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        ui.layout = settings.apply_layout(ui.layout);
        // 窓を動かさずに終えても位置と大きさを保存できるよう、開いた時点の値を持つ
        ui.window = Some(rect_of(window.window_bounds()));
        if let Some(sort) = settings.sort {
            ui.sort = sort;
        }
        let query = ListQuery {
            facet: settings.facet.unwrap_or(ListFacet::All),
            sort: ui.sort,
            text: settings.query.clone().unwrap_or_default(),
            include_empty: false,
        };
        let initial_text = query.text.clone();
        let search = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("Search");
            if !initial_text.is_empty() {
                s.set_value(initial_text, window, cx);
            }
            s
        });
        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &search,
            window,
            |this, state, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    if text != this.query.text {
                        this.query.text = text;
                        this.rebuild_view();
                        this.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    window.focus(&this.list_focus, cx);
                    if this.selected_pos.is_none() {
                        this.move_selection(1, cx);
                    }
                }
                _ => {}
            },
        ));
        // 窓が前面か裏かで取り直しの間隔を変える（開いた時点では裏。前面になれば知らせが来る）
        let force_fg = settings.fetch_foreground;
        let _ = worker
            .commands
            .send(Command::Foreground(window.is_window_active() || force_fg));
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active() || this.settings.fetch_foreground;
            let _ = this.commands.send(Command::Foreground(active));
            // 監視のまとめる間隔と Git の取り直しの間隔（裏では落とす）。前面に戻ったら Git を取り直す
            this.watch_set_foreground(window.is_window_active());
            if window.is_window_active() {
                this.refresh_git_on_activate(cx);
            }
            cx.notify();
        }));
        // OS の外観（ライト・ダーク）に従う（固定していなければ）
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            if this.settings.appearance.is_none() {
                Theme::sync_system_appearance(Some(window), cx);
            }
        }));
        subs.push(cx.observe_window_bounds(window, |this, window, _| {
            this.ui.window = Some(rect_of(window.window_bounds()));
        }));
        subs.push(cx.on_app_quit(|this, cx| {
            this.save_ui_state_now(cx);
            // 言語サーバーを止める（shutdown → exit。残ったものはプロセスグループごと止める）
            if let Some(hub) = this.editor.read(cx).lsp().cloned() {
                hub.update(cx, |h, _| h.shutdown());
            }
            async {}
        }));
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let bounds = rect_of(window.window_bounds());
            // 承認待ちの会話があれば、確認してから閉じる（閉じると gateway が拒否する）
            let ask = entity
                .update(cx, |this, cx| {
                    !this.close_confirmed && this.needs_close_confirm(cx)
                })
                .unwrap_or(false);
            if ask {
                let _ = entity.update(cx, |this, cx| this.confirm_close(false, window, cx));
                return false;
            }
            let _ = entity.update(cx, |this, cx| {
                this.ui.window = Some(bounds);
                this.save_ui_state_now(cx);
            });
            true
        });

        // C チャット（保存したタブは履歴だけ読み、表示したときに接続する）
        let (chat_backend, chat_unavailable) = chat_src;
        let chat_settings = settings.chat.clone();
        let chat =
            cx.new(|cx| ChatPanel::new(chat_backend, chat_unavailable, chat_settings, window, cx));
        chat.update(cx, |c, _| {
            c.set_projects(stores.projects.projects().to_vec())
        });
        subs.push(
            cx.subscribe_in(&chat, window, |this, _, ev: &ChatEvent, window, cx| {
                this.on_chat_event(ev, window, cx)
            }),
        );
        if settings.chat.restore_tabs && settings.chat.open.is_empty() && !settings.chat.new_chat {
            let saved = ui.chat_tabs.clone();
            let active = ui.active_tab;
            Self::restore_tabs(&chat, &stores, &saved, active, window, cx);
        }

        // F の Files と D のエディタ（S4a）
        let fs = settings.files.clone();
        let files = cx.new(|cx| {
            FilesPanel::new(fs.hide || ui.files.hide_dimmed, fs.git_mode, fs.git_log, cx)
        });
        let history = stores
            .dir
            .as_deref()
            .map(teraclaw_editor::History::in_config_dir);
        let auto_resolve = fs
            .resolve
            .as_deref()
            .and_then(Resolve::parse)
            .map(|r| (r, fs.resolve_after));
        let initial_edit =
            (fs.editor_cursor.is_some() || fs.editor_insert.is_some()).then(|| InitialEdit {
                cursor: fs.editor_cursor,
                insert: fs.editor_insert.clone(),
            });
        let editor =
            cx.new(|cx| EditorPanel::new(history, fs.log, auto_resolve, initial_edit, window, cx));
        editor.update(cx, |e, _| {
            e.set_git_log(fs.git_log);
            e.configure(
                EditorStyle::from_config(&stores.editor),
                stores.editor.autosave,
            );
        });
        // 言語サーバー（S4e）: 最初にその言語のファイルを開いたときに起動する（ここでは何も起動しない）
        let mut lsp_config = stores.lsp.clone();
        if settings.lsp_off {
            lsp_config.enabled = false;
        }
        let lsp_hub =
            cx.new(|cx| super::lsp_bridge::LspHub::new(lsp_config, None, fs.log, true, cx));
        editor.update(cx, |e, cx| e.set_lsp(lsp_hub.clone(), cx));
        // 木のファイル操作（S4c）: ゴミ箱（試験は TERACLAW_TRASH_DIR のフォルダ）と記録の場所
        let trash: Arc<dyn teraclaw_files::ops::Trash> = match &fs.trash_dir {
            Some(d) => Arc::new(teraclaw_files::ops::FolderTrash {
                dir: PathBuf::from(d),
            }),
            None => Arc::new(teraclaw_mac::SystemTrash),
        };
        let journal = stores
            .dir
            .as_deref()
            .map(teraclaw_files::ops::Journal::in_config_dir);
        files.update(cx, |f, cx| f.configure_ops(trash, journal, fs.log, cx));
        if fs.log {
            stat(&format!(
                "editor_config source={:?} autosave={} theme_files={} warnings={}",
                stores.editor.source,
                stores.editor.autosave.label(),
                stores.editor.theme_files.len(),
                stores.editor.warnings.len() + theme_warnings.len()
            ));
        }
        subs.push(
            cx.subscribe_in(&files, window, |this, _, ev: &FilesEvent, window, cx| {
                this.on_files_event(ev, window, cx)
            }),
        );
        subs.push(cx.subscribe_in(
            &editor,
            window,
            |this, _, ev: &EditorEvent, _, cx| match ev {
                EditorEvent::TabsChanged => {
                    this.save_ui_state_later(cx);
                    this.schedule_watch_update(cx);
                    // 保存していない変更のあるファイルはゴミ箱に入れない（S4c）
                    let dirty = this.editor.read(cx).dirty_paths();
                    this.files.update(cx, |f, _| f.set_dirty_paths(dirty));
                }
                EditorEvent::Notice(n) => this.set_notice(n.clone(), cx),
                EditorEvent::FileWritten(p) => this.on_file_written(p.clone(), cx),
            },
        ));
        // 開いたファイルのカーソル・状態を G に出す
        subs.push(cx.observe(&editor, |_, _, cx| cx.notify()));
        Self::restore_files_and_editor(&fs, &ui, &files, &editor, window, cx);

        // E ターミナル（S4d）。起動時にはシェルを起動しない（開いたときだけ子のプロセスを持つ）
        let term_shell = settings
            .terminal
            .shell
            .as_deref()
            .and_then(teraclaw_terminal::ShellSpec::parse);
        let terminal = cx.new(|cx| TerminalPanel::new(term_shell, cx));
        subs.push(cx.subscribe_in(
            &terminal,
            window,
            |this, _, ev: &TerminalPanelEvent, window, cx| match ev {
                TerminalPanelEvent::NewRequested => this.open_terminal(window, cx),
            },
        ));

        let mut tasks = Vec::new();
        Self::schedule_diff_automation(&fs, &files, &editor, &mut tasks, window, cx);
        let snapshot_task = Self::receive_snapshots(worker.snapshots, cx);
        // 相対時刻（「3分前」）を 1 分ごとに描き直す
        tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        this.now = Timestamp::now();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        if let Some(q) = settings.quit_secs {
            tasks.push(cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(q.max(0.0)))
                    .await;
                cx.update(|cx| cx.quit());
            }));
        }
        if let Some(after) = settings.autoscroll_after {
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(after.max(0.0)))
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    stat(&format!(
                        "autoscroll_start window_active={} rows={}",
                        window.is_window_active(),
                        this.view.items.len()
                    ));
                    this.measure.running = Some(Instant::now());
                    cx.notify();
                });
            }));
        }
        Self::schedule_editor_automation(&fs, &mut tasks, window, cx);
        Self::schedule_s4c_automation(&fs, &mut tasks, window, cx);
        Self::schedule_terminal_automation(&settings, &mut tasks, window, cx);
        for w in stores
            .warnings
            .iter()
            .chain(&stores.editor.warnings)
            .chain(&stores.lsp.warnings)
            .chain(&theme_warnings)
        {
            eprintln!("teraclaw: {w}");
        }
        let notice = stores
            .warnings
            .first()
            .map(|w| SharedString::from(format!("Cannot read settings: {w}")))
            .or_else(|| {
                stores
                    .editor
                    .warnings
                    .first()
                    .or(stores.lsp.warnings.first())
                    .or(theme_warnings.first())
                    .map(|w| SharedString::from(w.clone()))
            });

        Self {
            initial_select: settings.select,
            settings,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle(),
            search,
            list_scroll: UniformListScrollHandle::new(),
            snapshot: None,
            rows: Rc::new(Vec::new()),
            archived: Vec::new(),
            view: Rc::new(ListView::default()),
            query,
            selected: None,
            selected_pos: None,
            context_target: None,
            now: Timestamp::now(),
            stores,
            journal: EditJournal::new(),
            ui,
            drag: None,
            notice,
            notice_task: None,
            ui_save_task: None,
            commands: worker.commands,
            snapshot_task,
            auth: None,
            auth_busy: false,
            measure: Measure::default(),
            main_started,
            chat,
            files,
            editor,
            terminal,
            initial_chat_done: false,
            pending_initial_chat: false,
            close_confirmed: false,
            watch: if fs.watch {
                FsWatch::start(fs.git_log, window, cx)
            } else {
                FsWatch::disabled(fs.git_log)
            },
            finder: None,
            _subs: subs,
            _tasks: tasks,
        }
    }

    // ---- データ ----

    fn receive_snapshots(
        snapshots: smol::channel::Receiver<Snapshot>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Ok(snap) = snapshots.recv().await {
                if this
                    .update(cx, |this, cx| this.apply_snapshot(snap, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    pub(super) fn install_gateway(
        &mut self,
        source: super::Sources,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worker = crate::data::start(source.fetch);
        let _ = worker.commands.send(Command::Foreground(
            window.is_window_active() || self.settings.fetch_foreground,
        ));
        self.commands = worker.commands;
        self.snapshot_task = Self::receive_snapshots(worker.snapshots, cx);
        self.snapshot = None;
        self.rows = Rc::new(Vec::new());
        self.recompute_archived();
        self.chat.update(cx, |chat, cx| {
            chat.replace_gateway(source.chat, source.chat_unavailable, cx)
        });
        if self.settings.chat.restore_tabs
            && self.settings.chat.open.is_empty()
            && !self.settings.chat.new_chat
        {
            let saved = self.ui.chat_tabs.clone();
            Self::restore_tabs(
                &self.chat,
                &self.stores,
                &saved,
                self.ui.active_tab,
                window,
                cx,
            );
        }
        cx.notify();
    }

    fn apply_snapshot(&mut self, snap: Snapshot, cx: &mut Context<Self>) {
        let rows_changed = match &self.snapshot {
            None => true,
            Some(old) => {
                !std::sync::Arc::ptr_eq(&old.sessions, &snap.sessions)
                    || old.running != snap.running
                    || !std::sync::Arc::ptr_eq(&old.live, &snap.live)
            }
        };
        self.chat
            .update(cx, |chat, cx| chat.set_gateway_status(&snap.conn, cx));
        self.snapshot = Some(snap);
        self.now = Timestamp::now();
        if let Some(agents) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.info.as_ref())
            .map(|i| i.agents.clone())
        {
            self.chat.update(cx, |c, cx| c.set_agents(agents, cx));
        }
        if rows_changed {
            let started = Instant::now();
            self.rebuild_rows(cx);
            if self.settings.measure {
                stat(&format!(
                    "rebuild rows={} ms={:.2}",
                    self.rows.len(),
                    started.elapsed().as_secs_f64() * 1000.0
                ));
            }
            if let Some(n) = self.initial_select.take() {
                self.select_nth_row(n);
            } else if self.selected.is_none()
                && self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| !s.sessions.is_empty())
            {
                // Mail と同じく、最初は先頭の行を選ぶ
                self.select_nth_row(0);
            }
            self.sync_chat_rows(cx);
            self.pending_initial_chat = true;
        }
        cx.notify();
    }

    fn rebuild_rows(&mut self, cx: &App) {
        let Some(s) = &self.snapshot else {
            return;
        };
        // このアプリが接続している会話の状態（承認待ち・エラー・完了・止めた）は、一覧の取得結果
        // （待機／動作中しか分からない）より優先する
        let chat_live = self.chat.read(cx).live_states();
        let live = if chat_live.is_empty() {
            s.live.clone()
        } else {
            let mut m = (*s.live).clone();
            m.extend(chat_live);
            Arc::new(m)
        };
        let rows = build_rows(
            (*s.sessions).clone(),
            s.running.as_deref(),
            &live,
            &self.stores.projects,
        );
        self.rows = Rc::new(rows);
        self.recompute_archived();
    }

    fn recompute_archived(&mut self) {
        self.archived = self
            .rows
            .iter()
            .map(|r| self.stores.archive.is_archived(&SessionKey::of(&r.session)))
            .collect();
        self.rebuild_view();
    }

    pub(super) fn rebuild_view(&mut self) {
        self.view = Rc::new(build_list(&self.rows, &self.archived, &self.query));
        self.refresh_selected_pos();
    }

    fn refresh_selected_pos(&mut self) {
        self.selected_pos = self.selected.as_ref().and_then(|key| {
            self.view.items.iter().position(|it| match it {
                ListItem::Row(i) => self.rows.get(*i).is_some_and(|r| {
                    r.session.backend == key.backend && r.session.id.as_str() == key.session_id
                }),
                ListItem::Header { .. } => false,
            })
        });
    }

    /// 一覧の位置 → 行。
    pub(super) fn row_at(&self, pos: usize) -> Option<&SessionRow> {
        match self.view.items.get(pos)? {
            ListItem::Row(i) => self.rows.get(*i),
            ListItem::Header { .. } => None,
        }
    }

    pub(super) fn is_archived_row(&self, row_index: usize) -> bool {
        self.archived.get(row_index).copied().unwrap_or(false)
    }

    pub(super) fn selected_row(&self) -> Option<&SessionRow> {
        self.selected_pos.and_then(|p| self.row_at(p))
    }

    fn select_nth_row(&mut self, n: usize) {
        let pos = self
            .view
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| matches!(it, ListItem::Row(_)))
            .nth(n)
            .map(|(p, _)| p);
        if let Some(p) = pos {
            self.select_pos(p);
            self.list_scroll.scroll_to_item(p, ScrollStrategy::Center);
        }
    }

    pub(super) fn select_pos(&mut self, pos: usize) {
        if let Some(row) = self.row_at(pos) {
            self.selected = Some(SessionKey::of(&row.session));
            self.selected_pos = Some(pos);
        }
    }

    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(p) = self.view.step_row(self.selected_pos, step) {
            self.select_pos(p);
            self.list_scroll.scroll_to_item(p, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    // ---- 変更（割り当て・アーカイブ）と取り消し ----

    fn target(&self) -> Option<SessionKey> {
        self.context_target
            .clone()
            .or_else(|| self.selected.clone())
    }

    fn apply_edit(&mut self, edit: SessionEdit, cx: &mut Context<Self>) {
        let label = edit.label();
        let result = self
            .journal
            .apply(edit, &mut self.stores.projects, &mut self.stores.archive);
        match result {
            Ok(Some(touched)) => {
                self.after_edit(touched, cx);
                self.set_notice(format!("{label} done (⌘Z to undo)"), cx);
            }
            Ok(None) => {}
            Err(e) => self.set_notice(format!("{label} failed: {e}"), cx),
        }
    }

    fn after_edit(&mut self, touched: Touched, cx: &mut Context<Self>) {
        if touched.projects {
            self.rebuild_rows(cx);
            let projects = self.stores.projects.projects().to_vec();
            self.chat.update(cx, |c, _| c.set_projects(projects));
            if self.stores.persist_projects {
                let store = self.stores.projects.clone();
                self.save_in_background(move || store.save().map_err(|e| e.to_string()), cx);
            }
        }
        if touched.archive {
            self.recompute_archived();
            if self.stores.persist_archive {
                let store = self.stores.archive.clone();
                self.save_in_background(move || store.save().map_err(|e| e.to_string()), cx);
            }
        }
        cx.notify();
    }

    /// ファイルへの書き込みを UI のスレッドの外で行い、失敗したら G に出す。
    fn save_in_background(
        &mut self,
        f: impl FnOnce() -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = cx.background_executor().spawn(async move { f() });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.set_notice(format!("Save failed: {e}"), cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn set_notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.notice = Some(text.into());
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- 画面の状態の保存 ----

    /// 開いているタブを ui-state に写す。
    fn capture_tabs(&mut self, cx: &App) {
        self.ui.files = self.files.read(cx).saved();
        // 共有クレートのタブの並びを、ui-state の形（teraclaw-core）に写す（S4f）
        let open = self.editor.read(cx).saved();
        self.ui.editor = teraclaw_core::ui_state::SavedEditor {
            tabs: open
                .tabs
                .into_iter()
                .map(|t| teraclaw_core::ui_state::SavedEditorTab {
                    path: t.path,
                    preview: t.preview,
                })
                .collect(),
            active: open.active,
        };
        if !self.chat.read(cx).has_backend() {
            return;
        }
        let (tabs, active): (Vec<SavedTab>, Option<usize>) = self.chat.read(cx).saved_tabs();
        self.ui.chat_tabs = tabs;
        self.ui.active_tab = active;
    }

    fn save_ui_state_now(&mut self, cx: &App) {
        let Some(dir) = self.stores.dir.clone() else {
            return;
        };
        self.ui.sort = self.query.sort;
        self.capture_tabs(cx);
        if let Err(e) = self.ui.save(&dir) {
            eprintln!("teraclaw: cannot save window state: {e}");
        }
    }

    /// 画面の状態を少し待ってから保存する（続けて変わったときは最後の 1 回だけ書く）。
    fn save_ui_state_later(&mut self, cx: &mut Context<Self>) {
        if self.stores.dir.is_none() {
            return;
        }
        self.ui_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(dir) = this.stores.dir.clone() else {
                    return;
                };
                this.ui.sort = this.query.sort;
                this.capture_tabs(cx);
                let state = this.ui.clone();
                this.save_in_background(move || state.save(&dir).map_err(|e| e.to_string()), cx);
            });
        }));
    }

    // ---- 操作（アクション） ----

    fn on_refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        let _ = self.commands.send(Command::Refresh);
        // F の Git も取り直す（監視の外の変更を拾う）
        self.files
            .update(cx, |f, cx| f.refresh_active_git("refresh", cx));
        self.set_notice("Refreshing…".into(), cx);
    }

    fn on_focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.focus(window, cx));
    }

    fn on_focus_list(&mut self, _: &FocusList, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.list_focus, cx);
    }

    fn on_select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(1, cx);
    }

    fn on_select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(-1, cx);
    }

    pub(super) fn set_sort(&mut self, sort: SortOrder, cx: &mut Context<Self>) {
        if self.query.sort != sort {
            self.query.sort = sort;
            self.rebuild_view();
            if let Some(p) = self.selected_pos {
                self.list_scroll.scroll_to_item(p, ScrollStrategy::Center);
            }
            self.save_ui_state_later(cx);
            cx.notify();
        }
    }

    pub(super) fn on_toggle_sort(
        &mut self,
        _: &ToggleSort,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = match self.query.sort {
            SortOrder::Updated => SortOrder::Project,
            SortOrder::Project => SortOrder::Updated,
        };
        self.set_sort(next, cx);
    }

    fn on_sort_updated(&mut self, _: &SortUpdated, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sort(SortOrder::Updated, cx);
    }

    fn on_sort_project(&mut self, _: &SortProject, _: &mut Window, cx: &mut Context<Self>) {
        self.set_sort(SortOrder::Project, cx);
    }

    pub(super) fn set_facet(&mut self, f: &SetFacet, _: &mut Window, cx: &mut Context<Self>) {
        if self.query.facet != f.facet {
            self.query.facet = f.facet;
            self.rebuild_view();
            self.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        match self
            .journal
            .undo(&mut self.stores.projects, &mut self.stores.archive)
        {
            Ok(Some((edit, touched))) => {
                self.after_edit(touched, cx);
                self.set_notice(format!("Undid {}", edit.label()), cx);
            }
            Ok(None) => self.set_notice("Nothing to undo".into(), cx),
            Err(e) => self.set_notice(format!("Undo failed: {e}"), cx),
        }
    }

    fn on_toggle_archive(&mut self, _: &ToggleArchive, _: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.target() else {
            return;
        };
        let archived = self.stores.archive.is_archived(&key);
        self.apply_edit(
            SessionEdit::Archive {
                key,
                archived: !archived,
            },
            cx,
        );
    }

    fn on_assign(&mut self, a: &AssignProject, _: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.target() else {
            return;
        };
        self.apply_edit(
            SessionEdit::Assign {
                key,
                project: Some(a.project.clone()),
            },
            cx,
        );
    }

    fn on_unassign(&mut self, _: &Unassign, _: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.target() else {
            return;
        };
        self.apply_edit(SessionEdit::Assign { key, project: None }, cx);
    }

    fn on_copy_id(&mut self, _: &CopySessionId, _: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.target() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(key.session_id.clone()));
        self.set_notice(format!("Copied ID: {}", key.session_id), cx);
    }

    fn on_close_window(&mut self, _: &CloseWindow, window: &mut Window, cx: &mut Context<Self>) {
        if !self.close_confirmed && self.needs_close_confirm(cx) {
            self.confirm_close(false, window, cx);
            return;
        }
        self.ui.window = Some(rect_of(window.window_bounds()));
        self.save_ui_state_now(cx);
        window.remove_window();
    }

    /// 承認待ちの会話があるときの、窓を閉じる・終了の確認。
    pub(super) fn confirm_close(
        &mut self,
        quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty = self.editor.read(cx).dirty_count();
        if dirty > 0 {
            self.confirm_unsaved(quit, dirty, window, cx);
            return;
        }
        self.confirm_close_rest(quit, window, cx);
    }

    /// 承認待ちの会話があるときの、窓を閉じる・終了の確認。
    fn confirm_close_approvals(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.chat.read(cx).pending_approvals();
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(if quit { "Quit teraclaw?" } else { "Close the window?" })
                .description(format!(
                    "{n} chat(s) are waiting for approval. Disconnecting makes the gateway deny the pending request(s)."
                ))
                .ok_text(if quit { "Quit" } else { "Close" })
                .cancel_text("Cancel")
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    // 端末でプロセスが動いていれば、続けてその確認を出す（S4d）
                    let _ = this.update(cx, |this, cx| {
                        if this.terminal.read(cx).busy_count(cx) > 0 {
                            this.confirm_close_terminals(quit, window, cx);
                        } else {
                            this.finish_close(quit, window, cx);
                        }
                    });
                    true
                })
        });
    }

    /// 終了（⌘Q）。承認待ちの会話があれば確認する。
    pub(super) fn on_quit(&mut self, _: &super::Quit, window: &mut Window, cx: &mut Context<Self>) {
        if !self.close_confirmed && self.needs_close_confirm(cx) {
            self.confirm_close(true, window, cx);
            return;
        }
        cx.quit();
    }

    // ---- C チャット ----

    fn restore_tabs(
        chat: &Entity<ChatPanel>,
        stores: &Stores,
        saved: &[SavedTab],
        active: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = chat.read(cx).backend_kind().to_owned();
        for (i, tab) in saved.iter().enumerate() {
            if tab.backend != kind {
                continue;
            }
            let project = stores
                .projects
                .project_of(&tab.backend, &tab.session_id)
                .map(str::to_owned);
            let cwd = project
                .as_deref()
                .and_then(|p| stores.projects.project(p))
                .map(|p| p.folder.clone());
            let activate = Some(i) == active;
            chat.update(cx, |c, cx| {
                c.open_session(
                    SessionId::new(tab.session_id.clone()),
                    tab.title.clone(),
                    project,
                    cwd,
                    SessionState::Idle,
                    activate,
                    window,
                    cx,
                )
            });
        }
    }

    /// 一覧の位置の会話を C のタブに開く（承認待ちなら承認のカードへ移る）。
    pub(super) fn open_row(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.row_at(pos) else { return };
        let id = row.session.id.clone();
        let title = row.session.title.clone();
        let project = row.project.clone();
        let state = row.state;
        let cwd = project
            .as_deref()
            .and_then(|p| self.stores.projects.project(p))
            .map(|p| p.folder.clone());
        self.chat.update(cx, |c, cx| {
            c.open_session(
                id.clone(),
                title,
                project,
                cwd.clone(),
                state,
                true,
                window,
                cx,
            );
            c.jump_to_approval(Some(&id), window, cx);
        });
        // 会話のプロジェクトのフォルダを F に出す（読めなければ黙って閉じる）
        if let Some(folder) = cwd {
            self.files
                .update(cx, |f, cx| f.add_folder(folder, true, cx));
        }
    }

    fn on_open_selected(&mut self, _: &OpenSelected, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.selected_pos {
            self.open_row(p, window, cx);
        }
    }

    fn on_new_chat(&mut self, _: &NewChat, window: &mut Window, cx: &mut Context<Self>) {
        // 既定のプロジェクトは、B で選択中の会話のプロジェクト
        let project = self.selected_row().and_then(|r| r.project.clone());
        self.chat
            .update(cx, |c, cx| c.new_chat(project, window, cx));
    }

    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        // ⌘W はフォーカスのある区画のタブを閉じる（エディタ・Files。それ以外は今までどおり C）
        if self.editor.read(cx).contains_focus(window, cx) {
            let closed = self.editor.update(cx, |e, cx| e.close_active(window, cx));
            if closed {
                return;
            }
        } else if self.files.read(cx).focus.contains_focused(window, cx) {
            let closed = self.files.update(cx, |f, cx| f.close_active(cx));
            if closed {
                return;
            }
        } else if self.terminal.read(cx).contains_focus(window, cx) {
            let closed = self.terminal.update(cx, |t, cx| t.close_active(window, cx));
            if closed {
                return;
            }
        }
        let closed = self.chat.update(cx, |c, cx| c.close_active(window, cx));
        if !closed {
            self.on_close_window(&CloseWindow, window, cx);
        }
    }

    fn on_next_approval(&mut self, _: &NextApproval, window: &mut Window, cx: &mut Context<Self>) {
        self.jump_to_next_approval(window, cx);
    }

    /// 承認待ちの会話へ移る。開いたタブに無ければ、一覧の承認待ちの最初の会話を開く。
    pub(super) fn jump_to_next_approval(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let jumped = self
            .chat
            .update(cx, |c, cx| c.jump_to_approval(None, window, cx));
        if jumped {
            return;
        }
        let pos = self.view.items.iter().position(|it| match it {
            ListItem::Row(i) => self
                .rows
                .get(*i)
                .is_some_and(|r| r.state == SessionState::AwaitingApproval),
            ListItem::Header { .. } => false,
        });
        if let Some(p) = pos {
            self.select_pos(p);
            self.list_scroll.scroll_to_item(p, ScrollStrategy::Center);
            self.open_row(p, window, cx);
        }
    }

    fn on_chat_event(&mut self, ev: &ChatEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ChatEvent::LiveChanged => {
                self.rebuild_rows(cx);
                cx.notify();
            }
            ChatEvent::SessionCreated {
                session_id,
                project,
            } => {
                // 新しい会話を、作ったときのプロジェクトに自動で割り当てる（取り消しの記録には入れない）
                if let Some(p) = project {
                    let backend = self.chat.read(cx).backend_kind().to_owned();
                    let key = SessionKey {
                        backend,
                        session_id: session_id.to_string(),
                    };
                    let _ = self
                        .stores
                        .projects
                        .assign(&key.backend, &key.session_id, p);
                    if self.stores.persist_projects {
                        let store = self.stores.projects.clone();
                        self.save_in_background(
                            move || store.save().map_err(|e| e.to_string()),
                            cx,
                        );
                    }
                }
                let _ = self.commands.send(Command::Refresh);
                self.save_ui_state_later(cx);
            }
            ChatEvent::TabsChanged => self.save_ui_state_later(cx),
            ChatEvent::PairWithGateway => self.on_pair_gateway(&PairWithGateway, window, cx),
        }
    }

    /// 一覧の状態と題名をタブに映す。
    fn sync_chat_rows(&mut self, cx: &mut Context<Self>) {
        let map: std::collections::HashMap<String, (SessionState, Option<String>)> = self
            .rows
            .iter()
            .map(|r| (r.session.id.to_string(), (r.state, r.session.title.clone())))
            .collect();
        self.chat.update(cx, |c, cx| {
            c.sync_rows(|id| map.get(id.as_str()).cloned(), cx)
        });
    }

    /// 起動時の指定（`TERACLAW_UI_OPEN`・`TERACLAW_UI_NEW_CHAT`・`TERACLAW_UI_SEND`）を当てる。
    fn apply_initial_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.initial_chat_done || self.rows.is_empty() {
            return;
        }
        self.initial_chat_done = true;
        let chat_settings = self.settings.chat.clone();
        for n in &chat_settings.open {
            let pos = self
                .view
                .items
                .iter()
                .enumerate()
                .filter(|(_, it)| matches!(it, ListItem::Row(_)))
                .nth(*n)
                .map(|(p, _)| p);
            if let Some(p) = pos {
                self.open_row(p, window, cx);
            }
        }
        if chat_settings.new_chat {
            let project = chat_settings
                .new_project
                .clone()
                .or_else(|| self.selected_row().and_then(|r| r.project.clone()));
            self.chat
                .update(cx, |c, cx| c.new_chat(project, window, cx));
        }
        if let Some(i) = chat_settings.active_tab {
            self.chat.update(cx, |c, cx| c.activate(i, window, cx));
        }
        self.chat.update(cx, |c, cx| c.kick_auto_send(cx));
        if let Some(after) = chat_settings.autoscroll_after {
            let chat = self.chat.clone();
            cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(after.max(0.0)))
                    .await;
                chat.update(cx, |c, cx| {
                    stat("autoscroll_start mode=chat");
                    c.start_scroll_measure(cx)
                });
            })
            .detach();
        }
    }

    fn on_minimize(&mut self, _: &MinimizeWindow, window: &mut Window, _: &mut Context<Self>) {
        window.minimize_window();
    }

    fn on_zoom(&mut self, _: &ZoomWindow, window: &mut Window, _: &mut Context<Self>) {
        window.zoom_window();
    }

    fn on_about(&mut self, _: &About, window: &mut Window, cx: &mut Context<Self>) {
        window.open_alert_dialog(cx, |alert, _, _| {
            alert
                .title(format!("teraclaw v{}", teraclaw_core::VERSION))
                .description(
                    "A deck for operating AI agent gateways (a ZeroClaw fork).\nBuilt with Rust (GPUI and GPUI Kit).",
                )
        });
    }

    /// 行の右クリック: 選んでから、OS の標準のメニューを出す。
    pub(super) fn open_context_menu(
        &mut self,
        pos: usize,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.row_at(pos) else {
            return;
        };
        let key = SessionKey::of(&row.session);
        let current = row.project.clone();
        let archived = self.stores.archive.is_archived(&key);
        self.select_pos(pos);
        self.context_target = Some(key);
        window.focus(&self.list_focus, cx);
        cx.notify();

        let mut assign = NativeMenu::new();
        let projects = self.stores.projects.projects();
        if projects.is_empty() {
            assign = assign.menu_with_disabled(
                "No projects (add one with teraclaw-cli projects add)",
                true,
                Box::new(Refresh),
            );
        }
        for p in projects {
            let checked = current.as_deref() == Some(p.name.as_str());
            assign = assign.menu_with_check(
                p.name.clone(),
                checked,
                Box::new(AssignProject {
                    project: p.name.clone(),
                }),
            );
        }
        assign = assign.separator().menu_with_disabled(
            "Unassign",
            current.is_none(),
            Box::new(Unassign),
        );
        let menu = NativeMenu::new()
            .submenu("Assign to Project", assign)
            .menu(
                if archived { "Unarchive" } else { "Archive" },
                Box::new(ToggleArchive),
            )
            .separator()
            .menu_with_disabled(
                "Show Project Folder in Files",
                current.is_none(),
                Box::new(ShowProjectInFiles),
            )
            .separator()
            .menu("Copy ID", Box::new(CopySessionId));
        menu.show(at, window, cx);
    }

    // ---- F の Files と D のエディタ（S4a） ----

    /// 保存したタブを戻す（`TERACLAW_UI_FILES_OPEN`・`TERACLAW_UI_EDITOR_OPEN` があればそちらを使う）。
    fn restore_files_and_editor(
        fs: &super::settings::FilesSettings,
        ui: &UiState,
        files: &Entity<FilesPanel>,
        editor: &Entity<EditorPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !fs.open.is_empty() {
            files.update(cx, |f, cx| {
                for (i, dir) in fs.open.iter().enumerate() {
                    let is_active = fs.active.unwrap_or(0) == i;
                    if is_active {
                        f.add_folder_expanded(
                            PathBuf::from(dir),
                            &fs.expand,
                            fs.select.as_deref(),
                            cx,
                        );
                    } else {
                        f.add_folder(PathBuf::from(dir), false, cx);
                    }
                }
                if let Some(a) = fs.active {
                    f.activate(a, cx);
                }
            });
        } else if fs.restore {
            files.update(cx, |f, cx| f.restore(&ui.files, cx));
        }
        let base = files.read(cx).active_root();
        if !fs.editor_open.is_empty() || fs.editor_preview.is_some() {
            editor.update(cx, |e, cx| {
                for spec in &fs.editor_open {
                    let path = resolve_spec(spec, base.as_deref());
                    e.open_file(path, base.clone(), false, true, window, cx);
                }
                if let Some(spec) = &fs.editor_preview {
                    let path = resolve_spec(spec, base.as_deref());
                    e.open_file(path, base.clone(), true, true, window, cx);
                }
                if let Some(a) = fs.editor_active {
                    e.activate(a, window, cx);
                }
            });
        } else if fs.restore {
            let saved = ui.editor.clone();
            let roots: Vec<Option<PathBuf>> = saved
                .tabs
                .iter()
                .map(|t| files.read(cx).root_for(&t.path))
                .collect();
            editor.update(cx, |e, cx| {
                for (i, (t, root)) in saved.tabs.iter().zip(roots).enumerate() {
                    let activate = saved.active == Some(i);
                    e.open_file(t.path.clone(), root, t.preview, activate, window, cx);
                }
            });
        }
        // 起動後のフォーカス（TERACLAW_UI_FOCUS）
        match fs.focus.as_deref() {
            Some("editor") => {
                let editor = editor.clone();
                window.defer(cx, move |window, cx| {
                    editor.update(cx, |e, cx| e.focus_editor(window, cx));
                });
            }
            Some("files") => {
                let focus = files.read(cx).focus.clone();
                window.defer(cx, move |window, cx| window.focus(&focus, cx));
            }
            _ => {}
        }
    }

    /// 試験用の自動の操作（保存・取り消し・外部の変更の調べ・閉じる）を時間で起こす。
    fn schedule_editor_automation(
        fs: &super::settings::FilesSettings,
        tasks: &mut Vec<Task<()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[derive(Clone, Copy)]
        enum Op {
            Enter,
            Save,
            Revert,
            Check,
            Close,
        }
        let ops = [
            (fs.enter_after, Op::Enter),
            (fs.save_after, Op::Save),
            (fs.revert_after, Op::Revert),
            (fs.check_after, Op::Check),
            (fs.close_after, Op::Close),
        ];
        for (after, op) in ops {
            let Some(after) = after else { continue };
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(after.max(0.0)))
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.editor.update(cx, |e, cx| match op {
                        Op::Enter => e.press_enter(window, cx),
                        Op::Save => e.save_active(cx),
                        Op::Revert => e.revert_active(false, window, cx),
                        Op::Check => e.check_active(window, cx),
                        Op::Close => {
                            e.close_active(window, cx);
                        }
                    })
                });
            }));
        }
    }

    fn on_files_event(&mut self, ev: &FilesEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            FilesEvent::OpenFile {
                path,
                root,
                preview,
            } => {
                let (path, root, preview) = (path.clone(), root.clone(), *preview);
                self.editor.update(cx, |e, cx| {
                    e.open_file(path, Some(root), preview, true, window, cx)
                });
            }
            FilesEvent::StateChanged => {
                self.save_ui_state_later(cx);
                self.schedule_watch_update(cx);
            }
            FilesEvent::Notice(n) => self.set_notice(n.clone(), cx),
            FilesEvent::OpenDiff { path, orig, root } => {
                let (path, orig, root) = (path.clone(), orig.clone(), root.clone());
                self.editor.update(cx, |e, cx| {
                    e.open_diff(path, orig, Some(root), window, cx);
                });
            }
            FilesEvent::GitChanged => {
                self.schedule_watch_update(cx);
                cx.notify();
            }
            FilesEvent::PathsMoved { from, to } => {
                let (from, to) = (from.clone(), to.clone());
                self.editor
                    .update(cx, |e, cx| e.on_paths_moved(&from, &to, cx));
            }
            FilesEvent::PathsRemoved(p) => {
                let p = p.clone();
                self.editor
                    .update(cx, |e, cx| e.on_paths_removed(&p, window, cx));
            }
        }
    }

    // ---- S4c: ⌘P・Markdown・試験用の自動の操作 ----

    fn on_find_file(&mut self, _: &FindFile, window: &mut Window, cx: &mut Context<Self>) {
        self.open_finder(window, cx);
    }

    pub(super) fn open_finder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FileFinder> {
        if let Some((f, _)) = &self.finder {
            let f = f.clone();
            f.update(cx, |f, cx| f.focus_input(window, cx));
            return f;
        }
        let roots = self.files.read(cx).roots_active_first();
        let log = self.settings.files.log;
        let finder = cx.new(|cx| FileFinder::new(roots, log, window, cx));
        let sub = cx.subscribe_in(
            &finder,
            window,
            |this, _, ev: &FinderEvent, window, cx| match ev {
                FinderEvent::Open { path, root } => {
                    let (path, root) = (path.clone(), root.clone());
                    this.close_finder(window, cx);
                    this.editor.update(cx, |e, cx| {
                        e.open_file(path, Some(root), false, true, window, cx);
                        e.focus_editor(window, cx);
                    });
                }
                FinderEvent::Dismiss => this.close_finder(window, cx),
            },
        );
        finder.update(cx, |f, cx| f.focus_input(window, cx));
        self.finder = Some((finder.clone(), sub));
        cx.notify();
        finder
    }

    fn close_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.finder.take().is_some() {
            self.editor.update(cx, |e, cx| e.focus_editor(window, cx));
            cx.notify();
        }
    }

    fn on_toggle_markdown(
        &mut self,
        _: &ToggleMarkdownPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor
            .update(cx, |e, cx| e.toggle_markdown(window, cx));
    }

    /// 試験用の自動の操作（S4c）。
    fn schedule_s4c_automation(
        fs: &super::settings::FilesSettings,
        tasks: &mut Vec<Task<()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let after = |secs: f64| Duration::from_secs_f64(secs.max(0.0));
        if let Some(mode) = fs.appearance_switch {
            let wait = after(fs.appearance_switch_after);
            tasks.push(cx.spawn_in(window, async move |_, cx| {
                cx.background_executor().timer(wait).await;
                let _ = cx.update(|window, cx| {
                    // OS の外観が変わったときに Workspace が呼ぶ sync_system_appearance と同じく、
                    // Theme::change でそのモードの ThemeConfig を当て直す
                    let m = match mode {
                        super::settings::Appearance::Light => {
                            gpui_kit::component::theme::ThemeMode::Light
                        }
                        super::settings::Appearance::Dark => {
                            gpui_kit::component::theme::ThemeMode::Dark
                        }
                    };
                    Theme::change(m, Some(window), cx);
                    stat(&format!(
                        "editor_theme when=switch {}",
                        editor_theme::describe(cx)
                    ));
                });
            }));
        }
        for &a in &fs.blur_after {
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(after(a)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.editor
                        .update(cx, |e, cx| e.focus_then_blur(window, cx))
                });
            }));
        }
        for &a in &fs.deactivate_after {
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(after(a)).await;
                let _ = this.update(cx, |this, cx| {
                    this.editor
                        .update(cx, |e, cx| e.autosave_window_deactivated(cx))
                });
            }));
        }
        for (i, text) in fs.type_text.iter().enumerate() {
            let text = text.clone();
            let wait = after(fs.type_after + fs.type_every * i as f64);
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.editor
                        .update(cx, |e, cx| e.type_text(&text, window, cx))
                });
            }));
        }
        if let Some(t) = fs.complete_after {
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(after(t)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.editor
                        .update(cx, |e, cx| e.show_completions(window, cx))
                });
            }));
        }
        for &t in &fs.md_toggle_after {
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(after(t)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.editor
                        .update(cx, |e, cx| e.toggle_markdown(window, cx))
                });
            }));
        }
        for (i, op) in fs.ops.iter().enumerate() {
            let op = op.clone();
            let wait = after(fs.ops_after + fs.ops_every * i as f64);
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    stat(&format!("fileop_script op={op:?}"));
                    this.files
                        .update(cx, |f, cx| f.run_scripted_op(&op, window, cx))
                });
            }));
        }
        if let Some(q) = fs.finder_query.clone() {
            let wait = after(fs.finder_after);
            let open = fs.finder_open;
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let Ok(finder) = this.update_in(cx, |this, window, cx| {
                    let f = this.open_finder(window, cx);
                    f.update(cx, |f, cx| f.set_query(&q, window, cx));
                    f.downgrade()
                }) else {
                    return;
                };
                let ok =
                    super::file_finder::wait_settled(&finder, cx, Duration::from_secs(10)).await;
                let _ = finder.update(cx, |f, cx| {
                    let top: Vec<String> = f.result_paths().into_iter().take(5).collect();
                    stat(&format!("finder_result settled={ok} top={top:?}"));
                    if let Some(n) = open {
                        f.open_index(n, cx);
                    }
                });
            }));
        }
    }

    /// 試験用の差分のタブの初期状態と自動の操作（S4b）。
    fn schedule_diff_automation(
        fs: &super::settings::FilesSettings,
        files: &Entity<FilesPanel>,
        editor: &Entity<EditorPanel>,
        tasks: &mut Vec<Task<()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(spec) = fs.diff_open.clone() {
            let split = fs.diff_split;
            let base = files.read(cx).active_root();
            let path = resolve_spec(&spec, base.as_deref());
            let orig = fs
                .diff_orig
                .as_deref()
                .map(|o| resolve_spec(o, base.as_deref()));
            match fs.diff_open_after {
                None => {
                    let view = editor.update(cx, |e, cx| {
                        e.open_diff(path.clone(), orig, base, window, cx)
                    });
                    if split {
                        view.update(cx, |v, cx| v.set_split(true, cx));
                    }
                }
                Some(after) => {
                    tasks.push(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_secs_f64(after.max(0.0)))
                            .await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            let view = this
                                .editor
                                .update(cx, |e, cx| e.open_diff(path, orig, base, window, cx));
                            if split {
                                view.update(cx, |v, cx| v.set_split(true, cx));
                            }
                        });
                    }));
                }
            }
        }
        #[derive(Clone, Copy)]
        enum Op {
            Ask(usize),
            Revert(usize),
            Undo,
        }
        let mut ops: Vec<(f64, Op)> = Vec::new();
        if let Some(n) = fs.diff_ask {
            ops.push((fs.diff_ask_after, Op::Ask(n)));
        }
        if let Some(n) = fs.diff_revert {
            ops.push((fs.diff_revert_after, Op::Revert(n)));
        }
        if let Some(after) = fs.diff_undo_after {
            ops.push((after, Op::Undo));
        }
        for (after, op) in ops {
            tasks.push(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(after.max(0.0)))
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(view) = this.editor.read(cx).active_diff() else {
                        stat("diff_automation result=no_diff_tab");
                        return;
                    };
                    view.update(cx, |v, cx| match op {
                        Op::Ask(n) => v.request_revert(n, window, cx),
                        Op::Revert(n) => v.revert(n, window, cx),
                        Op::Undo => v.undo_last(window, cx),
                    });
                });
            }));
        }
    }

    fn on_save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.save_active(cx));
    }

    fn on_revert_last_save(
        &mut self,
        _: &RevertLastSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor
            .update(cx, |e, cx| e.revert_active(true, window, cx));
    }

    fn on_open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.files.update(cx, |f, cx| f.prompt_open_folder(cx));
    }

    fn on_toggle_hidden_files(
        &mut self,
        _: &ToggleHiddenFiles,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.files.update(cx, |f, cx| f.toggle_hidden(cx));
    }

    /// B の右クリック「Show Project Folder in Files」。
    fn on_show_project_in_files(
        &mut self,
        _: &ShowProjectInFiles,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.target() else { return };
        let folder = self
            .stores
            .projects
            .project_of(&key.backend, &key.session_id)
            .and_then(|p| self.stores.projects.project(p))
            .map(|p| p.folder.clone());
        self.context_target = None;
        match folder {
            Some(f) => self
                .files
                .update(cx, |files, cx| files.add_folder(f, false, cx)),
            None => self.set_notice("This session has no project folder".into(), cx),
        }
    }

    /// 閉じる・終了の前に確認が要るか（承認待ちの会話・保存していない編集・端末で動いているプロセス）。
    fn needs_close_confirm(&self, cx: &App) -> bool {
        self.chat.read(cx).pending_approvals() > 0
            || self.editor.read(cx).dirty_count() > 0
            || self.terminal.read(cx).busy_count(cx) > 0
    }

    /// 保存していない編集を片付けた後の確認（承認待ち → 端末の順）。どれも無ければ閉じる。
    fn confirm_close_rest(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.read(cx).pending_approvals() > 0 {
            self.confirm_close_approvals(quit, window, cx);
        } else if self.terminal.read(cx).busy_count(cx) > 0 {
            self.confirm_close_terminals(quit, window, cx);
        } else {
            self.finish_close(quit, window, cx);
        }
    }

    /// 端末でプロセスが動いているときの、閉じる・終了の確認（S4d）。
    fn confirm_close_terminals(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.terminal.read(cx).busy_count(cx);
        let answer = window.prompt(
            PromptLevel::Warning,
            if quit {
                "Quit teraclaw?"
            } else {
                "Close the window?"
            },
            Some(&format!(
                "{n} terminal{} still running a process. {} will terminate {}.",
                if n == 1 { " is" } else { "s are" },
                if quit {
                    "Quitting"
                } else {
                    "Closing the window"
                },
                if n == 1 { "it" } else { "them" }
            )),
            &[
                PromptButton::ok(if quit { "Quit" } else { "Close" }),
                PromptButton::cancel("Cancel"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(0) = answer.await {
                let _ = this.update_in(cx, |this, window, cx| this.finish_close(quit, window, cx));
            }
        })
        .detach();
    }

    /// 確認を済ませて、窓を閉じる・終了する。
    fn finish_close(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_confirmed = true;
        self.ui.window = Some(rect_of(window.window_bounds()));
        self.save_ui_state_now(cx);
        if quit {
            cx.quit();
        } else {
            window.remove_window();
        }
    }

    /// 保存していない編集があるときの、閉じる・終了の確認（Save All / Don’t Save / Cancel）。
    fn confirm_unsaved(
        &mut self,
        quit: bool,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!(
                "Do you want to save the changes you made to {n} file{}?",
                if n == 1 { "" } else { "s" }
            ),
            Some("Your changes will be lost if you don’t save them."),
            &[
                PromptButton::ok("Save All"),
                PromptButton::new("Don’t Save"),
                PromptButton::cancel("Cancel"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = answer.await else { return };
            let proceed = match choice {
                0 => {
                    let Ok(task) = this.update(cx, |this, cx| {
                        this.editor.update(cx, |e, cx| e.save_all(cx))
                    }) else {
                        return;
                    };
                    task.await
                }
                1 => true,
                _ => false,
            };
            if !proceed {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                // 編集は片付いた。承認待ちの会話・端末で動いているプロセスがあれば、続けて確認を出す
                this.confirm_close_rest(quit, window, cx);
            });
        })
        .detach();
    }

    // ---- E ターミナル（S4d） ----

    /// 新しい端末の起動フォルダ: F で選んでいるフォルダ → B で選んでいる会話のプロジェクトのフォルダ
    /// → ホーム（Q20）。
    fn terminal_start_dir(&self, cx: &App) -> PathBuf {
        let files_root = self.files.read(cx).active_root();
        let project = self.selected.as_ref().and_then(|key| {
            self.stores
                .projects
                .project_of(&key.backend, &key.session_id)
                .and_then(|p| self.stores.projects.project(p))
                .map(|p| p.folder.clone())
        });
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        teraclaw_terminal::start_dir(files_root.as_deref(), project.as_deref(), &home)
    }

    /// 新しい端末を開く。
    pub(super) fn open_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.terminal_start_dir(cx);
        self.terminal.update(cx, |t, cx| t.open(cwd, window, cx));
    }

    fn on_new_terminal(&mut self, _: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        self.open_terminal(window, cx);
    }

    /// 起動後の端末の自動の操作（`TERACLAW_UI_TERMINAL_*`。合成のキーではない）。
    fn schedule_terminal_automation(
        settings: &Settings,
        tasks: &mut Vec<Task<()>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ts = settings.terminal.clone();
        let focus_terminal = settings.files.focus.as_deref() == Some("terminal");
        if ts.open == 0 && ts.input.is_none() && !focus_terminal {
            return;
        }
        tasks.push(cx.spawn_in(window, async move |this, cx| {
            // F のフォルダのタブの復元を待ってから開く（起動フォルダを F に合わせるため）
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                for _ in 0..ts.open {
                    this.open_terminal(window, cx);
                }
                if focus_terminal && let Some(v) = this.terminal.read(cx).active_view() {
                    let f = v.read(cx).focus_handle().clone();
                    window.focus(&f, cx);
                }
            });
            let Some(text) = ts.input else { return };
            cx.background_executor()
                .timer(Duration::from_secs_f64(ts.input_after.max(0.0)))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(v) = this.terminal.read(cx).active_view()
                    && let Some(s) = v.read(cx).session()
                {
                    s.write_text(&text);
                }
            });
        }));
    }

    // ---- 境界のドラッグ ----

    /// 列の領域の大きさ（窓からステータスバーを除く）。
    fn columns_size(window: &Window) -> (f32, f32) {
        let s = window.viewport_size();
        (
            f32::from(s.width),
            (f32::from(s.height) - STATUS_H).max(0.0),
        )
    }

    /// 境界の計算に使う高さ（左列は帯の分を除く）。
    fn boundary_height(boundary: Boundary, h: f32) -> f32 {
        if boundary == Boundary::OverviewList {
            (h - TAB_H).max(0.0)
        } else {
            h
        }
    }

    pub(super) fn start_drag(
        &mut self,
        boundary: Boundary,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ev.click_count >= 2 {
            self.ui.layout = self.ui.layout.reset(boundary);
            self.drag = None;
            self.save_ui_state_later(cx);
            cx.notify();
            return;
        }
        let (w, h) = Self::columns_size(window);
        let resolved = self
            .ui
            .layout
            .resolve(w, Self::boundary_height(boundary, h));
        self.drag = Some(Drag {
            boundary,
            start: ev.position,
            layout: self.ui.layout,
            resolved,
        });
        cx.stop_propagation();
    }

    fn drag_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.drag else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.end_drag(cx);
            return;
        }
        let (w, h) = Self::columns_size(window);
        let delta = if d.boundary.is_vertical() {
            f32::from(ev.position.x - d.start.x)
        } else {
            f32::from(ev.position.y - d.start.y)
        };
        let next = PaneLayout::dragged(
            &d.layout,
            &d.resolved,
            d.boundary,
            delta,
            w,
            Self::boundary_height(d.boundary, h),
        );
        if next != self.ui.layout {
            self.ui.layout = next;
            cx.notify();
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.save_ui_state_later(cx);
            cx.notify();
        }
    }

    /// 縦の境界（幅 0。線と、左右に 3 px ずつはみ出すつかみ）。
    fn v_splitter(&self, b: Boundary, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let active = self.drag.as_ref().is_some_and(|d| d.boundary == b);
        let ring = cx.theme().ring;
        div()
            .w(px(0.))
            .h_full()
            .flex_none()
            .relative()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-0.5))
                    .w(px(1.))
                    .bg(if active { ring } else { border }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("split-{b:?}")))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-3.))
                    .w(px(6.))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            this.start_drag(b, ev, window, cx)
                        }),
                    ),
            )
    }

    /// 横の境界（高さ 0）。
    fn h_splitter(&self, b: Boundary, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let active = self.drag.as_ref().is_some_and(|d| d.boundary == b);
        let ring = cx.theme().ring;
        div()
            .h(px(0.))
            .w_full()
            .flex_none()
            .relative()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(-0.5))
                    .h(px(1.))
                    .bg(if active { ring } else { border }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("split-{b:?}")))
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(-3.))
                    .h(px(6.))
                    .cursor_row_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            this.start_drag(b, ev, window, cx)
                        }),
                    ),
            )
    }

    // ---- 計測 ----

    fn measure_frame(&mut self, window: &mut Window) {
        let Some(started) = self.measure.running else {
            return;
        };
        let now = Instant::now();
        self.measure.frames.tick(now);
        let elapsed = now.duration_since(started).as_secs_f64();
        if elapsed >= self.settings.run_secs {
            match self.measure.frames.summary() {
                Some(s) => eprintln!("{}", s.line("frames mode=ui")),
                None => stat("frames mode=ui frames=0"),
            }
            if let Some(s) = stats::summarize(&self.measure.work_ms.borrow()) {
                stat(&format!(
                    "work mode=ui frames={} avg_ms={:.2} max_ms={:.2} p99_ms={:.2} over_16_7_pct={:.2}",
                    s.frames, s.avg_ms, s.max_ms, s.p99_ms, s.over_budget_pct
                ));
            }
            stat(&format!(
                "activity_end mode=ui elapsed_s={elapsed:.2} window_active={}",
                window.is_window_active()
            ));
            self.measure.running = None;
            return;
        }
        // 1,500 px/秒で上下に往復する（S0 と同じ）
        let travel = elapsed * 1_500.0;
        let base = self.list_scroll.0.borrow().base_handle.clone();
        let max = f64::from(f32::from(base.max_offset().y.abs()));
        let y = if max <= 0.0 {
            0.0
        } else {
            let period = max * 2.0;
            let t = travel % period;
            if t > max { period - t } else { t }
        };
        base.set_offset(point(px(0.), px(-(y as f32))));
        window.request_animation_frame();
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.measure.render_started.set(Some(Instant::now()));
        if !self.measure.first_render_done {
            self.measure.first_render_done = true;
            if self.settings.measure {
                let main_started = self.main_started;
                let launch_ns = self.settings.launch_ns;
                let render_ms = main_started.elapsed().as_secs_f64() * 1000.0;
                window.on_next_frame(move |_, _| {
                    let main_ms = main_started.elapsed().as_secs_f64() * 1000.0;
                    let launch = launch_ns
                        .map(|l| format!("{:.1}", now_ns().saturating_sub(l) as f64 / 1e6))
                        .unwrap_or_else(|| "NA".into());
                    stat(&format!(
                        "first_frame mode=ui first_render_since_main_ms={render_ms:.1} since_main_ms={main_ms:.1} since_launch_ms={launch}"
                    ));
                });
            }
        }
        let measuring = self.measure.running.is_some();
        self.measure_frame(window);

        let (w, h) = Self::columns_size(window);
        let r = self.ui.layout.resolve(w, h);
        let r_left = self.ui.layout.resolve(w, (h - TAB_H).max(0.0));
        let t = cx.theme().clone();

        // 左列: 帯（A の見出しと更新）・A・B
        let left = v_flex()
            .w(px(r.left))
            .flex_none()
            .h_full()
            .bg(t.sidebar)
            .text_color(t.sidebar_foreground)
            .child(self.render_left_header(cx))
            .child(
                div()
                    .h(px(r_left.overview))
                    .flex_none()
                    .overflow_hidden()
                    .child(self.render_overview(cx)),
            )
            .child(self.h_splitter(Boundary::OverviewList, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.render_sessions(window, cx)),
            );
        if self.pending_initial_chat {
            self.pending_initial_chat = false;
            self.apply_initial_chat(window, cx);
        }
        let chat = v_flex()
            .w(px(r.chat))
            .flex_none()
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .child(self.chat.clone());
        let editor_col = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                v_flex()
                    .h(px(r.editor_h))
                    .flex_none()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.editor.clone()),
            )
            .child(self.h_splitter(Boundary::EditorTerminal, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.terminal.clone()),
            );
        let right = v_flex()
            .w(px(r.right))
            .flex_none()
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .child(self.files.clone());

        let columns = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(left)
            .child(self.v_splitter(Boundary::LeftChat, cx))
            .child(chat)
            .child(self.v_splitter(Boundary::ChatEditor, cx))
            .child(editor_col)
            .child(self.v_splitter(Boundary::EditorRight, cx))
            .child(right);

        let dragging = self.drag.as_ref().map(|d| d.boundary.is_vertical());
        v_flex()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .size_full()
            .bg(t.background)
            .text_color(t.foreground)
            .text_size(px(chrome::TEXT))
            .when(dragging == Some(true), |d| d.cursor_col_resize())
            .when(dragging == Some(false), |d| d.cursor_row_resize())
            .on_action(cx.listener(Self::on_refresh))
            .on_action(cx.listener(Self::on_pair_gateway))
            .on_action(cx.listener(Self::on_forget_gateway))
            .on_action(cx.listener(Self::on_focus_search))
            .on_action(cx.listener(Self::on_focus_list))
            .on_action(cx.listener(Self::on_select_next))
            .on_action(cx.listener(Self::on_select_prev))
            .on_action(cx.listener(Self::on_toggle_sort))
            .on_action(cx.listener(Self::on_sort_updated))
            .on_action(cx.listener(Self::on_sort_project))
            .on_action(cx.listener(Self::set_facet))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_toggle_archive))
            .on_action(cx.listener(Self::on_assign))
            .on_action(cx.listener(Self::on_unassign))
            .on_action(cx.listener(Self::on_copy_id))
            .on_action(cx.listener(Self::on_close_window))
            .on_action(cx.listener(Self::on_minimize))
            .on_action(cx.listener(Self::on_zoom))
            .on_action(cx.listener(Self::on_about))
            .on_action(cx.listener(Self::on_open_selected))
            .on_action(cx.listener(Self::on_new_chat))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_approval))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_revert_last_save))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_toggle_hidden_files))
            .on_action(cx.listener(Self::on_show_project_in_files))
            .on_action(cx.listener(Self::on_find_file))
            .on_action(cx.listener(Self::on_toggle_markdown))
            .on_action(cx.listener(Self::on_new_terminal))
            .on_mouse_move(cx.listener(Self::drag_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.end_drag(cx)),
            )
            .relative()
            .child(columns)
            .child(self.render_status_bar(cx))
            .when_some(self.finder.as_ref().map(|(f, _)| f.clone()), |d, f| {
                d.child(
                    div()
                        .absolute()
                        .top(px(56.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(f),
                )
            })
            .child({
                // 最後に paint される要素で、render の開始からの CPU の仕事の時間を記録する（S0 と同じ）
                let started = self.measure.render_started.clone();
                let work = self.measure.work_ms.clone();
                canvas(
                    |_, _, _| {},
                    move |_, _, _, _| {
                        if measuring && let Some(t) = started.take() {
                            work.borrow_mut().push(t.elapsed().as_secs_f64() * 1000.0);
                        }
                    },
                )
                .absolute()
                .size_0()
            })
    }
}
