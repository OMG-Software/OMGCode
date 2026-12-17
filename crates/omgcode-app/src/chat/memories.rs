//! The saved memories one chat turn carries (ADR-0169).
//!
//! The core store and its local keyword match choose them; this module only
//! resolves which workspace's memories apply, drops a memory that holds the
//! turn's known token, and counts the message in the context estimate. Every
//! provider receives the same labelled user message, so memories work with any
//! model connection. A review session carries global memories only: never a
//! workspace's, whose project facts are not the reviewed repository's.
//!
//! A store that cannot be read loads nothing and the turn runs without
//! memories: the `settings` window's Memories page shows the failure. Nothing
//! falls back to another store.

use std::path::Path;

use omgcode_core::context::MESSAGE_OVERHEAD;
use omgcode_core::memory::{self, MemoriesPrompt, SessionScope};
use omgcode_core::session::SessionJournal;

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
    let workspace = match memory::session_scope(data_root, journal.snapshot().workspace_id) {
        SessionScope::Workspace(workspace) => Some(workspace),
        SessionScope::Review | SessionScope::GlobalOnly => None,
    };
    // A memory that holds the configured server token is never sent.
    if let Some(token) = token.filter(|token| !token.is_empty()) {
        snapshot
            .records
            .retain(|record| !record.text.contains(token));
    }
    MemoriesPrompt::choose(&snapshot, workspace, message)
}

/// The bytes of the memories the session's next turn sends whatever its
/// message says: the enabled **Always send** ones that apply to it, chosen as
/// a turn chooses them for an empty message. Word-matched memories depend on
/// the message, which the trigger counts with them. `None` when the session
/// sends no memories at all: sending is off, the store cannot be read, or the
/// journal predates the manifest field. The server token is not known here,
/// so a memory that holds it is still counted, which only overstates.
pub(crate) fn always_sent_bytes(data_root: &Path, journal: &SessionJournal) -> Option<usize> {
    if !journal.supports_project_instructions() {
        return None;
    }
    let sending = memory::load(data_root).is_ok_and(|snapshot| snapshot.settings.use_memories);
    sending.then(|| context_bytes(load(data_root, journal, "", None).as_ref()))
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
