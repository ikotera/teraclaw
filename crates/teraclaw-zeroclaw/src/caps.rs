//! ZeroClaw gateway の機能（docs/s0/zeroclaw/notes.md §5 の対応表から）。

use teraclaw_core::{Capabilities, Feature};

/// ZeroClaw（フォーク `ikotera-v0.6.0` 相当、gateway 0.9.0、提供元 claude_cli）の機能。
pub fn zeroclaw_capabilities() -> Capabilities {
    Capabilities::new()
        .supported(Feature::SessionList)
        .partial(
            Feature::SessionHistory,
            "発言の本文だけ。道具の呼び出しは含まれず、時刻は全件が保存時刻",
        )
        .supported(Feature::RunningState)
        .unsupported(
            Feature::ApprovalState,
            "承認待ちは接続中の WebSocket の approval_request でだけ分かる",
        )
        .supported(Feature::SendRequest)
        .unsupported(
            Feature::IncrementalStreaming,
            "claude_cli は1ターンに1個の chunk（完了の直前）",
        )
        .partial(Feature::ToolCalls, "開始と結果だけ。実行時間・成否は無い")
        .partial(
            Feature::Approvals,
            "接続中の WebSocket でだけ応答できる。120 秒で自動拒否",
        )
        .supported(Feature::Abort)
        .supported(Feature::Skills)
        .supported(Feature::ScheduledJobs)
        .supported(Feature::ConfigRead)
        .unsupported(
            Feature::QuotaRemaining,
            "gateway が枠の残量を出さない（フォーク側に追加が要る）",
        )
        .unsupported(
            Feature::TokenUsage,
            "claude_cli は使用量を捨てている（done のトークンは null）",
        )
        .unsupported(Feature::FullTextSearch, "全文検索の REST が無い")
        .unsupported(
            Feature::Projects,
            "gateway にプロジェクトは無い。teraclaw が会話とフォルダの対応を持つ",
        )
        .unsupported(Feature::SessionCwd, "cwd は接続時に渡すだけで保存されない")
        .unsupported(Feature::SubagentProgress, "未確認")
}
