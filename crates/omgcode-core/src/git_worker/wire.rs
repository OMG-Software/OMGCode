//! The one request and one reply a Git worker exchanges with its host
//! (ADR-0133, decision 4; ADR-0134, decision 5).
//!
//! Both are single JSON documents with `deny_unknown_fields` and a version.
//! The host trusts nothing in the reply: the worker reads untrusted
//! repository data and may have been compromised by it, so the host bounds
//! the reply, parses it strictly, and re-checks every text it passes on.
//!
//! Version 2 adds the write requests. A request carries one action: a read,
//! the preparation of a write, or the application of a prepared write with
//! its expectations and, for an operation that signs, the commit identity.
//!
//! Version 3 adds the recorded common folder of a linked worktree, which a
//! worktree workspace's repository layout may name outside its folder, and
//! the adding and removal of a session's worktree (ADR-0164).

use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git_read::{GitReadError, GitReadOperation, GitReadOutput, GitReadRequest};
use crate::git_write::{
    Applied, Expectations, GitIdentity, GitWriteError, GitWriteRequest, MAX_BRANCH_BYTES,
    MAX_PATHS, MAX_REVIEW_NAME_BYTES, MAX_REVIEW_PATHS, Prepared, Review, WorktreeAdded,
    WorktreeRemoved,
};
use crate::turn::MAX_READ_BYTES;

use super::GitWorkerError;

/// The protocol version both sides speak.
pub(super) const WIRE_VERSION: u32 = 3;
/// The largest request, in bytes.
///
/// A read request is a few hundred bytes. The limit is for a write: an apply
/// of 64 paths of 1,024 bytes carries each path twice, once in the request
/// and once in its expectations, and a quote in a path doubles its encoding,
/// so about 290 KiB at worst, plus a message of at most 4,000 characters.
pub const MAX_REQUEST_BYTES: usize = 512 * 1024;
/// The reply text limit a write request names. The reply's own cap follows
/// from it ([`reply_cap`]).
pub(super) const WRITE_REPLY_BYTES: usize = 64 * 1024;
/// Room in a reply for its field names, beyond the escaped text.
const REPLY_OVERHEAD_BYTES: usize = 1024;
/// The most bytes JSON escaping makes of one byte of text (`\u00XX`).
const ESCAPE_FACTOR: usize = 6;
/// The longest error message the host keeps, in bytes.
const MAX_MESSAGE_BYTES: usize = 256;
/// The longest reference name a write reply may carry, in bytes.
const MAX_REFERENCE_BYTES: usize = MAX_BRANCH_BYTES + "refs/heads/".len();
/// The longest path a write reply may carry, in bytes.
const MAX_REPLY_PATH_BYTES: usize = 1024;
/// The length of a SHA-1 object id in hexadecimal.
const ID_HEX_BYTES: usize = 40;

/// The operation, spelled as the tool spells it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireOperation {
    Status,
    Diff,
    Log,
    Show,
    Branches,
}

impl From<GitReadOperation> for WireOperation {
    fn from(operation: GitReadOperation) -> Self {
        match operation {
            GitReadOperation::Status => Self::Status,
            GitReadOperation::Diff => Self::Diff,
            GitReadOperation::Log => Self::Log,
            GitReadOperation::Show => Self::Show,
            GitReadOperation::Branches => Self::Branches,
        }
    }
}

impl From<WireOperation> for GitReadOperation {
    fn from(operation: WireOperation) -> Self {
        match operation {
            WireOperation::Status => Self::Status,
            WireOperation::Diff => Self::Diff,
            WireOperation::Log => Self::Log,
            WireOperation::Show => Self::Show,
            WireOperation::Branches => Self::Branches,
        }
    }
}

/// A read, spelled as the tool spells it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireRead {
    pub(super) operation: WireOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) path: Option<String>,
    #[serde(default)]
    pub(super) staged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) limit: Option<u32>,
}

/// A prepared write to apply.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireApply {
    pub(super) request: GitWriteRequest,
    pub(super) expectations: Expectations,
    /// The identity that signs a commit, a branch creation, or a branch
    /// deletion; unset for stage and unstage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) identity: Option<GitIdentity>,
}

/// A session worktree to add from the repository the request names.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireWorktreeAdd {
    /// The new branch, without `refs/heads/`.
    pub(super) branch: String,
    /// The empty folder core created, absolute, as UTF-8.
    pub(super) destination: String,
    /// The identity that signs the new branch's log entry, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) identity: Option<GitIdentity>,
}

/// A session worktree of the repository the request names, to remove.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireWorktreeRemove {
    /// The worktree folder, absolute, as UTF-8.
    pub(super) worktree: String,
    /// The branch to delete when it is merged, without `refs/heads/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) delete_branch: Option<String>,
    /// The identity that signs a branch deletion, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) identity: Option<GitIdentity>,
}

/// What the host asks the worker to do.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireAction {
    /// Read the repository.
    Read(WireRead),
    /// Read what a write depends on; nothing is written.
    Prepare(GitWriteRequest),
    /// Check the expectations again, then write.
    Apply(WireApply),
    /// Add a session worktree (ADR-0164).
    WorktreeAdd(WireWorktreeAdd),
    /// Remove a session worktree (ADR-0164).
    WorktreeRemove(WireWorktreeRemove),
}

/// What the host asks the worker to do, and where.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireRequest {
    pub(super) version: u32,
    /// The absolute worktree folder, as UTF-8.
    pub(super) worktree: String,
    /// The absolute folder that every file the call touches must lie in.
    pub(super) boundary: String,
    /// The recorded common folder of a linked worktree, absolute, as UTF-8:
    /// the one folder outside `boundary` its layout may name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) common: Option<String>,
    pub(super) action: WireAction,
    /// The text limit of a read, or [`WRITE_REPLY_BYTES`] for a write.
    pub(super) max_bytes: usize,
}

fn folder_text(path: &Path) -> Result<String, GitWorkerError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(GitWorkerError::Failed("a folder name is not valid UTF-8"))
}

impl WireRequest {
    fn with(
        worktree: &Path,
        boundary: &Path,
        action: WireAction,
        max_bytes: usize,
    ) -> Result<Self, GitWorkerError> {
        Ok(Self {
            version: WIRE_VERSION,
            worktree: folder_text(worktree)?,
            boundary: folder_text(boundary)?,
            common: None,
            action,
            max_bytes,
        })
    }

    /// Build a read request. The folders must be valid UTF-8.
    pub(super) fn new(
        worktree: &Path,
        boundary: &Path,
        request: &GitReadRequest,
        max_bytes: usize,
    ) -> Result<Self, GitWorkerError> {
        Self::with(
            worktree,
            boundary,
            WireAction::Read(WireRead {
                operation: request.operation.into(),
                revision: request.revision.clone(),
                path: request.path.clone(),
                staged: request.staged,
                limit: request.limit,
            }),
            max_bytes,
        )
    }

    /// Build the request that prepares a write.
    pub(super) fn prepare(
        worktree: &Path,
        boundary: &Path,
        request: &GitWriteRequest,
    ) -> Result<Self, GitWorkerError> {
        Self::with(
            worktree,
            boundary,
            WireAction::Prepare(request.clone()),
            WRITE_REPLY_BYTES,
        )
    }

    /// Build the request that applies a prepared write.
    pub(super) fn apply(
        worktree: &Path,
        boundary: &Path,
        request: &GitWriteRequest,
        expectations: &Expectations,
        identity: Option<&GitIdentity>,
    ) -> Result<Self, GitWorkerError> {
        Self::with(
            worktree,
            boundary,
            WireAction::Apply(WireApply {
                request: request.clone(),
                expectations: expectations.clone(),
                identity: identity.cloned(),
            }),
            WRITE_REPLY_BYTES,
        )
    }

    /// The same request with the recorded common folder of a linked
    /// worktree.
    pub(super) fn with_common(mut self, common: Option<&Path>) -> Result<Self, GitWorkerError> {
        self.common = common.map(folder_text).transpose()?;
        Ok(self)
    }

    /// Build the request that adds a session worktree from the repository at
    /// `repository`.
    pub(super) fn worktree_add(
        repository: &Path,
        branch: &str,
        destination: &Path,
        identity: Option<&GitIdentity>,
    ) -> Result<Self, GitWorkerError> {
        Self::with(
            repository,
            repository,
            WireAction::WorktreeAdd(WireWorktreeAdd {
                branch: branch.to_owned(),
                destination: folder_text(destination)?,
                identity: identity.cloned(),
            }),
            WRITE_REPLY_BYTES,
        )
    }

    /// Build the request that removes a session worktree of the repository
    /// at `repository`.
    pub(super) fn worktree_remove(
        repository: &Path,
        worktree: &Path,
        delete_branch: Option<&str>,
        identity: Option<&GitIdentity>,
    ) -> Result<Self, GitWorkerError> {
        Self::with(
            repository,
            repository,
            WireAction::WorktreeRemove(WireWorktreeRemove {
                worktree: folder_text(worktree)?,
                delete_branch: delete_branch.map(str::to_owned),
                identity: identity.cloned(),
            }),
            WRITE_REPLY_BYTES,
        )
    }

    /// The read this request asks for; `None` for a write.
    pub(super) fn read_request(&self) -> Option<GitReadRequest> {
        match &self.action {
            WireAction::Read(read) => Some(GitReadRequest {
                operation: read.operation.into(),
                revision: read.revision.clone(),
                path: read.path.clone(),
                staged: read.staged,
                limit: read.limit,
            }),
            WireAction::Prepare(_)
            | WireAction::Apply(_)
            | WireAction::WorktreeAdd(_)
            | WireAction::WorktreeRemove(_) => None,
        }
    }

    /// Check what the readers and the engine do not: the version, the byte
    /// limit, and that every folder is absolute. A worktree action names no
    /// common folder: it runs on the parent repository.
    pub(super) fn check(&self) -> Result<(), &'static str> {
        if self.version != WIRE_VERSION {
            return Err("unsupported protocol version");
        }
        let limit_ok = match self.action {
            WireAction::Read(_) => (1..=MAX_READ_BYTES).contains(&self.max_bytes),
            WireAction::Prepare(_)
            | WireAction::Apply(_)
            | WireAction::WorktreeAdd(_)
            | WireAction::WorktreeRemove(_) => self.max_bytes == WRITE_REPLY_BYTES,
        };
        if !limit_ok {
            return Err("the byte limit is out of range");
        }
        if !Path::new(&self.worktree).is_absolute() || !Path::new(&self.boundary).is_absolute() {
            return Err("the folders must be absolute");
        }
        let named = match &self.action {
            WireAction::WorktreeAdd(add) => Some(add.destination.as_str()),
            WireAction::WorktreeRemove(remove) => Some(remove.worktree.as_str()),
            WireAction::Read(_) | WireAction::Prepare(_) | WireAction::Apply(_) => None,
        };
        if named.is_some() && self.common.is_some() {
            return Err("a worktree action names no common folder");
        }
        if named
            .into_iter()
            .chain(self.common.as_deref())
            .any(|folder| !Path::new(folder).is_absolute())
        {
            return Err("the folders must be absolute");
        }
        Ok(())
    }

    /// The JSON bytes, at most [`MAX_REQUEST_BYTES`].
    pub(super) fn encode(&self) -> Result<Vec<u8>, GitWorkerError> {
        let bytes = serde_json::to_vec(self)
            .map_err(|_| GitWorkerError::Failed("the request cannot be encoded"))?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(GitWorkerError::Failed("the request is too large"));
        }
        Ok(bytes)
    }

    /// Read one request from `input`, at most [`MAX_REQUEST_BYTES`].
    pub(super) fn read(input: impl Read) -> Result<Self, &'static str> {
        let limit = u64::try_from(MAX_REQUEST_BYTES)
            .ok()
            .and_then(|limit| limit.checked_add(1))
            .ok_or("the request limit is invalid")?;
        let mut bytes = Vec::new();
        input
            .take(limit)
            .read_to_end(&mut bytes)
            .map_err(|_| "the request cannot be read")?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err("the request is too large");
        }
        serde_json::from_slice(&bytes).map_err(|_| "the request is malformed")
    }
}

/// Why a read failed, mirroring [`GitReadError`].
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitWorkerErrorKind {
    /// The folder is not a Git repository.
    NotRepository,
    /// The layout or a link could read outside the boundary.
    Refused,
    /// The request is not valid.
    InvalidArgument,
    /// The revision names no commit.
    UnknownRevision,
    /// The read was interrupted.
    Interrupted,
    /// The repository could not be read.
    Unreadable,
}

impl GitWorkerErrorKind {
    /// The kind and fixed message of a reader error.
    pub(super) fn of(error: GitReadError) -> (Self, String) {
        match error {
            GitReadError::NotRepository => (Self::NotRepository, error.to_string()),
            GitReadError::Refused(reason) => (Self::Refused, reason.to_owned()),
            GitReadError::InvalidArgument(reason) => (Self::InvalidArgument, reason.to_owned()),
            GitReadError::UnknownRevision => (Self::UnknownRevision, error.to_string()),
            GitReadError::Interrupted => (Self::Interrupted, error.to_string()),
            GitReadError::Unreadable(reason) => (Self::Unreadable, reason.to_owned()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireOk {
    pub(super) text: String,
    pub(super) truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireError {
    pub(super) kind: GitWorkerErrorKind,
    pub(super) message: String,
}

/// The worker's answer: `{"ok":{..}}` or `{"error":{..}}` for a read or a
/// request it could not use, and `prepared`, `applied`, or `write_error` for
/// a write. A write error is a code only; the host supplies the message.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireReply {
    Ok(WireOk),
    Error(WireError),
    Prepared(Prepared),
    Applied(Applied),
    WorktreeAdded(WorktreeAdded),
    WorktreeRemoved(WorktreeRemoved),
    WriteError(GitWriteError),
}

/// The most bytes a reply for `max_bytes` of text may have.
pub(super) fn reply_cap(max_bytes: usize) -> Option<usize> {
    max_bytes
        .checked_mul(ESCAPE_FACTOR)?
        .checked_add(REPLY_OVERHEAD_BYTES)
}

impl WireReply {
    /// The reply for a finished read.
    pub(super) fn of(result: Result<GitReadOutput, GitReadError>) -> Self {
        match result {
            Ok(output) => Self::Ok(WireOk {
                text: output.text,
                truncated: output.truncated,
            }),
            Err(error) => {
                let (kind, message) = GitWorkerErrorKind::of(error);
                Self::Error(WireError { kind, message })
            }
        }
    }

    /// The reply for a prepared write.
    pub(super) fn of_prepare(result: Result<Prepared, GitWriteError>) -> Self {
        match result {
            Ok(prepared) => Self::Prepared(prepared),
            Err(error) => Self::WriteError(error),
        }
    }

    /// The reply for an applied write.
    pub(super) fn of_apply(result: Result<Applied, GitWriteError>) -> Self {
        match result {
            Ok(applied) => Self::Applied(applied),
            Err(error) => Self::WriteError(error),
        }
    }

    /// The reply for an added worktree.
    pub(super) fn of_worktree_add(result: Result<WorktreeAdded, GitWriteError>) -> Self {
        result.map_or_else(Self::WriteError, Self::WorktreeAdded)
    }

    /// The reply for a removed worktree.
    pub(super) fn of_worktree_remove(result: Result<WorktreeRemoved, GitWriteError>) -> Self {
        result.map_or_else(Self::WriteError, Self::WorktreeRemoved)
    }

    /// An error reply for a request the worker could not use.
    pub(super) fn refused(message: &str) -> Self {
        Self::Error(WireError {
            kind: GitWorkerErrorKind::InvalidArgument,
            message: message.to_owned(),
        })
    }

    /// The JSON bytes, at most the cap for `max_bytes`.
    pub(super) fn encode(&self, max_bytes: usize) -> Result<Vec<u8>, GitWorkerError> {
        let bytes = serde_json::to_vec(self)
            .map_err(|_| GitWorkerError::Failed("the reply cannot be encoded"))?;
        match reply_cap(max_bytes) {
            Some(cap) if bytes.len() <= cap => Ok(bytes),
            _ => Err(GitWorkerError::Failed("the reply is too large")),
        }
    }

    /// Parse the host's copy of a reply and bound what it carries.
    ///
    /// Control and bidirectional characters other than newline and tab are
    /// replaced, so a worker that misbehaves cannot hand the model a terminal
    /// escape. Each replacement can grow the text, so the bounds apply to the
    /// cleaned strings: text longer than `max_bytes` once cleaned is refused,
    /// and an error message is cleaned and then cut to a short bound. A
    /// prepared or applied write must have the shape the engine produces:
    /// object ids of 40 hexadecimal digits, bounded lists and names.
    pub(super) fn decode(bytes: &[u8], max_bytes: usize) -> Result<Self, GitWorkerError> {
        if reply_cap(max_bytes).is_none_or(|cap| bytes.len() > cap) {
            return Err(GitWorkerError::Failed("the worker's reply is too large"));
        }
        let reply: Self = serde_json::from_slice(bytes)
            .map_err(|_| GitWorkerError::Failed("the worker's reply is malformed"))?;
        Ok(match reply {
            Self::Ok(mut ok) => {
                if ok.text.len() > max_bytes {
                    return Err(GitWorkerError::Failed("the worker's reply is too long"));
                }
                ok.text = clean(&ok.text, true);
                if ok.text.len() > max_bytes {
                    return Err(GitWorkerError::Failed("the worker's reply is too long"));
                }
                Self::Ok(ok)
            }
            Self::Error(mut error) => {
                // Cut before cleaning to bound the work, and after it, since a
                // replacement is three bytes where a control character is one.
                let cleaned = clean(&cut(&error.message, MAX_MESSAGE_BYTES), false);
                error.message = cut(&cleaned, MAX_MESSAGE_BYTES);
                Self::Error(error)
            }
            Self::Prepared(mut prepared) => {
                if !tidy_prepared(&mut prepared) {
                    return Err(GitWorkerError::Failed("the worker's reply is malformed"));
                }
                Self::Prepared(prepared)
            }
            Self::Applied(applied) => {
                if !valid_applied(&applied) {
                    return Err(GitWorkerError::Failed("the worker's reply is malformed"));
                }
                Self::Applied(applied)
            }
            Self::WorktreeAdded(added) => {
                // The base is any reference the parent names, such as the
                // target of `origin/HEAD`, so it has its own bound.
                if !(valid_reference(&added.branch)
                    && added.base.len() <= crate::git_write::MAX_BASE_BYTES
                    && added.base.starts_with("refs/")
                    && !added.base.chars().any(char::is_control)
                    && valid_id(&added.commit))
                {
                    return Err(GitWorkerError::Failed("the worker's reply is malformed"));
                }
                Self::WorktreeAdded(added)
            }
            Self::WorktreeRemoved(removed) => Self::WorktreeRemoved(removed),
            Self::WriteError(error) => Self::WriteError(error),
        })
    }
}

/// Whether `text` is an object id as the engine writes one.
fn valid_id(text: &str) -> bool {
    text.len() == ID_HEX_BYTES
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_optional_id(text: Option<&String>) -> bool {
    text.is_none_or(|text| valid_id(text))
}

fn valid_entry(entry: &crate::git_write::EntryState) -> bool {
    valid_id(&entry.id)
}

/// Whether `name` has the shape of a reference name: not too long, and under
/// `refs/`. The text is not changed.
fn valid_reference(name: &str) -> bool {
    name.len() <= MAX_REFERENCE_BYTES && name.starts_with("refs/")
}

/// Clean a reference name in place, for display; `false` for one that is too
/// long or not under `refs/`.
fn tidy_reference(name: &mut String) -> bool {
    *name = clean(name, false);
    valid_reference(name)
}

/// Clean a path in place; `false` for one that is too long or empty.
fn tidy_path(path: &mut String) -> bool {
    *path = clean(path, false);
    !path.is_empty() && path.len() <= MAX_REPLY_PATH_BYTES
}

/// Bound and clean a prepared write; `false` for a shape the engine never
/// produces.
fn tidy_prepared(prepared: &mut Prepared) -> bool {
    let expectations = match &mut prepared.expectations {
        Expectations::Stage { paths } => {
            paths.len() <= MAX_PATHS
                && paths.iter_mut().all(|item| {
                    tidy_path(&mut item.path)
                        && item.new.as_ref().is_none_or(valid_entry)
                        && item.index.as_ref().is_none_or(valid_entry)
                })
        }
        Expectations::Unstage { paths } => {
            paths.len() <= MAX_PATHS
                && paths.iter_mut().all(|item| {
                    tidy_path(&mut item.path)
                        && item.index.as_ref().is_none_or(valid_entry)
                        && item.head.as_ref().is_none_or(valid_entry)
                })
        }
        Expectations::Commit {
            head,
            branch,
            index_tree,
        } => {
            // The branch is compared with what the engine finds on apply, so
            // it stays byte-exact; only the review's copy is cleaned.
            valid_optional_id(head.as_ref()) && valid_reference(branch) && valid_id(index_tree)
        }
        Expectations::BranchCreate { target } => valid_id(target),
        Expectations::BranchDelete { tip } => valid_id(tip),
    };
    let review = match &mut prepared.review {
        Review::Stage { paths } => {
            paths.len() <= MAX_PATHS && paths.iter_mut().all(|item| tidy_path(&mut item.path))
        }
        Review::Unstage { paths } => paths.len() <= MAX_PATHS && paths.iter_mut().all(tidy_path),
        Review::Commit {
            parent,
            branch,
            staged,
            staged_count,
            message,
        } => {
            *message = clean(message, true);
            valid_optional_id(parent.as_ref())
                && tidy_reference(branch)
                && staged.len() <= MAX_REVIEW_PATHS
                && *staged_count >= staged.len()
                && staged.iter_mut().all(|name| {
                    *name = clean(name, false);
                    name.len() <= MAX_REVIEW_NAME_BYTES
                })
                && message.len() <= crate::git_write::MAX_MESSAGE_CHARS * 4 + 1
        }
        Review::BranchCreate { branch, target } => tidy_reference(branch) && valid_id(target),
        Review::BranchDelete { branch, tip } => tidy_reference(branch) && valid_id(tip),
    };
    expectations && review
}

fn valid_applied(applied: &Applied) -> bool {
    match applied {
        Applied::Index { index_tree } => valid_optional_id(index_tree.as_ref()),
        Applied::Commit { commit } => valid_id(commit),
        Applied::Branch { reference, id } => {
            reference.starts_with("refs/")
                && reference.len() <= MAX_REFERENCE_BYTES
                && !reference.chars().any(char::is_control)
                && valid_id(id)
        }
    }
}

/// `text` cut to at most `limit` bytes on a character boundary.
fn cut(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while end > 0 && !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default().to_owned()
}

/// Replace control and bidirectional characters with U+FFFD; keep `\n` and
/// `\t` when `keep_layout` is set. The worker cleans review path names with
/// it before cutting them, so this check never grows an honest name past its
/// limit.
pub(crate) fn clean(text: &str, keep_layout: bool) -> String {
    text.chars()
        .map(|character| {
            let layout = keep_layout && (character == '\n' || character == '\t');
            let unsafe_character = character.is_control()
                || matches!(
                    character,
                    '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                );
            if unsafe_character && !layout {
                '\u{FFFD}'
            } else {
                character
            }
        })
        .collect()
}
