//! プロジェクト（名前＋フォルダ）と、会話 → プロジェクトの対応。gateway に無いので teraclaw が持つ。
//!
//! 保存先は `<設定フォルダ>/projects.json`。設定フォルダは環境変数 `TERACLAW_CONFIG_DIR`、
//! 無ければ `~/.config/teraclaw`。保存は同じフォルダの一時ファイルに書いてから rename する
//! （途中で落ちても元のファイルは壊れない）。壊れたファイルは読み込みで
//! [`StoreError::Corrupt`] を返し、上書きしない（利用者が直すか退避するまで書き込みを拒む）。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 設定フォルダを変える環境変数。
pub const CONFIG_DIR_ENV: &str = "TERACLAW_CONFIG_DIR";
/// プロジェクトの対応のファイル名。
pub const PROJECTS_FILE: &str = "projects.json";
/// ファイルの形式の版。
pub const FORMAT_VERSION: u32 = 1;
/// 対応の無い会話の表示名。
pub const UNASSIGNED_LABEL: &str = "Unassigned";

/// プロジェクト。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    /// 作業フォルダ（絶対パス）。
    pub folder: PathBuf,
}

/// 会話 → プロジェクトの対応の1件。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    /// バックエンドの種類（例 `zeroclaw`）。gateway が違えば同じ ID でも別の会話。
    pub backend: String,
    pub session_id: String,
    pub project: String,
}

/// `projects.json` の中身。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub version: u32,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub assignments: Vec<Assignment>,
}

impl Default for ProjectFile {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            projects: Vec::new(),
            assignments: Vec::new(),
        }
    }
}

/// 保存・読み込み・検証のエラー。
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Cannot determine the config folder (neither {CONFIG_DIR_ENV} nor HOME is set)")]
    NoConfigDir,
    #[error("Cannot read or write {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} is corrupted ({reason}). Fix it or move it aside, then run again")]
    Corrupt { path: PathBuf, reason: String },
    #[error(
        "Format version {found} of {path} is not supported by this version of teraclaw (up to {FORMAT_VERSION})"
    )]
    UnsupportedVersion { path: PathBuf, found: u32 },
    #[error("The project name is empty")]
    EmptyName,
    #[error("Project “{0}” already exists")]
    DuplicateName(String),
    #[error("Project “{0}” does not exist")]
    UnknownProject(String),
    #[error("The folder must be an absolute path: {0}")]
    RelativeFolder(PathBuf),
}

/// 設定フォルダ（`TERACLAW_CONFIG_DIR`、無ければ `~/.config/teraclaw`）。
pub fn config_dir() -> Result<PathBuf, StoreError> {
    config_dir_from(
        std::env::var_os(CONFIG_DIR_ENV).map(PathBuf::from),
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from),
    )
}

/// [`config_dir`] の中身（環境変数を引数で受ける。単体テスト用）。
pub fn config_dir_from(
    override_dir: Option<PathBuf>,
    home: Option<PathBuf>,
) -> Result<PathBuf, StoreError> {
    if let Some(dir) = override_dir.filter(|d| !d.as_os_str().is_empty()) {
        return Ok(dir);
    }
    home.filter(|h| !h.as_os_str().is_empty())
        .map(|h| h.join(".config").join("teraclaw"))
        .ok_or(StoreError::NoConfigDir)
}

/// プロジェクトと対応の保管庫。
#[derive(Clone, Debug)]
pub struct ProjectStore {
    path: PathBuf,
    data: ProjectFile,
}

impl ProjectStore {
    /// 空の保管庫（保存先だけ決める）。
    pub fn empty(dir: &Path) -> Self {
        Self {
            path: dir.join(PROJECTS_FILE),
            data: ProjectFile::default(),
        }
    }

    /// `dir/projects.json` を読む。ファイルが無ければ空。壊れていれば [`StoreError::Corrupt`]。
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        let path = dir.join(PROJECTS_FILE);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::empty(dir)),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                return Err(StoreError::Corrupt {
                    path,
                    reason: "not UTF-8".into(),
                });
            }
            Err(source) => return Err(StoreError::Io { path, source }),
        };
        let data = Self::parse(&path, &text)?;
        Ok(Self { path, data })
    }

    fn parse(path: &Path, text: &str) -> Result<ProjectFile, StoreError> {
        // 版を先に見る（新しい形式を古い teraclaw が壊さないように）
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| StoreError::Corrupt {
                path: path.to_path_buf(),
                reason: e.to_string(),
            })?;
        let version = value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| StoreError::Corrupt {
                path: path.to_path_buf(),
                reason: "missing version".into(),
            })?;
        let version = u32::try_from(version).unwrap_or(u32::MAX);
        if version > FORMAT_VERSION {
            return Err(StoreError::UnsupportedVersion {
                path: path.to_path_buf(),
                found: version,
            });
        }
        let data: ProjectFile = serde_json::from_value(value).map_err(|e| StoreError::Corrupt {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
        Ok(data)
    }

    /// 保存先のパス。
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn projects(&self) -> &[Project] {
        &self.data.projects
    }

    pub fn assignments(&self) -> &[Assignment] {
        &self.data.assignments
    }

    pub fn project(&self, name: &str) -> Option<&Project> {
        self.data.projects.iter().find(|p| p.name == name)
    }

    /// プロジェクトを足す。名前は前後の空白を除いて比べる。フォルダは絶対パス。
    pub fn add_project(&mut self, name: &str, folder: &Path) -> Result<(), StoreError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::EmptyName);
        }
        if self.project(name).is_some() {
            return Err(StoreError::DuplicateName(name.to_owned()));
        }
        if !folder.is_absolute() {
            return Err(StoreError::RelativeFolder(folder.to_path_buf()));
        }
        self.data.projects.push(Project {
            name: name.to_owned(),
            folder: folder.to_path_buf(),
        });
        Ok(())
    }

    /// 会話をプロジェクトに割り当てる（既にあれば付け替える）。前のプロジェクトを返す。
    pub fn assign(
        &mut self,
        backend: &str,
        session_id: &str,
        project: &str,
    ) -> Result<Option<String>, StoreError> {
        let project = project.trim();
        if self.project(project).is_none() {
            return Err(StoreError::UnknownProject(project.to_owned()));
        }
        if let Some(a) = self
            .data
            .assignments
            .iter_mut()
            .find(|a| a.backend == backend && a.session_id == session_id)
        {
            let prev = std::mem::replace(&mut a.project, project.to_owned());
            return Ok(Some(prev));
        }
        self.data.assignments.push(Assignment {
            backend: backend.to_owned(),
            session_id: session_id.to_owned(),
            project: project.to_owned(),
        });
        Ok(None)
    }

    /// 割り当てを外す（外したら `true`）。
    pub fn unassign(&mut self, backend: &str, session_id: &str) -> bool {
        let before = self.data.assignments.len();
        self.data
            .assignments
            .retain(|a| !(a.backend == backend && a.session_id == session_id));
        before != self.data.assignments.len()
    }

    /// 会話のプロジェクト（未分類なら `None`）。存在しないプロジェクトへの対応も `None`。
    pub fn project_of(&self, backend: &str, session_id: &str) -> Option<&str> {
        self.data
            .assignments
            .iter()
            .find(|a| a.backend == backend && a.session_id == session_id)
            .map(|a| a.project.as_str())
            .filter(|name| self.project(name).is_some())
    }

    /// 会話 → プロジェクトの表（`(backend, session_id)` → プロジェクト名）。存在しないプロジェクトへの
    /// 対応は含めない。多数の会話をまとめて引くとき（一覧の組み立て）に使う（[`Self::project_of`] は
    /// 1 件ずつ線形に探すので、数千件では遅い）。
    pub fn assignment_index(&self) -> HashMap<(&str, &str), &str> {
        let names: HashSet<&str> = self.data.projects.iter().map(|p| p.name.as_str()).collect();
        let mut map = HashMap::with_capacity(self.data.assignments.len());
        for a in &self.data.assignments {
            if names.contains(a.project.as_str()) {
                map.entry((a.backend.as_str(), a.session_id.as_str()))
                    .or_insert(a.project.as_str());
            }
        }
        map
    }

    /// フォルダ（またはその中）に当たるプロジェクト。一番深く一致したものを返す。
    pub fn project_for_folder(&self, folder: &Path) -> Option<&Project> {
        self.data
            .projects
            .iter()
            .filter(|p| folder.starts_with(&p.folder))
            .max_by_key(|p| p.folder.components().count())
    }

    /// 一時ファイルに書いてから rename で置き換える。フォルダが無ければ作る。
    pub fn save(&self) -> Result<(), StoreError> {
        let json = serde_json::to_string_pretty(&self.data).map_err(|e| StoreError::Io {
            path: self.path.clone(),
            source: io::Error::other(e),
        })?;
        crate::fsutil::write_atomic(&self.path, &json)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{PROJECTS_FILE, ProjectStore, StoreError, config_dir_from};

    /// テスト用の一時フォルダ（消すのは Drop で）。利用者の ~/.config/teraclaw は使わない。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let p = std::env::temp_dir().join(format!(
                "teraclaw-core-test-{tag}-{}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_file_is_empty() {
        let d = TempDir::new("missing");
        let s = ProjectStore::open(&d.0).unwrap();
        assert!(s.projects().is_empty());
        assert_eq!(s.path(), d.0.join(PROJECTS_FILE));
    }

    #[test]
    fn save_and_reload() {
        let d = TempDir::new("roundtrip");
        let dir = d.0.join("nested"); // 無いフォルダも作る
        let mut s = ProjectStore::open(&dir).unwrap();
        s.add_project("teraclaw", Path::new("/Users/x/Github/teraclaw"))
            .unwrap();
        s.add_project("zeroclaw", Path::new("/Users/x/Github/zeroclaw"))
            .unwrap();
        assert_eq!(s.assign("zeroclaw", "abc", "teraclaw").unwrap(), None);
        assert_eq!(
            s.assign("zeroclaw", "abc", "zeroclaw").unwrap().as_deref(),
            Some("teraclaw")
        );
        s.save().unwrap();
        // 一時ファイルが残っていない
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![PROJECTS_FILE.to_owned()]);

        let back = ProjectStore::open(&dir).unwrap();
        assert_eq!(back.projects().len(), 2);
        assert_eq!(back.project_of("zeroclaw", "abc"), Some("zeroclaw"));
        assert_eq!(back.project_of("hermes", "abc"), None);
        assert_eq!(back.project_of("zeroclaw", "other"), None);
    }

    #[test]
    fn validation() {
        let d = TempDir::new("validate");
        let mut s = ProjectStore::empty(&d.0);
        assert!(matches!(
            s.add_project("  ", Path::new("/a")),
            Err(StoreError::EmptyName)
        ));
        assert!(matches!(
            s.add_project("a", Path::new("relative/dir")),
            Err(StoreError::RelativeFolder(_))
        ));
        s.add_project("a", Path::new("/a")).unwrap();
        assert!(matches!(
            s.add_project(" a ", Path::new("/b")),
            Err(StoreError::DuplicateName(_))
        ));
        assert!(matches!(
            s.assign("zeroclaw", "x", "nope"),
            Err(StoreError::UnknownProject(_))
        ));
        assert!(!s.unassign("zeroclaw", "x"));
        s.assign("zeroclaw", "x", "a").unwrap();
        assert!(s.unassign("zeroclaw", "x"));
    }

    #[test]
    fn corrupt_file_is_reported_and_not_overwritten() {
        let d = TempDir::new("corrupt");
        let path = d.0.join(PROJECTS_FILE);
        for broken in [
            "{ this is not json",
            "[]",
            "{\"projects\": []}",
            "{\"version\": 1, \"projects\": [{\"name\": 3}]}",
        ] {
            fs::write(&path, broken).unwrap();
            let err = ProjectStore::open(&d.0).unwrap_err();
            assert!(matches!(err, StoreError::Corrupt { .. }), "{broken}: {err}");
            // 読み込みの失敗で中身が変わっていない
            assert_eq!(fs::read_to_string(&path).unwrap(), broken);
        }
        fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        assert!(matches!(
            ProjectStore::open(&d.0),
            Err(StoreError::Corrupt { .. })
        ));
    }

    #[test]
    fn newer_format_is_refused() {
        let d = TempDir::new("newer");
        fs::write(
            d.0.join(PROJECTS_FILE),
            "{\"version\": 2, \"projects\": []}",
        )
        .unwrap();
        assert!(matches!(
            ProjectStore::open(&d.0),
            Err(StoreError::UnsupportedVersion { found: 2, .. })
        ));
    }

    #[test]
    fn dangling_assignment_is_unassigned() {
        let d = TempDir::new("dangling");
        fs::write(
            d.0.join(PROJECTS_FILE),
            r#"{"version":1,"projects":[],"assignments":[{"backend":"zeroclaw","session_id":"s","project":"gone"}]}"#,
        )
        .unwrap();
        let s = ProjectStore::open(&d.0).unwrap();
        assert_eq!(s.project_of("zeroclaw", "s"), None);
        assert!(s.assignment_index().is_empty());
    }

    #[test]
    fn index_matches_project_of() {
        let mut s = ProjectStore::empty(Path::new("/nonexistent-teraclaw-test"));
        s.add_project("アルファ", Path::new("/p/a")).unwrap();
        s.add_project("beta", Path::new("/p/b")).unwrap();
        for i in 0..50 {
            let p = if i % 2 == 0 { "アルファ" } else { "beta" };
            s.assign("zeroclaw", &format!("s{i}"), p).unwrap();
        }
        s.assign("hermes", "s0", "beta").unwrap();
        let idx = s.assignment_index();
        assert_eq!(idx.len(), 51);
        for i in 0..50 {
            let id = format!("s{i}");
            assert_eq!(
                idx.get(&("zeroclaw", id.as_str())).copied(),
                s.project_of("zeroclaw", &id)
            );
        }
        assert_eq!(idx.get(&("hermes", "s0")).copied(), Some("beta"));
    }

    #[test]
    fn folder_lookup_prefers_deepest() {
        let d = TempDir::new("folder");
        let mut s = ProjectStore::empty(&d.0);
        s.add_project("github", Path::new("/u/Github")).unwrap();
        s.add_project("teraclaw", Path::new("/u/Github/teraclaw"))
            .unwrap();
        let p = s.project_for_folder(Path::new("/u/Github/teraclaw/crates"));
        assert_eq!(p.map(|p| p.name.as_str()), Some("teraclaw"));
        assert!(s.project_for_folder(Path::new("/elsewhere")).is_none());
    }

    #[test]
    fn config_dir_resolution() {
        assert_eq!(
            config_dir_from(Some("/tmp/x".into()), Some("/home/u".into())).unwrap(),
            PathBuf::from("/tmp/x")
        );
        assert_eq!(
            config_dir_from(Some("".into()), Some("/home/u".into())).unwrap(),
            PathBuf::from("/home/u/.config/teraclaw")
        );
        assert!(matches!(
            config_dir_from(None, None),
            Err(StoreError::NoConfigDir)
        ));
    }
}
