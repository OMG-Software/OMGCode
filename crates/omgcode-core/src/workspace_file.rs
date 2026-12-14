//! One file of a registered workspace, for the operator's own view and for
//! opening it in another application (ADR-0155).
//!
//! Like a listing (ADR-0083) this is not a model action and not a policy
//! decision. It does not need the workspace's `read` preference, writes no
//! audit record, and grants nothing. The file is named by request components
//! that [`crate::workspace_entries::validate_components`] accepts, and is read
//! only through the broker's handle on the registered workspace, opened by its
//! recorded identities: no link is followed, the `.OMGCode` store is refused,
//! and only an ordinary single-link regular file is read.

use std::io;
use std::path::PathBuf;

use omgcode_platform::broker::{self, is_missing_entry, is_oversize_entry};

use crate::control::ControlStore;
use crate::policy::WorkspaceId;
use crate::workspace_entries::{EntriesError, EntriesScope, entries_scope, open_scope};

/// The largest file shown in full, in bytes. It equals the broker's bound.
pub const MAX_VIEW_BYTES: usize = broker::MAX_FILE_BYTES;

/// What a view of one file found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FileContent {
    /// The whole file, which is valid UTF-8 with no NUL byte.
    Text(String),
    /// The file is not valid UTF-8 or holds a NUL byte. Nothing is returned.
    Binary,
    /// The file is larger than [`MAX_VIEW_BYTES`]. Nothing is returned.
    TooLarge,
}

/// A file that may be handed to another application: its native path, the
/// folder it is in, and whether its content read as text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenTarget {
    /// The file's absolute path, below the workspace's recorded folder.
    pub path: PathBuf,
    /// The folder that holds it, for the application to start in.
    pub folder: PathBuf,
    /// The file is at most [`MAX_VIEW_BYTES`], valid UTF-8, and has no NUL.
    pub text: bool,
}

/// Validate `components` as a file path and take the recorded folders of a
/// registered workspace, as [`entries_scope`] does. An empty path names the
/// workspace itself, which is not a file, and is refused.
///
/// # Errors
///
/// [`EntriesError::InvalidPath`] for no component or an unacceptable one,
/// then [`EntriesError::Control`] for an unknown workspace or missing root.
pub fn file_scope(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    components: &[String],
) -> Result<EntriesScope, EntriesError> {
    if components.is_empty() {
        return Err(EntriesError::InvalidPath("no file named"));
    }
    entries_scope(control, workspace_id, components)
}

/// Read the file of `scope` for display. Call it after the control store is
/// released, as for a listing.
///
/// # Errors
///
/// [`EntriesError::Changed`] when a folder no longer matches its record,
/// [`EntriesError::Native`] for a missing file, a folder, a link, a special
/// or multiply linked file, or a failed read.
pub fn view_file(scope: &EntriesScope) -> Result<FileContent, EntriesError> {
    let (workspace, _) = open_scope(scope)?;
    match workspace.read(scope.target(), MAX_VIEW_BYTES) {
        Ok(bytes) => Ok(classify(bytes)),
        Err(error) if is_oversize_entry(&error) => Ok(FileContent::TooLarge),
        Err(error) => Err(EntriesError::Native(error)),
    }
}

/// Check that `scope` names an ordinary file of the workspace now and return
/// its native path. Call it after the control store is released.
///
/// The check is the broker's bounded read, which opens the file through the
/// workspace handle without following a link and refuses anything but an
/// ordinary single-link regular file; a file larger than [`MAX_VIEW_BYTES`]
/// passes the check and is not text. A path is not a handle: the file can be
/// replaced between this check and the moment another program opens it by
/// path.
///
/// # Errors
///
/// As [`view_file`].
pub fn open_target(scope: &EntriesScope) -> Result<OpenTarget, EntriesError> {
    let (workspace, folder) = open_scope(scope)?;
    let text = match workspace.read(scope.target(), MAX_VIEW_BYTES) {
        Ok(bytes) => matches!(classify(bytes), FileContent::Text(_)),
        Err(error) if is_oversize_entry(&error) => false,
        Err(error) => return Err(EntriesError::Native(error)),
    };
    let path = folder.join(scope.target().to_path_buf());
    let parent = path
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| EntriesError::Native(io::Error::from(io::ErrorKind::InvalidInput)))?;
    Ok(OpenTarget {
        path,
        folder: parent,
        text,
    })
}

/// Whether a failure means that the file is not there.
#[must_use]
pub fn is_missing(error: &EntriesError) -> bool {
    matches!(error, EntriesError::Native(error) if is_missing_entry(error))
}

fn classify(bytes: Vec<u8>) -> FileContent {
    if bytes.contains(&0) {
        return FileContent::Binary;
    }
    String::from_utf8(bytes).map_or(FileContent::Binary, FileContent::Text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_utf8_without_nul_and_everything_else_is_binary() {
        assert_eq!(
            classify(b"fn main() {}\n".to_vec()),
            FileContent::Text("fn main() {}\n".to_owned())
        );
        assert_eq!(classify(Vec::new()), FileContent::Text(String::new()));
        assert_eq!(classify(b"a\0b".to_vec()), FileContent::Binary);
        assert_eq!(classify(vec![0xff, 0xfe, 0x41]), FileContent::Binary);
    }
}
