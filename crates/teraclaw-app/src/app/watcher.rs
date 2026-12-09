//! 範囲を絞ったファイルの監視（S4b）。
//!
//! - 監視は `notify`（GPUI Kit が既に依存している版。macOS は FSEvents）で、**再帰しない**監視だけを
//!   使う。範囲はコア（`teraclaw_files::watch::plan`）が決める: フォルダのタブのルートと展開している
//!   フォルダ、開いているファイルのあるフォルダ、Git の一覧に出ているファイルのあるフォルダ、`.git` の
//!   一番上と `.git/refs/heads`。`target`・`node_modules` 等は監視しない。上限 400 か所
//! - 出来事はコアの [`Batcher`] でまとめ（前面: 静かになって 0.3 秒・最初から最長 1 秒、裏: 2 秒・
//!   6 秒）、1 回の反映にする: 木の見えている階層の読み直し、Git の取り直し（同じリポジトリは前面 1 秒・
//!   裏 5 秒に 1 回まで）、開いているファイルの「外で変わった」の確認、差分のタブの作り直し
//! - 出来事が無ければタイマーも動かない（無操作時の CPU を使わない）
//! - 監視を始められない・場所を足せない（ネットワークドライブ等）ときは落ちずに、手動の更新と
//!   窓が前面に戻ったときの確認（S4a）に任せる

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::*;
use notify::{EventKind, PathOp, Watcher as _};

use teraclaw_files::watch::{self, Batch, Batcher, RateLimit, WatchInputs};

use super::workspace::Workspace;

fn stat(line: &str) {
    eprintln!("TERACLAW_STAT {line}");
}

const FG_TIMING: (Duration, Duration) = (Duration::from_millis(300), Duration::from_millis(1000));
const BG_TIMING: (Duration, Duration) = (Duration::from_millis(2000), Duration::from_millis(6000));
const FG_GIT_INTERVAL: Duration = Duration::from_secs(1);
const BG_GIT_INTERVAL: Duration = Duration::from_secs(5);

/// 監視の状態（[`Workspace`] が持つ）。
pub struct FsWatch {
    watcher: Option<notify::RecommendedWatcher>,
    dirs: Vec<PathBuf>,
    git_dirs: Vec<PathBuf>,
    batcher: Batcher,
    timer: Option<Task<()>>,
    plan_task: Option<Task<()>>,
    rate: RateLimit,
    delayed: BTreeMap<PathBuf, Task<()>>,
    foreground: bool,
    /// 上限で外した場所がある。
    pub truncated: bool,
    /// 足せなかった場所の数。
    pub failed: usize,
    /// 監視を始められなかった理由。
    pub error: Option<String>,
    log: bool,
    _recv: Option<Task<()>>,
}

impl FsWatch {
    /// 監視しない（`TERACLAW_GIT_WATCH=0`）。開いた時点の窓は裏として扱う（前面になれば知らせが来る）。
    pub fn disabled(log: bool) -> Self {
        Self {
            watcher: None,
            dirs: Vec::new(),
            git_dirs: Vec::new(),
            batcher: Batcher::new(BG_TIMING.0, BG_TIMING.1),
            timer: None,
            plan_task: None,
            rate: RateLimit::default(),
            delayed: BTreeMap::new(),
            foreground: false,
            truncated: false,
            failed: 0,
            error: None,
            log,
            _recv: None,
        }
    }

    /// 監視を始める。出来事は別のスレッド（notify の）からチャンネルで UI へ渡す。
    pub fn start(log: bool, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let mut this = Self::disabled(log);
        if window.is_window_active() {
            this.foreground = true;
            this.batcher.set_timing(FG_TIMING.0, FG_TIMING.1);
        }
        let (tx, rx) = smol::channel::unbounded::<Vec<PathBuf>>();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                // 読み取り（Linux の inotify は開く・読むでも知らせる）は変更ではない
                if matches!(ev.kind, EventKind::Access(_)) || ev.paths.is_empty() {
                    return;
                }
                let _ = tx.try_send(ev.paths);
            }
        });
        match watcher {
            Ok(w) => this.watcher = Some(w),
            Err(e) => {
                this.error = Some(e.to_string());
                if log {
                    stat(&format!("watch_start error={e}"));
                }
                return this;
            }
        }
        this._recv = Some(cx.spawn_in(window, async move |ws, cx| {
            while let Ok(mut paths) = rx.recv().await {
                while let Ok(more) = rx.try_recv() {
                    paths.extend(more);
                }
                if ws
                    .update_in(cx, |ws, window, cx| ws.on_fs_paths(paths, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        this
    }

    pub fn is_active(&self) -> bool {
        self.watcher.is_some()
    }
}

impl Workspace {
    /// 窓が前面・裏に回った: まとめる間隔と Git の取り直しの間隔を変える。
    pub(super) fn watch_set_foreground(&mut self, fg: bool) {
        let w = &mut self.watch;
        w.foreground = fg;
        let (q, m) = if fg { FG_TIMING } else { BG_TIMING };
        w.batcher.set_timing(q, m);
    }

    /// 監視の範囲を作り直す（少し待ってまとめる）。
    pub(super) fn schedule_watch_update(&mut self, cx: &mut Context<Self>) {
        if !self.watch.is_active() || self.watch.plan_task.is_some() {
            return;
        }
        self.watch.plan_task = Some(cx.spawn(async move |ws, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = ws.update(cx, |ws, cx| {
                ws.watch.plan_task = None;
                ws.apply_watch_plan(cx);
            });
        }));
    }

    fn apply_watch_plan(&mut self, cx: &mut Context<Self>) {
        let (folders, git_dirs, changed) = self.files.read(cx).watch_inputs();
        let open_files = self.editor.read(cx).open_paths();
        let inputs = WatchInputs {
            folders,
            git_dirs: git_dirs.clone(),
            open_files,
            changed_files: changed,
        };
        let plan = watch::plan(&inputs);
        let (add, remove) = watch::diff_plans(&self.watch.dirs, &plan.dirs);
        let w = &mut self.watch;
        w.git_dirs = git_dirs;
        w.truncated = plan.truncated;
        if add.is_empty() && remove.is_empty() {
            return;
        }
        let Some(watcher) = w.watcher.as_mut() else {
            return;
        };
        let started = Instant::now();
        let mut ops: Vec<PathOp> = remove.into_iter().map(PathOp::unwatch).collect();
        ops.extend(add.into_iter().map(PathOp::watch_non_recursive));
        let mut failed = 0usize;
        // 1 か所の失敗（消えたフォルダ・ネットワークドライブ等）で残りを止めない
        loop {
            match watcher.update_paths(std::mem::take(&mut ops)) {
                Ok(()) => break,
                Err(e) => {
                    failed += 1;
                    if e.remaining.is_empty() {
                        break;
                    }
                    ops = e.remaining;
                }
            }
        }
        // 実際に監視している場所（失敗した分も計画に入れておき、次の差分で再び足そうとしない）
        w.dirs = plan.dirs;
        w.failed = failed;
        if w.log {
            stat(&format!(
                "watch_plan dirs={} truncated={} failed={failed} ms={:.1}",
                w.dirs.len(),
                w.truncated,
                started.elapsed().as_secs_f64() * 1000.0
            ));
        }
    }

    /// 監視の出来事（notify のスレッドから）。まとめて、時刻が来たら反映する。
    pub(super) fn on_fs_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let w = &mut self.watch;
        for p in &paths {
            w.batcher.push(p, &w.git_dirs, now);
        }
        self.ensure_watch_timer(window, cx);
    }

    fn ensure_watch_timer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.watch.timer.is_some() {
            return;
        }
        let Some(wait) = self.watch.batcher.due(Instant::now()) else {
            return;
        };
        self.watch.timer = Some(cx.spawn_in(window, async move |ws, cx| {
            cx.background_executor().timer(wait).await;
            let _ = ws.update_in(cx, |ws, window, cx| {
                ws.watch.timer = None;
                match ws.watch.batcher.take_if_due(Instant::now()) {
                    Some(batch) => ws.handle_fs_batch(batch, window, cx),
                    None => ws.ensure_watch_timer(window, cx),
                }
            });
        }));
    }

    /// まとめた出来事を反映する（差分のタブが書いたファイルの知らせもここを通す）。
    pub(super) fn handle_fs_batch(
        &mut self,
        batch: Batch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.watch.log {
            stat(&format!(
                "watch_batch paths={} git_dirs={}",
                batch.paths.len(),
                batch.git_dirs.len()
            ));
        }
        let roots = self.files.update(cx, |f, cx| {
            f.on_fs_changed(&batch.paths, &batch.git_dirs, cx)
        });
        for root in roots {
            self.request_git_refresh(root, "watch", cx);
        }
        let git_changed = !batch.git_dirs.is_empty();
        self.editor.update(cx, |e, cx| {
            e.on_fs_changed(&batch.paths, window, cx);
            if git_changed {
                e.reload_diffs(cx);
            }
        });
    }

    /// Git の取り直しを、同じリポジトリについて間隔の下限を守って行う。
    pub(super) fn request_git_refresh(
        &mut self,
        root: PathBuf,
        reason: &'static str,
        cx: &mut Context<Self>,
    ) {
        let min = if self.watch.foreground {
            FG_GIT_INTERVAL
        } else {
            BG_GIT_INTERVAL
        };
        let now = Instant::now();
        match self.watch.rate.wait_for(&root, min, now) {
            None => {
                self.watch.rate.mark(&root, now);
                self.files
                    .update(cx, |f, cx| f.refresh_git(&root, reason, cx));
            }
            Some(wait) => {
                if self.watch.delayed.contains_key(&root) {
                    return;
                }
                let key = root.clone();
                let task = cx.spawn(async move |ws, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = ws.update(cx, |ws, cx| {
                        ws.watch.delayed.remove(&root);
                        ws.watch.rate.mark(&root, Instant::now());
                        ws.files
                            .update(cx, |f, cx| f.refresh_git(&root, reason, cx));
                    });
                });
                self.watch.delayed.insert(key, task);
            }
        }
    }

    /// 差分のタブがファイルを書いた: 監視を待たずに Git の一覧へ反映する。
    pub(super) fn on_file_written(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let mut paths = BTreeSet::new();
        paths.insert(path);
        let roots = self
            .files
            .update(cx, |f, cx| f.on_fs_changed(&paths, &BTreeSet::new(), cx));
        for root in roots {
            // 自分の書き込みはすぐ反映する（間隔の下限は守る）
            self.request_git_refresh(root, "write", cx);
        }
    }

    /// 窓が前面に戻った: 選んでいるフォルダのタブの Git を取り直す（監視の外の変更も拾う）。
    pub(super) fn refresh_git_on_activate(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.files.read(cx).active_root() {
            self.request_git_refresh(root, "activate", cx);
        }
    }
}
