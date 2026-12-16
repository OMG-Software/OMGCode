//! Bounded, read-only Git queries for a model tool.
//!
//! The reader takes plain paths and returns plain text, so it can run in the
//! process or inside a confined worker. It never runs a program, hook, filter,
//! or driver, and never writes a file. Git metadata is untrusted; the controls
//! are:
//!
//! - The repository is opened with the shared isolated options of
//!   [`crate::git_open`] (ADR-0085): no system, user, or environment
//!   configuration, no `include`, and no section of the repository's own
//!   configuration. No `filter`, `diff`, or `core.fsmonitor` command is then
//!   known, and `gix` is built without `fsmonitor` or any network or
//!   credential feature.
//! - Content is compared as stored: a diff applies no attribute, filter,
//!   textconv, or external driver. The one exception is the unstaged diff: it
//!   compares a worktree file whose blob holds no CR after converting CRLF to
//!   LF, so an empty diff does not prove that the stored bytes equal the file.
//!   An index entry whose recorded stat data matches its file, and is not
//!   racily clean, is trusted as unchanged without reading the file, as Git
//!   does.
//! - An unmerged path is listed as `* Unmerged path <name>` and not compared.
//!   A gitlink (submodule pointer) is compared by its id in the staged and the
//!   commit diff and skipped in the unstaged diff; no submodule is opened. A
//!   worktree file that cannot be read is listed as not read, with a reason,
//!   never as changed.
//! - Exactly the `worktree` folder is opened, with no search of parent
//!   folders, and only two layouts are accepted (see the [`layout`] module).
//!   The Git folder, the common folder, and the object folder must lie inside
//!   the caller's `boundary`. `objects/info/alternates` is refused because
//!   `gix` 0.91 offers no switch to turn alternates off, and alternates can
//!   name object folders anywhere. An empty regular file that is not a link
//!   names none and is accepted (ADR-0165).
//! - Revisions and paths are validated before any input is read. A path only
//!   filters the entries of a tree or the index; it is never opened. A
//!   worktree file is read only for an index entry whose path passed the same
//!   check, never through a link, and never when it resolves outside the
//!   worktree.
//! - Every output is bounded by the caller's byte limit and by fixed entry
//!   limits, and every repository-derived string is stripped of control
//!   characters and bidirectional overrides.
//!
//! Residual: a writer that changes the worktree while a diff reads it can
//! redirect one read between the link check and the open. The boundary check
//! of the open repository does not cover that window; a confined worker does.

mod diff;
mod history;
pub(crate) mod layout;
mod output;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use thiserror::Error;

use output::Output;

/// The longest revision, in bytes.
pub const MAX_REVISION_BYTES: usize = 256;
/// The longest path filter, in bytes.
pub const MAX_PATH_BYTES: usize = 1024;
/// The default number of commits a log lists.
pub const DEFAULT_LOG_LIMIT: u32 = 20;
/// The most commits a log lists.
pub const MAX_LOG_LIMIT: u32 = 100;

/// A Git read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitReadOperation {
    /// The branch and the changed paths.
    Status,
    /// A unified diff of the worktree or the index.
    Diff,
    /// Commits reachable from a revision.
    Log,
    /// One commit with its diff against its first parent.
    Show,
    /// Local branches and linked worktrees.
    Branches,
}

/// One Git read request. Fields an operation does not use must be unset.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitReadRequest {
    /// What to read.
    pub operation: GitReadOperation,
    /// A revision for `Log` and `Show`; `HEAD` when unset.
    pub revision: Option<String>,
    /// A repository-relative path filter for `Diff` and `Show`.
    pub path: Option<String>,
    /// For `Diff`: compare the index with `HEAD` instead of the worktree with
    /// the index.
    pub staged: bool,
    /// For `Log`: the commit count, 1 to [`MAX_LOG_LIMIT`].
    pub limit: Option<u32>,
}

/// The text of a read and whether it was cut short.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitReadOutput {
    /// The sanitised text, at most the caller's byte limit.
    pub text: String,
    /// Whether the byte limit or a fixed entry limit cut the output.
    pub truncated: bool,
}

/// Why a read produced no output. The messages are fixed and carry no
/// repository content.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum GitReadError {
    /// The worktree folder has no `.git` entry.
    #[error("the folder is not a Git repository")]
    NotRepository,
    /// The repository layout or a link could read outside the boundary.
    #[error("the repository is refused: {0}")]
    Refused(&'static str),
    /// The request is not valid.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    /// The revision names no commit.
    #[error("the revision is unknown")]
    UnknownRevision,
    /// The interrupt flag was set.
    #[error("the read was interrupted")]
    Interrupted,
    /// The repository could not be read.
    #[error("the repository cannot be read: {0}")]
    Unreadable(&'static str),
}

impl GitReadRequest {
    /// A request for `operation` with every other field unset.
    #[must_use]
    pub fn new(operation: GitReadOperation) -> Self {
        Self {
            operation,
            revision: None,
            path: None,
            staged: false,
            limit: None,
        }
    }

    /// Check the request without any I/O.
    ///
    /// # Errors
    ///
    /// [`GitReadError::InvalidArgument`] for a field the operation does not
    /// take, or a revision, path, or limit that is out of bounds.
    pub fn validate(&self) -> Result<(), GitReadError> {
        let takes_revision = matches!(
            self.operation,
            GitReadOperation::Log | GitReadOperation::Show
        );
        let takes_path = matches!(
            self.operation,
            GitReadOperation::Diff | GitReadOperation::Show
        );
        if self.revision.is_some() && !takes_revision {
            return Err(GitReadError::InvalidArgument(
                "this operation takes no revision",
            ));
        }
        if self.path.is_some() && !takes_path {
            return Err(GitReadError::InvalidArgument(
                "this operation takes no path",
            ));
        }
        if self.staged && self.operation != GitReadOperation::Diff {
            return Err(GitReadError::InvalidArgument(
                "only a diff takes the staged option",
            ));
        }
        match (self.operation, self.limit) {
            (GitReadOperation::Log, Some(limit)) if !(1..=MAX_LOG_LIMIT).contains(&limit) => {
                return Err(GitReadError::InvalidArgument(
                    "the limit must be from 1 to 100",
                ));
            }
            (GitReadOperation::Log, _) | (_, None) => {}
            (_, Some(_)) => {
                return Err(GitReadError::InvalidArgument(
                    "this operation takes no limit",
                ));
            }
        }
        if let Some(revision) = &self.revision {
            validate_revision(revision)?;
        }
        if let Some(path) = &self.path {
            validate_path(path)?;
        }
        Ok(())
    }
}

pub(crate) fn validate_revision(revision: &str) -> Result<(), GitReadError> {
    if revision.is_empty() || revision.len() > MAX_REVISION_BYTES {
        return Err(GitReadError::InvalidArgument(
            "the revision must be 1 to 256 bytes",
        ));
    }
    if revision.starts_with('-') {
        return Err(GitReadError::InvalidArgument(
            "the revision must not start with '-'",
        ));
    }
    if revision.chars().any(char::is_control) {
        return Err(GitReadError::InvalidArgument(
            "the revision must not contain control characters",
        ));
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<(), GitReadError> {
    if path.is_empty() || path.len() > MAX_PATH_BYTES {
        return Err(GitReadError::InvalidArgument(
            "the path must be 1 to 1024 bytes",
        ));
    }
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    if !layout::is_safe_relative(trimmed) {
        return Err(GitReadError::InvalidArgument(
            "the path must be relative, with '/' separators and no '..'",
        ));
    }
    Ok(())
}

/// Run one read.
///
/// `worktree` is opened exactly. `boundary` is the folder that every file the
/// read touches must lie in; it may equal `worktree`. The text is at most
/// `max_bytes` bytes. `should_interrupt` is checked between items and files.
///
/// # Errors
///
/// A [`GitReadError`]; nothing is partly returned.
pub fn read_repository(
    worktree: &Path,
    boundary: &Path,
    request: &GitReadRequest,
    max_bytes: usize,
    should_interrupt: &AtomicBool,
) -> Result<GitReadOutput, GitReadError> {
    read_repository_in(
        worktree,
        boundary,
        None,
        request,
        max_bytes,
        should_interrupt,
    )
}

/// [`read_repository`] for a worktree workspace, whose Git common folder is
/// `common`, the parent repository's `.git` outside `boundary` (ADR-0164).
/// With `None` it is [`read_repository`].
///
/// # Errors
///
/// A [`GitReadError`]; nothing is partly returned.
pub fn read_repository_in(
    worktree: &Path,
    boundary: &Path,
    common: Option<&Path>,
    request: &GitReadRequest,
    max_bytes: usize,
    should_interrupt: &AtomicBool,
) -> Result<GitReadOutput, GitReadError> {
    request.validate()?;
    check(should_interrupt)?;
    let bounds = layout::Bounds {
        folder: boundary,
        common,
    };
    let contained = layout::open_contained_in(worktree, bounds)?;
    check(should_interrupt)?;
    let context = Context {
        repository: &contained.repository,
        worktree: &contained.root,
        common_dir: &contained.common_dir,
        interrupt: should_interrupt,
    };
    let mut out = Output::new(max_bytes);
    match request.operation {
        GitReadOperation::Status => history::status(&context, &mut out)?,
        GitReadOperation::Diff => diff::working_or_staged(&context, request, &mut out)?,
        GitReadOperation::Log => history::log(&context, request, &mut out)?,
        GitReadOperation::Show => history::show(&context, request, &mut out)?,
        GitReadOperation::Branches => history::branches(&context, &mut out)?,
    }
    check(should_interrupt)?;
    let (text, truncated) = out.finish();
    Ok(GitReadOutput { text, truncated })
}

/// What one read works on.
pub(crate) struct Context<'a> {
    pub(crate) repository: &'a gix::Repository,
    /// The canonical worktree folder.
    pub(crate) worktree: &'a Path,
    /// The canonical common folder.
    pub(crate) common_dir: &'a Path,
    pub(crate) interrupt: &'a AtomicBool,
}

impl Context<'_> {
    pub(crate) fn check(&self) -> Result<(), GitReadError> {
        check(self.interrupt)
    }
}

fn check(interrupt: &AtomicBool) -> Result<(), GitReadError> {
    if interrupt.load(Ordering::Acquire) {
        Err(GitReadError::Interrupted)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod diff_tests;
#[cfg(test)]
mod tests;
