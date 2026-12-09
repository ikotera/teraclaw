//! teraclaw-cli: 全プロジェクトの会話と状態の一覧、プロジェクトの管理、gateway の状態。
//!
//! ペアリング以外では gateway の設定は変更しない。

mod args;
mod render;

use std::collections::HashMap;
use std::io::{self, IsTerminal as _, Write};
use std::path::Path;
use std::process::ExitCode;

use args::{Command, USAGE, UsageError};
use teraclaw_core::SecretString;
use teraclaw_core::aggregate::{
    ProjectFilter, RowFilter, collect_rows, filter_rows, sort_rows, summarize,
};
use teraclaw_core::project::{UNASSIGNED_LABEL, config_dir};
use teraclaw_core::{Backend, Feature, ProjectStore, SortOrder, StoreError, VERSION};
use teraclaw_zeroclaw::wire::BACKEND_KIND;
use teraclaw_zeroclaw::{ZeroClawBackend, config::GatewayAuth, pairing};

/// 実行時のエラー（表示して終了コード 1）。
struct Failure(String);

impl<E: std::fmt::Display> From<E> for Failure {
    fn from(e: E) -> Self {
        Failure(e.to_string())
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match args::parse(&argv) {
        Ok(c) => c,
        Err(UsageError(msg)) => {
            eprintln!("teraclaw-cli: {msg}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut out = String::new();
    let result = run(cmd, &mut out);
    // 出力先が閉じられても（| head など）落ちない
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(out.as_bytes());
    let _ = stdout.flush();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure(msg)) => {
            eprintln!("teraclaw-cli: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn line(out: &mut String, s: impl AsRef<str>) {
    out.push_str(s.as_ref());
    out.push('\n');
}

fn run(cmd: Command, out: &mut String) -> Result<(), Failure> {
    match cmd {
        Command::Help => line(out, USAGE),
        Command::Version => line(out, format!("teraclaw-cli {VERSION}")),
        Command::Sessions {
            project,
            sort,
            states,
            all,
            json,
        } => sessions(out, project, sort, states, all, json)?,
        Command::ProjectsList { json } => projects_list(out, json)?,
        Command::ProjectsAdd { name, folder } => projects_add(out, &name, &folder)?,
        Command::ProjectsAssign {
            session_id,
            project,
        } => {
            let mut store = open_store_for_write()?;
            let prev = store.assign(BACKEND_KIND, &session_id, &project)?;
            store.save()?;
            match prev {
                Some(p) if p != project => line(
                    out,
                    format!("Moved session {session_id} from “{p}” to “{project}”"),
                ),
                _ => line(out, format!("Assigned session {session_id} to “{project}”")),
            }
        }
        Command::ProjectsUnassign { session_id } => {
            let mut store = open_store_for_write()?;
            if store.unassign(BACKEND_KIND, &session_id) {
                store.save()?;
                line(
                    out,
                    format!("Returned session {session_id} to {UNASSIGNED_LABEL}"),
                );
            } else {
                line(out, format!("Session {session_id} is not assigned"));
            }
        }
        Command::Status { json } => status(out, json)?,
        Command::Pair(code) => {
            let auth = GatewayAuth::from_env()?;
            let code = match code {
                Some(code) => code,
                None => {
                    let stdin = io::stdin();
                    let read_error = |_| Failure("Could not read the pairing code.".into());
                    let code = if stdin.is_terminal() {
                        rpassword::prompt_password("Paste the pairing code and press Return: ")
                            .map_err(read_error)?
                    } else {
                        let mut code = String::new();
                        stdin.read_line(&mut code).map_err(read_error)?;
                        code
                    };
                    SecretString::new(code)
                }
            };
            pairing::pair_and_save(&auth, &code)?;
            line(
                out,
                "Paired with the gateway. Token saved in the OS credential store.",
            );
            if auth.has_override() {
                line(out, "TERACLAW_ZEROCLAW_TOKEN still takes precedence.");
            }
        }
        Command::Logout => {
            let auth = GatewayAuth::from_env()?;
            pairing::forget(&auth)?;
            line(
                out,
                "Forgot the saved gateway token. The gateway registration was not revoked.",
            );
            if auth.has_override() {
                line(out, "TERACLAW_ZEROCLAW_TOKEN still takes precedence.");
            }
        }
    }
    Ok(())
}

/// 書き込み用に開く（壊れたファイルは上書きしないため、エラーで止める）。
fn open_store_for_write() -> Result<ProjectStore, Failure> {
    Ok(ProjectStore::open(&config_dir()?)?)
}

/// 読み取り用に開く。壊れていれば警告を出して、空（全部が未分類）で続ける（保存はしない）。
fn open_store_for_read() -> ProjectStore {
    let dir = match config_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Warning: {e}. Continuing without project assignments");
            return ProjectStore::empty(Path::new("."));
        }
    };
    match ProjectStore::open(&dir) {
        Ok(s) => s,
        Err(e @ (StoreError::Corrupt { .. } | StoreError::UnsupportedVersion { .. })) => {
            eprintln!("Warning: {e}. Showing every session as {UNASSIGNED_LABEL} for now");
            ProjectStore::empty(&dir)
        }
        Err(e) => {
            eprintln!("Warning: {e}. Continuing without project assignments");
            ProjectStore::empty(&dir)
        }
    }
}

fn backend() -> Result<ZeroClawBackend, Failure> {
    let cfg = GatewayAuth::from_env()?.resolve_config()?.ok_or_else(|| {
        Failure("Token Not Set. Run teraclaw-cli pair or set TERACLAW_ZEROCLAW_TOKEN.".into())
    })?;
    Ok(ZeroClawBackend::new(cfg))
}

fn to_json<T: serde::Serialize>(v: &T) -> Result<String, Failure> {
    Ok(serde_json::to_string_pretty(v)?)
}

fn sessions(
    out: &mut String,
    project: Option<String>,
    sort: SortOrder,
    states: Vec<teraclaw_core::SessionState>,
    all: bool,
    json: bool,
) -> Result<(), Failure> {
    let store = open_store_for_read();
    let project = match project {
        None => None,
        Some(p) if store.project(&p).is_some() => Some(ProjectFilter::Named(p)),
        Some(p) if p == UNASSIGNED_LABEL => Some(ProjectFilter::Unassigned),
        Some(p) => {
            return Err(Failure(format!(
                "Project “{p}” does not exist (check with teraclaw-cli projects list)"
            )));
        }
    };
    let b = backend()?;
    let all_rows = collect_rows(&b, &store, &HashMap::new())?;
    let overview = summarize(&all_rows, all);
    let filter = RowFilter {
        project,
        states,
        include_empty: all,
        text: None,
    };
    let mut rows = filter_rows(all_rows, &filter);
    sort_rows(&mut rows, sort);
    if json {
        line(
            out,
            to_json(&serde_json::json!({
                "overview": overview,
                "sessions": rows,
            }))?,
        );
        return Ok(());
    }
    if rows.is_empty() {
        line(out, "No sessions");
    } else {
        line(out, render::sessions_table(&rows));
    }
    line(out, "");
    line(out, render::counts_line(&overview));
    if !b.capabilities().has(Feature::ApprovalState) {
        line(
            out,
            "Note: Needs Approval and Error cannot be counted in this list because the gateway offers no way to query them from outside (they are only known while the app has a live connection)",
        );
    }
    Ok(())
}

fn projects_list(out: &mut String, json: bool) -> Result<(), Failure> {
    let store = open_store_for_write()?;
    let counts: Vec<usize> = store
        .projects()
        .iter()
        .map(|p| {
            store
                .assignments()
                .iter()
                .filter(|a| a.project == p.name)
                .count()
        })
        .collect();
    if json {
        line(
            out,
            to_json(&serde_json::json!({
                "path": store.path(),
                "projects": store.projects(),
                "assignments": store.assignments(),
            }))?,
        );
    } else if store.projects().is_empty() {
        line(
            out,
            format!(
                "No projects ({}). Add one with teraclaw-cli projects add <name> <folder>",
                store.path().display()
            ),
        );
    } else {
        line(out, render::projects_table(store.projects(), &counts));
    }
    Ok(())
}

fn projects_add(out: &mut String, name: &str, folder: &Path) -> Result<(), Failure> {
    let folder = folder
        .canonicalize()
        .map_err(|e| Failure(format!("Cannot use folder {}: {e}", folder.display())))?;
    if !folder.is_dir() {
        return Err(Failure(format!("Not a folder: {}", folder.display())));
    }
    let mut store = open_store_for_write()?;
    store.add_project(name, &folder)?;
    store.save()?;
    line(
        out,
        format!("Added project “{}” ({})", name.trim(), folder.display()),
    );
    Ok(())
}

fn status(out: &mut String, json: bool) -> Result<(), Failure> {
    let b = backend()?;
    let info = b.info()?;
    let caps = b.capabilities();
    let store = open_store_for_read();
    let rows = collect_rows(&b, &store, &HashMap::new())?;
    let overview = summarize(&rows, false);
    if json {
        let features: Vec<serde_json::Value> = caps
            .iter_all()
            .map(|(f, s)| serde_json::json!({ "feature": f, "support": s }))
            .collect();
        line(
            out,
            to_json(&serde_json::json!({
                "teraclaw_version": VERSION,
                "gateway": info,
                "capabilities": features,
                "overview": overview,
                "projects_file": store.path(),
            }))?,
        );
        return Ok(());
    }
    line(out, format!("teraclaw-cli {VERSION}"));
    line(
        out,
        format!(
            "gateway: {} {} ({}){}",
            info.kind,
            info.version.as_deref().unwrap_or("unknown version"),
            info.endpoint,
            info.health
                .as_deref()
                .map(|h| format!(" status {h}"))
                .unwrap_or_default()
        ),
    );
    if !info.version_tested {
        line(
            out,
            "Warning: this gateway version is not in the supported-version table (versions verified against recordings). Lists and states may be wrong",
        );
    }
    if let Some(up) = info.uptime_seconds {
        line(out, format!("Uptime: {up} s"));
    }
    line(out, format!("Agents: {}", info.agents.join(", ")));
    line(out, "");
    line(out, render::counts_line(&overview));
    if !overview.by_project.is_empty() {
        line(out, render::projects_overview(&overview));
    }
    line(out, "");
    line(out, render::capabilities_table(&caps));
    Ok(())
}
