//! 言語サーバーの管理: 文書 → サーバーの割り当て、同時に動かす数の上限、使われないときの停止。
//!
//! - サーバーは「種類 × 根のフォルダ」ごとに 1 つ（[`ServerKey`]）。最初にその種類のファイルを開いた
//!   ときに起動する（起動時には何も起動しない）
//! - **同時に動かす数の上限**（既定 2。Q20）: 上限に達しているときに新しいサーバーが要ると、最も長く
//!   使われていないサーバーを止めて（理由 `Limit`）、それが止まってから起動する（止まる前に起動しない
//!   ので、プロセスが上限を超えて並ぶことはない）
//! - **使われないときの停止**（既定 10 分）: 文書の変更・補完が無いまま時間が過ぎたら止める（理由 `Idle`）
//! - 止めたサーバーの文書は開いたまま。次に編集・補完したときに起動し直し、開いている文書を全部送り直す
//! - 落ちた・起動できなかった・未導入のサーバーは自動では起動し直さない（繰り返し落ちるのを防ぐ）。
//!   [`Manager::restart`] で利用者が起動し直す
//!
//! - **フォルダの許可**（公開前の安全策。PLAN Q25）: 言語サーバーはプロジェクトの設定ファイル（例:
//!   `.cargo/config.toml`・`rust-toolchain.toml`）を読み、そこに書かれたプログラムを動かしうる。このため、
//!   利用者が許可したフォルダ（[`Manager::allow_folder`]。アプリを終えるまで有効、保存しない）の中の
//!   文書でなければ、**どの言語でも・どの経路でも**（開く・編集・補完・起動し直し・待ちからの起動・
//!   使われずに止めた後の再開）サーバーを起動しない。判定はプロセスを起こす直前（[`Manager::launch`]）
//!   でも繰り返す。フォルダの境界は実体のパス（シンボリックリンクを解いたパス）で決める。許可していない
//!   文書は [`Attach::Untrusted`] になり、編集はそのまま使える
//!
//! UI のスレッドから呼ぶ（待たない）。時刻は引数で受ける（試験で時間を進められるように）。

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lsp_types::{CompletionResponse, Position};

use crate::client::{
    Client, CompletionReply, Event, RequestError, ServerId, ServerInfo, ServerSpec, ServerState,
    Sink, StopReason,
};
use crate::config::LspConfig;
use crate::spec::{ServerKind, classify, find_root, real_path, search_dirs};

/// サーバーの単位（種類 × 根のフォルダ）。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServerKey {
    pub kind: ServerKind,
    pub root: Option<PathBuf>,
}

/// 文書を開いた結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attach {
    /// サーバーに割り当てた（起動中・待ちを含む）。
    Attached(ServerKey),
    /// 言語サーバーの対象の言語ではない。
    Unsupported,
    /// 設定で切ってある。
    Disabled,
    /// 大きすぎる（全文の同期をしない）。
    TooLarge,
    /// 根のフォルダが決まらない（`Cargo.toml` の無い Rust のファイル）。
    NoProject,
    /// 割り当てたが、`folder`（実体のパス）を利用者が許可していないので、サーバーを起動しない。
    /// 許可すると（[`Manager::allow_folder`]）起動する。
    Untrusted { key: ServerKey, folder: PathBuf },
}

/// 画面に出すサーバーの状態。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerStatus {
    pub key: ServerKey,
    pub id: ServerId,
    pub state: ServerState,
    pub info: Option<ServerInfo>,
    /// 割り当てている文書の数。
    pub documents: usize,
}

impl ServerStatus {
    /// 画面の名前（サーバーの名前、まだ分からなければ種類）。
    pub fn name(&self) -> String {
        self.info
            .as_ref()
            .map(|i| i.name.clone())
            .unwrap_or_else(|| self.key.kind.label().to_owned())
    }
}

struct Entry {
    id: ServerId,
    client: Option<Client>,
    /// 起動していないときの状態（待ち・未起動）。
    idle_state: ServerState,
    last_used: Instant,
    queued_at: Option<Instant>,
}

impl Entry {
    fn state(&self) -> ServerState {
        match &self.client {
            Some(c) => c.state(),
            None => self.idle_state.clone(),
        }
    }

    fn live(&self) -> bool {
        self.client.as_ref().is_some_and(|c| c.state().is_live())
    }
}

struct Doc {
    key: ServerKey,
    /// サーバーに渡すパス（実体のパス。根のフォルダと同じ基準にする）。
    server_path: PathBuf,
    /// 許可の単位のフォルダ（実体のパス）: 根のフォルダ、無ければ文書のあるフォルダ。
    scope: PathBuf,
    language_id: &'static str,
    version: i32,
    text: Arc<str>,
    /// この文書を送ったサーバーの番号（送り直しの判定）。
    sent_to: Option<ServerId>,
}

pub struct Manager {
    config: LspConfig,
    sink: Sink,
    home: Option<PathBuf>,
    path_var: Option<OsString>,
    servers: HashMap<ServerKey, Entry>,
    docs: HashMap<PathBuf, Doc>,
    next_id: ServerId,
    /// 利用者が許可したフォルダ（実体のパス。アプリを終えるまで。保存しない）。
    allowed: Vec<PathBuf>,
}

impl Manager {
    /// `sink` はサーバーの出来事を受ける（どのスレッドからも呼ばれる）。受けた出来事は UI のスレッドで
    /// [`Manager::pump`] を呼ぶきっかけにする。
    pub fn new(config: LspConfig, sink: Sink) -> Self {
        Self {
            config,
            sink,
            home: std::env::var_os("HOME").map(PathBuf::from),
            path_var: std::env::var_os("PATH"),
            servers: HashMap::new(),
            docs: HashMap::new(),
            next_id: 0,
            allowed: Vec::new(),
        }
    }

    /// 試験用: HOME と PATH を差し替える（利用者の環境を使わない）。
    pub fn with_env(mut self, home: Option<PathBuf>, path_var: Option<OsString>) -> Self {
        self.home = home;
        self.path_var = path_var;
        self
    }

    pub fn config(&self) -> &LspConfig {
        &self.config
    }

    /// 文書を開く（言語サーバーの対象なら割り当てて、必要なら起動する）。
    pub fn open(&mut self, path: &Path, text: Arc<str>, now: Instant) -> Attach {
        let Some((kind, language_id)) = classify(path) else {
            return Attach::Unsupported;
        };
        if !self.config.enabled || !self.config.server(kind).enabled {
            return Attach::Disabled;
        }
        if text.len() > self.config.max_file_bytes {
            return Attach::TooLarge;
        }
        // 境界は実体のパスで決める（許可したフォルダの中のシンボリックリンクが外を指していれば外として扱う）
        let real = real_path(path);
        if !is_plain_absolute(&real) {
            return Attach::NoProject;
        }
        let home = self.home.as_deref().map(real_path);
        let root = find_root(&real, kind, home.as_deref());
        if root.is_none() && kind == ServerKind::Rust {
            return Attach::NoProject;
        }
        let scope = match (&root, real.parent()) {
            (Some(r), _) => r.clone(),
            (None, Some(parent)) => parent.to_path_buf(),
            (None, None) => real.clone(),
        };
        let key = ServerKey { kind, root };
        if let Some(old) = self.docs.remove(path) {
            self.send_close(&old);
        }
        let allowed = self.is_allowed(&scope);
        self.docs.insert(
            path.to_path_buf(),
            Doc {
                key: key.clone(),
                server_path: real,
                scope: scope.clone(),
                language_id,
                version: 1,
                text,
                sent_to: None,
            },
        );
        if !allowed {
            return Attach::Untrusted { key, folder: scope };
        }
        self.ensure(&key, now);
        self.sync_doc(path);
        Attach::Attached(key)
    }

    /// フォルダを許可する（アプリを終えるまで。保存しない）。中の文書のサーバーを起動する。
    /// `folder` は実体のパスに直して覚える。存在しないフォルダは許可しない（`false`）。
    pub fn allow_folder(&mut self, folder: &Path, now: Instant) -> bool {
        let Ok(real) = std::fs::canonicalize(folder) else {
            return false;
        };
        if !real.is_dir() {
            return false;
        }
        if !self.allowed.contains(&real) {
            self.allowed.push(real);
        }
        let keys: Vec<ServerKey> = self
            .docs
            .values()
            .filter(|d| self.is_allowed(&d.scope))
            .map(|d| d.key.clone())
            .collect();
        for k in keys {
            self.ensure(&k, now);
        }
        self.resync_all();
        true
    }

    /// 文書のフォルダがまだ許可されていなければ、そのフォルダ（実体のパス）を返す（G の表記）。
    pub fn untrusted_folder(&self, path: &Path) -> Option<PathBuf> {
        let d = self.docs.get(path)?;
        (!self.is_allowed(&d.scope)).then(|| d.scope.clone())
    }

    /// サーバーから届いたパス（実体のパス）を、エディタのパスに直す（診断を当てるため）。
    pub fn editor_path(&self, server_path: &Path) -> Option<PathBuf> {
        if self.docs.contains_key(server_path) {
            return Some(server_path.to_path_buf());
        }
        self.docs
            .iter()
            .find(|(_, d)| d.server_path == server_path)
            .map(|(p, _)| p.clone())
    }

    /// 文書の本文が変わった（全文）。大きくなりすぎたら割り当てを外す。
    pub fn change(&mut self, path: &Path, text: Arc<str>, now: Instant) {
        if text.len() > self.config.max_file_bytes {
            self.close(path);
            return;
        }
        let Some(doc) = self.docs.get_mut(path) else {
            return;
        };
        doc.version += 1;
        doc.text = text;
        let key = doc.key.clone();
        self.ensure(&key, now);
        if let Some(id) = self.client_id(&key)
            && self.docs.get(path).and_then(|d| d.sent_to) == Some(id)
            && let (Some(c), Some(d)) = (self.client(&key), self.docs.get(path))
        {
            c.did_change(&d.server_path, d.version, d.text.clone());
            return;
        }
        self.sync_doc(path);
    }

    /// 保存した。
    pub fn save(&mut self, path: &Path, now: Instant) {
        let Some(key) = self.docs.get(path).map(|d| d.key.clone()) else {
            return;
        };
        self.touch(&key, now);
        if let (Some(id), Some(d)) = (self.client_id(&key), self.docs.get(path))
            && d.sent_to == Some(id)
            && let Some(c) = self.client(&key)
        {
            c.did_save(&d.server_path);
        }
    }

    /// 閉じた（タブを閉じた）。サーバーはすぐには止めない（使われないときの停止に任せる）。
    pub fn close(&mut self, path: &Path) {
        if let Some(doc) = self.docs.remove(path) {
            self.send_close(&doc);
        }
    }

    /// 名前が変わった（木での名前の変更・移動）。閉じて開き直す。
    pub fn rename(&mut self, from: &Path, to: &Path, now: Instant) {
        if let Some(doc) = self.docs.remove(from) {
            self.send_close(&doc);
            self.open(to, doc.text, now);
        }
    }

    /// 補完を求める（`pos` は「文字の桁」）。サーバーが無い・まだ準備中なら、すぐ空か誤りを返す。
    pub fn completion(
        &mut self,
        path: &Path,
        pos: Position,
        trigger: Option<String>,
        now: Instant,
        reply: CompletionReply,
    ) {
        let Some(key) = self.docs.get(path).map(|d| d.key.clone()) else {
            reply(Ok(CompletionResponse::Array(Vec::new())));
            return;
        };
        // 許可していないフォルダ: 起動せず、すぐ候補なし
        if self.untrusted_folder(path).is_some() {
            reply(Ok(CompletionResponse::Array(Vec::new())));
            return;
        }
        self.ensure(&key, now);
        self.sync_doc(path);
        match (self.client(&key), self.client_id(&key), self.docs.get(path)) {
            (Some(c), Some(id), Some(d)) if d.sent_to == Some(id) => {
                c.completion(&d.server_path, pos, trigger, reply)
            }
            _ => reply(Err(RequestError::NotRunning)),
        }
    }

    /// 補完を始める文字（サーバーが示したもの。まだ分からなければ空）。
    pub fn trigger_characters(&self, path: &Path) -> Vec<String> {
        self.docs
            .get(path)
            .and_then(|d| self.client(&d.key))
            .and_then(Client::info)
            .map(|i| i.trigger_characters)
            .unwrap_or_default()
    }

    /// 文書の割り当て先の状態（G のステータスバー）。
    pub fn status_for(&self, path: &Path) -> Option<ServerStatus> {
        let key = &self.docs.get(path)?.key;
        self.status_of(key)
    }

    /// 文書の版（診断の版と比べる）。
    pub fn version(&self, path: &Path) -> Option<i32> {
        self.docs.get(path).map(|d| d.version)
    }

    /// 診断がまだ今の割り当て先のものか（止めたサーバーの遅れた診断を捨てる）。
    pub fn accepts(&self, id: ServerId, path: &Path) -> bool {
        self.docs.get(path).is_some_and(|d| d.sent_to == Some(id))
    }

    pub fn statuses(&self) -> Vec<ServerStatus> {
        let mut v: Vec<ServerStatus> = self
            .servers
            .keys()
            .filter_map(|k| self.status_of(k))
            .collect();
        v.sort_by(|a, b| a.key.cmp(&b.key));
        v
    }

    /// 子のプロセスを持ちうるサーバーの数。
    pub fn live_count(&self) -> usize {
        self.servers.values().filter(|e| e.live()).count()
    }

    /// 出来事を受けた後・定期的に呼ぶ: 使われないサーバーを止め、待っているサーバーを起動する。
    pub fn pump(&mut self, now: Instant) {
        // 使われないサーバーを止める
        let idle = self.config.idle;
        let stale: Vec<ServerKey> = self
            .servers
            .iter()
            .filter(|(_, e)| {
                e.client
                    .as_ref()
                    .is_some_and(|c| c.state() == ServerState::Ready)
                    && now.saturating_duration_since(e.last_used) >= idle
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in stale {
            self.stop(&k, StopReason::Idle);
        }
        // 待っているサーバーを、待ち始めた順に起動する
        let mut queued: Vec<(Instant, ServerKey)> = self
            .servers
            .iter()
            .filter_map(|(k, e)| e.queued_at.map(|t| (t, k.clone())))
            .collect();
        queued.sort();
        let mut waiting = false;
        for (_, k) in queued {
            if self.live_count() >= self.config.max_servers {
                waiting = true;
                break;
            }
            self.launch(&k);
        }
        // まだ待っているサーバーがあり、止めている途中のものが無ければ、最も長く使われていないものに譲らせる
        if waiting
            && !self
                .servers
                .values()
                .any(|e| matches!(e.state(), ServerState::Stopping))
            && let Some(v) = self
                .servers
                .iter()
                .filter(|(_, e)| e.queued_at.is_none() && e.live())
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
        {
            self.stop(&v, StopReason::Limit);
        }
    }

    /// 出来事を見て、遅れて届いた古いサーバーの出来事かを判定する（`true` なら今のサーバーのもの）。
    pub fn is_current(&self, event: &Event) -> bool {
        let id = match event {
            Event::State { id, .. } | Event::Diagnostics { id, .. } | Event::Message { id, .. } => {
                *id
            }
        };
        self.servers.values().any(|e| e.id == id)
    }

    /// 起動し直す（落ちた・未導入・止めたものも）。`None` なら全部。
    pub fn restart(&mut self, key: Option<&ServerKey>, now: Instant) {
        let keys: Vec<ServerKey> = match key {
            Some(k) => vec![k.clone()],
            None => self.servers.keys().cloned().collect(),
        };
        for k in keys {
            if let Some(e) = self.servers.get_mut(&k) {
                if let Some(c) = e.client.take() {
                    c.shutdown();
                }
                e.idle_state = ServerState::Stopped(StopReason::Requested);
            }
            for d in self.docs.values_mut().filter(|d| d.key == k) {
                d.sent_to = None;
            }
            self.start_or_queue(&k, now);
        }
        self.resync_all();
    }

    /// 全部止める（アプリの終了）。
    pub fn shutdown_all(&mut self) {
        for (_, e) in self.servers.drain() {
            if let Some(c) = e.client {
                c.shutdown();
            }
        }
        for d in self.docs.values_mut() {
            d.sent_to = None;
        }
    }

    // ---- 内部 ----

    /// 実体のパスが許可したフォルダの中か（`..` 等を含むパスは中と判定しない）。
    fn is_allowed(&self, real: &Path) -> bool {
        is_plain_absolute(real) && self.allowed.iter().any(|a| real.starts_with(a))
    }

    /// このサーバーを起動してよいか: 根のフォルダがあればそれが許可されていること、無ければ割り当てた
    /// 文書のどれかのフォルダが許可されていること（許可していない文書は送らない。[`Manager::sync_doc`]）。
    fn key_allowed(&self, key: &ServerKey) -> bool {
        match &key.root {
            Some(r) => self.is_allowed(r),
            None => self
                .docs
                .values()
                .any(|d| d.key == *key && self.is_allowed(&d.scope)),
        }
    }

    fn status_of(&self, key: &ServerKey) -> Option<ServerStatus> {
        let e = self.servers.get(key)?;
        Some(ServerStatus {
            key: key.clone(),
            id: e.id,
            state: e.state(),
            info: e.client.as_ref().and_then(Client::info),
            documents: self.docs.values().filter(|d| d.key == *key).count(),
        })
    }

    fn client(&self, key: &ServerKey) -> Option<&Client> {
        self.servers.get(key)?.client.as_ref()
    }

    fn client_id(&self, key: &ServerKey) -> Option<ServerId> {
        self.client(key).map(Client::id)
    }

    fn touch(&mut self, key: &ServerKey, now: Instant) {
        if let Some(e) = self.servers.get_mut(key) {
            e.last_used = now;
        }
    }

    /// サーバーを用意する（無い・使われずに止めた・上限で止めたなら起動か待ちへ）。
    fn ensure(&mut self, key: &ServerKey, now: Instant) {
        if !self.key_allowed(key) {
            return;
        }
        let restart = match self.servers.get(key) {
            None => true,
            Some(e) => {
                matches!(
                    e.state(),
                    ServerState::Stopped(StopReason::Idle | StopReason::Limit)
                ) && e.queued_at.is_none()
            }
        };
        self.touch(key, now);
        if restart {
            self.start_or_queue(key, now);
        }
    }

    fn start_or_queue(&mut self, key: &ServerKey, now: Instant) {
        if !self.key_allowed(key) {
            return;
        }
        self.next_id += 1;
        let id = self.next_id;
        let entry = self.servers.entry(key.clone()).or_insert_with(|| Entry {
            id,
            client: None,
            idle_state: ServerState::Queued,
            last_used: now,
            queued_at: None,
        });
        entry.last_used = now;
        if let Some(c) = entry.client.take() {
            c.shutdown();
        }
        entry.idle_state = ServerState::Queued;
        entry.queued_at = Some(now);
        if self.live_count() >= self.config.max_servers {
            // 最も長く使われていない（待っていない・自分でない）動いているサーバーに譲ってもらう
            let victim = self
                .servers
                .iter()
                .filter(|(k, e)| *k != key && e.queued_at.is_none() && e.live())
                .filter(|(_, e)| !matches!(e.state(), ServerState::Stopping))
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            // 既に止めている途中のものがあれば、それが止まるのを待つ
            let stopping = self
                .servers
                .values()
                .any(|e| matches!(e.state(), ServerState::Stopping));
            if let Some(v) = victim
                && !stopping
            {
                self.stop(&v, StopReason::Limit);
            }
            (self.sink)(Event::State {
                id: self.servers.get(key).map_or(id, |e| e.id),
                kind: key.kind,
                state: ServerState::Queued,
                info: None,
            });
        } else {
            self.launch(key);
        }
    }

    fn launch(&mut self, key: &ServerKey) {
        // 最後の関門: プロセスを起こす直前にもう一度確かめる（どの経路から来ても）
        if !self.key_allowed(key) {
            if let Some(e) = self.servers.get_mut(key) {
                e.queued_at = None;
                e.idle_state = ServerState::Stopped(StopReason::Requested);
            }
            return;
        }
        self.next_id += 1;
        let id = self.next_id;
        let cfg = self.config.server(key.kind).clone();
        let spec = ServerSpec {
            kind: key.kind,
            root: key.root.clone(),
            candidates: cfg.candidates,
            search_dirs: search_dirs(
                self.path_var.as_deref(),
                self.home.as_deref(),
                key.root.as_deref(),
            ),
            home: self.home.clone(),
            env: cfg.env,
            initialization_options: cfg.initialization_options,
            settings: cfg.settings,
            request_timeout: self.config.request_timeout,
            init_timeout: self.config.init_timeout,
        };
        let client = Client::start(id, spec, self.sink.clone());
        if let Some(e) = self.servers.get_mut(key) {
            e.id = id;
            e.client = Some(client);
            e.queued_at = None;
        }
        // 開いている文書を全部送る
        let paths: Vec<PathBuf> = self
            .docs
            .iter()
            .filter(|(_, d)| d.key == *key)
            .map(|(p, _)| p.clone())
            .collect();
        for p in paths {
            self.sync_doc(&p);
        }
    }

    fn stop(&mut self, key: &ServerKey, reason: StopReason) {
        if let Some(e) = self.servers.get(key)
            && let Some(c) = &e.client
        {
            c.stop(reason);
        }
        for d in self.docs.values_mut().filter(|d| d.key == *key) {
            d.sent_to = None;
        }
    }

    /// 文書を今のサーバーへ送る（まだ送っていなければ `didOpen`）。
    fn sync_doc(&mut self, path: &Path) {
        let Some(doc) = self.docs.get(path) else {
            return;
        };
        let Some(e) = self.servers.get(&doc.key) else {
            return;
        };
        let Some(c) = &e.client else { return };
        if !matches!(c.state(), ServerState::Starting | ServerState::Ready) {
            return;
        }
        if doc.sent_to == Some(c.id()) || !self.is_allowed(&doc.scope) {
            return;
        }
        c.did_open(
            &doc.server_path,
            doc.language_id,
            doc.version,
            doc.text.clone(),
        );
        let id = c.id();
        if let Some(d) = self.docs.get_mut(path) {
            d.sent_to = Some(id);
        }
    }

    fn resync_all(&mut self) {
        let paths: Vec<PathBuf> = self.docs.keys().cloned().collect();
        for p in paths {
            self.sync_doc(&p);
        }
    }

    fn send_close(&self, doc: &Doc) {
        if let Some(e) = self.servers.get(&doc.key)
            && let Some(c) = &e.client
            && doc.sent_to == Some(c.id())
        {
            c.did_close(&doc.server_path);
        }
    }
}

/// 絶対パスで、`.`・`..` を含まない（部分ごとの前方一致で境界を判定してよい）。
fn is_plain_absolute(p: &Path) -> bool {
    use std::path::Component;
    p.is_absolute()
        && p.components().all(|c| {
            matches!(
                c,
                Component::RootDir | Component::Prefix(_) | Component::Normal(_)
            )
        })
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}
