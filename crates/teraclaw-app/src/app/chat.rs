//! C チャット: タブで複数の会話を開き、履歴の表示・依頼の送信・応答（Markdown）・道具の呼び出し・
//! 承認・取り消し・新しい会話を扱う。
//!
//! - 会話の中身はコアの [`Transcript`] が持つ（GUI 非依存。単体テストあり）。この画面は、その項目の
//!   列を GPUI の `list`（見えている分だけ描く。高さは項目ごと）で描く
//! - 通信はタブごとのスレッド（[`crate::chat_conn`]）が行い、出来事だけを受け取る
//! - 末尾を見ているときだけ末尾へ追従する（`FollowMode::Tail`）
//! - 実行中の経過時間は 1 秒に 1 回だけ描き直す。実行中でなければ時計を回さない

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use teraclaw_core::model::{ApprovalDecision, SessionId};
use teraclaw_core::project::Project;
use teraclaw_core::state::SessionState;
use teraclaw_core::transcript::{
    ApprovalContent, ApprovalStatus, ApprovalView, Change, Item, ItemBody, ToolCallView,
    ToolStatus, Transcript, one_line,
};
use teraclaw_core::ui_state::SavedTab;
use teraclaw_core::{Backend, LiveState, Timestamp};

use super::chrome::{TAB_H, TEXT, TEXT_SMALL, state_icon};
use super::settings::ChatSettings;
use super::{SetNewChatAgent, SetNewChatProject, StopTurn};
use crate::chat_conn::{self, ConnCommand, ConnHandle, ConnSpec, ConnState, ConnUpdate};

/// 長い道具の結果は、この文字数で切って出す（UI のスレッドで巨大な文字列を組まないため）。
const MAX_OUTPUT_CHARS: usize = 100_000;
/// 入力欄の高さ（行）の範囲。
const INPUT_MIN_ROWS: usize = 2;
const INPUT_MAX_ROWS: usize = 10;

/// 会話の画面から窓全体（[`super::workspace::Workspace`]）への知らせ。
#[derive(Clone, Debug)]
pub enum ChatEvent {
    /// 開いている会話の状態（承認待ち・実行中など）が変わった（一覧を組み直す）。
    LiveChanged,
    /// 新しい会話の ID が決まった（プロジェクトに割り当て、一覧を取り直す）。
    SessionCreated {
        session_id: SessionId,
        project: Option<String>,
    },
    /// タブの並び・選択が変わった（ui-state に保存する）。
    TabsChanged,
    PairWithGateway,
}

/// 会話のタブ1つ。
pub struct ChatTab {
    uid: u64,
    pub session_id: Option<SessionId>,
    pub title: Option<String>,
    pub project: Option<String>,
    agent: Option<String>,
    cwd: Option<PathBuf>,
    transcript: Transcript,
    conn: ConnHandle,
    conn_state: ConnState,
    /// 履歴を読み終えたか（新しい会話は最初から真）。
    history_loaded: bool,
    history_error: Option<String>,
    input: Entity<TextareaState>,
    list: ListState,
    expanded: HashSet<u64>,
    /// 送信中（gateway が受け取るまで）の文。入力欄はこれが届いてから消す。
    pending_send: Option<String>,
    /// 直近の失敗（送信・承認・取り消し）。
    notice: Option<SharedString>,
    /// 一覧から分かっている状態（接続していないときに印へ使う）。
    row_state: SessionState,
    auto_sent: bool,
    _tasks: Vec<Task<()>>,
}

impl ChatTab {
    fn live_key(&self) -> (SessionState, bool, bool, bool) {
        let now = Timestamp::now();
        (
            self.transcript.live().state,
            self.transcript.has_pending_approval(now),
            self.transcript.live().attached,
            self.transcript.is_running(),
        )
    }

    /// タブの印の状態。
    pub fn display_state(&self, now: Timestamp) -> SessionState {
        if self.transcript.has_pending_approval(now) {
            SessionState::AwaitingApproval
        } else if self.transcript.is_running() {
            SessionState::Running
        } else if self.transcript.live().attached {
            self.transcript.live().state
        } else {
            self.row_state
        }
    }

    fn display_title(&self) -> String {
        match (&self.title, &self.session_id) {
            (Some(t), _) if !t.trim().is_empty() => t.clone(),
            (_, Some(id)) => id.as_str().chars().take(8).collect(),
            (None, None) => "New Chat".into(),
            (Some(_), None) => "New Chat".into(),
        }
    }

    fn is_connected(&self) -> bool {
        self.conn_state == ConnState::Connected
    }
}

/// C チャットのパネル。
pub struct ChatPanel {
    backend: Option<Arc<dyn Backend>>,
    backend_kind: String,
    unavailable: Option<String>,
    gateway_status: crate::data::Conn,
    pub tabs: Vec<ChatTab>,
    pub active: Option<usize>,
    next_uid: u64,
    settings: ChatSettings,
    projects: Vec<Project>,
    agents: Vec<String>,
    focus: FocusHandle,
    tick: Option<Task<()>>,
    auto_abort: Option<Task<()>>,
    measure_scroll: Option<std::time::Instant>,
    frames: crate::stats::FrameStats,
    /// 窓が裏に回ったときに入力欄からフォーカスを外したか（前面に戻ったら戻す）。
    /// GPUI Kit の入力欄は、窓が裏でもフォーカスがあればカーソルの点滅で 0.5 秒ごとに描き直すため。
    refocus_input: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ChatEvent> for ChatPanel {}

impl ChatPanel {
    pub fn new(
        backend: Option<Arc<dyn Backend>>,
        unavailable: Option<String>,
        settings: ChatSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subs = vec![cx.observe_window_activation(window, |this, window, cx| {
            let Some(input) = this.active_tab().map(|t| t.input.clone()) else {
                return;
            };
            if window.is_window_active() {
                if std::mem::take(&mut this.refocus_input) {
                    input.update(cx, |s, cx| s.focus(window, cx));
                }
            } else if input.read(cx).focus_handle(cx).is_focused(window) {
                this.refocus_input = true;
                window.focus(&this.focus, cx);
            }
        })];
        let backend_kind = backend
            .as_ref()
            .map(|b| b.kind().to_owned())
            .unwrap_or_default();
        Self {
            backend,
            backend_kind,
            unavailable,
            gateway_status: crate::data::Conn::Connecting,
            tabs: Vec::new(),
            active: None,
            next_uid: 0,
            settings,
            projects: Vec::new(),
            agents: Vec::new(),
            focus: cx.focus_handle(),
            tick: None,
            auto_abort: None,
            measure_scroll: None,
            frames: crate::stats::FrameStats::default(),
            refocus_input: false,
            _subs: subs,
        }
    }

    pub fn has_backend(&self) -> bool {
        self.backend.is_some()
    }

    pub fn replace_gateway(
        &mut self,
        backend: Option<Arc<dyn Backend>>,
        reason: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.tabs.clear();
        self.active = None;
        self.agents.clear();
        self.backend_kind = backend
            .as_ref()
            .map(|b| b.kind().to_owned())
            .unwrap_or_default();
        self.backend = backend;
        self.unavailable = reason;
        self.gateway_status = crate::data::Conn::Connecting;
        cx.notify();
    }

    pub fn set_gateway_status(&mut self, status: &crate::data::Conn, cx: &mut Context<Self>) {
        if self.gateway_status != *status {
            self.gateway_status = status.clone();
            cx.notify();
        }
    }

    pub fn backend_kind(&self) -> &str {
        &self.backend_kind
    }

    pub fn set_projects(&mut self, projects: Vec<Project>) {
        self.projects = projects;
    }

    pub fn set_agents(&mut self, agents: Vec<String>, cx: &mut Context<Self>) {
        if self.agents != agents {
            self.agents = agents;
            cx.notify();
        }
    }

    /// 一覧から分かった状態と題名をタブに映す（接続していないタブの印と、題名の無いタブ）。
    pub fn sync_rows(
        &mut self,
        lookup: impl Fn(&SessionId) -> Option<(SessionState, Option<String>)>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for t in &mut self.tabs {
            let Some(id) = &t.session_id else { continue };
            if let Some((state, title)) = lookup(id) {
                if t.row_state != state {
                    t.row_state = state;
                    changed = true;
                }
                if let Some(title) = title
                    && t.title.as_deref() != Some(title.as_str())
                {
                    t.title = Some(title);
                    changed = true;
                }
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// 接続している会話の状態（一覧の状態より優先する）。
    pub fn live_states(&self) -> Vec<(SessionId, LiveState)> {
        let now = Timestamp::now();
        self.tabs
            .iter()
            .filter_map(|t| {
                let id = t.session_id.clone()?;
                let mut live = t.transcript.live().clone();
                if !live.attached && !t.transcript.is_running() {
                    return None;
                }
                // 承認待ちと実行中は、接続の状態にかかわらず出す（このアプリが知っている）
                live.state = t.display_state(now);
                live.attached = true;
                Some((id, live))
            })
            .collect()
    }

    /// 保存するタブ（ID の無い新しい会話は除く）。
    pub fn saved_tabs(&self) -> (Vec<SavedTab>, Option<usize>) {
        let mut out = Vec::new();
        let mut active = None;
        for (i, t) in self.tabs.iter().enumerate() {
            if let Some(id) = &t.session_id {
                if self.active == Some(i) {
                    active = Some(out.len());
                }
                out.push(SavedTab {
                    backend: self.backend_kind.clone(),
                    session_id: id.to_string(),
                    title: t.title.clone(),
                });
            }
        }
        (out, active)
    }

    /// 承認待ちの会話の数。
    pub fn pending_approvals(&self) -> usize {
        let now = Timestamp::now();
        self.tabs
            .iter()
            .filter(|t| t.transcript.has_pending_approval(now))
            .count()
    }

    pub fn tab_index_of(&self, id: &SessionId) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.session_id.as_ref() == Some(id))
    }

    fn active_tab(&self) -> Option<&ChatTab> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    fn active_tab_mut(&mut self) -> Option<&mut ChatTab> {
        self.active.and_then(|i| self.tabs.get_mut(i))
    }

    fn tab_mut(&mut self, uid: u64) -> Option<&mut ChatTab> {
        self.tabs.iter_mut().find(|t| t.uid == uid)
    }

    // ---- タブの作成・選択・閉じる ----

    /// 既存の会話を開く（開いていれば選ぶ）。`connect` が偽なら履歴だけ読む（復元）。
    #[allow(clippy::too_many_arguments)]
    pub fn open_session(
        &mut self,
        id: SessionId,
        title: Option<String>,
        project: Option<String>,
        cwd: Option<PathBuf>,
        row_state: SessionState,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self.tab_index_of(&id) {
            if activate {
                self.activate(i, window, cx);
            }
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let spec = ConnSpec {
            backend,
            session_id: Some(id.clone()),
            agent: None,
            cwd: cwd.clone(),
            title: None,
        };
        let tab = self.make_tab(spec, Some(id), title, project, cwd, row_state, window, cx);
        self.tabs.push(tab);
        if activate || self.active.is_none() {
            self.activate(self.tabs.len() - 1, window, cx);
        }
        cx.emit(ChatEvent::TabsChanged);
        cx.notify();
    }

    /// 新しい会話のタブを開く（送るまで接続しない）。
    pub fn new_chat(
        &mut self,
        project: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let cwd = self.folder_of(project.as_deref());
        let spec = ConnSpec {
            backend,
            session_id: None,
            agent: None,
            cwd: cwd.clone(),
            title: None,
        };
        let mut tab = self.make_tab(
            spec,
            None,
            None,
            project,
            cwd,
            SessionState::Idle,
            window,
            cx,
        );
        tab.history_loaded = true;
        self.tabs.push(tab);
        self.activate(self.tabs.len() - 1, window, cx);
        cx.notify();
    }

    fn folder_of(&self, project: Option<&str>) -> Option<PathBuf> {
        let name = project?;
        self.projects
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.folder.clone())
    }

    #[allow(clippy::too_many_arguments)]
    fn make_tab(
        &mut self,
        spec: ConnSpec,
        session_id: Option<SessionId>,
        title: Option<String>,
        project: Option<String>,
        cwd: Option<PathBuf>,
        row_state: SessionState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ChatTab {
        self.next_uid += 1;
        let uid = self.next_uid;
        let conn = chat_conn::start(spec);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(INPUT_MIN_ROWS, INPUT_MAX_ROWS)
                .placeholder("Ask the agent… (Return to send, Shift+Return for a new line)")
                .submit_on_enter(true)
        });
        let mut tasks = Vec::new();
        // 入力欄: Return で送る（日本語の変換中の Return は確定で、送らない）
        let sub = cx.subscribe_in(
            &input,
            window,
            move |this, state, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = ev {
                    if state.read(cx).is_composing() {
                        return;
                    }
                    this.send_from_input(uid, window, cx);
                }
            },
        );
        // 接続のスレッドからの知らせを受け取る
        let updates = conn.updates.clone();
        tasks.push(cx.spawn_in(window, async move |this, cx| {
            while let Ok(u) = updates.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_update(uid, u, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        let tab = ChatTab {
            uid,
            session_id,
            title,
            project,
            agent: None,
            cwd,
            transcript: Transcript::new(),
            conn,
            conn_state: ConnState::NotConnected,
            history_loaded: false,
            history_error: None,
            input,
            list,
            expanded: HashSet::new(),
            pending_send: None,
            notice: None,
            row_state,
            auto_sent: false,
            _tasks: tasks,
        };
        // 購読は Task ではないので、入力欄の寿命に合わせて切り離す
        sub.detach();
        if let Some(d) = self.settings.draft.clone() {
            tab.input.update(cx, |s, cx| s.set_value(d, window, cx));
        }
        tab
    }

    pub fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        let changed = self.active != Some(i);
        self.active = Some(i);
        if let Some(t) = self.tabs.get(i) {
            // 表示したら接続する（復元したタブは履歴だけ読んである）
            if t.session_id.is_some() {
                t.conn.send(ConnCommand::Connect);
            }
            let input = t.input.clone();
            if window.is_window_active() {
                input.update(cx, |s, cx| s.focus(window, cx));
            } else {
                // 裏の窓で入力欄にフォーカスを置くと点滅で描き直し続けるので、前面に来たときに置く
                self.refocus_input = true;
            }
        }
        self.ensure_tick(cx);
        if changed {
            cx.emit(ChatEvent::TabsChanged);
        }
        cx.notify();
    }

    /// タブを閉じる。承認待ちなら確認を出す（閉じると gateway が拒否するため）。
    pub fn request_close(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(i) else { return };
        if t.transcript.has_pending_approval(Timestamp::now()) {
            let title = t.display_title();
            let this = cx.entity().downgrade();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let this = this.clone();
                alert
                    .title("Close this chat?")
                    .description(format!(
                        "“{title}” is waiting for approval. Closing the tab disconnects it, and the gateway denies the pending request."
                    ))
                    .ok_text("Close Tab")
                    .cancel_text("Cancel")
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        let _ = this.update(cx, |p, cx| p.close_tab(i, window, cx));
                        true
                    })
            });
            return;
        }
        self.close_tab(i, window, cx);
    }

    fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        // 落とすとスレッドが接続を閉じる（実行中の依頼は止めない）
        self.tabs.remove(i);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(a) if a > i => Some(a - 1),
            Some(a) if a == i => Some(i.min(self.tabs.len() - 1)),
            other => other,
        };
        if let Some(a) = self.active {
            self.activate(a, window, cx);
        }
        cx.emit(ChatEvent::TabsChanged);
        cx.emit(ChatEvent::LiveChanged);
        cx.notify();
    }

    /// 選択中のタブを閉じる（タブが無ければ `false`）。
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.active {
            Some(i) => {
                self.request_close(i, window, cx);
                true
            }
            None => false,
        }
    }

    /// 承認待ちのカードへ移る（`id` を指定しなければ、最初に見つかったもの）。
    pub fn jump_to_approval(
        &mut self,
        id: Option<&SessionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = Timestamp::now();
        let found = self.tabs.iter().enumerate().find_map(|(i, t)| {
            if id.is_some_and(|id| t.session_id.as_ref() != Some(id)) {
                return None;
            }
            t.transcript.first_pending_approval(now).map(|ix| (i, ix))
        });
        let Some((i, ix)) = found else {
            return false;
        };
        self.activate(i, window, cx);
        if let Some(t) = self.tabs.get(i) {
            t.list.scroll_to_reveal_item(ix);
        }
        cx.notify();
        true
    }

    // ---- 送信・承認・取り消し ----

    fn send_from_input(&mut self, uid: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tab_mut(uid) else { return };
        let text = t.input.read(cx).value().to_string();
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        if t.transcript.is_running() || t.pending_send.is_some() {
            // 実行中に送ると、gateway は実行中のターンに差し込む（ステアリング）。誤って差し込まない
            t.notice = Some("A turn is running. Wait for it to finish, or press Stop.".into());
            cx.notify();
            return;
        }
        t.pending_send = Some(text.clone());
        t.notice = None;
        t.conn.send(ConnCommand::Send(text));
        let _ = window;
        cx.notify();
    }

    fn send_text(&mut self, uid: u64, text: String, cx: &mut Context<Self>) {
        let Some(t) = self.tab_mut(uid) else { return };
        if t.transcript.is_running() || t.pending_send.is_some() {
            return;
        }
        t.pending_send = Some(text.clone());
        t.conn.send(ConnCommand::Send(text));
        cx.notify();
    }

    fn answer(
        &mut self,
        uid: u64,
        request_id: String,
        decision: ApprovalDecision,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.tab_mut(uid) else { return };
        t.conn.send(ConnCommand::Answer {
            request_id,
            decision,
        });
        cx.notify();
    }

    fn stop(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some(t) = self.tab_mut(uid) else { return };
        if t.transcript.is_running() {
            t.conn.send(ConnCommand::Abort);
            t.notice = Some("Stopping…".into());
            cx.notify();
        }
    }

    fn on_stop(&mut self, _: &StopTurn, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(uid) = self.active_tab().map(|t| t.uid) {
            self.stop(uid, cx);
        }
    }

    fn on_set_project(
        &mut self,
        a: &SetNewChatProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.folder_of(a.project.as_deref());
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(t) = self.active_tab_mut() else {
            return;
        };
        if t.session_id.is_some() || t.pending_send.is_some() {
            return;
        }
        t.project = a.project.clone();
        t.cwd = folder.clone();
        // まだ接続していないので、接続の指定を作り直す
        let agent = t.agent.clone();
        t.conn = chat_conn::start(ConnSpec {
            backend,
            session_id: None,
            agent,
            cwd: folder,
            title: None,
        });
        self.rewire_updates(window, cx);
        cx.notify();
    }

    fn on_set_agent(&mut self, a: &SetNewChatAgent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(t) = self.active_tab_mut() else {
            return;
        };
        if t.session_id.is_some() || t.pending_send.is_some() {
            return;
        }
        t.agent = Some(a.agent.clone());
        let cwd = t.cwd.clone();
        t.conn = chat_conn::start(ConnSpec {
            backend,
            session_id: None,
            agent: Some(a.agent.clone()),
            cwd,
            title: None,
        });
        self.rewire_updates(window, cx);
        cx.notify();
    }

    /// 選択中のタブの接続を作り直したので、知らせの受け取りを繋ぎ直す。
    fn rewire_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.active_tab_mut() else {
            return;
        };
        let uid = t.uid;
        let updates = t.conn.updates.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            while let Ok(u) = updates.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_update(uid, u, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        if let Some(t) = self.active_tab_mut() {
            t._tasks.clear();
            t._tasks.push(task);
        }
    }

    // ---- 接続のスレッドからの知らせ ----

    fn on_update(&mut self, uid: u64, u: ConnUpdate, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_update(uid, u, window, cx);
    }

    fn splice(list: &ListState, change: Change) {
        let (range, count) = change.splice();
        list.splice(range, count);
    }

    fn apply_update(
        &mut self,
        uid: u64,
        u: ConnUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Timestamp::now();
        let log = self.settings.log_frames;
        let auto_approve = self.settings.auto_approve;
        let abort_after = self.settings.abort_after;
        let expand = self.settings.expand_tools;
        let scroll = self.settings.scroll.clone();
        let Some(i) = self.tabs.iter().position(|t| t.uid == uid) else {
            return;
        };
        let mut emit_created = None;
        let mut start_abort_timer = false;
        let mut auto_answer = None;
        let before;
        {
            let Some(t) = self.tabs.get_mut(i) else {
                return;
            };
            before = t.live_key();
            match u {
                ConnUpdate::Event(ev) => {
                    if log {
                        eprintln!("TERACLAW_FRAME {}", event_kind(&ev));
                    }
                    if let teraclaw_core::BackendEvent::RequestSent { content } = &ev {
                        let sent = t.pending_send.take();
                        let current = t.input.read(cx).value().trim().to_owned();
                        if sent.as_deref() == Some(content.as_str()) && current == *content {
                            t.input.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        start_abort_timer = abort_after.is_some();
                    }
                    if let teraclaw_core::BackendEvent::ApprovalRequested(r) = &ev
                        && let Some(d) = auto_approve
                    {
                        auto_answer = Some((r.request_id.clone(), d));
                    }
                    if let Some(change) = t.transcript.apply(&ev, now) {
                        if expand {
                            for it in t.transcript.items().get(change.from..).unwrap_or(&[]) {
                                if matches!(it.body, ItemBody::Tool(_)) {
                                    t.expanded.insert(it.id);
                                }
                            }
                        }
                        Self::splice(&t.list, change);
                    }
                    if !t.transcript.is_running() {
                        t.notice = None;
                    }
                }
                ConnUpdate::History { items, running } => {
                    let change = t.transcript.load_history(&items);
                    if running == Some(true) {
                        t.transcript.mark_running_elsewhere(now);
                    }
                    t.history_loaded = true;
                    t.history_error = None;
                    if expand {
                        for it in t.transcript.items() {
                            if matches!(it.body, ItemBody::Tool(_)) {
                                t.expanded.insert(it.id);
                            }
                        }
                    }
                    let _ = change;
                    t.list.reset(t.transcript.len());
                    t.list.set_follow_mode(FollowMode::Tail);
                    match scroll.as_deref() {
                        Some("top") => t.list.scroll_to(ListOffset::default()),
                        Some("approval") => {
                            if let Some(ix) = t.transcript.first_pending_approval(now) {
                                t.list.scroll_to_reveal_item(ix);
                            }
                        }
                        _ => t.list.scroll_to_end(),
                    }
                }
                ConnUpdate::HistoryFailed(e) => {
                    t.history_loaded = true;
                    t.history_error = Some(e);
                }
                ConnUpdate::State(s) => {
                    let attached = s == ConnState::Connected;
                    t.conn_state = s;
                    t.transcript.set_attached(attached);
                }
                ConnUpdate::SessionStarted { session_id, title } => {
                    t.session_id = Some(session_id.clone());
                    if t.title.is_none() {
                        t.title = title;
                    }
                    emit_created = Some((session_id, t.project.clone()));
                }
                ConnUpdate::Renamed(r) => {
                    if let Err(e) = r {
                        t.notice = Some(
                            format!("Could not rename the session on the gateway: {e}").into(),
                        );
                    }
                }
                ConnUpdate::SendFailed { text, error } => {
                    t.pending_send = None;
                    t.notice = Some(format!("Not sent: {error}").into());
                    let current = t.input.read(cx).value().to_string();
                    if current.trim().is_empty() {
                        t.input.update(cx, |s, cx| s.set_value(text, window, cx));
                    }
                }
                ConnUpdate::ActionFailed(e) => {
                    t.notice = Some(e.into());
                }
                ConnUpdate::ElsewhereFinished => {
                    t.transcript.clear_running_elsewhere();
                }
            }
            if t.live_key() != before {
                cx.emit(ChatEvent::LiveChanged);
            }
        }
        if let Some((session_id, project)) = emit_created {
            cx.emit(ChatEvent::SessionCreated {
                session_id,
                project,
            });
            cx.emit(ChatEvent::TabsChanged);
        }
        if let Some((request_id, d)) = auto_answer {
            self.answer(uid, request_id, d, cx);
        }
        if start_abort_timer && let Some(secs) = abort_after {
            self.auto_abort = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(secs.max(0.0)))
                    .await;
                let _ = this.update(cx, |this, cx| this.stop(uid, cx));
            }));
        }
        self.ensure_tick(cx);
        self.maybe_auto_send(uid, cx);
        cx.notify();
    }

    /// `TERACLAW_UI_SEND` の自動送信（選んだタブで、履歴を読み終えた後に 1 回だけ）。
    fn maybe_auto_send(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some(text) = self.settings.send.clone() else {
            return;
        };
        let active_uid = self.active_tab().map(|t| t.uid);
        let Some(t) = self.tab_mut(uid) else { return };
        if Some(uid) != active_uid || t.auto_sent || !t.history_loaded {
            return;
        }
        if t.session_id.is_some() && !t.is_connected() {
            return;
        }
        t.auto_sent = true;
        self.send_text(uid, text, cx);
    }

    /// 新しい会話のタブを開いた直後に自動送信する（接続を待たない）。
    pub fn kick_auto_send(&mut self, cx: &mut Context<Self>) {
        if let Some(uid) = self.active_tab().map(|t| t.uid) {
            self.maybe_auto_send(uid, cx);
        }
    }

    /// 実行中なら 1 秒ごとに描き直す（経過時間・承認の残り時間）。実行中でなければ止める。
    fn ensure_tick(&mut self, cx: &mut Context<Self>) {
        let busy = self
            .active_tab()
            .is_some_and(|t| t.transcript.is_running() || t.pending_send.is_some());
        if !busy {
            self.tick = None;
            return;
        }
        if self.tick.is_some() {
            return;
        }
        self.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = this
                    .update(cx, |this, cx| {
                        let busy = this
                            .active_tab()
                            .is_some_and(|t| t.transcript.is_running() || t.pending_send.is_some());
                        if busy {
                            cx.notify();
                        } else {
                            this.tick = None;
                        }
                        busy
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }

    /// 会話の自動スクロールの計測を始める（`TERACLAW_UI_CHAT_AUTOSCROLL`）。
    pub fn start_scroll_measure(&mut self, cx: &mut Context<Self>) {
        self.measure_scroll = Some(std::time::Instant::now());
        self.frames = crate::stats::FrameStats::default();
        if let Some(t) = self.active_tab() {
            t.list.set_follow_mode(FollowMode::Normal);
        }
        cx.notify();
    }

    /// 自動スクロールの1フレーム分（render から呼ぶ）。終わったら `false`。
    pub fn scroll_measure_frame(&mut self, run_secs: f64, window: &mut Window) -> bool {
        let Some(started) = self.measure_scroll else {
            return false;
        };
        let now = std::time::Instant::now();
        self.frames.tick(now);
        let elapsed = now.duration_since(started).as_secs_f64();
        if elapsed >= run_secs {
            match self.frames.summary() {
                Some(s) => eprintln!("{}", s.line("frames mode=chat")),
                None => eprintln!("TERACLAW_STAT frames mode=chat frames=0"),
            }
            eprintln!(
                "TERACLAW_STAT activity_end mode=chat elapsed_s={elapsed:.2} window_active={}",
                window.is_window_active()
            );
            self.measure_scroll = None;
            return false;
        }
        if let Some(t) = self.active_tab() {
            // 1,500 px/秒。項目の高さはまちまちなので、相対の量でスクロールする（端で折り返す）
            let dir = if ((elapsed / 6.0) as u64).is_multiple_of(2) {
                -1.0
            } else {
                1.0
            };
            t.list.scroll_by(px((dir * 25.0) as f32));
        }
        window.request_animation_frame();
        true
    }

    // ---- 描画 ----

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let now = Timestamp::now();
        let mut bar = h_flex()
            .h(px(TAB_H))
            .flex_none()
            .w_full()
            .bg(t.tab_bar)
            .border_b_1()
            .border_color(t.border)
            .overflow_hidden();
        for (i, tab) in self.tabs.iter().enumerate() {
            let active = self.active == Some(i);
            let state = tab.display_state(now);
            bar = bar.child(
                h_flex()
                    .id(("chat-tab", tab.uid))
                    .h_full()
                    .min_w(px(56.))
                    .max_w(px(200.))
                    .flex_shrink(1.0)
                    .pl_2()
                    .pr_1()
                    .gap_1()
                    .items_center()
                    .border_r_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .text_size(px(TEXT_SMALL + 1.0))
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
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.activate(i, window, cx);
                    }))
                    .child(state_icon(state, 10.0, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(tab.display_title()),
                    )
                    .child(
                        div()
                            .id(("chat-tab-close", tab.uid))
                            .flex_none()
                            .p_0p5()
                            .rounded_sm()
                            .hover(|s| s.bg(t.muted))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.request_close(i, window, cx);
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(10.))
                                    .text_color(t.muted_foreground),
                            ),
                    ),
            );
        }
        bar.child(
            div()
                .id("chat-new")
                .flex_none()
                .h_full()
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|s| s.bg(t.list_hover))
                .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                    window.dispatch_action(Box::new(super::NewChat), cx);
                }))
                .child(
                    svg()
                        .path("icons/plus.svg")
                        .size(px(13.))
                        .text_color(t.muted_foreground),
                ),
        )
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let offer_pairing = self.gateway_status.offer_pairing();
        let (title, note) = match &self.unavailable {
            _ if offer_pairing => (self.gateway_status.label(), self.gateway_status.detail().unwrap_or_default()),
            Some(reason) => ("Chat is unavailable", reason.clone()),
            None => (
                "No chat open",
                "Double-click a session (or select it and press Return) to open it. Press ⌘N for a new chat.".to_owned(),
            ),
        };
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
                    .opacity(0.8)
                    .text_center()
                    .child(note),
            )
            .children(offer_pairing.then(|| {
                Button::new("chat-pair-gateway")
                    .label("Pair with Gateway…")
                    .primary()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::PairWithGateway)))
            }))
    }

    fn render_header(&self, tab: &ChatTab, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let fresh = tab.session_id.is_none() && tab.pending_send.is_none();
        let project_label = tab.project.clone().unwrap_or_else(|| "Unassigned".into());
        let agent_label = tab
            .agent
            .clone()
            .or_else(|| self.agents.first().cloned())
            .unwrap_or_else(|| "default agent".into());
        let conn = match &tab.conn_state {
            ConnState::Reconnecting { retry_in, .. } => {
                format!("Reconnecting in {retry_in}s…")
            }
            other => other.label().to_owned(),
        };
        let picker = |id: &'static str, label: String, enabled: bool| {
            h_flex()
                .id(id)
                .gap_0p5()
                .items_center()
                .px_1()
                .rounded_sm()
                .when(enabled, |d| {
                    d.cursor_pointer().hover(|s| s.bg(t.list_hover))
                })
                .child(div().text_color(t.foreground).child(label))
                .when(enabled, |d| {
                    d.child(
                        svg()
                            .path("icons/chevron-down.svg")
                            .size(px(10.))
                            .text_color(t.muted_foreground),
                    )
                })
        };
        let projects = self.projects.clone();
        let current = tab.project.clone();
        let agents = self.agents.clone();
        let current_agent = tab.agent.clone();
        h_flex()
            .flex_none()
            .h(px(26.))
            .px_2()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(t.border.opacity(0.6))
            .text_size(px(TEXT_SMALL))
            .text_color(t.muted_foreground)
            .child(
                svg()
                    .path("icons/folder.svg")
                    .size(px(11.))
                    .text_color(t.muted_foreground),
            )
            .child(
                picker("chat-project", project_label, fresh).when(fresh, |d| {
                    d.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, ev: &MouseDownEvent, window, cx| {
                            let mut m = NativeMenu::new();
                            for p in &projects {
                                m = m.menu_with_check(
                                    p.name.clone(),
                                    current.as_deref() == Some(p.name.as_str()),
                                    Box::new(SetNewChatProject {
                                        project: Some(p.name.clone()),
                                    }),
                                );
                            }
                            m = m.separator().menu_with_check(
                                "Unassigned",
                                current.is_none(),
                                Box::new(SetNewChatProject { project: None }),
                            );
                            m.show(ev.position, window, cx);
                        }),
                    )
                }),
            )
            .when(self.agents.len() > 1 || tab.agent.is_some(), |d| {
                d.child(div().child("·")).child(
                    picker("chat-agent", agent_label, fresh && self.agents.len() > 1).when(
                        fresh && self.agents.len() > 1,
                        |d| {
                            d.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, ev: &MouseDownEvent, window, cx| {
                                    let mut m = NativeMenu::new();
                                    for (k, a) in agents.iter().enumerate() {
                                        let checked = current_agent
                                            .as_deref()
                                            .map_or(k == 0, |c| c == a.as_str());
                                        m = m.menu_with_check(
                                            a.clone(),
                                            checked,
                                            Box::new(SetNewChatAgent { agent: a.clone() }),
                                        );
                                    }
                                    m.show(ev.position, window, cx);
                                }),
                            )
                        },
                    ),
                )
            })
            .child(div().flex_1())
            .child(div().flex_none().child(conn))
    }

    fn render_body(&self, tab: &ChatTab, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        if !tab.history_loaded {
            return centered("Loading history…", &t).into_any_element();
        }
        if let Some(e) = &tab.history_error {
            let uid = tab.uid;
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .px_4()
                .text_size(px(TEXT_SMALL))
                .text_color(t.danger)
                .child(format!("Could not load the history: {e}"))
                .child(
                    Button::new("retry-history")
                        .label("Retry")
                        .small()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                            if let Some(t) = this.tab_mut(uid) {
                                t.history_loaded = false;
                                t.conn.send(ConnCommand::Reload);
                            }
                        })),
                )
                .into_any_element();
        }
        if tab.transcript.is_empty() {
            let msg = match &tab.project {
                Some(p) => format!("New chat in “{p}”. Type a request below."),
                None => "New chat. Type a request below.".into(),
            };
            return centered(&msg, &t).into_any_element();
        }
        let list_state = tab.list.clone();
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                list(
                    tab.list.clone(),
                    cx.processor(|this, ix: usize, window, cx| this.render_item(ix, window, cx)),
                )
                .size_full(),
            )
            .vertical_scrollbar(&list_state)
            .into_any_element()
    }

    fn render_item(
        &mut self,
        ix: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(tab) = self.active_tab() else {
            return div().into_any_element();
        };
        let Some(item) = tab.transcript.items().get(ix).cloned() else {
            return div().into_any_element();
        };
        let uid = tab.uid;
        let expanded = tab.expanded.contains(&item.id);
        let can_answer = tab.is_connected();
        let t = cx.theme().clone();
        let body: AnyElement = match &item.body {
            ItemBody::User { text, time_label } => v_flex()
                .w_full()
                .px_2p5()
                .py_1p5()
                .gap_0p5()
                .rounded_md()
                .bg(t.muted)
                .border_1()
                .border_color(t.border.opacity(0.6))
                .child(
                    h_flex()
                        .gap_1()
                        .text_size(px(TEXT_SMALL))
                        .text_color(t.muted_foreground)
                        .child("You")
                        .when_some(time_label.clone(), |d, l| d.child(div().child(l))),
                )
                .child(div().text_size(px(TEXT)).child(text.clone()))
                .into_any_element(),
            ItemBody::Assistant { text, .. } => self.render_markdown(uid, &item, text, cx),
            ItemBody::Thinking { text, .. } => div()
                .text_size(px(TEXT_SMALL))
                .italic()
                .text_color(t.muted_foreground)
                .child(format!("Thinking: {}", one_line(text, 400)))
                .into_any_element(),
            ItemBody::Tool(tool) => self.render_tool(uid, ix, &item, tool, expanded, cx),
            ItemBody::Approval(a) => self.render_approval(uid, &item, a, can_answer, cx),
            ItemBody::Error { code, message } => h_flex()
                .gap_1p5()
                .items_start()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(t.danger.opacity(0.6))
                .text_size(px(TEXT_SMALL + 1.0))
                .child(state_icon(SessionState::Error, 12.0, cx))
                .child(div().flex_1().min_w_0().child(match code {
                    Some(c) => format!("Error ({c}): {message}"),
                    None => format!("Error: {message}"),
                }))
                .into_any_element(),
            ItemBody::Stopped => h_flex()
                .gap_1p5()
                .items_center()
                .text_size(px(TEXT_SMALL))
                .text_color(t.muted_foreground)
                .child(state_icon(SessionState::Aborted, 10.0, cx))
                .child("Stopped")
                .into_any_element(),
            ItemBody::Notice { text } => div()
                .text_size(px(TEXT_SMALL))
                .italic()
                .text_color(t.muted_foreground)
                .child(text.clone())
                .into_any_element(),
        };
        div()
            .id(("chat-item", item.id))
            .w_full()
            .px_3()
            .py_1()
            .child(body)
            .into_any_element()
    }

    fn render_markdown(
        &self,
        uid: u64,
        item: &Item,
        text: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = cx.theme().clone();
        let id = SharedString::from(format!("md-{uid}-{}", item.id));
        div()
            .w_full()
            .text_size(px(TEXT))
            .child(
                TextView::markdown(id, SharedString::from(text.to_owned()))
                    .selectable(true)
                    .code_block_actions(move |code_block, _, _| {
                        let code = code_block.code();
                        let key = hash_str(&code);
                        Button::new(SharedString::from(format!("copy-{key:x}")))
                            .icon(Icon::new(IconName::Copy))
                            .ghost()
                            .xsmall()
                            .tooltip("Copy")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                            })
                    }),
            )
            .text_color(t.foreground)
            .into_any_element()
    }

    fn render_tool(
        &self,
        uid: u64,
        ix: usize,
        item: &Item,
        tool: &ToolCallView,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = cx.theme().clone();
        let id = item.id;
        let (icon, color) = match tool.status {
            ToolStatus::Running => ("icons/loader-circle.svg", t.info),
            ToolStatus::Done => ("icons/check.svg", t.success),
            ToolStatus::Failed | ToolStatus::NotExecuted => ("icons/close.svg", t.danger),
            ToolStatus::Cancelled => ("icons/square.svg", t.muted_foreground),
            ToolStatus::NoResult => ("icons/square-terminal.svg", t.muted_foreground),
        };
        let summary = tool.summary();
        let header = h_flex()
            .id(("tool-head", id))
            .w_full()
            .gap_1p5()
            .items_center()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(t.list_hover))
            .text_size(px(TEXT_SMALL + 1.0))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(tab) = this.tabs.iter_mut().find(|t| t.uid == uid) {
                    if !tab.expanded.remove(&id) {
                        tab.expanded.insert(id);
                    }
                    tab.list.splice(ix..ix + 1, 1);
                    cx.notify();
                }
            }))
            .child(
                svg()
                    .path(if expanded {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    })
                    .size(px(11.))
                    .text_color(t.muted_foreground),
            )
            .child(svg().path(icon).size(px(12.)).text_color(color))
            .child(
                div()
                    .flex_none()
                    .font_family(t.mono_font_family.clone())
                    .text_color(t.foreground)
                    .child(tool.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(t.mono_font_family.clone())
                    .text_color(t.muted_foreground)
                    .child(summary),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.muted_foreground)
                    .child(tool.status.label()),
            );
        let mut card = v_flex()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(t.border.opacity(0.7))
            .child(header);
        if expanded {
            let args = tool.args_text();
            let output = tool.output.clone();
            let mono = t.mono_font_family.clone();
            card = card.child(
                v_flex()
                    .px_2()
                    .pb_2()
                    .gap_1()
                    .text_size(px(TEXT_SMALL))
                    .child(div().text_color(t.muted_foreground).child("Arguments"))
                    .child(
                        div()
                            .w_full()
                            .p_1p5()
                            .rounded_sm()
                            .bg(t.muted)
                            .font_family(mono.clone())
                            .child(if args.is_empty() {
                                "(none)".to_owned()
                            } else {
                                args
                            }),
                    )
                    .child(div().text_color(t.muted_foreground).child("Result"))
                    .child(
                        div()
                            .id(("tool-out", id))
                            .w_full()
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .p_1p5()
                            .rounded_sm()
                            .bg(t.muted)
                            .font_family(mono)
                            .child(match output {
                                Some(o) => truncate_output(&o),
                                None if tool.status == ToolStatus::Running => "(running…)".into(),
                                None => "(no result)".into(),
                            }),
                    ),
            );
        }
        card.into_any_element()
    }

    fn render_approval(
        &self,
        uid: u64,
        item: &Item,
        a: &ApprovalView,
        connected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = cx.theme().clone();
        let now = Timestamp::now();
        let status = a.status_at(now);
        let pending = status == ApprovalStatus::Pending;
        let req = a.request.clone();
        let remaining = a
            .remaining_secs(now)
            .map(|s| format!("{}:{:02}", s / 60, s % 60));
        let mut card = v_flex()
            .id(("approval", item.id))
            .w_full()
            .p_2()
            .gap_1p5()
            .rounded_md()
            .border_1()
            .border_color(if pending { t.warning } else { t.border })
            .bg(if pending {
                t.warning.opacity(0.08)
            } else {
                t.background
            })
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .text_size(px(TEXT))
                    .child(state_icon(
                        match status {
                            ApprovalStatus::Pending => SessionState::AwaitingApproval,
                            ApprovalStatus::Approved | ApprovalStatus::AlwaysAllowed => {
                                SessionState::Completed
                            }
                            ApprovalStatus::Denied | ApprovalStatus::TimedOut => {
                                SessionState::Error
                            }
                            ApprovalStatus::Cancelled => SessionState::Aborted,
                        },
                        13.0,
                        cx,
                    ))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(if pending {
                        "Needs Approval"
                    } else {
                        status.label()
                    }))
                    .child(
                        div()
                            .font_family(t.mono_font_family.clone())
                            .text_color(t.muted_foreground)
                            .child(req.tool.clone()),
                    )
                    .child(div().flex_1())
                    .when_some(remaining.filter(|_| pending), |d, r| {
                        d.child(
                            div()
                                .text_size(px(TEXT_SMALL))
                                .text_color(t.muted_foreground)
                                .child(format!("Denied automatically in {r}")),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.muted_foreground)
                    .child("The agent wants to run this tool with:"),
            )
            .child(approval_arguments(item.id, &a.content(), &t));
        if pending {
            let rid = req.request_id.clone();
            let (r1, r2, r3) = (rid.clone(), rid.clone(), rid);
            card = card.child(
                h_flex()
                    .gap_1p5()
                    .child(
                        Button::new(("approve", item.id))
                            .label("Approve")
                            .primary()
                            .small()
                            .disabled(!connected)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.answer(uid, r1.clone(), ApprovalDecision::Approve, cx);
                            })),
                    )
                    .child(
                        Button::new(("always", item.id))
                            .label("Always Allow")
                            .outline()
                            .small()
                            .disabled(!connected)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.answer(uid, r2.clone(), ApprovalDecision::ApproveAlways, cx);
                            })),
                    )
                    .child(
                        Button::new(("deny", item.id))
                            .label("Deny")
                            .danger()
                            .small()
                            .disabled(!connected)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.answer(uid, r3.clone(), ApprovalDecision::Deny, cx);
                            })),
                    )
                    .when(!connected, |d| {
                        d.child(
                            div()
                                .text_size(px(TEXT_SMALL))
                                .text_color(t.muted_foreground)
                                .child("Not connected — cannot answer from here"),
                        )
                    }),
            );
        }
        card.into_any_element()
    }

    fn render_composer(&self, tab: &ChatTab, cx: &mut Context<Self>) -> Div {
        let t = cx.theme().clone();
        let now = Timestamp::now();
        let running = tab.transcript.is_running();
        let sending = tab.pending_send.is_some();
        let uid = tab.uid;
        let mut col = v_flex().flex_none().w_full().px_2().pb_2().pt_1().gap_1();
        if running || sending {
            let secs = tab
                .transcript
                .turn()
                .map(|turn| (now.unix_micros() - turn.started_at.unix_micros()).max(0) / 1_000_000)
                .unwrap_or(0);
            let elsewhere = tab.transcript.turn().is_some_and(|x| x.elsewhere);
            let waiting = tab.transcript.has_pending_approval(now);
            let label = if sending && !running {
                "Sending…".to_owned()
            } else if waiting {
                format!("Waiting for approval… {}", elapsed(secs))
            } else if elsewhere {
                format!("Running in another connection… {}", elapsed(secs))
            } else {
                format!("Working… {}", elapsed(secs))
            };
            col = col.child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.muted_foreground)
                    .child(state_icon(
                        if waiting {
                            SessionState::AwaitingApproval
                        } else {
                            SessionState::Running
                        },
                        10.0,
                        cx,
                    ))
                    .child(label),
            );
        }
        if let Some(n) = &tab.notice {
            col = col.child(
                div()
                    .text_size(px(TEXT_SMALL))
                    .text_color(t.danger)
                    .child(n.clone()),
            );
        }
        let button = if running {
            Button::new(("stop", uid))
                .icon(Icon::new(IconName::Square))
                .label("Stop")
                .danger()
                .small()
                .tooltip("Stop (⌘.)")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop(uid, cx)))
        } else {
            Button::new(("send", uid))
                .icon(Icon::new(IconName::ArrowUp))
                .label("Send")
                .primary()
                .small()
                .disabled(sending || self.backend.is_none())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.send_from_input(uid, window, cx)
                }))
        };
        col.child(
            h_flex()
                .gap_1p5()
                .items_end()
                .child(div().flex_1().min_w_0().child(Textarea::new(&tab.input)))
                .child(button),
        )
    }
}

fn centered(msg: &str, t: &gpui_kit::component::theme::Theme) -> Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .px_4()
        .text_size(px(TEXT_SMALL + 1.0))
        .text_color(t.muted_foreground)
        .child(msg.to_owned())
}

/// 承認カードの引数の欄の最大の高さ（超えたら欄の中でスクロールする）。
const APPROVAL_ARGS_MAX_H: f32 = 320.0;

/// 承認カードの引数の欄。全文があれば項目ごとに全文を等幅で折り返して出し、無ければ（古い
/// gateway）要約と「切られている」警告を出す。
fn approval_arguments(
    id: u64,
    content: &ApprovalContent,
    t: &gpui_kit::component::theme::Theme,
) -> Div {
    let mono = t.mono_font_family.clone();
    let block = |text: String| {
        div()
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .font_family(mono.clone())
            .text_size(px(TEXT_SMALL + 1.0))
            .text_color(t.foreground)
            .child(text)
    };
    let note = |text: &'static str, warn: bool| {
        div()
            .text_size(px(TEXT_SMALL))
            .text_color(if warn { t.warning } else { t.muted_foreground })
            .child(text)
    };
    let mut col = v_flex().w_full().gap_1();
    match content {
        ApprovalContent::Full {
            rows,
            truncated,
            redacted,
        } => {
            let mut body = v_flex().w_full().gap_1p5();
            if rows.is_empty() {
                body = body.child(block("(no arguments)".to_owned()));
            }
            for row in rows {
                let mut entry = v_flex().w_full().gap_0p5();
                if let Some(k) = &row.key {
                    entry = entry.child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(TEXT_SMALL))
                            .text_color(t.muted_foreground)
                            .child(k.clone()),
                    );
                }
                body = body.child(entry.child(block(row.value.clone())));
            }
            col = col.child(
                div()
                    .id(("approval-args", id))
                    .w_full()
                    .max_h(px(APPROVAL_ARGS_MAX_H))
                    .overflow_y_scroll()
                    .p_1p5()
                    .rounded_sm()
                    .bg(t.muted)
                    .child(body),
            );
            if *truncated {
                col = col.child(note(
                    "The arguments exceed the gateway's size limit, so it cut them (cut values end with “…”). What runs is longer than shown.",
                    true,
                ));
            }
            if *redacted {
                col = col.child(note(
                    "Values of secret-looking keys are hidden by the gateway ([redacted]).",
                    false,
                ));
            }
        }
        ApprovalContent::Summary { text, shortened } => {
            col = col.child(div().w_full().p_1p5().rounded_sm().bg(t.muted).child(block(
                if text.is_empty() {
                    "(no arguments)".to_owned()
                } else {
                    text.clone()
                },
            )));
            // 古い ZeroClaw は承認の要求に引数の要約だけを送り、80 字を超える値を「…」で切る（秘密らしい
            // 値は [redacted] にする）。全文はこの時点では届かないので、切られていることをはっきり示す
            if *shortened {
                col = col.child(note(
                    "The gateway shortened this summary (long values end with “…”). The full arguments are not sent before approval.",
                    true,
                ));
            }
        }
    }
    col
}

fn elapsed(secs: i64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

fn truncate_output(s: &str) -> String {
    match s.char_indices().nth(MAX_OUTPUT_CHARS) {
        Some((i, _)) => format!(
            "{}\n… ({} more characters not shown)",
            s.get(..i).unwrap_or(""),
            s.chars().count() - MAX_OUTPUT_CHARS
        ),
        None => s.to_owned(),
    }
}

fn hash_str(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// 出来事の種類の名前（本文を含めない。`TERACLAW_LOG_FRAMES`）。
fn event_kind(ev: &teraclaw_core::BackendEvent) -> String {
    use teraclaw_core::BackendEvent as E;
    match ev {
        E::SessionStarted { resumed, .. } => format!("session_start resumed={resumed}"),
        E::Connected => "connected".into(),
        E::RequestSent { content } => format!("request_sent chars={}", content.chars().count()),
        E::Chunk { text } => format!("chunk chars={}", text.chars().count()),
        E::Thinking { text } => format!("thinking chars={}", text.chars().count()),
        E::ToolCallStarted { name, .. } => format!("tool_call name={name}"),
        E::ToolCallFinished {
            name,
            output,
            success,
            ..
        } => format!(
            "tool_result name={} chars={} success={success:?}",
            name.as_deref().unwrap_or("?"),
            output.chars().count()
        ),
        E::ApprovalRequested(r) => format!(
            "approval_request tool={} timeout={:?}",
            r.tool, r.timeout_secs
        ),
        E::ApprovalAnswered { decision, .. } => format!("approval_answered {decision:?}"),
        E::Completed { model, usage, .. } => {
            format!("done model={model:?} usage_known={}", usage.is_some())
        }
        E::Error { code, .. } => format!("error code={code:?}"),
        E::Aborted => "aborted".into(),
        E::Notice { notice, .. } => format!("notice {notice}"),
        E::Unknown { frame_type, raw } => format!(
            "UNKNOWN type={frame_type:?} keys={:?}",
            raw.as_object()
                .map(|o| o.keys().cloned().collect::<Vec<_>>())
        ),
    }
}

impl Render for ChatPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.measure_scroll.is_some() {
            let run = self.settings.scroll_secs;
            self.scroll_measure_frame(run, window);
        }
        let t = cx.theme().clone();
        let mut root = v_flex()
            .id("chat-panel")
            .key_context("Chat")
            .track_focus(&self.focus)
            .size_full()
            .bg(t.background)
            .on_action(cx.listener(Self::on_stop))
            .on_action(cx.listener(Self::on_set_project))
            .on_action(cx.listener(Self::on_set_agent))
            .child(self.render_tab_bar(cx));
        if self.gateway_status.offer_pairing() {
            return root.child(self.render_empty(cx));
        }
        let Some(i) = self.active else {
            return root.child(self.render_empty(cx));
        };
        let Some(tab) = self.tabs.get(i) else {
            return root.child(self.render_empty(cx));
        };
        let header = self.render_header(tab, cx);
        let body = self.render_body(tab, cx);
        let composer = self.render_composer(tab, cx);
        root = root
            .child(header)
            .child(v_flex().flex_1().min_h_0().child(body))
            .child(composer);
        root
    }
}

#[cfg(test)]
mod tests {
    use super::{elapsed, truncate_output};

    #[test]
    fn elapsed_labels() {
        assert_eq!(elapsed(0), "0s");
        assert_eq!(elapsed(59), "59s");
        assert_eq!(elapsed(61), "1m 01s");
    }

    #[test]
    fn long_output_is_cut_on_char_boundaries() {
        let s = "日本語".repeat(40_000);
        let out = truncate_output(&s);
        assert!(out.contains("more characters not shown"));
        assert!(out.starts_with("日本語"));
        assert_eq!(truncate_output("短い"), "短い");
    }
}
