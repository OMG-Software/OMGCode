//! `settings`-window handlers for the Memories page (ADR-0169).
//!
//! Memories are operator data, not permissions: no handler takes a path or
//! opens a dialog, and none needs a native confirmation. The core store
//! checks each memory's revision, so a change made against an older view is
//! refused rather than applied.

use omgcode_app::desktop::{
    MemoriesView, MemoryAddRequest, MemoryDeleteRequest, MemoryPreview, MemoryPreviewRequest,
    MemoryScopeKind, MemorySwitchesRequest, MemoryUpdateRequest,
};
use tauri::Webview;
use uuid::Uuid;

use super::{Service, blocking};
use crate::error::CommandError;
use crate::policy::{Command, authorize};

/// `settings` only. Every saved memory and the two switches.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_memories(
    webview: Webview,
    state: Service<'_>,
) -> Result<MemoriesView, CommandError> {
    authorize(Command::SettingsMemories, webview.label())?;
    blocking(&state, |service| service.settings_memories()).await
}

/// `settings` only. Saves a memory the operator typed.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`invalid_request` and the
/// store's `memory_*` codes).
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_memory_add(
    webview: Webview,
    state: Service<'_>,
    scope: MemoryScopeKind,
    workspace_id: Option<Uuid>,
    text: String,
    enabled: bool,
    always: bool,
) -> Result<MemoriesView, CommandError> {
    authorize(Command::SettingsMemoryAdd, webview.label())?;
    let request = MemoryAddRequest {
        scope,
        workspace_id,
        text,
        enabled,
        always,
    };
    blocking(&state, move |service| service.settings_memory_add(request)).await
}

/// `settings` only. Changes one memory against the revision the page showed.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`memory_conflict` when the
/// memory changed since).
#[tauri::command(rename_all = "snake_case")]
#[allow(
    clippy::too_many_arguments,
    reason = "a command's arguments are its flat wire fields, as for every settings command"
)]
pub async fn settings_memory_update(
    webview: Webview,
    state: Service<'_>,
    id: Uuid,
    revision: u64,
    scope: MemoryScopeKind,
    workspace_id: Option<Uuid>,
    text: String,
    enabled: bool,
    always: bool,
) -> Result<MemoriesView, CommandError> {
    authorize(Command::SettingsMemoryUpdate, webview.label())?;
    let request = MemoryUpdateRequest {
        id,
        revision,
        scope,
        workspace_id,
        text,
        enabled,
        always,
    };
    blocking(&state, move |service| {
        service.settings_memory_update(request)
    })
    .await
}

/// `settings` only. Deletes one memory against the revision the page showed.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_memory_delete(
    webview: Webview,
    state: Service<'_>,
    id: Uuid,
    revision: u64,
) -> Result<MemoriesView, CommandError> {
    authorize(Command::SettingsMemoryDelete, webview.label())?;
    let request = MemoryDeleteRequest { id, revision };
    blocking(&state, move |service| {
        service.settings_memory_delete(request)
    })
    .await
}

/// `settings` only. Sets whether chat uses memories, whether models may
/// propose them, or both; a switch that is not given is kept.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_set_memory_switches(
    webview: Webview,
    state: Service<'_>,
    use_memories: Option<bool>,
    proposals: Option<bool>,
) -> Result<MemoriesView, CommandError> {
    authorize(Command::SettingsSetMemorySwitches, webview.label())?;
    let request = MemorySwitchesRequest {
        use_memories,
        proposals,
    };
    blocking(&state, move |service| {
        service.settings_set_memory_switches(request)
    })
    .await
}

/// `settings` only. The editor's draft as the list would show it, escaped
/// by core so a hidden character is visible before **Save**.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn settings_memory_preview(
    webview: Webview,
    state: Service<'_>,
    text: String,
) -> Result<MemoryPreview, CommandError> {
    authorize(Command::SettingsMemoryPreview, webview.label())?;
    let request = MemoryPreviewRequest { text };
    blocking(&state, move |service| {
        service.settings_memory_preview(&request)
    })
    .await
}
