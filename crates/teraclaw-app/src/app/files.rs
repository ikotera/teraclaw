//! F の Files: フォルダのタブ（複数。R-017・R-024）と、開いたフォルダだけ読む木（S4a）。
//!
//! - 木の状態はコア（`teraclaw_files::Tree`。file-classifier の `tree.rs` を写したもの）が持つ。
//!   この画面はそれを `uniform_list` で見えている行だけ描く
//! - フォルダの中身は、開いたときにだけバックグラウンドで読む（UI のスレッドでファイルを読まない）
//! - クリックで選択・ファイルなら仮のタブで開く、ダブルクリックで固定のタブ、矢印キーで移動・開閉
//!   （Zed のプロジェクトパネルと同じ）。右クリックは Reveal in Finder / Copy Path / Copy Relative Path
//! - Git のタブ（S4b）: 選んでいるフォルダのタブのリポジトリのブランチ・上流との差・変更の一覧。
//!   行のクリックで D に差分のタブを開く（`git_list.rs`）

mod git_list;

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_core::ui_state::{SavedFiles, SavedFolder};
use teraclaw_files::git::{Git, GitError, RepoInfo, Status};
use teraclaw_files::{Entry, EntryKind, KeyResult, ListOptions, Tree, folder_label};

pub use git_list::GitRow;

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
