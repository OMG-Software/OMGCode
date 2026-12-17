//! The saved memories one chat turn carries (ADR-0167).
//!
//! The core store and its local keyword match choose them; this module only
//! resolves which workspace's memories apply, drops a memory that holds the
//! turn's known token, and counts the message in the context estimate. Every
//! provider receives the same labelled user message, so memories work with any
//! model connection. A review session carries none.
//!
//! A store that cannot be read loads nothing and the turn runs without
//! memories: the `settings` window's Memories page shows the failure. Nothing
//! falls back to another store.

use std::path::Path;

use omgcode_core::context::MESSAGE_OVERHEAD;
use omgcode_core::control::ControlStore;
use omgcode_core::memory::{self, MemoriesPrompt};
use omgcode_core::session::SessionJournal;
use uuid::Uuid;

/// Choose the memories for a turn whose operator message is `message`, or
/// `None` when none applies.
pub(super) fn load(
    data_root: &Path,
    journal: &SessionJournal,
    message: &str,
    token: Option<&str>,
) -> Option<MemoriesPrompt> {
    // A journal older than version 3 cannot record the manifest field.
    if !journal.supports_project_instructions() {
        return None;
    }
    let mut snapshot = memory::load(data_root).ok()?;
    if !snapshot.settings.use_memories {
        return None;
    }
    let workspace = match workspace(data_root, journal.snapshot().workspace_id) {
        Scope::Review => return None,
        Scope::Workspace(workspace) => Some(workspace),
        Scope::GlobalOnly => None,
    };
    // A memory that holds the configured server token is never sent.
    if let Some(token) = token.filter(|token| !token.is_empty()) {
        snapshot
            .records
            .retain(|record| !record.text.contains(token));
    }
    MemoriesPrompt::choose(&snapshot, workspace, message)
}

enum Scope {
    Review,
    Workspace(Uuid),
    GlobalOnly,
}

/// The registered workspace whose memories a session in `recorded` receives:
/// a session worktree's parent (ADR-0164). An unregistered workspace, or
/// settings that cannot be read, receive global memories only.
fn workspace(data_root: &Path, recorded: Uuid) -> Scope {
    let Ok(Some(control)) = ControlStore::open_existing_waiting(data_root) else {
        return Scope::GlobalOnly;
    };
    if control.review_workspace_for(recorded).is_some() {
        return Scope::Review;
    }
    match control.registered_workspace(recorded) {
        Some(registration) => {
            Scope::Workspace(*control.settings_owner(registration.id()).as_uuid())
        }
        None => Scope::GlobalOnly,
    }
}

/// Bytes the memories add to a request, counted as the provider counts them.
pub(super) fn context_bytes(memories: Option<&MemoriesPrompt>) -> usize {
    memories.map_or(0, |memories| {
        memories
            .message_text()
            .len()
            .saturating_add(MESSAGE_OVERHEAD)
    })
}
