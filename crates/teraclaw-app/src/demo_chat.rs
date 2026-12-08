//! デモの会話（`TERACLAW_DEMO=1`）: 履歴と、依頼を送ったときの台本。
//!
//! - 履歴は ZeroClaw の実際の形（`[CURRENT DATE & TIME: …]` の前置き、`<tool_call>` の XML、
//!   `[Tool results]` の発言）で作り、[`teraclaw_zeroclaw::wire::history_items`] で分ける
//!   （履歴の分け方もデモで通る）。Markdown・表・コード・数式・mermaid・日本語を含む。
//! - 台本: 依頼 → 道具の呼び出し 2 つ → 承認の要求（答えるまで止まる。120 秒で自動拒否）→
//!   承認したら shell を実行 → 応答を逐次の chunk で流し込む（既定 毎秒 300 字）→ 完了。
//!   取り消し（[`DemoShared::abort`]）で止まる。

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use teraclaw_core::model::{ApprovalDecision, ApprovalRequest, Message, Role, SessionId};
use teraclaw_core::{BackendError, BackendEvent, ChatChannel};

/// デモの台本の設定（環境変数で変えられる）。
#[derive(Clone, Copy, Debug)]
pub struct DemoOptions {
    /// 流し込みの速さ（文字毎秒）。`TERACLAW_DEMO_STREAM_CPS`（既定 300）。
    pub stream_cps: f64,
    /// 承認の要求を出さない（流し込みの計測用）。`TERACLAW_DEMO_SKIP_APPROVAL=1`。
    pub skip_approval: bool,
    /// 道具の呼び出しの間の間隔（ミリ秒）。
    pub step_ms: u64,
    /// 承認の要求を古い gateway の形（要約だけ、引数の全文なし）で出す。
    /// `TERACLAW_DEMO_SUMMARY_ONLY=1`。
    pub summary_only: bool,
}

impl Default for DemoOptions {
    fn default() -> Self {
        Self {
            stream_cps: 300.0,
            skip_approval: false,
            step_ms: 600,
            summary_only: false,
        }
    }
}

impl DemoOptions {
    pub fn from_env() -> Self {
        let mut o = Self::default();
        if let Some(cps) = std::env::var("TERACLAW_DEMO_STREAM_CPS")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            o.stream_cps = cps;
        }
        o.skip_approval = std::env::var("TERACLAW_DEMO_SKIP_APPROVAL").is_ok_and(|v| v == "1");
        o.summary_only = std::env::var("TERACLAW_DEMO_SUMMARY_ONLY").is_ok_and(|v| v == "1");
        o
    }
}

/// 会話の間で共有するもの（取り消しの印）。
#[derive(Clone, Default)]
pub struct DemoShared {
    aborts: Arc<Mutex<HashSet<SessionId>>>,
}

impl DemoShared {
    /// 取り消しの印を付ける（実行中なら `true`）。
    pub fn abort(&self, id: &SessionId, running: bool) {
        if running && let Ok(mut set) = self.aborts.lock() {
            set.insert(id.clone());
        }
    }

    fn take_abort(&self, id: &SessionId) -> bool {
        self.aborts
            .lock()
            .map(|mut s| s.remove(id))
            .unwrap_or(false)
    }
}

/// デモの会話の接続。
pub struct DemoChat {
    id: SessionId,
    opts: DemoOptions,
    shared: DemoShared,
    queue: VecDeque<(Instant, BackendEvent)>,
    /// 答えを待っている承認の要求（ID と期限）。
    waiting: Option<(String, Instant)>,
    running: Arc<Mutex<HashSet<SessionId>>>,
}

/// 承認を求める shell のコマンド。80 字を超える（gateway の要約では切られる）。
const SHELL_COMMAND: &str = "cargo test -p teraclaw-core --quiet -- --test-threads=1 transcript:: 2>&1 | tee /tmp/teraclaw-core-test.log && grep -c 'test result: ok' /tmp/teraclaw-core-test.log";

/// ZeroClaw の要約と同じく、値を 80 字で切って「…」を付ける（`summarize_args`）。
fn gateway_summary_value(s: &str) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(80).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

impl DemoChat {
    pub fn new(
        id: SessionId,
        resumed: bool,
        message_count: u64,
        pending_approval: bool,
        opts: DemoOptions,
        shared: DemoShared,
        running: Arc<Mutex<HashSet<SessionId>>>,
    ) -> Self {
        let now = Instant::now();
        let mut queue = VecDeque::new();
        queue.push_back((
            now,
            BackendEvent::SessionStarted {
                session_id: id.clone(),
                resumed,
                message_count: Some(message_count),
                title: None,
            },
        ));
        queue.push_back((now, BackendEvent::Connected));
        let mut chat = Self {
            id,
            opts,
            shared,
            queue,
            waiting: None,
            running,
        };
        if pending_approval {
            chat.set_running(true);
            chat.push_approval(now);
        }
        chat
    }

    fn set_running(&self, on: bool) {
        if let Ok(mut r) = self.running.lock() {
            if on {
                r.insert(self.id.clone());
            } else {
                r.remove(&self.id);
            }
        }
    }

    fn push_approval(&mut self, at: Instant) {
        let request_id = format!("demo-req-{}", at.elapsed().as_nanos() ^ 0x5eed);
        self.queue.push_back((
            at,
            BackendEvent::ApprovalRequested(ApprovalRequest {
                request_id: request_id.clone(),
                tool: "shell".into(),
                summary: format!(
                    "approved: false, command: {}",
                    gateway_summary_value(SHELL_COMMAND)
                ),
                // 新しい gateway（ZeroClaw フォーク ikotera-v0.8.0 以降）は引数の全文も送る
                arguments: (!self.opts.summary_only)
                    .then(|| json!({"approved": false, "command": SHELL_COMMAND})),
                arguments_truncated: false,
                timeout_secs: Some(120),
            }),
        ));
        self.waiting = Some((request_id, at + Duration::from_secs(120)));
    }

    fn step(&self) -> Duration {
        Duration::from_millis(self.opts.step_ms)
    }

    /// 依頼の後の台本（承認の要求まで）。
    fn script_until_approval(&mut self) {
        let mut at = Instant::now() + self.step();
        let tools = [
            (
                "d1",
                "file_read",
                json!({"path": "PLAN.md", "limit": 40}),
                "1: # teraclaw 計画書（PLAN）\n2: \n3: - 作成日: 2026-12-08\n4: - 状態: S2 完了。次は S3（会話の画面）\n[Lines 1-4 of 494]",
            ),
            (
                "d2",
                "glob_search",
                json!({"pattern": "crates/**/*.rs"}),
                "crates/teraclaw-core/src/lib.rs\ncrates/teraclaw-core/src/transcript.rs\ncrates/teraclaw-app/src/main.rs\n\nTotal: 3 files",
            ),
        ];
        for (id, name, args, out) in tools {
            self.queue.push_back((
                at,
                BackendEvent::ToolCallStarted {
                    call_id: Some(id.into()),
                    name: name.into(),
                    args,
                },
            ));
            at += self.step() / 2;
            self.queue.push_back((
                at,
                BackendEvent::ToolCallFinished {
                    call_id: Some(id.into()),
                    name: Some(name.into()),
                    output: out.into(),
                    success: None,
                },
            ));
            at += self.step();
        }
        if self.opts.skip_approval {
            self.script_answer(at);
        } else {
            self.push_approval(at);
        }
    }

    /// 応答の流し込みと完了。
    fn script_answer(&mut self, start: Instant) {
        let text = demo_answer();
        // 1 回あたり約 0.09 秒分の文字（毎秒 300 字なら約 27 字）
        let per = ((self.opts.stream_cps * 0.09).round() as usize).max(1);
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let end = (i + per).min(chars.len());
            let chunk: String = chars.get(i..end).unwrap_or(&[]).iter().collect();
            let at = start + Duration::from_secs_f64(end as f64 / self.opts.stream_cps);
            self.queue
                .push_back((at, BackendEvent::Chunk { text: chunk }));
            i = end;
        }
        let done_at = start
            + Duration::from_secs_f64(chars.len() as f64 / self.opts.stream_cps)
            + Duration::from_millis(20);
        self.queue.push_back((
            done_at,
            BackendEvent::Completed {
                full_response: Some(text),
                model: Some("demo".into()),
                usage: None,
            },
        ));
    }

    /// 承認に答えた後の台本。
    fn after_answer(&mut self, decision: ApprovalDecision) {
        let mut at = Instant::now() + Duration::from_millis(80);
        let approved = decision != ApprovalDecision::Deny;
        self.queue.push_back((
            at,
            BackendEvent::ToolCallStarted {
                call_id: Some("d3".into()),
                name: "shell".into(),
                args: json!({"approved": approved, "command": SHELL_COMMAND}),
            },
        ));
        at += if approved {
            Duration::from_millis(1_200)
        } else {
            Duration::from_millis(10)
        };
        let output = if approved {
            "running 60 tests\n............................................................\ntest result: ok. 60 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s\n"
        } else {
            "Tool call not executed: 'shell' was denied by the operator."
        };
        self.queue.push_back((
            at,
            BackendEvent::ToolCallFinished {
                call_id: Some("d3".into()),
                name: Some("shell".into()),
                output: output.into(),
                success: None,
            },
        ));
        self.script_answer(at + self.step());
    }

    fn timeout_approval(&mut self) {
        let at = Instant::now();
        self.queue.push_back((
            at,
            BackendEvent::ToolCallStarted {
                call_id: Some("d3".into()),
                name: "shell".into(),
                args: json!({"command": SHELL_COMMAND}),
            },
        ));
        self.queue.push_back((
            at,
            BackendEvent::ToolCallFinished {
                call_id: Some("d3".into()),
                name: Some("shell".into()),
                output: "Tool call not executed: 'shell' requires approval and no operator decision was available, so the runtime denied it by policy. This was not a user's decision.".into(),
                success: None,
            },
        ));
        self.script_answer(at + self.step());
    }
}

impl ChatChannel for DemoChat {
    fn session_id(&self) -> Option<&SessionId> {
        Some(&self.id)
    }

    fn send_request(&mut self, content: &str) -> Result<BackendEvent, BackendError> {
        if self.waiting.is_some()
            || !self.queue.iter().all(|(_, e)| {
                matches!(
                    e,
                    BackendEvent::SessionStarted { .. } | BackendEvent::Connected
                )
            })
        {
            // gateway なら実行中のターンへの差し込み（ステアリング）になる。デモでは断る
            return Err(BackendError::Protocol(
                "A turn is already running (demo)".into(),
            ));
        }
        self.set_running(true);
        self.script_until_approval();
        Ok(BackendEvent::RequestSent {
            content: content.to_owned(),
        })
    }

    fn respond_approval(
        &mut self,
        request_id: &str,
        decision: ApprovalDecision,
    ) -> Result<BackendEvent, BackendError> {
        if self
            .waiting
            .as_ref()
            .is_some_and(|(id, _)| id == request_id)
        {
            self.waiting = None;
            self.after_answer(decision);
        }
        Ok(BackendEvent::ApprovalAnswered {
            request_id: request_id.to_owned(),
            decision,
        })
    }

    fn next_event(
        &mut self,
        timeout: Option<Duration>,
    ) -> Result<Option<BackendEvent>, BackendError> {
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            if self.shared.take_abort(&self.id) {
                self.queue.retain(|(_, e)| {
                    matches!(
                        e,
                        BackendEvent::SessionStarted { .. } | BackendEvent::Connected
                    )
                });
                self.waiting = None;
                self.set_running(false);
                return Ok(Some(BackendEvent::Aborted));
            }
            let now = Instant::now();
            if let Some((_, until)) = &self.waiting
                && *until <= now
            {
                self.waiting = None;
                self.timeout_approval();
            }
            if let Some((at, _)) = self.queue.front()
                && *at <= now
            {
                let ev = self.queue.pop_front().map(|(_, e)| e);
                if matches!(ev, Some(BackendEvent::Completed { .. })) {
                    self.set_running(false);
                }
                return Ok(ev);
            }
            let next = self.queue.front().map(|(at, _)| *at);
            let wake = [next, deadline, Some(now + Duration::from_millis(100))]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(now);
            if deadline.is_some_and(|d| d <= now) {
                return Ok(None);
            }
            std::thread::sleep(wake.saturating_duration_since(now));
        }
    }

    fn close(&mut self) -> Result<(), BackendError> {
        // gateway と同じく、承認待ちのまま閉じたら拒否になる（ここでは台本を捨てるだけ）
        if self.waiting.take().is_some() {
            self.queue.clear();
            self.set_running(false);
        }
        Ok(())
    }
}

/// 流し込みの応答（Markdown・表・コード・日本語。約 2,600 字）。
pub fn demo_answer() -> String {
    let mut s = String::from(
        "## テストの結果\n\n`cargo test -p teraclaw-core` は **60 件すべて成功** しました。変更点の要約です。\n\n\
         | 項目 | 変更前 | 変更後 |\n|---|---|---|\n| 会話の表示 | なし | `Transcript` で組み立て |\n\
         | 道具の呼び出し | 状態だけ | 開始と結果を対にする |\n| 承認 | 件数だけ | カードで答える |\n\n\
         ### 次にすること\n\n1. 画面で履歴を確かめる\n2. 承認のカードから **Approve** を押す\n3. 長い会話のスクロールを計測する\n\n\
         ```rust\npub fn auto_title(first: &str) -> Option<String> {\n    let t = one_line(first, AUTO_TITLE_CHARS);\n    (!t.is_empty()).then_some(t)\n}\n```\n\n",
    );
    for i in 1..=14 {
        s.push_str(&format!(
            "**補足 {i}.** 流し込みの間は、末尾を見ているときだけ末尾へ追従します。上へスクロールすると追従を止め、\
             読んでいる位置を保ちます。日本語の文章の折り返し、`インラインのコード`、[リンク](https://example.com/{i}) の表示も確かめます。\n\n"
        ));
    }
    s.push_str("以上です。🦀\n");
    s
}

const QUESTIONS: [&str; 6] = [
    "一覧の並べ替えを更新順とプロジェクト順で切り替えられるようにしたい。方針を教えて",
    "このエラーの原因を調べて: `thread 'main' panicked at src/main.rs:42`",
    "README の手順を表にまとめて",
    "WebSocket が切れたときの再接続の設計を見直して",
    "数式と図を含む説明を書いて",
    "テストを足して、結果を報告して",
];

/// 応答の雛形（i 番目）。
fn answer(i: usize) -> String {
    match i % 6 {
        0 => "並べ替えは **ワンクリックで切り替え** にします。\n\n- 更新順: `updated_at` の新しい順\n- プロジェクト順: プロジェクト名 → 新しい順\n\n詳しくは [PLAN.md](https://example.com/plan) を参照してください。".into(),
        1 => "原因は `unwrap()` でした。\n\n```rust\nlet value = map.get(key).unwrap(); // ← ここで panic\n```\n\n`get` が `None` を返す場合を扱うよう直します:\n\n```rust\nlet Some(value) = map.get(key) else {\n    return Err(Error::NotFound(key.to_owned()));\n};\n```".into(),
        2 => "| 手順 | コマンド | 説明 |\n|---|---|---|\n| 1 | `cargo test` | 単体テスト |\n| 2 | `cargo build --release` | リリースビルド |\n| 3 | `scripts/bundle.sh` | `.app` を作る |\n\n表の後の文章です。".into(),
        3 => "再接続は **1・2・5・10・30 秒** の間隔で行います。\n\n> 実行中のターンの続きは gateway が送らないので、繋ぎ直したら履歴を取り直します。\n\n1. 切れたことを表示する\n2. 間隔を空けて繋ぎ直す\n3. 履歴を取り直す".into(),
        4 => "エネルギーは $E = mc^2$ です。積分の例:\n\n$$\\int_0^1 x^2\\,dx = \\frac{1}{3}$$\n\n図（mermaid）:\n\n```mermaid\ngraph LR\n  A[依頼] --> B{承認?}\n  B -->|Approve| C[実行]\n  B -->|Deny| D[別の手段]\n```".into(),
        _ => "テストを 3 件足しました。\n\n```text\ntest transcript::tests::approve_flow ... ok\ntest transcript::tests::abort_flow ... ok\ntest transcript::tests::history ... ok\n```\n\nすべて成功しています ✅".into(),
    }
}

/// デモの会話の履歴（ZeroClaw の形）。`count` 件（500 件の長い会話にも使う）。
pub fn demo_history(count: usize, seed: usize) -> Vec<Message> {
    let mut out = Vec::with_capacity(count);
    let mut i = 0usize;
    while out.len() < count {
        let k = seed + i;
        let minute = (i / 2) % 60;
        out.push(Message {
            role: Role::User,
            content: format!(
                "[CURRENT DATE & TIME: 2026-12-08 {:02}:{minute:02}:00 +09:00]\n\n{}",
                9 + (i / 120) % 12,
                QUESTIONS.get(k % QUESTIONS.len()).copied().unwrap_or("")
            ),
            created_at: None,
        });
        if out.len() >= count {
            break;
        }
        // 3 回に 1 回は道具を使う（XML の呼び出し → 結果 → 応答）
        if k % 3 == 1 && out.len() + 3 <= count {
            out.push(Message {
                role: Role::Assistant,
                content: "ファイルを確認します。\n<tool_call>\n{\"name\": \"file_read\", \"arguments\": {\"path\": \"src/main.rs\", \"limit\": 20}}\n</tool_call>".into(),
                created_at: None,
            });
            out.push(Message {
                role: Role::User,
                content: "[Tool results]\n[Tool attachments: 0]\n<tool_result name=\"file_read\">\n1: fn main() {\n2:     let map = std::collections::HashMap::<String, i32>::new();\n3:     let value = map.get(\"key\").unwrap();\n4: }\n</tool_result>\n".into(),
                created_at: None,
            });
        }
        out.push(Message {
            role: Role::Assistant,
            content: answer(k),
            created_at: None,
        });
        i += 1;
    }
    out.truncate(count);
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use teraclaw_core::model::HistoryItem;
    use teraclaw_core::transcript::{ItemBody, Transcript};

    use super::{demo_answer, demo_history};

    #[test]
    fn history_has_requested_size_and_parses_into_tools() {
        let h = demo_history(500, 0);
        assert_eq!(h.len(), 500);
        let items = teraclaw_zeroclaw::wire::history_items(&h);
        assert!(
            items
                .iter()
                .any(|i| matches!(i, HistoryItem::ToolCall { .. }))
        );
        assert!(items.iter().all(|i| match i {
            HistoryItem::User { text, .. } => !text.starts_with("[CURRENT"),
            _ => true,
        }));
        let t = Transcript::from_history(&items);
        assert!(
            t.items()
                .iter()
                .any(|it| matches!(&it.body, ItemBody::Tool(x) if x.output.is_some()))
        );
    }

    #[test]
    fn approval_command_is_longer_than_the_gateway_summary() {
        use super::{SHELL_COMMAND, gateway_summary_value};
        assert!(SHELL_COMMAND.chars().count() > 80);
        let cut = gateway_summary_value(SHELL_COMMAND);
        assert!(cut.ends_with('…'));
        assert_eq!(cut.chars().count(), 81);
        assert_eq!(gateway_summary_value("date"), "date");
    }

    #[test]
    fn answer_is_long_enough_for_streaming() {
        assert!(demo_answer().chars().count() > 1_500);
    }
}
