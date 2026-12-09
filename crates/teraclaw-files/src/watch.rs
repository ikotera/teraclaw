//! ファイルの監視の範囲と、出来事のまとめ方（S4b。GUI・OS 非依存。監視そのものは画面の側で
//! `notify` を使う）。
//!
//! 方針（dotfiles の principles.md「監視・索引を安易に持たない」、S4-plan §8）:
//! - 再帰しない監視だけを使う。対象は、開いているフォルダのタブのルートと展開しているフォルダ、
//!   開いているファイルのあるフォルダ、Git の一覧に出ている変更のあるフォルダ、`.git` の一番上と
//!   `.git/refs/heads`（HEAD・index・ブランチの変化）だけ
//! - `target`・`node_modules` 等の大きな生成物のフォルダは監視しない（[`SKIP_DIRS`]）
//! - 数に上限を設ける（[`MAX_WATCHES`]）。超えた分は監視せず、手動の更新と窓が前面に戻ったときの
//!   確認に任せる
//! - 出来事はまとめて（静かになってから・最初から一定時間で）1 回の取り直しにする（[`Batcher`]）。
//!   自分の保存の一時ファイル・`.git` の中のロック等は捨てる（[`classify`]）

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 監視する場所の上限。
pub const MAX_WATCHES: usize = 400;

/// 監視しないフォルダの名前（生成物・依存の置き場。中で大量に書き換わる）。
pub const SKIP_DIRS: &[&str] = &[
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    ".tox",
    "dist",
    "build",
    ".next",
    ".cache",
    ".gradle",
    "DerivedData",
];

/// 監視の範囲を決める材料。
#[derive(Clone, Debug, Default)]
pub struct WatchInputs {
    /// 開いているフォルダのタブ: (ルート, 展開しているフォルダ)。
    pub folders: Vec<(PathBuf, Vec<PathBuf>)>,
    /// Git のリポジトリの `.git` の実体（`git rev-parse --absolute-git-dir`）。
    pub git_dirs: Vec<PathBuf>,
    /// 開いているファイル（エディタ・差分のタブ）。
    pub open_files: Vec<PathBuf>,
    /// Git の一覧に出ている変更のあるファイル（絶対パス）。
    pub changed_files: Vec<PathBuf>,
}

/// 監視の計画。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatchPlan {
    /// 再帰しない監視をするフォルダ（重複なし、並びは決まった順）。
    pub dirs: Vec<PathBuf>,
    /// 上限で外したものがある。
    pub truncated: bool,
}

/// 監視しないパスか: `path` を含むフォルダのタブのルート（最も深いもの）より下に、
/// [`SKIP_DIRS`] の名前を含む。ルートより上の名前は見ない（`~/build/app` 等を開けるように）。
/// どのルートの下でもなければ監視してよい。
pub fn is_skipped(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(root) = roots
        .iter()
        .filter(|r| path.starts_with(r))
        .max_by_key(|r| r.components().count())
    else {
        return false;
    };
    path.strip_prefix(root).is_ok_and(|rest| {
        rest.components().any(|c| {
            c.as_os_str()
                .to_str()
                .is_some_and(|s| SKIP_DIRS.contains(&s))
        })
    })
}

/// 監視するフォルダを決める。優先の高い順（`.git` → ルート → 開いているファイル → 展開 →
/// 変更のあるファイル）に詰め、上限で切る。
pub fn plan(inputs: &WatchInputs) -> WatchPlan {
    let roots: Vec<PathBuf> = inputs.folders.iter().map(|(r, _)| r.clone()).collect();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut truncated = false;
    let mut add = |p: PathBuf, skip_check: bool| {
        if seen.contains(&p) || (skip_check && is_skipped(&p, &roots)) {
            return;
        }
        if dirs.len() >= MAX_WATCHES {
            truncated = true;
            return;
        }
        seen.insert(p.clone());
        dirs.push(p);
    };
    for g in &inputs.git_dirs {
        add(g.clone(), false);
        add(g.join("refs").join("heads"), false);
    }
    for (root, _) in &inputs.folders {
        add(root.clone(), true);
    }
    for f in &inputs.open_files {
        if let Some(parent) = f.parent() {
            add(parent.to_path_buf(), true);
        }
    }
    for (_, expanded) in &inputs.folders {
        for d in expanded {
            add(d.clone(), true);
        }
    }
    for f in &inputs.changed_files {
        if let Some(parent) = f.parent() {
            add(parent.to_path_buf(), true);
        }
    }
    WatchPlan { dirs, truncated }
}

/// 前の計画から次の計画へ移るときに、足すものと外すもの。
pub fn diff_plans(old: &[PathBuf], new: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let o: BTreeSet<&PathBuf> = old.iter().collect();
    let n: BTreeSet<&PathBuf> = new.iter().collect();
    let add = new.iter().filter(|p| !o.contains(p)).cloned().collect();
    let remove = old.iter().filter(|p| !n.contains(p)).cloned().collect();
    (add, remove)
}

/// 出来事の 1 件の扱い。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 捨てる（自分の一時ファイル、`.git` の中のロック・オブジェクト等）。
    Ignore,
    /// `.git` の状態（HEAD・index・ブランチ）が変わった。値は `.git` の実体。
    GitMeta(PathBuf),
    /// 作業ツリーのファイル・フォルダが変わった。
    Worktree,
}

/// 出来事のパスを分類する。`git_dirs` は監視している `.git` の実体。
pub fn classify(path: &Path, git_dirs: &[PathBuf]) -> Kind {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    // 自分の保存の一時ファイル（teraclaw-editor の save.rs: `.名前.teraclaw-<pid>-<n>.tmp`）
    if name.starts_with('.') && name.contains(".teraclaw-") && name.ends_with(".tmp") {
        return Kind::Ignore;
    }
    for g in git_dirs {
        if let Ok(rest) = path.strip_prefix(g) {
            let first = rest
                .components()
                .next()
                .and_then(|c| c.as_os_str().to_str())
                .unwrap_or("");
            return match first {
                // ロックファイル（index.lock・HEAD.lock 等）は書き終わる前の途中の状態
                _ if name.ends_with(".lock") => Kind::Ignore,
                "HEAD" | "index" | "MERGE_HEAD" | "ORIG_HEAD" | "FETCH_HEAD" | "packed-refs"
                | "refs" => Kind::GitMeta(g.clone()),
                "" => Kind::GitMeta(g.clone()),
                _ => Kind::Ignore,
            };
        }
    }
    // `.git` の中だが監視していないリポジトリのもの（入れ子等）
    if path
        .components()
        .any(|c| c.as_os_str() == std::ffi::OsStr::new(".git"))
    {
        return Kind::Ignore;
    }
    Kind::Worktree
}

/// まとめた結果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    /// 変わった作業ツリーのパス。
    pub paths: BTreeSet<PathBuf>,
    /// 状態が変わった `.git`。
    pub git_dirs: BTreeSet<PathBuf>,
}

impl Batch {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.git_dirs.is_empty()
    }
}

/// 出来事をまとめる（デバウンス）。静かになって `quiet` 経つか、最初の出来事から `max_wait`
/// 経ったら 1 回分を渡す。時刻は呼び出し側が渡す（単体テストのため）。
#[derive(Debug)]
pub struct Batcher {
    pending: Batch,
    first: Option<Instant>,
    last: Option<Instant>,
    pub quiet: Duration,
    pub max_wait: Duration,
}

impl Batcher {
    pub fn new(quiet: Duration, max_wait: Duration) -> Self {
        Self {
            pending: Batch::default(),
            first: None,
            last: None,
            quiet,
            max_wait,
        }
    }

    /// 窓が前面か裏かで間隔を変える。
    pub fn set_timing(&mut self, quiet: Duration, max_wait: Duration) {
        self.quiet = quiet;
        self.max_wait = max_wait;
    }

    /// 出来事を足す。捨てるものは足さない。足したら `true`。
    pub fn push(&mut self, path: &Path, git_dirs: &[PathBuf], now: Instant) -> bool {
        match classify(path, git_dirs) {
            Kind::Ignore => return false,
            Kind::GitMeta(g) => {
                self.pending.git_dirs.insert(g);
            }
            Kind::Worktree => {
                self.pending.paths.insert(path.to_path_buf());
            }
        }
        self.first.get_or_insert(now);
        self.last = Some(now);
        true
    }

    /// 渡す時刻か（次に調べるまでの待ち時間も返す）。
    pub fn due(&self, now: Instant) -> Option<Duration> {
        let (first, last) = (self.first?, self.last?);
        let by_quiet = last + self.quiet;
        let by_max = first + self.max_wait;
        let at = by_quiet.min(by_max);
        Some(at.saturating_duration_since(now))
    }

    /// 時刻が来ていれば、まとめた分を取り出す。
    pub fn take_if_due(&mut self, now: Instant) -> Option<Batch> {
        if self.due(now)? > Duration::ZERO {
            return None;
        }
        self.first = None;
        self.last = None;
        let b = std::mem::take(&mut self.pending);
        (!b.is_empty()).then_some(b)
    }

    pub fn is_idle(&self) -> bool {
        self.first.is_none()
    }
}

/// 同じ相手（リポジトリ等）の取り直しの間隔の下限。下限より早い依頼は、下限の時刻まで遅らせる。
#[derive(Debug, Default)]
pub struct RateLimit {
    last: BTreeMap<PathBuf, Instant>,
}

impl RateLimit {
    /// 今すぐ走らせてよいなら `None`、待つなら待ち時間。
    pub fn wait_for(&self, key: &Path, min_interval: Duration, now: Instant) -> Option<Duration> {
        let last = self.last.get(key)?;
        let next = *last + min_interval;
        (next > now).then(|| next - now)
    }

    pub fn mark(&mut self, key: &Path, now: Instant) {
        self.last.insert(key.to_path_buf(), now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn plan_is_limited_and_skips_generated_dirs() {
        let inputs = WatchInputs {
            folders: vec![(
                p("/r"),
                vec![
                    p("/r/src"),
                    p("/r/target"),
                    p("/r/target/debug"),
                    p("/r/src"),
                ],
            )],
            git_dirs: vec![p("/r/.git")],
            open_files: vec![p("/r/src/main.rs"), p("/r/node_modules/x/index.js")],
            changed_files: vec![p("/r/docs/a.md")],
        };
        let plan = plan(&inputs);
        assert_eq!(
            plan.dirs,
            vec![
                p("/r/.git"),
                p("/r/.git/refs/heads"),
                p("/r"),
                p("/r/src"),
                p("/r/docs")
            ]
        );
        assert!(!plan.truncated);
        // ルートより上の名前（build 等）は見ない
        let inputs = WatchInputs {
            folders: vec![(p("/home/build/app"), vec![p("/home/build/app/src")])],
            ..WatchInputs::default()
        };
        assert_eq!(
            super::plan(&inputs).dirs,
            vec![p("/home/build/app"), p("/home/build/app/src")]
        );
    }

    #[test]
    fn plan_truncates_at_the_limit() {
        let expanded: Vec<PathBuf> = (0..MAX_WATCHES + 10)
            .map(|i| p(&format!("/r/d{i}")))
            .collect();
        let inputs = WatchInputs {
            folders: vec![(p("/r"), expanded)],
            ..WatchInputs::default()
        };
        let plan = plan(&inputs);
        assert_eq!(plan.dirs.len(), MAX_WATCHES);
        assert!(plan.truncated);
        assert_eq!(plan.dirs[0], p("/r"));
    }

    #[test]
    fn diff_of_plans() {
        let (add, remove) = diff_plans(&[p("/a"), p("/b")], &[p("/b"), p("/c")]);
        assert_eq!(add, vec![p("/c")]);
        assert_eq!(remove, vec![p("/a")]);
    }

    #[test]
    fn classify_ignores_own_temp_files_and_git_internals() {
        let g = vec![p("/r/.git")];
        assert_eq!(
            classify(Path::new("/r/src/.main.rs.teraclaw-123-4.tmp"), &g),
            Kind::Ignore
        );
        assert_eq!(classify(Path::new("/r/.git/index.lock"), &g), Kind::Ignore);
        assert_eq!(
            classify(Path::new("/r/.git/objects/ab/cdef"), &g),
            Kind::Ignore
        );
        assert_eq!(
            classify(Path::new("/r/.git/index"), &g),
            Kind::GitMeta(p("/r/.git"))
        );
        assert_eq!(
            classify(Path::new("/r/.git/refs/heads/main"), &g),
            Kind::GitMeta(p("/r/.git"))
        );
        assert_eq!(classify(Path::new("/r/sub/.git/index"), &g), Kind::Ignore);
        assert_eq!(
            classify(Path::new("/r/日本語/メモ 1.md"), &g),
            Kind::Worktree
        );
    }

    #[test]
    fn batcher_waits_for_quiet_and_caps_the_wait() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let g: Vec<PathBuf> = vec![p("/r/.git")];
        let mut b = Batcher::new(ms(300), ms(1000));
        assert!(b.is_idle());
        assert_eq!(b.take_if_due(t0), None);
        // 同じパスの連続はまとまる
        assert!(b.push(Path::new("/r/a.rs"), &g, t0));
        assert!(b.push(Path::new("/r/a.rs"), &g, t0 + ms(100)));
        assert!(!b.push(Path::new("/r/.a.rs.teraclaw-1-1.tmp"), &g, t0 + ms(100)));
        assert_eq!(b.due(t0 + ms(100)), Some(ms(300)));
        assert_eq!(b.take_if_due(t0 + ms(350)), None);
        let batch = b.take_if_due(t0 + ms(400)).unwrap_or_default();
        assert_eq!(batch.paths.len(), 1);
        assert!(b.is_idle());
        // 出来事が続いても、最初から max_wait で渡す
        for i in 0..20 {
            b.push(Path::new("/r/b.rs"), &g, t0 + ms(1000 + i * 100));
        }
        assert!(b.take_if_due(t0 + ms(1950)).is_none());
        let batch = b.take_if_due(t0 + ms(2000)).unwrap_or_default();
        assert_eq!(batch.paths.len(), 1);
        // .git の出来事はリポジトリごとにまとまる
        b.push(Path::new("/r/.git/index"), &g, t0 + ms(3000));
        b.push(Path::new("/r/.git/HEAD"), &g, t0 + ms(3000));
        let batch = b.take_if_due(t0 + ms(3300)).unwrap_or_default();
        assert_eq!(batch.git_dirs.len(), 1);
        assert!(batch.paths.is_empty());
    }

    #[test]
    fn rate_limit_delays_frequent_refreshes() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut r = RateLimit::default();
        let k = Path::new("/r");
        assert_eq!(r.wait_for(k, ms(1000), t0), None);
        r.mark(k, t0);
        assert_eq!(r.wait_for(k, ms(1000), t0 + ms(400)), Some(ms(600)));
        assert_eq!(r.wait_for(k, ms(1000), t0 + ms(1000)), None);
        assert_eq!(r.wait_for(Path::new("/other"), ms(1000), t0), None);
    }
}
