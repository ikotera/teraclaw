//! 言語サーバーの設定（設定フォルダの `settings.json` の `lsp` の節。利用者の設定だけを読み、
//! プロジェクトのフォルダに置いた設定は読まない）。
//!
//! ```json
//! {
//!   "lsp": {
//!     "enabled": true,
//!     "max_servers": 2,
//!     "idle_minutes": 10,
//!     "rust": { "command": ["/path/to/rust-analyzer"], "initialization_options": { "checkOnSave": true } },
//!     "python": { "enabled": false },
//!     "typescript": { "settings": { "typescript": { "preferences": { "quoteStyle": "single" } } } }
//!   }
//! }
//! ```
//!
//! - どの項目も省略できる。読めない値は既定に戻し、理由を [`LspConfig::warnings`] に入れる
//! - `command` は 1 つの候補（配列の最初がプログラム、残りが引数）。書くと既定の候補の代わりにそれだけを試す
//! - `initialization_options`・`settings` は既定の値に重ねる（オブジェクトは中まで重ね、それ以外は置き換える）

use std::time::Duration;

use serde_json::{Value, json};

use crate::spec::{CommandSpec, ServerKind, default_candidates};

/// 1 種類のサーバーの設定。
#[derive(Clone, Debug, PartialEq)]
pub struct ServerConfig {
    pub enabled: bool,
    pub candidates: Vec<CommandSpec>,
    /// `initialize` の `initializationOptions`。
    pub initialization_options: Value,
    /// `workspace/configuration` と `workspace/didChangeConfiguration` で渡す設定の木。
    pub settings: Value,
    /// 子のプロセスに足す環境変数。
    pub env: Vec<(String, String)>,
}

impl ServerConfig {
    /// 既定。ワークスペースのコードを動かす機能・ネットワークを使う機能は切る（S4e-notes §2）。
    pub fn default_for(kind: ServerKind) -> Self {
        let (init, settings, env) = match kind {
            // rust-analyzer: ビルドスクリプト（build.rs）・手続き的マクロ・保存時の cargo check は
            // ワークスペースのコードをビルドして動かすので既定で切る。cargo は外へ取りに行かない
            ServerKind::Rust => {
                let init = json!({
                    "cargo": { "buildScripts": { "enable": false } },
                    "procMacro": { "enable": false },
                    "checkOnSave": false
                });
                let settings = json!({ "rust-analyzer": init.clone() });
                (
                    init,
                    settings,
                    vec![("CARGO_NET_OFFLINE".to_owned(), "true".to_owned())],
                )
            }
            // basedpyright / pyright: 開いているファイルだけを調べる。型の検査は standard（basedpyright の
            // 既定 recommended は警告が多すぎる）
            ServerKind::Python => (
                json!({}),
                json!({
                    "python": { "analysis": { "diagnosticMode": "openFilesOnly", "autoSearchPaths": true } },
                    "basedpyright": { "analysis": { "diagnosticMode": "openFilesOnly", "typeCheckingMode": "standard" } }
                }),
                Vec::new(),
            ),
            // vtsls: ワークスペースの TypeScript を自動で使わない。型の定義の自動取得（npm から取る）を切る
            ServerKind::TypeScript => {
                let settings = json!({
                    "typescript": { "disableAutomaticTypeAcquisition": true },
                    "javascript": {},
                    "vtsls": { "autoUseWorkspaceTsdk": false }
                });
                (
                    json!({ "settings": settings.clone() }),
                    settings,
                    Vec::new(),
                )
            }
        };
        Self {
            enabled: true,
            candidates: default_candidates(kind),
            initialization_options: init,
            settings,
            env,
        }
    }
}

/// 言語サーバー全体の設定。
#[derive(Clone, Debug, PartialEq)]
pub struct LspConfig {
    pub enabled: bool,
    /// 同時に動かすサーバーの数の上限（Q20: 2）。
    pub max_servers: usize,
    /// 使われなくなってから止めるまで（Q20: 10 分）。
    pub idle: Duration,
    /// これより大きいファイルはサーバーに渡さない（全文の同期のため）。
    pub max_file_bytes: usize,
    /// 補完の要求の時間の上限。
    pub request_timeout: Duration,
    /// 起動してから初期化の応答までの時間の上限。
    pub init_timeout: Duration,
    pub rust: ServerConfig,
    pub python: ServerConfig,
    pub typescript: ServerConfig,
    pub warnings: Vec<String>,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_servers: 2,
            idle: Duration::from_secs(10 * 60),
            max_file_bytes: 2 * 1024 * 1024,
            request_timeout: Duration::from_secs(5),
            init_timeout: Duration::from_secs(60),
            rust: ServerConfig::default_for(ServerKind::Rust),
            python: ServerConfig::default_for(ServerKind::Python),
            typescript: ServerConfig::default_for(ServerKind::TypeScript),
            warnings: Vec::new(),
        }
    }
}

impl LspConfig {
    pub fn server(&self, kind: ServerKind) -> &ServerConfig {
        match kind {
            ServerKind::Rust => &self.rust,
            ServerKind::Python => &self.python,
            ServerKind::TypeScript => &self.typescript,
        }
    }

    pub fn server_mut(&mut self, kind: ServerKind) -> &mut ServerConfig {
        match kind {
            ServerKind::Rust => &mut self.rust,
            ServerKind::Python => &mut self.python,
            ServerKind::TypeScript => &mut self.typescript,
        }
    }

    /// `settings.json` の全体（の JSON）から `lsp` の節を読む。節が無ければ既定。
    pub fn from_settings(root: &Value) -> Self {
        let mut c = Self::default();
        let Some(lsp) = root.get("lsp") else {
            return c;
        };
        let Some(obj) = lsp.as_object() else {
            c.warnings
                .push("\"lsp\" in settings.json must be an object; using defaults.".into());
            return c;
        };
        let mut warnings = Vec::new();
        if let Some(v) = obj.get("enabled") {
            match v.as_bool() {
                Some(b) => c.enabled = b,
                None => warnings.push("lsp.enabled must be true or false.".to_owned()),
            }
        }
        if let Some(v) = obj.get("max_servers") {
            match v.as_u64() {
                Some(n @ 1..=8) => c.max_servers = n as usize,
                _ => warnings.push("lsp.max_servers must be a number from 1 to 8.".to_owned()),
            }
        }
        if let Some(v) = obj.get("idle_minutes") {
            match v.as_f64() {
                Some(m) if (0.1..=1440.0).contains(&m) => {
                    c.idle = Duration::from_secs_f64(m * 60.0)
                }
                _ => warnings.push("lsp.idle_minutes must be from 0.1 to 1440.".to_owned()),
            }
        }
        if let Some(v) = obj.get("max_file_kb") {
            match v.as_u64() {
                Some(k @ 1..=65536) => c.max_file_bytes = k as usize * 1024,
                _ => warnings.push("lsp.max_file_kb must be from 1 to 65536.".to_owned()),
            }
        }
        for kind in ServerKind::ALL {
            let Some(s) = obj.get(kind.key()) else {
                continue;
            };
            let Some(s) = s.as_object() else {
                warnings.push(format!("lsp.{} must be an object.", kind.key()));
                continue;
            };
            let sc = c.server_mut(kind);
            if let Some(v) = s.get("enabled") {
                match v.as_bool() {
                    Some(b) => sc.enabled = b,
                    None => {
                        warnings.push(format!("lsp.{}.enabled must be true or false.", kind.key()))
                    }
                }
            }
            if let Some(v) = s.get("command") {
                let parts: Option<Vec<String>> = v
                    .as_array()
                    .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_owned)).collect());
                match parts {
                    Some(p) if !p.is_empty() && !p[0].is_empty() => {
                        sc.candidates = vec![CommandSpec {
                            program: p[0].clone(),
                            args: p[1..].to_vec(),
                        }];
                    }
                    _ => warnings.push(format!(
                        "lsp.{}.command must be a list of strings (program first).",
                        kind.key()
                    )),
                }
            }
            if let Some(v) = s.get("initialization_options") {
                merge(&mut sc.initialization_options, v);
            }
            if let Some(v) = s.get("settings") {
                merge(&mut sc.settings, v);
            }
        }
        c.warnings = warnings;
        c
    }
}

/// `over` を `base` に重ねる（オブジェクトは中まで、それ以外は置き換え）。
pub fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                merge(b.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (b, o) => *b = o.clone(),
    }
}

/// 設定の木から `section`（`a.b.c`）の値を取る（`workspace/configuration` の応答）。無ければ `null`。
pub fn lookup(settings: &Value, section: Option<&str>) -> Value {
    let Some(sec) = section.filter(|s| !s.is_empty()) else {
        return settings.clone();
    };
    let mut cur = settings;
    for part in sec.split('.') {
        match cur.get(part) {
            Some(v) => cur = v,
            None => return Value::Null,
        }
    }
    cur.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_turn_off_workspace_code_and_network() {
        let c = LspConfig::default();
        assert_eq!(c.max_servers, 2);
        assert_eq!(c.idle, Duration::from_secs(600));
        assert_eq!(
            c.rust.initialization_options["procMacro"]["enable"],
            json!(false)
        );
        assert_eq!(
            c.rust.initialization_options["cargo"]["buildScripts"]["enable"],
            json!(false)
        );
        assert_eq!(c.rust.initialization_options["checkOnSave"], json!(false));
        assert!(
            c.rust
                .env
                .contains(&("CARGO_NET_OFFLINE".to_owned(), "true".to_owned()))
        );
        assert_eq!(
            c.typescript.settings["vtsls"]["autoUseWorkspaceTsdk"],
            json!(false)
        );
        assert_eq!(
            c.typescript.settings["typescript"]["disableAutomaticTypeAcquisition"],
            json!(true)
        );
        assert_eq!(
            c.python.settings["basedpyright"]["analysis"]["diagnosticMode"],
            json!("openFilesOnly")
        );
    }

    #[test]
    fn reads_overrides_and_reports_bad_values() {
        let v = json!({"lsp": {
            "max_servers": 1, "idle_minutes": 0.5,
            "rust": {"command": ["/opt/ra", "--log"], "initialization_options": {"checkOnSave": true}},
            "python": {"enabled": false},
            "typescript": {"command": "vtsls"},
            "bogus": 1
        }});
        let c = LspConfig::from_settings(&v);
        assert_eq!(c.max_servers, 1);
        assert_eq!(c.idle, Duration::from_secs(30));
        assert_eq!(
            c.rust.candidates,
            vec![CommandSpec::new("/opt/ra", &["--log"])]
        );
        assert_eq!(c.rust.initialization_options["checkOnSave"], json!(true));
        // 重ねても他の既定は残る
        assert_eq!(
            c.rust.initialization_options["procMacro"]["enable"],
            json!(false)
        );
        assert!(!c.python.enabled);
        assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);
        assert_eq!(
            c.typescript.candidates,
            default_candidates(ServerKind::TypeScript)
        );
        let bad = LspConfig::from_settings(&json!({"lsp": {"max_servers": 0, "enabled": "yes"}}));
        assert_eq!(bad.max_servers, 2);
        assert_eq!(bad.warnings.len(), 2);
        assert_eq!(
            LspConfig::from_settings(&json!({"lsp": 3})).warnings.len(),
            1
        );
        assert_eq!(LspConfig::from_settings(&json!({})), LspConfig::default());
    }

    #[test]
    fn lookup_sections() {
        let s = json!({"python": {"analysis": {"x": 1}}});
        assert_eq!(lookup(&s, Some("python.analysis")), json!({"x": 1}));
        assert_eq!(lookup(&s, Some("python.missing")), Value::Null);
        assert_eq!(lookup(&s, None), s);
    }
}
