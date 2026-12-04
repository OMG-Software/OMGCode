//! The `main` window's file tree (ADR-0083).
//!
//! [`DesktopService::workspace_entries`] lists ONE directory of the open
//! session's workspace. The workspace comes from the session's recorded,
//! registered workspace, never from the caller; the caller sends only relative
//! name components, which core validates before any file system access. The
//! listing is the operator's own view: it does not require the workspace's
//! `read` preference, is not a model action, is not journaled, and grants
//! nothing. It returns names and kinds only.

use omgcode_core::workspace_entries::{
    EntriesError, WorkspaceListing, entries_scope, list_entries,
};
use serde::Deserialize;
use uuid::Uuid;

use super::DesktopService;
use super::error::DesktopError;
use super::wire::SessionRequest;

/// Arguments of `workspace_entries`. `path` holds relative name components of
/// the directory to list; empty lists the workspace itself.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceEntriesRequest {
    /// The open session, whose recorded workspace is listed.
    pub session_id: Uuid,
    /// Directory components below the workspace folder.
    pub path: Vec<String>,
}

impl DesktopService {
    /// List one directory of a session's registered workspace: names and kinds,
    /// directories first, bounded, with a `truncated` flag. For a session of an
    /// open review it lists the review's folder the same way; for a closed
    /// review it refuses with `review_closed` (ADR-0144).
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session, `unknown_workspace` when the
    /// session's workspace is not registered here, `review_closed` for a closed
    /// review, `invalid_request` for an unacceptable component or a directory
    /// that cannot be listed, `busy`, `control`, or `internal`.
    pub fn workspace_entries(
        &self,
        request: WorkspaceEntriesRequest,
    ) -> Result<WorkspaceListing, DesktopError> {
        let Some((store, workspace_id)) = self.session_workspace(SessionRequest {
            session_id: request.session_id,
        })?
        else {
            return self.review_entries(&request);
        };
        let scope = entries_scope(&store, workspace_id, &request.path)
            .map_err(|error| DesktopError::from_entries(&error))?;
        // The open store is the settings lock: release it before the listing
        // touches the file system, as the Git status run does, so a send or a
        // settings change is not refused as busy meanwhile.
        drop(store);
        list_entries(&scope).map_err(|error| DesktopError::from_entries(&error))
    }
}

impl DesktopService {
    /// The listing of a review session's folder, or `unknown_workspace` for a
    /// session of no review. The folder comes from the settings store's review
    /// record, never from the caller, and a closed review lists nothing.
    fn review_entries(
        &self,
        request: &WorkspaceEntriesRequest,
    ) -> Result<WorkspaceListing, DesktopError> {
        let inner = &self.inner;
        let Some((recorded, _)) = inner.session_recorded_workspace(request.session_id)? else {
            return Err(DesktopError::unknown_workspace());
        };
        let Some(store) = inner.open_control()? else {
            return Err(DesktopError::unknown_workspace());
        };
        let Some(review) = store.review_workspace_for(recorded) else {
            return Err(DesktopError::unknown_workspace());
        };
        if !review.is_active() {
            return Err(DesktopError::review_closed());
        }
        let scope = entries_scope(&store, review.id(), &request.path)
            .map_err(|error| DesktopError::from_entries(&error))?;
        // As for a workspace, the store is released before the listing.
        drop(store);
        list_entries(&scope).map_err(|error| DesktopError::from_entries(&error))
    }
}

impl DesktopError {
    /// Map a listing failure. Fixed text only: no path, no native error text.
    pub(super) fn from_entries(error: &EntriesError) -> Self {
        match error {
            EntriesError::InvalidPath(_) => {
                Self::invalid_request("The folder path is not acceptable.")
            }
            EntriesError::Control(error) => Self::from_control(error),
            EntriesError::Changed => {
                Self::invalid_request("The workspace folder changed since it was registered.")
            }
            EntriesError::Native(_) => Self::invalid_request("The folder could not be listed."),
        }
    }
}
