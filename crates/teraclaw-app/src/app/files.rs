//! F の Files: フォルダのタブ（複数。R-017・R-024）と、開いたフォルダだけ読む木（S4a）。
//!
//! - 木の状態はコア（`teraclaw_files::Tree`。file-classifier の `tree.rs` を写したもの）が持つ。
//!   この画面はそれを `uniform_list` で見えている行だけ描く
//! - フォルダの中身は、開いたときにだけバックグラウンドで読む（UI のスレッドでファイルを読まない）
//! - クリックで選択・ファイルなら仮のタブで開く、ダブルクリックで固定のタブ、矢印キーで移動・開閉
//!   （Zed のプロジェクトパネルと同じ）。右クリックは Reveal in Finder / Copy Path / Copy Relative Path
//! - Git のタブは空の表示のまま（S4b）

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_core::ui_state::{SavedFiles, SavedFolder};
use teraclaw_files::{Entry, EntryKind, KeyResult, ListOptions, Tree, folder_label};

use super::chrome::{TAB_H, TEXT, TEXT_SMALL, placeholder};
use super::{
    CopyPath, CopyRelativePath, OpenFolder, RevealInFinder, ToggleHiddenFiles, TreeCollapse,
    TreeExpand, TreeNext, TreeOpen, TreePrev,
};

/// 木の 1 行の高さ（Zed のプロジェクトパネルに近い）。
pub const TREE_ROW_H: f32 = 22.0;
/// 1 段の字下げ。
const INDENT: f32 = 12.0;
/// フォルダのタブの帯の高さ。
const FOLDER_TABS_H: f32 = 26.0;

/// F から窓全体への知らせ。
#[derive(Clone, Debug)]
pub enum FilesEvent {
    /// ファイルを開く（`preview` なら仮のタブ）。
    OpenFile {
        path: PathBuf,
        root: PathBuf,
        preview: bool,
    },
    /// タブ・展開の状態が変わった（ui-state に保存する）。
    StateChanged,
    Notice(String),
}

/// 1 つのフォルダのタブ。
struct FolderView {
    root: PathBuf,
    tree: Tree,
    loaded: bool,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    /// 自動で開いた（プロジェクトのフォルダ）。読めなければ黙って閉じる。
    auto: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Files,
    Git,
}

pub struct FilesPanel {
    folders: Vec<FolderView>,
    active: Option<usize>,
    mode: Mode,
    hide_dimmed: bool,
    pub focus: FocusHandle,
    /// 右クリックした項目（メニューの操作の対象）。
    context_target: Option<PathBuf>,
}

impl EventEmitter<FilesEvent> for FilesPanel {}

impl FilesPanel {
    pub fn new(hide_dimmed: bool, git_mode: bool, cx: &mut Context<Self>) -> Self {
        Self {
            folders: Vec::new(),
            active: None,
            mode: if git_mode { Mode::Git } else { Mode::Files },
            hide_dimmed,
            focus: cx.focus_handle(),
            context_target: None,
        }
    }

    fn opts(&self) -> ListOptions {
        ListOptions {
            hide_dimmed: self.hide_dimmed,
        }
    }

    fn active_view(&self) -> Option<&FolderView> {
        self.active.and_then(|i| self.folders.get(i))
    }

    fn active_view_mut(&mut self) -> Option<&mut FolderView> {
        self.active.and_then(|i| self.folders.get_mut(i))
    }

    fn view_mut(&mut self, root: &Path) -> Option<&mut FolderView> {
        self.folders.iter_mut().find(|f| f.root == root)
    }

    /// 選んでいるフォルダのタブのルート（エディタの相対パスの基準）。
    pub fn active_root(&self) -> Option<PathBuf> {
        self.active_view().map(|v| v.root.clone())
    }

    /// `path` を含むフォルダのタブのルート（最も深いもの）。
    pub fn root_for(&self, path: &Path) -> Option<PathBuf> {
        self.folders
            .iter()
            .filter(|f| path.starts_with(&f.root))
            .max_by_key(|f| f.root.components().count())
            .map(|f| f.root.clone())
    }

    // ---- 保存と復元 ----

    pub fn saved(&self) -> SavedFiles {
        SavedFiles {
            folders: self
                .folders
                .iter()
                .filter(|f| !f.auto || f.loaded)
                .map(|f| SavedFolder {
                    root: f.root.clone(),
                    expanded: f.tree.expanded_dirs(),
                    selected: f.tree.cursor_path(),
                })
                .collect(),
            active: self.active,
            hide_dimmed: self.hide_dimmed,
        }
    }

    pub fn restore(&mut self, saved: &SavedFiles, cx: &mut Context<Self>) {
        for f in &saved.folders {
            self.add_folder_with(
                f.root.clone(),
                f.expanded.clone(),
                f.selected.clone(),
                false,
                false,
                cx,
            );
        }
        self.active = saved
            .active
            .filter(|&i| i < self.folders.len())
            .or_else(|| (!self.folders.is_empty()).then_some(0));
        cx.notify();
    }

    // ---- フォルダのタブ ----

    /// フォルダを開いて選ぶ（開いていればそれを選ぶ）。
    pub fn add_folder(&mut self, root: PathBuf, auto: bool, cx: &mut Context<Self>) {
        self.add_folder_with(root, Vec::new(), None, auto, true, cx);
    }

    /// 起動時の指定: フォルダを開き、読み込みの後に `expand`（ルートからの相対）を展開し、`select` を選ぶ。
    pub fn add_folder_expanded(
        &mut self,
        root: PathBuf,
        expand: &[String],
        select: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let root = teraclaw_files::folders::normalize(root);
        let mut dirs: Vec<PathBuf> = Vec::new();
        for rel in expand {
            // 親を先に（src/app なら src → src/app）
            let mut cur = root.clone();
            for comp in Path::new(rel).components() {
                cur.push(comp);
                if !dirs.contains(&cur) {
                    dirs.push(cur.clone());
                }
            }
        }
        let selected = select.map(|s| root.join(s));
        self.add_folder_with(root, dirs, selected, false, true, cx);
    }

    fn add_folder_with(
        &mut self,
        root: PathBuf,
        expanded: Vec<PathBuf>,
        selected: Option<PathBuf>,
        auto: bool,
        activate: bool,
        cx: &mut Context<Self>,
    ) {
        let root = teraclaw_files::folders::normalize(root);
        if let Some(i) = self.folders.iter().position(|f| f.root == root) {
            if activate {
                self.active = Some(i);
                cx.emit(FilesEvent::StateChanged);
                cx.notify();
            }
            return;
        }
        self.folders.push(FolderView {
            root: root.clone(),
            tree: Tree::default(),
            loaded: false,
            error: None,
            scroll: UniformListScrollHandle::new(),
            auto,
        });
        if activate || self.active.is_none() {
            self.active = Some(self.folders.len() - 1);
        }
        self.load_folder(root, expanded, selected, cx);
        cx.emit(FilesEvent::StateChanged);
        cx.notify();
    }

    /// フォルダの中身と展開していたフォルダの中身を、バックグラウンドで読んで木を作り直す。
    fn load_folder(
        &mut self,
        root: PathBuf,
        expanded: Vec<PathBuf>,
        selected: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let opts = self.opts();
        let r = root.clone();
        let task = cx
            .background_executor()
            .spawn(async move { teraclaw_files::load_tree(&r, &expanded, opts) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(ix) = this.folders.iter().position(|f| f.root == root) else {
                    return;
                };
                match result {
                    Ok(loaded) => {
                        let v = &mut this.folders[ix];
                        let sel: HashSet<PathBuf> = selected.iter().cloned().collect();
                        v.tree
                            .restore(loaded.root, loaded.children, sel, selected.clone());
                        v.loaded = true;
                        v.error = None;
                        if let Some(c) = v.tree.cursor {
                            v.scroll.scroll_to_item(c, ScrollStrategy::Center);
                        }
                    }
                    Err(e) => {
                        if this.folders[ix].auto {
                            // 自動で開いたプロジェクトのフォルダが無い（デモ等）: 黙って閉じる
                            this.close_folder(ix, cx);
                            return;
                        }
                        let v = &mut this.folders[ix];
                        v.loaded = true;
                        v.error = Some(format!("Cannot read this folder: {e}"));
                    }
                }
                cx.emit(FilesEvent::StateChanged);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_folder(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.folders.len() {
            return;
        }
        self.folders.remove(ix);
        self.active = match self.active {
            _ if self.folders.is_empty() => None,
            Some(a) if a > ix => Some(a - 1),
            Some(a) if a == ix => Some(ix.min(self.folders.len() - 1)),
            other => other,
        };
        cx.emit(FilesEvent::StateChanged);
        cx.notify();
    }

    /// 選んでいるフォルダのタブを閉じる（⌘W。タブが無ければ `false`）。
    pub fn close_active(&mut self, cx: &mut Context<Self>) -> bool {
        match self.active {
            Some(i) => {
                self.close_folder(i, cx);
                true
            }
            None => false,
        }
    }

    pub fn activate(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.folders.len() && self.active != Some(ix) {
            self.active = Some(ix);
            cx.emit(FilesEvent::StateChanged);
            cx.notify();
        }
    }

    /// OS のフォルダ選択のダイアログで選んだフォルダを足す。
    pub fn prompt_open_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    for p in paths {
                        this.add_folder(p, false, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// 隠し項目・.gitignore の対象を出す／出さないを切り替え、開いているタブを読み直す。
    pub fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.hide_dimmed = !self.hide_dimmed;
        let jobs: Vec<(PathBuf, Vec<PathBuf>, Option<PathBuf>)> = self
            .folders
            .iter()
            .map(|f| (f.root.clone(), f.tree.expanded_dirs(), f.tree.cursor_path()))
            .collect();
        for (root, exp, sel) in jobs {
            self.load_folder(root, exp, sel, cx);
        }
        cx.emit(FilesEvent::Notice(if self.hide_dimmed {
            "Hidden and ignored files are hidden".into()
        } else {
            "Hidden and ignored files are shown dimmed".into()
        }));
        cx.emit(FilesEvent::StateChanged);
        cx.notify();
    }

    // ---- 木の操作 ----

    /// フォルダ `dir` の中身をバックグラウンドで読んで差し込む。
    fn load_children(&mut self, root: PathBuf, dir: PathBuf, cx: &mut Context<Self>) {
        let opts = self.opts();
        let parent_ignored = self
            .view_mut(&root)
            .and_then(|v| v.tree.index_of(&dir).map(|i| v.tree.rows[i].entry.ignored))
            .unwrap_or(false);
        let (r, d) = (root.clone(), dir.clone());
        let task = cx
            .background_executor()
            .spawn(async move { teraclaw_files::list_dir(&r, &d, opts, parent_ignored) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(v) = this.view_mut(&root) else {
                    return;
                };
                match result {
                    Ok(kids) => v.tree.insert_children(&dir, kids),
                    Err(_) => v.tree.load_failed(&dir),
                }
                cx.emit(FilesEvent::StateChanged);
                cx.notify();
            });
        })
        .detach();
    }

    fn click_row(
        &mut self,
        ix: usize,
        ev: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let Some(v) = self.active_view_mut() else {
            return;
        };
        let Some(row) = v.tree.rows.get(ix).cloned() else {
            return;
        };
        let m = ev.modifiers();
        v.tree.click(ix, m.platform, m.shift);
        let root = v.root.clone();
        if m.platform || m.shift {
            cx.notify();
            return;
        }
        if row.entry.is_dir() {
            if let Some(dir) = v.tree.toggle(ix) {
                self.load_children(root, dir, cx);
            }
            cx.emit(FilesEvent::StateChanged);
        } else if row.entry.is_file_like() {
            cx.emit(FilesEvent::OpenFile {
                path: row.entry.path.clone(),
                root,
                preview: ev.click_count() < 2,
            });
        }
        cx.notify();
    }

    fn on_next(&mut self, _: &TreeNext, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = self.active_view_mut() {
            v.tree.move_cursor(1, false);
            if let Some(c) = v.tree.cursor {
                v.scroll.scroll_to_item(c, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn on_prev(&mut self, _: &TreePrev, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = self.active_view_mut() {
            v.tree.move_cursor(-1, false);
            if let Some(c) = v.tree.cursor {
                v.scroll.scroll_to_item(c, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn on_expand(&mut self, _: &TreeExpand, _: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.active_view_mut() else {
            return;
        };
        let root = v.root.clone();
        let result = v.tree.key_right();
        if let Some(c) = v.tree.cursor {
            v.scroll.scroll_to_item(c, ScrollStrategy::Nearest);
        }
        if let KeyResult::Load(dir) = result {
            self.load_children(root, dir, cx);
        }
        cx.emit(FilesEvent::StateChanged);
        cx.notify();
    }

    fn on_collapse(&mut self, _: &TreeCollapse, _: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.active_view_mut() else {
            return;
        };
        v.tree.key_left();
        if let Some(c) = v.tree.cursor {
            v.scroll.scroll_to_item(c, ScrollStrategy::Nearest);
        }
        cx.emit(FilesEvent::StateChanged);
        cx.notify();
    }

    /// Return: ファイルなら固定のタブで開く、フォルダなら開閉。
    fn on_open(&mut self, _: &TreeOpen, _: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.active_view_mut() else {
            return;
        };
        let Some(c) = v.tree.cursor else { return };
        let Some(entry) = v.tree.cursor_entry() else {
            return;
        };
        let root = v.root.clone();
        if entry.is_dir() {
            if let Some(dir) = v.tree.toggle(c) {
                self.load_children(root, dir, cx);
            }
            cx.emit(FilesEvent::StateChanged);
        } else if entry.is_file_like() {
            cx.emit(FilesEvent::OpenFile {
                path: entry.path.clone(),
                root,
                preview: false,
            });
        }
        cx.notify();
    }

    fn open_context_menu(
        &mut self,
        ix: usize,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(v) = self.active_view_mut() else {
            return;
        };
        let Some(row) = v.tree.rows.get(ix) else {
            return;
        };
        let path = row.entry.path.clone();
        if !v.tree.is_selected(ix) {
            v.tree.click(ix, false, false);
        }
        self.context_target = Some(path);
        window.focus(&self.focus, cx);
        cx.notify();
        NativeMenu::new()
            .menu(REVEAL_LABEL, Box::new(RevealInFinder))
            .separator()
            .menu("Copy Path", Box::new(CopyPath))
            .menu("Copy Relative Path", Box::new(CopyRelativePath))
            .show(at, window, cx);
    }

    fn target(&self) -> Option<PathBuf> {
        self.context_target
            .clone()
            .or_else(|| self.active_view().and_then(|v| v.tree.cursor_path()))
    }

    fn on_reveal(&mut self, _: &RevealInFinder, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.target() {
            cx.reveal_path(&p);
        }
        self.context_target = None;
    }

    fn on_copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.target() {
            let s = p.display().to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
            cx.emit(FilesEvent::Notice(format!("Copied: {s}")));
        }
        self.context_target = None;
    }

    fn on_copy_relative(&mut self, _: &CopyRelativePath, _: &mut Window, cx: &mut Context<Self>) {
        let root = self.active_root();
        if let (Some(p), Some(root)) = (self.target(), root) {
            let s =
                teraclaw_files::relative_path(&root, &p).unwrap_or_else(|| p.display().to_string());
            cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
            cx.emit(FilesEvent::Notice(format!("Copied: {s}")));
        }
        self.context_target = None;
    }

    fn on_toggle_hidden(&mut self, _: &ToggleHiddenFiles, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_hidden(cx);
    }

    fn on_open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open_folder(cx);
    }

    // ---- 描画 ----

    fn render_mode_bar(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let tab = |id: &'static str, label: &'static str, mode: Mode, cx: &mut Context<Self>| {
            let active = self.mode == mode;
            div()
                .id(id)
                .h_full()
                .px_3()
                .flex()
                .items_center()
                .text_size(px(TEXT_SMALL + 1.0))
                .border_r_1()
                .border_color(t.border)
                .cursor_pointer()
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
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.mode = mode;
                    cx.notify();
                }))
                .child(label)
        };
        h_flex()
            .h(px(TAB_H))
            .flex_none()
            .w_full()
            .bg(t.tab_bar)
            .border_b_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(tab("files-mode-files", "Files", Mode::Files, cx))
            .child(tab("files-mode-git", "Git", Mode::Git, cx))
            .child(div().flex_1())
            .when(self.mode == Mode::Files, |d| {
                // 「＋」は狭い窓でもフォルダのタブに隠れないよう、この帯に置く
                d.child(
                    div()
                        .id("folder-add")
                        .flex_none()
                        .h_full()
                        .px_2()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.list_hover))
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.prompt_open_folder(cx)),
                        )
                        .child(
                            svg()
                                .path("icons/plus.svg")
                                .size(px(13.))
                                .text_color(t.muted_foreground),
                        ),
                )
                .child(
                    div()
                        .id("files-toggle-hidden")
                        .flex_none()
                        .h_full()
                        .px_2()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.list_hover))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_hidden(cx)))
                        .child(
                            svg()
                                .path(if self.hide_dimmed {
                                    "icons/eye-off.svg"
                                } else {
                                    "icons/eye.svg"
                                })
                                .size(px(13.))
                                .text_color(t.muted_foreground),
                        ),
                )
            })
    }

    fn render_folder_tabs(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = cx.theme().clone();
        let mut bar = h_flex()
            .id("folder-tabs")
            .h(px(FOLDER_TABS_H))
            .flex_none()
            .w_full()
            .border_b_1()
            .border_color(t.border)
            .overflow_x_scroll();
        for (i, f) in self.folders.iter().enumerate() {
            let active = self.active == Some(i);
            bar = bar.child(
                h_flex()
                    .id(("folder-tab", i))
                    .h_full()
                    .flex_none()
                    .max_w(px(160.))
                    .pl_2()
                    .pr_1()
                    .gap_1()
                    .items_center()
                    .border_r_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .text_size(px(TEXT_SMALL))
                    .when(active, |d| d.bg(t.list_active).text_color(t.foreground))
                    .when(!active, |d| {
                        d.text_color(t.muted_foreground)
                            .hover(|s| s.bg(t.list_hover))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.activate(i, cx)))
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .size(px(11.))
                            .flex_none()
                            .text_color(t.muted_foreground),
                    )
                    .child(div().min_w_0().truncate().child(folder_label(&f.root)))
                    .child(
                        div()
                            .id(("folder-tab-close", i))
                            .flex_none()
                            .p_0p5()
                            .rounded_sm()
                            .hover(|s| s.bg(t.muted))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.close_folder(i, cx);
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(9.))
                                    .text_color(t.muted_foreground),
                            ),
                    ),
            );
        }
        bar
    }

    fn render_row(&self, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(v) = self.active_view() else {
            return div().h(px(TREE_ROW_H)).into_any_element();
        };
        let Some(row) = v.tree.rows.get(ix) else {
            return div().h(px(TREE_ROW_H)).into_any_element();
        };
        let selected = v.tree.is_selected(ix);
        let cursor = v.tree.cursor == Some(ix);
        let focused = self.focus.is_focused(window);
        let e: &Entry = &row.entry;
        let icon = match e.kind {
            EntryKind::Dir if row.expanded => "icons/folder-open.svg",
            EntryKind::Dir | EntryKind::Symlink { target_dir: true } => "icons/folder.svg",
            _ => "icons/file.svg",
        };
        let fg = if e.dimmed() {
            t.muted_foreground
        } else {
            t.foreground
        };
        h_flex()
            .id(("tree-row", ix))
            .h(px(TREE_ROW_H))
            .w_full()
            .pl(px(6.0 + INDENT * row.depth as f32))
            .pr_2()
            .gap_1()
            .items_center()
            .text_size(px(TEXT))
            .when(selected, |d| d.bg(t.list_active))
            .when(cursor && focused, |d| {
                d.border_1().border_color(t.list_active_border)
            })
            .when(!selected, |d| d.hover(|s| s.bg(t.list_hover)))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.click_row(ix, ev, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.open_context_menu(ix, ev.position, window, cx)
                }),
            )
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(e.is_dir(), |d| {
                        d.child(
                            svg()
                                .path(if row.expanded {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                })
                                .size(px(11.))
                                .text_color(t.muted_foreground),
                        )
                    }),
            )
            .child(
                svg()
                    .path(icon)
                    .size(px(13.))
                    .flex_none()
                    .text_color(if e.is_dir() {
                        t.muted_foreground
                    } else {
                        fg.opacity(0.75)
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(fg)
                    .when(matches!(e.kind, EntryKind::Symlink { .. }), |d| d.italic())
                    .child(e.name.clone()),
            )
            .when(row.loading, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(TEXT_SMALL))
                        .text_color(t.muted_foreground)
                        .child("…"),
                )
            })
            .into_any_element()
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(v) = self.active_view() else {
            return v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_1()
                .px_3()
                .text_color(t.muted_foreground)
                .child(div().text_size(px(TEXT)).child("No folder open"))
                .child(
                    div()
                        .text_size(px(TEXT_SMALL))
                        .opacity(0.8)
                        .text_center()
                        .child("Press + (File › Open Folder…) to open a folder."),
                )
                .into_any_element();
        };
        if let Some(err) = &v.error {
            return placeholder_owned("Cannot read folder", err.clone(), cx).into_any_element();
        }
        if !v.loaded {
            return placeholder("Loading…", "", cx).into_any_element();
        }
        if v.tree.is_empty() {
            return placeholder("Empty folder", "", cx).into_any_element();
        }
        uniform_list(
            "file-tree",
            v.tree.len(),
            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                range
                    .map(|ix| this.render_row(ix, window, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&v.scroll)
        .flex_1()
        .min_h_0()
        .into_any_element()
    }
}

/// OS ごとの「ファイルの場所を見る」の表記。
#[cfg(target_os = "macos")]
const REVEAL_LABEL: &str = "Reveal in Finder";
#[cfg(target_os = "windows")]
const REVEAL_LABEL: &str = "Reveal in File Explorer";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const REVEAL_LABEL: &str = "Reveal in File Manager";

fn placeholder_owned(title: &'static str, note: String, cx: &App) -> Div {
    let t = cx.theme();
    v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap_1()
        .px_3()
        .text_color(t.muted_foreground)
        .child(div().text_size(px(TEXT)).child(title))
        .child(
            div()
                .text_size(px(TEXT_SMALL))
                .opacity(0.8)
                .text_center()
                .child(note),
        )
}

impl Render for FilesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let root = v_flex()
            .id("files-panel")
            .key_context("FileTree")
            .track_focus(&self.focus)
            .size_full()
            .bg(t.sidebar)
            .text_color(t.sidebar_foreground)
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_prev))
            .on_action(cx.listener(Self::on_expand))
            .on_action(cx.listener(Self::on_collapse))
            .on_action(cx.listener(Self::on_open))
            .on_action(cx.listener(Self::on_reveal))
            .on_action(cx.listener(Self::on_copy_path))
            .on_action(cx.listener(Self::on_copy_relative))
            .on_action(cx.listener(Self::on_toggle_hidden))
            .on_action(cx.listener(Self::on_open_folder))
            .child(self.render_mode_bar(cx));
        match self.mode {
            Mode::Git => root.child(placeholder("Git", "Coming in a later version", cx)),
            Mode::Files => root
                .child(self.render_folder_tabs(cx))
                .child(v_flex().flex_1().min_h_0().child(self.render_tree(cx))),
        }
    }
}
