//! A workspace's `AGENTS.md` as request-only project instructions (ADR-0125).
//!
//! Most coding assistants read the project's contributor file before they work.
//! Here the model could only read it as a tool call, through 15 KiB slices, and
//! stopped before the end of a 30 KiB file, which put its last sections out of
//! reach. The core now reads the file itself at the start of a tool-enabled
//! turn and sends it as one labelled user message ([`ProjectInstructionsPrompt`]).
//!
//! Reading is the model's own read, made by the application, so it passes
//! through the same checks:
//!
//! - the workspace's effective `read` state must be `allow` (which also needs
//!   `model_tools`). Under `prompt` a read needs an approval per call, so
//!   nothing is read without one, and under `deny` nothing is read at all;
//! - the file is read through the file broker with a fresh session binding, so
//!   it must be one regular, single-link file named `AGENTS.md` in the
//!   workspace root, opened relative to the workspace handle with no link or
//!   reparse point followed, and the read is recorded in the file-operation
//!   journal like any other;
//! - the text must be UTF-8 and pass the caller's known-secret guard.
//!
//! Anything else, including a missing file, loads nothing and is not an error:
//! the turn runs as before. The text is untrusted workspace data. It cannot
//! grant a permission, approve an action, or override the compiled base prompt.

use std::path::{Path, PathBuf};

use omgcode_platform::broker::MAX_FILE_BYTES;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::control::ControlStore;
use crate::files::{FileBroker, FileTarget};
use crate::policy::{Access, WorkspaceId};
use crate::prompt::{
    MAX_PROJECT_INSTRUCTIONS_BYTES, PROJECT_INSTRUCTIONS_FILE, ProjectInstructionsPrompt,
};
use crate::workspace_entries::{EntryClass, WorkspaceEntry, entries_scope, list_entries};

/// Whether live settings let the application read the project instructions for
/// `workspace_id`: it is registered and its effective `read` state is `allow`.
///
/// Any settings failure counts as no. The settings lock is released before this
/// returns.
#[must_use]
pub fn is_authorized(data_directory: &Path, workspace_id: WorkspaceId) -> bool {
    match ControlStore::open_existing_waiting(data_directory) {
        Ok(Some(control)) => authorized(&control, workspace_id),
        Ok(None) | Err(_) => false,
    }
}

fn authorized(control: &ControlStore, workspace_id: WorkspaceId) -> bool {
    control
        .workspace(workspace_id)
        .is_some_and(|workspace| workspace.permissions().model_read() == Access::Allow)
}

/// Read the workspace's `AGENTS.md` for one turn, or `None` when there is
/// nothing to send.
///
/// `guard` is the caller's known-secret check on the decoded file: a file that
/// fails it is sent only after `filter` has removed the secret and the result
/// passes the guard, and otherwise not at all. The settings lock is released
/// before this returns, and nothing is held across a model request.
#[must_use]
pub fn load(
    data_directory: &Path,
    session_id: Uuid,
    workspace_id: WorkspaceId,
    guard: Option<&dyn Fn(&str) -> bool>,
    filter: Option<&dyn Fn(&str) -> String>,
) -> Option<ProjectInstructionsPrompt> {
    // Most workspaces have no such file. A read that fails is still an audited
    // operation, so one failed read per turn would fill the file-operation
    // journal for nothing. The operator's own listing of the root, which is not
    // a model action and writes no audit record, shows first whether a regular
    // file of that name is there; the audited read follows only then. A listing
    // that was cut short cannot show absence, so the read is attempted.
    let scope = {
        let control = ControlStore::open_existing_waiting(data_directory)
            .ok()
            .flatten()?;
        if !authorized(&control, workspace_id) {
            return None;
        }
        entries_scope(&control, workspace_id, &[]).ok()?
    };
    let listing = list_entries(&scope).ok()?;
    if !listing.truncated && !listing.entries.iter().any(names_the_file) {
        return None;
    }
    // The settings are read again for the read itself, which holds them.
    let mut control = ControlStore::open_existing_waiting(data_directory)
        .ok()
        .flatten()?;
    if !authorized(&control, workspace_id) {
        return None;
    }
    let binding = control.bind_session(session_id, workspace_id).ok()?;
    let target = FileTarget {
        session_id,
        workspace_id,
        path: PathBuf::from(PROJECT_INSTRUCTIONS_FILE),
    };
    let read = FileBroker::new(&mut control)
        .read(&binding, &target, MAX_FILE_BYTES)
        .ok()?;
    drop(control);
    let text = std::str::from_utf8(&read.bytes).ok()?;
    let sendable = match guard {
        Some(guard) if !guard(text) => {
            let redacted = filter?(text);
            if !guard(&redacted) {
                return None;
            }
            redacted
        }
        _ => text.to_owned(),
    };
    if sendable.trim().is_empty() {
        return None;
    }
    let body = cut(&sendable, MAX_PROJECT_INSTRUCTIONS_BYTES);
    Some(ProjectInstructionsPrompt {
        file_sha256: sha256_hex(&read.bytes),
        file_bytes: u64::try_from(read.bytes.len()).ok()?,
        truncated: body.len() < sendable.len(),
        body: body.to_owned(),
    })
}

/// Whether a listed entry is a regular file called `AGENTS.md`, in any ASCII
/// case, as a case-insensitive file system lists it. The read names the file
/// exactly, so a name that differs in case on a case-sensitive one loads nothing.
fn names_the_file(entry: &WorkspaceEntry) -> bool {
    entry.kind == EntryClass::File
        && !entry.lossy
        && entry.name.eq_ignore_ascii_case(PROJECT_INSTRUCTIONS_FILE)
}

/// The longest prefix of `text` that is at most `max` bytes and ends on a
/// character boundary.
fn cut(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_ends_on_a_character_boundary() {
        assert_eq!(cut("abcdef", 4), "abcd");
        assert_eq!(cut("abc", 10), "abc");
        // Each euro sign is three bytes; a cut at 4 keeps one whole sign.
        assert_eq!(cut("€€€", 4), "€");
        assert_eq!(cut("€", 2), "");
        assert_eq!(cut("", 0), "");
    }

    #[test]
    fn the_digest_is_lowercase_hex_of_the_bytes() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
