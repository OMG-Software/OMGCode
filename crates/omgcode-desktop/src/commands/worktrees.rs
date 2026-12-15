//! `main`-window handlers for session worktrees (ADR-0164): the offer to
//! remove an archived session's worktree, and its removal.
//!
//! The webview names a session, never a folder or a branch. Rust finds the
//! worktree from the session's recorded workspace, and removal waits for a
//! native confirmation that names the folder and the branch.

use omgcode_app::desktop::{WorktreeOffer, WorktreeRemoval, WorktreeRemoveRequest};
use tauri::Webview;
use uuid::Uuid;

use super::{Service, blocking};
use crate::dialogs::NativePrompt;
use crate::error::CommandError;
use crate::policy::{Command, authorize};

/// `main` only. The worktree of an archived session that no other active
/// session uses, or `null`. Read-only; it shows no dialog.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`not_found` for an unknown
/// session).
#[tauri::command(rename_all = "snake_case")]
pub async fn worktree_offer(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
) -> Result<Option<WorktreeOffer>, CommandError> {
    authorize(Command::WorktreeOffer, webview.label())?;
    blocking(&state, move |service| service.worktree_offer(session_id)).await
}

/// `main` only. After a native confirmation that names the folder and the
/// branch, removes an archived session's worktree and unregisters its
/// workspace; with `delete_branch`, also deletes the branch when it is merged.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`cancelled`,
/// `invalid_request`, or a worktree code such as `git_worktree_dirty`).
#[tauri::command(rename_all = "snake_case")]
pub async fn worktree_remove(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
    delete_branch: bool,
) -> Result<WorktreeRemoval, CommandError> {
    authorize(Command::WorktreeRemove, webview.label())?;
    let prompt = NativePrompt::new(webview.window());
    let request = WorktreeRemoveRequest {
        session_id,
        delete_branch,
    };
    blocking(&state, move |service| {
        service.worktree_remove(request, &prompt)
    })
    .await
}
