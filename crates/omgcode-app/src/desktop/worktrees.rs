//! Session worktrees in the desktop (ADR-0164): a new session in its own
//! worktree, and the offer to remove an archived session's worktree.

use std::sync::atomic::AtomicBool;

use omgcode_core::policy::WorkspaceId;
use omgcode_core::session::SessionJournal;
use omgcode_core::session_index::{IndexedSession, IndexedState};
use omgcode_core::session_worktree::{
    self, SessionWorktreeError, WorktreeCreateRequest, create_session_worktree,
    remove_session_worktree,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::DesktopService;
use super::error::DesktopError;
use super::sessions::refreshed_summary;
use super::settings_changes::{ChangeGuard, Confirmation, SettingsPrompt, confirm};
use super::wire::{SessionCreateRequest, SessionSummary};
use omgcode_core::git_write::BranchOutcome;

/// An archived session's worktree the `main` window may offer to remove.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WorktreeOffer {
    /// The worktree folder, for display only.
    pub folder: String,
    /// The worktree's branch, without `refs/heads/`.
    pub branch: String,
}

/// Arguments of `worktree_remove`. The session names the worktree; the
/// webview supplies no path.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorktreeRemoveRequest {
    /// The archived session whose worktree to remove.
    pub session_id: Uuid,
    /// Delete the branch when it is merged into the parent's `HEAD`.
    pub delete_branch: bool,
}

/// What a removal did.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WorktreeRemoval {
    /// `deleted`, `kept`, `kept_not_merged`, `kept_no_identity`, or
    /// `kept_unavailable`.
    pub branch: &'static str,
}

impl DesktopError {
    /// Map a session worktree failure to its stable code and a message that
    /// names no path.
    pub(crate) fn from_worktree(error: &SessionWorktreeError) -> Self {
        match error {
            SessionWorktreeError::Control(control) => Self::from_control(control),
            SessionWorktreeError::Fetch(message) => {
                Self::execution("worktree_fetch_failed", message.clone())
            }
            SessionWorktreeError::Cancelled => Self::cancelled(),
            other if other.code() == "git_worker_not_granted" => Self::execution(
                other.code(),
                format!(
                    "{other}. A new copy of OMGCode needs new grants: in Settings, open Sandbox \
                     grants and choose Repair sandbox access."
                ),
            ),
            other => Self::execution(other.code(), other.to_string()),
        }
    }
}

impl DesktopService {
    /// Create the session in a new worktree of `parent` (ADR-0164): the
    /// worktree is created first, then the session journal in the worktree
    /// workspace. A journal that cannot be created removes the worktree
    /// again.
    pub(super) fn session_create_in_worktree(
        &self,
        parent: WorkspaceId,
        request: SessionCreateRequest,
    ) -> Result<SessionSummary, DesktopError> {
        let inner = &self.inner;
        // A provider choice already holds the guard in `session_create`.
        let _guard = request
            .setup
            .is_none()
            .then(|| ChangeGuard::take(&inner.settings_change))
            .transpose()?;
        let program = inner.claude_code.relay.clone().ok_or_else(|| {
            DesktopError::execution(
                "git_worker_unavailable",
                "The omgcode program beside the desktop application is missing, so no \
                 worktree can be created.",
            )
        })?;
        omgcode_core::session::validate_title(&request.title)
            .map_err(|error| DesktopError::from_session(&error))?;
        // The provider choice is redeemed before the fetch and checkout,
        // which can outlast its lifetime; the guard held for the whole
        // creation keeps the settings it was checked against.
        let setup = request
            .setup
            .map(|setup| inner.take_session_setup(setup))
            .transpose()?
            .flatten();
        let created = create_session_worktree(
            &inner.data_root,
            &WorktreeCreateRequest {
                parent,
                title: &request.title,
                program: &program,
                fetch: request.fetch,
            },
            &AtomicBool::new(false),
        )
        .map_err(|error| DesktopError::from_worktree(&error))?;
        let journal = match setup {
            None => SessionJournal::create_with_workspace_id(
                &inner.data_root,
                &created.path,
                &request.title,
                created.workspace_id,
            )
            .map_err(|error| DesktopError::from_session(&error)),
            Some(record) => SessionJournal::create_with_workspace_id_and_prepare(
                &inner.data_root,
                &created.path,
                &request.title,
                created.workspace_id,
                |session_id| {
                    inner.update_session_record(session_id, |_| record)?;
                    Ok::<_, DesktopError>(())
                },
            ),
        };
        let journal = match journal {
            Ok(journal) => journal,
            Err(error) => {
                return Err(self.undo_worktree(created.workspace_id, &program, error));
            }
        };
        let session_id = journal.snapshot().session_id;
        drop(journal);
        refreshed_summary(inner, session_id)
    }

    /// Take back the worktree of a session whose journal could not be
    /// created, and return `error` with what was left. A journal can exist
    /// even though its creation failed, such as when its folder could not be
    /// synced: then the worktree is kept for that session.
    fn undo_worktree(
        &self,
        workspace: WorkspaceId,
        program: &std::path::Path,
        error: DesktopError,
    ) -> DesktopError {
        let inner = &self.inner;
        // A journal whose workspace cannot be read, busy or unreadable, may
        // be the failed one, so it keeps the worktree too.
        let journal_left = inner.with_index(|state| {
            if !state.refresh_complete()? {
                return Ok(true);
            }
            let ours = state
                .index
                .workspace_sessions(*workspace.as_uuid())
                .map_err(|error| DesktopError::from_index(&error))?;
            let unknown = state
                .index
                .unidentified_sessions()
                .map_err(|error| DesktopError::from_index(&error))?;
            Ok(!ours.is_empty() || !unknown.is_empty())
        });
        if !matches!(journal_left, Ok(false)) {
            return error.with_note(&format!(
                "The new worktree, workspace {workspace}, was kept because a session may use it."
            ));
        }
        // The worktree is new and clean, and its branch is at the base with
        // no commit of its own, so this removes both, with or without a Git
        // identity; a branch checked out elsewhere since stays.
        match remove_session_worktree(
            &inner.data_root,
            workspace,
            program,
            true,
            &AtomicBool::new(false),
        ) {
            Ok(removed) if removed.branch == BranchOutcome::Deleted => error,
            Ok(_) => error.recoded(
                "worktree_branch_kept",
                "The new worktree was removed, but its branch was kept because it could not be \
                 deleted; delete it with your own Git if you do not want it.",
            ),
            // The same code a failed creation's cleanup reports in core.
            Err(_) => error.recoded(
                "worktree_cleanup_incomplete",
                &format!(
                    "The new worktree, workspace {workspace}, could not be removed; remove it \
                     with `omgcode workspace remove-worktree {workspace}`."
                ),
            ),
        }
    }

    /// `main` only. The worktree of an archived session that no other active
    /// session uses, which the window may offer to remove; `None` otherwise.
    ///
    /// # Errors
    ///
    /// `not_found`, `busy`, or `control`.
    pub fn worktree_offer(&self, session_id: Uuid) -> Result<Option<WorktreeOffer>, DesktopError> {
        let Some(workspace) = self.removable_worktree(session_id)? else {
            return Ok(None);
        };
        let Some(store) = self.inner.open_control()? else {
            return Ok(None);
        };
        Ok(store.worktree(workspace).map(|record| WorktreeOffer {
            folder: omgcode_core::turn::display_safe_line(&record.directory_display()),
            branch: omgcode_core::turn::display_safe_line(record.branch()),
        }))
    }

    /// `main` only. After a native confirmation that names the folder and the
    /// branch, remove an archived session's worktree in the confined Git
    /// worker and unregister its workspace. A worktree with changes or
    /// untracked files is refused and kept.
    ///
    /// # Errors
    ///
    /// `invalid_request` when the session is not archived, has no worktree,
    /// or another active session uses it; `workspace_turn_running`;
    /// `cancelled`; or the worktree's own codes, such as `git_worktree_dirty`.
    pub fn worktree_remove(
        &self,
        request: WorktreeRemoveRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<WorktreeRemoval, DesktopError> {
        let offer = self.worktree_offer(request.session_id)?.ok_or_else(|| {
            DesktopError::invalid_request(
                "Only the worktree of an archived session that no other active session uses can \
                 be removed.",
            )
        })?;
        let branch_line = if request.delete_branch {
            format!(
                "The branch {} is deleted only if it is merged into the workspace's current \
                 branch; otherwise it is kept.",
                offer.branch
            )
        } else {
            format!("The branch {} is kept.", offer.branch)
        };
        confirm(
            prompt,
            &Confirmation {
                title: "Remove the session worktree",
                message: format!(
                    "Remove this worktree folder and its files?\n\n{}\n\n{branch_line} A \
                     worktree with uncommitted changes or untracked files is kept.",
                    offer.folder
                ),
            },
        )?;
        let _guard = ChangeGuard::take(&self.inner.settings_change)?;
        // Reserved before the checks run again, since the confirmation can
        // stay open: from here no restore, new session, or turn makes the
        // worktree active until the removal ends.
        let recorded = self
            .inner
            .session_workspace(request.session_id)?
            .ok_or_else(|| DesktopError::invalid_request("The worktree is no longer removable."))?;
        let _reservation = Reservation::take(&self.inner, recorded)?;
        let workspace = self
            .removable_worktree(request.session_id)?
            .ok_or_else(|| DesktopError::invalid_request("The worktree is no longer removable."))?;
        let program = self.inner.claude_code.relay.clone().ok_or_else(|| {
            DesktopError::execution(
                "git_worker_unavailable",
                "The omgcode program beside the desktop application is missing.",
            )
        })?;
        let removed = remove_session_worktree(
            &self.inner.data_root,
            workspace,
            &program,
            request.delete_branch,
            &AtomicBool::new(false),
        )
        .map_err(|error| DesktopError::from_worktree(&error))?;
        Ok(WorktreeRemoval {
            branch: branch_name(removed.branch),
        })
    }

    /// The worktree workspace of `session_id` when the session is archived,
    /// no turn runs in the worktree, and no active session records it. The
    /// sessions are read from their journals, so a restore through the CLI
    /// counts at once.
    fn removable_worktree(&self, session_id: Uuid) -> Result<Option<WorkspaceId>, DesktopError> {
        let inner = &self.inner;
        let session = inner
            .with_index(|state| {
                state
                    .index
                    .refresh_session(session_id)
                    .map_err(|error| DesktopError::from_index(&error))
            })?
            .ok_or_else(|| DesktopError::not_found("session"))?;
        let Some(recorded) = session.workspace_id else {
            return Ok(None);
        };
        // A busy journal's row keeps an older archive state.
        if !session.archived || session.state != IndexedState::Ok {
            return Ok(None);
        }
        let Some(store) = inner.open_control()? else {
            return Ok(None);
        };
        let Some(workspace) = store
            .registered_workspace(recorded)
            .map(omgcode_core::control::WorkspaceRegistration::id)
            .filter(|id| store.worktree(*id).is_some())
        else {
            return Ok(None);
        };
        drop(store);
        self.refuse_running_turns(recorded)?;
        // Every journal is read first, so a session created or restored
        // elsewhere is seen; an index that could not be brought up to date
        // keeps the worktree.
        let found = inner.with_index(|state| {
            if !state.refresh_complete()? {
                return Ok(None);
            }
            let sessions = state
                .index
                .workspace_sessions(recorded)
                .map_err(|error| DesktopError::from_index(&error))?;
            let unknown = state
                .index
                .unidentified_sessions()
                .map_err(|error| DesktopError::from_index(&error))?;
            Ok(Some((sessions, unknown)))
        })?;
        let Some((sessions, unknown)) = found else {
            return Ok(None);
        };
        Ok(removal_allowed(session_id, &sessions, &unknown).then_some(workspace))
    }
}

/// [`session_worktree::sessions_allow_removal`] for the session being
/// archived.
fn removal_allowed(
    session_id: Uuid,
    sessions: &[IndexedSession],
    unknown: &[IndexedSession],
) -> bool {
    session_worktree::sessions_allow_removal(Some(session_id), sessions, unknown)
}

/// A worktree workspace reserved for its removal, released when dropped.
struct Reservation<'a> {
    inner: &'a super::Inner,
    workspace: Uuid,
}

impl<'a> Reservation<'a> {
    fn take(inner: &'a super::Inner, workspace: Uuid) -> Result<Self, DesktopError> {
        if !inner.lock_worktree_removals()?.insert(workspace) {
            return Err(DesktopError::worktree_removing());
        }
        Ok(Self { inner, workspace })
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        // A poisoned lock is recovered: leaving the reservation would refuse
        // the workspace's sessions until the application restarts.
        let mut removals = self
            .inner
            .worktree_removals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        removals.remove(&self.workspace);
    }
}

const fn branch_name(outcome: BranchOutcome) -> &'static str {
    match outcome {
        BranchOutcome::Kept => "kept",
        BranchOutcome::Deleted => "deleted",
        BranchOutcome::KeptNotMerged => "kept_not_merged",
        BranchOutcome::KeptNoIdentity => "kept_no_identity",
        BranchOutcome::KeptUnavailable => "kept_unavailable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removal_request_names_a_session_and_no_path() {
        let request: WorktreeRemoveRequest = serde_json::from_value(serde_json::json!({
            "session_id": "6f1c1f0e-8f42-4c5b-9a55-0d2a3c4b5d6e",
            "delete_branch": true
        }))
        .expect("request");
        assert!(request.delete_branch);
        let with_path: Result<WorktreeRemoveRequest, _> =
            serde_json::from_value(serde_json::json!({
                "session_id": "6f1c1f0e-8f42-4c5b-9a55-0d2a3c4b5d6e",
                "delete_branch": true,
                "path": "/tmp/x"
            }));
        assert!(with_path.is_err());
    }

    #[test]
    fn every_branch_outcome_has_a_name() {
        assert_eq!(branch_name(BranchOutcome::Deleted), "deleted");
        assert_eq!(branch_name(BranchOutcome::KeptNotMerged), "kept_not_merged");
    }

    /// A workspace reserved for its worktree's removal is not restored or
    /// given a new session until the reservation ends, and is reserved once.
    #[test]
    fn a_reserved_workspace_is_not_restored_or_given_a_session() {
        use super::super::wire::SessionRequest;
        use super::super::{ClaudeCodeHost, DesktopConfig};
        use omgcode_core::control::ControlStore;

        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");
        crate::test_support::private_data_root(&data);
        let root = directory.path().join("projects");
        let folder = root.join("app");
        std::fs::create_dir_all(&folder).expect("workspace");
        let mut store = ControlStore::open(&data).expect("store");
        store.set_development_root(&root, 0).expect("root");
        let revision = store.revision();
        let workspace = store
            .register_workspace(&folder, revision)
            .expect("workspace")
            .id();
        drop(store);
        let mut journal =
            SessionJournal::create_with_workspace_id(&data, &folder, "Archived", workspace)
                .expect("session");
        journal.archive().expect("archived");
        let session_id = journal.snapshot().session_id;
        drop(journal);
        let service = DesktopService::open(DesktopConfig {
            data_root: data,
            endpoint: "http://127.0.0.1:9/v1".into(),
            token_source: crate::TokenSource::Active,
            stream: false,
            claude_code: ClaudeCodeHost::default(),
        })
        .expect("service");
        let restore = || {
            service.session_restore(
                serde_json::from_value::<SessionRequest>(
                    serde_json::json!({ "session_id": session_id }),
                )
                .expect("request"),
            )
        };
        let create = || {
            service.session_create(SessionCreateRequest {
                workspace_id: *workspace.as_uuid(),
                title: "New".to_owned(),
                setup: None,
                worktree: false,
                fetch: false,
            })
        };

        let reservation = Reservation::take(&service.inner, *workspace.as_uuid()).expect("taken");
        assert_eq!(
            Reservation::take(&service.inner, *workspace.as_uuid())
                .err()
                .map(|error| error.code()),
            Some("worktree_removing")
        );
        assert_eq!(restore().expect_err("refused").code(), "worktree_removing");
        assert_eq!(create().expect_err("refused").code(), "worktree_removing");
        drop(reservation);
        assert!(!restore().expect("restored").archived);
        create().expect("created");
    }

    /// A busy journal of the worktree, or a busy one whose workspace is not
    /// known, keeps the worktree, since its archive state may be stale.
    #[test]
    fn a_busy_or_active_journal_keeps_the_worktree() {
        use omgcode_core::session_index::SessionIndex;
        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");
        let folder = directory.path().join("worktree");
        std::fs::create_dir_all(&folder).expect("folder");
        let workspace: WorkspaceId = Uuid::new_v4().to_string().parse().expect("id");
        let archived = |title: &str| {
            let mut journal =
                SessionJournal::create_with_workspace_id(&data, &folder, title, workspace)
                    .expect("session");
            journal.archive().expect("archived");
            journal
        };
        let target = archived("Target").snapshot().session_id;
        let other = archived("Other");
        let other_id = other.snapshot().session_id;
        drop(other);
        let mut index = SessionIndex::open(&data).expect("index");
        let read = |index: &mut SessionIndex| {
            index.refresh(1000).expect("refresh");
            (
                index
                    .workspace_sessions(*workspace.as_uuid())
                    .expect("sessions"),
                index.unidentified_sessions().expect("unknown"),
            )
        };
        let (sessions, unknown) = read(&mut index);
        assert!(removal_allowed(target, &sessions, &unknown));

        // A busy row, of the worktree or of a journal whose workspace is not
        // known, keeps it: its archive state may be stale.
        let mut busy = sessions.clone();
        for session in &mut busy {
            if session.session_id == other_id {
                session.state = IndexedState::Busy;
            }
        }
        assert!(!removal_allowed(target, &busy, &unknown));
        let mut stranger = sessions[0].clone();
        stranger.session_id = Uuid::new_v4();
        stranger.workspace_id = None;
        stranger.state = IndexedState::Busy;
        assert!(!removal_allowed(target, &sessions, &[stranger.clone()]));
        stranger.state = IndexedState::Invalid;
        assert!(removal_allowed(target, &sessions, &[stranger]));

        // On Windows a journal held by its writer is read as busy, so a
        // restore it has not released yet is not missed.
        let path = index
            .journal_path(other_id)
            .expect("path")
            .expect("indexed");
        let mut writer = SessionJournal::open(&path).expect("writer");
        writer.restore().expect("restored");
        #[cfg(windows)]
        {
            let (sessions, unknown) = read(&mut index);
            assert!(
                sessions
                    .iter()
                    .any(|session| session.state == IndexedState::Busy)
            );
            assert!(!removal_allowed(target, &sessions, &unknown));
        }
        drop(writer);
        let (sessions, unknown) = read(&mut index);
        assert!(!removal_allowed(target, &sessions, &unknown), "now active");
    }

    #[test]
    fn a_fetch_failure_keeps_its_message() {
        let error =
            DesktopError::from_worktree(&SessionWorktreeError::Fetch("no profile".to_owned()));
        assert_eq!(error.code(), "worktree_fetch_failed");
        assert_eq!(error.message(), "no profile");
    }
}
