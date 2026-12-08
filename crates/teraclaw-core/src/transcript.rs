//! 会話の表示用のモデル（GUI 非依存）。
//!
//! 履歴（[`HistoryItem`] の列）と、接続中に届く出来事（[`BackendEvent`] の列）から、画面に並べる
//! 項目の列（[`Item`]）を作る。利用者の発言・応答・道具の呼び出し（開始と結果を対にする）・
//! 承認の要求・エラー・取り消し・知らせ。
//!
//! - 道具の呼び出しは、ID（`call_id`）で開始と結果を対にする。ID が無ければ、同じ名前で結果の
//!   まだ無い最初の呼び出しと対にする（履歴は ID を持たないため）。
//! - 承認の要求は、応答（自分の送信）・道具の開始（gateway が承認なしで進めた＝時間切れ）・
//!   ターンの終わり（完了・取り消し・エラー）で片付く。
//! - 時刻は呼び出し側が渡す（`now`）。この型は時計を読まない（単体テストで決まった値を渡せる）。
//!
//! [`Transcript::apply`] は、変わった項目の範囲（[`Change`]）を返す。画面はその範囲だけを
//! 測り直す。

use serde_json::Value;

use crate::event::BackendEvent;
use crate::model::{ApprovalDecision, ApprovalRequest, HistoryItem};
use crate::state::LiveState;
use crate::time::Timestamp;

/// 道具の呼び出しの状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    /// 実行中（結果がまだ来ていない）。
    Running,
    /// 終わった（gateway が成否を出さないときも、こちら）。
    Done,
    /// 失敗した（gateway が失敗と知らせた）。
    Failed,
    /// 承認が得られず実行されなかった。
    NotExecuted,
    /// ターンが止められて、結果が来なかった。
    Cancelled,
    /// 履歴に結果が無い。
    NoResult,
}

impl ToolStatus {
    /// 表示の名前（画面は英語）。
    pub fn label(self) -> &'static str {
        match self {
            ToolStatus::Running => "Running",
            ToolStatus::Done => "Done",
            ToolStatus::Failed => "Failed",
            ToolStatus::NotExecuted => "Not executed",
            ToolStatus::Cancelled => "Cancelled",
            ToolStatus::NoResult => "No result",
        }
    }
}

/// 道具の呼び出し（開始と結果を対にしたもの）。
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCallView {
    pub call_id: Option<String>,
    pub name: String,
    pub args: Value,
    pub output: Option<String>,
    pub status: ToolStatus,
}

impl ToolCallView {
    /// 1 行の要約（引数のうち代表的なもの）。
    pub fn summary(&self) -> String {
        tool_summary(&self.args)
    }

    /// 引数の全文（整形した JSON。文字列だけならそのまま）。
    pub fn args_text(&self) -> String {
        match &self.args {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
        }
    }
}

/// 承認の要求の状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalStatus {
    /// 未回答。
    Pending,
    /// 承認した（今回だけ）。
    Approved,
    /// 以後この道具を自動で承認する。
    AlwaysAllowed,
    /// 拒否した。
    Denied,
    /// 時間切れ（gateway が自動で拒否した）。
    TimedOut,
    /// ターンが終わった・止めたので不要になった。
    Cancelled,
}

impl ApprovalStatus {
    pub fn label(self) -> &'static str {
        match self {
            ApprovalStatus::Pending => "Needs Approval",
            ApprovalStatus::Approved => "Approved",
            ApprovalStatus::AlwaysAllowed => "Always Allowed",
            ApprovalStatus::Denied => "Denied",
            ApprovalStatus::TimedOut => "Timed out (denied automatically)",
            ApprovalStatus::Cancelled => "No longer needed",
        }
    }

    fn from_decision(d: ApprovalDecision) -> Self {
        match d {
            ApprovalDecision::Approve => ApprovalStatus::Approved,
            ApprovalDecision::ApproveAlways => ApprovalStatus::AlwaysAllowed,
            ApprovalDecision::Deny => ApprovalStatus::Denied,
        }
    }
}

/// 承認の要求のカード。
#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalView {
    pub request: ApprovalRequest,
    /// 届いた時刻（残り時間の計算に使う）。
    pub received_at: Timestamp,
    pub status: ApprovalStatus,
}

impl ApprovalView {
    /// 自動で拒否される時刻（gateway が出せば）。
    pub fn deadline(&self) -> Option<Timestamp> {
        let secs = i64::try_from(self.request.timeout_secs?).ok()?;
        Some(Timestamp::from_unix_micros(
            self.received_at
                .unix_micros()
                .saturating_add(secs.saturating_mul(1_000_000)),
        ))
    }

    /// 残りの秒数（期限が無ければ `None`。過ぎていれば 0）。
    pub fn remaining_secs(&self, now: Timestamp) -> Option<u64> {
        let left = self
            .deadline()?
            .unix_micros()
            .saturating_sub(now.unix_micros());
        Some(u64::try_from(left.max(0)).unwrap_or(0).div_ceil(1_000_000))
    }

    /// 表示する状態（未回答のまま期限を過ぎたら時間切れとして出す）。
    pub fn status_at(&self, now: Timestamp) -> ApprovalStatus {
        if self.status == ApprovalStatus::Pending && self.remaining_secs(now) == Some(0) {
            ApprovalStatus::TimedOut
        } else {
            self.status
        }
    }

    /// まだ答えられるか。
    pub fn is_answerable(&self, now: Timestamp) -> bool {
        self.status_at(now) == ApprovalStatus::Pending
    }

    /// カードに出す内容（全文があれば全文、無ければ要約）。
    pub fn content(&self) -> ApprovalContent {
        approval_content(&self.request)
    }
}

/// gateway が秘密らしい値の代わりに入れる文字列（ZeroClaw の `summarize_args`・`redact_args`）。
pub const REDACTED: &str = "[redacted]";

/// 承認カードに出す引数の 1 項目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgumentRow {
    /// 引数の名前（引数がオブジェクトでないときは `None`）。
    pub key: Option<String>,
    /// 値の全文（文字列はそのまま、改行も残す。それ以外は整形した JSON）。
    pub value: String,
}

/// 承認カードに出す内容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalContent {
    /// gateway が送った引数の全文（項目ごと）。
    Full {
        rows: Vec<ArgumentRow>,
        /// gateway の上限を超えて切られた（切られた値は「…」で終わる）。
        truncated: bool,
        /// 秘密らしい値が `[redacted]` に伏せられている。
        redacted: bool,
    },
    /// 全文の無い古い gateway: 要約だけ。
    Summary {
        text: String,
        /// 要約が切られた（「…」）か、伏せられた（`[redacted]`）。
        shortened: bool,
    },
}

/// 承認の要求 → カードに出す内容。全文（`arguments`）の有無だけで決める。
pub fn approval_content(req: &ApprovalRequest) -> ApprovalContent {
    match &req.arguments {
        Some(args) => ApprovalContent::Full {
            rows: argument_rows(args),
            truncated: req.arguments_truncated,
            redacted: contains_redacted(args),
        },
        None => ApprovalContent::Summary {
            text: req.summary.clone(),
            shortened: summary_is_shortened(&req.summary),
        },
    }
}

/// gateway が承認の要求の要約を切った・伏せたか。
pub fn summary_is_shortened(summary: &str) -> bool {
    summary.contains('…') || summary.contains(REDACTED)
}

/// 引数の全文を項目に分ける。代表的な項目（コマンド・パス等）を先に並べる。真偽値の
/// `approved`（ZeroClaw が承認の前後で入れる印。実行される内容ではない）は出さない。
pub fn argument_rows(args: &Value) -> Vec<ArgumentRow> {
    const FIRST: [&str; 4] = ["command", "path", "file_path", "url"];
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    };
    match args {
        Value::Null => Vec::new(),
        Value::Object(map) => {
            let shown = |k: &str, v: &Value| !(k == "approved" && v.is_boolean());
            let first = FIRST
                .iter()
                .filter_map(|k| map.get_key_value(*k))
                .filter(|(k, v)| shown(k, v));
            let rest = map
                .iter()
                .filter(|(k, v)| !FIRST.contains(&k.as_str()) && shown(k, v));
            first
                .chain(rest)
                .map(|(k, v)| ArgumentRow {
                    key: Some(k.clone()),
                    value: text(v),
                })
                .collect()
        }
        other => vec![ArgumentRow {
            key: None,
            value: text(other),
        }],
    }
}

fn contains_redacted(v: &Value) -> bool {
    match v {
        Value::String(s) => s == REDACTED,
        Value::Array(items) => items.iter().any(contains_redacted),
        Value::Object(map) => map.values().any(contains_redacted),
        _ => false,
    }
}

/// 画面の1項目の中身。
#[derive(Clone, Debug, PartialEq)]
pub enum ItemBody {
    /// 利用者の発言。
    User {
        text: String,
        time_label: Option<String>,
    },
    /// 応答（Markdown）。`streaming` は流し込みの途中。
    Assistant { text: String, streaming: bool },
    /// 思考の流れ。
    Thinking { text: String, streaming: bool },
    /// 道具の呼び出し。
    Tool(ToolCallView),
    /// 承認の要求。
    Approval(ApprovalView),
    /// エラー。
    Error {
        code: Option<String>,
        message: String,
    },
    /// 取り消した。
    Stopped,
    /// 知らせ（履歴の切り詰め・モデルの代替など）。
    Notice { text: String },
}

/// 画面の1項目。`id` は会話の中で一意で変わらない（画面の部品の状態の鍵に使う）。
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: u64,
    pub body: ItemBody,
}

/// 実行中のターン。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub started_at: Timestamp,
    /// 別の接続（または接続し直す前）で始まったターン。続きはこの接続には来ない。
    pub elsewhere: bool,
}

/// 項目の列の変化（`from` から後ろが変わった。`old_len` 個が `new_len` 個になった）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub from: usize,
    pub old_len: usize,
    pub new_len: usize,
}

impl Change {
    /// 置き換わる範囲（`from..old_len`）と、新しい個数（`new_len - from`）。
    pub fn splice(&self) -> (std::ops::Range<usize>, usize) {
        (
            self.from..self.old_len,
            self.new_len.saturating_sub(self.from),
        )
    }
}

/// 会話の表示用のモデル。
#[derive(Clone, Debug, Default)]
pub struct Transcript {
    items: Vec<Item>,
    next_id: u64,
    turn: Option<Turn>,
    live: LiveState,
}

/// ZeroClaw が承認されなかった道具の結果に入れる文の頭（記録 ws_01）。
const NOT_EXECUTED_PREFIX: &str = "Tool call not executed";

impl Transcript {
    pub fn new() -> Self {
        Self::default()
    }

    /// 履歴から作る。
    pub fn from_history(history: &[HistoryItem]) -> Self {
        let mut t = Self::new();
        t.load_history(history);
        t
    }

    /// 履歴で置き換える（接続し直したときの取り直し）。実行中のターンの印は残さない。
    pub fn load_history(&mut self, history: &[HistoryItem]) -> Change {
        let old_len = self.items.len();
        self.items.clear();
        self.turn = None;
        for h in history {
            match h {
                HistoryItem::User { text, time_label } => self.push(ItemBody::User {
                    text: text.clone(),
                    time_label: time_label.clone(),
                }),
                HistoryItem::Assistant { text } => {
                    if !text.trim().is_empty() {
                        self.push(ItemBody::Assistant {
                            text: text.clone(),
                            streaming: false,
                        });
                    }
                }
                HistoryItem::ToolCall {
                    call_id,
                    name,
                    args,
                } => self.push(ItemBody::Tool(ToolCallView {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    args: args.clone(),
                    output: None,
                    status: ToolStatus::NoResult,
                })),
                HistoryItem::ToolResult {
                    call_id,
                    name,
                    output,
                    success,
                } => {
                    let status = result_status(output, *success);
                    match self.find_open_tool(call_id.as_deref(), name.as_deref(), true) {
                        Some(i) => {
                            if let Some(ItemBody::Tool(t)) =
                                self.items.get_mut(i).map(|x| &mut x.body)
                            {
                                t.output = Some(output.clone());
                                t.status = status;
                            }
                        }
                        None => self.push(ItemBody::Tool(ToolCallView {
                            call_id: call_id.clone(),
                            name: name.clone().unwrap_or_else(|| "tool".into()),
                            args: Value::Null,
                            output: Some(output.clone()),
                            status,
                        })),
                    }
                }
                HistoryItem::Other { role, text } => {
                    if !text.trim().is_empty() {
                        self.push(ItemBody::Notice {
                            text: format!("{role}: {text}"),
                        });
                    }
                }
            }
        }
        Change {
            from: 0,
            old_len,
            new_len: self.items.len(),
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 実行中のターン（無ければ `None`）。
    pub fn turn(&self) -> Option<Turn> {
        self.turn
    }

    /// 実行中か（承認待ちを含む）。
    pub fn is_running(&self) -> bool {
        self.turn.is_some()
    }

    /// 接続中の状態（一覧・タブの印に使う）。
    pub fn live(&self) -> &LiveState {
        &self.live
    }

    /// 接続している（出来事を受け取っている）かを決める。一覧の状態の優先に使う。
    pub fn set_attached(&mut self, attached: bool) {
        self.live.attached = attached;
    }

    /// 未回答の承認の要求の位置（最初のもの）。
    pub fn first_pending_approval(&self, now: Timestamp) -> Option<usize> {
        self.items.iter().position(|it| match &it.body {
            ItemBody::Approval(a) => a.is_answerable(now),
            _ => false,
        })
    }

    /// 未回答の承認の要求があるか（期限を過ぎたものは除く）。
    pub fn has_pending_approval(&self, now: Timestamp) -> bool {
        self.first_pending_approval(now).is_some()
    }

    /// 別の接続で実行中であることを示す（接続し直したときに gateway が動作中と言ったら）。
    /// このアプリが実行中のターンを持っていれば何もしない。
    pub fn mark_running_elsewhere(&mut self, now: Timestamp) {
        if self.turn.is_none() {
            self.turn = Some(Turn {
                started_at: now,
                elsewhere: true,
            });
            self.live.state = crate::state::SessionState::Running;
        }
    }

    /// 別の接続のターンが終わった（gateway が待機と言った）。
    pub fn clear_running_elsewhere(&mut self) {
        if self.turn.is_some_and(|t| t.elsewhere) {
            self.turn = None;
            if self.live.state == crate::state::SessionState::Running {
                self.live.state = crate::state::SessionState::Idle;
            }
        }
    }

    fn push(&mut self, body: ItemBody) {
        self.next_id += 1;
        self.items.push(Item {
            id: self.next_id,
            body,
        });
    }

    /// 結果がまだ無い道具の呼び出しを探す。`call_id` があれば ID で（後ろから）、無ければ
    /// 名前が合う最初のもの（`fifo`）か最後のもの。
    fn find_open_tool(
        &self,
        call_id: Option<&str>,
        name: Option<&str>,
        fifo: bool,
    ) -> Option<usize> {
        let open = |t: &ToolCallView| {
            t.output.is_none() && matches!(t.status, ToolStatus::Running | ToolStatus::NoResult)
        };
        if let Some(id) = call_id
            && let Some(i) = self.items.iter().rposition(|it| match &it.body {
                ItemBody::Tool(t) => t.call_id.as_deref() == Some(id),
                _ => false,
            })
        {
            return Some(i);
        }
        let matches = |it: &Item| match &it.body {
            ItemBody::Tool(t) => open(t) && name.is_none_or(|n| n == t.name),
            _ => false,
        };
        if fifo {
            self.items.iter().position(matches)
        } else {
            self.items.iter().rposition(matches)
        }
    }

    /// 流し込みの途中の応答・思考を閉じる。閉じたら位置を返す。
    fn finish_streaming(&mut self) -> Option<usize> {
        let last = self.items.len().checked_sub(1)?;
        match self.items.get_mut(last).map(|it| &mut it.body) {
            Some(ItemBody::Assistant { streaming, .. } | ItemBody::Thinking { streaming, .. })
                if *streaming =>
            {
                *streaming = false;
                Some(last)
            }
            _ => None,
        }
    }

    /// ターンの終わり: 未回答の承認を片付け、実行中の道具の状態を決める。変えた最初の位置を返す。
    fn settle(&mut self, approval: ApprovalStatus, tool: ToolStatus) -> Option<usize> {
        let mut first = self.finish_streaming();
        for (i, it) in self.items.iter_mut().enumerate() {
            let changed = match &mut it.body {
                ItemBody::Approval(a) if a.status == ApprovalStatus::Pending => {
                    a.status = approval;
                    true
                }
                ItemBody::Tool(t) if t.status == ToolStatus::Running => {
                    t.status = tool;
                    true
                }
                _ => false,
            };
            if changed {
                first = Some(first.map_or(i, |f| f.min(i)));
            }
        }
        self.turn = None;
        first
    }

    fn start_turn_if_none(&mut self, now: Timestamp) {
        if self.turn.is_none() {
            self.turn = Some(Turn {
                started_at: now,
                elsewhere: false,
            });
        }
    }

    /// 出来事を1つ当てる。表示が変われば、その範囲を返す。
    pub fn apply(&mut self, event: &BackendEvent, now: Timestamp) -> Option<Change> {
        let attached = self.live.attached;
        self.live = std::mem::take(&mut self.live).apply(event);
        self.live.attached = attached;
        let old_len = self.items.len();
        let from: Option<usize> = match event {
            BackendEvent::RequestSent { content } => {
                let first = self.settle(ApprovalStatus::Cancelled, ToolStatus::Cancelled);
                self.push(ItemBody::User {
                    text: content.clone(),
                    time_label: None,
                });
                self.turn = Some(Turn {
                    started_at: now,
                    elsewhere: false,
                });
                Some(first.unwrap_or(old_len))
            }
            BackendEvent::Chunk { text } => self.append_stream(text, false, now),
            BackendEvent::Thinking { text } => self.append_stream(text, true, now),
            BackendEvent::ToolCallStarted {
                call_id,
                name,
                args,
            } => {
                self.start_turn_if_none(now);
                let mut first = self.finish_streaming();
                // 未回答の承認の要求で同じ道具のもの: gateway が先へ進んだ。承認の印が無ければ時間切れ
                let approved = args.get("approved").and_then(Value::as_bool) == Some(true);
                if let Some(i) = self.items.iter().rposition(|it| {
                    matches!(&it.body, ItemBody::Approval(a)
                        if a.status == ApprovalStatus::Pending && a.request.tool == *name)
                }) && let Some(ItemBody::Approval(a)) =
                    self.items.get_mut(i).map(|x| &mut x.body)
                {
                    a.status = if approved {
                        ApprovalStatus::Approved
                    } else {
                        ApprovalStatus::TimedOut
                    };
                    first = Some(first.map_or(i, |f| f.min(i)));
                }
                self.push(ItemBody::Tool(ToolCallView {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    args: args.clone(),
                    output: None,
                    status: ToolStatus::Running,
                }));
                Some(first.unwrap_or(old_len))
            }
            BackendEvent::ToolCallFinished {
                call_id,
                name,
                output,
                success,
            } => {
                let status = result_status(output, *success);
                match self.find_open_tool(call_id.as_deref(), name.as_deref(), false) {
                    Some(i) => {
                        if let Some(ItemBody::Tool(t)) = self.items.get_mut(i).map(|x| &mut x.body)
                        {
                            t.output = Some(output.clone());
                            t.status = status;
                        }
                        Some(i)
                    }
                    None => {
                        self.push(ItemBody::Tool(ToolCallView {
                            call_id: call_id.clone(),
                            name: name.clone().unwrap_or_else(|| "tool".into()),
                            args: Value::Null,
                            output: Some(output.clone()),
                            status,
                        }));
                        Some(old_len)
                    }
                }
            }
            BackendEvent::ApprovalRequested(req) => {
                let known = self.items.iter().any(|it| {
                    matches!(&it.body, ItemBody::Approval(a) if a.request.request_id == req.request_id)
                });
                if known {
                    None
                } else {
                    self.start_turn_if_none(now);
                    let first = self.finish_streaming();
                    self.push(ItemBody::Approval(ApprovalView {
                        request: req.clone(),
                        received_at: now,
                        status: ApprovalStatus::Pending,
                    }));
                    Some(first.unwrap_or(old_len))
                }
            }
            BackendEvent::ApprovalAnswered {
                request_id,
                decision,
            } => {
                let i = self.items.iter().rposition(|it| {
                    matches!(&it.body, ItemBody::Approval(a) if a.request.request_id == *request_id)
                });
                match i {
                    Some(i) => {
                        if let Some(ItemBody::Approval(a)) =
                            self.items.get_mut(i).map(|x| &mut x.body)
                        {
                            a.status = ApprovalStatus::from_decision(*decision);
                        }
                        Some(i)
                    }
                    None => None,
                }
            }
            BackendEvent::Completed { full_response, .. } => {
                let mut first = self.settle(ApprovalStatus::Cancelled, ToolStatus::NoResult);
                let full = full_response.as_deref().unwrap_or("");
                let last_user = self
                    .items
                    .iter()
                    .rposition(|it| matches!(it.body, ItemBody::User { .. }));
                let last = self.items.len().checked_sub(1);
                let last_is_answer = last.is_some_and(|l| {
                    last_user.is_none_or(|u| l > u)
                        && matches!(
                            self.items.get(l).map(|x| &x.body),
                            Some(ItemBody::Assistant { .. })
                        )
                });
                if !full.trim().is_empty() {
                    if last_is_answer {
                        if let Some(l) = last
                            && let Some(ItemBody::Assistant { text, .. }) =
                                self.items.get_mut(l).map(|x| &mut x.body)
                            && *text != full
                            && (text.trim().is_empty() || full.starts_with(text.as_str()))
                        {
                            *text = full.to_owned();
                            first = Some(first.map_or(l, |f| f.min(l)));
                        }
                    } else {
                        self.push(ItemBody::Assistant {
                            text: full.to_owned(),
                            streaming: false,
                        });
                        first = Some(first.unwrap_or(old_len));
                    }
                }
                // 何も変わらなくても、実行中の表示が消えるので描き直す
                Some(first.unwrap_or(old_len))
            }
            BackendEvent::Aborted => {
                let first = self.settle(ApprovalStatus::Cancelled, ToolStatus::Cancelled);
                self.push(ItemBody::Stopped);
                Some(first.unwrap_or(old_len))
            }
            BackendEvent::Error { code, message } => {
                let first = self.settle(ApprovalStatus::Cancelled, ToolStatus::Cancelled);
                self.push(ItemBody::Error {
                    code: code.clone(),
                    message: message.clone(),
                });
                Some(first.unwrap_or(old_len))
            }
            BackendEvent::Notice { notice, detail } => match notice_text(notice, detail) {
                Some(text) => {
                    self.push(ItemBody::Notice { text });
                    Some(old_len)
                }
                None => None,
            },
            BackendEvent::SessionStarted { .. }
            | BackendEvent::Connected
            | BackendEvent::Unknown { .. } => None,
        };
        from.map(|from| Change {
            from: from.min(old_len),
            old_len,
            new_len: self.items.len(),
        })
    }

    fn append_stream(&mut self, text: &str, thinking: bool, now: Timestamp) -> Option<usize> {
        self.start_turn_if_none(now);
        let last = self.items.len().checked_sub(1);
        if let Some(l) = last {
            match self.items.get_mut(l).map(|x| &mut x.body) {
                Some(ItemBody::Assistant {
                    text: t,
                    streaming: true,
                }) if !thinking => {
                    t.push_str(text);
                    return Some(l);
                }
                Some(ItemBody::Thinking {
                    text: t,
                    streaming: true,
                }) if thinking => {
                    t.push_str(text);
                    return Some(l);
                }
                _ => {}
            }
        }
        let first = self.finish_streaming();
        let pos = self.items.len();
        self.push(if thinking {
            ItemBody::Thinking {
                text: text.to_owned(),
                streaming: true,
            }
        } else {
            ItemBody::Assistant {
                text: text.to_owned(),
                streaming: true,
            }
        });
        Some(first.unwrap_or(pos))
    }
}

fn result_status(output: &str, success: Option<bool>) -> ToolStatus {
    match success {
        Some(true) => ToolStatus::Done,
        Some(false) if output.starts_with(NOT_EXECUTED_PREFIX) => ToolStatus::NotExecuted,
        Some(false) => ToolStatus::Failed,
        None if output.starts_with(NOT_EXECUTED_PREFIX) => ToolStatus::NotExecuted,
        None => ToolStatus::Done,
    }
}

/// 知らせの文（画面に出さない種類は `None`）。
fn notice_text(notice: &str, detail: &Value) -> Option<String> {
    let num = |k: &str| detail.get(k).and_then(Value::as_u64);
    let s = |k: &str| detail.get(k).and_then(Value::as_str);
    match notice {
        "history_trimmed" => Some(match num("dropped_messages") {
            Some(n) => format!("The gateway trimmed {n} older messages from the model context"),
            None => "The gateway trimmed older messages from the model context".into(),
        }),
        "safeguard_fallback" => Some(format!(
            "Model fallback: requested {}, served {}",
            s("requested_model").unwrap_or("?"),
            s("served_model").unwrap_or("?")
        )),
        "cron_result" => Some("A scheduled job reported a result".into()),
        _ => None,
    }
}

/// 道具の引数の 1 行の要約。代表的な項目（コマンド・パス・パターン等）を優先する。
pub fn tool_summary(args: &Value) -> String {
    const KEYS: [&str; 9] = [
        "command",
        "path",
        "file_path",
        "pattern",
        "query",
        "url",
        "name",
        "skill",
        "content",
    ];
    let raw = match args {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(map) => KEYS
            .iter()
            .find_map(|k| map.get(*k).and_then(Value::as_str).map(str::to_owned))
            .or_else(|| {
                map.iter()
                    .filter(|(k, _)| k.as_str() != "approved")
                    .find_map(|(k, v)| v.as_str().map(|s| format!("{k}: {s}")))
            })
            .unwrap_or_else(|| {
                let mut m = map.clone();
                m.remove("approved");
                Value::Object(m).to_string()
            }),
        other => other.to_string(),
    };
    one_line(&raw, 160)
}

/// 空白・改行をまとめて 1 行にし、`max` 文字（文字単位）で切る。
pub fn one_line(s: &str, max: usize) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, max)
}

/// `max` 文字（文字単位。バイト位置で切らない）を超えたら切って「…」を付ける。
pub fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => {
            let mut out = s.get(..i).unwrap_or("").trim_end().to_owned();
            out.push('…');
            out
        }
        None => s.to_owned(),
    }
}

/// 題名の自動付け（R-035）の文字数。
pub const AUTO_TITLE_CHARS: usize = 40;

/// 最初の利用者の発言から題名を作る（改行・連続する空白は 1 つの空白に、約 40 字で切る）。
/// 空なら `None`。
pub fn auto_title(first_message: &str) -> Option<String> {
    let t = one_line(first_message, AUTO_TITLE_CHARS);
    (!t.is_empty()).then_some(t)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::state::SessionState;

    fn ts(secs: i64) -> Timestamp {
        Timestamp::from_unix_micros(secs * 1_000_000)
    }

    fn approval(id: &str, tool: &str) -> BackendEvent {
        BackendEvent::ApprovalRequested(ApprovalRequest {
            request_id: id.into(),
            tool: tool.into(),
            summary: "approved: false, command: ls | head -3".into(),
            arguments: None,
            arguments_truncated: false,
            timeout_secs: Some(120),
        })
    }

    fn kinds(t: &Transcript) -> Vec<&'static str> {
        t.items()
            .iter()
            .map(|it| match &it.body {
                ItemBody::User { .. } => "user",
                ItemBody::Assistant { .. } => "assistant",
                ItemBody::Thinking { .. } => "thinking",
                ItemBody::Tool(_) => "tool",
                ItemBody::Approval(_) => "approval",
                ItemBody::Error { .. } => "error",
                ItemBody::Stopped => "stopped",
                ItemBody::Notice { .. } => "notice",
            })
            .collect()
    }

    #[test]
    fn approve_flow_pairs_tool_and_settles_card() {
        let mut t = Transcript::new();
        t.set_attached(true);
        let c = t
            .apply(
                &BackendEvent::RequestSent {
                    content: "ls して".into(),
                },
                ts(0),
            )
            .unwrap();
        assert_eq!((c.from, c.old_len, c.new_len), (0, 0, 1));
        assert!(t.is_running());
        t.apply(&approval("r1", "shell"), ts(2));
        assert_eq!(t.live().state, SessionState::AwaitingApproval);
        assert!(t.live().attached);
        assert_eq!(t.first_pending_approval(ts(3)), Some(1));
        t.apply(
            &BackendEvent::ApprovalAnswered {
                request_id: "r1".into(),
                decision: ApprovalDecision::Approve,
            },
            ts(3),
        );
        t.apply(
            &BackendEvent::ToolCallStarted {
                call_id: Some("c1".into()),
                name: "shell".into(),
                args: json!({"approved": true, "command": "ls | head -3"}),
            },
            ts(3),
        );
        let c = t
            .apply(
                &BackendEvent::ToolCallFinished {
                    call_id: Some("c1".into()),
                    name: Some("shell".into()),
                    output: "a\nb\n".into(),
                    success: None,
                },
                ts(4),
            )
            .unwrap();
        assert_eq!(c.from, 2, "結果は開始の項目を書き換える");
        t.apply(
            &BackendEvent::Chunk {
                text: "結果".into(),
            },
            ts(5),
        );
        t.apply(
            &BackendEvent::Completed {
                full_response: Some("結果".into()),
                model: None,
                usage: None,
            },
            ts(5),
        );
        assert_eq!(kinds(&t), ["user", "approval", "tool", "assistant"]);
        assert!(!t.is_running());
        assert_eq!(t.live().state, SessionState::Completed);
        match &t.items()[1].body {
            ItemBody::Approval(a) => assert_eq!(a.status, ApprovalStatus::Approved),
            other => panic!("{other:?}"),
        }
        match &t.items()[2].body {
            ItemBody::Tool(tool) => {
                assert_eq!(tool.status, ToolStatus::Done);
                assert_eq!(tool.summary(), "ls | head -3");
                assert_eq!(tool.output.as_deref(), Some("a\nb\n"));
            }
            other => panic!("{other:?}"),
        }
        match &t.items()[3].body {
            ItemBody::Assistant { text, streaming } => {
                assert_eq!(text, "結果");
                assert!(!streaming);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unanswered_approval_times_out_when_gateway_moves_on() {
        let mut t = Transcript::new();
        t.apply(
            &BackendEvent::RequestSent {
                content: "x".into(),
            },
            ts(0),
        );
        t.apply(&approval("r1", "shell"), ts(6));
        let card = |t: &Transcript| match &t.items()[1].body {
            ItemBody::Approval(a) => a.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(card(&t).remaining_secs(ts(6)), Some(120));
        assert_eq!(card(&t).remaining_secs(ts(100)), Some(26));
        assert_eq!(card(&t).status_at(ts(127)), ApprovalStatus::TimedOut);
        // gateway は 120 秒後に承認なしの tool_call と「実行しなかった」の結果を送る（ws_01）
        t.apply(
            &BackendEvent::ToolCallStarted {
                call_id: Some("c".into()),
                name: "shell".into(),
                args: json!({"command": "ls | head -n 3"}),
            },
            ts(126),
        );
        t.apply(
            &BackendEvent::ToolCallFinished {
                call_id: Some("c".into()),
                name: Some("shell".into()),
                output: "Tool call not executed: 'shell' requires approval and no operator decision was available".into(),
                success: None,
            },
            ts(126),
        );
        assert_eq!(card(&t).status, ApprovalStatus::TimedOut);
        match &t.items()[2].body {
            ItemBody::Tool(tool) => assert_eq!(tool.status, ToolStatus::NotExecuted),
            other => panic!("{other:?}"),
        }
        assert!(!t.has_pending_approval(ts(126)));
    }

    #[test]
    fn abort_cancels_pending_approval_and_running_tools() {
        let mut t = Transcript::new();
        t.apply(
            &BackendEvent::RequestSent {
                content: "x".into(),
            },
            ts(0),
        );
        t.apply(
            &BackendEvent::ToolCallStarted {
                call_id: Some("a".into()),
                name: "file_read".into(),
                args: json!({"path": "README.md"}),
            },
            ts(1),
        );
        t.apply(&approval("r1", "shell"), ts(2));
        t.apply(&BackendEvent::Aborted, ts(3));
        assert_eq!(kinds(&t), ["user", "tool", "approval", "stopped"]);
        assert!(!t.is_running());
        assert_eq!(t.live().state, SessionState::Aborted);
        assert!(
            matches!(&t.items()[1].body, ItemBody::Tool(x) if x.status == ToolStatus::Cancelled)
        );
        assert!(
            matches!(&t.items()[2].body, ItemBody::Approval(a) if a.status == ApprovalStatus::Cancelled)
        );
    }

    #[test]
    fn streaming_chunks_append_to_one_item_and_split_around_tools() {
        let mut t = Transcript::new();
        t.apply(
            &BackendEvent::RequestSent {
                content: "x".into(),
            },
            ts(0),
        );
        let a = t
            .apply(
                &BackendEvent::Chunk {
                    text: "調べ".into(),
                },
                ts(1),
            )
            .unwrap();
        let b = t
            .apply(
                &BackendEvent::Chunk {
                    text: "ます".into(),
                },
                ts(1),
            )
            .unwrap();
        assert_eq!((a.from, b.from, b.old_len, b.new_len), (1, 1, 2, 2));
        t.apply(
            &BackendEvent::ToolCallStarted {
                call_id: None,
                name: "glob_search".into(),
                args: json!({"pattern": "*.md"}),
            },
            ts(2),
        );
        t.apply(
            &BackendEvent::ToolCallFinished {
                call_id: None,
                name: Some("glob_search".into()),
                output: "a.md".into(),
                success: Some(true),
            },
            ts(2),
        );
        t.apply(
            &BackendEvent::Chunk {
                text: "答え".into(),
            },
            ts(3),
        );
        t.apply(
            &BackendEvent::Completed {
                full_response: Some("答え".into()),
                model: None,
                usage: None,
            },
            ts(3),
        );
        assert_eq!(kinds(&t), ["user", "assistant", "tool", "assistant"]);
        assert!(
            matches!(&t.items()[1].body, ItemBody::Assistant { text, streaming: false } if text == "調べます")
        );
    }

    #[test]
    fn done_without_chunk_adds_the_full_response() {
        let mut t = Transcript::new();
        t.apply(
            &BackendEvent::RequestSent {
                content: "x".into(),
            },
            ts(0),
        );
        t.apply(
            &BackendEvent::Completed {
                full_response: Some("**ok**".into()),
                model: None,
                usage: None,
            },
            ts(1),
        );
        assert_eq!(kinds(&t), ["user", "assistant"]);
    }

    #[test]
    fn error_ends_turn_and_shows_message() {
        let mut t = Transcript::new();
        t.apply(
            &BackendEvent::RequestSent {
                content: "x".into(),
            },
            ts(0),
        );
        t.apply(
            &BackendEvent::Error {
                code: Some("INVALID_CWD".into()),
                message: "no such dir".into(),
            },
            ts(1),
        );
        assert_eq!(kinds(&t), ["user", "error"]);
        assert!(!t.is_running());
        assert_eq!(t.live().state, SessionState::Error);
    }

    #[test]
    fn history_pairs_results_in_order_and_keeps_unpaired_calls() {
        let t = Transcript::from_history(&[
            HistoryItem::User {
                text: "ファイルを3つ".into(),
                time_label: Some("2026-12-08 20:01".into()),
            },
            HistoryItem::ToolCall {
                call_id: None,
                name: "shell".into(),
                args: json!({"command": "ls"}),
            },
            HistoryItem::ToolCall {
                call_id: None,
                name: "file_read".into(),
                args: json!({"path": "a"}),
            },
            HistoryItem::ToolResult {
                call_id: None,
                name: Some("shell".into()),
                output: "x".into(),
                success: Some(true),
            },
            HistoryItem::Assistant {
                text: "答え".into(),
            },
        ]);
        assert_eq!(kinds(&t), ["user", "tool", "tool", "assistant"]);
        assert!(
            matches!(&t.items()[1].body, ItemBody::Tool(x) if x.status == ToolStatus::Done && x.output.as_deref() == Some("x"))
        );
        assert!(
            matches!(&t.items()[2].body, ItemBody::Tool(x) if x.status == ToolStatus::NoResult)
        );
        assert!(!t.is_running());
        let ids: Vec<u64> = t.items().iter().map(|i| i.id).collect();
        let mut sorted = ids.clone();
        sorted.dedup();
        assert_eq!(ids.len(), sorted.len(), "項目の ID は一意");
    }

    #[test]
    fn reload_history_reports_full_change() {
        let mut t = Transcript::new();
        t.apply(
            &BackendEvent::RequestSent {
                content: "x".into(),
            },
            ts(0),
        );
        let c = t.load_history(&[HistoryItem::Assistant { text: "a".into() }]);
        assert_eq!((c.from, c.old_len, c.new_len), (0, 1, 1));
        assert_eq!(c.splice(), (0..1, 1));
        assert!(!t.is_running());
        t.mark_running_elsewhere(ts(5));
        assert!(t.turn().is_some_and(|x| x.elsewhere));
        t.clear_running_elsewhere();
        assert!(!t.is_running());
    }

    #[test]
    fn duplicate_approval_request_is_ignored_and_notices_are_filtered() {
        let mut t = Transcript::new();
        assert!(t.apply(&approval("r1", "shell"), ts(0)).is_some());
        assert!(t.apply(&approval("r1", "shell"), ts(1)).is_none());
        assert!(t.is_running(), "承認の要求でターンが始まったとみなす");
        assert!(
            t.apply(
                &BackendEvent::Notice {
                    notice: "agent_start".into(),
                    detail: json!({})
                },
                ts(1)
            )
            .is_none()
        );
        assert!(
            t.apply(
                &BackendEvent::Notice {
                    notice: "history_trimmed".into(),
                    detail: json!({"dropped_messages": 4})
                },
                ts(1)
            )
            .is_some()
        );
    }

    #[test]
    fn titles_are_cut_by_characters_and_single_line() {
        assert_eq!(auto_title("  \n "), None);
        assert_eq!(
            auto_title("一行目\n二行目\t\tタブ").as_deref(),
            Some("一行目 二行目 タブ")
        );
        let long = "あ".repeat(50);
        let t = auto_title(&long).unwrap();
        assert_eq!(t.chars().count(), AUTO_TITLE_CHARS + 1);
        assert!(t.ends_with('…'));
        assert_eq!(truncate_chars("🦀🦀🦀", 2), "🦀🦀…");
    }

    #[test]
    fn tool_summary_prefers_known_keys_and_skips_approved() {
        assert_eq!(
            tool_summary(&json!({"approved": true, "command": "ls\n-la"})),
            "ls -la"
        );
        assert_eq!(
            tool_summary(&json!({"limit": 20, "path": "PLAN.md"})),
            "PLAN.md"
        );
        assert_eq!(
            tool_summary(&json!({"approved": false, "limit": 2})),
            "{\"limit\":2}"
        );
        assert_eq!(tool_summary(&Value::Null), "");
    }

    fn request(summary: &str, arguments: Option<Value>, truncated: bool) -> ApprovalRequest {
        ApprovalRequest {
            request_id: "r".into(),
            tool: "shell".into(),
            summary: summary.into(),
            arguments,
            arguments_truncated: truncated,
            timeout_secs: Some(120),
        }
    }

    #[test]
    fn approval_content_shows_the_full_arguments_when_sent() {
        let command = format!(
            "{} && echo end-of-command",
            "printf 'x %s\\n' 1 2 3".repeat(10)
        );
        let req = request(
            "approved: false, command: printf 'x %s\\n' 1 2 3printf…",
            Some(json!({"approved": false, "command": command, "cwd": "/tmp", "limit": 3})),
            false,
        );
        match approval_content(&req) {
            ApprovalContent::Full {
                rows,
                truncated,
                redacted,
            } => {
                assert!(!truncated);
                assert!(!redacted);
                // command が先頭、approved（印）は出さない、それ以外は全部
                let keys: Vec<_> = rows.iter().map(|r| r.key.clone().unwrap()).collect();
                assert_eq!(keys, ["command", "cwd", "limit"]);
                assert_eq!(rows[0].value, command, "切らない");
                assert!(rows[0].value.ends_with("end-of-command"));
                assert_eq!(rows[2].value, "3");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn approval_content_flags_truncated_and_redacted_arguments() {
        let req = request(
            "api_key: [redacted], content: yyyy…",
            Some(
                json!({"api_key": "[redacted]", "content": "yyyy…", "headers": {"Authorization": "[redacted]"}}),
            ),
            true,
        );
        match approval_content(&req) {
            ApprovalContent::Full {
                rows,
                truncated,
                redacted,
            } => {
                assert!(truncated);
                assert!(redacted);
                let headers = rows.iter().find(|r| r.key.as_deref() == Some("headers"));
                assert!(
                    headers
                        .unwrap()
                        .value
                        .contains("\"Authorization\": \"[redacted]\"")
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn approval_content_falls_back_to_the_summary_on_old_gateways() {
        let short = request("approved: false, command: date", None, false);
        assert_eq!(
            approval_content(&short),
            ApprovalContent::Summary {
                text: "approved: false, command: date".into(),
                shortened: false,
            }
        );
        let cut = request("command: echo aaaaaaaa…", None, false);
        assert!(matches!(
            approval_content(&cut),
            ApprovalContent::Summary {
                shortened: true,
                ..
            }
        ));
        let hidden = request("token: [redacted], url: x", None, false);
        assert!(matches!(
            approval_content(&hidden),
            ApprovalContent::Summary {
                shortened: true,
                ..
            }
        ));
    }

    #[test]
    fn argument_rows_of_non_objects() {
        assert!(argument_rows(&Value::Null).is_empty());
        assert_eq!(
            argument_rows(&json!("ls -la")),
            [ArgumentRow {
                key: None,
                value: "ls -la".into()
            }]
        );
        assert_eq!(argument_rows(&json!([1, 2]))[0].value, "[\n  1,\n  2\n]");
        // approved が真偽値でなければ引数として出す
        assert_eq!(argument_rows(&json!({"approved": "yes"})).len(), 1);
    }
}
