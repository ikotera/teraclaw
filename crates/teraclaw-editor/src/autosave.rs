//! 自動保存の判定（R-029。S4c）: いつ保存してよいか。画面はこの判定が `Ok` のときだけ、普通の保存と
//! 同じ安全な保存（衝突の判定・記録）を、記録の種類 [`RecordKind::AutoSave`] で呼ぶ。
//!
//! - 既定は「フォーカスが外れたら」（Q20。Zed の `on_focus_change` と同じ考え方）
//! - 保存しないとき: 変更が無い、読み込みの前、読み取り専用（大きすぎる・権限が無い・ロック）、
//!   衝突や外の変更の帯が出ている（利用者が選ぶまで書かない）、保存中、差分のタブ、開けなかったファイル。
//!   UTF-8 でないファイル・バイナリは S4a の判定で開かないので、ここには来ない
//! - 続けての自動保存は記録を 1 件にまとめる（[`crate::save`] の [`MERGE_IDLE`]・[`MERGE_SPAN`]）
//!
//! [`RecordKind::AutoSave`]: crate::history::RecordKind::AutoSave

use std::time::Duration;

/// 自動保存の方式（設定ファイルの `editor.autosave`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutosaveMode {
    Off,
    /// エディタからフォーカスが外れたら（窓が裏に回ったとき・タブを替えたときを含む）。既定。
    #[default]
    OnFocusChange,
    /// 窓が裏に回ったときだけ。
    OnWindowChange,
    /// 編集が止まってこの時間が経ったら。
    AfterDelay(Duration),
}

impl AutosaveMode {
    pub fn label(self) -> String {
        match self {
            AutosaveMode::Off => "off".into(),
            AutosaveMode::OnFocusChange => "on_focus_change".into(),
            AutosaveMode::OnWindowChange => "on_window_change".into(),
            AutosaveMode::AfterDelay(d) => format!("after_delay({}ms)", d.as_millis()),
        }
    }
}

/// 自動保存のきっかけ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// エディタからフォーカスが外れた（ほかの区画・タブを選んだ）。
    FocusLost,
    /// 窓が裏に回った。
    WindowDeactivated,
    /// 最後の編集から設定の時間が経った。
    Idle,
}

/// タブの状態（画面が集めて渡す）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabFacts {
    pub dirty: bool,
    pub loaded: bool,
    pub read_only: bool,
    /// 衝突・外の変更・エラーの帯が出ている。
    pub banner: bool,
    pub busy: bool,
    pub diff_tab: bool,
    pub load_error: bool,
}

/// 保存しない理由（記録用。画面には出さない）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    Off,
    /// この方式ではこのきっかけで保存しない。
    NotThisTrigger,
    NotDirty,
    NotLoaded,
    ReadOnly,
    /// 帯（衝突・外の変更・失敗）で利用者の選択を待っている。
    WaitingForUser,
    Busy,
    NotAFileTab,
}

impl Skip {
    pub fn label(self) -> &'static str {
        match self {
            Skip::Off => "off",
            Skip::NotThisTrigger => "not_this_trigger",
            Skip::NotDirty => "not_dirty",
            Skip::NotLoaded => "not_loaded",
            Skip::ReadOnly => "read_only",
            Skip::WaitingForUser => "waiting_for_user",
            Skip::Busy => "busy",
            Skip::NotAFileTab => "not_a_file_tab",
        }
    }
}

/// 保存してよいか。
pub fn decide(mode: AutosaveMode, trigger: Trigger, t: TabFacts) -> Result<(), Skip> {
    let fires = match (mode, trigger) {
        (AutosaveMode::Off, _) => return Err(Skip::Off),
        (AutosaveMode::OnFocusChange, Trigger::FocusLost | Trigger::WindowDeactivated) => true,
        (AutosaveMode::OnWindowChange, Trigger::WindowDeactivated) => true,
        (AutosaveMode::AfterDelay(_), Trigger::Idle) => true,
        _ => false,
    };
    if !fires {
        return Err(Skip::NotThisTrigger);
    }
    if t.diff_tab || t.load_error {
        return Err(Skip::NotAFileTab);
    }
    if !t.loaded {
        return Err(Skip::NotLoaded);
    }
    if !t.dirty {
        return Err(Skip::NotDirty);
    }
    if t.read_only {
        return Err(Skip::ReadOnly);
    }
    if t.banner {
        return Err(Skip::WaitingForUser);
    }
    if t.busy {
        return Err(Skip::Busy);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editable() -> TabFacts {
        TabFacts {
            dirty: true,
            loaded: true,
            ..TabFacts::default()
        }
    }

    #[test]
    fn modes_fire_on_their_triggers_only() {
        let t = editable();
        use AutosaveMode::*;
        use Trigger::*;
        let delay = AfterDelay(Duration::from_millis(1000));
        let table = [
            (Off, FocusLost, Err(Skip::Off)),
            (Off, Idle, Err(Skip::Off)),
            (OnFocusChange, FocusLost, Ok(())),
            (OnFocusChange, WindowDeactivated, Ok(())),
            (OnFocusChange, Idle, Err(Skip::NotThisTrigger)),
            (OnWindowChange, WindowDeactivated, Ok(())),
            (OnWindowChange, FocusLost, Err(Skip::NotThisTrigger)),
            (delay, Idle, Ok(())),
            (delay, FocusLost, Err(Skip::NotThisTrigger)),
        ];
        for (mode, trigger, want) in table {
            assert_eq!(decide(mode, trigger, t), want, "{mode:?} {trigger:?}");
        }
    }

    #[test]
    fn unsafe_states_never_save() {
        let m = AutosaveMode::OnFocusChange;
        let tr = Trigger::FocusLost;
        let cases = [
            (
                TabFacts {
                    dirty: false,
                    ..editable()
                },
                Skip::NotDirty,
            ),
            (
                TabFacts {
                    loaded: false,
                    ..editable()
                },
                Skip::NotLoaded,
            ),
            (
                TabFacts {
                    read_only: true,
                    ..editable()
                },
                Skip::ReadOnly,
            ),
            (
                TabFacts {
                    banner: true,
                    ..editable()
                },
                Skip::WaitingForUser,
            ),
            (
                TabFacts {
                    busy: true,
                    ..editable()
                },
                Skip::Busy,
            ),
            (
                TabFacts {
                    diff_tab: true,
                    ..editable()
                },
                Skip::NotAFileTab,
            ),
            (
                TabFacts {
                    load_error: true,
                    ..editable()
                },
                Skip::NotAFileTab,
            ),
        ];
        for (facts, want) in cases {
            assert_eq!(decide(m, tr, facts), Err(want), "{facts:?}");
        }
    }

    #[test]
    fn labels() {
        assert_eq!(AutosaveMode::default().label(), "on_focus_change");
        assert_eq!(
            AutosaveMode::AfterDelay(Duration::from_millis(250)).label(),
            "after_delay(250ms)"
        );
        assert_eq!(Skip::WaitingForUser.label(), "waiting_for_user");
    }
}
