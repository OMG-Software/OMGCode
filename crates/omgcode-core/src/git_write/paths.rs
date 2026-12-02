//! The paths a stage or unstage call may name.

use std::collections::HashSet;

use crate::git_read::MAX_PATH_BYTES;
use crate::git_read::layout::is_safe_relative;

use super::{GitWriteError, MAX_PATHS};

/// Check the whole list: one to [`MAX_PATHS`] distinct paths, each valid.
pub(super) fn validate_all(paths: &[String]) -> Result<(), GitWriteError> {
    if paths.is_empty() || paths.len() > MAX_PATHS {
        return Err(GitWriteError::InvalidArgument);
    }
    let mut seen = HashSet::new();
    for path in paths {
        validate_one(path)?;
        if !seen.insert(path.as_str()) {
            return Err(GitWriteError::InvalidArgument);
        }
    }
    Ok(())
}

/// Check one path without any I/O.
///
/// The shape is the read tool's: relative, `/` separators, no `.`, `..`, or
/// empty component. A trailing `/` names a directory and is refused. A
/// `.git` or `.OMGCode` component is refused in any case, with trailing dots
/// or spaces, and as the Windows short names of those entries.
pub(super) fn validate_one(path: &str) -> Result<(), GitWriteError> {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.chars().any(super::is_display_unsafe)
        || !is_safe_relative(path)
    {
        return Err(GitWriteError::InvalidArgument);
    }
    if path.split('/').any(protected) {
        return Err(GitWriteError::PathRefused);
    }
    Ok(())
}

/// Whether a path component names the Git folder or the application's own
/// folder, or an alias of one.
fn protected(component: &str) -> bool {
    let name = component.trim_end_matches(['.', ' ']);
    ["git~1", ".git", ".omgcode", "omgcod~1"]
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}
