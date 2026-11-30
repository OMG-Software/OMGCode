//! `main`-window handlers for the operator's terminal (ADR-0124).
//!
//! The webview names a session and a size, and later sends the operator's
//! keystrokes. It never names a program, a folder, an argument, or an
//! environment variable: Rust chooses the shell and takes the folder from the
//! session's registered workspace, and asks the operator to confirm in a native
//! dialog that no webview can answer.

use omgcode_app::desktop::{
    TerminalAckRequest, TerminalCloseRequest, TerminalEvent, TerminalEventSink,
    TerminalInputRequest, TerminalOpenRequest, TerminalOpened, TerminalResizeRequest,
};
use tauri::Webview;
use tauri::ipc::Channel;
use uuid::Uuid;

use super::{Service, blocking};
use crate::dialogs::NativePrompt;
use crate::error::CommandError;
use crate::policy::{Command, authorize};

/// `main` only. Start the operator's shell in the session's registered
/// workspace folder, after a native confirmation that names the program and the
/// folder, and push its output to `on_event` until it ends. The shell runs as
/// the operator, outside the sandbox that model commands get.
///
/// # Errors
///
/// `forbidden_window`, or the service's error: `invalid_request` for a size out
/// of range, no shell, four terminals already open, or a shell that cannot
/// start; `not_found`; `unknown_workspace`; `cancelled` when the operator does
/// not confirm.
#[tauri::command(rename_all = "snake_case")]
pub async fn terminal_open(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
    cols: u16,
    rows: u16,
    on_event: Channel<TerminalEvent>,
) -> Result<TerminalOpened, CommandError> {
    authorize(Command::TerminalOpen, webview.label())?;
    let prompt = NativePrompt::new(webview.window());
    let sink: TerminalEventSink =
        Box::new(move |event: &TerminalEvent| on_event.send(event.clone()).is_ok());
    let request = TerminalOpenRequest {
        session_id,
        cols,
        rows,
    };
    blocking(&state, move |service| {
        service.terminal_open(request, &prompt, sink)
    })
    .await
}

/// `main` only. Send the operator's keystrokes or paste to a terminal.
///
/// # Errors
///
/// `forbidden_window`, or `invalid_request` for more than 64 KiB, `not_found`
/// for an unknown or ended terminal.
#[tauri::command(rename_all = "snake_case")]
pub async fn terminal_input(
    webview: Webview,
    state: Service<'_>,
    terminal_id: Uuid,
    data: String,
) -> Result<(), CommandError> {
    authorize(Command::TerminalInput, webview.label())?;
    let request = TerminalInputRequest { terminal_id, data };
    blocking(&state, move |service| service.terminal_input(request)).await
}

/// `main` only. Change a terminal's size.
///
/// # Errors
///
/// `forbidden_window`, `invalid_request` for a size out of range, or `not_found`.
#[tauri::command(rename_all = "snake_case")]
pub async fn terminal_resize(
    webview: Webview,
    state: Service<'_>,
    terminal_id: Uuid,
    cols: u16,
    rows: u16,
) -> Result<(), CommandError> {
    authorize(Command::TerminalResize, webview.label())?;
    let request = TerminalResizeRequest {
        terminal_id,
        cols,
        rows,
    };
    blocking(&state, move |service| service.terminal_resize(request)).await
}

/// `main` only. Tell a terminal how many bytes of its output the screen has
/// parsed, so it may send more. At 1 MiB sent and unacknowledged it stops
/// reading the shell. An unknown or ended terminal is not an error.
///
/// # Errors
///
/// `forbidden_window`.
#[tauri::command(rename_all = "snake_case")]
pub async fn terminal_ack(
    webview: Webview,
    state: Service<'_>,
    terminal_id: Uuid,
    bytes: u32,
) -> Result<(), CommandError> {
    authorize(Command::TerminalAck, webview.label())?;
    let request = TerminalAckRequest { terminal_id, bytes };
    blocking(&state, move |service| service.terminal_ack(request)).await
}

/// `main` only. Close a terminal: hang up, then end the shell if it stays. An
/// unknown or already closed terminal is not an error.
///
/// # Errors
///
/// `forbidden_window`.
#[tauri::command(rename_all = "snake_case")]
pub async fn terminal_close(
    webview: Webview,
    state: Service<'_>,
    terminal_id: Uuid,
) -> Result<(), CommandError> {
    authorize(Command::TerminalClose, webview.label())?;
    let request = TerminalCloseRequest { terminal_id };
    blocking(&state, move |service| service.terminal_close(request)).await
}
