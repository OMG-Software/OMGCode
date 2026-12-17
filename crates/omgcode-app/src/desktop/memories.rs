//! The `settings` window's Memories page (ADR-0169).
//!
//! The page lists every saved memory, adds, edits, deletes, enables, and
//! disables them, and sets the two store switches: whether chat requests use
//! memories and whether tool-enabled turns offer `memory_propose`. Memories
//! are operator data, not permissions, so the changes need no native
//! confirmation and change no settings-store revision. The core store checks
//! each memory's revision, so an edit made against an older view is refused
//! as `memory_conflict` rather than applied over a newer change.
//!
//! A workspace scope must name a registered workspace that is not a session
//! worktree, which follows its parent (ADR-0164), or a review workspace. An
//! edit may keep the scope it already has even when that workspace has since
//! been unregistered; such a memory is never sent.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::DesktopService;
use super::error::DesktopError;
use super::state::folder_of_directory;
use omgcode_core::control::ControlStore;
use omgcode_core::memory::{
    self, MemoryEdit, MemoryError, MemoryRecord, MemoryScope, MemorySource, NewMemory,
};
use omgcode_core::turn::display_safe;

/// What the Memories page shows.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MemoriesView {
    /// Whether chat requests carry saved memories.
    pub use_memories: bool,
    /// Whether tool-enabled turns offer `memory_propose`.
    pub proposals: bool,
    /// Why the store could not be read, when it could not. The other fields
    /// are then the built-in values and nothing can be changed.
    pub error: Option<MemoryErrorView>,
    /// The workspaces a memory can be scoped to.
    pub workspaces: Vec<MemoryWorkspaceView>,
    /// Every saved memory, newest change first.
    pub memories: Vec<MemoryView>,
    /// Most bytes of one memory's text.
    pub max_text_bytes: usize,
    /// Most memories the store keeps.
    pub max_memories: usize,
}

/// A store failure's code and message, without a path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MemoryErrorView {
    pub code: &'static str,
    pub message: String,
}

/// A workspace a memory can belong to.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MemoryWorkspaceView {
    pub workspace_id: Uuid,
    /// The workspace folder's display name.
    pub folder_display: String,
}

/// One saved memory.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct MemoryView {
    pub id: Uuid,
    pub revision: u64,
    /// `global` or `workspace`.
    pub scope: MemoryScopeKind,
    /// The workspace of a `workspace` memory.
    pub workspace_id: Option<Uuid>,
    /// Whether that workspace is registered; a memory of an unregistered one
    /// is never sent.
    pub workspace_registered: bool,
    /// The saved text, for the editor and for change requests only.
    pub text: String,
    /// The text as the list shows it, escaped by core's `display_safe` so an
    /// invisible or direction-changing character beside the row's controls
    /// is visible.
    pub display_text: String,
    pub enabled: bool,
    pub always: bool,
    /// `operator` or `model_proposal`.
    pub source: MemorySourceKind,
    /// The session that proposed a `model_proposal` memory.
    pub source_session_id: Option<Uuid>,
    pub created_at: String,
    pub updated_at: String,
}

/// Where a memory applies, on the wire.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScopeKind {
    Global,
    Workspace,
}

/// How a memory was first saved, on the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySourceKind {
    Operator,
    ModelProposal,
}

/// A new memory.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryAddRequest {
    pub scope: MemoryScopeKind,
    pub workspace_id: Option<Uuid>,
    pub text: String,
    pub enabled: bool,
    pub always: bool,
}

/// A changed memory, against the revision the page showed.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryUpdateRequest {
    pub id: Uuid,
    pub revision: u64,
    pub scope: MemoryScopeKind,
    pub workspace_id: Option<Uuid>,
    pub text: String,
    pub enabled: bool,
    pub always: bool,
}

/// A memory to delete, against the revision the page showed.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryDeleteRequest {
    pub id: Uuid,
    pub revision: u64,
}

/// A change to the store switches. Only a switch that is given changes, so
/// a page that changes one never writes back a stale value of the other.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemorySwitchesRequest {
    pub use_memories: Option<bool>,
    pub proposals: Option<bool>,
}

/// A draft whose list text the editor shows beside **Save**.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryPreviewRequest {
    pub text: String,
}

/// A draft as the list would show it.
#[derive(Clone, Debug, Serialize)]
pub struct MemoryPreview {
    /// The draft escaped by core's `display_safe`, exactly as the list would
    /// show it once saved.
    pub display_text: String,
}

/// The largest draft previewed: four times the save limit, so a draft just
/// over the limit still shows what it holds.
const MAX_PREVIEW_BYTES: usize = 4 * memory::MAX_MEMORY_TEXT_BYTES;

impl DesktopService {
    /// `settings` only. The draft in the memory editor as the list would show
    /// it, so a hidden or direction-changing character is visible before
    /// **Save**. Reads and writes nothing.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a draft over four times the save limit.
    pub fn settings_memory_preview(
        &self,
        request: &MemoryPreviewRequest,
    ) -> Result<MemoryPreview, DesktopError> {
        if request.text.len() > MAX_PREVIEW_BYTES {
            return Err(DesktopError::invalid_request(
                "The draft is too long to preview.",
            ));
        }
        // A save trims the text the same way (`memory::check_text`), so the
        // preview is the row the save would show.
        Ok(MemoryPreview {
            display_text: display_safe(request.text.trim()),
        })
    }

    /// `settings` only. The Memories page. A store that cannot be read is
    /// shown as an error with the built-in switches and no memories.
    ///
    /// # Errors
    ///
    /// `busy` when the settings store stays held, `control` when it is
    /// invalid.
    pub fn settings_memories(&self) -> Result<MemoriesView, DesktopError> {
        Ok(self.workspace_context()?.page(&self.inner.data_root))
    }

    /// What the page needs from the settings store, read before a change is
    /// committed: a settings store held past its wait then fails the request
    /// before anything is saved, never after, so a saved change is never
    /// reported as failed and repeated.
    fn workspace_context(&self) -> Result<WorkspaceContext, DesktopError> {
        let store = self.inner.open_control()?;
        Ok(store
            .as_ref()
            .map_or_else(WorkspaceContext::default, |store| WorkspaceContext {
                offered: scope_workspaces(store),
                registered: store
                    .workspaces()
                    .map(|workspace| *workspace.id().as_uuid())
                    .collect(),
            }))
    }

    /// `settings` only. Save a new memory the operator typed.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a scope that names no workspace the page
    /// offers; the store's `memory_*` codes; and the errors of
    /// [`settings_memories`](Self::settings_memories).
    pub fn settings_memory_add(
        &self,
        request: MemoryAddRequest,
    ) -> Result<MemoriesView, DesktopError> {
        let context = self.workspace_context()?;
        let scope = context.checked_scope(request.scope, request.workspace_id, None)?;
        memory::add(
            &self.inner.data_root,
            NewMemory {
                scope,
                text: request.text,
                enabled: request.enabled,
                always: request.always,
                source: MemorySource::Operator,
            },
        )
        .map_err(|error| store_error(&error))?;
        Ok(context.page(&self.inner.data_root))
    }

    /// `settings` only. Change one memory against the revision the page
    /// showed.
    ///
    /// # Errors
    ///
    /// As [`settings_memory_add`](Self::settings_memory_add), plus
    /// `memory_not_found` and `memory_conflict`.
    pub fn settings_memory_update(
        &self,
        request: MemoryUpdateRequest,
    ) -> Result<MemoriesView, DesktopError> {
        let current = memory::load(&self.inner.data_root)
            .map_err(|error| store_error(&error))?
            .record(request.id)
            .map(|record| record.scope);
        let context = self.workspace_context()?;
        let scope = context.checked_scope(request.scope, request.workspace_id, current)?;
        memory::edit(
            &self.inner.data_root,
            request.id,
            request.revision,
            MemoryEdit {
                scope,
                text: request.text,
                enabled: request.enabled,
                always: request.always,
            },
        )
        .map_err(|error| store_error(&error))?;
        Ok(context.page(&self.inner.data_root))
    }

    /// `settings` only. Delete one memory against the revision the page
    /// showed.
    ///
    /// # Errors
    ///
    /// The store's `memory_*` codes and the errors of
    /// [`settings_memories`](Self::settings_memories).
    pub fn settings_memory_delete(
        &self,
        request: MemoryDeleteRequest,
    ) -> Result<MemoriesView, DesktopError> {
        let context = self.workspace_context()?;
        memory::delete(&self.inner.data_root, request.id, request.revision)
            .map_err(|error| store_error(&error))?;
        Ok(context.page(&self.inner.data_root))
    }

    /// `settings` only. Set whether chat uses memories and whether models
    /// may propose them. Switching use off keeps every memory.
    ///
    /// # Errors
    ///
    /// The store's `memory_*` codes and the errors of
    /// [`settings_memories`](Self::settings_memories).
    pub fn settings_set_memory_switches(
        &self,
        request: MemorySwitchesRequest,
    ) -> Result<MemoriesView, DesktopError> {
        let context = self.workspace_context()?;
        memory::change_settings(
            &self.inner.data_root,
            request.use_memories,
            request.proposals,
        )
        .map_err(|error| store_error(&error))?;
        Ok(context.page(&self.inner.data_root))
    }
}

/// The settings-store facts the page shows, read once per request.
#[derive(Default)]
struct WorkspaceContext {
    /// The workspaces a memory can be scoped to.
    offered: Vec<MemoryWorkspaceView>,
    /// Every registered workspace.
    registered: HashSet<Uuid>,
}

impl WorkspaceContext {
    /// The page, with the memory store read now. A store that cannot be read
    /// is shown as an error with the built-in switches and no memories.
    fn page(self, data_root: &std::path::Path) -> MemoriesView {
        let (snapshot, error) = match memory::load(data_root) {
            Ok(snapshot) => (snapshot, None),
            Err(error) => (
                memory::MemorySnapshot::default(),
                Some(MemoryErrorView {
                    code: error.code(),
                    message: message(&error),
                }),
            ),
        };
        let registered = |id: Uuid| self.registered.contains(&id);
        // Newest change first, compared as instants: the text of an RFC 3339
        // time with a fraction does not sort by time.
        let mut records: Vec<&memory::MemoryRecord> = snapshot.records.iter().collect();
        records.sort_by_key(|record| std::cmp::Reverse(record.changed_at()));
        let memories: Vec<MemoryView> = records
            .into_iter()
            .map(|record| view(record, &registered))
            .collect();
        MemoriesView {
            use_memories: snapshot.settings.use_memories,
            proposals: snapshot.settings.proposals,
            error,
            workspaces: self.offered,
            memories,
            max_text_bytes: memory::MAX_MEMORY_TEXT_BYTES,
            max_memories: memory::MAX_MEMORIES,
        }
    }

    /// The core scope for a requested one. A workspace must be one the page
    /// offers, or the scope `kept` that the memory already has.
    fn checked_scope(
        &self,
        kind: MemoryScopeKind,
        workspace_id: Option<Uuid>,
        kept: Option<MemoryScope>,
    ) -> Result<MemoryScope, DesktopError> {
        match (kind, workspace_id) {
            (MemoryScopeKind::Global, None) => Ok(MemoryScope::Global),
            (MemoryScopeKind::Workspace, Some(workspace_id)) => {
                let scope = MemoryScope::Workspace { workspace_id };
                let offered = self
                    .offered
                    .iter()
                    .any(|workspace| workspace.workspace_id == workspace_id);
                if kept == Some(scope) || offered {
                    Ok(scope)
                } else {
                    Err(DesktopError::invalid_request(
                        "Choose a registered workspace for this memory.",
                    ))
                }
            }
            _ => Err(DesktopError::invalid_request(
                "A workspace memory names one workspace, and a global memory none.",
            )),
        }
    }
}

/// The registered workspaces a memory can be scoped to: not a session
/// worktree, which uses its parent's memories, and not a review workspace.
fn scope_workspaces(store: &ControlStore) -> Vec<MemoryWorkspaceView> {
    store
        .workspaces()
        .filter(|workspace| store.worktree(workspace.id()).is_none())
        .filter(|workspace| {
            store
                .review_workspace_for(*workspace.id().as_uuid())
                .is_none()
        })
        .map(|workspace| MemoryWorkspaceView {
            workspace_id: *workspace.id().as_uuid(),
            folder_display: folder_of_directory(workspace.directory_path()),
        })
        .collect()
}

fn view(record: &MemoryRecord, registered: &dyn Fn(Uuid) -> bool) -> MemoryView {
    let (scope, workspace_id) = match record.scope {
        MemoryScope::Global => (MemoryScopeKind::Global, None),
        MemoryScope::Workspace { workspace_id } => (MemoryScopeKind::Workspace, Some(workspace_id)),
    };
    let (source, source_session_id) = match record.source {
        MemorySource::Operator => (MemorySourceKind::Operator, None),
        MemorySource::ModelProposal { session_id } => {
            (MemorySourceKind::ModelProposal, Some(session_id))
        }
    };
    MemoryView {
        id: record.id,
        revision: record.revision,
        scope,
        workspace_id,
        workspace_registered: workspace_id.is_some_and(registered),
        text: record.text.clone(),
        display_text: display_safe(&record.text),
        enabled: record.enabled,
        always: record.always,
        source,
        source_session_id,
        created_at: record.created_at.clone(),
        updated_at: record.updated_at.clone(),
    }
}

/// A sentence for the page. An I/O failure's cause can name a path, so only
/// its kind is kept.
fn message(error: &MemoryError) -> String {
    let text = match error {
        MemoryError::Io { operation, source } => {
            format!(
                "The memory store could not be {operation} ({}).",
                source.kind()
            )
        }
        MemoryError::Unconfirmed { operation, source } => {
            format!(
                "The change may have been saved, but the memory store could not be \
                 {operation} ({}), so it may not survive a crash. The list shows what the store \
                 holds now.",
                source.kind()
            )
        }
        other => other.to_string(),
    };
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn store_error(error: &MemoryError) -> DesktopError {
    DesktopError::memory(error.code(), message(error))
}
