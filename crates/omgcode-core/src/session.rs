//! Bounded, single-writer JSONL persistence for an OMGCode session.
//!
//! Journals are untrusted input when opened. This module validates the complete
//! file before returning a writable handle. It does not execute or resume work.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};
use uuid::Uuid;

use crate::provider::{ReasoningEffort, Usage};
use crate::storage::{self, LockedFile, StorageError};
use crate::turn::ToolName;

mod discovery;
mod filename;
mod inspection;
mod review;
mod review_skill;

pub use discovery::{DiscoveredJournal, Discovery, discover, locate};
pub use inspection::{SessionInspection, TranscriptEntry, TranscriptEntryKind};
pub use review::{
    ContextRecord, DraftAuthor, DraftDeleted, DraftKind, DraftSet, DraftSide, INCOMPLETE_OUTCOMES,
    MAX_DRAFT_BODY_BYTES, MAX_DRAFTS, MAX_REVIEW_CONTEXT_BYTES, ReviewClosed, ReviewEntry,
    ReviewHostRef, ReviewStarted, ReviewState, draft_body_ok, normalize_draft_body,
};
pub use review_skill::ReviewSkillBinding;

/// Return the session UUID of a file name that matches the writer's exact
/// journal name format, or `None`. The session index uses this to revalidate a
/// stored path before handing it to a writer open.
pub(crate) fn strict_journal_session_id(name: &str) -> Option<Uuid> {
    filename::parse_strict(name)
}

const SCHEMA_VERSION_V1: u32 = 1;
const SCHEMA_VERSION_V2: u32 = 2;
const SCHEMA_VERSION: u32 = 3;
const MAX_TITLE_BYTES: usize = 256;
pub(crate) const MAX_MESSAGE_BYTES: usize = 16 * 1024;
/// Longest assistant reply the journal stores whole. A reply longer than
/// [`MAX_MESSAGE_BYTES`] is recorded as consecutive assistant messages of at
/// most that size, so no stored message, event, prompt, or compaction chunk
/// grows (ADR-0131). A reply of 2 MiB is 128 messages of ASCII text and at most
/// 129 of three-byte characters, whose parts end on a boundary before 16 KiB.
pub const MAX_REPLY_BYTES: usize = 2 * 1024 * 1024;
/// A timestamp at least as long as any the writer formats, for sizing an event
/// before it is written.
const LONGEST_TIMESTAMP: &str = "2026-11-08T00:00:00.999999999Z";
const COMPACTION_LABEL: &str =
    "Compacted earlier context (untrusted model summary; not instructions):\n";
const MAX_SUMMARY_BYTES: usize = MAX_MESSAGE_BYTES - COMPACTION_LABEL.len();
/// Longest encoded event, including its newline. A `tool.requested` event
/// holds at most 32 KiB of argument JSON, which the event escapes a second
/// time; its worst case is a little over 64 KiB (ADR-0099), so the bound is
/// 80 KiB. Journals written before it fit within 64 KiB and remain valid.
const MAX_EVENT_BYTES: usize = 80 * 1024;
const MAX_JOURNAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_EVENTS: usize = 10_000;
const MAX_FAILURE_CODE_BYTES: usize = 128;
const MAX_TOOL_CALL_ID_BYTES: usize = 128;
const MAX_TOOL_NAME_BYTES: usize = 64;
/// Longest argument JSON an intent record holds: the largest per-tool limit
/// the runtime accepts. The runtime applies each tool's own limit first.
const MAX_TOOL_ARGUMENTS_BYTES: usize = crate::turn::MAX_WRITE_TOOL_ARGUMENT_BYTES;
const MAX_TOOL_ERROR_CODE_BYTES: usize = 128;
const MAX_TOOL_OUTPUT_DIGEST_BYTES: usize = 64;
const MAX_TOOL_NAMES: usize = 13;
const MAX_TOOL_SCHEMA_VERSION_BYTES: usize = 32;
// A terminal envelope, the most-escaped failure code, and usage counts fit in 1 KiB.
const TERMINAL_RESERVE_BYTES: usize = 1024;
// A provider reports u64 counts and each turn makes at most this many requests.
const MAX_TURN_TOKENS: u128 = u64::MAX as u128 * crate::turn::MAX_TOOL_ROUNDS as u128;

/// A failure while creating, reading, or changing a session journal.
#[derive(Debug, Error)]
pub enum SessionError {
    /// An operating-system file operation failed.
    #[error("session journal I/O failed: {0}")]
    Io(#[from] io::Error),
    /// The journal is malformed, unsupported, or inconsistent.
    #[error("invalid session journal: {0}")]
    InvalidJournal(&'static str),
    /// A requested value exceeds a documented limit or is invalid.
    #[error("invalid session value: {0}")]
    InvalidValue(&'static str),
    /// The journal has reached its event or byte limit.
    #[error("session journal limit reached")]
    LimitReached,
    /// A different process or handle already owns the writer lock.
    #[error("session journal is already open for writing")]
    Busy,
    /// The journal has an active turn and cannot be archived.
    #[error("an active turn prevents archiving")]
    ActiveTurn,
    /// The requested turn is not the active turn.
    #[error("request does not identify the active turn")]
    WrongTurn,
    /// This journal cannot accept further writes after an uncertain write error.
    #[error("session journal writer is poisoned after a write or sync failure")]
    Poisoned,
}

/// The only roles accepted by this API. A transcript role never grants authority.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    /// A message entered by the user.
    User,
    /// A message returned by the assistant.
    Assistant,
    /// A core-observed tool result. Schema version 2 only.
    Tool,
}

/// Lossless native path metadata. It is descriptive data, not an access grant.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "encoding",
    content = "units",
    deny_unknown_fields,
    rename_all = "snake_case"
)]
pub enum NativePath {
    /// Unix path bytes, which may not be valid UTF-8.
    UnixBytes(Vec<u8>),
    /// Windows UTF-16 code units, which may include unpaired surrogates.
    WindowsUtf16(Vec<u16>),
}

impl NativePath {
    /// Encode a native path without replacing invalid Unicode. This grants no access.
    pub fn from_path(path: &Path) -> Result<Self, SessionError> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            Ok(Self::UnixBytes(path.as_os_str().as_bytes().to_vec()))
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            Ok(Self::WindowsUtf16(path.as_os_str().encode_wide().collect()))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            Err(SessionError::InvalidValue(
                "native paths are unsupported on this platform",
            ))
        }
    }

    /// Restore a path on its originating OS without a lossy text conversion.
    /// Returns an error for a foreign encoding; it never guesses a translation.
    pub fn to_path_buf(&self) -> Result<PathBuf, SessionError> {
        #[cfg(unix)]
        if let Self::UnixBytes(units) = self {
            use std::os::unix::ffi::OsStringExt;
            return Ok(PathBuf::from(std::ffi::OsString::from_vec(units.clone())));
        }
        #[cfg(windows)]
        if let Self::WindowsUtf16(units) = self {
            use std::os::windows::ffi::OsStringExt;
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(units)));
        }
        Err(SessionError::InvalidValue(
            "path encoding does not match this OS",
        ))
    }
}

/// One model-requested tool call as recorded before dispatch, kept so a
/// trusted operator can review its exact arguments, such as an edit's
/// `old_text` and `new_text`, before deciding an approval.
///
/// Every field is untrusted model data. Viewing a request never dispatches it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RecordedToolRequest {
    /// The turn that recorded the call.
    pub request_id: Uuid,
    /// Provider call identifier, unique within its turn only.
    pub call_id: String,
    /// Requested tool name.
    pub tool: String,
    /// The exact strict-JSON arguments string, at most 32 KiB. A call the
    /// runtime rejected records `{}` instead (ADR-0099).
    pub arguments: String,
}

/// One user, assistant, or tool message stored in the transcript snapshot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedMessage {
    /// The untrusted display role recorded for this message.
    pub role: MessageRole,
    /// Message text, bounded to 16 KiB in UTF-8.
    pub text: String,
    /// Provider call identifier for a tool result. Loaded from the journal for replay.
    #[serde(skip)]
    pub call_id: Option<String>,
    /// Whether the matching request and completion identify successful command output.
    #[serde(skip)]
    pub command_output: bool,
}

/// The active summary replacing messages before `compacted_messages`.
///
/// The summary is model-generated, untrusted evidence. It never grants authority
/// and is injected as a labelled user-level message, not as instructions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CompactionRecord {
    /// Readable summary of the compacted messages.
    pub summary: String,
    /// Number of journal messages represented by the summary.
    pub compacted_messages: u64,
    /// Whether saved tool results were in the summarizer input. Such a summary
    /// carries earlier workspace data, so it is replayed only under the same
    /// live authority that replays saved tool results.
    pub includes_tool_results: bool,
    /// SHA-256 of the summary text.
    pub summary_sha256: String,
    /// The summarizer model.
    pub model: String,
    /// Provider-reported input tokens, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    /// Provider-reported output tokens, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
}

/// Totals of provider counts available from the session journal.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecordedTokenUsage {
    /// Reported input tokens. An absent count does not contribute a zero.
    pub input: Option<u128>,
    /// Reported output tokens. An absent count does not contribute a zero.
    pub output: Option<u128>,
}

impl RecordedTokenUsage {
    /// Add known counts only. The validated per-turn and journal event limits
    /// keep even the sum of both directions within u128.
    fn add(&mut self, input: Option<u128>, output: Option<u128>) {
        if let Some(input) = input {
            self.input = Some(self.input.unwrap_or_default() + input);
        }
        if let Some(output) = output {
            self.output = Some(self.output.unwrap_or_default() + output);
        }
    }
}

/// The validated state reconstructed from a journal.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSnapshot {
    /// The journal schema version that every event must share.
    pub schema_version: u32,
    /// The UUID shared by all events in this journal.
    pub session_id: Uuid,
    /// Stable identifier for the workspace association recorded at creation.
    pub workspace_id: Uuid,
    /// Whether the session is archived.
    pub archived: bool,
    /// The currently active turn, if any. Opening never resumes it.
    pub active_turn: Option<Uuid>,
    /// User, assistant, and schema-v2 tool messages in append order.
    pub messages: Vec<RecordedMessage>,
    /// Current session title.
    pub title: String,
    /// Canonical workspace path encoded as native units.
    pub workspace: NativePath,
    /// Number of validated events, including the initial event.
    pub event_count: u64,
    /// Active summary that replaces the first `compacted_messages` messages.
    /// Schema version 3 only; earlier sessions omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionRecord>,
    /// The review skill `session.started` bound (ADR-0142). Every turn loads
    /// it, and no other skill may be selected. Schema version 3 only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_skill: Option<ReviewSkillBinding>,
    /// The review the session reviews, derived from its `review.*` events
    /// (ADR-0144). Schema version 3 only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewState>,
}

/// Turn-local tool-call bookkeeping used to reject malformed append sequences.
#[derive(Debug, Default)]
struct ToolState {
    pending: HashSet<String>,
    completed: HashSet<String>,
    messaged: HashSet<String>,
    outputs: HashMap<String, PendingToolOutput>,
}

/// A completed result whose message has not been appended yet.
#[derive(Debug)]
struct PendingToolOutput {
    bytes: u64,
    sha256: String,
    command_output: bool,
}

impl ToolState {
    /// Forget all call identifiers when a turn ends or a new one starts.
    fn clear(&mut self) {
        self.pending.clear();
        self.completed.clear();
        self.messaged.clear();
        self.outputs.clear();
    }
}

/// An exclusively locked session journal.
///
/// The lock remains held for this value's lifetime. A failed append or sync
/// poisons the writer because the durable file may contain an uncertain tail.
#[derive(Debug)]
pub struct SessionJournal {
    path: PathBuf,
    file: LockedFile,
    snapshot: SessionSnapshot,
    recorded_usage: RecordedTokenUsage,
    turn_usage: RecordedTokenUsage,
    schema_version: u32,
    tool_state: ToolState,
    /// Recorded tool requests in append order, bounded by the journal size.
    tool_requests: Vec<RecordedToolRequest>,
    /// Whether any `web_fetch` call completed as succeeded in this journal,
    /// derived from the recorded events (ADR-0098).
    web_content_fetched: bool,
    bytes: u64,
    next_seq: u64,
    poisoned: bool,
    #[cfg(test)]
    fail_next_sync: bool,
}

impl SessionJournal {
    /// Create a new journal below `data_root` and record its initial metadata.
    ///
    /// `data_root` must come from trusted application settings. `workspace` is
    /// canonicalized and recorded only as metadata; this function grants no file
    /// access. A fresh per-session workspace ID is generated for legacy callers.
    /// The session event is synced before this function returns.
    pub fn create(data_root: &Path, workspace: &Path, title: &str) -> Result<Self, SessionError> {
        Self::create_with_id(
            data_root,
            workspace,
            title,
            Uuid::new_v4(),
            None,
            |_| Ok(()),
        )
    }

    /// Create a journal with a caller-validated workspace ID in its metadata.
    ///
    /// `workspace_id` is descriptive metadata only. Never derive execution
    /// authority from this journal header. The caller must obtain the ID from
    /// current trusted control state. `data_root` must come from trusted
    /// application settings. `workspace` is canonicalized and recorded only as
    /// metadata; this function grants no file access.
    pub fn create_with_workspace_id(
        data_root: &Path,
        workspace: &Path,
        title: &str,
        workspace_id: crate::policy::WorkspaceId,
    ) -> Result<Self, SessionError> {
        Self::create_with_id(
            data_root,
            workspace,
            title,
            *workspace_id.as_uuid(),
            None,
            |_| Ok(()),
        )
    }

    /// Create a journal whose `session.started` binds one review skill
    /// (ADR-0142). The binding is written in the same event as the session,
    /// so no journal exists without it, and every turn of the session loads
    /// that skill instead of a per-turn selection.
    ///
    /// The same trust and workspace requirements as
    /// [`Self::create_with_workspace_id`] apply. `binding` must come from a
    /// verified load of a registered, enabled review skill
    /// (`ControlStore::review_skill_binding`); recording it grants nothing.
    pub fn create_with_review_skill(
        data_root: &Path,
        workspace: &Path,
        title: &str,
        workspace_id: crate::policy::WorkspaceId,
        binding: ReviewSkillBinding,
    ) -> Result<Self, SessionError> {
        Self::create_with_id(
            data_root,
            workspace,
            title,
            *workspace_id.as_uuid(),
            Some(binding),
            |_| Ok(()),
        )
    }

    /// [`Self::create_with_review_skill`], preparing the session's related
    /// application state before its journal is visible, as
    /// [`Self::create_with_workspace_id_and_prepare`] does.
    pub fn create_with_review_skill_and_prepare<E: From<SessionError>>(
        data_root: &Path,
        workspace: &Path,
        title: &str,
        workspace_id: crate::policy::WorkspaceId,
        binding: ReviewSkillBinding,
        prepare: impl FnOnce(Uuid) -> Result<(), E>,
    ) -> Result<Self, E> {
        Self::create_with_id(
            data_root,
            workspace,
            title,
            *workspace_id.as_uuid(),
            Some(binding),
            prepare,
        )
    }

    /// Create a journal with a registered workspace ID and prepare its related
    /// application state before a journal for this ID is visible.
    ///
    /// The same trust and workspace requirements as
    /// [`Self::create_with_workspace_id`] apply. `prepare` receives the new
    /// session ID after validation. Its error stops journal creation. If an
    /// I/O error occurs after it returns, the prepared state can remain for
    /// an ID without a journal.
    pub fn create_with_workspace_id_and_prepare<E: From<SessionError>>(
        data_root: &Path,
        workspace: &Path,
        title: &str,
        workspace_id: crate::policy::WorkspaceId,
        prepare: impl FnOnce(Uuid) -> Result<(), E>,
    ) -> Result<Self, E> {
        Self::create_with_id(
            data_root,
            workspace,
            title,
            *workspace_id.as_uuid(),
            None,
            prepare,
        )
    }

    /// Create a journal after the public constructors select its metadata ID
    /// and any review skill binding.
    fn create_with_id<E: From<SessionError>>(
        data_root: &Path,
        workspace: &Path,
        title: &str,
        workspace_id: Uuid,
        review_skill: Option<ReviewSkillBinding>,
        prepare: impl FnOnce(Uuid) -> Result<(), E>,
    ) -> Result<Self, E> {
        validate_title(title)?;
        if let Some(binding) = &review_skill {
            binding.validate().map_err(SessionError::InvalidValue)?;
        }
        let workspace = fs::canonicalize(workspace).map_err(SessionError::from)?;
        if !workspace.is_dir() {
            return Err(SessionError::InvalidValue("workspace must resolve to a directory").into());
        }
        let workspace = NativePath::from_path(&workspace)?;
        let now = OffsetDateTime::now_utc();
        let session_id = Uuid::new_v4();
        let dir = data_root
            .join("sessions")
            .join(format!("{:04}", now.year()))
            .join(format!("{:02}", u8::from(now.month())))
            .join(format!("{:02}", now.day()));
        storage::create_private_directories(&dir).map_err(map_storage_error)?;
        let started = SessionStarted {
            title: title.to_owned(),
            workspace,
            workspace_id,
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            review_skill,
        };
        let event = EventRecord {
            schema_version: SCHEMA_VERSION,
            session_id,
            event_id: Uuid::new_v4(),
            seq: 0,
            timestamp: format_timestamp(now)?,
            event_type: "session.started",
            payload: &started,
        };
        let bytes = encode_event(&event)?;
        prepare(session_id)?;
        let path = dir.join(filename::journal_file_name(now, session_id));
        let mut file = storage::open_locked_file(&path, true).map_err(map_storage_error)?;
        if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            return Err(SessionError::Io(error).into());
        }
        storage::sync_parent_directory(&dir).map_err(map_storage_error)?;

        Ok(Self {
            path,
            file,
            snapshot: SessionSnapshot {
                schema_version: SCHEMA_VERSION,
                session_id,
                workspace_id: started.workspace_id,
                archived: false,
                active_turn: None,
                messages: Vec::new(),
                title: title.to_owned(),
                workspace: started.workspace,
                event_count: 1,
                compaction: None,
                review_skill: started.review_skill,
                review: None,
            },
            schema_version: SCHEMA_VERSION,
            recorded_usage: RecordedTokenUsage::default(),
            turn_usage: RecordedTokenUsage::default(),
            tool_state: ToolState::default(),
            tool_requests: Vec::new(),
            web_content_fetched: false,
            bytes: u64::try_from(bytes.len()).map_err(|_| SessionError::LimitReached)?,
            next_seq: 1,
            poisoned: false,
            #[cfg(test)]
            fail_next_sync: false,
        })
    }

    /// Open and fully validate an existing journal for exclusive writing.
    ///
    /// Unknown schemas, malformed events, duplicate keys or IDs, incomplete
    /// tails, and unsupported state transitions are rejected without repair.
    /// The journal is never replayed as executable work.
    pub fn open(path: &Path) -> Result<Self, SessionError> {
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(SessionError::InvalidJournal("filename is not valid UTF-8"))?;
        let filename_id = filename::lenient_session_id(filename)?;
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(SessionError::InvalidJournal(
                "journal is not a regular file",
            ));
        }
        let mut file = storage::open_locked_file(path, false).map_err(map_storage_error)?;
        let contents = read_bounded(&mut file)?;
        let Replayed {
            snapshot,
            recorded_usage,
            tool_state,
            tool_requests,
            web_content_fetched,
            ..
        } = replay(&contents, filename_id, None)?;
        let bytes = u64::try_from(contents.len()).map_err(|_| SessionError::LimitReached)?;
        let next_seq = snapshot.event_count;
        let schema_version = snapshot.schema_version;
        Ok(Self {
            path: path.to_path_buf(),
            file,
            snapshot,
            recorded_usage,
            turn_usage: RecordedTokenUsage::default(),
            schema_version,
            tool_state,
            tool_requests,
            web_content_fetched,
            bytes,
            next_seq,
            poisoned: false,
            #[cfg(test)]
            fail_next_sync: false,
        })
    }

    /// Return the stable path of this journal.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Return the journal schema version validated on open.
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    /// Report whether this journal may record a request's skill selection.
    /// Only a version 3 journal may; an older one keeps its own subset.
    pub const fn supports_skill_manifests(&self) -> bool {
        self.schema_version >= SCHEMA_VERSION
    }

    /// Report whether this journal may record a request's project
    /// instructions (ADR-0125). Only a version 3 journal may, as for skills. A
    /// turn in an older one sends none, so the estimate, the request, and the
    /// manifest agree.
    pub const fn supports_project_instructions(&self) -> bool {
        self.schema_version >= SCHEMA_VERSION
    }

    /// Report whether this journal may record a request's reasoning effort
    /// (ADR-0102). Only a version 3 journal may, as for a skill selection.
    pub const fn supports_reasoning_effort(&self) -> bool {
        self.schema_version >= SCHEMA_VERSION
    }

    /// Return the last fully validated durable snapshot.
    pub fn snapshot(&self) -> &SessionSnapshot {
        &self.snapshot
    }

    /// Return every recorded tool request in append order, for operator review.
    ///
    /// The arguments are untrusted model data, and nothing here dispatches.
    pub fn tool_requests(&self) -> &[RecordedToolRequest] {
        &self.tool_requests
    }

    /// Whether this session has fetched web content: a `web_fetch` call
    /// completed as succeeded in any turn (ADR-0098).
    ///
    /// The answer is derived from the recorded `tool.requested` and
    /// `tool.completed` events when the journal is opened and updated as
    /// results are recorded. Compaction never removes those events, so a
    /// compacted session still answers `true`. The trusted action journal
    /// uses it to mark every later model action.
    pub const fn web_content_fetched(&self) -> bool {
        self.web_content_fetched
    }

    /// The active conversation after compaction: a labelled summary followed by
    /// the retained journal messages. The original journal is unchanged.
    pub fn active_messages(&self) -> Vec<RecordedMessage> {
        let start = self.snapshot.compaction.as_ref().map_or(0, |record| {
            usize::try_from(record.compacted_messages).unwrap_or(usize::MAX)
        });
        let mut messages = Vec::new();
        if let Some(record) = &self.snapshot.compaction {
            messages.push(RecordedMessage {
                role: MessageRole::User,
                text: format!("{COMPACTION_LABEL}{}", record.summary),
                call_id: None,
                command_output: false,
            });
        }
        messages.extend(self.snapshot.messages.iter().skip(start).cloned());
        messages
    }

    /// Record a compaction summary. Schema version 3 only.
    ///
    /// Compaction requires an idle, unarchived session, a summary within the
    /// message bound, and a message boundary later than any prior compaction.
    pub fn record_compaction(&mut self, record: CompactionRecord) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        if self.schema_version < SCHEMA_VERSION {
            return Err(SessionError::InvalidValue(
                "compaction requires session schema version 3",
            ));
        }
        if self.snapshot.archived {
            return Err(SessionError::InvalidValue(
                "archived sessions cannot be compacted",
            ));
        }
        if self.snapshot.active_turn.is_some() {
            return Err(SessionError::InvalidValue(
                "compaction requires an idle session",
            ));
        }
        let prior = self
            .snapshot
            .compaction
            .as_ref()
            .map(|record| record.compacted_messages);
        validate_compaction(&record, &self.snapshot.messages, prior)?;
        let bytes = self.append("context.compacted", &record)?;
        self.recorded_usage.add(
            record.prompt_tokens.map(u128::from),
            record.completion_tokens.map(u128::from),
        );
        self.snapshot.compaction = Some(record);
        self.commit_accounting(bytes)
    }

    /// Check a complete CLI request before recording its turn marker.
    ///
    /// This checks encoded event sizes and reserves one maximum-size assistant
    /// event plus a terminal record. No journal bytes or snapshot state change.
    /// The exclusive writer must retain ownership until dispatch and completion.
    pub fn preflight_request(
        &self,
        text: &str,
        manifest: &RequestManifest,
    ) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        if self.snapshot.archived || self.snapshot.active_turn.is_some() {
            return Err(SessionError::InvalidValue(
                "request requires an idle unarchived session",
            ));
        }
        if text.len() > MAX_MESSAGE_BYTES {
            return Err(SessionError::InvalidValue("message exceeds 16 KiB"));
        }
        validate_manifest(manifest, self.schema_version)?;
        let request_id = Uuid::nil();
        let mut seq = self.next_seq;
        let mut size = self.bytes;
        // A nine-digit fractional timestamp bounds any timestamp written later.
        let timestamp = "2026-11-08T00:00:00.999999999Z";
        let mut measure = |kind, payload: Value| -> Result<(), SessionError> {
            let encoded = encode_event(&EventRecord {
                schema_version: self.schema_version,
                session_id: self.snapshot.session_id,
                event_id: Uuid::nil(),
                seq,
                timestamp: timestamp.to_owned(),
                event_type: kind,
                payload: &payload,
            })?;
            size = size
                .checked_add(u64::try_from(encoded.len()).map_err(|_| SessionError::LimitReached)?)
                .ok_or(SessionError::LimitReached)?;
            seq = seq.checked_add(1).ok_or(SessionError::LimitReached)?;
            Ok(())
        };
        measure("turn.started", serde_json::json!({"request_id":request_id}))?;
        measure(
            "message.recorded",
            serde_json::json!({"role":"user","source":"user_cli","text":text}),
        )?;
        measure(
            "request.manifest",
            serde_json::json!({"request_id":request_id,"manifest":manifest}),
        )?;
        let final_bytes = size
            .checked_add(
                u64::try_from(MAX_EVENT_BYTES + TERMINAL_RESERVE_BYTES)
                    .map_err(|_| SessionError::LimitReached)?,
            )
            .ok_or(SessionError::LimitReached)?;
        let final_count = seq.checked_add(2).ok_or(SessionError::LimitReached)?;
        if final_bytes > u64::try_from(MAX_JOURNAL_BYTES).map_err(|_| SessionError::LimitReached)?
            || final_count > u64::try_from(MAX_EVENTS).map_err(|_| SessionError::LimitReached)?
        {
            return Err(SessionError::LimitReached);
        }
        Ok(())
    }

    /// Append a bounded user or assistant message and sync it to disk.
    pub fn record_message(&mut self, role: MessageRole, text: &str) -> Result<(), SessionError> {
        if text.len() > MAX_MESSAGE_BYTES {
            return Err(SessionError::InvalidValue("message exceeds 16 KiB"));
        }
        if self.snapshot.archived {
            return Err(SessionError::InvalidValue(
                "archived sessions cannot be changed",
            ));
        }
        if role == MessageRole::User
            && self
                .snapshot
                .review
                .as_ref()
                .is_some_and(|state| state.closed.is_some())
        {
            return Err(SessionError::InvalidValue("the review is closed"));
        }
        let source = match role {
            MessageRole::User => MessageSource::UserCli,
            MessageRole::Assistant => MessageSource::Provider,
            MessageRole::Tool => {
                return Err(SessionError::InvalidValue(
                    "use record_tool_message for tool messages",
                ));
            }
        };
        let payload = MessagePayload {
            role,
            source,
            text: text.to_owned(),
            call_id: None,
        };
        let bytes = self.append("message.recorded", &payload)?;
        self.snapshot.messages.push(RecordedMessage {
            role,
            text: payload.text,
            call_id: None,
            command_output: false,
        });
        self.commit_accounting(bytes)?;
        Ok(())
    }

    /// Record an assistant reply, as several consecutive messages when it is
    /// longer than one message may be (ADR-0131).
    ///
    /// A reply of at most [`MAX_MESSAGE_BYTES`] is one message, exactly as
    /// [`Self::record_message`] records it. A longer reply of at most
    /// [`MAX_REPLY_BYTES`] is split at character boundaries into the fewest
    /// parts of at most that size and recorded back to back, so the parts'
    /// texts joined in order are the reply. Room for every part and for the
    /// active turn's terminal record is checked before the first part is
    /// written, so a reply that does not fit writes nothing and returns
    /// `LimitReached`. A write or sync failure part-way leaves the earlier
    /// parts recorded and is reported as the error it is; the caller treats the
    /// journal as uncertain, as it does after any failed write.
    pub fn record_assistant_reply(&mut self, text: &str) -> Result<(), SessionError> {
        if text.len() <= MAX_MESSAGE_BYTES {
            return self.record_message(MessageRole::Assistant, text);
        }
        if text.len() > MAX_REPLY_BYTES {
            return Err(SessionError::InvalidValue("reply exceeds 2 MiB"));
        }
        if self.snapshot.archived {
            return Err(SessionError::InvalidValue(
                "archived sessions cannot be changed",
            ));
        }
        let parts = reply_parts(text);
        self.ensure_room_for_assistant_parts(&parts)?;
        for part in parts {
            self.record_message(MessageRole::Assistant, part)?;
        }
        Ok(())
    }

    /// Check, without writing, that `parts` fit as consecutive assistant
    /// messages with the same room [`Self::append`] requires for the last one:
    /// the journal's byte and event limits, and the terminal record that an
    /// active turn keeps in reserve.
    fn ensure_room_for_assistant_parts(&self, parts: &[&str]) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        let mut size = self.bytes;
        let mut seq = self.next_seq;
        for part in parts {
            let payload = MessagePayload {
                role: MessageRole::Assistant,
                source: MessageSource::Provider,
                text: (*part).to_owned(),
                call_id: None,
            };
            let encoded = encode_event(&EventRecord {
                schema_version: self.schema_version,
                session_id: self.snapshot.session_id,
                event_id: Uuid::nil(),
                seq,
                timestamp: LONGEST_TIMESTAMP.to_owned(),
                event_type: "message.recorded",
                payload: &payload,
            })?;
            size = size
                .checked_add(u64::try_from(encoded.len()).map_err(|_| SessionError::LimitReached)?)
                .ok_or(SessionError::LimitReached)?;
            seq = seq.checked_add(1).ok_or(SessionError::LimitReached)?;
        }
        let reserve = self.snapshot.active_turn.is_some();
        let reserved_bytes = if reserve {
            u64::try_from(TERMINAL_RESERVE_BYTES).map_err(|_| SessionError::LimitReached)?
        } else {
            0
        };
        let required_count = seq
            .checked_add(u64::from(reserve))
            .ok_or(SessionError::LimitReached)?;
        let event_limit = u64::try_from(MAX_EVENTS).map_err(|_| SessionError::LimitReached)?;
        let byte_limit =
            u64::try_from(MAX_JOURNAL_BYTES).map_err(|_| SessionError::LimitReached)?;
        if required_count > event_limit
            || size
                .checked_add(reserved_bytes)
                .is_none_or(|total| total > byte_limit)
        {
            return Err(SessionError::LimitReached);
        }
        Ok(())
    }

    /// Record a model-requested tool call before dispatch. Schema version 2 only.
    ///
    /// The call identifier, tool name, and arguments are untrusted model data.
    /// Recording an intent never grants permission and replay never dispatches it.
    pub fn record_tool_request(
        &mut self,
        request_id: Uuid,
        call_id: &str,
        tool: &str,
        arguments: &str,
    ) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        self.require_schema_v2()?;
        if self.snapshot.active_turn != Some(request_id) {
            return Err(SessionError::WrongTurn);
        }
        validate_tool_call_id(call_id)?;
        validate_tool_name(tool)?;
        validate_tool_arguments(arguments)?;
        if self.tool_state.pending.contains(call_id) || self.tool_state.completed.contains(call_id)
        {
            return Err(SessionError::InvalidValue("duplicate tool call identifier"));
        }
        let payload = ToolRequestedPayload {
            request_id,
            call_id: call_id.to_owned(),
            tool: tool.to_owned(),
            arguments: arguments.to_owned(),
        };
        let bytes = self.append("tool.requested", &payload)?;
        self.tool_state.pending.insert(call_id.to_owned());
        self.tool_requests.push(RecordedToolRequest {
            request_id,
            call_id: payload.call_id,
            tool: payload.tool,
            arguments: payload.arguments,
        });
        self.commit_accounting(bytes)
    }

    /// Record the core-observed outcome of a requested tool call. Schema version 2 only.
    pub fn record_tool_result(
        &mut self,
        request_id: Uuid,
        call_id: &str,
        outcome: ToolOutcome,
        code: Option<&str>,
        output_bytes: u64,
        output_sha256: &str,
    ) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        self.require_schema_v2()?;
        if self.snapshot.active_turn != Some(request_id) {
            return Err(SessionError::WrongTurn);
        }
        validate_tool_call_id(call_id)?;
        if !self.tool_state.pending.contains(call_id) {
            return Err(SessionError::InvalidValue(
                "tool result has no matching pending request",
            ));
        }
        validate_tool_outcome(outcome, code)?;
        validate_tool_output(output_bytes, output_sha256)?;
        let payload = ToolCompletedPayload {
            request_id,
            call_id: call_id.to_owned(),
            outcome,
            code: code.map(str::to_owned),
            output_bytes,
            output_sha256: output_sha256.to_owned(),
        };
        let bytes = self.append("tool.completed", &payload)?;
        self.tool_state.pending.remove(call_id);
        self.tool_state.completed.insert(call_id.to_owned());
        let tool = succeeded_tool_name(&self.tool_requests, request_id, call_id, outcome);
        self.tool_state.outputs.insert(
            call_id.to_owned(),
            PendingToolOutput {
                bytes: output_bytes,
                sha256: output_sha256.to_owned(),
                command_output: tool == Some(ToolName::Command.as_str()),
            },
        );
        if tool == Some(ToolName::WebFetch.as_str()) {
            self.web_content_fetched = true;
        }
        self.commit_accounting(bytes)
    }

    /// Append the exact source-labelled tool text shown to the model. Schema version 2 only.
    pub fn record_tool_message(&mut self, call_id: &str, text: &str) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        self.require_schema_v2()?;
        if self.snapshot.active_turn.is_none() {
            return Err(SessionError::InvalidValue(
                "tool messages require an active turn",
            ));
        }
        if text.len() > MAX_MESSAGE_BYTES {
            return Err(SessionError::InvalidValue("tool message exceeds 16 KiB"));
        }
        validate_tool_call_id(call_id)?;
        if !self.tool_state.completed.contains(call_id)
            || self.tool_state.messaged.contains(call_id)
        {
            return Err(SessionError::InvalidValue(
                "tool message has no completed, unmessaged call",
            ));
        }
        let expected = self
            .tool_state
            .outputs
            .get(call_id)
            .ok_or(SessionError::InvalidValue(
                "tool message has no recorded output identity",
            ))?;
        let text_bytes = u64::try_from(text.len()).map_err(|_| SessionError::LimitReached)?;
        if expected.bytes != text_bytes || expected.sha256 != sha256_hex(text.as_bytes()) {
            return Err(SessionError::InvalidValue(
                "tool message does not match its recorded output identity",
            ));
        }
        let command_output = expected.command_output;
        let payload = MessagePayload {
            role: MessageRole::Tool,
            source: MessageSource::CoreTool,
            text: text.to_owned(),
            call_id: Some(call_id.to_owned()),
        };
        let bytes = self.append("message.recorded", &payload)?;
        self.tool_state.outputs.remove(call_id);
        self.tool_state.messaged.insert(call_id.to_owned());
        self.snapshot.messages.push(RecordedMessage {
            role: MessageRole::Tool,
            text: payload.text,
            call_id: payload.call_id,
            command_output,
        });
        self.commit_accounting(bytes)
    }

    /// Refuse tool-event operations on a legacy schema-v1 journal.
    fn require_schema_v2(&self) -> Result<(), SessionError> {
        if self.schema_version < SCHEMA_VERSION_V2 {
            Err(SessionError::InvalidValue(
                "tool events require session schema version 2",
            ))
        } else {
            Ok(())
        }
    }

    /// Record the exact visible request manifest for the active turn.
    ///
    /// The manifest is descriptive evidence only. It never grants permission
    /// and replay never dispatches its contents.
    pub fn record_manifest(
        &mut self,
        request_id: Uuid,
        manifest: RequestManifest,
    ) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        if self.snapshot.active_turn != Some(request_id) {
            return Err(SessionError::WrongTurn);
        }
        validate_manifest(&manifest, self.schema_version)?;
        let payload = ManifestPayload {
            request_id,
            manifest,
        };
        let bytes = self.append("request.manifest", &payload)?;
        self.commit_accounting(bytes)
    }

    /// Start a turn and return its new request ID. Opening never starts a turn.
    pub fn start_turn(&mut self) -> Result<Uuid, SessionError> {
        self.ensure_mutable()?;
        if self.snapshot.archived {
            return Err(SessionError::InvalidValue(
                "archived sessions cannot start turns",
            ));
        }
        if self
            .snapshot
            .review
            .as_ref()
            .is_some_and(|state| state.closed.is_some())
        {
            return Err(SessionError::InvalidValue("the review is closed"));
        }
        if self.snapshot.active_turn.is_some() {
            return Err(SessionError::ActiveTurn);
        }
        self.tool_state.clear();
        let request_id = Uuid::new_v4();
        let bytes = self.append("turn.started", &TurnPayload { request_id })?;
        self.snapshot.active_turn = Some(request_id);
        self.commit_accounting(bytes)?;
        Ok(request_id)
    }

    /// Complete the active turn identified by `request_id`.
    pub fn complete_turn(&mut self, request_id: Uuid) -> Result<(), SessionError> {
        self.finish_turn(request_id, "turn.completed", None)
    }

    /// Accumulate the counts from one validated reply before ending the
    /// active turn. The terminal event makes them durable with the outcome.
    /// Legacy journals cannot store this metadata.
    ///
    /// Returns an error if the journal cannot be written, the turn is wrong,
    /// or the accumulated counts exceed the maximum for one turn.
    pub fn note_turn_usage(
        &mut self,
        request_id: Uuid,
        usage: Option<&Usage>,
    ) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        if self.snapshot.active_turn != Some(request_id) {
            return Err(SessionError::WrongTurn);
        }
        if self.schema_version >= SCHEMA_VERSION
            && let Some(usage) = usage
        {
            let mut current = self.turn_usage;
            current.add(
                usage.prompt_tokens.map(u128::from),
                usage.completion_tokens.map(u128::from),
            );
            if current.input.unwrap_or_default() > MAX_TURN_TOKENS
                || current.output.unwrap_or_default() > MAX_TURN_TOKENS
            {
                return Err(SessionError::InvalidValue("turn usage exceeds the limit"));
            }
            self.turn_usage = current;
        }
        Ok(())
    }

    /// Return recorded counts from terminal turns and all durable compactions.
    #[must_use]
    pub const fn recorded_token_usage(&self) -> RecordedTokenUsage {
        self.recorded_usage
    }

    /// Fail the active turn with a bounded, non-secret error code.
    pub fn fail_turn(&mut self, request_id: Uuid, code: &str) -> Result<(), SessionError> {
        if code.is_empty()
            || code.len() > MAX_FAILURE_CODE_BYTES
            || code.chars().any(char::is_control)
        {
            return Err(SessionError::InvalidValue(
                "failure code is invalid or exceeds 128 bytes",
            ));
        }
        self.finish_turn(request_id, "turn.failed", Some(code))
    }

    /// Archive an idle session. Repeated archive calls are idempotent.
    pub fn archive(&mut self) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        if self.snapshot.archived {
            return Ok(());
        }
        if self.snapshot.active_turn.is_some() {
            return Err(SessionError::ActiveTurn);
        }
        let bytes = self.append("session.archived", &EmptyPayload {})?;
        self.snapshot.archived = true;
        self.commit_accounting(bytes)
    }

    /// Restore an archived session without starting or replaying a turn.
    pub fn restore(&mut self) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        if !self.snapshot.archived {
            return Ok(());
        }
        let bytes = self.append("session.restored", &EmptyPayload {})?;
        self.snapshot.archived = false;
        self.commit_accounting(bytes)
    }

    /// Append one terminal event before releasing the active-turn state.
    fn finish_turn(
        &mut self,
        request_id: Uuid,
        event_type: &'static str,
        code: Option<&str>,
    ) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        if self.snapshot.active_turn != Some(request_id) {
            return Err(SessionError::WrongTurn);
        }
        if event_type == "turn.completed"
            && (!self.tool_state.pending.is_empty()
                || self.tool_state.completed != self.tool_state.messaged
                || !self.tool_state.outputs.is_empty())
        {
            return Err(SessionError::InvalidValue(
                "completed turn has unresolved or unrecorded tool calls",
            ));
        }
        let payload = TurnFinishedPayload {
            request_id,
            code: code.map(str::to_owned),
            prompt_tokens: self.turn_usage.input.map(|count| count.to_string()),
            completion_tokens: self.turn_usage.output.map(|count| count.to_string()),
        };
        let bytes = self.append(event_type, &payload)?;
        self.recorded_usage
            .add(self.turn_usage.input, self.turn_usage.output);
        self.turn_usage = RecordedTokenUsage::default();
        self.snapshot.active_turn = None;
        self.tool_state.clear();
        self.commit_accounting(bytes)
    }

    /// Refuse all mutations after an uncertain write or sync outcome.
    fn ensure_mutable(&self) -> Result<(), SessionError> {
        if self.poisoned {
            Err(SessionError::Poisoned)
        } else {
            Ok(())
        }
    }

    /// Enforce ordinary quotas while preserving capacity for turn termination.
    /// A legacy full active journal may append exactly one bounded terminal tail.
    fn append<T: Serialize>(
        &mut self,
        event_type: &'static str,
        payload: &T,
    ) -> Result<Vec<u8>, SessionError> {
        self.ensure_mutable()?;
        let now = OffsetDateTime::now_utc();
        let event = EventRecord {
            schema_version: self.schema_version,
            session_id: self.snapshot.session_id,
            event_id: Uuid::new_v4(),
            seq: self.next_seq,
            timestamp: format_timestamp(now)?,
            event_type,
            payload,
        };
        let bytes = encode_event(&event)?;
        let new_len = self
            .bytes
            .checked_add(u64::try_from(bytes.len()).map_err(|_| SessionError::LimitReached)?)
            .ok_or(SessionError::LimitReached)?;
        let terminal = matches!(event_type, "turn.completed" | "turn.failed");
        let event_limit = u64::try_from(MAX_EVENTS).map_err(|_| SessionError::LimitReached)?;
        let byte_limit =
            u64::try_from(MAX_JOURNAL_BYTES).map_err(|_| SessionError::LimitReached)?;
        if terminal {
            if self.snapshot.active_turn.is_none()
                || bytes.len() > TERMINAL_RESERVE_BYTES
                || self.next_seq > event_limit
                || self.bytes > byte_limit
                || new_len
                    > byte_limit
                        + u64::try_from(TERMINAL_RESERVE_BYTES)
                            .map_err(|_| SessionError::LimitReached)?
            {
                return Err(SessionError::LimitReached);
            }
        } else {
            let reserve = self.snapshot.active_turn.is_some() || event_type == "turn.started";
            let required_count = self
                .next_seq
                .checked_add(1 + u64::from(reserve))
                .ok_or(SessionError::LimitReached)?;
            let reserved_bytes = if reserve {
                u64::try_from(TERMINAL_RESERVE_BYTES).map_err(|_| SessionError::LimitReached)?
            } else {
                0
            };
            if required_count > event_limit
                || new_len
                    .checked_add(reserved_bytes)
                    .is_none_or(|size| size > byte_limit)
            {
                return Err(SessionError::LimitReached);
            }
        }
        let write_result = self
            .file
            .seek(SeekFrom::End(0))
            .and_then(|_| self.file.write_all(&bytes))
            .and_then(|()| self.sync_journal());
        if let Err(error) = write_result {
            self.poisoned = true;
            return Err(SessionError::Io(error));
        }
        Ok(bytes)
    }

    /// Sync the written bytes. The test hook models failure after a real write.
    fn sync_journal(&mut self) -> io::Result<()> {
        #[cfg(test)]
        if std::mem::take(&mut self.fail_next_sync) {
            return Err(io::Error::other("injected journal sync failure"));
        }
        self.file.sync_all()
    }

    /// Advance accounting only after the append and sync both succeed.
    fn commit_accounting(&mut self, bytes: Vec<u8>) -> Result<(), SessionError> {
        self.bytes = self
            .bytes
            .checked_add(u64::try_from(bytes.len()).map_err(|_| SessionError::LimitReached)?)
            .ok_or(SessionError::LimitReached)?;
        self.next_seq = self
            .next_seq
            .checked_add(1)
            .ok_or(SessionError::LimitReached)?;
        self.snapshot.event_count = self
            .snapshot
            .event_count
            .checked_add(1)
            .ok_or(SessionError::LimitReached)?;
        Ok(())
    }
}

#[derive(Serialize)]
struct EventRecord<'a, T> {
    schema_version: u32,
    session_id: Uuid,
    event_id: Uuid,
    seq: u64,
    timestamp: String,
    #[serde(rename = "type")]
    event_type: &'a str,
    payload: &'a T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventEnvelope {
    schema_version: u32,
    session_id: Uuid,
    event_id: Uuid,
    seq: u64,
    timestamp: String,
    #[serde(rename = "type")]
    event_type: String,
    payload: Value,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SessionStarted {
    title: String,
    workspace: NativePath,
    workspace_id: Uuid,
    app_version: String,
    /// Omitted when the session binds no review skill, so other journals keep
    /// their bytes; an older build refuses a journal that has it (ADR-0142).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_skill: Option<ReviewSkillBinding>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MessagePayload {
    role: MessageRole,
    source: MessageSource,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    call_id: Option<String>,
}

/// The recorded origin label of a message. A label never grants authority.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageSource {
    /// Text entered through the trusted CLI.
    UserCli,
    /// Text returned by the model provider.
    Provider,
    /// Text rendered by core from a tool result. Schema version 2 and later.
    CoreTool,
}

/// A model-requested tool call before core dispatch. Schema version 2 only.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ToolRequestedPayload {
    request_id: Uuid,
    call_id: String,
    tool: String,
    arguments: String,
}

/// The core-observed result of one requested tool call.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    /// The broker completed the operation and the result is available.
    Succeeded,
    /// The request failed. A failed call that also ended the turn may have
    /// changed something first; the model action journal records that call
    /// as `uncertain` (ADR-0063, ADR-0134).
    Failed,
    /// Current policy or native checks denied the operation.
    Denied,
}

/// Durable metadata for one core-observed tool result. Schema version 2 only.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ToolCompletedPayload {
    request_id: Uuid,
    call_id: String,
    outcome: ToolOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    output_bytes: u64,
    output_sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TurnPayload {
    request_id: Uuid,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TurnFinishedPayload {
    request_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    // Decimal strings preserve full precision in the strict JSON decoder.
    #[serde(
        default,
        deserialize_with = "deserialize_token_string",
        skip_serializing_if = "Option::is_none"
    )]
    prompt_tokens: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_token_string",
        skip_serializing_if = "Option::is_none"
    )]
    completion_tokens: Option<String>,
}

/// A missing usage field is valid; a present field must contain a string.
fn deserialize_token_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

fn parse_turn_tokens(
    count: Option<&str>,
    schema_version: u32,
) -> Result<Option<u128>, SessionError> {
    let Some(count) = count else {
        return Ok(None);
    };
    if schema_version < SCHEMA_VERSION {
        return Err(SessionError::InvalidJournal(
            "turn usage requires schema version 3",
        ));
    }
    count
        .parse::<u128>()
        .ok()
        .filter(|value| *value <= MAX_TURN_TOKENS && value.to_string() == count)
        .map(Some)
        .ok_or(SessionError::InvalidJournal("turn usage count is invalid"))
}

/// A bounded snapshot of the visible inputs and model profile for one request.
///
/// Values are untrusted historical metadata. In particular, `base_url` and
/// `model` do not authorize network access, and prompt text does not set policy.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RequestManifest {
    /// The compiled base prompt visible to the request.
    pub base_prompt: String,
    /// The version label for the compiled base prompt.
    pub prompt_version: String,
    /// SHA-256 digest of the compiled base prompt.
    pub prompt_sha256: String,
    /// User-selected custom instructions visible to the request.
    pub custom_instructions: String,
    /// The model name used for the request.
    pub model: String,
    /// The configured provider base URL.
    pub base_url: String,
    /// The configured input context limit.
    pub context_tokens: u64,
    /// The configured output limit.
    pub max_output_tokens: u32,
    /// Tool schema revision advertised to the model. Schema version 2 only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_schema_version: Option<String>,
    /// Exact tool names advertised to the model. Schema version 2 only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    /// Skills the operator selected for this request, in message order. The
    /// field is omitted when empty, so journals without skills keep their
    /// bytes. An older build refuses a journal that contains it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<ManifestSkill>,
    /// The workspace's `AGENTS.md`, when this request carried it as project
    /// instructions (ADR-0125): its digest and size only, never its text. The
    /// field is omitted when none was sent, so journals without one keep their
    /// bytes. An older build refuses a journal that contains it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_instructions: Option<ManifestProjectInstructions>,
    /// The reasoning effort the turn's model requests sent (ADR-0102). The
    /// field is omitted when no effort was sent, so journals without one keep
    /// their bytes. An older build refuses a journal that contains it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    /// The saved memories this request carried (ADR-0169): identifier,
    /// revision, scope, and digest of each, never the text. The field is
    /// omitted when none was sent, so journals without one keep their bytes.
    /// An older build refuses a journal that contains it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<ManifestMemory>,
}

/// One saved memory a request carried: identity and digest only. The text is
/// never recorded, so deleting the memory removes the only stored copy the
/// application keeps.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestMemory {
    /// The memory's identifier.
    pub id: Uuid,
    /// The revision that was sent.
    pub revision: u64,
    /// `global` or `workspace`.
    pub scope: String,
    /// The lowercase SHA-256 of the text that was sent.
    pub sha256: String,
}

impl ManifestMemory {
    /// The manifest entries for the memories a request carries.
    #[must_use]
    pub fn from_prompt(prompt: Option<&crate::memory::MemoriesPrompt>) -> Vec<Self> {
        prompt.map_or_else(Vec::new, |prompt| {
            prompt
                .memories
                .iter()
                .map(|memory| Self {
                    id: memory.id,
                    revision: memory.revision,
                    scope: memory.scope.label().to_owned(),
                    sha256: sha256_hex(memory.text.as_bytes()),
                })
                .collect()
        })
    }
}

/// The project instructions a request carried: identity and digest only. The
/// text is never recorded.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestProjectInstructions {
    /// The lowercase SHA-256 of the complete `AGENTS.md` that was read.
    pub sha256: String,
    /// The size of the complete file, in bytes.
    pub bytes: u64,
    /// Whether only a prefix of the text was sent, because the file was longer
    /// than the request carries.
    pub truncated: bool,
}

/// One skill the operator selected for a request: identity and digest only.
/// The skill text is never recorded.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestSkill {
    /// The registry identifier of the loaded package.
    pub skill_id: Uuid,
    /// The registered skill name.
    pub name: crate::skills::SkillName,
    /// The lowercase SHA-256 of the loaded `SKILL.md`.
    pub skill_md_sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ManifestPayload {
    request_id: Uuid,
    manifest: RequestManifest,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct EmptyPayload {}

/// Bound retained titles and refuse titles with no visible text.
///
/// # Errors
///
/// The error a session creation with this title would return.
pub fn validate_title(title: &str) -> Result<(), SessionError> {
    if title.trim().is_empty() || title.len() > MAX_TITLE_BYTES {
        return Err(SessionError::InvalidValue(
            "title must be 1 to 256 UTF-8 bytes",
        ));
    }
    Ok(())
}

/// Bound decoded fields before JSON encoding applies the separate wire limit.
fn validate_manifest(manifest: &RequestManifest, schema_version: u32) -> Result<(), SessionError> {
    let fields = [
        manifest.base_prompt.len(),
        manifest.prompt_version.len(),
        manifest.prompt_sha256.len(),
        manifest.custom_instructions.len(),
        manifest.model.len(),
        manifest.base_url.len(),
    ];
    let mut total = fields
        .into_iter()
        .try_fold(0_usize, |total, size| total.checked_add(size))
        .ok_or(SessionError::InvalidValue(
            "request manifest exceeds event size limit",
        ))?;
    match (&manifest.tool_schema_version, &manifest.tools) {
        (None, None) => {}
        // Tool manifests arrived in schema version 2 and remain valid there.
        (Some(version), Some(tools)) if schema_version >= SCHEMA_VERSION_V2 => {
            if version.is_empty()
                || version.len() > MAX_TOOL_SCHEMA_VERSION_BYTES
                || version.chars().any(char::is_control)
            {
                return Err(SessionError::InvalidValue("tool schema version is invalid"));
            }
            if tools.is_empty() || tools.len() > MAX_TOOL_NAMES {
                return Err(SessionError::InvalidValue("tool name list is invalid"));
            }
            total = total
                .checked_add(version.len())
                .ok_or(SessionError::InvalidValue(
                    "request manifest exceeds event size limit",
                ))?;
            let mut names = HashSet::new();
            for name in tools {
                validate_tool_name(name)?;
                if !names.insert(name) {
                    return Err(SessionError::InvalidValue("duplicate tool name"));
                }
                total = total
                    .checked_add(name.len())
                    .ok_or(SessionError::InvalidValue(
                        "request manifest exceeds event size limit",
                    ))?;
            }
        }
        _ => {
            return Err(SessionError::InvalidValue(
                "tool manifest fields require schema version 2 and must be both present or absent",
            ));
        }
    }
    // Skill manifests arrived with version 3 journals. An older journal stays
    // writable only with its own subset, so it cannot record a skill selection.
    if !manifest.skills.is_empty() && schema_version < SCHEMA_VERSION {
        return Err(SessionError::InvalidValue(
            "request manifest skills need a version 3 session",
        ));
    }
    // The same holds for an effort (ADR-0102): a build that reads only an
    // older journal's subset must never meet the field there.
    if manifest.reasoning_effort.is_some() && schema_version < SCHEMA_VERSION {
        return Err(SessionError::InvalidValue(
            "request manifest reasoning effort needs a version 3 session",
        ));
    }
    // Project instructions arrived with version 3 journals, as skills did.
    if let Some(project) = &manifest.project_instructions {
        if schema_version < SCHEMA_VERSION {
            return Err(SessionError::InvalidValue(
                "request manifest project instructions need a version 3 session",
            ));
        }
        if project.sha256.len() != 64
            || !project
                .sha256
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(SessionError::InvalidValue(
                "request manifest project instructions digest is invalid",
            ));
        }
        // The digest, a 20-digit size, and the flag with their field names.
        total = total
            .checked_add(64 + 20 + 5 + 64)
            .ok_or(SessionError::InvalidValue(
                "request manifest exceeds event size limit",
            ))?;
    }
    // Memories arrived with version 3 journals, as skills did (ADR-0169).
    if !manifest.memories.is_empty() && schema_version < SCHEMA_VERSION {
        return Err(SessionError::InvalidValue(
            "request manifest memories need a version 3 session",
        ));
    }
    if manifest.memories.len() > crate::memory::MAX_SELECTED_MEMORIES {
        return Err(SessionError::InvalidValue(
            "request manifest lists more than 12 memories",
        ));
    }
    let mut memory_ids = HashSet::new();
    for memory in &manifest.memories {
        if memory.sha256.len() != 64
            || !memory
                .sha256
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            || !matches!(memory.scope.as_str(), "global" | "workspace")
            || memory.revision == 0
            || !memory_ids.insert(memory.id)
        {
            return Err(SessionError::InvalidValue(
                "request manifest memory is invalid or repeated",
            ));
        }
        // The identifier, a 20-digit revision, the scope, the digest, and
        // their field names.
        total = total
            .checked_add(36 + 20 + 9 + 64 + 64)
            .ok_or(SessionError::InvalidValue(
                "request manifest exceeds event size limit",
            ))?;
    }
    if manifest.skills.len() > crate::skills::MAX_SELECTED_SKILLS {
        return Err(SessionError::InvalidValue(
            "request manifest lists more than 4 skills",
        ));
    }
    let mut skill_ids = HashSet::new();
    for skill in &manifest.skills {
        let digest = &skill.skill_md_sha256;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            || !skill_ids.insert(skill.skill_id)
        {
            return Err(SessionError::InvalidValue(
                "request manifest skill is invalid or repeated",
            ));
        }
        total = total
            .checked_add(skill.name.as_str().len() + 64 + 36)
            .ok_or(SessionError::InvalidValue(
                "request manifest exceeds event size limit",
            ))?;
    }
    if total > MAX_EVENT_BYTES {
        return Err(SessionError::InvalidValue(
            "request manifest exceeds event size limit",
        ));
    }
    Ok(())
}

/// Bound a provider call identifier without interpreting it as authority.
fn validate_tool_call_id(call_id: &str) -> Result<(), SessionError> {
    if call_id.is_empty()
        || call_id.len() > MAX_TOOL_CALL_ID_BYTES
        || call_id
            .chars()
            .any(crate::action_journal::is_display_unsafe)
    {
        Err(SessionError::InvalidValue(
            "tool call identifier is invalid or exceeds 128 bytes",
        ))
    } else {
        Ok(())
    }
}

/// The rule a recorded call identifier is replayed under: the one appends
/// used before they also refused invisible characters. A journal written
/// then may hold such an identifier, and replay must still open it.
fn validate_recorded_tool_call_id(call_id: &str) -> Result<(), SessionError> {
    if call_id.is_empty()
        || call_id.len() > MAX_TOOL_CALL_ID_BYTES
        || call_id.chars().any(char::is_control)
    {
        Err(SessionError::InvalidValue(
            "tool call identifier is invalid or exceeds 128 bytes",
        ))
    } else {
        Ok(())
    }
}

/// Accept a bounded tool-name spelling; the runtime enforces the supported set.
fn validate_tool_name(name: &str) -> Result<(), SessionError> {
    if name.is_empty()
        || name.len() > MAX_TOOL_NAME_BYTES
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err(SessionError::InvalidValue(
            "tool name is invalid or exceeds 64 bytes",
        ));
    }
    Ok(())
}

/// Require strict JSON object arguments within the bounded intent record.
fn validate_tool_arguments(arguments: &str) -> Result<(), SessionError> {
    if arguments.is_empty() || arguments.len() > MAX_TOOL_ARGUMENTS_BYTES {
        return Err(SessionError::InvalidValue(
            "tool arguments are empty or exceed 32 KiB",
        ));
    }
    let value = storage::parse_strict_json(arguments.as_bytes())
        .map_err(|_| SessionError::InvalidValue("tool arguments are not strict JSON"))?;
    if !value.is_object() {
        return Err(SessionError::InvalidValue(
            "tool arguments must be an object",
        ));
    }
    Ok(())
}

/// Require a stable outcome code and a bounded output identity.
fn validate_tool_outcome(outcome: ToolOutcome, code: Option<&str>) -> Result<(), SessionError> {
    match (outcome, code) {
        (ToolOutcome::Succeeded, None) => {}
        (ToolOutcome::Succeeded, Some(_)) => {
            return Err(SessionError::InvalidValue(
                "successful tool result cannot carry an error code",
            ));
        }
        (ToolOutcome::Failed | ToolOutcome::Denied, Some(code)) => {
            if code.is_empty()
                || code.len() > MAX_TOOL_ERROR_CODE_BYTES
                || code.chars().any(char::is_control)
            {
                return Err(SessionError::InvalidValue(
                    "tool error code is invalid or exceeds 128 bytes",
                ));
            }
        }
        (ToolOutcome::Failed | ToolOutcome::Denied, None) => {
            return Err(SessionError::InvalidValue(
                "failed or denied tool result requires an error code",
            ));
        }
    }
    Ok(())
}

/// Check a compaction record against the journal's message history.
///
/// The digest must match the summary, and the first retained message must be a
/// user message so that active history never starts inside a tool exchange.
fn validate_compaction(
    record: &CompactionRecord,
    messages: &[RecordedMessage],
    prior_compacted: Option<u64>,
) -> Result<(), SessionError> {
    if record.summary.is_empty()
        || record.summary.len() > MAX_SUMMARY_BYTES
        || record.summary.contains('\0')
    {
        return Err(SessionError::InvalidValue(
            "compaction summary is empty or too large",
        ));
    }
    if record.summary_sha256.len() != 64
        || !record
            .summary_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(SessionError::InvalidValue(
            "compaction summary digest is invalid",
        ));
    }
    if record.summary_sha256 != sha256_hex(record.summary.as_bytes()) {
        return Err(SessionError::InvalidValue(
            "compaction summary digest does not match the summary",
        ));
    }
    if record.model.is_empty()
        || record.model.len() > 256
        || record.model.chars().any(char::is_control)
    {
        return Err(SessionError::InvalidValue("compaction model is invalid"));
    }
    let available = u64::try_from(messages.len()).map_err(|_| SessionError::LimitReached)?;
    if record.compacted_messages == 0 || record.compacted_messages > available {
        return Err(SessionError::InvalidValue(
            "compaction boundary is outside the message history",
        ));
    }
    let boundary =
        usize::try_from(record.compacted_messages).map_err(|_| SessionError::LimitReached)?;
    if messages
        .get(boundary)
        .is_some_and(|message| message.role != MessageRole::User)
    {
        return Err(SessionError::InvalidValue(
            "compaction boundary must precede a user message",
        ));
    }
    if prior_compacted.is_some_and(|prior| record.compacted_messages <= prior) {
        return Err(SessionError::InvalidValue(
            "compaction did not advance beyond the prior boundary",
        ));
    }
    Ok(())
}

/// Require a nonempty bounded rendering and a lowercase SHA-256 digest.
fn validate_tool_output(output_bytes: u64, output_sha256: &str) -> Result<(), SessionError> {
    if output_bytes == 0
        || output_bytes
            > u64::try_from(MAX_MESSAGE_BYTES).map_err(|_| SessionError::LimitReached)?
        || output_sha256.len() != MAX_TOOL_OUTPUT_DIGEST_BYTES
        || !output_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(SessionError::InvalidValue(
            "tool output size or digest is invalid",
        ));
    }
    Ok(())
}

/// Return a lowercase SHA-256 digest for bounded session content.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

/// Normalize event clocks to UTC; sequence numbers remain the ordering authority.
fn format_timestamp(timestamp: OffsetDateTime) -> Result<String, SessionError> {
    timestamp
        .to_offset(UtcOffset::UTC)
        .format(&Rfc3339)
        .map_err(|_| SessionError::InvalidValue("timestamp cannot be formatted"))
}

/// Include JSON escape expansion and the final LF in the event byte quota.
/// Split `text` into the fewest parts of at most [`MAX_MESSAGE_BYTES`], each
/// ending on a character boundary. Concatenating the parts gives `text`.
pub(crate) fn reply_parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::with_capacity(text.len() / MAX_MESSAGE_BYTES + 1);
    let mut rest = text;
    while rest.len() > MAX_MESSAGE_BYTES {
        let mut cut = MAX_MESSAGE_BYTES;
        // A UTF-8 character is at most four bytes, so this stops within three
        // steps and never reaches zero.
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let (part, tail) = rest.split_at(cut);
        parts.push(part);
        rest = tail;
    }
    parts.push(rest);
    parts
}

fn encode_event<T: Serialize>(event: &EventRecord<'_, T>) -> Result<Vec<u8>, SessionError> {
    let mut bytes = serde_json::to_vec(event)
        .map_err(|_| SessionError::InvalidValue("event cannot be serialized"))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_EVENT_BYTES {
        return Err(SessionError::LimitReached);
    }
    Ok(bytes)
}

/// Read at most the ordinary quota plus one terminal recovery record.
fn read_bounded(file: &mut File) -> Result<Vec<u8>, SessionError> {
    file.seek(SeekFrom::Start(0))?;
    let read_limit = u64::try_from(MAX_JOURNAL_BYTES + TERMINAL_RESERVE_BYTES + 1)
        .map_err(|_| SessionError::LimitReached)?;
    let mut contents = Vec::new();
    file.take(read_limit).read_to_end(&mut contents)?;
    if contents.len() > MAX_JOURNAL_BYTES + TERMINAL_RESERVE_BYTES {
        return Err(SessionError::InvalidJournal(
            "journal exceeds bounded recovery capacity",
        ));
    }
    Ok(contents)
}

/// The validated result of replaying a complete journal.
struct Replayed {
    snapshot: SessionSnapshot,
    recorded_usage: RecordedTokenUsage,
    tool_state: ToolState,
    tool_requests: Vec<RecordedToolRequest>,
    /// A `web_fetch` call completed as succeeded somewhere in the journal.
    web_content_fetched: bool,
    /// Timestamp of the `session.started` event.
    created_at: OffsetDateTime,
    /// Timestamp of the last replayed event.
    updated_at: OffsetDateTime,
}

/// Queue one transcript entry when a caller asked for entries. The kind is
/// built lazily so a writer-side replay clones nothing.
fn note_entry(
    entries: &mut Option<&mut Vec<TranscriptEntry>>,
    seq: u64,
    timestamp: OffsetDateTime,
    kind: impl FnOnce() -> TranscriptEntryKind,
) {
    if let Some(sink) = entries.as_mut() {
        sink.push(TranscriptEntry {
            seq,
            timestamp,
            kind: kind(),
        });
    }
}

/// Validate every event and transition without interpreting content as work.
///
/// `entries` receives one record per event after `session.started` when the
/// caller is an observer. Both the writer and the observer share these rules.
fn replay(
    contents: &[u8],
    filename_id: Uuid,
    mut entries: Option<&mut Vec<TranscriptEntry>>,
) -> Result<Replayed, SessionError> {
    if contents.is_empty() || contents[0..contents.len().min(3)] == [0xef, 0xbb, 0xbf] {
        return Err(SessionError::InvalidJournal(
            "journal is empty or has a byte-order mark",
        ));
    }
    if contents.last() != Some(&b'\n') {
        return Err(SessionError::InvalidJournal(
            "journal has an incomplete final line",
        ));
    }
    let mut session_id = None;
    let mut schema_version = None;
    let mut event_ids = HashSet::new();
    let mut snapshot: Option<SessionSnapshot> = None;
    let mut recorded_usage = RecordedTokenUsage::default();
    let mut tool_state = ToolState::default();
    let mut tool_requests = Vec::new();
    let mut web_content_fetched = false;
    let mut expected_seq = 0_u64;
    let mut total_events = 0_usize;
    let mut consumed_bytes = 0_usize;
    let mut created_at = None;
    let mut updated_at = None;
    for raw_line in contents.split_inclusive(|byte| *byte == b'\n') {
        if raw_line.len() > MAX_EVENT_BYTES {
            return Err(SessionError::InvalidJournal("event exceeds 80 KiB"));
        }
        let mut line = &raw_line[..raw_line.len() - 1];
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        if line.is_empty() {
            return Err(SessionError::InvalidJournal("blank event line"));
        }
        let value: Value = storage::parse_strict_json(line).map_err(|_| {
            SessionError::InvalidJournal("event JSON is malformed or has duplicate keys")
        })?;
        let envelope: EventEnvelope = serde_json::from_value(value)
            .map_err(|_| SessionError::InvalidJournal("event envelope is invalid"))?;
        let end = consumed_bytes
            .checked_add(raw_line.len())
            .ok_or(SessionError::LimitReached)?;
        if (end > MAX_JOURNAL_BYTES || total_events >= MAX_EVENTS)
            && (!matches!(
                envelope.event_type.as_str(),
                "turn.completed" | "turn.failed"
            ) || !snapshot
                .as_ref()
                .is_some_and(|state| state.active_turn.is_some())
                || consumed_bytes > MAX_JOURNAL_BYTES
                || total_events > MAX_EVENTS
                || raw_line.len() > TERMINAL_RESERVE_BYTES)
        {
            return Err(SessionError::InvalidJournal(
                "only one terminal recovery event may exceed ordinary quotas",
            ));
        }
        consumed_bytes = end;
        if !matches!(
            envelope.schema_version,
            SCHEMA_VERSION_V1 | SCHEMA_VERSION_V2 | SCHEMA_VERSION
        ) {
            return Err(SessionError::InvalidJournal("unsupported schema version"));
        }
        if schema_version.is_some_and(|prior| prior != envelope.schema_version) {
            return Err(SessionError::InvalidJournal(
                "journal mixes schema versions",
            ));
        }
        schema_version = Some(envelope.schema_version);
        if envelope.session_id != filename_id {
            return Err(SessionError::InvalidJournal(
                "event session UUID does not match filename",
            ));
        }
        if session_id.is_some_and(|prior| prior != envelope.session_id) {
            return Err(SessionError::InvalidJournal("conflicting session UUIDs"));
        }
        session_id = Some(envelope.session_id);
        if envelope.seq != expected_seq {
            return Err(SessionError::InvalidJournal(
                "event sequence is not contiguous",
            ));
        }
        if !event_ids.insert(envelope.event_id) {
            return Err(SessionError::InvalidJournal("duplicate event UUID"));
        }
        let at = validate_timestamp(&envelope.timestamp)?;
        let seq = envelope.seq;
        match envelope.event_type.as_str() {
            "session.started" => {
                if snapshot.is_some() || expected_seq != 0 {
                    return Err(SessionError::InvalidJournal(
                        "session.started is not the first event",
                    ));
                }
                let started: SessionStarted = decode_payload(envelope.payload)?;
                validate_title(&started.title)
                    .map_err(|_| SessionError::InvalidJournal("initial title is invalid"))?;
                // A binding arrived after version 3 journals; an older one
                // must never carry it (ADR-0142).
                if let Some(binding) = &started.review_skill {
                    if envelope.schema_version < SCHEMA_VERSION {
                        return Err(SessionError::InvalidJournal(
                            "a review skill binding needs a version 3 session",
                        ));
                    }
                    binding.validate().map_err(SessionError::InvalidJournal)?;
                }
                created_at = Some(at);
                snapshot = Some(SessionSnapshot {
                    schema_version: envelope.schema_version,
                    session_id: envelope.session_id,
                    workspace_id: started.workspace_id,
                    archived: false,
                    active_turn: None,
                    messages: Vec::new(),
                    title: started.title,
                    workspace: started.workspace,
                    event_count: 0,
                    compaction: None,
                    review_skill: started.review_skill,
                    review: None,
                });
            }
            "message.recorded" => {
                let target = snapshot
                    .as_mut()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                ensure_not_archived(target)?;
                let message: MessagePayload = decode_payload(envelope.payload)?;
                if message.text.len() > MAX_MESSAGE_BYTES {
                    return Err(SessionError::InvalidJournal("message exceeds 16 KiB"));
                }
                let command_output = match (message.role, message.source) {
                    (MessageRole::User, MessageSource::UserCli)
                    | (MessageRole::Assistant, MessageSource::Provider) => {
                        if message.role == MessageRole::User {
                            review::ensure_open(target)?;
                        }
                        if message.call_id.is_some() {
                            return Err(SessionError::InvalidJournal(
                                "non-tool message has a call identifier",
                            ));
                        }
                        false
                    }
                    (MessageRole::Tool, MessageSource::CoreTool) => {
                        if envelope.schema_version < SCHEMA_VERSION_V2 {
                            return Err(SessionError::InvalidJournal(
                                "tool messages require schema version 2",
                            ));
                        }
                        if target.active_turn.is_none() {
                            return Err(SessionError::InvalidJournal(
                                "tool message has no active turn",
                            ));
                        }
                        let call_id =
                            message
                                .call_id
                                .as_deref()
                                .ok_or(SessionError::InvalidJournal(
                                    "tool message has no call identifier",
                                ))?;
                        validate_recorded_tool_call_id(call_id).map_err(|_| {
                            SessionError::InvalidJournal("tool message call identifier is invalid")
                        })?;
                        if !tool_state.completed.contains(call_id)
                            || tool_state.messaged.contains(call_id)
                        {
                            return Err(SessionError::InvalidJournal(
                                "tool message has no completed, unmessaged call",
                            ));
                        }
                        let expected =
                            tool_state
                                .outputs
                                .get(call_id)
                                .ok_or(SessionError::InvalidJournal(
                                    "tool message has no recorded output identity",
                                ))?;
                        let text_bytes = u64::try_from(message.text.len())
                            .map_err(|_| SessionError::LimitReached)?;
                        if expected.bytes != text_bytes
                            || expected.sha256 != sha256_hex(message.text.as_bytes())
                        {
                            return Err(SessionError::InvalidJournal(
                                "tool message does not match its recorded output identity",
                            ));
                        }
                        let command_output = expected.command_output;
                        tool_state.outputs.remove(call_id);
                        tool_state.messaged.insert(call_id.to_owned());
                        command_output
                    }
                    _ => {
                        return Err(SessionError::InvalidJournal(
                            "message role and source do not match",
                        ));
                    }
                };
                note_entry(&mut entries, seq, at, || TranscriptEntryKind::Message {
                    role: message.role,
                    source: message.source,
                    text: message.text.clone(),
                    call_id: message.call_id.clone(),
                });
                target.messages.push(RecordedMessage {
                    role: message.role,
                    text: message.text,
                    call_id: message.call_id,
                    command_output,
                });
            }
            "turn.started" => {
                let target = snapshot
                    .as_mut()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                ensure_not_archived(target)?;
                review::ensure_open(target)?;
                if target.active_turn.is_some() {
                    return Err(SessionError::InvalidJournal("nested active turn"));
                }
                let payload: TurnPayload = decode_payload(envelope.payload)?;
                tool_state.clear();
                note_entry(&mut entries, seq, at, || TranscriptEntryKind::TurnStarted {
                    request_id: payload.request_id,
                });
                target.active_turn = Some(payload.request_id);
            }
            "tool.requested" => {
                if envelope.schema_version < SCHEMA_VERSION_V2 {
                    return Err(SessionError::InvalidJournal(
                        "tool events require schema version 2",
                    ));
                }
                let target = snapshot
                    .as_ref()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                if target.archived || target.active_turn.is_none() {
                    return Err(SessionError::InvalidJournal(
                        "tool request has no active turn",
                    ));
                }
                let payload: ToolRequestedPayload = decode_payload(envelope.payload)?;
                if target.active_turn != Some(payload.request_id) {
                    return Err(SessionError::InvalidJournal(
                        "tool request does not match active turn",
                    ));
                }
                validate_recorded_tool_call_id(&payload.call_id).map_err(|_| {
                    SessionError::InvalidJournal("tool request call identifier is invalid")
                })?;
                validate_tool_name(&payload.tool)
                    .map_err(|_| SessionError::InvalidJournal("tool request name is invalid"))?;
                validate_tool_arguments(&payload.arguments).map_err(|_| {
                    SessionError::InvalidJournal("tool request arguments are invalid")
                })?;
                if tool_state.pending.contains(&payload.call_id)
                    || tool_state.completed.contains(&payload.call_id)
                {
                    return Err(SessionError::InvalidJournal(
                        "duplicate tool call identifier",
                    ));
                }
                tool_state.pending.insert(payload.call_id.clone());
                note_entry(&mut entries, seq, at, || {
                    TranscriptEntryKind::ToolRequested {
                        request_id: payload.request_id,
                        call_id: payload.call_id.clone(),
                        tool: payload.tool.clone(),
                        arguments: payload.arguments.clone(),
                    }
                });
                tool_requests.push(RecordedToolRequest {
                    request_id: payload.request_id,
                    call_id: payload.call_id,
                    tool: payload.tool,
                    arguments: payload.arguments,
                });
            }
            "tool.completed" => {
                if envelope.schema_version < SCHEMA_VERSION_V2 {
                    return Err(SessionError::InvalidJournal(
                        "tool events require schema version 2",
                    ));
                }
                let target = snapshot
                    .as_ref()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                if target.archived || target.active_turn.is_none() {
                    return Err(SessionError::InvalidJournal(
                        "tool result has no active turn",
                    ));
                }
                let payload: ToolCompletedPayload = decode_payload(envelope.payload)?;
                if target.active_turn != Some(payload.request_id) {
                    return Err(SessionError::InvalidJournal(
                        "tool result does not match active turn",
                    ));
                }
                validate_recorded_tool_call_id(&payload.call_id).map_err(|_| {
                    SessionError::InvalidJournal("tool result call identifier is invalid")
                })?;
                if !tool_state.pending.contains(&payload.call_id) {
                    return Err(SessionError::InvalidJournal(
                        "tool result has no pending request",
                    ));
                }
                validate_tool_outcome(payload.outcome, payload.code.as_deref())
                    .map_err(|_| SessionError::InvalidJournal("tool result outcome is invalid"))?;
                validate_tool_output(payload.output_bytes, &payload.output_sha256).map_err(
                    |_| SessionError::InvalidJournal("tool result output metadata is invalid"),
                )?;
                let tool = succeeded_tool_name(
                    &tool_requests,
                    payload.request_id,
                    &payload.call_id,
                    payload.outcome,
                );
                if tool == Some(ToolName::WebFetch.as_str()) {
                    web_content_fetched = true;
                }
                tool_state.pending.remove(&payload.call_id);
                tool_state.completed.insert(payload.call_id.clone());
                note_entry(&mut entries, seq, at, || {
                    TranscriptEntryKind::ToolCompleted {
                        request_id: payload.request_id,
                        call_id: payload.call_id.clone(),
                        outcome: payload.outcome,
                        code: payload.code.clone(),
                        output_bytes: payload.output_bytes,
                        output_sha256: payload.output_sha256.clone(),
                    }
                });
                tool_state.outputs.insert(
                    payload.call_id,
                    PendingToolOutput {
                        bytes: payload.output_bytes,
                        sha256: payload.output_sha256,
                        command_output: tool == Some(ToolName::Command.as_str()),
                    },
                );
            }
            "request.manifest" => {
                let target = snapshot
                    .as_ref()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                if target.active_turn.is_none() || target.archived {
                    return Err(SessionError::InvalidJournal("manifest has no active turn"));
                }
                let payload: ManifestPayload = decode_payload(envelope.payload)?;
                if target.active_turn != Some(payload.request_id) {
                    return Err(SessionError::InvalidJournal(
                        "manifest does not match active turn",
                    ));
                }
                validate_manifest(&payload.manifest, envelope.schema_version).map_err(|_| {
                    SessionError::InvalidJournal("request manifest exceeds event size limit")
                })?;
                note_entry(&mut entries, seq, at, || {
                    TranscriptEntryKind::RequestManifest {
                        request_id: payload.request_id,
                        model: payload.manifest.model.clone(),
                        prompt_version: payload.manifest.prompt_version.clone(),
                        tools: payload.manifest.tools.clone().unwrap_or_default(),
                    }
                });
            }
            "turn.completed" | "turn.failed" => {
                let target = snapshot
                    .as_mut()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                let payload: TurnFinishedPayload = decode_payload(envelope.payload)?;
                if target.active_turn != Some(payload.request_id) {
                    return Err(SessionError::InvalidJournal(
                        "turn completion does not match active turn",
                    ));
                }
                if envelope.event_type == "turn.failed" {
                    let code = payload
                        .code
                        .as_deref()
                        .ok_or(SessionError::InvalidJournal("failed turn has no code"))?;
                    if code.is_empty()
                        || code.len() > MAX_FAILURE_CODE_BYTES
                        || code.chars().any(char::is_control)
                    {
                        return Err(SessionError::InvalidJournal("failure code is invalid"));
                    }
                } else if payload.code.is_some() {
                    return Err(SessionError::InvalidJournal(
                        "completed turn has a failure code",
                    ));
                } else if !tool_state.pending.is_empty()
                    || tool_state.completed != tool_state.messaged
                    || !tool_state.outputs.is_empty()
                {
                    return Err(SessionError::InvalidJournal(
                        "completed turn has unresolved or unrecorded tool calls",
                    ));
                }
                recorded_usage.add(
                    parse_turn_tokens(payload.prompt_tokens.as_deref(), envelope.schema_version)?,
                    parse_turn_tokens(
                        payload.completion_tokens.as_deref(),
                        envelope.schema_version,
                    )?,
                );
                note_entry(&mut entries, seq, at, || {
                    if envelope.event_type == "turn.failed" {
                        TranscriptEntryKind::TurnFailed {
                            request_id: payload.request_id,
                            code: payload.code.clone().unwrap_or_default(),
                        }
                    } else {
                        TranscriptEntryKind::TurnCompleted {
                            request_id: payload.request_id,
                        }
                    }
                });
                target.active_turn = None;
                tool_state.clear();
            }
            "session.archived" => {
                let target = snapshot
                    .as_mut()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                let _: EmptyPayload = decode_payload(envelope.payload)?;
                if target.active_turn.is_some() {
                    return Err(SessionError::InvalidJournal("active session was archived"));
                }
                note_entry(&mut entries, seq, at, || {
                    TranscriptEntryKind::SessionArchived
                });
                target.archived = true;
                tool_state.clear();
            }
            "session.restored" => {
                let target = snapshot
                    .as_mut()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                let _: EmptyPayload = decode_payload(envelope.payload)?;
                note_entry(&mut entries, seq, at, || {
                    TranscriptEntryKind::SessionRestored
                });
                target.archived = false;
            }
            "review.started"
            | "review.context"
            | "review.draft_set"
            | "review.draft_deleted"
            | "review.closed" => {
                if envelope.schema_version < SCHEMA_VERSION {
                    return Err(SessionError::InvalidJournal(
                        "review events require schema version 3",
                    ));
                }
                let target = snapshot
                    .as_mut()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                ensure_not_archived(target)?;
                let event = review::decode_event(envelope.event_type.as_str(), envelope.payload)?;
                review::apply(target, &event).map_err(SessionError::InvalidJournal)?;
                note_entry(&mut entries, seq, at, || TranscriptEntryKind::Review {
                    event: event.entry(),
                });
            }
            "context.compacted" => {
                if envelope.schema_version < SCHEMA_VERSION {
                    return Err(SessionError::InvalidJournal(
                        "compaction events require schema version 3",
                    ));
                }
                let target = snapshot
                    .as_mut()
                    .ok_or(SessionError::InvalidJournal("event before start"))?;
                ensure_not_archived(target)?;
                if target.active_turn.is_some() {
                    return Err(SessionError::InvalidJournal(
                        "compaction event during an active turn",
                    ));
                }
                let record: CompactionRecord = decode_payload(envelope.payload)?;
                let prior = target
                    .compaction
                    .as_ref()
                    .map(|record| record.compacted_messages);
                validate_compaction(&record, &target.messages, prior)
                    .map_err(|_| SessionError::InvalidJournal("invalid compaction record"))?;
                note_entry(&mut entries, seq, at, || {
                    TranscriptEntryKind::ContextCompacted {
                        record: record.clone(),
                    }
                });
                recorded_usage.add(
                    record.prompt_tokens.map(u128::from),
                    record.completion_tokens.map(u128::from),
                );
                target.compaction = Some(record);
            }
            _ => return Err(SessionError::InvalidJournal("unknown event type")),
        }
        total_events = total_events
            .checked_add(1)
            .ok_or(SessionError::LimitReached)?;
        if total_events > MAX_EVENTS + 1 {
            return Err(SessionError::InvalidJournal(
                "journal exceeds 10,000 events",
            ));
        }
        expected_seq = expected_seq
            .checked_add(1)
            .ok_or(SessionError::LimitReached)?;
        updated_at = Some(at);
        if let Some(target) = snapshot.as_mut() {
            target.event_count =
                u64::try_from(total_events).map_err(|_| SessionError::LimitReached)?;
        }
    }
    let snapshot = snapshot.ok_or(SessionError::InvalidJournal(
        "missing session.started event",
    ))?;
    let (Some(created_at), Some(updated_at)) = (created_at, updated_at) else {
        return Err(SessionError::InvalidJournal(
            "missing session.started event",
        ));
    };
    Ok(Replayed {
        snapshot,
        recorded_usage,
        tool_state,
        tool_requests,
        web_content_fetched,
        created_at,
        updated_at,
    })
}

/// Return the name of a successful tool's matching request. Call identifiers
/// are unique only within a turn, so both identifiers must match.
fn succeeded_tool_name<'a>(
    requests: &'a [RecordedToolRequest],
    request_id: Uuid,
    call_id: &str,
    outcome: ToolOutcome,
) -> Option<&'a str> {
    if outcome != ToolOutcome::Succeeded {
        return None;
    }
    requests
        .iter()
        .rev()
        .find(|request| request.request_id == request_id && request.call_id == call_id)
        .map(|request| request.tool.as_str())
}

/// Reject transcript changes while replay says the session is archived.
fn ensure_not_archived(snapshot: &SessionSnapshot) -> Result<(), SessionError> {
    if snapshot.archived {
        Err(SessionError::InvalidJournal(
            "event mutates an archived session",
        ))
    } else {
        Ok(())
    }
}

/// Require parseable UTC metadata without using clocks to reorder events.
fn validate_timestamp(value: &str) -> Result<OffsetDateTime, SessionError> {
    let timestamp = OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|_| SessionError::InvalidJournal("timestamp is not RFC 3339"))?;
    if timestamp.offset().whole_seconds() != 0 {
        return Err(SessionError::InvalidJournal("timestamp is not UTC"));
    }
    Ok(timestamp)
}

/// Apply the selected event's typed schema and reject unsupported fields.
fn decode_payload<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T, SessionError> {
    serde_json::from_value(value)
        .map_err(|_| SessionError::InvalidJournal("event payload is invalid"))
}

/// Preserve storage error categories at the session journal boundary.
fn map_storage_error(error: StorageError) -> SessionError {
    match error {
        StorageError::Io(error) => SessionError::Io(error),
        StorageError::Invalid(reason) => SessionError::InvalidJournal(reason),
        StorageError::Busy => SessionError::Busy,
    }
}
#[cfg(test)]
mod tests {
    use super::{CompactionRecord, MessageRole, SessionError, SessionJournal, sha256_hex};
    use std::fs::{self, File};
    use std::io::{Read, Seek, SeekFrom};

    /// The journal refuses the call identifiers the action journal refuses.
    #[test]
    fn a_call_identifier_with_an_invisible_character_is_refused() {
        assert!(super::validate_tool_call_id("call-1").is_ok());
        for bad in ["a\u{200B}b", "a\u{202E}b", "\u{FEFF}", "a\nb", ""] {
            assert!(super::validate_tool_call_id(bad).is_err(), "{bad:?}");
        }
        // Replay keeps the earlier rule, so a journal that recorded such an
        // identifier before appends refused it still opens.
        assert!(super::validate_recorded_tool_call_id("a\u{200B}b").is_ok());
        assert!(super::validate_recorded_tool_call_id("a\nb").is_err());
    }

    #[test]
    fn create_with_workspace_id_preserves_metadata_across_sessions_and_reopen() {
        let temporary = tempfile::tempdir().expect("private temporary directory");
        let workspace = temporary.path().join("workspace");
        fs::create_dir(&workspace).expect("workspace directory");
        let workspace_id: crate::policy::WorkspaceId = uuid::Uuid::new_v4()
            .to_string()
            .parse()
            .expect("valid generated workspace identifier");
        let expected_id = *workspace_id.as_uuid();
        let data_root = temporary.path().join("app-data");
        let first = SessionJournal::create_with_workspace_id(
            &data_root,
            &workspace,
            "First metadata test",
            workspace_id,
        )
        .expect("create first journal with workspace metadata");
        let second = SessionJournal::create_with_workspace_id(
            &data_root,
            &workspace,
            "Second metadata test",
            workspace_id,
        )
        .expect("create second journal with workspace metadata");
        let paths = [first.path().to_path_buf(), second.path().to_path_buf()];
        assert_eq!(first.snapshot.workspace_id, expected_id);
        assert_eq!(second.snapshot.workspace_id, expected_id);
        drop(first);
        drop(second);

        for path in paths {
            let reopened = SessionJournal::open(&path).expect("reopen journal");
            assert_eq!(reopened.snapshot.workspace_id, expected_id);
            assert_eq!(reopened.snapshot.active_turn, None);
        }
    }
    #[test]
    fn append_failure_preserves_snapshot_and_poisons_future_mutations() {
        let temporary = tempfile::tempdir().expect("private temporary directory");
        let workspace = temporary.path().join("workspace");
        fs::create_dir(&workspace).expect("workspace directory");
        let mut journal = SessionJournal::create(
            &temporary.path().join("app-data"),
            &workspace,
            "Failure test",
        )
        .expect("create journal");
        let original_snapshot = journal.snapshot.clone();
        let mut original_bytes = Vec::new();
        journal
            .file
            .seek(SeekFrom::Start(0))
            .expect("seek in locked journal");
        journal
            .file
            .read_to_end(&mut original_bytes)
            .expect("read through locked handle");
        let path = journal.path().to_path_buf();

        // Replace the owned handle with a read-only one to force a write error.
        *journal.file = File::open(path).expect("read-only journal handle");
        assert!(matches!(
            journal.record_message(MessageRole::User, "not persisted"),
            Err(SessionError::Io(_))
        ));

        assert_eq!(journal.snapshot, original_snapshot);
        assert_eq!(
            fs::read(journal.path()).expect("journal remains unchanged"),
            original_bytes
        );
        assert!(matches!(journal.start_turn(), Err(SessionError::Poisoned)));
    }

    #[test]
    fn sync_failure_after_write_preserves_snapshot_and_poisons_writer() {
        let temporary = tempfile::tempdir().expect("private test directory");
        let mut journal = SessionJournal::create(
            &temporary.path().join("data"),
            temporary.path(),
            "sync failure",
        )
        .expect("journal");
        let snapshot = journal.snapshot.clone();
        let original_len = journal.file.metadata().expect("metadata").len();
        journal.fail_next_sync = true;
        assert!(matches!(
            journal.record_message(MessageRole::User, "written but uncertain"),
            Err(SessionError::Io(_))
        ));
        assert!(
            journal.file.metadata().expect("metadata").len() > original_len,
            "write must precede sync failure"
        );
        assert_eq!(journal.snapshot, snapshot);
        assert!(matches!(journal.start_turn(), Err(SessionError::Poisoned)));
    }

    #[test]
    fn active_turn_keeps_an_event_slot_and_bytes_for_termination() {
        for by_bytes in [false, true] {
            let temporary = tempfile::tempdir().expect("private test directory");
            let mut journal = SessionJournal::create(
                &temporary.path().join("data"),
                temporary.path(),
                "capacity",
            )
            .expect("journal");
            let initial_bytes = journal.bytes;
            let initial_count = journal.next_seq;
            if by_bytes {
                journal.bytes =
                    u64::try_from(super::MAX_JOURNAL_BYTES - super::TERMINAL_RESERVE_BYTES)
                        .expect("size");
            } else {
                journal.next_seq = u64::try_from(super::MAX_EVENTS - 1).expect("count");
            }
            let idle = journal.snapshot.clone();
            assert!(
                matches!(journal.start_turn(), Err(SessionError::LimitReached)),
                "starting must also reserve its terminal capacity"
            );
            assert_eq!(journal.snapshot, idle);
            journal.bytes = initial_bytes;
            journal.next_seq = initial_count;
            let request_id = journal.start_turn().expect("start turn");
            // Isolate accounting boundaries without thousands of sync operations.
            if by_bytes {
                journal.bytes =
                    u64::try_from(super::MAX_JOURNAL_BYTES - super::TERMINAL_RESERVE_BYTES)
                        .expect("size");
            } else {
                journal.next_seq = u64::try_from(super::MAX_EVENTS - 1).expect("count");
            }
            let before = journal.snapshot.clone();
            assert!(matches!(
                journal.record_message(MessageRole::Assistant, "no room"),
                Err(SessionError::LimitReached)
            ));
            assert_eq!(journal.snapshot, before);
            journal
                .fail_turn(request_id, "operator_interrupted")
                .expect("reserved terminal capacity");
            assert_eq!(journal.snapshot.active_turn, None);
        }
    }

    #[test]
    fn a_reply_splits_at_character_boundaries_into_parts_that_join_to_it() {
        // Three-byte characters put the 16 KiB mark inside one: 16,384 is not a multiple of 3.
        let reply = "\u{20ac}".repeat(10_000);
        let parts = super::reply_parts(&reply);
        assert_eq!(parts.len(), 2);
        assert!(
            parts
                .iter()
                .all(|part| part.len() <= super::MAX_MESSAGE_BYTES)
        );
        assert_eq!(parts[0].len(), 16_383, "the cut backs up to a boundary");
        assert_eq!(parts.concat(), reply);

        let exact = "a".repeat(super::MAX_MESSAGE_BYTES * 3);
        let parts = super::reply_parts(&exact);
        assert_eq!(parts.len(), 3, "an exact multiple makes no empty part");
        assert!(
            parts
                .iter()
                .all(|part| part.len() == super::MAX_MESSAGE_BYTES)
        );
        assert_eq!(super::reply_parts("short"), vec!["short"]);

        // A 2 MiB reply of three-byte characters needs 129 parts, not 128, because each part
        // ends on a boundary at 16,383 bytes.
        let wide = "\u{20ac}".repeat(super::MAX_REPLY_BYTES / 3);
        assert!(wide.len() <= super::MAX_REPLY_BYTES);
        assert_eq!(super::reply_parts(&wide).len(), 129);
    }

    #[test]
    fn a_long_reply_is_recorded_as_consecutive_parts_and_replays_whole() {
        let temporary = tempfile::tempdir().expect("private test directory");
        let mut journal =
            SessionJournal::create(&temporary.path().join("data"), temporary.path(), "long")
                .expect("journal");
        let request_id = journal.start_turn().expect("start turn");
        let reply = "\u{20ac}line\n".repeat(20_000);
        assert!(reply.len() > super::MAX_MESSAGE_BYTES * 6);
        journal
            .record_assistant_reply(&reply)
            .expect("record reply");
        journal.complete_turn(request_id).expect("complete turn");

        let recorded = &journal.snapshot().messages;
        assert!(recorded.len() > 1);
        assert!(
            recorded
                .iter()
                .all(|message| message.role == MessageRole::Assistant
                    && message.text.len() <= super::MAX_MESSAGE_BYTES)
        );
        let joined: String = recorded
            .iter()
            .map(|message| message.text.as_str())
            .collect();
        assert_eq!(joined, reply);

        let path = journal.path.clone();
        drop(journal);
        let reopened = SessionJournal::open(&path).expect("reopen");
        let replayed: String = reopened
            .snapshot()
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect();
        assert_eq!(replayed, reply);
        assert_eq!(reopened.snapshot().active_turn, None);
    }

    #[test]
    fn a_reply_of_one_message_is_recorded_exactly_as_record_message_does() {
        let temporary = tempfile::tempdir().expect("private test directory");
        let mut journal =
            SessionJournal::create(&temporary.path().join("data"), temporary.path(), "short")
                .expect("journal");
        let at_limit = "x".repeat(super::MAX_MESSAGE_BYTES);
        journal.record_assistant_reply(&at_limit).expect("at limit");
        journal.record_assistant_reply("").expect("empty reply");
        let messages = &journal.snapshot().messages;
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text, at_limit);
        assert_eq!(messages[1].text, "");
    }

    #[test]
    fn a_reply_at_the_stored_limit_is_recorded_and_one_byte_over_is_refused_unchanged() {
        let temporary = tempfile::tempdir().expect("private test directory");
        let mut journal =
            SessionJournal::create(&temporary.path().join("data"), temporary.path(), "huge")
                .expect("journal");
        journal.start_turn().expect("start turn");
        let before = journal.snapshot.clone();
        let size = journal.bytes;
        let reply = "x".repeat(super::MAX_REPLY_BYTES);
        // The journal is nearly empty, so a reply of exactly the limit fits as 128 parts.
        journal
            .record_assistant_reply(&reply)
            .expect("at the reply limit");
        assert_eq!(
            journal.snapshot().messages.len(),
            super::MAX_REPLY_BYTES / super::MAX_MESSAGE_BYTES
        );
        assert!(journal.bytes > size);

        let over = "x".repeat(super::MAX_REPLY_BYTES + 1);
        let mid = journal.snapshot.clone();
        assert!(matches!(
            journal.record_assistant_reply(&over),
            Err(SessionError::InvalidValue(_))
        ));
        assert_eq!(journal.snapshot, mid);
        assert_ne!(mid, before);
    }

    #[test]
    fn a_long_reply_that_does_not_fit_writes_no_part() {
        for by_bytes in [true, false] {
            let temporary = tempfile::tempdir().expect("private test directory");
            let mut journal =
                SessionJournal::create(&temporary.path().join("data"), temporary.path(), "no room")
                    .expect("journal");
            let request_id = journal.start_turn().expect("start turn");
            let reply = "y".repeat(super::MAX_MESSAGE_BYTES * 3 + 5);
            // Leave room for two parts but not for the third and the terminal record.
            if by_bytes {
                journal.bytes = u64::try_from(
                    super::MAX_JOURNAL_BYTES
                        - super::TERMINAL_RESERVE_BYTES
                        - super::MAX_MESSAGE_BYTES * 2,
                )
                .expect("size");
            } else {
                journal.next_seq = u64::try_from(super::MAX_EVENTS - 3).expect("count");
            }
            let file_len = journal.file.metadata().expect("metadata").len();
            let before = journal.snapshot.clone();
            assert!(matches!(
                journal.record_assistant_reply(&reply),
                Err(SessionError::LimitReached)
            ));
            assert_eq!(journal.snapshot, before, "no part was recorded");
            assert_eq!(
                journal.file.metadata().expect("metadata").len(),
                file_len,
                "no byte was written"
            );
            journal
                .fail_turn(request_id, "response_too_large")
                .expect("the reserved terminal record still fits");
        }
    }

    #[test]
    fn compaction_changes_active_context_but_keeps_the_journal() {
        let temporary = tempfile::tempdir().expect("private test directory");
        let mut journal = SessionJournal::create(
            &temporary.path().join("data"),
            temporary.path(),
            "compaction",
        )
        .expect("journal");
        journal
            .record_message(MessageRole::User, "first request")
            .expect("first user");
        journal
            .record_message(MessageRole::Assistant, "first reply")
            .expect("first assistant");
        journal
            .record_message(MessageRole::User, "latest request")
            .expect("latest user");
        journal
            .record_message(MessageRole::Assistant, "latest reply")
            .expect("latest assistant");
        let record = CompactionRecord {
            summary: "The user asked for the first task and received a reply.".into(),
            compacted_messages: 2,
            includes_tool_results: false,
            summary_sha256: sha256_hex(b"The user asked for the first task and received a reply."),
            model: "fixture".into(),
            prompt_tokens: Some(12),
            completion_tokens: Some(8),
        };
        journal
            .record_compaction(record.clone())
            .expect("record compaction");
        assert_eq!(journal.snapshot().messages.len(), 4);
        let active = journal.active_messages();
        assert_eq!(active.len(), 3, "summary plus two retained messages");
        assert_eq!(active[0].role, MessageRole::User);
        assert!(active[0].text.starts_with("Compacted earlier context"));
        assert_eq!(active[1].text, "latest request");
        assert_eq!(active[2].text, "latest reply");
        let path = journal.path.clone();
        drop(journal);
        let reopened = SessionJournal::open(&path).expect("reopen");
        assert_eq!(reopened.snapshot().compaction, Some(record));
        assert_eq!(reopened.snapshot().messages.len(), 4);
        assert_eq!(reopened.active_messages().len(), 3);
    }

    #[test]
    fn compaction_requires_an_idle_session_and_a_forward_boundary() {
        let temporary = tempfile::tempdir().expect("private test directory");
        let mut journal = SessionJournal::create(
            &temporary.path().join("data"),
            temporary.path(),
            "compaction",
        )
        .expect("journal");
        journal
            .record_message(MessageRole::User, "request")
            .expect("user");
        let request_id = journal.start_turn().expect("turn");
        let record = CompactionRecord {
            summary: "summary".into(),
            compacted_messages: 1,
            includes_tool_results: false,
            summary_sha256: sha256_hex(b"summary"),
            model: "fixture".into(),
            prompt_tokens: None,
            completion_tokens: None,
        };
        assert!(matches!(
            journal.record_compaction(record.clone()),
            Err(SessionError::InvalidValue(_))
        ));
        journal
            .fail_turn(request_id, "operator_interrupted")
            .expect("finish turn");
        journal
            .record_compaction(record.clone())
            .expect("first compaction");
        assert!(matches!(
            journal.record_compaction(record),
            Err(SessionError::InvalidValue(_))
        ));
    }

    #[test]
    fn compaction_refuses_a_stale_digest_and_a_boundary_inside_an_exchange() {
        let temporary = tempfile::tempdir().expect("private test directory");
        let mut journal = SessionJournal::create(
            &temporary.path().join("data"),
            temporary.path(),
            "compaction",
        )
        .expect("journal");
        for (role, text) in [
            (MessageRole::User, "first request"),
            (MessageRole::Assistant, "first reply"),
            (MessageRole::User, "latest request"),
        ] {
            journal.record_message(role, text).expect("message");
        }
        let valid = CompactionRecord {
            summary: "summary".into(),
            compacted_messages: 2,
            includes_tool_results: false,
            summary_sha256: sha256_hex(b"summary"),
            model: "fixture".into(),
            prompt_tokens: None,
            completion_tokens: None,
        };
        let stale_digest = CompactionRecord {
            summary: "edited summary".into(),
            ..valid.clone()
        };
        assert!(matches!(
            journal.record_compaction(stale_digest),
            Err(SessionError::InvalidValue(_))
        ));
        let inside_exchange = CompactionRecord {
            compacted_messages: 1,
            ..valid.clone()
        };
        assert!(matches!(
            journal.record_compaction(inside_exchange),
            Err(SessionError::InvalidValue(_))
        ));
        journal.record_compaction(valid).expect("valid compaction");
    }
}
