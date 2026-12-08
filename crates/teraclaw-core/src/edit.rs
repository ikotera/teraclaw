//! 会話の一覧での変更（プロジェクトへの割り当て・アーカイブ）と、その取り消し。
//!
//! 変更は「計画（[`SessionEdit`]）→ 記録（[`EditJournal`] に逆の操作を積む）→ 実行 → 取り消し」
//! の順に扱う。保存（ファイルへの書き込み）は呼び出し側が、返した [`Touched`] を見て行う
//! （GUI は UI のスレッドの外で書く）。

use crate::archive::{ArchiveStore, SessionKey};
use crate::project::{ProjectStore, StoreError};

/// 1つの変更。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionEdit {
    /// アーカイブに入れる（`true`）・戻す（`false`）。
    Archive { key: SessionKey, archived: bool },
    /// プロジェクトに割り当てる（`None` は未分類に戻す）。
    Assign {
        key: SessionKey,
        project: Option<String>,
    },
}

impl SessionEdit {
    /// 画面に出す短い説明（「取り消す」の文言に使う）。
    pub fn label(&self) -> String {
        match self {
            SessionEdit::Archive { archived: true, .. } => "Archive".into(),
            SessionEdit::Archive {
                archived: false, ..
            } => "Unarchive".into(),
            SessionEdit::Assign {
                project: Some(p), ..
            } => format!("Assign to “{p}”"),
            SessionEdit::Assign { project: None, .. } => "Unassign".into(),
        }
    }
}

/// どの保管庫を変えたか（保存が要るもの）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    pub projects: bool,
    pub archive: bool,
}

/// 変更を当て、元に戻すための逆の変更を返す（何も変わらなければ `None`）。
pub fn apply_edit(
    edit: &SessionEdit,
    projects: &mut ProjectStore,
    archive: &mut ArchiveStore,
) -> Result<Option<(SessionEdit, Touched)>, StoreError> {
    match edit {
        SessionEdit::Archive { key, archived } => {
            if archive.set_archived(key, *archived) {
                Ok(Some((
                    SessionEdit::Archive {
                        key: key.clone(),
                        archived: !archived,
                    },
                    Touched {
                        projects: false,
                        archive: true,
                    },
                )))
            } else {
                Ok(None)
            }
        }
        SessionEdit::Assign { key, project } => {
            let before = projects
                .project_of(&key.backend, &key.session_id)
                .map(str::to_owned);
            if before.as_deref() == project.as_deref() {
                return Ok(None);
            }
            match project {
                Some(p) => {
                    projects.assign(&key.backend, &key.session_id, p)?;
                }
                None => {
                    projects.unassign(&key.backend, &key.session_id);
                }
            }
            Ok(Some((
                SessionEdit::Assign {
                    key: key.clone(),
                    project: before,
                },
                Touched {
                    projects: true,
                    archive: false,
                },
            )))
        }
    }
}

/// 取り消しの記録（新しいものが後ろ）。上限を超えたら古いものから捨てる。
#[derive(Clone, Debug, Default)]
pub struct EditJournal {
    undo: Vec<(SessionEdit, SessionEdit)>,
}

/// 取り消しの記録に残す件数の上限。
pub const JOURNAL_LIMIT: usize = 100;

impl EditJournal {
    pub fn new() -> Self {
        Self::default()
    }

    /// 変更を当てて記録する。変わったら `Some(Touched)`。
    pub fn apply(
        &mut self,
        edit: SessionEdit,
        projects: &mut ProjectStore,
        archive: &mut ArchiveStore,
    ) -> Result<Option<Touched>, StoreError> {
        let Some((inverse, touched)) = apply_edit(&edit, projects, archive)? else {
            return Ok(None);
        };
        self.undo.push((edit, inverse));
        if self.undo.len() > JOURNAL_LIMIT {
            self.undo.remove(0);
        }
        Ok(Some(touched))
    }

    /// 直前の変更の説明（取り消せるものが無ければ `None`）。
    pub fn last_label(&self) -> Option<String> {
        self.undo.last().map(|(e, _)| e.label())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// 直前の変更を取り消す。取り消した変更と、保存の要る保管庫を返す。
    pub fn undo(
        &mut self,
        projects: &mut ProjectStore,
        archive: &mut ArchiveStore,
    ) -> Result<Option<(SessionEdit, Touched)>, StoreError> {
        let Some((edit, inverse)) = self.undo.pop() else {
            return Ok(None);
        };
        match apply_edit(&inverse, projects, archive) {
            Ok(Some((_, touched))) => Ok(Some((edit, touched))),
            // 既に元の状態（ほかの操作で戻っていた）なら、記録だけ消す
            Ok(None) => Ok(Some((edit, Touched::default()))),
            Err(e) => {
                // 失敗したら記録を戻す（もう一度試せるように）
                self.undo.push((edit, inverse));
                Err(e)
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::Path;

    use super::{EditJournal, JOURNAL_LIMIT, SessionEdit, Touched};
    use crate::archive::{ArchiveStore, SessionKey};
    use crate::project::{ProjectStore, StoreError};

    fn stores() -> (ProjectStore, ArchiveStore) {
        let mut p = ProjectStore::empty(Path::new("/nonexistent-teraclaw-test"));
        p.add_project("アルファ", Path::new("/p/a")).unwrap();
        p.add_project("beta", Path::new("/p/b")).unwrap();
        (p, ArchiveStore::in_memory())
    }

    #[test]
    fn archive_and_undo() {
        let (mut p, mut a) = stores();
        let mut j = EditJournal::new();
        let k = SessionKey::new("zeroclaw", "s1");
        let t = j
            .apply(
                SessionEdit::Archive {
                    key: k.clone(),
                    archived: true,
                },
                &mut p,
                &mut a,
            )
            .unwrap();
        assert_eq!(
            t,
            Some(Touched {
                projects: false,
                archive: true
            })
        );
        assert!(a.is_archived(&k));
        assert_eq!(j.last_label().as_deref(), Some("Archive"));
        // 同じ操作は記録しない
        let again = j
            .apply(
                SessionEdit::Archive {
                    key: k.clone(),
                    archived: true,
                },
                &mut p,
                &mut a,
            )
            .unwrap();
        assert_eq!(again, None);
        let (undone, _) = j.undo(&mut p, &mut a).unwrap().unwrap();
        assert!(matches!(
            undone,
            SessionEdit::Archive { archived: true, .. }
        ));
        assert!(!a.is_archived(&k));
        assert!(!j.can_undo());
        assert!(j.undo(&mut p, &mut a).unwrap().is_none());
    }

    #[test]
    fn assign_reassign_and_undo_back_to_unassigned() {
        let (mut p, mut a) = stores();
        let mut j = EditJournal::new();
        let k = SessionKey::new("zeroclaw", "s2");
        j.apply(
            SessionEdit::Assign {
                key: k.clone(),
                project: Some("アルファ".into()),
            },
            &mut p,
            &mut a,
        )
        .unwrap();
        j.apply(
            SessionEdit::Assign {
                key: k.clone(),
                project: Some("beta".into()),
            },
            &mut p,
            &mut a,
        )
        .unwrap();
        assert_eq!(p.project_of("zeroclaw", "s2"), Some("beta"));
        assert_eq!(j.last_label().as_deref(), Some("Assign to “beta”"));
        j.undo(&mut p, &mut a).unwrap();
        assert_eq!(p.project_of("zeroclaw", "s2"), Some("アルファ"));
        j.undo(&mut p, &mut a).unwrap();
        assert_eq!(p.project_of("zeroclaw", "s2"), None);
    }

    #[test]
    fn unknown_project_is_rejected_and_not_recorded() {
        let (mut p, mut a) = stores();
        let mut j = EditJournal::new();
        let err = j
            .apply(
                SessionEdit::Assign {
                    key: SessionKey::new("zeroclaw", "s3"),
                    project: Some("無い".into()),
                },
                &mut p,
                &mut a,
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::UnknownProject(_)));
        assert!(!j.can_undo());
    }

    #[test]
    fn journal_is_bounded() {
        let (mut p, mut a) = stores();
        let mut j = EditJournal::new();
        for i in 0..(JOURNAL_LIMIT + 10) {
            j.apply(
                SessionEdit::Archive {
                    key: SessionKey::new("z", i.to_string()),
                    archived: true,
                },
                &mut p,
                &mut a,
            )
            .unwrap();
        }
        let mut n = 0;
        while j.undo(&mut p, &mut a).unwrap().is_some() {
            n += 1;
        }
        assert_eq!(n, JOURNAL_LIMIT);
        // 古い 10 件はアーカイブのまま
        assert_eq!(a.len(), 10);
    }
}
