//! 本物の言語サーバーとの往復（`#[ignore]`。導入済みのサーバーだけを使い、何も導入しない）。
//!
//! ```bash
//! cargo test -p teraclaw-lsp --test real_servers -- --ignored --nocapture --test-threads=1
//! ```
//!
//! - サンプルのプロジェクトは一時フォルダに作る（利用者のリポジトリは開かない）
//! - サーバーは既定の候補（`PATH` と利用者の道具の置き場、macOS では Zed が導入済みのもの）から探す。
//!   見つからない言語は「未導入」と出して飛ばす（失敗にしない）
//! - 既定の設定のまま（rust-analyzer はビルドスクリプト・手続き的マクロ・保存時の検査を切り、cargo は
//!   外へ取りに行かない。vtsls は型の定義の自動取得を切る）
//! - 結果（診断・補完・時間・メモリ）を `REAL` の行で出す（docs/steps/S4e-notes.md に転記する）
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lsp_types::{CompletionResponse, Position};
use teraclaw_lsp::{Attach, Event, LspConfig, Manager, ServerKind, ServerState};

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let p =
            std::env::temp_dir().join(format!("teraclaw-lsp-real-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(std::fs::canonicalize(&p).unwrap())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

struct Sample {
    kind: ServerKind,
    file: PathBuf,
    text: String,
    /// 診断が出るはずの行と、その行の中で範囲が始まるはずの部分の文字列（文字の桁を確かめる）。
    diag_line: u32,
    diag_at: &'static str,
    /// 補完を求める位置（行・その行の末尾）と、候補に含まれるはずのラベル。
    completion_line: u32,
    expect: &'static [&'static str],
}

fn samples(t: &Temp) -> Vec<Sample> {
    let r = t.0.join("rust-sample");
    write(
        &r.join("Cargo.toml"),
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n",
    );
    let rust = "fn main() {\n    let 名前 = \"😀\"; let n: i32 = \"text\";\n    let s = String::new();\n    s.\n}\n";
    write(&r.join("src/main.rs"), rust);
    let p = t.0.join("python-sample");
    write(
        &p.join("pyproject.toml"),
        "[project]\nname = \"sample\"\nversion = \"0.1.0\"\n",
    );
    let py = "import os\ny = \"日本😀\"; z: int = \"text\"\nos.pa\n";
    write(&p.join("main.py"), py);
    let s = t.0.join("ts-sample");
    write(
        &s.join("tsconfig.json"),
        "{ \"compilerOptions\": { \"strict\": true } }\n",
    );
    let ts = "const s = \"日本😀\"; const n: number = \"text\";\ns.toU\n";
    write(&s.join("main.ts"), ts);
    // JavaScript（TypeScript と同じサーバー）: 構文の誤りの診断と補完
    let js = "const s = \"日本😀\", x = );\ns.toU\n";
    write(&s.join("app.js"), js);
    vec![
        Sample {
            kind: ServerKind::Rust,
            file: r.join("src/main.rs"),
            text: rust.into(),
            diag_line: 1,
            diag_at: "\"text\"",
            completion_line: 3,
            expect: &["push_str", "len"],
        },
        Sample {
            kind: ServerKind::Python,
            file: p.join("main.py"),
            text: py.into(),
            diag_line: 1,
            diag_at: "\"text\"",
            completion_line: 2,
            expect: &["path"],
        },
        Sample {
            kind: ServerKind::TypeScript,
            file: s.join("main.ts"),
            text: ts.into(),
            diag_line: 0,
            diag_at: "n: number",
            completion_line: 1,
            expect: &["toUpperCase"],
        },
        Sample {
            kind: ServerKind::TypeScript,
            file: s.join("app.js"),
            text: js.into(),
            diag_line: 0,
            diag_at: ")",
            completion_line: 1,
            expect: &["toUpperCase"],
        },
    ]
}

fn sink() -> (teraclaw_lsp::Sink, Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    (
        Arc::new(move |e| {
            let _ = tx.lock().unwrap().send(e);
        }),
        rx,
    )
}

fn labels(r: &CompletionResponse) -> Vec<String> {
    match r {
        CompletionResponse::Array(a) => a.iter().map(|i| i.label.trim().to_owned()).collect(),
        CompletionResponse::List(l) => l.items.iter().map(|i| i.label.trim().to_owned()).collect(),
    }
}

/// プロセスグループ全体の phys_footprint（MB）と、プロセスの数。
fn footprint_of_group(pgid: u32) -> (f64, usize) {
    let out = std::process::Command::new("/usr/bin/pgrep")
        .args(["-g", &pgid.to_string()])
        .output()
        .unwrap();
    let pids: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    let mut total = 0.0;
    for pid in &pids {
        let o = std::process::Command::new("/usr/bin/footprint")
            .arg(pid)
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&o.stdout);
        if let Some(l) = s.lines().find(|l| l.contains("Footprint:")) {
            let v: Vec<&str> = l
                .split("Footprint:")
                .nth(1)
                .unwrap()
                .split_whitespace()
                .collect();
            let n: f64 = v[0].parse().unwrap_or(0.0);
            total += match v.get(1).copied() {
                Some("GB") => n * 1024.0,
                Some("KB") => n / 1024.0,
                Some("B") => n / 1024.0 / 1024.0,
                _ => n,
            };
        }
    }
    (total, pids.len())
}

#[test]
#[ignore = "uses language servers installed on this Mac"]
fn real_servers_give_diagnostics_and_completions() {
    let t = Temp::new("all");
    // 1 つずつ確かめる（上限 2 の試験は偽物で行う。ここでは各サーバーの中身を見る）
    for sample in samples(&t) {
        let (s, rx) = sink();
        let mut m = Manager::new(LspConfig::default(), s);
        // 隔離した一時フォルダのサンプルだけを許可する（製品と同じ許可の手順）
        assert!(m.allow_folder(&t.0, Instant::now()));
        let started = Instant::now();
        let attach = m.open(
            &sample.file,
            Arc::from(sample.text.as_str()),
            Instant::now(),
        );
        assert!(matches!(attach, Attach::Attached(_)), "{attach:?}");
        // 準備完了か、起動できないまで
        let state = loop {
            let st = m.status_for(&sample.file).map(|s| s.state).unwrap();
            if st == ServerState::Ready || (!st.is_live() && st != ServerState::Queued) {
                break st;
            }
            if rx.recv_timeout(Duration::from_millis(200)).is_ok() {
                m.pump(Instant::now());
            }
            assert!(started.elapsed() < Duration::from_secs(120), "{st:?}");
        };
        if state != ServerState::Ready {
            println!("REAL {} unavailable: {state:?}", sample.kind.label());
            continue;
        }
        let status = m.status_for(&sample.file).unwrap();
        let info = status.info.clone().unwrap();
        let ready_ms = started.elapsed().as_millis();
        println!(
            "REAL {} server={} version={:?} program={} encoding={} ready_ms={ready_ms}",
            sample.kind.label(),
            info.name,
            info.version,
            info.program.display(),
            info.encoding.label()
        );
        // 診断（最初に空の診断が来ることがあるので、目当ての行のものが来るまで待つ）
        let line_text = sample.text.lines().nth(sample.diag_line as usize).unwrap();
        let want_col = line_text[..line_text.find(sample.diag_at).unwrap()]
            .chars()
            .count() as u32;
        let mut found = None;
        let mut all = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(120);
        while found.is_none() && Instant::now() < deadline {
            if let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) {
                if let Event::Message { error, text, .. } = &e {
                    println!("REAL {} message error={error} {text}", sample.kind.label());
                }
                if let Event::Diagnostics {
                    diagnostics, path, ..
                } = &e
                    && *path == sample.file
                {
                    all = diagnostics.clone();
                    found = diagnostics
                        .iter()
                        .find(|d| d.range.start.line == sample.diag_line)
                        .cloned();
                }
                m.pump(Instant::now());
            }
        }
        for d in &all {
            println!(
                "REAL {} diagnostic {}:{}-{}:{} {:?} {:?}",
                sample.kind.label(),
                d.range.start.line,
                d.range.start.character,
                d.range.end.line,
                d.range.end.character,
                d.code,
                d.message.lines().next().unwrap_or("")
            );
        }
        let d = found.unwrap_or_else(|| {
            panic!(
                "{}: no diagnostic on line {}",
                sample.kind.label(),
                sample.diag_line
            )
        });
        println!(
            "REAL {} diag_ms={} expected_col={want_col} got_col={}",
            sample.kind.label(),
            started.elapsed().as_millis(),
            d.range.start.character
        );
        assert_eq!(d.range.start.character, want_col, "{}", sample.kind.label());
        // 補完（索引が済むまで空のことがあるので、目当ての候補が出るまで数回求める）
        let line = sample
            .text
            .lines()
            .nth(sample.completion_line as usize)
            .unwrap();
        let pos = Position::new(sample.completion_line, line.chars().count() as u32);
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(120);
        let c_started = Instant::now();
        while Instant::now() < deadline {
            let (tx, crx) = mpsc::channel();
            let req = Instant::now();
            m.completion(
                &sample.file,
                pos,
                None,
                Instant::now(),
                Box::new(move |r| {
                    let _ = tx.send(r);
                }),
            );
            let r = crx.recv_timeout(Duration::from_secs(30)).unwrap();
            if let Ok(r) = r {
                got = labels(&r);
                if sample.expect.iter().all(|e| {
                    got.iter()
                        .any(|g| g == e || g.starts_with(&format!("{e}(")))
                }) {
                    println!(
                        "REAL {} completion items={} last_request_ms={} total_ms={} sample={:?}",
                        sample.kind.label(),
                        got.len(),
                        req.elapsed().as_millis(),
                        c_started.elapsed().as_millis(),
                        &got[..got.len().min(8)]
                    );
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        assert!(
            sample.expect.iter().all(|e| got
                .iter()
                .any(|g| g == e || g.starts_with(&format!("{e}(")))),
            "{}: {:?}",
            sample.kind.label(),
            &got[..got.len().min(30)]
        );
        // メモリ（プロセスグループ全体の phys_footprint）
        let (mb, procs) = footprint_of_group(info.pid);
        println!(
            "REAL {} footprint_mb={mb:.1} processes={procs}",
            sample.kind.label()
        );
        // 止める: プロセスグループごと終わる
        m.shutdown_all();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = std::process::Command::new("/usr/bin/pgrep")
                .args(["-g", &info.pid.to_string()])
                .output()
                .map(|o| !o.stdout.is_empty())
                .unwrap_or(false);
            if !left {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{} left processes",
                sample.kind.label()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("REAL {} stopped_clean=true", sample.kind.label());
    }
}
