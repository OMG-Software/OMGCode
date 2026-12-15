//! `main`-window handlers for the update check (ADR-0160).
//!
//! The `main` window asks for the check's result, which contacts GitHub at
//! most once every six hours while **Check for updates** is on; dismisses one
//! version's notice; and downloads one package of a newer release. A download
//! names a package only by a name from the last check's list: Rust builds the
//! address, and the destination comes from a native save dialog that Rust
//! opens ([`NativePrompt`]), never from the webview. The file is saved, not
//! opened or installed. The switch and **Check now** are `settings`
//! commands.

use omgcode_app::desktop::{
    UpdateDismissRequest, UpdateDownloadRequest, UpdateDownloadResult, UpdateView,
};
use tauri::Webview;

use super::{Service, blocking};
use crate::dialogs::NativePrompt;
use crate::error::CommandError;
use crate::policy::{Command, authorize};

/// `main` only. The update check's result, after a check when one is due.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn update_check(
    webview: Webview,
    state: Service<'_>,
) -> Result<UpdateView, CommandError> {
    authorize(Command::UpdateCheck, webview.label())?;
    blocking(&state, |service| service.update_check()).await
}

/// `main` only. Opens a native save dialog for the named package of the
/// newer release and downloads it there, checked against its size and
/// `SHA256SUMS`. It runs until the download ends, at most 15 minutes.
///
/// # Errors
///
/// `forbidden_window`, or the service's error: `cancelled` when the dialog
/// is closed, `update_check_off`, `invalid_request` for a package the check
/// did not offer, `busy`, or an `update_*` code.
#[tauri::command(rename_all = "snake_case")]
pub async fn update_download(
    webview: Webview,
    state: Service<'_>,
    name: String,
) -> Result<UpdateDownloadResult, CommandError> {
    authorize(Command::UpdateDownload, webview.label())?;
    let prompt = NativePrompt::new(webview.window());
    let request = UpdateDownloadRequest { name };
    blocking(&state, move |service| {
        service.update_download(&request, &prompt)
    })
    .await
}

/// `main` only. Hides the notice for the version the check found.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`invalid_request` for
/// another version).
#[tauri::command(rename_all = "snake_case")]
pub async fn update_dismiss(
    webview: Webview,
    state: Service<'_>,
    version: String,
) -> Result<UpdateView, CommandError> {
    authorize(Command::UpdateDismiss, webview.label())?;
    let request = UpdateDismissRequest { version };
    blocking(&state, move |service| service.update_dismiss(&request)).await
}
