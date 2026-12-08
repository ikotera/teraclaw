//! 機能の問い合わせ。アダプターは起動時に「持っている機能」を返し、画面は無い機能を隠す。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 窓口が扱う機能。gateway ごとに有無が違う。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    /// プロジェクトという単位を gateway が持つ（無ければ teraclaw 側で持つ）。
    Projects,
    /// Session List。
    SessionList,
    /// Session History。
    SessionHistory,
    /// 動作中かどうかを外から問い合わせられる。
    RunningState,
    /// 承認待ちを外から（接続していなくても）知れる。
    ApprovalState,
    /// Send Request。
    SendRequest,
    /// 応答のIncremental Streaming（細かいチャンク）。
    IncrementalStreaming,
    /// Tool Callsの開始と結果。
    ToolCalls,
    /// 承認の要求と応答。
    Approvals,
    /// 取り消し。
    Abort,
    /// Skills。
    Skills,
    /// Scheduled Jobs。
    ScheduledJobs,
    /// Read Config。
    ConfigRead,
    /// 枠（Claude Max など）の残量。
    QuotaRemaining,
    /// 会話ごとのトークン・費用。
    TokenUsage,
    /// 会話のFull-Text Search。
    FullTextSearch,
    /// Session Working Folderを gateway が覚えている。
    SessionCwd,
    /// Subagent Progress。
    SubagentProgress,
}

impl Feature {
    /// すべての機能（表示の順）。
    pub const ALL: [Feature; 18] = [
        Feature::SessionList,
        Feature::SessionHistory,
        Feature::RunningState,
        Feature::ApprovalState,
        Feature::SendRequest,
        Feature::IncrementalStreaming,
        Feature::ToolCalls,
        Feature::Approvals,
        Feature::Abort,
        Feature::Skills,
        Feature::ScheduledJobs,
        Feature::ConfigRead,
        Feature::QuotaRemaining,
        Feature::TokenUsage,
        Feature::FullTextSearch,
        Feature::Projects,
        Feature::SessionCwd,
        Feature::SubagentProgress,
    ];

    /// 日本語の表示名。
    pub fn label(self) -> &'static str {
        match self {
            Feature::Projects => "Projects",
            Feature::SessionList => "Session List",
            Feature::SessionHistory => "Session History",
            Feature::RunningState => "Running State",
            Feature::ApprovalState => "Approval State",
            Feature::SendRequest => "Send Request",
            Feature::IncrementalStreaming => "Incremental Streaming",
            Feature::ToolCalls => "Tool Calls",
            Feature::Approvals => "Approvals",
            Feature::Abort => "Abort",
            Feature::Skills => "Skills",
            Feature::ScheduledJobs => "Scheduled Jobs",
            Feature::ConfigRead => "Read Config",
            Feature::QuotaRemaining => "Quota Remaining",
            Feature::TokenUsage => "Token Usage",
            Feature::FullTextSearch => "Full-Text Search",
            Feature::SessionCwd => "Session Working Folder",
            Feature::SubagentProgress => "Subagent Progress",
        }
    }
}

/// 機能の対応の度合い。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "support", rename_all = "snake_case")]
pub enum Support {
    Supported,
    /// 一部だけ（制限を `note` に書く）。
    Partial {
        note: String,
    },
    /// 未対応（理由・代わりの手段を `note` に書く）。
    Unsupported {
        note: String,
    },
}

impl Support {
    pub fn is_usable(&self) -> bool {
        !matches!(self, Support::Unsupported { .. })
    }

    /// 表示用の印と日本語の名前。
    pub fn label(&self) -> &'static str {
        match self {
            Support::Supported => "Supported",
            Support::Partial { .. } => "Partial",
            Support::Unsupported { .. } => "Not supported",
        }
    }

    pub fn note(&self) -> Option<&str> {
        match self {
            Support::Supported => None,
            Support::Partial { note } | Support::Unsupported { note } => Some(note),
        }
    }
}

/// アダプターが持つ機能の一覧。載っていない機能は「未対応」とみなす。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    features: BTreeMap<Feature, Support>,
}

impl Capabilities {
    pub fn new() -> Self {
        Self::default()
    }

    /// 機能を登録する（同じ機能は上書き）。
    pub fn with(mut self, feature: Feature, support: Support) -> Self {
        self.features.insert(feature, support);
        self
    }

    pub fn supported(self, feature: Feature) -> Self {
        self.with(feature, Support::Supported)
    }

    pub fn partial(self, feature: Feature, note: impl Into<String>) -> Self {
        self.with(feature, Support::Partial { note: note.into() })
    }

    pub fn unsupported(self, feature: Feature, note: impl Into<String>) -> Self {
        self.with(feature, Support::Unsupported { note: note.into() })
    }

    /// 機能の対応の度合い（登録されていなければ未対応）。
    pub fn get(&self, feature: Feature) -> Support {
        self.features
            .get(&feature)
            .cloned()
            .unwrap_or(Support::Unsupported {
                note: String::new(),
            })
    }

    /// 使える（対応・一部）か。
    pub fn has(&self, feature: Feature) -> bool {
        self.get(feature).is_usable()
    }

    /// [`Feature::ALL`] の順に、機能と対応の度合いを並べる。
    pub fn iter_all(&self) -> impl Iterator<Item = (Feature, Support)> + '_ {
        Feature::ALL.into_iter().map(|f| (f, self.get(f)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Capabilities, Feature, Support};

    #[test]
    fn missing_feature_is_unsupported() {
        let caps = Capabilities::new()
            .supported(Feature::SessionList)
            .partial(Feature::IncrementalStreaming, "One per turn");
        assert!(caps.has(Feature::SessionList));
        assert!(caps.has(Feature::IncrementalStreaming));
        assert!(!caps.has(Feature::QuotaRemaining));
        assert_eq!(caps.get(Feature::QuotaRemaining).label(), "Not supported");
        assert_eq!(caps.iter_all().count(), Feature::ALL.len());
    }

    #[test]
    fn all_lists_every_feature_once() {
        let mut v = Feature::ALL.to_vec();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), Feature::ALL.len());
        assert!(matches!(
            Capabilities::new().get(Feature::Projects),
            Support::Unsupported { .. }
        ));
    }
}
