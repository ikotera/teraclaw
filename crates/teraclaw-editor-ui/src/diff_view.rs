//! 差分のタブ（S4b。teraclaw の D。S4f で共有クレートへ移した）: HEAD と作業ツリーの差を GPUI Kit の差分の部品で出し、塊ごとに
//! 「Revert Hunk」で戻す。
//!
//! - 差分の計算・塊の取り消し・その取り消しはコア（`teraclaw_editor::hunks`）。HEAD の内容は
//!   `teraclaw_files::git`（`git ls-tree`・`git cat-file`。読み取りだけ）。どれもバックグラウンドで行う
//! - Kit の部品には、コアの塊から作った unified diff を渡す（表示の塊と取り消しの塊が必ず一致する）
//! - 取り消しの前に、戻す行を見せる確認の帯を出す（PLAN §5: プレビュー）。書き込みは S4a の
//!   安全な保存（衝突の検出・保存の前の内容の記録・一時ファイル → rename）。⌘Z（このタブにフォーカス
//!   があるとき）か File › Revert Last Save… で戻せる
//! - エディタで同じファイルに保存していない変更があれば、取り消さない（先に保存か破棄を求める）

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_editor::hunks::{self, DiffLimits, DiffOutcome, FileDiff, HunkError, LineKind};
use teraclaw_editor::{Baseline, History, SaveError, language_for};
use teraclaw_files::git::{Git, HeadBlob};

use crate::Undo;
use crate::editor::EditorPanel;
use crate::metrics::{TEXT, TEXT_SMALL};

/// 差分のタブから D（エディタ）への知らせ。
#[derive(Clone, Debug)]
pub enum DiffViewEvent {
    /// 通常のエディタで開く。
    OpenFile(PathBuf),
    /// ファイルを書いた（塊の取り消し・その取り消し）。開いているエディタのタブを読み直し、Git の
    /// 一覧を取り直す。
    FileWritten(PathBuf),
    Notice(String),
}

/// 読み込みの結果（バックグラウンドのスレッドから）。
struct Loaded {
    label: String,
    outcome: Result<DiffOutcome, String>,
    /// 作業ツリーのファイルの基準（無ければ `None` = 消された）。
    baseline: Option<Baseline>,
    /// HEAD の側が読めなかった理由（大きすぎる・ファイルでない）。
    head_note: Option<String>,
    ms: f64,
}

/// 表示の段階。
enum Phase {
    Loading,
    Ready,
    /// 内容を出さない（理由の題と説明）。
    Unsupported(&'static str, String),
    Failed(String),
}

/// 帯の知らせ（成功は控えめ、失敗は目立つ色）。
#[derive(Clone)]
struct Message {
    text: String,
    error: bool,
}

pub struct DiffView {
    /// 作業ツリーのファイル（絶対パス。フォルダのタブのルートの書き方）。
    pub path: PathBuf,
    /// 名前の変更の元（HEAD の側はこのパスで読む）。
    pub orig: Option<PathBuf>,
    git: Git,
    history: Option<History>,
    editor: WeakEntity<EditorPanel>,
    label: String,
    phase: Phase,
    state: Option<Entity<DiffState>>,
    kit_path: SharedString,
    diff: Option<Arc<FileDiff>>,
    /// 今出している unified diff（作り直しても同じなら、表示と確認の帯をそのまま保つ）。
    patch: String,
    baseline: Option<Baseline>,
    head_note: Option<String>,
    confirm: Option<usize>,
    message: Option<Message>,
    busy: bool,
    /// このタブで行った塊の取り消しの記録（⌘Z で新しい順に戻す）。
    undo: Vec<String>,
    split: bool,
    pub focus: FocusHandle,
    log: bool,
    /// 読み込みの番号（古い結果を捨てる）。
    generation: u64,
}

impl EventEmitter<DiffViewEvent> for DiffView {}

fn stat(line: &str) {
    eprintln!("TERACLAW_STAT {line}");
}

/// 文字数で切る（日本語をバイト位置で切らない）。
fn clip(s: &str, max_chars: usize) -> String {
    let mut it = s.chars();
    let head: String = it.by_ref().take(max_chars).collect();
    if it.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// `path` のリポジトリの一番上からの相対パス（`/` 区切り）。ファイルが消えていても、
/// 存在する親までたどって実体のパスで比べる。
fn rel_in_repo(path: &Path, top: &Path) -> Option<PathBuf> {
    let mut anc = path.parent()?;
    loop {
        if let Ok(real) = std::fs::canonicalize(anc) {
            let tail = path.strip_prefix(anc).ok()?;
            let rel = real.strip_prefix(top).ok()?;
            return Some(rel.join(tail));
        }
        anc = anc.parent()?;
    }
}

fn label_of(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

/// バックグラウンドで差分を作る。
fn load_blocking(git: &Git, path: &Path, orig: Option<&Path>) -> Loaded {
    let started = Instant::now();
    let limits = DiffLimits::default();
    let fail = |label: String, e: String| Loaded {
        label,
        outcome: Err(e),
        baseline: None,
        head_note: None,
        ms: started.elapsed().as_secs_f64() * 1000.0,
    };
    let fallback = path.display().to_string();
    // リポジトリ（ファイルが消えていても、存在する親から調べる）
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d.is_dir() {
            break;
        }
        dir = d.parent();
    }
    let Some(dir) = dir else {
        return fail(fallback, "The folder of this file does not exist.".into());
    };
    let info = match teraclaw_files::git::repo_info(git, dir) {
        Ok(Some(i)) => i,
        Ok(None) => return fail(fallback, "This file is not inside a Git repository.".into()),
        Err(e) => return fail(fallback, e.to_string()),
    };
    let Some(rel) = rel_in_repo(path, &info.top) else {
        return fail(fallback, "This file is outside the repository.".into());
    };
    let label = label_of(&rel);
    let head_rel = orig
        .and_then(|o| rel_in_repo(o, &info.top))
        .unwrap_or_else(|| rel.clone());
    let (base, head_note) =
        match teraclaw_files::git::head_blob(git, &info.top, &head_rel, limits.max_bytes) {
            Ok(HeadBlob::Blob { bytes, .. }) => (Some(bytes), None),
            Ok(HeadBlob::Missing) => (None, None),
            Ok(HeadBlob::TooLarge { size }) => {
                return Loaded {
                    label,
                    outcome: Ok(DiffOutcome::TooLarge {
                        bytes: size,
                        lines: 0,
                    }),
                    baseline: None,
                    head_note: None,
                    ms: started.elapsed().as_secs_f64() * 1000.0,
                };
            }
            Ok(HeadBlob::NotAFile) => (
                None,
                Some(
                    "In HEAD this path is not a regular file (for example, a submodule)."
                        .to_owned(),
                ),
            ),
            Err(e) => return fail(label, e.to_string()),
        };
    // 作業ツリー（大きすぎるものは読まない）
    let size = std::fs::metadata(path).map(|m| m.len()).ok();
    if size.is_some_and(|s| s > limits.max_bytes) {
        return Loaded {
            label,
            outcome: Ok(DiffOutcome::TooLarge {
                bytes: size.unwrap_or(0),
                lines: 0,
            }),
            baseline: None,
            head_note,
            ms: started.elapsed().as_secs_f64() * 1000.0,
        };
    }
    let work = match teraclaw_editor::document::read_disk(path) {
        Ok(w) => w,
        Err(e) => return fail(label, format!("Cannot read the file: {e}")),
    };
    let outcome = hunks::compute(
        base.as_deref(),
        work.as_ref().map(|(_, b)| b.as_slice()),
        &limits,
    );
    Loaded {
        label,
        outcome: Ok(outcome),
        baseline: work.map(|(b, _)| b),
        head_note,
        ms: started.elapsed().as_secs_f64() * 1000.0,
    }
}

impl DiffView {
    pub fn new(
        path: PathBuf,
        orig: Option<PathBuf>,
        history: Option<History>,
        editor: WeakEntity<EditorPanel>,
        log: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let label = path.display().to_string();
        let mut this = Self {
            path,
            orig,
            git: Git::default(),
            history,
            editor,
            label,
            phase: Phase::Loading,
            state: None,
            kit_path: SharedString::default(),
            diff: None,
            patch: String::new(),
            baseline: None,
            head_note: None,
            confirm: None,
            message: None,
            busy: false,
            undo: Vec::new(),
            split: false,
            focus: cx.focus_handle(),
            log,
            generation: 0,
        };
        this.reload(cx);
        this
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    // ---- ホストが状態を読む口（S4f。読むだけ） ----

    /// 差分を出せたときの塊の数（読み込みの途中・出せない差分・失敗は `None`）。
    pub fn hunk_count(&self) -> Option<usize> {
        match self.phase {
            Phase::Ready => self.diff.as_ref().map(|d| d.hunks().len()),
            _ => None,
        }
    }

    /// 帯に出している知らせ（取り消しの結果・取り消せない理由）。
    pub fn message(&self) -> Option<&str> {
        self.message.as_ref().map(|m| m.text.as_str())
    }

    /// 書き込み（塊の取り消し・その取り消し）の途中か。
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        self.split = split;
        if let Some(s) = &self.state {
            let mode = if split {
                DiffMode::Split
            } else {
                DiffMode::Unified
            };
            s.update(cx, |s, cx| s.set_mode(mode, cx));
        }
        cx.notify();
    }

    /// 差分を作り直す（バックグラウンド）。
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let git = self.git.clone();
        let path = self.path.clone();
        let orig = self.orig.clone();
        let task = cx
            .background_executor()
            .spawn(async move { load_blocking(&git, &path, orig.as_deref()) });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.finish_load(loaded, cx);
                }
            });
        })
        .detach();
    }

    fn finish_load(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        self.label = loaded.label;
        self.head_note = loaded.head_note;
        self.baseline = loaded.baseline;
        // 同じ差分なら表示（位置）と確認の帯をそのまま保つ
        if let (Ok(DiffOutcome::Text(d)), Phase::Ready) = (&loaded.outcome, &self.phase)
            && self.diff.is_some()
            && d.to_patch(&self.label) == self.patch
        {
            self.diff = Some(Arc::new(d.clone()));
            return;
        }
        // 確認の帯の塊は、差分が変わったら意味が変わるので閉じる
        self.confirm = None;
        let outcome = match loaded.outcome {
            Ok(o) => o,
            Err(e) => {
                if self.log {
                    stat("diff_open result=error");
                }
                self.diff = None;
                self.patch.clear();
                self.phase = Phase::Failed(e);
                cx.notify();
                return;
            }
        };
        match outcome {
            DiffOutcome::Text(d) => {
                let patch = d.to_patch(&self.label);
                self.patch = patch.clone();
                let files = match DiffFile::parse(&patch) {
                    Ok(f) => f,
                    Err(e) => {
                        self.phase =
                            Phase::Failed(format!("Cannot show this diff ({}).", e.message()));
                        cx.notify();
                        return;
                    }
                };
                if self.log {
                    stat(&format!(
                        "diff_open result=ok hunks={} added={} removed={} ms={:.1}",
                        d.hunks().len(),
                        d.additions(),
                        d.deletions(),
                        loaded.ms
                    ));
                }
                let lang = language_for(&self.path).id;
                let files: Vec<DiffFile> =
                    files.into_iter().map(|f| f.with_language(lang)).collect();
                if let Some(f) = files.first() {
                    self.kit_path = f.path().clone();
                }
                let mode = if self.split {
                    DiffMode::Split
                } else {
                    DiffMode::Unified
                };
                match &self.state {
                    Some(s) => s.update(cx, |s, cx| s.set_files(files, cx)),
                    None => {
                        self.state = Some(cx.new(|cx| DiffState::new(files, cx).with_mode(mode)))
                    }
                }
                self.diff = Some(Arc::new(d));
                self.phase = Phase::Ready;
            }
            DiffOutcome::Binary => {
                self.unsupported(
                    "Binary file",
                    "This file contains binary data, so its content is not shown.".into(),
                );
            }
            DiffOutcome::NotUtf8 => {
                self.unsupported(
                    "Not UTF-8 text",
                    "This file is not UTF-8 text, so its content is not shown.".into(),
                );
            }
            DiffOutcome::TooLarge { bytes, lines } => {
                let what = if lines > 0 {
                    format!(
                        "{} lines",
                        teraclaw_editor::document::group_digits(lines as u64)
                    )
                } else {
                    teraclaw_editor::document::format_bytes(bytes)
                };
                self.unsupported(
                    "Diff too large",
                    format!("This file is too large to show as a diff ({what})."),
                );
            }
        }
        cx.notify();
    }

    fn unsupported(&mut self, title: &'static str, note: String) {
        if self.log {
            stat(&format!("diff_open result=unsupported reason={title:?}"));
        }
        self.diff = None;
        self.patch.clear();
        self.phase = Phase::Unsupported(title, note);
    }

    fn set_message(&mut self, text: impl Into<String>, error: bool) {
        self.message = Some(Message {
            text: text.into(),
            error,
        });
    }

    /// エディタで同じファイルに保存していない変更があるか。
    fn editor_dirty(&self, cx: &App) -> bool {
        self.editor
            .upgrade()
            .is_some_and(|e| e.read(cx).is_dirty_path(&self.path))
    }

    // ---- 塊の取り消し ----

    /// 「Revert Hunk」を押した: 戻す内容を見せる確認の帯を出す（取り消せないときは理由を出す）。
    pub fn request_revert(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(diff) = self.diff.clone() else {
            return;
        };
        if ix >= diff.hunks().len() {
            return;
        }
        if let Some(why) = diff.revert_blocker() {
            if self.log {
                stat("hunk_revert result=blocked");
            }
            self.set_message(why, true);
            cx.notify();
            return;
        }
        if self.editor_dirty(cx) {
            if self.log {
                stat("hunk_revert result=dirty");
            }
            let name = self.name();
            self.set_message(
                format!("Not reverted: “{name}” has unsaved edits in the editor. Save or discard them first, because reverting a hunk writes the file on disk."),
                true,
            );
            cx.notify();
            return;
        }
        self.message = None;
        self.confirm = Some(ix);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// 確認の帯の「Revert Hunk」。
    pub fn confirm_revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.confirm.take() {
            self.revert(ix, window, cx);
        }
    }

    pub fn cancel_revert(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        cx.notify();
    }

    /// 塊を取り消す（確認の後。試験用の自動の操作からも呼ぶ）。
    pub fn revert(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.editor_dirty(cx) {
            if self.log {
                stat("hunk_revert result=dirty");
            }
            self.set_message(
                format!(
                    "Not reverted: “{}” has unsaved edits in the editor. Save or discard them first.",
                    self.name()
                ),
                true,
            );
            cx.notify();
            return;
        }
        if self.diff.is_none() || self.baseline.is_none() {
            if self.log {
                stat("hunk_revert result=not_ready");
            }
            return;
        }
        if let Some(why) = self.diff.as_ref().and_then(|d| d.revert_blocker()) {
            if self.log {
                stat("hunk_revert result=blocked");
            }
            self.set_message(why, true);
            cx.notify();
            return;
        }
        let (Some(diff), Some(history)) = (self.diff.clone(), self.history.clone()) else {
            self.set_message(
                "Cannot revert: there is no settings folder for the save history.",
                true,
            );
            cx.notify();
            return;
        };
        let Some(expected) = self.baseline.clone() else {
            return;
        };
        self.busy = true;
        self.confirm = None;
        let path = self.path.clone();
        let total = diff.hunks().len();
        let task = cx.background_executor().spawn(async move {
            hunks::revert_hunk_on_disk(&path, &diff, ix, &expected, &history)
        });
        let log = self.log;
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let name = this.name();
                match result {
                    Ok(saved) => {
                        if log {
                            stat(&format!("hunk_revert result=ok hunk={ix} record={}", saved.record.is_some()));
                        }
                        let undo_hint = match &saved.record {
                            Some(r) => {
                                this.undo.push(r.id.clone());
                                "Press ⌘Z to undo."
                            }
                            None => "The save history could not be updated, so this cannot be undone here.",
                        };
                        this.set_message(
                            format!("Reverted hunk {} of {total} in “{name}”. {undo_hint}", ix + 1),
                            false,
                        );
                        cx.emit(DiffViewEvent::FileWritten(this.path.clone()));
                        // ⌘Z がこのタブに届くように
                        window.focus(&this.focus, cx);
                    }
                    Err(HunkError::Save(SaveError::Conflict(_))) => {
                        if log {
                            stat("hunk_revert result=conflict");
                        }
                        this.set_message(
                            "Not reverted: the file changed on disk after this diff was shown. The diff has been refreshed; check it and try again.",
                            true,
                        );
                    }
                    Err(e) => {
                        if log {
                            stat(&format!("hunk_revert result=error reason={e:?}"));
                        }
                        this.set_message(e.to_string(), true);
                    }
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// ⌘Z: このタブで最後に行った塊の取り消しを戻す。
    pub fn undo_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(history) = self.history.clone() else {
            return;
        };
        let Some(id) = self.undo.last().cloned() else {
            cx.emit(DiffViewEvent::Notice("Nothing to undo in this diff".into()));
            return;
        };
        self.busy = true;
        self.confirm = None;
        let path = self.path.clone();
        let task = cx
            .background_executor()
            .spawn(async move { hunks::undo_revert(&path, &id, &history) });
        let log = self.log;
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _window, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        if log {
                            stat("hunk_undo result=ok");
                        }
                        this.undo.pop();
                        this.set_message("Undid the hunk revert. The file is back to its content before the revert.", false);
                        cx.emit(DiffViewEvent::FileWritten(this.path.clone()));
                    }
                    Err(HunkError::NotLatest) => {
                        if log {
                            stat("hunk_undo result=not_latest");
                        }
                        this.undo.clear();
                        this.set_message(HunkError::NotLatest.to_string(), true);
                    }
                    Err(HunkError::Save(SaveError::Conflict(_))) => {
                        if log {
                            stat("hunk_undo result=conflict");
                        }
                        this.set_message(
                            "Not undone: the file changed on disk after the hunk was reverted.",
                            true,
                        );
                    }
                    Err(e) => {
                        if log {
                            stat(&format!("hunk_undo result=error reason={e:?}"));
                        }
                        this.set_message(e.to_string(), true);
                    }
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn on_undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.undo_last(window, cx);
    }

    // ---- 描画 ----

    fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let counts = self
            .diff
            .as_ref()
            .map(|d| (d.hunks().len(), d.additions(), d.deletions()));
        let state = self.state.clone();
        let state2 = self.state.clone();
        // 狭い窓ではボタンを次の行へ折り返す（題名は 120 px まで縮める）
        h_flex()
            .min_h(px(28.))
            .flex_none()
            .flex_wrap()
            .w_full()
            .px_2()
            .gap_x_2()
            .items_center()
            .border_b_1()
            .border_color(t.border.opacity(0.6))
            .text_size(px(TEXT_SMALL))
            .text_color(t.muted_foreground)
            .child(
                svg()
                    .path("icons/file-diff.svg")
                    .size(px(12.))
                    .flex_none()
                    .text_color(t.muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .truncate()
                    .child(format!("{} — Changes since HEAD", self.label)),
            )
            .when_some(counts, |d, (n, add, del)| {
                d.child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .child(div().text_color(t.success).child(format!("+{add}")))
                        .child(div().text_color(t.danger).child(format!("−{del}")))
                        .child(div().child(match n {
                            1 => "1 hunk".to_owned(),
                            n => format!("{n} hunks"),
                        })),
                )
            })
            .child(
                Button::new("diff-prev")
                    .icon(IconName::ChevronUp)
                    .xsmall()
                    .ghost()
                    .tooltip("Previous Change")
                    .disabled(state.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(s) = &state {
                            s.update(cx, |s, cx| s.previous_change(cx));
                        }
                    }),
            )
            .child(
                Button::new("diff-next")
                    .icon(IconName::ChevronDown)
                    .xsmall()
                    .ghost()
                    .tooltip("Next Change")
                    .disabled(state2.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(s) = &state2 {
                            s.update(cx, |s, cx| s.next_change(cx));
                        }
                    }),
            )
            .child(
                Button::new("diff-mode")
                    .label(if self.split { "Unified" } else { "Split" })
                    .xsmall()
                    .ghost()
                    .tooltip(if self.split {
                        "Show the changes in one column"
                    } else {
                        "Show HEAD and the working file side by side"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.set_split(!this.split, cx))),
            )
            .child(
                Button::new("diff-open-file")
                    .label("Open File")
                    .xsmall()
                    .ghost()
                    .disabled(!self.path.is_file())
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(DiffViewEvent::OpenFile(this.path.clone()))
                    })),
            )
            .child(
                Button::new("diff-undo")
                    .icon(IconName::Undo2)
                    .xsmall()
                    .ghost()
                    .tooltip("Undo Last Hunk Revert (⌘Z)")
                    .disabled(self.undo.is_empty() || self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.undo_last(window, cx))),
            )
    }

    fn render_message(&self, cx: &mut Context<Self>) -> Option<Div> {
        let m = self.message.clone()?;
        let t = cx.theme().clone();
        Some(
            h_flex()
                .w_full()
                .flex_none()
                .px_2()
                .py_1()
                .gap_2()
                .items_center()
                .bg(if m.error {
                    t.danger.opacity(0.12)
                } else {
                    t.info.opacity(0.10)
                })
                .border_b_1()
                .border_color(if m.error {
                    t.danger.opacity(0.4)
                } else {
                    t.info.opacity(0.35)
                })
                .text_size(px(TEXT_SMALL + 1.0))
                .child(
                    svg()
                        .path(if m.error {
                            "icons/triangle-alert.svg"
                        } else {
                            "icons/info.svg"
                        })
                        .size(px(13.))
                        .flex_none()
                        .text_color(if m.error { t.danger } else { t.info }),
                )
                .child(div().flex_1().min_w_0().child(m.text))
                .child(
                    Button::new("diff-message-dismiss")
                        .label("Dismiss")
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.message = None;
                            cx.notify();
                        })),
                ),
        )
    }

    /// 確認の帯: 戻す塊の行（消した行が戻り、足した行が消える）を見せて、押してから書く。
    fn render_confirm(&self, cx: &mut Context<Self>) -> Option<Div> {
        let ix = self.confirm?;
        let diff = self.diff.as_ref()?;
        let h = diff.hunks().get(ix)?;
        let t = cx.theme().clone();
        let (a, b) = h.changed_new_lines();
        let lines = if a == b {
            format!("line {a}")
        } else {
            format!("lines {a}–{b}")
        };
        let back = match h.removed {
            1 => "1 line comes back".to_owned(),
            n => format!("{n} lines come back"),
        };
        let away = match h.added {
            1 => "1 line goes away".to_owned(),
            n => format!("{n} lines go away"),
        };
        let text = format!(
            "Revert hunk {} of {} in “{}”? Around {lines}, the working file goes back to HEAD: {back} and {away}. You can undo with ⌘Z or File › Revert Last Save…",
            ix + 1,
            diff.hunks().len(),
            self.name(),
        );
        const MAX_PREVIEW: usize = 12;
        let rows: Vec<(LineKind, String)> = diff
            .hunk_lines(ix)
            .into_iter()
            .filter(|(k, _)| *k != LineKind::Context)
            .map(|(k, s)| (k, clip(s.trim_end_matches(['\n', '\r']), 160)))
            .collect();
        let more = rows.len().saturating_sub(MAX_PREVIEW);
        let mut preview = v_flex()
            .w_full()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(t.background)
            .border_1()
            .border_color(t.border)
            .font_family(t.mono_font_family.clone())
            .text_size(px(TEXT_SMALL));
        for (k, s) in rows.into_iter().take(MAX_PREVIEW) {
            let (sign, color, note) = match k {
                LineKind::Removed => ("+", t.success, "comes back"),
                _ => ("−", t.danger, "goes away"),
            };
            preview = preview.child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(div().flex_none().w(px(10.)).text_color(color).child(sign))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.foreground)
                            .child(s),
                    )
                    .child(div().flex_none().text_color(t.muted_foreground).child(note)),
            );
        }
        if more > 0 {
            preview = preview.child(
                div()
                    .text_color(t.muted_foreground)
                    .child(format!("… and {more} more lines")),
            );
        }
        Some(
            v_flex()
                .w_full()
                .flex_none()
                .px_2()
                .py_1p5()
                .gap_1p5()
                .bg(t.warning.opacity(0.13))
                .border_b_1()
                .border_color(t.warning.opacity(0.5))
                .text_size(px(TEXT_SMALL + 1.0))
                .child(
                    h_flex()
                        .gap_2()
                        .items_start()
                        .child(
                            svg()
                                .path("icons/triangle-alert.svg")
                                .size(px(13.))
                                .flex_none()
                                .mt(px(2.))
                                .text_color(t.warning),
                        )
                        .child(div().flex_1().min_w_0().child(text))
                        .child(
                            Button::new("hunk-confirm")
                                .label("Revert Hunk")
                                .xsmall()
                                .danger()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_revert(window, cx)
                                })),
                        )
                        .child(
                            Button::new("hunk-cancel")
                                .label("Cancel")
                                .xsmall()
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_revert(cx))),
                        ),
                )
                .child(preview),
        )
    }

    fn render_body(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let center = |title: String, note: String| {
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_1()
                .px_4()
                .text_color(t.muted_foreground)
                .child(div().text_size(px(TEXT)).child(title))
                .child(
                    div()
                        .text_size(px(TEXT_SMALL))
                        .opacity(0.9)
                        .text_center()
                        .child(note),
                )
                .into_any_element()
        };
        match &self.phase {
            Phase::Loading => center("Loading…".into(), String::new()),
            Phase::Failed(e) => center("Cannot show the changes".into(), e.clone()),
            Phase::Unsupported(title, note) => center((*title).into(), note.clone()),
            Phase::Ready => {
                let (Some(state), Some(diff)) = (&self.state, &self.diff) else {
                    return center("Loading…".into(), String::new());
                };
                if diff.is_empty() {
                    return center("No changes".into(), "This file matches HEAD.".into());
                }
                let _ = window;
                // 塊ごとの「Revert Hunk」: 各塊の最後の行の下に置く
                let mut anchors: HashMap<DiffLinePosition, usize> = HashMap::new();
                let mut notes: Vec<String> = Vec::new();
                for (i, h) in diff.hunks().iter().enumerate() {
                    let (new_side, line) = h.last_line();
                    let side = if new_side {
                        DiffSide::Modified
                    } else {
                        DiffSide::Original
                    };
                    anchors.insert(DiffLinePosition::new(self.kit_path.clone(), side, line), i);
                    notes.push(format!(
                        "Hunk {} of {} · −{} +{}",
                        i + 1,
                        diff.hunks().len(),
                        h.removed,
                        h.added
                    ));
                }
                let annotations: Vec<DiffAnnotation> = anchors
                    .iter()
                    .map(|(pos, i)| DiffAnnotation::line(("hunk-annotation", *i), pos.clone()))
                    .collect();
                let anchors = Rc::new(anchors);
                let notes = Rc::new(notes);
                let weak = cx.entity().downgrade();
                let blocked = diff.revert_blocker().is_some() || self.busy;
                Diff::new(state)
                    .flex_1()
                    .min_h_0()
                    .annotations(annotations)
                    .render_annotation(move |ann, _window, cx| {
                        let ix = ann
                            .position()
                            .and_then(|p| anchors.get(p).copied())
                            .unwrap_or(0);
                        let t = cx.theme();
                        let weak = weak.clone();
                        h_flex()
                            .w_full()
                            .px_2()
                            .py_0p5()
                            .gap_2()
                            .items_center()
                            .border_t_1()
                            .border_b_1()
                            .border_color(t.border.opacity(0.5))
                            .bg(t.muted.opacity(0.35))
                            .text_size(px(TEXT_SMALL))
                            .text_color(t.muted_foreground)
                            .child(div().child(notes.get(ix).cloned().unwrap_or_default()))
                            .child(
                                Button::new(("revert-hunk", ix))
                                    .label("Revert Hunk")
                                    .icon(IconName::Undo2)
                                    .xsmall()
                                    .disabled(blocked)
                                    .on_click(move |_, window, cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.request_revert(ix, window, cx)
                                        });
                                    }),
                            )
                            .into_any_element()
                    })
                    .into_any_element()
            }
        }
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let mut root = v_flex()
            .id("diff-view")
            .key_context("DiffView")
            .track_focus(&self.focus)
            .size_full()
            .bg(t.background)
            .on_action(cx.listener(Self::on_undo))
            .child(self.render_toolbar(cx));
        if let Some(note) = &self.head_note {
            root = root.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.muted_foreground)
                    .child(note.clone()),
            );
        }
        if let Some(b) = self.render_message(cx) {
            root = root.child(b);
        }
        if let Some(c) = self.render_confirm(cx) {
            root = root.child(c);
        }
        if let Some(d) = self.diff.as_ref()
            && let Some(why) = d.revert_blocker()
            && !d.is_empty()
        {
            root = root.child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.muted_foreground)
                    .child(why),
            );
        }
        root.child(self.render_body(window, cx))
    }
}

#[cfg(test)]
mod tests {
    // `use super::*` は gpui の `test` 属性まで取り込み、`#[test]` が展開できなくなるので、個別に取り込む
    use super::{DiffFile, DiffLimits, DiffOutcome, clip, hunks, rel_in_repo};
    use std::path::PathBuf;

    #[test]
    fn clip_counts_characters() {
        assert_eq!(clip("日本語のテキスト", 3), "日本語…");
        assert_eq!(clip("abc", 3), "abc");
    }

    #[test]
    fn kit_parses_our_patch_with_spaces_and_japanese() {
        let d = match hunks::compute(
            Some("一\n二\n三\n".as_bytes()),
            Some("一\n二の変更\n三\n四\n".as_bytes()),
            &DiffLimits::default(),
        ) {
            DiffOutcome::Text(d) => d,
            _ => panic!("not text"),
        };
        let patch = d.to_patch("日本 語/メモ 1.md");
        let files = DiffFile::parse(&patch).unwrap_or_default();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].additions(), 2);
        assert_eq!(files[0].deletions(), 1);
        let path = files[0].path().to_string();
        assert!(path.ends_with("メモ 1.md"), "{path}");
    }

    #[test]
    fn rel_in_repo_follows_existing_parents() {
        let dir = std::env::temp_dir().join(format!("teraclaw-relrepo-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("a"));
        let top = std::fs::canonicalize(&dir).unwrap_or(dir.clone());
        // 消えたフォルダの中のファイルでも、存在する親から相対パスを作る
        let p = dir.join("a").join("gone").join("x.txt");
        assert_eq!(
            rel_in_repo(&p, &top),
            Some(PathBuf::from("a").join("gone").join("x.txt"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
