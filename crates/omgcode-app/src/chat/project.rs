//! The workspace's `AGENTS.md` for one tool-enabled chat turn (ADR-0125).
//!
//! The core reads the file through the file broker under the workspace's live
//! `read` state and returns it as untrusted, request-only text. This module
//! only supplies the turn's known-token guard and filter, so a configured
//! server token never reaches a model request through the file, and counts the
//! message in the context estimate. A missing, unreadable, or unauthorized file
//! loads nothing and is not an error.

use omgcode_core::context::MESSAGE_OVERHEAD;
use omgcode_core::policy::WorkspaceId;
use omgcode_core::project_instructions;
use omgcode_core::prompt::ProjectInstructionsPrompt;
use omgcode_core::session::SessionJournal;

use crate::secrets::redact_known_secret;

/// Load the workspace's project instructions, or `None` when the workspace
/// does not let the application read them or has none.
pub(super) fn load(
    data_root: &std::path::Path,
    journal: &SessionJournal,
    workspace_id: WorkspaceId,
    token: Option<&str>,
) -> Option<ProjectInstructionsPrompt> {
    // A journal older than version 3 cannot record the manifest field, so a
    // turn in one sends none; the runtime applies the same gate (ADR-0125).
    if !journal.supports_project_instructions() {
        return None;
    }
    let guard = |text: &str| token.is_none_or(|token| token.is_empty() || !text.contains(token));
    let filter = |text: &str| redact_known_secret(text, token);
    project_instructions::load(
        data_root,
        journal.snapshot().session_id,
        workspace_id,
        Some(&guard),
        Some(&filter),
    )
}

/// Bytes the project instructions add to a request, counted as the provider
/// counts them: the message text plus a fixed per-message overhead.
pub(super) fn context_bytes(project: Option<&ProjectInstructionsPrompt>) -> usize {
    project.map_or(0, |project| {
        project
            .message_text()
            .len()
            .saturating_add(MESSAGE_OVERHEAD)
    })
}
