//! The one request and one reply a Git worker exchanges with its host
//! (ADR-0133, decision 4).
//!
//! Both are single JSON documents with `deny_unknown_fields` and a version.
//! The host trusts nothing in the reply: the worker reads untrusted
//! repository data and may have been compromised by it, so the host bounds
//! the reply, parses it strictly, and re-checks every text it passes on.

use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git_read::{GitReadError, GitReadOperation, GitReadOutput, GitReadRequest};
use crate::turn::MAX_READ_BYTES;

use super::GitWorkerError;

/// The protocol version both sides speak.
pub(super) const WIRE_VERSION: u32 = 1;
/// The largest request, in bytes.
pub const MAX_REQUEST_BYTES: usize = 8 * 1024;
/// Room in a reply for its field names, beyond the escaped text.
const REPLY_OVERHEAD_BYTES: usize = 1024;
/// The most bytes JSON escaping makes of one byte of text (`\u00XX`).
const ESCAPE_FACTOR: usize = 6;
/// The longest error message the host keeps, in bytes.
const MAX_MESSAGE_BYTES: usize = 256;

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

/// What the host asks the worker to read.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireRequest {
    pub(super) version: u32,
    /// The absolute worktree folder, as UTF-8.
    pub(super) worktree: String,
    /// The absolute folder that every file the read touches must lie in.
    pub(super) boundary: String,
    pub(super) operation: WireOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) path: Option<String>,
    #[serde(default)]
    pub(super) staged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) limit: Option<u32>,
    pub(super) max_bytes: usize,
}

impl WireRequest {
    /// Build a request. The folders must be valid UTF-8.
    pub(super) fn new(
        worktree: &Path,
        boundary: &Path,
        request: &GitReadRequest,
        max_bytes: usize,
    ) -> Result<Self, GitWorkerError> {
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or(GitWorkerError::Failed("a folder name is not valid UTF-8"))
        };
        Ok(Self {
            version: WIRE_VERSION,
            worktree: text(worktree)?,
            boundary: text(boundary)?,
            operation: request.operation.into(),
            revision: request.revision.clone(),
            path: request.path.clone(),
            staged: request.staged,
            limit: request.limit,
            max_bytes,
        })
    }

    /// The read this request asks for.
    pub(super) fn read_request(&self) -> GitReadRequest {
        GitReadRequest {
            operation: self.operation.into(),
            revision: self.revision.clone(),
            path: self.path.clone(),
            staged: self.staged,
            limit: self.limit,
        }
    }

    /// Check what the reader does not: the version, the byte limit, and that
    /// both folders are absolute.
    pub(super) fn check(&self) -> Result<(), &'static str> {
        if self.version != WIRE_VERSION {
            return Err("unsupported protocol version");
        }
        if !(1..=MAX_READ_BYTES).contains(&self.max_bytes) {
            return Err("the byte limit is out of range");
        }
        if !Path::new(&self.worktree).is_absolute() || !Path::new(&self.boundary).is_absolute() {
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

/// The worker's answer: `{"ok":{..}}` or `{"error":{..}}`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireReply {
    Ok(WireOk),
    Error(WireError),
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
    /// and an error message is cleaned and then cut to a short bound.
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
        })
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
/// `\t` when `keep_layout` is set.
fn clean(text: &str, keep_layout: bool) -> String {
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
