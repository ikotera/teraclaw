//! 機能の問い合わせ。アダプターは起動時に「持っている機能」を返し、画面は無い機能を隠す。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 窓口が扱う機能。gateway ごとに有無が違う。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    /// プロジェクトという単位を gateway が持つ（無ければ teraclaw 側で持つ）。
    Projects,
    /// 会話の一覧。
    SessionList,
    /// 会話の履歴。
    SessionHistory,
    /// 動作中かどうかを外から問い合わせられる。
    RunningState,
    /// 承認待ちを外から（接続していなくても）知れる。
    ApprovalState,
    /// 依頼の送信。
    SendRequest,
    /// 応答の逐次の流し込み（細かいチャンク）。
    IncrementalStreaming,
    /// 道具の呼び出しの開始と結果。
    ToolCalls,
    /// 承認の要求と応答。
    Approvals,
    /// 取り消し。
    Abort,
    /// スキルの一覧。
    Skills,
    /// 定期実行の一覧。
    ScheduledJobs,
    /// 設定の読み取り。
    ConfigRead,
    /// 枠（Claude Max など）の残量。
    QuotaRemaining,
    /// 会話ごとのトークン・費用。
    TokenUsage,
    /// 会話の全文検索。
    FullTextSearch,
    /// 会話の作業フォルダを gateway が覚えている。
    SessionCwd,
    /// サブエージェントの進み具合。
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
    pub fn label_ja(self) -> &'static str {
        match self {
            Feature::Projects => "プロジェクト",
            Feature::SessionList => "会話の一覧",
            Feature::SessionHistory => "会話の履歴",
            Feature::RunningState => "動作中の問い合わせ",
            Feature::ApprovalState => "承認待ちの問い合わせ",
            Feature::SendRequest => "依頼の送信",
            Feature::IncrementalStreaming => "逐次の流し込み",
            Feature::ToolCalls => "道具の呼び出し",
            Feature::Approvals => "承認",
            Feature::Abort => "取り消し",
            Feature::Skills => "スキルの一覧",
            Feature::ScheduledJobs => "定期実行の一覧",
            Feature::ConfigRead => "設定の読み取り",
            Feature::QuotaRemaining => "枠の残量",
            Feature::TokenUsage => "トークン",
            Feature::FullTextSearch => "全文検索",
            Feature::SessionCwd => "会話の作業フォルダ",
            Feature::SubagentProgress => "サブエージェントの進み具合",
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
    pub fn label_ja(&self) -> &'static str {
        match self {
            Support::Supported => "対応",
            Support::Partial { .. } => "一部",
            Support::Unsupported { .. } => "未対応",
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
            .partial(Feature::IncrementalStreaming, "1ターン1個");
        assert!(caps.has(Feature::SessionList));
        assert!(caps.has(Feature::IncrementalStreaming));
        assert!(!caps.has(Feature::QuotaRemaining));
        assert_eq!(caps.get(Feature::QuotaRemaining).label_ja(), "未対応");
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
