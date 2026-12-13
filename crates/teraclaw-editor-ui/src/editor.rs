//! エディタの区画（teraclaw の D。S4f で共有クレートへ移した）: タブ（仮のタブ／固定、変更ありの印、閉じるときの確認）、GPUI Kit のエディタ
//! （構文の色分け・行番号）、安全な保存（⌘S）、外部の変更の検出、直前の保存の取り消し（S4a）。
//!
//! - 読み込み・保存・取り消し・外部の変更の調べは、コア（`teraclaw_editor`）の関数をバックグラウンドで
//!   呼ぶ（UI のスレッドでファイルを読み書きしない）
//! - 仮のタブ（Zed と同じ）: 木のシングルクリックで開き、次のシングルクリックで置き換わる。編集するか
//!   ダブルクリックで固定になる
//! - 外部の変更は、保存の時・タブを選んだ時・窓が前面に戻った時と、ファイルの監視（S4b。窓全体が
//!   持つ）の知らせで調べる。変更が無ければ静かに読み直し、編集中なら帯で知らせるだけで勝手に捨てない
//! - 差分のタブ（S4b。`diff_view.rs`）も同じタブの帯に並べる
//! - S4c: 字体・行間（設定ファイル）、自動保存（既定はフォーカスが外れたら。判定はコアの
//!   `teraclaw_editor::autosave`、記録は続けての自動保存を 1 件にまとめる）、Markdown のソース ⇄
//!   プレビュー（⌘⇧V。プレビューは Kit の `TextView`、位置を保って切り替える）、木のファイル操作で
//!   動いたファイルのタブのパスの書き換え

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position, Rope, RopeExt as _};
use gpui_kit::component::text::{CaretAffinity, TextView, TextViewState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_editor::{
    AutosaveMode, AutosaveTrigger, Baseline, Conflict, DiskCheck, History, Language, OpenLimits,
    ReadOnlyReason, RecordKind, SaveError, SaveMode, SaveRequest, TabFacts, TextFormat,
    language_for,
};

use crate::diff_view::{DiffView, DiffViewEvent};
use crate::lsp_bridge::{ALLOW_RISK, LspAction, LspHub, LspHubEvent, LspStatusLabel};
use crate::metrics::{TAB_H, TEXT, TEXT_SMALL};
use crate::theme::EditorStyle;

/// 開いているタブの並び（ホストが次の起動で復元するために保存する。差分のタブは含めない）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenTabs {
    pub tabs: Vec<OpenTab>,
    pub active: Option<usize>,
}

/// 開いているタブ 1 つ。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenTab {
    pub path: PathBuf,
    /// 仮のタブ（次に開いたファイルで置き換わる）。
    pub preview: bool,
}

/// D から窓全体への知らせ。
#[derive(Clone, Debug)]
pub enum EditorEvent {
    /// タブの並び・選択・仮のタブが変わった（ui-state に保存する）。
    TabsChanged,
    Notice(String),
    /// 差分のタブがファイルを書いた（塊の取り消し・その取り消し。S4b）。
    FileWritten(PathBuf),
}

/// タブの上の帯（衝突・外部の変更・失敗）。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Banner {
    /// 保存しようとしたら外で変わっていた（書いていない）。
    SaveConflict {
        deleted: bool,
    },
    /// 取り消そうとしたら、直前の保存の後に外で変わっていた（書いていない）。
    RevertConflict,
    /// タブを選んだ・窓が前面に戻ったときに、編集中のファイルが外で変わっていた。
    ChangedOnDisk {
        deleted: bool,
    },
    Error(String),
}

/// 帯の選択肢（自動の操作 `TERACLAW_UI_EDITOR_RESOLVE` と共通）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolve {
    Overwrite,
    Reload,
    Cancel,
}

impl Resolve {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "overwrite" => Some(Self::Overwrite),
            "reload" => Some(Self::Reload),
            "cancel" => Some(Self::Cancel),
            _ => None,
        }
    }
}

struct EditorTab {
    uid: u64,
    path: PathBuf,
    /// 相対パスの基準（F のフォルダのタブ）。
    root: Option<PathBuf>,
    state: Option<Entity<EditorState>>,
    load_error: Option<String>,
    format: TextFormat,
    baseline: Option<Baseline>,
    /// 最後に読み込んだ・保存した時点の本文（変更ありの判定）。
    saved: Rope,
    dirty: bool,
    preview: bool,
    read_only: Option<ReadOnlyReason>,
    language: Language,
    lines: usize,
    banner: Option<Banner>,
    busy: bool,
    /// 差分のタブ（S4b）。あれば本文は差分で、エディタの状態は持たない。
    diff: Option<Entity<DiffView>>,
    /// Markdown のプレビュー（S4c。⌘⇧V で作る）。
    md: Option<MdPreview>,
    /// 「編集が止まって N ミリ秒後」の自動保存の待ち（編集のたびに置き換える）。
    autosave_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// Markdown のプレビュー（Kit の `TextView`。読み取り専用）。
struct MdPreview {
    state: Entity<TextViewState>,
    showing: bool,
    /// 位置を合わせる途中（解析が終わるのを待っている）。
    revealing: Option<Task<()>>,
    /// プレビューを開いたときのソースのカーソル（戻るときに、動かす理由が無ければこのまま）。
    cursor: usize,
    /// プレビューを開いている間に、利用者がスクロール・クリックしたか。
    interacted: bool,
}

impl EditorTab {
    fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    fn loaded(&self) -> bool {
        self.state.is_some()
    }
}

/// ステータスバー（G）に出す、選んでいるタブの情報。
pub struct EditorStatus {
    pub line: u32,
    pub column: u32,
    pub line_ending: &'static str,
    pub language: &'static str,
    pub read_only: bool,
    /// 言語サーバー（S4e）。対象外の言語・切ってあるときは `None`。
    pub lsp: Option<LspStatusLabel>,
}

/// 起動時の自動の操作（`TERACLAW_UI_EDITOR_CURSOR`・`_INSERT`）。最初に読み込みが終わった選択中のタブに当てる。
#[derive(Clone, Debug, Default)]
pub struct InitialEdit {
    pub cursor: Option<(u32, u32)>,
    pub insert: Option<String>,
}

pub struct EditorPanel {
    tabs: Vec<EditorTab>,
    active: Option<usize>,
    next_uid: u64,
    history: Option<History>,
    limits: OpenLimits,
    pub focus: FocusHandle,
    /// 窓が裏に回ったときにエディタからフォーカスを外したか（前面で戻す。カーソルの点滅で
    /// 裏の窓を描き直し続けないため。S3 の気づき）。
    refocus: bool,
    log: bool,
    /// 衝突の帯が出たときの自動の選択（試験用）。
    auto_resolve: Option<(Resolve, f64)>,
    initial_edit: Option<InitialEdit>,
    /// 自動の選択の順番が来た帯（描画の中で窓を受け取って押す）。
    pending_resolve: Option<(u64, Resolve)>,
    /// 差分のタブの結果を標準エラーに出す（`TERACLAW_GIT_LOG=1`）。
    git_log: bool,
    /// 字体・行間（S4c）。
    style: EditorStyle,
    /// 自動保存の方式（S4c）。
    autosave: AutosaveMode,
    /// 字体の結果（行の高さ）を 1 回だけ記録したか。
    style_logged: bool,
    /// 言語サーバー（S4e。補完・診断）。
    lsp: Option<Entity<LspHub>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for EditorPanel {}

fn stat(line: &str) {
    eprintln!("TERACLAW_STAT {line}");
}

impl EditorPanel {
    pub fn new(
        history: Option<History>,
        log: bool,
        auto_resolve: Option<(Resolve, f64)>,
        initial_edit: Option<InitialEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subs = vec![cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                if std::mem::take(&mut this.refocus)
                    && let Some(state) = this.active_state()
                {
                    state.update(cx, |s, cx| s.focus(window, cx));
                }
                // 窓が前面に戻ったら、開いているタブの外部の変更を調べる（選んでいる差分のタブは作り直す）
                let uids: Vec<u64> = this.tabs.iter().map(|t| t.uid).collect();
                for uid in uids {
                    this.check_external(uid, window, cx);
                }
                if let Some(d) = this.active_diff() {
                    d.update(cx, |d, cx| d.reload(cx));
                }
            } else {
                // 窓が裏に回った: 自動保存（S4c）
                let uids: Vec<u64> = this.tabs.iter().map(|t| t.uid).collect();
                for uid in uids {
                    this.autosave(uid, AutosaveTrigger::WindowDeactivated, cx);
                }
                if let Some(state) = this.active_state()
                    && state.read(cx).focus_handle(cx).is_focused(window)
                {
                    this.refocus = true;
                    window.focus(&this.focus, cx);
                }
            }
        })];
        Self {
            tabs: Vec::new(),
            active: None,
            next_uid: 0,
            history,
            limits: OpenLimits::default(),
            focus: cx.focus_handle(),
            refocus: false,
            log,
            auto_resolve,
            initial_edit,
            pending_resolve: None,
            git_log: false,
            style: EditorStyle::default(),
            autosave: AutosaveMode::default(),
            style_logged: false,
            lsp: None,
            _subs: subs,
        }
    }

    /// 言語サーバーをつなぐ（S4e）。知らせは窓の帯へ、状態の変化は G の描き直しへ。
    pub fn set_lsp(&mut self, hub: Entity<LspHub>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(&hub, |_, _, ev: &LspHubEvent, cx| match ev {
            LspHubEvent::Notice(m) => cx.emit(EditorEvent::Notice(m.clone())),
            LspHubEvent::StatusChanged => cx.notify(),
        });
        self._subs.push(sub);
        self.lsp = Some(hub);
    }

    pub fn lsp(&self) -> Option<&Entity<LspHub>> {
        self.lsp.as_ref()
    }

    /// G の言語サーバーの表記を押したとき: 起動し直す、または許可していないフォルダなら、対象の
    /// フォルダと危険を示して確認し、アプリを終えるまで許可する。
    pub fn language_server_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(hub), Some(path)) = (self.lsp.clone(), self.active_tab().map(|t| t.path.clone()))
        else {
            return;
        };
        let action = hub.read(cx).label_for(&path).map(|l| l.action);
        match action {
            Some(LspAction::Restart) => hub.update(cx, |h, cx| h.restart_for(&path, cx)),
            Some(LspAction::Allow { folder, kind }) => {
                let name = folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| folder.display().to_string());
                let detail = format!("{}\n\n{ALLOW_RISK}", folder.display());
                let answer = window.prompt(
                    PromptLevel::Warning,
                    &format!("Allow language servers in “{name}”? ({kind} and other languages)"),
                    Some(&detail),
                    &[
                        PromptButton::ok("Allow Until Quit"),
                        PromptButton::cancel("Cancel"),
                    ],
                    cx,
                );
                cx.spawn_in(window, async move |_, cx| {
                    if let Ok(0) = answer.await {
                        let _ = hub.update(cx, |h, cx| h.allow_folder(&folder, cx));
                    }
                })
                .detach();
            }
            Some(LspAction::None) | None => {}
        }
    }

    pub fn set_git_log(&mut self, on: bool) {
        self.git_log = on;
    }

    /// 字体・行間と自動保存の方式（設定ファイル。S4c）。
    pub fn configure(&mut self, style: EditorStyle, autosave: AutosaveMode) {
        self.style = style;
        self.autosave = autosave;
    }

    fn active_tab(&self) -> Option<&EditorTab> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    fn tab_mut(&mut self, uid: u64) -> Option<&mut EditorTab> {
        self.tabs.iter_mut().find(|t| t.uid == uid)
    }

    fn tab(&self, uid: u64) -> Option<&EditorTab> {
        self.tabs.iter().find(|t| t.uid == uid)
    }

    fn active_state(&self) -> Option<Entity<EditorState>> {
        self.active_tab().and_then(|t| t.state.clone())
    }

    /// 変更のあるタブの数（終了・窓を閉じるときの確認）。
    pub fn dirty_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.dirty).count()
    }

    /// エディタの入力欄にフォーカスがあるか。
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
            || self
                .active_state()
                .is_some_and(|s| s.read(cx).focus_handle(cx).is_focused(window))
    }

    pub fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_state() {
            Some(s) if window.is_window_active() => s.update(cx, |s, cx| s.focus(window, cx)),
            Some(_) => self.refocus = true,
            None => window.focus(&self.focus, cx),
        }
    }

    pub fn status(&self, cx: &App) -> Option<EditorStatus> {
        let tab = self.active_tab()?;
        let state = tab.state.as_ref()?;
        let pos = state.read(cx).cursor_position();
        let lsp = self
            .lsp
            .as_ref()
            .and_then(|h| h.read(cx).label_for(&tab.path));
        Some(EditorStatus {
            line: pos.line + 1,
            column: pos.character + 1,
            line_ending: tab.format.line_ending.label(),
            language: tab.language.label,
            read_only: tab.read_only.is_some(),
            lsp,
        })
    }

    // ---- ホストが状態を読む口（S4f。読むだけで、何も変えない） ----

    /// 選んでいるタブのファイル（差分のタブも含む）。
    pub fn active_path(&self) -> Option<&Path> {
        self.active_tab().map(|t| t.path.as_path())
    }

    /// 選んでいるタブの今の本文（読み込みの途中・開けなかったファイル・差分のタブは `None`）。
    pub fn active_text(&self, cx: &App) -> Option<String> {
        self.active_state().map(|s| s.read(cx).text().to_string())
    }

    /// 選んでいるタブに保存していない変更があるか。
    pub fn active_is_dirty(&self) -> bool {
        self.active_tab().is_some_and(|t| t.dirty)
    }

    /// 選んでいるタブで Markdown のプレビューを出しているか。
    pub fn is_showing_markdown_preview(&self) -> bool {
        self.active_tab()
            .and_then(|t| t.md.as_ref())
            .is_some_and(|m| m.showing)
    }

    /// 選んでいるタブに出ている帯の種類（`save_conflict`・`revert_conflict`・`changed_on_disk`・`error`）。
    pub fn active_banner(&self) -> Option<&'static str> {
        self.active_tab()
            .and_then(|t| t.banner.as_ref())
            .map(|b| match b {
                Banner::SaveConflict { .. } => "save_conflict",
                Banner::RevertConflict => "revert_conflict",
                Banner::ChangedOnDisk { .. } => "changed_on_disk",
                Banner::Error(_) => "error",
            })
    }

    // ---- 保存と復元 ----

    pub fn saved(&self) -> OpenTabs {
        // 差分のタブは復元しない（開くたびに作り直すもの）
        let tabs: Vec<&EditorTab> = self
            .tabs
            .iter()
            .filter(|t| t.load_error.is_none() && t.diff.is_none())
            .collect();
        let active = self
            .active
            .and_then(|a| self.tabs.get(a))
            .and_then(|at| tabs.iter().position(|t| t.uid == at.uid));
        OpenTabs {
            tabs: tabs
                .iter()
                .map(|t| OpenTab {
                    path: t.path.clone(),
                    preview: t.preview,
                })
                .collect(),
            active,
        }
    }

    // ---- 開く ----

    /// ファイルを開く（開いていれば選ぶ）。`preview` なら仮のタブ（今の仮のタブを置き換える）。
    pub fn open_file(
        &mut self,
        path: PathBuf,
        root: Option<PathBuf>,
        preview: bool,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.path == path && t.diff.is_none())
        {
            if !preview && self.tabs[i].preview {
                self.tabs[i].preview = false;
                cx.emit(EditorEvent::TabsChanged);
            }
            if activate {
                self.activate(i, window, cx);
            }
            return;
        }
        self.next_uid += 1;
        let uid = self.next_uid;
        let tab = EditorTab {
            uid,
            language: language_for(&path),
            path: path.clone(),
            root,
            state: None,
            load_error: None,
            format: TextFormat {
                line_ending: teraclaw_editor::LineEnding::Lf,
                bom: false,
            },
            baseline: None,
            saved: Rope::new(),
            dirty: false,
            preview,
            read_only: None,
            lines: 0,
            banner: None,
            busy: false,
            diff: None,
            md: None,
            autosave_task: None,
            _subs: Vec::new(),
        };
        // 仮のタブは、変更の無い今の仮のタブと置き換える（Zed と同じ）
        let replace = preview
            .then(|| self.tabs.iter().position(|t| t.preview && !t.dirty))
            .flatten();
        let ix = match replace {
            Some(i) => {
                self.tabs[i] = tab;
                i
            }
            None => {
                // 選んでいるタブの右に開く
                let at = self
                    .active
                    .map_or(self.tabs.len(), |a| (a + 1).min(self.tabs.len()));
                self.tabs.insert(at, tab);
                if let Some(a) = self.active
                    && a >= at
                {
                    self.active = Some(a + 1);
                }
                at
            }
        };
        if activate || self.active.is_none() {
            self.active = Some(ix);
        }
        self.load(uid, window, cx);
        cx.emit(EditorEvent::TabsChanged);
        cx.notify();
    }

    /// 差分のタブを開く（開いていれば選んで作り直す。S4b）。
    pub fn open_diff(
        &mut self,
        path: PathBuf,
        orig: Option<PathBuf>,
        root: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DiffView> {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.path == path && t.diff.is_some())
        {
            let view = self.tabs[i].diff.clone();
            self.activate(i, window, cx);
            if let Some(v) = &view {
                v.update(cx, |v, cx| {
                    v.orig = orig;
                    v.reload(cx)
                });
                let focus = v.read(cx).focus.clone();
                window.focus(&focus, cx);
                return v.clone();
            }
        }
        self.next_uid += 1;
        let uid = self.next_uid;
        let weak = cx.entity().downgrade();
        let history = self.history.clone();
        let log = self.git_log;
        let (p, o) = (path.clone(), orig);
        let view = cx.new(|cx| DiffView::new(p, o, history, weak, log, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            move |this, _, ev: &DiffViewEvent, window, cx| this.on_diff_event(uid, ev, window, cx),
        );
        let tab = EditorTab {
            uid,
            language: language_for(&path),
            path,
            root,
            state: None,
            load_error: None,
            format: TextFormat {
                line_ending: teraclaw_editor::LineEnding::Lf,
                bom: false,
            },
            baseline: None,
            saved: Rope::new(),
            dirty: false,
            preview: false,
            read_only: None,
            lines: 0,
            banner: None,
            busy: false,
            diff: Some(view.clone()),
            md: None,
            autosave_task: None,
            _subs: vec![sub],
        };
        let at = self
            .active
            .map_or(self.tabs.len(), |a| (a + 1).min(self.tabs.len()));
        self.tabs.insert(at, tab);
        self.active = Some(at);
        let focus = view.read(cx).focus.clone();
        if window.is_window_active() {
            window.focus(&focus, cx);
        }
        cx.emit(EditorEvent::TabsChanged);
        cx.notify();
        view
    }

    fn on_diff_event(
        &mut self,
        uid: u64,
        ev: &DiffViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            DiffViewEvent::OpenFile(path) => {
                let root = self.tab(uid).and_then(|t| t.root.clone());
                self.open_file(path.clone(), root, false, true, window, cx);
            }
            DiffViewEvent::FileWritten(path) => {
                // 同じファイルのエディタのタブ（保存していない変更は無い）を読み直す
                let uids: Vec<u64> = self
                    .tabs
                    .iter()
                    .filter(|t| t.diff.is_none() && &t.path == path)
                    .map(|t| t.uid)
                    .collect();
                for u in uids {
                    self.check_external(u, window, cx);
                }
                cx.emit(EditorEvent::FileWritten(path.clone()));
            }
            DiffViewEvent::Notice(n) => cx.emit(EditorEvent::Notice(n.clone())),
        }
    }

    /// `path` を開いているエディタのタブに、保存していない変更があるか。
    pub fn is_dirty_path(&self, path: &Path) -> bool {
        self.tabs
            .iter()
            .any(|t| t.diff.is_none() && t.dirty && t.path == path)
    }

    /// 開いているファイル（エディタ・差分のタブ。監視の範囲の材料）。
    pub fn open_paths(&self) -> Vec<PathBuf> {
        self.tabs.iter().map(|t| t.path.clone()).collect()
    }

    /// 選んでいるタブが差分のタブならその中身。
    pub fn active_diff(&self) -> Option<Entity<DiffView>> {
        self.active_tab().and_then(|t| t.diff.clone())
    }

    /// 監視の知らせ: 変わったファイルのエディタのタブを調べ（未編集なら読み直し、編集中なら帯）、
    /// 差分のタブを作り直す。
    pub fn on_fs_changed(
        &mut self,
        paths: &std::collections::BTreeSet<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut files: Vec<u64> = Vec::new();
        let mut diffs: Vec<Entity<DiffView>> = Vec::new();
        for t in &self.tabs {
            let hit = paths.contains(&t.path);
            match &t.diff {
                Some(d) => {
                    let orig_hit = d.read(cx).orig.as_ref().is_some_and(|o| paths.contains(o));
                    if hit || orig_hit {
                        diffs.push(d.clone());
                    }
                }
                None if hit => files.push(t.uid),
                None => {}
            }
        }
        for uid in files {
            self.check_external(uid, window, cx);
        }
        for d in diffs {
            d.update(cx, |d, cx| d.reload(cx));
        }
    }

    /// Git の状態が変わった（HEAD・index）: 差分のタブを作り直す（HEAD の側が変わりうる）。
    pub fn reload_diffs(&mut self, cx: &mut Context<Self>) {
        let diffs: Vec<Entity<DiffView>> =
            self.tabs.iter().filter_map(|t| t.diff.clone()).collect();
        for d in diffs {
            d.update(cx, |d, cx| d.reload(cx));
        }
    }

    fn load(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(uid) else { return };
        let path = tab.path.clone();
        let limits = self.limits;
        let started = Instant::now();
        let task = cx
            .background_executor()
            .spawn(async move { teraclaw_editor::open(&path, limits) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let read_ms = started.elapsed().as_secs_f64() * 1000.0;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_load(uid, result, read_ms, started, window, cx)
            });
        })
        .detach();
    }

    fn finish_load(
        &mut self,
        uid: u64,
        result: Result<teraclaw_editor::Opened, teraclaw_editor::OpenError>,
        read_ms: f64,
        started: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let log = self.log;
        let Some(tab) = self.tab_mut(uid) else { return };
        let opened = match result {
            Ok(o) => o,
            Err(e) => {
                if log {
                    stat(&format!("editor_open result=error reason={e:?}"));
                }
                tab.load_error = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let create_started = Instant::now();
        let lang = tab.language.id;
        let lines = opened.lines;
        let bytes = opened.baseline.size;
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang)
                .default_value(opened.text)
        });
        let create_ms = create_started.elapsed().as_secs_f64() * 1000.0;
        let saved = state.read(cx).text().clone();
        let sub_change = cx.subscribe_in(&state, window, move |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                this.on_change(uid, cx);
            }
        });
        // カーソルの移動を G に出すため（窓は描き直すときに全体を描くので、知らせるだけ）
        let sub_observe = cx.observe(&state, |_, _, cx| cx.notify());
        // エディタからフォーカスが外れたら自動保存（S4c）
        let focus_handle = state.read(cx).focus_handle(cx);
        let sub_blur = cx.on_focus_out(&focus_handle, window, move |this, _, _, cx| {
            this.autosave(uid, AutosaveTrigger::FocusLost, cx);
        });
        let Some(tab) = self.tab_mut(uid) else { return };
        tab.state = Some(state.clone());
        tab.format = opened.format;
        tab.baseline = Some(opened.baseline);
        tab.saved = saved;
        tab.read_only = opened.read_only;
        tab.lines = lines;
        tab._subs = vec![sub_change, sub_observe, sub_blur];
        // 言語サーバー（S4e）: 書けるタブだけ（読み取り専用・UTF-8 でないものは渡さない）
        let attach = tab.read_only.is_none().then(|| tab.path.clone());
        if let (Some(path), Some(hub)) = (attach, self.lsp.clone()) {
            hub.update(cx, |h, cx| h.attach(&path, &state, cx));
        }
        let Some(tab) = self.tab_mut(uid) else { return };
        if log {
            stat(&format!(
                "editor_open result=ok lines={lines} bytes={bytes} read_ms={read_ms:.1} create_ms={create_ms:.1} line_ending={} read_only={}",
                opened.format.line_ending.label(),
                tab.read_only.is_some()
            ));
            if !self.style_logged {
                self.style_logged = true;
                let st = state.clone();
                let style = self.style.clone();
                // 行の高さは描いた後に決まるので、少し待ってから読む
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1500))
                        .await;
                    let _ = this.update(cx, |_, cx| {
                        stat(&format!(
                            "editor_style font_family={:?} font_size={:?} line_height={:?} line_height_px={:?}",
                            style.font_family.as_ref().map(|f| f.to_string()),
                            style.font_size,
                            style.line_height,
                            st.read(cx).line_height().map(f32::from)
                        ));
                    });
                })
                .detach();
            }
            window.on_next_frame(move |_, _| {
                stat(&format!(
                    "editor_first_frame lines={lines} since_open_ms={:.1}",
                    started.elapsed().as_secs_f64() * 1000.0
                ));
            });
        }
        let is_active = self.active_tab().is_some_and(|t| t.uid == uid);
        if is_active {
            if let Some(edit) = self.initial_edit.take() {
                self.apply_initial_edit(&state, edit, window, cx);
            }
            if self.focus.is_focused(window) {
                self.focus_editor(window, cx);
            }
        }
        cx.notify();
    }

    fn apply_initial_edit(
        &mut self,
        state: &Entity<EditorState>,
        edit: InitialEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        state.update(cx, |s, cx| {
            if let Some((line, col)) = edit.cursor {
                s.set_cursor_position(Position::new(line - 1, col - 1), window, cx);
            }
            if let Some(text) = &edit.insert {
                s.insert(text.clone(), window, cx);
            }
        });
        // set_cursor_position はフォーカスを置くので、裏の窓では外す（点滅で描き直し続けないため）
        if !window.is_window_active() {
            self.refocus = true;
            window.focus(&self.focus, cx);
        }
    }

    fn on_change(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.uid == uid) else {
            return;
        };
        let Some(state) = &tab.state else { return };
        let dirty = *state.read(cx).text() != tab.saved;
        let mut changed = false;
        if dirty != tab.dirty {
            tab.dirty = dirty;
            changed = true;
        }
        // 編集したら仮のタブを固定にする（Zed と同じ）
        if dirty && tab.preview {
            tab.preview = false;
            changed = true;
        }
        // 「編集が止まって N ミリ秒後」の自動保存（S4c）: 編集のたびに待ちを置き直す
        if let AutosaveMode::AfterDelay(delay) = self.autosave {
            tab.autosave_task = dirty.then(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ =
                        this.update(cx, |this, cx| this.autosave(uid, AutosaveTrigger::Idle, cx));
                })
            });
        }
        if changed {
            cx.emit(EditorEvent::TabsChanged);
            cx.notify();
        }
    }

    // ---- 選ぶ・閉じる ----

    pub fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        let changed = self.active != Some(i);
        let previous = self.active_tab().map(|t| t.uid);
        self.active = Some(i);
        let uid = self.tabs[i].uid;
        if changed {
            // 別のタブを選んだ: 前のタブはフォーカスを失ったのと同じ（自動保存。S4c）
            if let Some(prev) = previous {
                self.autosave(prev, AutosaveTrigger::FocusLost, cx);
            }
            // タブを選んだら外部の変更を調べる（差分のタブは作り直す。監視の外の変更も拾う）
            self.check_external(uid, window, cx);
            if let Some(d) = self.tabs[i].diff.clone() {
                d.update(cx, |d, cx| d.reload(cx));
            }
            cx.emit(EditorEvent::TabsChanged);
        }
        cx.notify();
    }

    /// タブを閉じる。変更があれば Save / Don’t Save / Cancel を聞く。
    pub fn request_close(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(i) else { return };
        if !tab.dirty {
            self.close_tab(tab.uid, window, cx);
            return;
        }
        let uid = tab.uid;
        let name = tab.name();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Do you want to save the changes you made to “{name}”?"),
            Some("Your changes will be lost if you don’t save them."),
            &[
                PromptButton::ok("Save"),
                PromptButton::new("Don’t Save"),
                PromptButton::cancel("Cancel"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = answer.await else { return };
            match choice {
                0 => {
                    let Ok(task) = this.update(cx, |this, cx| {
                        this.save(uid, SaveMode::CheckConflict, RecordKind::Save, cx)
                    }) else {
                        return;
                    };
                    if task.await {
                        let _ =
                            this.update_in(cx, |this, window, cx| this.close_tab(uid, window, cx));
                    }
                }
                1 => {
                    let _ = this.update_in(cx, |this, window, cx| this.close_tab(uid, window, cx));
                }
                _ => {}
            }
        })
        .detach();
    }

    fn close_tab(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t.uid == uid) else {
            return;
        };
        let had_focus = self.contains_focus(window, cx);
        let removed = self.tabs.remove(i);
        if removed.state.is_some()
            && let Some(hub) = self.lsp.clone()
        {
            hub.update(cx, |h, cx| h.detach(&removed.path, cx));
        }
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(a) if a > i => Some(a - 1),
            Some(a) if a == i => Some(i.min(self.tabs.len() - 1)),
            other => other,
        };
        if let Some(a) = self.active {
            self.activate(a, window, cx);
        }
        if had_focus {
            self.focus_editor(window, cx);
        }
        cx.emit(EditorEvent::TabsChanged);
        cx.notify();
    }

    /// 選んでいるタブを閉じる（⌘W。タブが無ければ `false`）。
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.active {
            Some(i) => {
                self.request_close(i, window, cx);
                true
            }
            None => false,
        }
    }

    // ---- 保存 ----

    /// 選んでいるタブを保存する（⌘S）。
    pub fn save_active(&mut self, cx: &mut Context<Self>) {
        if let Some(uid) = self.active_tab().map(|t| t.uid) {
            self.save(uid, SaveMode::CheckConflict, RecordKind::Save, cx)
                .detach();
        }
    }

    /// 変更のあるタブを全部保存する。全部成功したら `true`。
    pub fn save_all(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        let tasks: Vec<Task<bool>> = self
            .tabs
            .iter()
            .filter(|t| t.dirty)
            .map(|t| t.uid)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|uid| self.save(uid, SaveMode::CheckConflict, RecordKind::Save, cx))
            .collect();
        cx.spawn(async move |_, _| {
            let mut ok = true;
            for t in tasks {
                ok &= t.await;
            }
            ok
        })
    }

    /// タブを保存する。成功したら `true`（衝突・失敗は帯に出す）。`kind` は記録の種類
    /// （⌘S は `Save`、上書きは `Overwrite` に替える、自動保存は `AutoSave`）。
    fn save(
        &mut self,
        uid: u64,
        mode: SaveMode,
        kind: RecordKind,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(history) = self.history.clone() else {
            cx.emit(EditorEvent::Notice(
                "Cannot save: there is no settings folder for the save history.".into(),
            ));
            return Task::ready(false);
        };
        let log = self.log;
        let Some(tab) = self.tab_mut(uid) else {
            return Task::ready(false);
        };
        if tab.busy {
            return Task::ready(false);
        }
        let (Some(state), Some(expected)) = (tab.state.clone(), tab.baseline.clone()) else {
            return Task::ready(false);
        };
        if let Some(reason) = &tab.read_only {
            if log {
                stat("editor_save result=readonly");
            }
            let msg = format!("Cannot save. {reason}");
            cx.emit(EditorEvent::Notice(msg));
            return Task::ready(false);
        }
        let rope = state.read(cx).text().clone();
        let bytes = tab.format.encode(&rope.to_string());
        let path = tab.path.clone();
        tab.busy = true;
        let kind = match mode {
            SaveMode::CheckConflict => kind,
            SaveMode::Overwrite => RecordKind::Overwrite,
        };
        let auto = kind == RecordKind::AutoSave;
        let task = cx.background_executor().spawn(async move {
            teraclaw_editor::save(
                SaveRequest {
                    path: &path,
                    bytes: &bytes,
                    expected: &expected,
                    mode,
                    kind,
                },
                &history,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| this.finish_save(uid, rope, auto, result, cx))
                .unwrap_or(false)
        })
    }

    fn finish_save(
        &mut self,
        uid: u64,
        rope: Rope,
        auto: bool,
        result: Result<teraclaw_editor::Saved, SaveError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let log = self.log;
        let Some(tab) = self.tab_mut(uid) else {
            return false;
        };
        tab.busy = false;
        let name = tab.name();
        let ok = match result {
            Ok(saved) => {
                let path = tab.path.clone();
                if let Some(hub) = self.lsp.clone() {
                    hub.update(cx, |h, cx| h.saved(&path, cx));
                }
                let Some(tab) = self.tab_mut(uid) else {
                    return false;
                };
                tab.baseline = Some(saved.baseline);
                tab.dirty = tab
                    .state
                    .as_ref()
                    .is_some_and(|s| *s.read(cx).text() != rope);
                tab.saved = rope;
                tab.preview = false;
                tab.banner = None;
                if log {
                    stat(&format!(
                        "editor_save result=ok bytes={} record={} auto={auto} merged={}",
                        tab.baseline.as_ref().map_or(0, |b| b.size),
                        saved.record.is_some(),
                        saved.merged
                    ));
                }
                // 自動保存は黙って行う（Zed と同じ）。記録の失敗だけは知らせる
                match (saved.record_warning, auto) {
                    (Some(w), _) => cx.emit(EditorEvent::Notice(w)),
                    (None, false) => cx.emit(EditorEvent::Notice(format!("Saved “{name}”"))),
                    (None, true) => {}
                }
                cx.emit(EditorEvent::TabsChanged);
                true
            }
            Err(SaveError::Conflict(c)) => {
                if log {
                    stat(&format!(
                        "editor_save result=conflict deleted={} auto={auto}",
                        c == Conflict::Deleted
                    ));
                }
                tab.banner = Some(Banner::SaveConflict {
                    deleted: c == Conflict::Deleted,
                });
                self.schedule_auto_resolve(uid, cx);
                false
            }
            Err(e) => {
                if log {
                    stat(&format!("editor_save result=error reason={e:?}"));
                }
                tab.banner = Some(Banner::Error(e.to_string()));
                false
            }
        };
        cx.notify();
        ok
    }

    /// 帯の選択肢を押す。
    pub fn resolve(
        &mut self,
        uid: u64,
        choice: Resolve,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab_mut(uid) else { return };
        let banner = tab.banner.clone();
        match (banner, choice) {
            (Some(Banner::SaveConflict { .. }), Resolve::Overwrite) => {
                tab.banner = None;
                self.save(uid, SaveMode::Overwrite, RecordKind::Overwrite, cx)
                    .detach();
            }
            (Some(Banner::RevertConflict), Resolve::Overwrite) => {
                tab.banner = None;
                self.revert(uid, SaveMode::Overwrite, window, cx);
            }
            (Some(_), Resolve::Reload) => {
                tab.banner = None;
                self.reload(uid, window, cx);
            }
            (Some(_), _) => tab.banner = None,
            (None, _) => {}
        }
        cx.notify();
    }

    fn schedule_auto_resolve(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some((choice, after)) = self.auto_resolve.take() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs_f64(after.max(0.0)))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pending_resolve = Some((uid, choice));
                cx.notify();
            });
        })
        .detach();
    }

    // ---- 読み直し・外部の変更 ----

    /// ディスクの内容で読み直す（編集中の内容は捨てる。帯の Reload）。
    fn reload(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(uid) else { return };
        let path = tab.path.clone();
        let limits = self.limits;
        let task = cx
            .background_executor()
            .spawn(async move { teraclaw_editor::open(&path, limits) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(o) => this.replace_text(uid, o, window, cx),
                Err(e) => {
                    if let Some(t) = this.tab_mut(uid) {
                        t.banner = Some(Banner::Error(e.to_string()));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 読み直した・戻した内容でエディタを置き換える（カーソルの行はできるだけ保つ）。
    fn replace_text(
        &mut self,
        uid: u64,
        o: teraclaw_editor::Opened,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab_mut(uid) else { return };
        let Some(state) = tab.state.clone() else {
            return;
        };
        let read_only = o.read_only.clone();
        let saved = state.update(cx, |s, cx| {
            let pos = s.cursor_position();
            s.set_value(o.text, window, cx);
            let max_line = s.text().lines_len().saturating_sub(1) as u32;
            s.set_cursor_position(Position::new(pos.line.min(max_line), 0), window, cx);
            s.text().clone()
        });
        if !window.is_window_active() {
            self.refocus = true;
            window.focus(&self.focus, cx);
        }
        if self.log {
            stat(&format!("editor_reload lines={}", o.lines));
        }
        if let Some(hub) = self.lsp.clone()
            && let Some(path) = self.tab(uid).map(|t| t.path.clone())
        {
            hub.update(cx, |h, cx| h.text_replaced(&path, cx));
        }
        let Some(tab) = self.tab_mut(uid) else { return };
        tab.saved = saved;
        tab.format = o.format;
        tab.baseline = Some(o.baseline);
        tab.lines = o.lines;
        tab.read_only = read_only;
        tab.dirty = false;
        tab.banner = None;
        // プレビューを出していれば、読み直した内容に入れ替える
        if let Some(md) = &tab.md {
            let text = tab.saved.to_string();
            md.state.update(cx, |s, cx| s.set_text(&text, cx));
        }
        cx.emit(EditorEvent::TabsChanged);
        cx.notify();
    }

    /// 外で変わったかを調べる（タブを選んだ時・窓が前面に戻った時）。変更が無ければ静かに読み直し、
    /// 編集中なら帯で知らせる。
    pub fn check_external(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(uid) else { return };
        if tab.busy || !tab.loaded() {
            return;
        }
        let Some(baseline) = tab.baseline.clone() else {
            return;
        };
        let path = tab.path.clone();
        let limits = self.limits;
        let task = cx.background_executor().spawn(async move {
            match teraclaw_editor::check_disk(&path, &baseline) {
                Ok(DiskCheck::Changed { baseline, bytes }) => {
                    let modified = baseline.modified;
                    (
                        Ok(DiskCheck::Changed {
                            baseline,
                            bytes: Vec::new(),
                        }),
                        Some(teraclaw_editor::decode(&bytes, modified, limits)),
                    )
                }
                other => (other, None),
            }
        });
        let log = self.log;
        cx.spawn_in(window, async move |this, cx| {
            let (check, decoded) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(tab) = this.tab_mut(uid) else { return };
                if tab.busy {
                    return;
                }
                match check {
                    Ok(DiskCheck::Unchanged) | Err(_) => {}
                    Ok(DiskCheck::Deleted) => {
                        if log {
                            stat("editor_check result=deleted");
                        }
                        if tab.banner.is_none() {
                            tab.banner = Some(Banner::ChangedOnDisk { deleted: true });
                        }
                    }
                    Ok(DiskCheck::Changed { .. }) => {
                        if log {
                            stat(&format!("editor_check result=changed dirty={}", tab.dirty));
                        }
                        if tab.dirty {
                            tab.banner = Some(Banner::ChangedOnDisk { deleted: false });
                        } else {
                            let name = tab.name();
                            match decoded {
                                Some(Ok(o)) => {
                                    this.replace_text(uid, o, window, cx);
                                    cx.emit(EditorEvent::Notice(format!(
                                        "Reloaded “{name}” (it changed on disk)"
                                    )));
                                }
                                Some(Err(e)) => tab.banner = Some(Banner::Error(e.to_string())),
                                None => {}
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 選んでいるタブで GPUI Kit の Enter のアクションを送る（試験用の `TERACLAW_UI_EDITOR_ENTER_AFTER`。
    /// Return キーと同じ処理で、OS の合成イベントではない）。
    pub fn press_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.active_state() {
            state.update(cx, |s, cx| s.focus(window, cx));
            window.dispatch_action(
                Box::new(gpui_kit::component::input::Enter {
                    secondary: false,
                    shift: false,
                }),
                cx,
            );
        }
    }

    /// 選んでいるタブの外部の変更を調べる（試験用の `TERACLAW_UI_EDITOR_CHECK_AFTER`）。
    pub fn check_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(uid) = self.active_tab().map(|t| t.uid) {
            self.check_external(uid, window, cx);
        }
    }

    // ---- 自動保存（S4c） ----

    /// 自動保存してよければ保存する（判定はコアの `teraclaw_editor::autosave::decide`）。
    pub fn autosave(&mut self, uid: u64, trigger: AutosaveTrigger, cx: &mut Context<Self>) {
        let mode = self.autosave;
        let log = self.log;
        let Some(tab) = self.tab(uid) else { return };
        let facts = TabFacts {
            dirty: tab.dirty,
            loaded: tab.loaded(),
            read_only: tab.read_only.is_some(),
            banner: tab.banner.is_some(),
            busy: tab.busy,
            diff_tab: tab.diff.is_some(),
            load_error: tab.load_error.is_some(),
        };
        match teraclaw_editor::autosave::decide(mode, trigger, facts) {
            Ok(()) => {
                if log {
                    stat(&format!(
                        "autosave trigger={trigger:?} mode={} result=save",
                        mode.label()
                    ));
                }
                self.save(uid, SaveMode::CheckConflict, RecordKind::AutoSave, cx)
                    .detach();
            }
            Err(skip) => {
                // 変更の無いタブ・関係の無いきっかけは数が多いので記録しない
                if log
                    && !matches!(
                        skip,
                        teraclaw_editor::AutosaveSkip::NotDirty
                            | teraclaw_editor::AutosaveSkip::NotThisTrigger
                            | teraclaw_editor::AutosaveSkip::NotAFileTab
                    )
                {
                    stat(&format!(
                        "autosave trigger={trigger:?} mode={} result=skip reason={}",
                        mode.label(),
                        skip.label()
                    ));
                }
            }
        }
    }

    /// 窓が裏に回ったときの自動保存を行う（試験用の `TERACLAW_UI_EDITOR_DEACTIVATE_AFTER`）。
    pub fn autosave_window_deactivated(&mut self, cx: &mut Context<Self>) {
        let uids: Vec<u64> = self.tabs.iter().map(|t| t.uid).collect();
        for uid in uids {
            self.autosave(uid, AutosaveTrigger::WindowDeactivated, cx);
        }
    }

    /// 選んでいるタブのエディタにフォーカスを置き、少し後にパネルへ移す（ほかの区画を押したのと同じ。
    /// 試験用の `TERACLAW_UI_EDITOR_BLUR_AFTER`）。
    ///
    /// GPUI は裏の窓ではフォーカスの出来事を送らない（gpui-pre 0.3.16 の `window.rs` の
    /// `WindowFocusEvent` は、窓が前面でないとき前後のフォーカスの経路を空にする）。そのため裏の窓では、
    /// `on_focus_out` の購読が呼ぶのと同じ [`Self::autosave`]（`FocusLost`）を直接呼ぶ。
    pub fn focus_then_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.active_state() else {
            return;
        };
        if !window.is_window_active() {
            if let Some(uid) = self.active_tab().map(|t| t.uid) {
                if self.log {
                    stat("autosave_blur simulated=true reason=window_inactive");
                }
                self.autosave(uid, AutosaveTrigger::FocusLost, cx);
            }
            return;
        }
        state.update(cx, |s, cx| s.focus(window, cx));
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let focus = this.focus.clone();
                window.focus(&focus, cx);
                if !window.is_window_active() {
                    this.refocus = false;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 選んでいるタブのカーソルの位置に文字を入れる（試験用。Kit の `insert` で、合成のキーではない）。
    /// 選んでいるタブのカーソルの位置で補完を求める（S4e の確認用。Kit の ShowCompletions と同じ）。
    pub fn show_completions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.active_state() {
            state.update(cx, |s, cx| s.show_completions(window, cx));
            if !window.is_window_active() {
                self.refocus = true;
                window.focus(&self.focus, cx);
            }
        }
    }

    pub fn type_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.active_state() {
            state.update(cx, |s, cx| s.insert(text.to_owned(), window, cx));
            if !window.is_window_active() {
                self.refocus = true;
                window.focus(&self.focus, cx);
            }
        }
    }

    // ---- 木のファイル操作との連動（S4c） ----

    /// 保存していない変更のあるファイル（木でゴミ箱に入れる前の確かめ）。
    pub fn dirty_paths(&self) -> Vec<PathBuf> {
        self.tabs
            .iter()
            .filter(|t| t.dirty && t.diff.is_none())
            .map(|t| t.path.clone())
            .collect()
    }

    /// 木でファイル・フォルダが動いた（名前の変更・移動・その取り消し）: 開いているタブのパスを
    /// 書き換える（中身・編集・基準はそのまま）。
    pub fn on_paths_moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let mut changed = false;
        for t in &mut self.tabs {
            if t.diff.is_some() {
                continue;
            }
            if let Some(p) = teraclaw_files::ops::rebase(&t.path, from, to) {
                if let Some(hub) = self.lsp.clone() {
                    let old = t.path.clone();
                    let new = p.clone();
                    hub.update(cx, |h, cx| h.renamed(&old, &new, cx));
                }
                t.path = p;
                changed = true;
            }
        }
        if changed {
            cx.emit(EditorEvent::TabsChanged);
            cx.notify();
        }
    }

    /// 木でファイル・フォルダが消えた（ゴミ箱・新規の取り消し）: そのパスのタブの外の変更を調べる
    /// （編集していなければ「消えた」の帯、編集中なら内容を残して帯で知らせる）。
    pub fn on_paths_removed(
        &mut self,
        removed: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let uids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| t.diff.is_none() && t.path.starts_with(removed))
            .map(|t| t.uid)
            .collect();
        for uid in uids {
            self.check_external(uid, window, cx);
        }
    }

    // ---- Markdown のソース ⇄ プレビュー（S4c。R-030） ----

    /// ⌘⇧V: 選んでいるタブが Markdown なら、ソースとプレビューを切り替える（位置を保つ）。
    pub fn toggle_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let log = self.log;
        let Some(tab) = self.active_tab() else { return };
        let uid = tab.uid;
        if tab.diff.is_some() || !teraclaw_editor::markdown::is_markdown(&tab.path) {
            cx.emit(EditorEvent::Notice(
                "Markdown preview is available for .md files.".into(),
            ));
            return;
        }
        let Some(editor) = tab.state.clone() else {
            return;
        };
        let showing = tab.md.as_ref().is_some_and(|m| m.showing);
        if showing {
            self.show_source(uid, editor, window, cx);
        } else {
            let text = editor.read(cx).text().to_string();
            let cursor = editor.read(cx).cursor();
            let started = Instant::now();
            let Some(tab) = self.tab_mut(uid) else { return };
            let state = match &tab.md {
                Some(m) => {
                    let st = m.state.clone();
                    // 内容が変わっていれば入れ替える（解析は Kit が裏のスレッドで行う）
                    st.update(cx, |s, cx| {
                        if s.rendered_text().source() != text {
                            s.set_text(&text, cx);
                        }
                    });
                    st
                }
                // hit_testable: プレビューの上端の位置からソースの位置を引く（ソースへ戻るとき）
                None => cx.new(|cx| {
                    TextViewState::markdown(&text, cx)
                        .scrollable(true)
                        .hit_testable(true)
                }),
            };
            tab.md = Some(MdPreview {
                state: state.clone(),
                showing: true,
                revealing: None,
                cursor,
                interacted: false,
            });
            window.focus(&self.focus, cx);
            if log {
                stat(&format!(
                    "md_toggle to=preview bytes={} cursor={cursor}",
                    text.len()
                ));
            }
            // 解析が終わるのを待って、カーソルの位置をプレビューで見せる
            let task = cx.spawn_in(window, async move |this, cx| {
                for _ in 0..120 {
                    let ready = this
                        .update(cx, |_, cx| state.read(cx).rendered_text().source() == text)
                        .unwrap_or(false);
                    if ready {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(16))
                        .await;
                }
                let _ = this.update(cx, |_, cx| {
                    let rendered = state.read(cx).rendered_text();
                    let target = teraclaw_editor::markdown::reveal_candidates(&text, cursor, 40)
                        .into_iter()
                        .find_map(|r| rendered.range_for_source(r));
                    let ok = target.as_ref().is_some_and(|t| {
                        state.update(cx, |s, cx| s.reveal_range(t.start..t.start, cx).is_ok())
                    });
                    if log {
                        stat(&format!(
                            "md_reveal parsed_ms={:.1} source_cursor={cursor} rendered={:?} ok={ok}",
                            started.elapsed().as_secs_f64() * 1000.0,
                            target
                        ));
                    }
                });
            });
            if let Some(m) = self.tab_mut(uid).and_then(|t| t.md.as_mut()) {
                m.revealing = Some(task);
            }
        }
        cx.notify();
    }

    /// プレビューからソースへ。利用者がプレビューを動かし、元のカーソルが見えなくなっていれば、
    /// プレビューの上端に見えている段落の元の位置へカーソルを置く。それ以外は元のカーソルのまま
    /// （`teraclaw_editor::markdown::cursor_after_preview`。開いたときの位置合わせが済んでいなくても、
    /// 先頭へ飛ばさない）。
    fn show_source(
        &mut self,
        uid: u64,
        editor: Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let log = self.log;
        let Some(tab) = self.tab_mut(uid) else { return };
        let Some(md) = tab.md.as_mut() else { return };
        md.showing = false;
        md.revealing = None;
        let (original, interacted) = (md.cursor, md.interacted);
        let preview = md.state.read(cx);
        let bounds = preview.bounds();
        let cursor_visible = preview
            .bounds_for_source_offset(original, CaretAffinity::Downstream)
            .is_some_and(|b| b.top() >= bounds.top() && b.bottom() <= bounds.bottom());
        // 上端から下へ 6 px ずつ探す（段落の間の空きや余白では何も当たらないため）。最長 240 px
        let top_hit = (0..40).find_map(|i| {
            let probe = point(
                bounds.origin.x + px(24.),
                bounds.origin.y + px(8. + 6. * i as f32),
            );
            preview.source_offset_for_point(probe).map(|h| h.offset())
        });
        let target = teraclaw_editor::markdown::cursor_after_preview(
            original,
            interacted,
            cursor_visible,
            top_hit,
        );
        if let Some(offset) = target {
            editor.update(cx, |s, cx| {
                let pos = s.text().offset_to_position(offset);
                s.set_cursor_position(pos, window, cx);
            });
        }
        if log {
            let after = editor.read(cx).cursor();
            stat(&format!(
                "md_toggle to=source interacted={interacted} cursor_visible={cursor_visible} top_hit={top_hit:?} cursor_before={original} cursor_after={after}"
            ));
        }
        if window.is_window_active() {
            editor.update(cx, |s, cx| s.focus(window, cx));
        } else {
            self.refocus = true;
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn mark_md_interacted(&mut self, uid: u64) {
        if let Some(m) = self.tab_mut(uid).and_then(|t| t.md.as_mut())
            && m.showing
        {
            m.interacted = true;
        }
    }

    // ---- 直前の保存の取り消し ----

    /// Revert Last Save。編集中の変更があれば確認する（`confirm` が偽なら聞かない。試験用）。
    pub fn revert_active(&mut self, confirm: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let uid = tab.uid;
        if !tab.loaded() {
            return;
        }
        if confirm {
            let name = tab.name();
            let detail = if tab.dirty {
                "The file on disk goes back to its content before your last save, and your unsaved edits in this tab are discarded. The current content is kept in the save history."
            } else {
                "The file on disk goes back to its content before your last save. The current content is kept in the save history."
            };
            let answer = window.prompt(
                PromptLevel::Warning,
                &format!("Revert “{name}” to before the last save?"),
                Some(detail),
                &[PromptButton::ok("Revert"), PromptButton::cancel("Cancel")],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                if matches!(answer.await, Ok(0)) {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.revert(uid, SaveMode::CheckConflict, window, cx)
                    });
                }
            })
            .detach();
        } else {
            self.revert(uid, SaveMode::CheckConflict, window, cx);
        }
    }

    fn revert(&mut self, uid: u64, mode: SaveMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.history.clone() else {
            return;
        };
        let Some(tab) = self.tab_mut(uid) else { return };
        if tab.busy {
            return;
        }
        tab.busy = true;
        let path = tab.path.clone();
        let limits = self.limits;
        let task = cx.background_executor().spawn(async move {
            teraclaw_editor::revert_last(&path, mode, &history).map(|r| {
                let decoded = teraclaw_editor::decode(&r.bytes, r.saved.baseline.modified, limits);
                (r, decoded)
            })
        });
        let log = self.log;
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(tab) = this.tab_mut(uid) else { return };
                tab.busy = false;
                let name = tab.name();
                match result {
                    Ok((_, Ok(o))) => {
                        if log {
                            stat("editor_revert result=ok");
                        }
                        this.replace_text(uid, o, window, cx);
                        cx.emit(EditorEvent::Notice(format!(
                            "Reverted “{name}” to before the last save"
                        )));
                    }
                    Ok((_, Err(e))) => {
                        // 書き戻しは済んだが、その内容をエディタで開けない（バイナリ等）
                        tab.banner = Some(Banner::Error(format!(
                            "Reverted on disk, but the restored content cannot be shown: {e}"
                        )));
                    }
                    Err(SaveError::Conflict(_)) => {
                        if log {
                            stat("editor_revert result=conflict");
                        }
                        tab.banner = Some(Banner::RevertConflict);
                    }
                    Err(e @ (SaveError::NothingToRevert | SaveError::NoContentToRestore)) => {
                        if log {
                            stat(&format!("editor_revert result=none reason={e:?}"));
                        }
                        cx.emit(EditorEvent::Notice(e.to_string()));
                    }
                    Err(e) => {
                        if log {
                            stat(&format!("editor_revert result=error reason={e:?}"));
                        }
                        tab.banner = Some(Banner::Error(e.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- 描画 ----

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let mut bar = h_flex()
            .h(px(TAB_H))
            .flex_none()
            .w_full()
            .bg(t.tab_bar)
            .border_b_1()
            .border_color(t.border)
            .overflow_hidden();
        if self.tabs.is_empty() {
            return bar.child(
                div()
                    .h_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .text_size(px(TEXT_SMALL + 1.0))
                    .bg(t.tab_active)
                    .text_color(t.tab_active_foreground)
                    .mb(px(-1.0))
                    .border_r_1()
                    .border_color(t.border)
                    .child("Editor"),
            );
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            let active = self.active == Some(i);
            bar = bar.child(
                h_flex()
                    .id(("editor-tab", tab.uid))
                    .h_full()
                    .min_w(px(56.))
                    .max_w(px(200.))
                    .flex_shrink(1.0)
                    .pl_2()
                    .pr_1()
                    .gap_1()
                    .items_center()
                    .border_r_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .text_size(px(TEXT_SMALL + 1.0))
                    .when(active, |d| {
                        d.bg(t.tab_active)
                            .text_color(t.tab_active_foreground)
                            .mb(px(-1.0))
                    })
                    .when(!active, |d| {
                        d.bg(t.tab)
                            .text_color(t.tab_foreground)
                            .hover(|s| s.bg(t.list_hover))
                    })
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.activate(i, window, cx);
                        // タブのダブルクリックで仮のタブを固定にする（Zed と同じ）
                        if ev.click_count() >= 2
                            && let Some(t) = this.tabs.get_mut(i)
                            && t.preview
                        {
                            t.preview = false;
                            cx.emit(EditorEvent::TabsChanged);
                        }
                    }))
                    .when(tab.diff.is_some(), |d| {
                        d.child(
                            svg()
                                .path("icons/file-diff.svg")
                                .size(px(11.))
                                .flex_none()
                                .text_color(t.muted_foreground),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(tab.preview, |d| d.italic())
                            .when(tab.load_error.is_some(), |d| d.text_color(t.danger))
                            .child(tab.name()),
                    )
                    .when(tab.dirty, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .size(px(7.))
                                .rounded_full()
                                .bg(t.foreground.opacity(0.7)),
                        )
                    })
                    .child(
                        div()
                            .id(("editor-tab-close", tab.uid))
                            .flex_none()
                            .p_0p5()
                            .rounded_sm()
                            .hover(|s| s.bg(t.muted))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.request_close(i, window, cx);
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(10.))
                                    .text_color(t.muted_foreground),
                            ),
                    ),
            );
        }
        bar
    }

    /// タブの下のパスの行（Zed のパンくずに相当）と、読み取り専用の印。
    fn render_path_row(&self, tab: &EditorTab, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let shown = tab
            .root
            .as_deref()
            .and_then(|r| {
                teraclaw_files::relative_path(r, &tab.path).map(|rel| {
                    format!(
                        "{} / {}",
                        teraclaw_files::folder_label(r),
                        rel.replace('/', " / ")
                    )
                })
            })
            .unwrap_or_else(|| tab.path.display().to_string());
        h_flex()
            .h(px(22.))
            .flex_none()
            .w_full()
            .px_2()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(t.border.opacity(0.6))
            .text_size(px(TEXT_SMALL))
            .text_color(t.muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(shown))
            .when(
                tab.diff.is_none() && teraclaw_editor::markdown::is_markdown(&tab.path),
                |d| {
                    let showing = tab.md.as_ref().is_some_and(|m| m.showing);
                    d.child(
                        div()
                            .id(("md-toggle", tab.uid))
                            .flex_none()
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .when(showing, |d| d.bg(t.muted).text_color(t.foreground))
                            .hover(|s| s.bg(t.list_hover))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.toggle_markdown(window, cx)
                            }))
                            .child(if showing { "Source" } else { "Preview" }),
                    )
                },
            )
            .when_some(tab.read_only.as_ref(), |d, r| {
                d.child(
                    div()
                        .flex_none()
                        .px_1()
                        .rounded_sm()
                        .bg(t.muted)
                        .child(match r {
                            ReadOnlyReason::TooManyLines { .. } => "Read-only (large file)",
                            ReadOnlyReason::NoWritePermission => "Read-only",
                            ReadOnlyReason::Locked => "Locked",
                        }),
                )
            })
    }

    fn render_banner(&self, tab: &EditorTab, cx: &mut Context<Self>) -> Option<Div> {
        let t = cx.theme().clone();
        let uid = tab.uid;
        let (text, buttons, danger): (String, Vec<(&'static str, Resolve, bool)>, bool) =
            match tab.banner.as_ref()? {
                Banner::SaveConflict { deleted: false } => (
                    "Not saved: this file changed on disk after you opened it. Reload discards your edits; Overwrite replaces the file (its current content is kept in the save history).".into(),
                    vec![
                        ("Reload", Resolve::Reload, false),
                        ("Overwrite", Resolve::Overwrite, true),
                        ("Cancel", Resolve::Cancel, false),
                    ],
                    false,
                ),
                Banner::SaveConflict { deleted: true } => (
                    "Not saved: this file was deleted on disk. Overwrite creates it again with your content.".into(),
                    vec![
                        ("Overwrite", Resolve::Overwrite, true),
                        ("Cancel", Resolve::Cancel, false),
                    ],
                    false,
                ),
                Banner::RevertConflict => (
                    "Not reverted: this file changed on disk after your last save. Overwrite reverts anyway (the current content is kept in the save history).".into(),
                    vec![
                        ("Overwrite", Resolve::Overwrite, true),
                        ("Cancel", Resolve::Cancel, false),
                    ],
                    false,
                ),
                Banner::ChangedOnDisk { deleted: false } => (
                    "This file changed on disk. Your unsaved edits are kept.".into(),
                    vec![
                        ("Reload", Resolve::Reload, false),
                        ("Keep My Edits", Resolve::Cancel, false),
                    ],
                    false,
                ),
                Banner::ChangedOnDisk { deleted: true } => (
                    "This file was deleted on disk. Your content is kept in this tab; saving creates the file again after you confirm.".into(),
                    vec![("Dismiss", Resolve::Cancel, false)],
                    false,
                ),
                Banner::Error(e) => (e.clone(), vec![("Dismiss", Resolve::Cancel, false)], true),
            };
        let mut row = h_flex()
            .w_full()
            .flex_none()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .bg(if danger {
                t.danger.opacity(0.12)
            } else {
                t.warning.opacity(0.15)
            })
            .border_b_1()
            .border_color(if danger {
                t.danger.opacity(0.4)
            } else {
                t.warning.opacity(0.5)
            })
            .text_size(px(TEXT_SMALL + 1.0))
            .child(
                svg()
                    .path("icons/triangle-alert.svg")
                    .size(px(13.))
                    .flex_none()
                    .text_color(if danger { t.danger } else { t.warning }),
            )
            .child(div().flex_1().min_w_0().child(text));
        for (label, choice, primary) in buttons {
            let b = Button::new(SharedString::from(format!("banner-{uid}-{label}")))
                .label(label)
                .xsmall()
                .on_click(
                    cx.listener(move |this, _, window, cx| this.resolve(uid, choice, window, cx)),
                );
            row = row.child(if primary { b.warning() } else { b });
        }
        Some(row)
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_1()
            .px_4()
            .text_color(t.muted_foreground)
            .child(div().text_size(px(TEXT)).child("No file open"))
            .child(
                div()
                    .text_size(px(TEXT_SMALL))
                    .opacity(0.8)
                    .text_center()
                    .child("Click a file in Files to open it (double-click keeps the tab open)."),
            )
    }
}

impl EditorPanel {
    /// 自動の選択（`pending_resolve`）を当てる（描画の中で、窓を受け取ってから行う）。
    fn take_pending_resolve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((uid, choice)) = self.pending_resolve.take() {
            self.resolve(uid, choice, window, cx);
        }
    }
}

impl Render for EditorPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.take_pending_resolve(window, cx);
        let t = cx.theme().clone();
        let mut root = v_flex()
            .id("editor-panel")
            .key_context("EditorPanel")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &crate::ToggleMarkdownPreview, window, cx| {
                    this.toggle_markdown(window, cx)
                }),
            )
            .size_full()
            .bg(t.background)
            .child(self.render_tab_bar(cx));
        let Some(tab) = self.active_tab() else {
            return root.child(self.render_empty(cx));
        };
        if let Some(d) = &tab.diff {
            return root.child(div().flex_1().min_h_0().child(d.clone()));
        }
        root = root.child(self.render_path_row(tab, cx));
        if let Some(b) = self.render_banner(tab, cx) {
            root = root.child(b);
        }
        let body: AnyElement =
            match (&tab.state, &tab.load_error) {
                (_, Some(err)) => v_flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .px_4()
                    .text_color(t.muted_foreground)
                    .child(div().text_size(px(TEXT)).child("Cannot open this file"))
                    .child(
                        div()
                            .text_size(px(TEXT_SMALL))
                            .opacity(0.9)
                            .text_center()
                            .child(err.clone()),
                    )
                    .into_any_element(),
                (Some(_), None) if tab.md.as_ref().is_some_and(|m| m.showing) => {
                    let md = tab.md.as_ref().map(|m| m.state.clone());
                    let uid = tab.uid;
                    div()
                        .id("md-preview")
                        .flex_1()
                        .min_h_0()
                        .px_4()
                        .py_2()
                        // 利用者がプレビューを動かした・押した（ソースへ戻るときの位置の決め方に使う）
                        // （スクロールは `on_scroll`（バブル段階）では拾えない: TextView 内の一覧が先に処理して
                        // 止めるため、キャプチャ段階で窓のイベントを直接見る。S4c.1）
                        .child({
                            let me = cx.weak_entity();
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, _| {
                                    let me = me.clone();
                                    window.on_mouse_event(
                                        move |e: &ScrollEvent, phase, _window, cx| {
                                            if phase == DispatchPhase::Capture
                                                && bounds.contains(&e.position)
                                            {
                                                let _ = me.update(cx, |this, _| {
                                                    this.mark_md_interacted(uid)
                                                });
                                            }
                                        },
                                    );
                                },
                            )
                            .absolute()
                            .size_full()
                        })
                        .capture_any_mouse_down(cx.listener(
                            move |this, _: &MouseDownEvent, _, _| this.mark_md_interacted(uid),
                        ))
                        // 要素側にも `scrollable(true)` が要る: TextView は描画のたびに状態の `scrollable` を要素の値
                        // （既定 false）で上書きするため、状態にだけ指定すると中身の高さで伸びて動かない（S4c.1）
                        .when_some(md, |d, st| {
                            d.child(TextView::new(&st).scrollable(true).size_full())
                        })
                        .into_any_element()
                }
                (Some(state), None) => {
                    let style = &self.style;
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(
                            Editor::new(state)
                                .h_full()
                                .bordered(false)
                                .readonly(tab.read_only.is_some())
                                .when_some(style.font_family.clone(), |e, f| e.font_family(f))
                                .when_some(style.font_size, |e, s| e.text_size(px(s)))
                                .when_some(style.line_height, |e, l| e.line_height(relative(l))),
                        )
                        .into_any_element()
                }
                (None, None) => v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_color(t.muted_foreground)
                    .text_size(px(TEXT_SMALL))
                    .child("Opening…")
                    .into_any_element(),
            };
        root.child(body)
    }
}

/// パスを開く指定（絶対パスか、`base` からの相対）をパスにする。
pub fn resolve_spec(spec: &str, base: Option<&Path>) -> PathBuf {
    let p = PathBuf::from(spec);
    if p.is_absolute() {
        return p;
    }
    match base {
        Some(b) => b.join(p),
        None => p,
    }
}

#[cfg(test)]
mod tests {
    use super::{Resolve, resolve_spec};
    use std::path::{Path, PathBuf};

    #[test]
    fn open_specs_are_absolute_or_relative_to_the_folder() {
        assert_eq!(
            resolve_spec("/a/b.rs", Some(Path::new("/r"))),
            PathBuf::from("/a/b.rs")
        );
        assert_eq!(
            resolve_spec("src/main.rs", Some(Path::new("/r"))),
            PathBuf::from("/r/src/main.rs")
        );
        assert_eq!(resolve_spec("x.md", None), PathBuf::from("x.md"));
    }

    #[test]
    fn resolve_choices() {
        assert_eq!(Resolve::parse("overwrite"), Some(Resolve::Overwrite));
        assert_eq!(Resolve::parse("reload"), Some(Resolve::Reload));
        assert_eq!(Resolve::parse("cancel"), Some(Resolve::Cancel));
        assert_eq!(Resolve::parse("x"), None);
    }
}

/// 実際の GPUI のイベント経路（`VisualTestContext::simulate_event` → 窓の入力の振り分け → 要素の
/// ヒット判定）でホイール・トラックパッドのスクロールを送る試験（S4c.1）。本番の窓・設定には触れない。
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)] // 試験では失敗＝panic が目的
mod preview_scroll_tests {
    // `use super::*` は gpui の `test` 属性まで取り込み、展開が止まるので個別に取り込む
    use super::EditorPanel;
    use gpui_kit::{
        Entity, Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase, VisualTestContext,
        point, px,
    };
    use std::path::PathBuf;
    use std::time::Duration;

    /// 段落が 200 個ある長い Markdown（先頭の見出しと、段落の通し番号を持つ）。
    fn long_markdown() -> String {
        let mut s = String::from("# Long document\n\n");
        for i in 0..200 {
            s.push_str(&format!(
                "Paragraph {i}: the quick brown fox jumps over the lazy dog.\n\n"
            ));
        }
        s
    }

    struct Fixture {
        dir: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "teraclaw-preview-scroll-{tag}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("long.md"), long_markdown()).unwrap();
            Self { dir }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn open_preview<'a>(
        fx: &Fixture,
        cx: &'a mut TestAppContext,
    ) -> (Entity<EditorPanel>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
        });
        let (panel, cx) = cx.add_window_view(|window, cx| {
            EditorPanel::new(None, false, None, None, window, cx)
        });
        let path = fx.dir.join("long.md");
        panel.update_in(cx, |p, window, cx| {
            p.open_file(path, None, false, true, window, cx)
        });
        for _ in 0..20 {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(50));
            if panel.read_with(cx, |p, _| p.active_state().is_some()) {
                break;
            }
        }
        panel.update_in(cx, |p, window, cx| p.toggle_markdown(window, cx));
        for _ in 0..10 {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        (panel, cx)
    }

    /// プレビューの先頭の段落の元の位置（上端から下へ探す）。
    fn top_offset(panel: &Entity<EditorPanel>, cx: &mut VisualTestContext) -> Option<usize> {
        panel.read_with(cx, |p, cx| {
            let md = p.active_tab()?.md.as_ref()?;
            let st = md.state.read(cx);
            let b = st.bounds();
            (0..40).find_map(|i| {
                st.source_offset_for_point(point(b.origin.x + px(24.), b.origin.y + px(8. + 6. * i as f32)))
                    .map(|h| h.offset())
            })
        })
    }

    fn wheel(cx: &mut VisualTestContext, delta: ScrollDelta, phase: TouchPhase) {
        let size = cx.update(|window, _| window.viewport_size());
        cx.simulate_event(ScrollEvent {
            position: point(size.width / 2., size.height / 2.),
            delta,
            modifiers: Modifiers::default(),
            touch_phase: phase,
            source: ScrollSource::Pointer,
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[gpui_kit::test]
    fn mouse_wheel_scrolls_the_markdown_preview(cx: &mut TestAppContext) {
        let fx = Fixture::new("wheel");
        let (panel, cx) = open_preview(&fx, cx);
        assert!(panel.read_with(cx, |p, _| p.active_tab().unwrap().md.as_ref().unwrap().showing));
        let before = top_offset(&panel, cx);
        assert!(before.is_some_and(|b| b < 40), "最初は先頭: {before:?}");
        for _ in 0..10 {
            wheel(cx, ScrollDelta::Lines(point(0., -5.)), TouchPhase::Moved);
        }
        let after = top_offset(&panel, cx);
        assert!(after > before.or(Some(0)), "表示する段落が変わっていない: {before:?} → {after:?}");
    }

    #[gpui_kit::test]
    fn trackpad_scrolls_the_markdown_preview_and_marks_interaction(cx: &mut TestAppContext) {
        let fx = Fixture::new("pad");
        let (panel, cx) = open_preview(&fx, cx);
        let before = top_offset(&panel, cx);
        wheel(cx, ScrollDelta::Pixels(point(px(0.), px(-4.))), TouchPhase::Started);
        for _ in 0..30 {
            wheel(cx, ScrollDelta::Pixels(point(px(0.), px(-60.))), TouchPhase::Moved);
        }
        wheel(cx, ScrollDelta::Pixels(point(px(0.), px(0.))), TouchPhase::Ended);
        let after = top_offset(&panel, cx);
        assert!(after > before.or(Some(0)), "トラックパッドで段落が変わっていない: {before:?} → {after:?}");
        assert!(panel.read_with(cx, |p, _| p.active_tab().unwrap().md.as_ref().unwrap().interacted));
    }

    #[gpui_kit::test]
    fn scroll_then_back_to_source_puts_the_cursor_near_the_scrolled_paragraph(cx: &mut TestAppContext) {
        let fx = Fixture::new("back");
        let (panel, cx) = open_preview(&fx, cx);
        for _ in 0..30 {
            wheel(cx, ScrollDelta::Lines(point(0., -5.)), TouchPhase::Moved);
        }
        let top = top_offset(&panel, cx).expect("上端の段落");
        panel.update_in(cx, |p, window, cx| p.toggle_markdown(window, cx));
        cx.run_until_parked();
        let cursor = panel.read_with(cx, |p, cx| p.active_state().unwrap().read(cx).cursor());
        assert!(cursor > 1000, "スクロールした先にカーソルが移っていない: {cursor}");
        assert!(cursor.abs_diff(top) < 200, "上端 {top} とカーソル {cursor} が離れている");
    }

    #[gpui_kit::test]
    fn without_scrolling_the_cursor_returns_unchanged(cx: &mut TestAppContext) {
        let fx = Fixture::new("keep");
        let (panel, cx) = open_preview(&fx, cx);
        panel.update_in(cx, |p, window, cx| p.toggle_markdown(window, cx));
        cx.run_until_parked();
        let cursor = panel.read_with(cx, |p, cx| p.active_state().unwrap().read(cx).cursor());
        assert_eq!(cursor, 0);
    }

    #[gpui_kit::test]
    fn round_trip_keeps_the_scrolled_position(cx: &mut TestAppContext) {
        let fx = Fixture::new("round");
        let (panel, cx) = open_preview(&fx, cx);
        for _ in 0..30 {
            wheel(cx, ScrollDelta::Lines(point(0., -5.)), TouchPhase::Moved);
        }
        let top = top_offset(&panel, cx).expect("上端の段落");
        // プレビュー → ソース → プレビュー（カーソルはスクロール先へ移り、そこがまた見えている）
        for _ in 0..2 {
            panel.update_in(cx, |p, window, cx| p.toggle_markdown(window, cx));
            for _ in 0..10 {
                cx.run_until_parked();
                cx.executor().advance_clock(Duration::from_millis(50));
                cx.update(|window, cx| window.draw(cx).clear(cx));
            }
        }
        let again = top_offset(&panel, cx).expect("戻した後の上端の段落");
        assert!(again > 1000, "先頭へ戻ってしまった: {again}");
        assert!(again.abs_diff(top) < 1500, "位置が大きくずれた: {top} → {again}");
    }
}
