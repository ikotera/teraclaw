//! F の Files: フォルダのタブ（複数。R-017・R-024）と、開いたフォルダだけ読む木（S4a）。
//!
//! - 木の状態はコア（`teraclaw_files::Tree`。file-classifier の `tree.rs` を写したもの）が持つ。
//!   この画面はそれを `uniform_list` で見えている行だけ描く
//! - フォルダの中身は、開いたときにだけバックグラウンドで読む（UI のスレッドでファイルを読まない）
//! - クリックで選択・ファイルなら仮のタブで開く、ダブルクリックで固定のタブ、矢印キーで移動・開閉
//!   （Zed のプロジェクトパネルと同じ）。右クリックは Reveal in Finder / Copy Path / Copy Relative Path
//! - Git のタブ（S4b）: 選んでいるフォルダのタブのリポジトリのブランチ・上流との差・変更の一覧。
//!   行のクリックで D に差分のタブを開く（`git_list.rs`）
//! - ファイル操作（S4c）: 新しいファイル・フォルダ（⌘N・⌥⌘N。行の中の入力欄で名前を決めてから作る）、
//!   名前の変更（F2）、ドラッグでの移動、ゴミ箱（⌘⌫。確認を出す）、⌘Z で直前の操作を取り消す。
//!   計画・実行・記録・取り消しはコア（`teraclaw_files::ops`）をバックグラウンドで呼ぶ

mod git_list;

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_core::ui_state::{SavedFiles, SavedFolder};
use teraclaw_files::git::{Git, GitError, RepoInfo, Status};
use teraclaw_files::ops::{self, Done, Journal, OpError, OpKind, Request, Trash};
use teraclaw_files::{Entry, EntryKind, KeyResult, ListOptions, Tree, folder_label};

pub use git_list::GitRow;

use super::chrome::{TAB_H, TEXT, TEXT_SMALL, placeholder};
use super::{
    CancelEdit, CopyPath, CopyRelativePath, NewFile, NewFolder, OpenFolder, RenameItem,
    RevealInFinder, ToggleHiddenFiles, TrashItem, TreeCollapse, TreeExpand, TreeNext, TreeOpen,
    TreePrev, Undo,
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
    /// Git の一覧の行を押した: D に差分のタブを開く（S4b）。
    OpenDiff {
        /// 作業ツリーのファイル（絶対パス）。
        path: PathBuf,
        /// 名前の変更の元（絶対パス）。
        orig: Option<PathBuf>,
        root: PathBuf,
    },
    /// Git の状態を取り直した（G のブランチ・監視の範囲を更新する）。
    GitChanged,
    /// ファイル・フォルダが動いた（名前の変更・移動・その取り消し。S4c）。
    PathsMoved {
        from: PathBuf,
        to: PathBuf,
    },
    /// ファイル・フォルダが消えた（ゴミ箱・新規の取り消し。S4c）。
    PathsRemoved(PathBuf),
}

/// 木の行の中の入力欄（新しい項目の名前・名前の変更。S4c）。
struct InlineEdit {
    kind: EditKind,
    root: PathBuf,
    input: Entity<InputState>,
    /// 確定の途中（バックグラウンドで実行中）。
    committing: bool,
    _subs: Vec<Subscription>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum EditKind {
    New { dir: PathBuf, is_dir: bool },
    Rename { path: PathBuf },
}

/// 木の中でドラッグしている項目（S4c）。
#[derive(Clone, Debug)]
pub struct DraggedItem {
    pub path: PathBuf,
    pub name: SharedString,
}

/// ドラッグ中にポインタに付いて動く小さな札。
struct DragGhost(SharedString);

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .bg(t.list_active)
            .border_1()
            .border_color(t.list_active_border)
            .text_size(px(TEXT))
            .text_color(t.foreground)
            .child(self.0.clone())
    }
}

/// Git の取り直しの結果（リポジトリ、状態、ルートの書き方にそろえた一番上）。
type GitLoad = Result<(Option<RepoInfo>, Option<Status>, Option<PathBuf>), GitError>;

/// 監視の範囲の材料: (ルート, 展開しているフォルダ) の並び、`.git` の実体、変更のあるファイル。
pub type WatchSource = (Vec<(PathBuf, Vec<PathBuf>)>, Vec<PathBuf>, Vec<PathBuf>);

/// 1 つのフォルダのタブのリポジトリの状態（S4b）。
pub(crate) struct RepoView {
    pub info: Option<RepoInfo>,
    /// リポジトリの一番上を、フォルダのタブのルートと同じ書き方にしたもの（`/var` と
    /// `/private/var` のようなリンクの違いをそろえる。監視の出来事・差分のタブのパスに使う）。
    pub top: Option<PathBuf>,
    /// リポジトリかどうかを 1 回は調べた。
    pub detected: bool,
    pub status: Option<Status>,
    pub error: Option<GitError>,
    pub loading: bool,
    /// 取り直しの途中で次の依頼が来た（終わったらもう一度）。
    pub again: bool,
    pub rows: Vec<GitRow>,
    pub scroll: UniformListScrollHandle,
    pub selected: Option<PathBuf>,
    pub last_ms: Option<f64>,
}

impl Default for RepoView {
    fn default() -> Self {
        Self {
            info: None,
            top: None,
            detected: false,
            status: None,
            error: None,
            loading: false,
            again: false,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            selected: None,
            last_ms: None,
        }
    }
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
    git: RepoView,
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
    /// git の呼び方（S4b）。
    git: Git,
    /// Git の取り直しの結果を標準エラーに出す（`TERACLAW_GIT_LOG=1`）。
    git_log: bool,
    // ---- S4c: ファイル操作 ----
    edit: Option<InlineEdit>,
    /// 取り消せる操作（新しいものが後ろ）。
    undo_stack: Vec<Done>,
    trash: Arc<dyn Trash>,
    journal: Option<Journal>,
    /// 保存していない変更のあるファイル（ゴミ箱に入れない。窓全体が更新する）。
    dirty_paths: Vec<PathBuf>,
    /// 操作の結果を `TERACLAW_STAT` で出す（`TERACLAW_EDITOR_LOG=1`）。
    ops_log: bool,
    /// ファイル操作の実行中（続けての操作を受けない）。
    ops_busy: bool,
}

impl EventEmitter<FilesEvent> for FilesPanel {}

fn stat(line: &str) {
    eprintln!("TERACLAW_STAT {line}");
}

impl FilesPanel {
    pub fn new(hide_dimmed: bool, git_mode: bool, git_log: bool, cx: &mut Context<Self>) -> Self {
        Self {
            folders: Vec::new(),
            active: None,
            mode: if git_mode { Mode::Git } else { Mode::Files },
            hide_dimmed,
            focus: cx.focus_handle(),
            context_target: None,
            git: Git::default(),
            git_log,
            edit: None,
            undo_stack: Vec::new(),
            trash: Arc::new(teraclaw_mac::SystemTrash),
            journal: None,
            dirty_paths: Vec::new(),
            ops_log: false,
            ops_busy: false,
        }
    }

    /// ファイル操作の設定（S4c）: ゴミ箱、記録の場所、記録を出すか。記録が無ければ（設定フォルダが
    /// 分からない）ファイル操作は断る。前回の途中で止まった操作があれば知らせ、取り消しの対象から外す。
    pub fn configure_ops(
        &mut self,
        trash: Arc<dyn Trash>,
        journal: Option<Journal>,
        log: bool,
        cx: &mut Context<Self>,
    ) {
        self.trash = trash;
        self.journal = journal.clone();
        self.ops_log = log;
        let Some(journal) = journal else { return };
        let task = cx.background_executor().spawn(async move {
            let unresolved = journal.unresolved()?;
            for u in &unresolved {
                journal.abandon(&u.id)?;
            }
            Ok::<_, std::io::Error>(unresolved)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(list) if list.is_empty() => {}
                Ok(list) => {
                    this.ops_stat(&format!("fileop_unresolved count={}", list.len()));
                    let u = &list[0];
                    let what = u.kind.map(|k| k.label()).unwrap_or("file operation");
                    let place = u
                        .to
                        .as_ref()
                        .or(u.from.as_ref())
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    cx.emit(FilesEvent::Notice(format!(
                        "{} file operation{} did not finish last time ({}{} “{}”). Check the files; it cannot be undone.",
                        list.len(),
                        if list.len() == 1 { "" } else { "s" },
                        if u.during_undo { "undo of " } else { "" },
                        what,
                        place
                    )));
                }
                Err(e) => {
                    this.ops_stat(&format!("fileop_unresolved error={e}"));
                    cx.emit(FilesEvent::Notice(format!(
                        "Could not read the record of file operations: {e}"
                    )));
                }
            });
        })
        .detach();
    }

    pub fn set_dirty_paths(&mut self, paths: Vec<PathBuf>) {
        self.dirty_paths = paths;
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

    /// 開いているフォルダのタブのルート（選んでいるものを先に。⌘P の走査の範囲）。
    pub fn roots_active_first(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(r) = self.active_root() {
            roots.push(r);
        }
        for f in &self.folders {
            if !roots.contains(&f.root) && f.loaded && f.error.is_none() {
                roots.push(f.root.clone());
            }
        }
        roots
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
            git: RepoView::default(),
        });
        if activate || self.active.is_none() {
            self.active = Some(self.folders.len() - 1);
        }
        self.load_folder(root.clone(), expanded, selected, true, cx);
        self.refresh_git(&root, "open", cx);
        cx.emit(FilesEvent::StateChanged);
        cx.notify();
    }

    /// フォルダの中身と展開していたフォルダの中身を、バックグラウンドで読んで木を作り直す。
    fn load_folder(
        &mut self,
        root: PathBuf,
        expanded: Vec<PathBuf>,
        selected: Option<PathBuf>,
        scroll: bool,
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
                        // 監視による読み直しでは位置を動かさない
                        if scroll && let Some(c) = v.tree.cursor {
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
            // G のブランチは選んでいるタブのもの
            cx.emit(FilesEvent::GitChanged);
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
            self.load_folder(root, exp, sel, true, cx);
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
            .menu("New File", Box::new(NewFile))
            .menu("New Folder", Box::new(NewFolder))
            .separator()
            .menu(REVEAL_LABEL, Box::new(RevealInFinder))
            .separator()
            .menu("Copy Path", Box::new(CopyPath))
            .menu("Copy Relative Path", Box::new(CopyRelativePath))
            .separator()
            .menu("Rename", Box::new(RenameItem))
            .menu("Move to Trash", Box::new(TrashItem))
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

    // ---- ファイル操作（S4c） ----

    fn ops_stat(&self, line: &str) {
        if self.ops_log {
            stat(line);
        }
    }

    /// 新しい項目を作るフォルダ: 選んでいる行がフォルダならその中、ファイルならその親、無ければルート。
    fn new_item_dir(&self) -> Option<(PathBuf, PathBuf)> {
        let v = self.active_view()?;
        let root = v.root.clone();
        let target = self.context_target.clone().or_else(|| v.tree.cursor_path());
        let dir = match target {
            Some(p) if p == root => root.clone(),
            Some(p) => match v.tree.index_of(&p).map(|i| v.tree.rows[i].entry.is_dir()) {
                Some(true) => p,
                _ => p
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| root.clone()),
            },
            None => root.clone(),
        };
        let dir = if dir.starts_with(&root) {
            dir
        } else {
            root.clone()
        };
        Some((root, dir))
    }

    /// 新しいファイル・フォルダの名前の入力欄を出す（Enter で作る、Esc でやめる）。
    pub fn start_new(&mut self, is_dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, dir)) = self.new_item_dir() else {
            cx.emit(FilesEvent::Notice("Open a folder first.".into()));
            return;
        };
        self.context_target = None;
        // 入れる先のフォルダを開いておく（新しい行をその下に出す）
        if dir != root
            && let Some(v) = self.view_mut(&root)
            && let Some(ix) = v.tree.index_of(&dir)
            && !v.tree.rows[ix].expanded
            && let Some(d) = v.tree.toggle(ix)
        {
            self.load_children(root.clone(), d, cx);
        }
        let placeholder = if is_dir { "Folder name" } else { "File name" };
        self.begin_edit(
            EditKind::New { dir, is_dir },
            root,
            String::new(),
            placeholder,
            window,
            cx,
        );
    }

    /// 選んでいる項目の名前の入力欄を出す（F2・右クリックの Rename）。
    pub fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.target() else { return };
        self.context_target = None;
        let Some(root) = self.active_root() else {
            return;
        };
        if path == root {
            cx.emit(FilesEvent::Notice(
                "The folder of a tab cannot be renamed here.".into(),
            ));
            return;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.begin_edit(EditKind::Rename { path }, root, name, "Name", window, cx);
    }

    fn begin_edit(
        &mut self,
        kind: EditKind,
        root: PathBuf,
        value: String,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stem = value.rfind('.').filter(|&i| i > 0).unwrap_or(value.len());
        let input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder(placeholder);
            if !value.is_empty() {
                st.set_value(value.clone(), window, cx);
                // Finder・Zed と同じく、拡張子の前までを選ぶ
                st.set_selected_range(0..stem, cx);
            }
            st
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.commit_edit(window, cx),
                // 外を押したら確定する（Zed と同じ）。空ならやめる
                InputEvent::Blur => this.commit_edit(window, cx),
                _ => {}
            },
        );
        input.update(cx, |st, cx| st.focus(window, cx));
        self.edit = Some(InlineEdit {
            kind,
            root,
            input,
            committing: false,
            _subs: vec![sub],
        });
        cx.notify();
    }

    /// 入力欄をやめる（Esc）。
    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit.as_ref().is_some_and(|e| !e.committing) {
            self.edit = None;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// 入力欄を確定する: 計画 → 実行 → 記録をバックグラウンドで行う。失敗したら入力欄を残して理由を出す。
    pub fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.as_mut() else {
            return;
        };
        if edit.committing {
            return;
        }
        let name = edit.input.read(cx).value().to_string();
        let req = match &edit.kind {
            EditKind::New { dir, is_dir } => {
                if name.trim().is_empty() {
                    self.edit = None;
                    window.focus(&self.focus, cx);
                    cx.notify();
                    return;
                }
                if *is_dir {
                    Request::NewFolder {
                        dir: dir.clone(),
                        name,
                    }
                } else {
                    Request::NewFile {
                        dir: dir.clone(),
                        name,
                    }
                }
            }
            EditKind::Rename { path } => {
                let unchanged = path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy() == name);
                if unchanged || name.trim().is_empty() {
                    self.edit = None;
                    window.focus(&self.focus, cx);
                    cx.notify();
                    return;
                }
                Request::Rename {
                    path: path.clone(),
                    new_name: name,
                }
            }
        };
        edit.committing = true;
        let root = edit.root.clone();
        self.run_request(req, root, true, window, cx);
    }

    /// ゴミ箱に入れる（⌘⌫・右クリック）。`confirm` が偽なら確認を出さない（試験用）。
    pub fn request_trash(&mut self, confirm: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.target() else { return };
        self.context_target = None;
        let Some(root) = self.active_root() else {
            return;
        };
        if path == root {
            cx.emit(FilesEvent::Notice(
                "The folder of a tab cannot be moved to the Trash here. Close the tab instead."
                    .into(),
            ));
            return;
        }
        if let Some(d) = self.dirty_paths.iter().find(|d| d.starts_with(&path)) {
            let name = d
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.ops_stat("fileop kind=trash result=refused reason=unsaved");
            cx.emit(FilesEvent::Notice(format!(
                "“{name}” has unsaved changes. Save or close it before moving it to the Trash."
            )));
            return;
        }
        // 計画（中身の数を数える）を裏で作ってから、確認を出す
        let req = Request::Trash { path };
        let task = cx
            .background_executor()
            .spawn(async move { ops::plan(&req) });
        cx.spawn_in(window, async move |this, cx| {
            let planned = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let plan = match planned {
                    Ok(p) => p,
                    Err(e) => {
                        this.ops_stat(&format!("fileop kind=trash result=error reason={e:?}"));
                        cx.emit(FilesEvent::Notice(e.to_string()));
                        return;
                    }
                };
                let name = plan
                    .to
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let detail = match plan.contents {
                    Some(0) => "The empty folder will be moved to the Trash.".to_owned(),
                    Some(n) if n >= ops::CONTENTS_LIMIT => {
                        format!("The folder and the {n}+ items in it will be moved to the Trash.")
                    }
                    Some(n) => format!(
                        "The folder and the {n} item{} in it will be moved to the Trash.",
                        if n == 1 { "" } else { "s" }
                    ),
                    None => "The file will be moved to the Trash.".to_owned(),
                } + " You can undo this with ⌘Z in Files.";
                let title = format!("Move “{name}” to the Trash?");
                this.ops_stat(&format!(
                    "fileop_preview kind=trash contents={:?} confirm={confirm}",
                    plan.contents
                ));
                if !confirm {
                    this.execute_plan(plan, root, false, window, cx);
                    return;
                }
                let answer = window.prompt(
                    PromptLevel::Warning,
                    &title,
                    Some(detail.as_str()),
                    &[
                        PromptButton::ok("Move to Trash"),
                        PromptButton::cancel("Cancel"),
                    ],
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    if matches!(answer.await, Ok(0)) {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.execute_plan(plan, root, false, window, cx)
                        });
                    }
                })
                .detach();
            });
        })
        .detach();
    }

    /// ドラッグで移す（確認は出さない。⌘Z で戻せる）。
    pub fn move_item(
        &mut self,
        path: PathBuf,
        into: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root_for(&into) else {
            return;
        };
        if path == into || path.parent() == Some(into.as_path()) {
            return;
        }
        self.run_request(Request::Move { path, into }, root, false, window, cx);
    }

    /// 計画と実行をバックグラウンドで行う。
    fn run_request(
        &mut self,
        req: Request,
        root: PathBuf,
        from_edit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ops_busy {
            return;
        }
        let task = cx
            .background_executor()
            .spawn(async move { ops::plan(&req) });
        cx.spawn_in(window, async move |this, cx| {
            let planned = task.await;
            let _ = this.update_in(cx, |this, window, cx| match planned {
                Ok(plan) => this.execute_plan(plan, root, from_edit, window, cx),
                Err(e) => this.op_failed(None, e, from_edit, cx),
            });
        })
        .detach();
    }

    fn op_failed(
        &mut self,
        kind: Option<OpKind>,
        e: OpError,
        from_edit: bool,
        cx: &mut Context<Self>,
    ) {
        self.ops_stat(&format!(
            "fileop kind={} result=error reason={e:?}",
            kind.map_or("plan", OpKind::label)
        ));
        if from_edit && let Some(edit) = self.edit.as_mut() {
            // 入力欄を残して、直せるようにする
            edit.committing = false;
        }
        cx.emit(FilesEvent::Notice(e.to_string()));
        cx.notify();
    }

    fn execute_plan(
        &mut self,
        plan: ops::Plan,
        root: PathBuf,
        from_edit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = plan.kind;
        // 記録の場所が無ければ何もしない（予定を先に記録できない操作はしない）
        let Some(journal) = self.journal.clone() else {
            self.op_failed(
                Some(kind),
                OpError::Journal("the settings folder is not available".into()),
                from_edit,
                cx,
            );
            return;
        };
        self.ops_busy = true;
        let trash = self.trash.clone();
        let started = Instant::now();
        let task = cx.background_executor().spawn(async move {
            let p = ops::perform(&plan, trash.as_ref(), &journal)?;
            let warn = p.record_error.map(|e| {
                format!("Done, but it could not be recorded, so it cannot be undone: {e}")
            });
            Ok::<_, OpError>((p.done, warn))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.ops_busy = false;
                match result {
                    Ok((done, warn)) => {
                        this.ops_stat(&format!(
                            "fileop kind={} result=ok recorded={} ms={:.1} to={}",
                            kind.label(),
                            warn.is_none(),
                            started.elapsed().as_secs_f64() * 1000.0,
                            done.to.display()
                        ));
                        if from_edit {
                            this.edit = None;
                            window.focus(&this.focus, cx);
                        }
                        this.after_done(&done, &root, warn, cx);
                    }
                    Err(e) => this.op_failed(Some(kind), e, from_edit, cx),
                }
            });
        })
        .detach();
    }

    /// 実行の後: 取り消しに積み（完了を記録できたときだけ）、木を読み直し、窓全体へ知らせる。
    fn after_done(
        &mut self,
        done: &Done,
        root: &Path,
        warn: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if warn.is_none() {
            self.undo_stack.push(done.clone());
            if self.undo_stack.len() > 100 {
                self.undo_stack.remove(0);
            }
        }
        let name = |p: &Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let (select, notice) = match done.kind {
            OpKind::NewFile | OpKind::NewFolder => (
                Some(done.to.clone()),
                format!("Created “{}”", name(&done.to)),
            ),
            OpKind::Rename => (
                Some(done.to.clone()),
                format!("Renamed to “{}”. Press ⌘Z to undo.", name(&done.to)),
            ),
            OpKind::Move => (
                Some(done.to.clone()),
                format!(
                    "Moved “{}” to “{}”. Press ⌘Z to undo.",
                    name(&done.to),
                    done.to.parent().map(name).unwrap_or_default()
                ),
            ),
            OpKind::Trash => (
                done.from
                    .as_ref()
                    .and_then(|f| f.parent().map(Path::to_path_buf)),
                format!(
                    "Moved “{}” to the Trash. Press ⌘Z to undo.",
                    done.from.as_deref().map(name).unwrap_or_default()
                ),
            ),
        };
        self.reload_after_op(root, select, cx);
        match done.kind {
            OpKind::NewFile => cx.emit(FilesEvent::OpenFile {
                path: done.to.clone(),
                root: root.to_path_buf(),
                preview: false,
            }),
            OpKind::Rename | OpKind::Move => {
                if let Some(from) = &done.from {
                    cx.emit(FilesEvent::PathsMoved {
                        from: from.clone(),
                        to: done.to.clone(),
                    });
                }
            }
            OpKind::Trash => {
                if let Some(from) = &done.from {
                    cx.emit(FilesEvent::PathsRemoved(from.clone()));
                }
            }
            OpKind::NewFolder => {}
        }
        cx.emit(FilesEvent::Notice(warn.unwrap_or(notice)));
        cx.emit(FilesEvent::StateChanged);
        cx.notify();
    }

    /// ⌘Z: 直前のファイル操作を取り消す（実行の後に変わっていたら戻さずに理由を出す）。
    pub fn undo_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ops_busy {
            return;
        }
        let Some(done) = self.undo_stack.pop() else {
            cx.emit(FilesEvent::Notice(
                "There is no file operation to undo.".into(),
            ));
            return;
        };
        let root = self
            .root_for(&done.to)
            .or_else(|| done.from.as_ref().and_then(|f| self.root_for(f)))
            .or_else(|| self.active_root());
        let Some(journal) = self.journal.clone() else {
            self.undo_stack.push(done);
            cx.emit(FilesEvent::Notice(
                OpError::Journal("the settings folder is not available".into()).to_string(),
            ));
            return;
        };
        self.ops_busy = true;
        let d = done.clone();
        let task = cx
            .background_executor()
            .spawn(async move { ops::undo(&d, &journal) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.ops_busy = false;
                match result {
                    Ok(undone) => {
                        this.ops_stat(&format!(
                            "fileop_undo kind={} result=ok recorded={} restored={:?}",
                            done.kind.label(),
                            undone.record_error.is_none(),
                            undone.restored
                        ));
                        if let Some(root) = &root {
                            this.reload_after_op(root, undone.restored.clone(), cx);
                        }
                        match &undone.restored {
                            Some(r) => cx.emit(FilesEvent::PathsMoved {
                                from: undone.removed.clone(),
                                to: r.clone(),
                            }),
                            None => cx.emit(FilesEvent::PathsRemoved(undone.removed.clone())),
                        }
                        let what = match done.kind {
                            OpKind::NewFile => "New File",
                            OpKind::NewFolder => "New Folder",
                            OpKind::Rename => "Rename",
                            OpKind::Move => "Move",
                            OpKind::Trash => "Move to Trash",
                        };
                        cx.emit(FilesEvent::Notice(match &undone.record_error {
                            None => format!("Undid {what}"),
                            Some(e) => format!("Undid {what}, but it could not be recorded: {e}"),
                        }));
                        cx.emit(FilesEvent::StateChanged);
                    }
                    Err(e) => {
                        this.ops_stat(&format!(
                            "fileop_undo kind={} result=error reason={e:?}",
                            done.kind.label()
                        ));
                        // 取り消しの予定を記録できなかった（何も変えていない）: もう一度試せる
                        if matches!(e, OpError::Journal(_)) {
                            this.undo_stack.push(done.clone());
                        }
                        cx.emit(FilesEvent::Notice(e.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 操作の後に木を読み直す（展開していたフォルダと、`select` の親を開いて選ぶ）。
    fn reload_after_op(&mut self, root: &Path, select: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(v) = self.view_mut(root) else {
            return;
        };
        let mut expanded = v.tree.expanded_dirs();
        if let Some(sel) = &select {
            let mut cur = sel.parent();
            while let Some(p) = cur {
                if !p.starts_with(root) || p == root {
                    break;
                }
                if !expanded.iter().any(|e| e == p) {
                    expanded.push(p.to_path_buf());
                }
                cur = p.parent();
            }
        }
        // 消えたフォルダは展開の一覧から外す（読み込みの失敗を避ける）
        expanded.retain(|d| d.is_dir());
        expanded.sort_by_key(|d| d.components().count());
        let root = root.to_path_buf();
        self.load_folder(root, expanded, select, true, cx);
    }

    /// 試験用の操作の列（`TERACLAW_UI_FILES_OPS`）の 1 つを行う。入力欄を使うもの（新規・名前の変更）は、
    /// 入力欄を開いて値を入れ、Return と同じ確定を行う。
    pub fn run_scripted_op(&mut self, op: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.active_root() else {
            stat("fileop_script result=no_folder");
            return;
        };
        let abs = |rel: &str| root.join(rel.trim());
        let select = |this: &mut Self, p: &Path| {
            this.context_target = Some(p.to_path_buf());
        };
        if op == "undo" {
            self.undo_last(window, cx);
            return;
        }
        let Some((verb, arg)) = op.split_once(':') else {
            stat(&format!("fileop_script result=bad_op op={op:?}"));
            return;
        };
        match verb {
            "new_file" | "new_folder" => {
                let p = abs(arg);
                let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
                    return;
                };
                let name = name.to_string_lossy().into_owned();
                select(self, dir);
                // 選んだ行がフォルダとして木に無い（ルート等）ときは、そのフォルダを直接使う
                let is_dir = verb == "new_folder";
                let dir = dir.to_path_buf();
                self.begin_edit(
                    EditKind::New { dir, is_dir },
                    root.clone(),
                    String::new(),
                    "Name",
                    window,
                    cx,
                );
                self.context_target = None;
                self.set_edit_value_and_commit(name, window, cx);
            }
            "rename" => {
                let Some((path, name)) = arg.split_once('=') else {
                    return;
                };
                select(self, &abs(path));
                self.start_rename(window, cx);
                self.set_edit_value_and_commit(name.to_owned(), window, cx);
            }
            "move" => {
                let Some((path, into)) = arg.split_once('>') else {
                    return;
                };
                let into = if into.trim().is_empty() || into.trim() == "." {
                    root.clone()
                } else {
                    abs(into)
                };
                self.move_item(abs(path), into, window, cx);
            }
            "trash" => {
                select(self, &abs(arg));
                self.request_trash(false, window, cx);
            }
            // 入力欄を開くだけ（撮影用）
            "rename_open" => {
                select(self, &abs(arg));
                self.start_rename(window, cx);
            }
            _ => stat(&format!("fileop_script result=bad_op op={op:?}")),
        }
    }

    fn set_edit_value_and_commit(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(edit) = &self.edit {
            edit.input
                .update(cx, |st, cx| st.set_value(value, window, cx));
        }
        self.commit_edit(window, cx);
    }

    fn on_new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.start_new(false, window, cx);
    }

    fn on_new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.start_new(true, window, cx);
    }

    fn on_rename(&mut self, _: &RenameItem, window: &mut Window, cx: &mut Context<Self>) {
        self.start_rename(window, cx);
    }

    fn on_trash(&mut self, _: &TrashItem, window: &mut Window, cx: &mut Context<Self>) {
        self.request_trash(true, window, cx);
    }

    fn on_undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.undo_last(window, cx);
    }

    fn on_cancel_edit(&mut self, _: &CancelEdit, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edit(window, cx);
    }

    /// 新しい項目の入力欄の行を出す位置（表示の行の番号、字下げの段）。
    fn new_row_slot(&self) -> Option<(usize, usize)> {
        let edit = self.edit.as_ref()?;
        let EditKind::New { dir, .. } = &edit.kind else {
            return None;
        };
        let v = self.active_view()?;
        if *dir == v.root {
            return Some((0, 0));
        }
        let ix = v.tree.index_of(dir)?;
        Some((ix + 1, v.tree.rows[ix].depth + 1))
    }

    /// 入力欄の行（新しい項目）。
    fn render_new_row(&self, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(edit) = &self.edit else {
            return div().h(px(TREE_ROW_H)).into_any_element();
        };
        let is_dir = matches!(edit.kind, EditKind::New { is_dir: true, .. });
        h_flex()
            .id("tree-new-row")
            .h(px(TREE_ROW_H))
            .w_full()
            .pl(px(6.0 + INDENT * depth as f32 + 12.0))
            .pr_2()
            .gap_1()
            .items_center()
            .bg(t.list_active)
            .child(
                svg()
                    .path(if is_dir {
                        "icons/folder.svg"
                    } else {
                        "icons/file.svg"
                    })
                    .size(px(13.))
                    .flex_none()
                    .text_color(t.muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&edit.input).xsmall().bordered(true)),
            )
            .into_any_element()
    }

    // ---- Git（S4b） ----

    /// Files ⇄ Git の切り替え。Git にしたら選んでいるタブのリポジトリを取り直す。
    pub fn set_mode(&mut self, git: bool, cx: &mut Context<Self>) {
        let mode = if git { Mode::Git } else { Mode::Files };
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if git && let Some(root) = self.active_root() {
            self.refresh_git(&root, "mode", cx);
        }
        cx.notify();
    }

    /// `root` のフォルダのタブのリポジトリの状態を、バックグラウンドで取り直す（取り直しの途中なら、
    /// 終わった後にもう一度）。
    pub fn refresh_git(&mut self, root: &Path, reason: &'static str, cx: &mut Context<Self>) {
        let git = self.git.clone();
        let Some(v) = self.view_mut(root) else {
            return;
        };
        if v.git.loading {
            v.git.again = true;
            return;
        }
        v.git.loading = true;
        let known = v.git.info.clone();
        let dir = root.to_path_buf();
        let task = cx.background_executor().spawn(async move {
            let started = Instant::now();
            let info = match known {
                Some(i) => Ok(Some(i)),
                None => teraclaw_files::git::repo_info(&git, &dir),
            };
            let result = match info {
                Ok(Some(info)) => {
                    teraclaw_files::git::status(&git, &info.top).map(|st| (Some(info), Some(st)))
                }
                Ok(None) => Ok((None, None)),
                Err(e) => Err(e),
            };
            let alias = match &result {
                Ok((Some(info), _)) => Some(top_alias(&dir, &info.top)),
                _ => None,
            };
            (result.map(|(i, s)| (i, s, alias)), started.elapsed())
        });
        let root = root.to_path_buf();
        cx.spawn(async move |this, cx| {
            let (result, elapsed) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_git(&root, result, elapsed, reason, cx)
            });
        })
        .detach();
    }

    fn finish_git(
        &mut self,
        root: &Path,
        result: GitLoad,
        elapsed: Duration,
        reason: &'static str,
        cx: &mut Context<Self>,
    ) {
        let log = self.git_log;
        let Some(v) = self.view_mut(root) else {
            return;
        };
        let g = &mut v.git;
        g.loading = false;
        g.detected = true;
        g.last_ms = Some(elapsed.as_secs_f64() * 1000.0);
        match result {
            Ok((info, status, alias)) => {
                g.info = info;
                g.top = alias;
                g.error = None;
                g.rows = status
                    .as_ref()
                    .map(git_list::build_rows)
                    .unwrap_or_default();
                if log {
                    stat(&format!(
                        "git_status reason={reason} repo={} entries={} ms={:.1} branch={}",
                        g.info.is_some(),
                        status.as_ref().map_or(0, |s| s.total()),
                        elapsed.as_secs_f64() * 1000.0,
                        status
                            .as_ref()
                            .map_or_else(String::new, |s| s.branch.label())
                    ));
                }
                g.status = status;
            }
            Err(e) => {
                if log {
                    stat(&format!("git_status reason={reason} error={e:?}"));
                }
                g.error = Some(e);
                g.status = None;
                g.rows.clear();
            }
        }
        let again = std::mem::take(&mut g.again);
        cx.emit(FilesEvent::GitChanged);
        cx.notify();
        if again {
            self.refresh_git(root, reason, cx);
        }
    }

    /// 選んでいるフォルダのタブのリポジトリを取り直す（更新のボタン・⌘R）。
    pub fn refresh_active_git(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        if let Some(root) = self.active_root() {
            self.refresh_git(&root, reason, cx);
        }
    }

    /// G に出すブランチ（選んでいるフォルダのタブのリポジトリ）。
    pub fn active_branch(&self) -> Option<(String, u32, u32)> {
        let st = self.active_view()?.git.status.as_ref()?;
        Some((st.branch.label(), st.branch.ahead, st.branch.behind))
    }

    /// 監視の範囲の材料: (ルート, 展開しているフォルダ)、`.git` の実体、変更のあるファイル。
    pub fn watch_inputs(&self) -> WatchSource {
        let folders = self
            .folders
            .iter()
            .map(|f| (f.root.clone(), f.tree.expanded_dirs()))
            .collect();
        let mut git_dirs: Vec<PathBuf> = Vec::new();
        let mut changed: Vec<PathBuf> = Vec::new();
        for f in &self.folders {
            if let (Some(info), Some(top)) = (&f.git.info, &f.git.top) {
                if !git_dirs.contains(&info.git_dir) {
                    git_dirs.push(info.git_dir.clone());
                }
                if let Some(st) = &f.git.status {
                    changed.extend(st.entries.iter().map(|e| top.join(&e.path)));
                }
            }
        }
        (folders, git_dirs, changed)
    }

    /// 監視の出来事: `.git` の状態が変わったリポジトリと、作業ツリーで変わったパスから、Git を
    /// 取り直すフォルダのタブのルートを返す。木の見えている階層が変わっていれば読み直す。
    pub fn on_fs_changed(
        &mut self,
        paths: &BTreeSet<PathBuf>,
        git_dirs: &BTreeSet<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Vec<PathBuf> {
        let mut refresh: Vec<PathBuf> = Vec::new();
        let mut reload: Vec<(PathBuf, Vec<PathBuf>, Option<PathBuf>)> = Vec::new();
        for f in &self.folders {
            if let (Some(info), Some(top)) = (&f.git.info, &f.git.top) {
                let meta = git_dirs.contains(&info.git_dir);
                let dot_git = top.join(".git");
                let work = paths
                    .iter()
                    .any(|p| p.starts_with(top) && !p.starts_with(&dot_git));
                if meta || work {
                    refresh.push(f.root.clone());
                }
            } else if paths.iter().any(|p| p.starts_with(&f.root)) {
                // まだリポジトリでない（後で git init された等）: 取り直して調べる
                refresh.push(f.root.clone());
            }
            // 木: 見えている階層（ルートか展開しているフォルダ）の直下が変わった
            let expanded = f.tree.expanded_dirs();
            let visible = paths.iter().any(|p| {
                p.parent()
                    .is_some_and(|parent| parent == f.root || expanded.iter().any(|d| d == parent))
            });
            if visible && f.loaded && f.error.is_none() {
                reload.push((f.root.clone(), expanded, f.tree.cursor_path()));
            }
        }
        for (root, exp, sel) in reload {
            self.load_folder(root, exp, sel, false, cx);
        }
        refresh
    }

    fn click_git_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(v) = self.active_view_mut() else {
            return;
        };
        let root = v.root.clone();
        let Some(top) = v.git.top.clone() else {
            return;
        };
        let Some(GitRow::Entry(e)) = v.git.rows.get(ix).cloned() else {
            return;
        };
        v.git.selected = Some(e.path.clone());
        cx.emit(FilesEvent::OpenDiff {
            path: top.join(&e.path),
            orig: e.orig_path.as_ref().map(|o| top.join(o)),
            root,
        });
        cx.notify();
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
                    this.set_mode(mode == Mode::Git, cx);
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
            .when(self.mode == Mode::Git, |d| {
                d.child(
                    div()
                        .id("git-refresh")
                        .flex_none()
                        .h_full()
                        .px_2()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.list_hover))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.refresh_active_git("button", cx)
                        }))
                        .child(
                            svg()
                                .path("icons/refresh-cw.svg")
                                .size(px(13.))
                                .text_color(t.muted_foreground),
                        ),
                )
            })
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
        let renaming = self
            .edit
            .as_ref()
            .filter(|ed| matches!(&ed.kind, EditKind::Rename { path } if *path == e.path))
            .map(|ed| ed.input.clone());
        // 落とした先のフォルダ（フォルダの行はその中、ファイルの行はその親。S4c）
        let drop_dir = if e.is_dir() {
            Some(e.path.clone())
        } else {
            e.path.parent().map(Path::to_path_buf)
        };
        let drag = DraggedItem {
            path: e.path.clone(),
            name: e.name.clone().into(),
        };
        h_flex()
            .id(("tree-row", ix))
            .on_drag(drag, |d, _, _, cx| cx.new(|_| DragGhost(d.name.clone())))
            .drag_over::<DraggedItem>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .when_some(drop_dir, |d, dir| {
                d.on_drop(cx.listener(move |this, item: &DraggedItem, window, cx| {
                    cx.stop_propagation();
                    this.move_item(item.path.clone(), dir.clone(), window, cx);
                }))
            })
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
            .map(|d| match renaming {
                Some(input) => d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&input).xsmall().bordered(true)),
                ),
                None => d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(fg)
                        .when(matches!(e.kind, EntryKind::Symlink { .. }), |d| d.italic())
                        .child(e.name.clone()),
                ),
            })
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
        let slot = self.new_row_slot();
        if v.tree.is_empty() && slot.is_none() {
            return placeholder("Empty folder", "", cx).into_any_element();
        }
        let root = v.root.clone();
        let count = v.tree.len() + usize::from(slot.is_some());
        div()
            .id("file-tree-area")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            // 行の無い所に落としたら、フォルダのタブのルートへ移す（S4c）
            .drag_over::<DraggedItem>(|style, _, _, cx| {
                style.bg(cx.theme().drop_target.opacity(0.4))
            })
            .on_drop(cx.listener(move |this, item: &DraggedItem, window, cx| {
                this.move_item(item.path.clone(), root.clone(), window, cx);
            }))
            .child(
                uniform_list(
                    "file-tree",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                        range
                            .map(|d| match slot {
                                Some((at, depth)) if d == at => this.render_new_row(depth, cx),
                                Some((at, _)) if d > at => this.render_row(d - 1, window, cx),
                                _ => this.render_row(d, window, cx),
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&v.scroll)
                .flex_1()
                .min_h_0(),
            )
            .into_any_element()
    }
}

/// リポジトリの一番上（git が返す実体のパス）を、フォルダのタブのルートの書き方にそろえる。
/// 例: ルート `/var/x/repo/sub`（実体 `/private/var/x/repo/sub`）、一番上 `/private/var/x/repo` →
/// `/var/x/repo`。そろえられなければ git の値のまま。
fn top_alias(root: &Path, top: &Path) -> PathBuf {
    if root.starts_with(top) {
        return top.to_path_buf();
    }
    let Ok(real) = std::fs::canonicalize(root) else {
        return top.to_path_buf();
    };
    let Ok(rel) = real.strip_prefix(top) else {
        return top.to_path_buf();
    };
    let mut alias = root.to_path_buf();
    for _ in rel.components() {
        if !alias.pop() {
            return top.to_path_buf();
        }
    }
    alias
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
            .on_action(cx.listener(Self::on_new_file))
            .on_action(cx.listener(Self::on_new_folder))
            .on_action(cx.listener(Self::on_rename))
            .on_action(cx.listener(Self::on_trash))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_cancel_edit))
            .child(self.render_mode_bar(cx));
        match self.mode {
            Mode::Git => root
                .child(self.render_folder_tabs(cx))
                .child(v_flex().flex_1().min_h_0().child(self.render_git(cx))),
            Mode::Files => root
                .child(self.render_folder_tabs(cx))
                .child(v_flex().flex_1().min_h_0().child(self.render_tree(cx))),
        }
    }
}
