//! ZeroClaw gateway の機能（docs/s0/zeroclaw/notes.md §5 の対応表から）。

use teraclaw_core::{Capabilities, Feature};

/// ZeroClaw（フォーク `ikotera-v0.6.0` 相当、gateway 0.9.0、提供元 claude_cli）の機能。
pub fn zeroclaw_capabilities() -> Capabilities {
    Capabilities::new()
        .supported(Feature::SessionList)
        .partial(
            Feature::SessionHistory,
            "Message text only. Tool calls are not included, and every timestamp is the save time",
        )
        .supported(Feature::RunningState)
        .unsupported(
            Feature::ApprovalState,
            "Approval requests are only visible through approval_request on a connected WebSocket",
        )
        .supported(Feature::SendRequest)
        .unsupported(
            Feature::IncrementalStreaming,
            "claude_cli emits one chunk per turn (just before completion)",
        )
        .partial(
            Feature::ToolCalls,
            "Start and result only. No duration or success flag",
        )
        .partial(
            Feature::Approvals,
            "Can only be answered on a connected WebSocket. Denied automatically after 120 seconds",
        )
        .supported(Feature::Abort)
        .supported(Feature::Skills)
        .supported(Feature::ScheduledJobs)
        .supported(Feature::ConfigRead)
        .unsupported(
            Feature::QuotaRemaining,
            "The gateway does not report remaining quota (the fork needs an addition)",
        )
        .unsupported(
            Feature::TokenUsage,
            "claude_cli discards usage (the token count in done is null)",
        )
        .unsupported(
            Feature::FullTextSearch,
            "No REST endpoint for full-text search",
        )
        .unsupported(
            Feature::Projects,
            "The gateway has no projects. teraclaw keeps the session-to-folder mapping",
        )
        .unsupported(
            Feature::SessionCwd,
            "cwd is only passed at connect time and is not stored",
        )
        .unsupported(Feature::SubagentProgress, "Unverified")
}
