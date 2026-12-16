//! Bounded Git writes for a model tool: stage, unstage, commit, and branch
//! create and delete (ADR-0134, decisions 3 and 5 to 7).
//!
//! The engine takes plain paths and plain values, so it can run in a confined
//! worker (the hidden `omgcode git-worker`). It starts no program: `gix` runs
//! no hook, signs nothing, and runs no filter driver, and the repository is
//! opened with the isolated options of [`crate::git_open`], which drop every
//! section of the repository's own configuration.
//!
//! # Prepare, then apply
//!
//! Every operation has two calls. [`prepare`] reads only, and returns the
//! state the operation depends on as [`Expectations`] together with a small
//! [`Review`]. [`apply`] recomputes that state, returns
//! [`GitWriteError::Changed`] when anything differs, and then writes. An
//! approval can therefore cover the expectations and never content that
//! changed after it was reviewed. The window between the recompute and the
//! write is closed only by the lock files `gix` uses (the index lock, a
//! reference lock, and a compare-and-swap on the reference value); a writer
//! that changes the worktree after a file was read is not detected (the
//! residual of ADR-0133). Stage writes each blob as soon as its file matched
//! its expectation, so a later mismatch can leave an unreferenced blob in the
//! object folder; nothing refers to it.
//!
//! # Controls
//!
//! - **Configuration as values.** Only `core.autocrlf`, `core.eol`,
//!   `core.filemode`, `core.symlinks`, and `core.ignorecase` are read, as
//!   plain values from the repository's own `config` (and `config.worktree`
//!   when `extensions.worktreeConfig` is true), with no `include` processing,
//!   from a file of at most 1 MiB opened without following a link. Nothing
//!   else of the repository's configuration is read.
//! - **Explicit identity.** `gix` would read the author and committer from
//!   configuration that the open drops, so every signature is built from the
//!   identity the caller passes, never from `commit()` or `reference()`.
//! - **Paths.** A path to stage or unstage is validated like the read tool's
//!   path, and also refuses a `.git` or `.OMGCode` component (any case, and
//!   the Windows spellings that name the same entry), directories, and
//!   submodule entries. Every parent component is checked not to be a link.
//! - **Filters.** A path whose attributes name a `filter` driver or a
//!   `working-tree-encoding` is refused with
//!   [`GitWriteError::FilterUnsupported`] rather than stored unconverted.
//! - **Errors.** [`GitWriteError`] is a closed enum with stable codes and
//!   fixed messages. No path, revision, or `gix` message reaches the model
//!   through it.

mod branch;
mod commit;
mod linked;
mod open;
mod paths;
mod stage;
mod tree;
mod worktree;

pub use worktree::{
    BranchOutcome, MAX_BASE_BYTES, WorktreeAddRequest, WorktreeAdded, WorktreeRemoveRequest,
    WorktreeRemoved, add_worktree, remove_worktree,
};

#[cfg(test)]
mod index_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod worktree_tests;

use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::control::GitIdentity;
use crate::git_read::GitReadError;
use crate::git_read::layout::Bounds;

pub use open::MAX_CONFIG_BYTES;

/// Check a branch name as a branch creation does.
///
/// # Errors
///
/// [`GitWriteError::InvalidArgument`] for a name Git would refuse.
pub(crate) fn validate_branch_name(branch: &str) -> Result<(), GitWriteError> {
    branch::validate_name(branch)
}

/// The most paths one stage or unstage call names.
pub const MAX_PATHS: usize = 64;
/// The most characters in a commit message.
pub const MAX_MESSAGE_CHARS: usize = 4000;
/// The most bytes of one staged file.
pub const MAX_STAGE_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// The most bytes read from every staged file in one call.
pub const MAX_STAGE_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
/// The most staged path names a commit review lists.
pub const MAX_REVIEW_PATHS: usize = 200;
/// The longest path name a review keeps, in bytes.
pub const MAX_REVIEW_NAME_BYTES: usize = 512;
/// The longest branch name, in bytes.
pub const MAX_BRANCH_BYTES: usize = 200;

/// A Git write, as the model tool names it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum GitWriteRequest {
    /// Stage one to [`MAX_PATHS`] files, symbolic links, or removals.
    Stage {
        /// Workspace-relative paths with `/` separators.
        paths: Vec<String>,
    },
    /// Reset one to [`MAX_PATHS`] index entries to `HEAD`.
    Unstage {
        /// Workspace-relative paths with `/` separators.
        paths: Vec<String>,
    },
    /// Commit the index on the current branch.
    Commit {
        /// The message, 1 to [`MAX_MESSAGE_CHARS`] characters, with no NUL.
        message: String,
    },
    /// Create a local branch.
    BranchCreate {
        /// The branch name, without `refs/heads/`.
        branch: String,
        /// The commit to start from; `HEAD` when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
    /// Delete a local branch that is merged into `HEAD`.
    BranchDelete {
        /// The branch name, without `refs/heads/`.
        branch: String,
    },
}

/// Why a write produced nothing. Every message is fixed.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Error, PartialEq, Serialize)]
pub enum GitWriteError {
    /// The folder is not a Git repository.
    #[error("the folder is not a Git repository")]
    #[serde(rename = "git_not_repository")]
    NotRepository,
    /// The repository layout or a link could reach outside the workspace.
    #[error("the repository layout is refused")]
    #[serde(rename = "git_refused")]
    Refused,
    /// The request is not valid.
    #[error("the request is not valid")]
    #[serde(rename = "git_invalid_argument")]
    InvalidArgument,
    /// The revision names no commit.
    #[error("the revision names no commit")]
    #[serde(rename = "git_unknown_revision")]
    UnknownRevision,
    /// The repository could not be read or written.
    #[error("the repository cannot be read or written")]
    #[serde(rename = "git_unreadable")]
    Unreadable,
    /// What the approval covered changed.
    #[error("the repository changed since the request was reviewed")]
    #[serde(rename = "git_changed")]
    Changed,
    /// A lock file is present; nothing waits. Another Git process holds it,
    /// or a write stopped while holding it left it behind: a stop that kills
    /// the worker skips the code that removes it.
    #[error("a Git lock file is present")]
    #[serde(rename = "git_locked")]
    Locked,
    /// A path names a filter driver or a working-tree encoding.
    #[error("a path uses a Git filter or working-tree encoding that is not supported")]
    #[serde(rename = "git_filter_unsupported")]
    FilterUnsupported,
    /// A path is not one that can be staged or unstaged.
    #[error("a path cannot be staged or unstaged")]
    #[serde(rename = "git_path_refused")]
    PathRefused,
    /// `HEAD` is detached.
    #[error("HEAD is detached")]
    #[serde(rename = "git_detached_head")]
    DetachedHead,
    /// `HEAD` has no commit.
    #[error("HEAD has no commit")]
    #[serde(rename = "git_unborn_head")]
    UnbornHead,
    /// The branch exists.
    #[error("the branch already exists")]
    #[serde(rename = "git_branch_exists")]
    BranchExists,
    /// The branch does not exist.
    #[error("the branch does not exist")]
    #[serde(rename = "git_branch_missing")]
    BranchMissing,
    /// The branch tip is not reachable from `HEAD`.
    #[error("the branch is not merged into HEAD")]
    #[serde(rename = "git_branch_not_merged")]
    BranchNotMerged,
    /// The branch is checked out.
    #[error("the branch is checked out")]
    #[serde(rename = "git_branch_checked_out")]
    BranchCheckedOut,
    /// The index has an unmerged path, or a merge is in progress.
    #[error("the index has an unmerged path or a merge is in progress")]
    #[serde(rename = "git_conflicted_index")]
    ConflictedIndex,
    /// The index holds nothing to commit.
    #[error("there is nothing to commit")]
    #[serde(rename = "git_nothing_to_commit")]
    NothingToCommit,
    /// A file or the whole call is over the size limit.
    #[error("a file or the call is too large")]
    #[serde(rename = "git_too_large")]
    TooLarge,
    /// A commit or branch change needs the application commit identity, and
    /// none is recorded.
    #[error("no commit identity is recorded")]
    #[serde(rename = "git_identity_missing")]
    IdentityMissing,
    /// No main branch was found to start a worktree from (ADR-0164).
    #[error("no main branch was found to start the worktree from")]
    #[serde(rename = "git_worktree_base_missing")]
    WorktreeBaseMissing,
    /// The worktree folder is not an empty folder.
    #[error("the worktree folder is not an empty folder")]
    #[serde(rename = "git_worktree_destination")]
    WorktreeDestination,
    /// The folder is not a linked worktree of the repository.
    #[error("the folder is not a linked worktree of the repository")]
    #[serde(rename = "git_worktree_missing")]
    WorktreeMissing,
    /// The worktree has modified or untracked files or a submodule.
    #[error("the worktree has modified or untracked files")]
    #[serde(rename = "git_worktree_dirty")]
    WorktreeDirty,
    /// The worktree is locked.
    #[error("the worktree is locked")]
    #[serde(rename = "git_worktree_locked")]
    WorktreeLocked,
    /// Checking out the new worktree left files out, such as two names that
    /// differ only by case on a case-insensitive volume. The worktree and its
    /// branch were taken back.
    #[error("the worktree could not check out every file")]
    #[serde(rename = "git_worktree_checkout_incomplete")]
    WorktreeCheckoutIncomplete,
}

impl GitWriteError {
    /// The stable code the model and the journal see.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::NotRepository => "git_not_repository",
            Self::Refused => "git_refused",
            Self::InvalidArgument => "git_invalid_argument",
            Self::UnknownRevision => "git_unknown_revision",
            Self::Unreadable => "git_unreadable",
            Self::Changed => "git_changed",
            Self::Locked => "git_locked",
            Self::FilterUnsupported => "git_filter_unsupported",
            Self::PathRefused => "git_path_refused",
            Self::DetachedHead => "git_detached_head",
            Self::UnbornHead => "git_unborn_head",
            Self::BranchExists => "git_branch_exists",
            Self::BranchMissing => "git_branch_missing",
            Self::BranchNotMerged => "git_branch_not_merged",
            Self::BranchCheckedOut => "git_branch_checked_out",
            Self::ConflictedIndex => "git_conflicted_index",
            Self::NothingToCommit => "git_nothing_to_commit",
            Self::TooLarge => "git_too_large",
            Self::IdentityMissing => "git_identity_missing",
            Self::WorktreeBaseMissing => "git_worktree_base_missing",
            Self::WorktreeDestination => "git_worktree_destination",
            Self::WorktreeMissing => "git_worktree_missing",
            Self::WorktreeDirty => "git_worktree_dirty",
            Self::WorktreeLocked => "git_worktree_locked",
            Self::WorktreeCheckoutIncomplete => "git_worktree_checkout_incomplete",
        }
    }
}

impl From<GitReadError> for GitWriteError {
    fn from(error: GitReadError) -> Self {
        match error {
            GitReadError::NotRepository => Self::NotRepository,
            GitReadError::Refused(_) => Self::Refused,
            GitReadError::InvalidArgument(_) => Self::InvalidArgument,
            GitReadError::UnknownRevision => Self::UnknownRevision,
            GitReadError::Interrupted | GitReadError::Unreadable(_) => Self::Unreadable,
        }
    }
}

/// An index entry as an expectation: the blob or commit id in hex and the
/// raw mode.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EntryState {
    /// The object id, as lowercase hex.
    pub id: String,
    /// The index mode, for example `0o100644` as a number.
    pub mode: u32,
}

/// What stage expects of one path.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StageExpectation {
    /// The path.
    pub path: String,
    /// The entry the path will have; `None` stages its removal.
    pub new: Option<EntryState>,
    /// The stage-0 index entry now; `None` when the index has none.
    pub index: Option<EntryState>,
}

/// What unstage expects of one path.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UnstageExpectation {
    /// The path.
    pub path: String,
    /// The stage-0 index entry now; `None` when the index has none.
    pub index: Option<EntryState>,
    /// The entry in `HEAD`'s tree; `None` when `HEAD` has none.
    pub head: Option<EntryState>,
}

/// The state an operation depends on, taken by [`prepare`] and checked by
/// [`apply`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Expectations {
    /// For stage, one item per requested path, in order.
    Stage {
        /// The items.
        paths: Vec<StageExpectation>,
    },
    /// For unstage, one item per requested path, in order.
    Unstage {
        /// The items.
        paths: Vec<UnstageExpectation>,
    },
    /// For commit.
    Commit {
        /// The commit `HEAD` names, as hex; `None` for an unborn branch.
        head: Option<String>,
        /// The full name of the branch `HEAD` names.
        branch: String,
        /// The id of the tree the index makes, as hex.
        index_tree: String,
    },
    /// For branch creation.
    BranchCreate {
        /// The commit the branch will point to, as hex.
        target: String,
    },
    /// For branch deletion.
    BranchDelete {
        /// The commit the branch points to now, as hex.
        tip: String,
    },
}

/// How one staged path differs from the index.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StageChange {
    /// The index has no entry for it.
    Added,
    /// The entry's content or mode changes.
    Modified,
    /// The entry is removed.
    Removed,
    /// The entry already has this content and mode.
    Unchanged,
}

/// One path of a stage review.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StageReview {
    /// The path.
    pub path: String,
    /// What staging does to it.
    pub change: StageChange,
    /// The stored size in bytes; `None` for a removal.
    pub size: Option<u64>,
}

/// What an approver is shown about a prepared write.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Review {
    /// The paths a stage touches.
    Stage {
        /// One item per path, in order.
        paths: Vec<StageReview>,
    },
    /// The paths an unstage resets.
    Unstage {
        /// The paths, in order.
        paths: Vec<String>,
    },
    /// A commit.
    Commit {
        /// The parent commit as hex; `None` for the first commit.
        parent: Option<String>,
        /// The full name of the branch that moves.
        branch: String,
        /// Up to [`MAX_REVIEW_PATHS`] paths that differ from the parent.
        staged: Vec<String>,
        /// How many paths differ from the parent in all.
        staged_count: usize,
        /// The message that will be recorded.
        message: String,
    },
    /// A branch creation.
    BranchCreate {
        /// The full name of the new branch.
        branch: String,
        /// The commit it will point to, as hex.
        target: String,
    },
    /// A branch deletion.
    BranchDelete {
        /// The full name of the branch.
        branch: String,
        /// The commit it points to, as hex.
        tip: String,
    },
}

/// A prepared write: what [`apply`] must find, and what to show.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Prepared {
    /// The state the write depends on.
    pub expectations: Expectations,
    /// What an approver sees.
    pub review: Review,
}

/// What an applied write changed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Applied {
    /// An index write.
    Index {
        /// The tree the new index makes, as hex; `None` while the index has
        /// an unmerged path.
        index_tree: Option<String>,
    },
    /// A commit.
    Commit {
        /// The new commit, as hex.
        commit: String,
    },
    /// A branch created or deleted.
    Branch {
        /// The full reference name.
        reference: String,
        /// The commit it was created at, or pointed to when deleted, as hex.
        id: String,
    },
}

impl GitWriteRequest {
    /// Whether the apply writes a commit or a reflog entry and so needs the
    /// application commit identity: a commit and both branch changes.
    #[must_use]
    pub const fn needs_identity(&self) -> bool {
        matches!(
            self,
            Self::Commit { .. } | Self::BranchCreate { .. } | Self::BranchDelete { .. }
        )
    }

    /// Check the request without any I/O.
    ///
    /// # Errors
    ///
    /// [`GitWriteError::InvalidArgument`] for a count, length, or character
    /// that is out of bounds, and [`GitWriteError::PathRefused`] for a path
    /// that can never be staged.
    pub fn validate(&self) -> Result<(), GitWriteError> {
        match self {
            Self::Stage { paths } | Self::Unstage { paths } => paths::validate_all(paths),
            Self::Commit { message } => commit::validate_message(message),
            Self::BranchCreate { branch, revision } => {
                branch::validate_name(branch)?;
                if let Some(revision) = revision {
                    crate::git_read::validate_revision(revision)?;
                }
                Ok(())
            }
            Self::BranchDelete { branch } => branch::validate_name(branch),
        }
    }
}

/// Read what `request` depends on and return it with a review. Nothing is
/// written: no object, index, or reference.
///
/// `worktree` is opened exactly, and every file the call touches must lie in
/// `boundary` (see [`crate::git_read`]).
///
/// # Errors
///
/// A [`GitWriteError`]; nothing is partly returned.
pub fn prepare(
    worktree: &Path,
    boundary: &Path,
    request: &GitWriteRequest,
) -> Result<Prepared, GitWriteError> {
    prepare_in(worktree, boundary, None, request)
}

/// [`prepare`] for a worktree workspace, whose Git common folder is
/// `common`, the parent repository's `.git` outside `boundary` (ADR-0164).
///
/// # Errors
///
/// A [`GitWriteError`]; nothing is partly returned.
pub fn prepare_in(
    worktree: &Path,
    boundary: &Path,
    common: Option<&Path>,
    request: &GitWriteRequest,
) -> Result<Prepared, GitWriteError> {
    request.validate()?;
    let opened = open::open(
        worktree,
        Bounds {
            folder: boundary,
            common,
        },
    )?;
    match request {
        GitWriteRequest::Stage { paths } => stage::prepare_stage(&opened, paths),
        GitWriteRequest::Unstage { paths } => stage::prepare_unstage(&opened, paths),
        GitWriteRequest::Commit { message } => commit::prepare(&opened, message),
        GitWriteRequest::BranchCreate { branch, revision } => {
            branch::prepare_create(&opened, branch, revision.as_deref())
        }
        GitWriteRequest::BranchDelete { branch } => branch::prepare_delete(&opened, branch),
    }
}

/// Recompute the state `expectations` describes, and write the change when it
/// is the same.
///
/// `identity` signs a commit and the reference log of a commit or a branch
/// change, and is required for those.
///
/// # Errors
///
/// [`GitWriteError::Changed`] when the recomputed state differs from
/// `expectations` or `expectations` do not belong to `request`, and any other
/// [`GitWriteError`]. On an error nothing the call wrote is referenced, except
/// that a write that failed part way through its own lock-and-rename
/// discipline leaves either the old file or the new one.
pub fn apply(
    worktree: &Path,
    boundary: &Path,
    request: &GitWriteRequest,
    expectations: &Expectations,
    identity: Option<&GitIdentity>,
) -> Result<Applied, GitWriteError> {
    apply_in(worktree, boundary, None, request, expectations, identity)
}

/// [`apply`] for a worktree workspace, whose Git common folder is `common`,
/// the parent repository's `.git` outside `boundary` (ADR-0164).
///
/// # Errors
///
/// As [`apply`].
pub fn apply_in(
    worktree: &Path,
    boundary: &Path,
    common: Option<&Path>,
    request: &GitWriteRequest,
    expectations: &Expectations,
    identity: Option<&GitIdentity>,
) -> Result<Applied, GitWriteError> {
    request.validate()?;
    let opened = open::open(
        worktree,
        Bounds {
            folder: boundary,
            common,
        },
    )?;
    match (request, expectations) {
        (GitWriteRequest::Stage { paths }, Expectations::Stage { paths: expected }) => {
            stage::apply_stage(&opened, paths, expected)
        }
        (GitWriteRequest::Unstage { paths }, Expectations::Unstage { paths: expected }) => {
            stage::apply_unstage(&opened, paths, expected)
        }
        (GitWriteRequest::Commit { message }, Expectations::Commit { .. }) => {
            let identity = identity.ok_or(GitWriteError::IdentityMissing)?;
            commit::apply(&opened, message, expectations, identity)
        }
        (
            GitWriteRequest::BranchCreate { branch, revision },
            Expectations::BranchCreate { target },
        ) => {
            let identity = identity.ok_or(GitWriteError::IdentityMissing)?;
            branch::apply_create(&opened, branch, revision.as_deref(), target, identity)
        }
        (GitWriteRequest::BranchDelete { branch }, Expectations::BranchDelete { tip }) => {
            let identity = identity.ok_or(GitWriteError::IdentityMissing)?;
            branch::apply_delete(&opened, branch, tip, identity)
        }
        _ => Err(GitWriteError::Changed),
    }
}

/// Whether a character must not appear in a path or a name that reaches a
/// reply or a review: a control character, or a bidirectional override or
/// isolate that can reorder displayed text.
pub(crate) fn is_display_unsafe(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// Map an error from `gix` that has no better class.
pub(crate) fn unreadable<E>(_error: E) -> GitWriteError {
    GitWriteError::Unreadable
}
