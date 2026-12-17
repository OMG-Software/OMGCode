//! The `settings` window's Memories page (ADR-0168).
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

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::DesktopService;
use super::error::DesktopError;
use super::state::folder_of_directory;
use omgcode_core::control::ControlStore;
use omgcode_core::memory::{
    self, MemoryEdit, MemoryError, MemoryRecord, MemoryScope, MemorySource, NewMemory,
};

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
    pub text: String,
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

impl DesktopService {
    /// `settings` only. The Memories page. A store that cannot be read is
    /// shown as an error with the built-in switches and no memories.
    ///
    /// # Errors
    ///
    /// `busy` when the settings store stays held, `control` when it is
    /// invalid.
    pub fn settings_memories(&self) -> Result<MemoriesView, DesktopError> {
        let store = self.inner.open_control()?;
        let workspaces = store.as_ref().map(scope_workspaces).unwrap_or_default();
        let (snapshot, error) = match memory::load(&self.inner.data_root) {
            Ok(snapshot) => (snapshot, None),
            Err(error) => (
                memory::MemorySnapshot::default(),
                Some(MemoryErrorView {
                    code: error.code(),
                    message: message(&error),
                }),
            ),
        };
        let registered = |id: Uuid| {
            store
                .as_ref()
                .is_some_and(|store| store.registered_workspace(id).is_some())
        };
        let mut memories: Vec<MemoryView> = snapshot
            .records
            .iter()
            .map(|record| view(record, &registered))
            .collect();
        memories.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        Ok(MemoriesView {
            use_memories: snapshot.settings.use_memories,
            proposals: snapshot.settings.proposals,
            error,
            workspaces,
            memories,
            max_text_bytes: memory::MAX_MEMORY_TEXT_BYTES,
            max_memories: memory::MAX_MEMORIES,
        })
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
        let scope = self.checked_scope(request.scope, request.workspace_id, None)?;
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
        self.settings_memories()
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
        let scope = self.checked_scope(request.scope, request.workspace_id, current)?;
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
        self.settings_memories()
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
        memory::delete(&self.inner.data_root, request.id, request.revision)
            .map_err(|error| store_error(&error))?;
        self.settings_memories()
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
        memory::change_settings(
            &self.inner.data_root,
            request.use_memories,
            request.proposals,
        )
        .map_err(|error| store_error(&error))?;
        self.settings_memories()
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
                if kept == Some(scope) {
                    return Ok(scope);
                }
                let offered = self
                    .inner
                    .open_control()?
                    .as_ref()
                    .map(scope_workspaces)
                    .unwrap_or_default()
                    .iter()
                    .any(|workspace| workspace.workspace_id == workspace_id);
                if offered {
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
