//! 引数の解釈（依存を増やさないため自前。単体テストで固める）。

use std::path::PathBuf;

use teraclaw_core::SortOrder;
use teraclaw_core::{SecretString, SessionState};

pub const USAGE: &str = "\
Usage:
  teraclaw-cli sessions [--project <name>] [--sort updated|project] [--state <state>[,<state>...]] [--all] [--json]
      List sessions and their states across all projects. --project Unassigned shows only sessions with no project.
      --all also shows empty sessions (0 messages). States: running, awaiting_approval, error, completed, aborted, idle
  teraclaw-cli projects list [--json]
  teraclaw-cli projects add <name> <folder>
  teraclaw-cli projects assign <session_id> <name>
  teraclaw-cli projects unassign <session_id>
  teraclaw-cli status [--json]
      Gateway version, capabilities, and counts
  teraclaw-cli pair [<code>]  (omit the code to read one line from standard input)
  teraclaw-cli logout         (forget the local token; does not revoke the gateway registration)
  teraclaw-cli --version | --help

Environment variables:
  TERACLAW_ZEROCLAW_URL    Gateway URL (default http://127.0.0.1:42617)
  TERACLAW_ZEROCLAW_TOKEN  Bearer token override (never stored)
  TERACLAW_ZEROCLAW_AGENT  Agent alias (default main)
  TERACLAW_CONFIG_DIR      Config folder (default ~/.config/teraclaw). Holds projects.json";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Sessions {
        project: Option<String>,
        sort: SortOrder,
        states: Vec<SessionState>,
        all: bool,
        json: bool,
    },
    ProjectsList {
        json: bool,
    },
    ProjectsAdd {
        name: String,
        folder: PathBuf,
    },
    ProjectsAssign {
        session_id: String,
        project: String,
    },
    ProjectsUnassign {
        session_id: String,
    },
    Pair(Option<SecretString>),
    Logout,
    Status {
        json: bool,
    },
}

/// 引数の誤り（使い方と一緒に表示する）。
#[derive(Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

fn err<T>(msg: impl Into<String>) -> Result<T, UsageError> {
    Err(UsageError(msg.into()))
}

/// `args` はプログラム名を除いた引数。
pub fn parse(args: &[String]) -> Result<Command, UsageError> {
    let mut it = args.iter().map(String::as_str);
    let Some(first) = it.next() else {
        return Ok(Command::Help);
    };
    let rest: Vec<&str> = it.collect();
    match first {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "-V" | "--version" | "version" => Ok(Command::Version),
        "sessions" => parse_sessions(&rest),
        "projects" => parse_projects(&rest),
        "pair" => match rest.as_slice() {
            [] => Ok(Command::Pair(None)),
            [code] => Ok(Command::Pair(Some(SecretString::new(*code)))),
            _ => err("pair: expected at most one pairing code"),
        },
        "logout" => {
            if rest.is_empty() {
                Ok(Command::Logout)
            } else {
                err("logout: unexpected argument")
            }
        }
        "status" => {
            let (flags, positional) = split_flags(&rest, &[])?;
            if let Some(p) = positional.first() {
                return err(format!("status: unexpected argument: {p}"));
            }
            Ok(Command::Status {
                json: flags.has("--json"),
            })
        }
        other => err(format!("Unknown command: {other}")),
    }
}

/// 解釈したフラグ（値のあるものは `--name value` か `--name=value`）。
struct Flags {
    items: Vec<(String, Option<String>)>,
}

impl Flags {
    fn has(&self, name: &str) -> bool {
        self.items.iter().any(|(n, _)| n == name)
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.items
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| v.as_deref())
    }
}

const SWITCHES: &[&str] = &["--json", "--all"];

/// フラグと位置引数に分ける。`with_value` は値を取るフラグ。
fn split_flags<'a>(
    args: &[&'a str],
    with_value: &[&str],
) -> Result<(Flags, Vec<&'a str>), UsageError> {
    let mut items = Vec::new();
    let mut positional = Vec::new();
    let mut i = 0;
    let mut only_positional = false;
    while i < args.len() {
        let a = args[i];
        i += 1;
        if only_positional || !a.starts_with("--") {
            positional.push(a);
            continue;
        }
        if a == "--" {
            only_positional = true;
            continue;
        }
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) => (n, Some(v.to_owned())),
            None => (a, None),
        };
        if with_value.contains(&name) {
            let v = match inline {
                Some(v) => v,
                None => {
                    let Some(v) = args.get(i) else {
                        return err(format!("{name} requires a value"));
                    };
                    i += 1;
                    (*v).to_owned()
                }
            };
            items.push((name.to_owned(), Some(v)));
        } else if SWITCHES.contains(&name) && inline.is_none() {
            items.push((name.to_owned(), None));
        } else {
            return err(format!("Unknown option: {a}"));
        }
    }
    Ok((Flags { items }, positional))
}

fn parse_sessions(args: &[&str]) -> Result<Command, UsageError> {
    let (flags, positional) = split_flags(args, &["--project", "--sort", "--state"])?;
    if let Some(p) = positional.first() {
        return err(format!("sessions: unexpected argument: {p}"));
    }
    let sort = match flags.value("--sort") {
        None => SortOrder::Updated,
        Some(s) => SortOrder::parse(s)
            .ok_or_else(|| UsageError(format!("--sort must be updated or project: {s}")))?,
    };
    let mut states = Vec::new();
    if let Some(list) = flags.value("--state") {
        for s in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            states.push(
                SessionState::parse(s).ok_or_else(|| UsageError(format!("Unknown state: {s}")))?,
            );
        }
    }
    let project = flags.value("--project").map(str::to_owned);
    if project.as_deref().is_some_and(|p| p.trim().is_empty()) {
        return err("--project name is empty");
    }
    Ok(Command::Sessions {
        project,
        sort,
        states,
        all: flags.has("--all"),
        json: flags.has("--json"),
    })
}

fn parse_projects(args: &[&str]) -> Result<Command, UsageError> {
    let (flags, positional) = split_flags(args, &[])?;
    let json = flags.has("--json");
    match positional.as_slice() {
        [] | ["list"] => Ok(Command::ProjectsList { json }),
        ["add", name, folder] => Ok(Command::ProjectsAdd {
            name: (*name).to_owned(),
            folder: PathBuf::from(folder),
        }),
        ["add", ..] => err("projects add <name> <folder>"),
        ["assign", session_id, project] => Ok(Command::ProjectsAssign {
            session_id: (*session_id).to_owned(),
            project: (*project).to_owned(),
        }),
        ["assign", ..] => err("projects assign <session_id> <name>"),
        ["unassign", session_id] => Ok(Command::ProjectsUnassign {
            session_id: (*session_id).to_owned(),
        }),
        ["unassign", ..] => err("projects unassign <session_id>"),
        [other, ..] => err(format!("projects: unknown operation: {other}")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn pairing_arguments_are_redacted() {
        let probe = "argument-redaction-fixture";
        let command = parse(&["pair".into(), probe.into()]).unwrap();
        assert!(matches!(command, Command::Pair(Some(_))));
        assert!(!format!("{command:?}").contains(probe));
        assert_eq!(parse(&["pair".into()]).unwrap(), Command::Pair(None));
        assert!(
            !parse(&["pair".into(), probe.into(), probe.into()])
                .unwrap_err()
                .0
                .contains(probe)
        );
    }

    use super::{Command, parse};
    use teraclaw_core::{SessionState, SortOrder};

    fn p(s: &str) -> Result<Command, super::UsageError> {
        let v: Vec<String> = s.split_whitespace().map(str::to_owned).collect();
        parse(&v)
    }

    #[test]
    fn sessions_flags() {
        assert_eq!(
            p("sessions").unwrap(),
            Command::Sessions {
                project: None,
                sort: SortOrder::Updated,
                states: vec![],
                all: false,
                json: false
            }
        );
        assert_eq!(
            p("sessions --project teraclaw --sort=project --json --all --state running,error")
                .unwrap(),
            Command::Sessions {
                project: Some("teraclaw".into()),
                sort: SortOrder::Project,
                states: vec![SessionState::Running, SessionState::Error],
                all: true,
                json: true
            }
        );
        assert!(p("sessions --sort name").is_err());
        assert!(p("sessions --project").is_err());
        assert!(p("sessions --state sleeping").is_err());
        assert!(p("sessions --verbose").is_err());
        assert!(p("sessions extra").is_err());
        assert!(p("sessions --json=1").is_err());
    }

    #[test]
    fn projects_commands() {
        assert_eq!(
            p("projects").unwrap(),
            Command::ProjectsList { json: false }
        );
        assert_eq!(
            p("projects list --json").unwrap(),
            Command::ProjectsList { json: true }
        );
        assert_eq!(
            p("projects add teraclaw /u/teraclaw").unwrap(),
            Command::ProjectsAdd {
                name: "teraclaw".into(),
                folder: "/u/teraclaw".into()
            }
        );
        assert_eq!(
            p("projects assign abc teraclaw").unwrap(),
            Command::ProjectsAssign {
                session_id: "abc".into(),
                project: "teraclaw".into()
            }
        );
        assert!(p("projects add only-name").is_err());
        assert!(p("projects remove x").is_err());
        // -- の後は位置引数（- で始まる名前も通す）
        assert_eq!(
            p("projects assign -- --odd-id teraclaw").unwrap(),
            Command::ProjectsAssign {
                session_id: "--odd-id".into(),
                project: "teraclaw".into()
            }
        );
    }

    #[test]
    fn top_level() {
        assert_eq!(p("").unwrap(), Command::Help);
        assert_eq!(p("--version").unwrap(), Command::Version);
        assert_eq!(p("-V").unwrap(), Command::Version);
        assert_eq!(p("status --json").unwrap(), Command::Status { json: true });
        assert!(p("frobnicate").is_err());
    }
}
