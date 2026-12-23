//! `main`-window handler for the new-session dialog's source control account
//! (ADR-0183).
//!
//! The webview names a workspace by identifier and an account by name. Rust
//! words and shows the native confirmation, and no token, username, or
//! settings revision passes through the webview.

use omgcode_app::desktop::WorkspaceAccountSelectRequest;
use tauri::Webview;
use uuid::Uuid;

use super::{Service, blocking};
use crate::dialogs::NativePrompt;
use crate::error::CommandError;
use crate::policy::{Command, authorize};

/// `main` only. After a native confirmation, let the workspace a new session
/// will start in use a recorded source control account, and answer with the
/// names of the accounts it then uses (ADR-0183). The webview names the
/// workspace by identifier and the account by name, and never sees a token.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`cancelled` when the operator
/// declines, `unknown_workspace`, `stale_revision`, or `control`).
#[tauri::command(rename_all = "snake_case")]
pub async fn workspace_account_select(
    webview: Webview,
    state: Service<'_>,
    workspace_id: Uuid,
    account: String,
) -> Result<Vec<String>, CommandError> {
    authorize(Command::WorkspaceAccountSelect, webview.label())?;
    let prompt = NativePrompt::new(webview.window());
    let request = WorkspaceAccountSelectRequest {
        workspace_id,
        account,
    };
    blocking(&state, move |service| {
        service.workspace_account_select(request, &prompt)
    })
    .await
}
