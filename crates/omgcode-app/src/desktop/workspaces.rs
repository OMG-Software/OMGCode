//! Registered workspaces and session creation.
//!
//! A new session can be created only in a workspace the operator registered
//! with the trusted CLI. The caller names it by identifier; the path comes from
//! the settings store, never from the caller.

use omgcode_core::session::{SessionError, SessionJournal};
use omgcode_core::turn::display_safe_line;

use super::DesktopService;
use super::error::DesktopError;
use super::sessions::refreshed_summary;
use super::settings::source_control_account_names;
use super::settings_changes::ChangeGuard;
use super::state::folder_of_directory;
use super::wire::{
    SessionCreateRequest, SessionSummary, SourceControlAccountChoice, WorkspaceChoice,
    WorkspaceList,
};
use crate::create_session;

impl DesktopService {
    /// List the workspaces the operator registered, with their preferences
    /// and the names of the source control accounts they use, and every
    /// recorded account by name and host (ADR-0183).
    ///
    /// Without a settings store the list is empty and `development_root_set` is
    /// false. The store is opened and released inside this call.
    ///
    /// # Errors
    ///
    /// `busy` when the settings store stays held past a two-second wait,
    /// `control` when it is invalid.
    pub fn workspace_list(&self) -> Result<WorkspaceList, DesktopError> {
        let Some(store) = self.inner.open_control()? else {
            return Ok(WorkspaceList {
                development_root_set: false,
                workspaces: Vec::new(),
                source_control_accounts: Vec::new(),
            });
        };
        let development_root_set = store.has_development_root();
        let workspaces = store
            .workspaces()
            .map(|workspace| {
                let permissions = workspace.permissions();
                WorkspaceChoice {
                    workspace_id: *workspace.id().as_uuid(),
                    folder_display: folder_of_directory(workspace.directory_path()),
                    model_tools: permissions.model_tools,
                    read: permissions.read,
                    write: permissions.write,
                    execute: permissions.execute,
                    parent_workspace_id: store
                        .worktree(workspace.id())
                        .map(|record| *record.parent_id().as_uuid()),
                    source_control_accounts: source_control_account_names(&store, workspace.id()),
                }
            })
            .collect();
        let source_control_accounts = store
            .review_hosts()
            .iter()
            .map(|status| SourceControlAccountChoice {
                name: display_safe_line(status.name()),
                host: display_safe_line(&status.endpoint().describe()),
            })
            .collect();
        drop(store);
        Ok(WorkspaceList {
            development_root_set,
            workspaces,
            source_control_accounts,
        })
    }

    /// Create a session in a registered workspace.
    ///
    /// Core validates the title. The session is created exactly as the trusted
    /// CLI creates one, its journal is released, the index learns about it, and
    /// its summary is returned. When the dialog supplies a prepared provider,
    /// the initial model and effort are recorded before the journal is visible.
    ///
    /// # Errors
    ///
    /// `unknown_workspace` when the identifier is not registered,
    /// `invalid_request` for an unusable title or a workspace path this system
    /// cannot represent, `busy`, `control`, or `session`.
    pub fn session_create(
        &self,
        request: SessionCreateRequest,
    ) -> Result<SessionSummary, DesktopError> {
        let inner = &self.inner;
        let _guard = request
            .setup
            .as_ref()
            .map(|_| ChangeGuard::take(&inner.settings_change))
            .transpose()?;
        let directory = {
            let store = inner
                .open_control()?
                .ok_or_else(DesktopError::unknown_workspace)?;
            let found = store.registered_workspace(request.workspace_id);
            if let Some(workspace) = found.filter(|_| request.setup.is_some()) {
                store
                    .validate_registered_workspace(workspace.id())
                    .map_err(|error| DesktopError::from_control(&error))?;
            }
            let found = found.map(|workspace| (workspace.id(), workspace.directory_path()));
            drop(store);
            found
        };
        let (workspace_id, path) = match directory {
            None => return Err(DesktopError::unknown_workspace()),
            Some((_, None)) => {
                return Err(DesktopError::invalid_request(
                    "The workspace path is not usable on this system.",
                ));
            }
            Some((id, Some(path))) => (id, path),
        };
        if request.worktree {
            return self.session_create_in_worktree(workspace_id, request);
        }
        // A worktree being removed gets no new session; the lock is held until
        // the journal exists (ADR-0164).
        let removals = inner.lock_worktree_removals()?;
        if removals.contains(workspace_id.as_uuid()) {
            return Err(DesktopError::worktree_removing());
        }
        let journal = match request.setup {
            None => create_session(&inner.data_root, &path, &request.title)
                .map_err(|error| DesktopError::from_create(&error))?,
            Some(setup) => SessionJournal::create_with_workspace_id_and_prepare(
                &inner.data_root,
                &path,
                &request.title,
                workspace_id,
                |session_id| {
                    let store = inner
                        .open_control()?
                        .ok_or_else(DesktopError::unknown_workspace)?;
                    store
                        .validate_registered_workspace(workspace_id)
                        .map_err(|error| DesktopError::from_control(&error))?;
                    drop(store);
                    if let Some(record) = inner.take_session_setup(setup)? {
                        inner.update_session_record(session_id, |_| record)?;
                    }
                    Ok::<_, DesktopError>(())
                },
            )?,
        };
        drop(removals);
        let session_id = journal.snapshot().session_id;
        drop(journal);
        refreshed_summary(inner, session_id)
    }
}

impl From<SessionError> for DesktopError {
    fn from(error: SessionError) -> Self {
        Self::from_session(&error)
    }
}
