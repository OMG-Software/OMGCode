//! Session worktrees in the desktop (ADR-0163): a new session in its own
//! worktree, and the offer to remove an archived session's worktree.

use std::sync::atomic::AtomicBool;

use omgcode_core::policy::WorkspaceId;
use omgcode_core::session::SessionJournal;
use omgcode_core::session_index::{ArchiveView, SessionQuery, SessionSort};
use omgcode_core::session_worktree::{
    SessionWorktreeError, WorktreeCreateRequest, create_session_worktree, remove_session_worktree,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::DesktopService;
use super::error::DesktopError;
use super::sessions::refreshed_summary;
use super::settings_changes::{ChangeGuard, Confirmation, SettingsPrompt, confirm};
use super::wire::{SessionCreateRequest, SessionSummary};
use omgcode_core::git_write::BranchOutcome;

/// The most sessions read to find the other sessions of a worktree.
const SESSION_SCAN_LIMIT: usize = 5000;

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
            other => Self::execution(other.code(), other.to_string()),
        }
    }
}

impl DesktopService {
    /// Create the session in a new worktree of `parent` (ADR-0163): the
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
        let journal = match request.setup {
            None => SessionJournal::create_with_workspace_id(
                &inner.data_root,
                &created.path,
                &request.title,
                created.workspace_id,
            )
            .map_err(|error| DesktopError::from_session(&error)),
            Some(setup) => SessionJournal::create_with_workspace_id_and_prepare(
                &inner.data_root,
                &created.path,
                &request.title,
                created.workspace_id,
                |session_id| {
                    if let Some(record) = inner.take_session_setup(setup)? {
                        inner.update_session_record(session_id, |_| record)?;
                    }
                    Ok::<_, DesktopError>(())
                },
            ),
        };
        let journal = match journal {
            Ok(journal) => journal,
            Err(error) => {
                // The worktree is new and clean, and its branch is at the
                // main branch, so this removes both.
                let _ = remove_session_worktree(
                    &inner.data_root,
                    created.workspace_id,
                    &program,
                    true,
                    &AtomicBool::new(false),
                );
                return Err(error);
            }
        };
        let session_id = journal.snapshot().session_id;
        drop(journal);
        refreshed_summary(inner, session_id)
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
        // The confirmation can stay open, so the checks run again.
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
    /// no turn runs in the worktree, and no active session records it.
    fn removable_worktree(&self, session_id: Uuid) -> Result<Option<WorkspaceId>, DesktopError> {
        let inner = &self.inner;
        let session = inner
            .with_index(|state| {
                state
                    .index
                    .session(session_id)
                    .map_err(|error| DesktopError::from_index(&error))
            })?
            .ok_or_else(|| DesktopError::not_found("session"))?;
        let Some(recorded) = session.workspace_id else {
            return Ok(None);
        };
        if !session.archived {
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
        let active = inner.with_index(|state| {
            state
                .index
                .sessions(&SessionQuery {
                    view: ArchiveView::Active,
                    sort: SessionSort::Updated,
                    descending: true,
                    limit: SESSION_SCAN_LIMIT,
                })
                .map_err(|error| DesktopError::from_index(&error))
        })?;
        if active
            .sessions
            .iter()
            .any(|other| other.session_id != session_id && other.workspace_id == Some(recorded))
        {
            return Ok(None);
        }
        Ok(Some(workspace))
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

    #[test]
    fn a_fetch_failure_keeps_its_message() {
        let error =
            DesktopError::from_worktree(&SessionWorktreeError::Fetch("no profile".to_owned()));
        assert_eq!(error.code(), "worktree_fetch_failed");
        assert_eq!(error.message(), "no profile");
    }
}
