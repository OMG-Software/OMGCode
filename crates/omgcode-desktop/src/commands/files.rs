//! `main`-window handlers for viewing a workspace file, comparing it with its
//! `HEAD` version (ADR-0160), and opening it in another application
//! (ADR-0155).
//!
//! The webview names a session, a file as relative components (as the file
//! tree does, ADR-0083), and for a launch a handler identifier that Rust
//! listed. It never names a program, an argument, or a host path. Rust finds
//! the workspace from the session's record, looks the handler up again, and
//! asks the operator to confirm in a native dialog that no webview can answer
//! before anything starts.

use omgcode_app::desktop::{
    FileDiffView, FileHandlers, FileView, WorkspaceFileRequest, WorkspaceOpenWithRequest,
};
use tauri::Webview;
use uuid::Uuid;

use super::{Service, blocking};
use crate::dialogs::NativePrompt;
use crate::error::CommandError;
use crate::policy::{Command, authorize};

/// `main` only. The whole text of one file of the session's workspace, up to
/// 1 MiB, or that it is binary or too large. Read-only, not a model action,
/// not journaled, and it grants nothing.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn workspace_file_view(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
    path: Vec<String>,
) -> Result<FileView, CommandError> {
    authorize(Command::WorkspaceFileView, webview.label())?;
    let request = WorkspaceFileRequest { session_id, path };
    blocking(&state, move |service| service.workspace_file_view(request)).await
}

/// `main` only. One file of the session's registered workspace compared, by
/// line, with its version in the workspace's `HEAD` commit, which Rust reads in
/// process with no program run (ADR-0160). Read-only, not a model action, not
/// journaled, and it grants nothing.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn workspace_file_diff(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
    path: Vec<String>,
) -> Result<FileDiffView, CommandError> {
    authorize(Command::WorkspaceFileDiff, webview.label())?;
    let request = WorkspaceFileRequest { session_id, path };
    blocking(&state, move |service| service.workspace_file_diff(request)).await
}

/// `main` only. The applications the desktop associates with one file of the
/// session's workspace. Nothing is started.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn workspace_file_handlers(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
    path: Vec<String>,
) -> Result<FileHandlers, CommandError> {
    authorize(Command::WorkspaceFileHandlers, webview.label())?;
    let request = WorkspaceFileRequest { session_id, path };
    blocking(&state, move |service| {
        service.workspace_file_handlers(request)
    })
    .await
}

/// `main` only. Open one file of the session's workspace in the chosen
/// application, after a native confirmation that names the application, its
/// program, and the file. The application runs as the operator, outside the
/// sandbox that model commands get.
///
/// # Errors
///
/// `forbidden_window`, or the service's error: `cancelled` when the operator
/// does not confirm, `invalid_request` for an application that is not offered
/// or cannot start.
#[tauri::command(rename_all = "snake_case")]
pub async fn workspace_file_open_with(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
    path: Vec<String>,
    handler_id: String,
) -> Result<(), CommandError> {
    authorize(Command::WorkspaceFileOpenWith, webview.label())?;
    let prompt = NativePrompt::new(webview.window());
    let request = WorkspaceOpenWithRequest {
        session_id,
        path,
        handler_id,
    };
    blocking(&state, move |service| {
        service.workspace_file_open_with(request, &prompt)
    })
    .await
}
