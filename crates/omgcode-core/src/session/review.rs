//! Review events of a session journal (ADR-0144,
//! [`docs/reviews.md`](../../../../docs/reviews.md) "Journal").
//!
//! A review session records what it reviews (`review.started`), the PR context
//! message it was given (`review.context`), the comments drafted for the
//! operator (`review.draft_set`, `review.draft_deleted`), and that the review
//! closed (`review.closed`). Replay validates each event against the state the
//! earlier ones built, so a hand-edited journal cannot add a draft past the
//! limits, change a draft that the operator owns, or run a turn after the
//! review closed. Every text is untrusted: a draft body comes from the model,
//! which read untrusted pull request content. The events grant nothing, and
//! posting is a later increment.
//!
//! One function, [`apply`], validates an event and changes the state, so the
//! writer and replay cannot disagree.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{
    MessageRole, RecordedMessage, SessionError, SessionJournal, SessionSnapshot, decode_payload,
    sha256_hex,
};
use crate::control::ReviewCloseReason;
use crate::review_host::ReviewHostKind;

/// The longest PR context message, in bytes (`docs/reviews.md`).
pub const MAX_REVIEW_CONTEXT_BYTES: usize = 16 * 1024;
/// The most drafts a review holds, the summary included.
pub const MAX_DRAFTS: usize = 100;
/// The longest draft body, in bytes.
pub const MAX_DRAFT_BODY_BYTES: usize = 8 * 1024;
const MAX_TEXT_FIELD_BYTES: usize = 1024;
const MAX_PATH_BYTES: usize = 4096;
const MAX_FILE_COUNT: u32 = 1000;
const COMMIT_HEX_LENGTHS: [usize; 2] = [40, 64];

/// The outcomes that leave a changed file without stored content, which the
/// manifest counts and `review.started` records.
pub const INCOMPLETE_OUTCOMES: [&str; 8] = [
    "too_large",
    "binary",
    "unportable_path",
    "link",
    "submodule",
    "lfs",
    "budget_exhausted",
    "fetch_failed",
];

/// The host record a review is bound to. Bound by identifier, never by name.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewHostRef {
    /// The review host record's immutable identifier.
    pub id: Uuid,
    /// The host's name when the review started.
    pub name: String,
    /// The host's kind.
    pub kind: ReviewHostKind,
    /// The REST origin the review's requests and token go to.
    pub rest_origin: String,
}

/// `review.started`: what the review reviews.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewStarted {
    /// The review identifier, which is also the session's workspace identifier.
    pub review_id: Uuid,
    /// The host the review is bound to.
    pub host: ReviewHostRef,
    /// The repository the pull request targets.
    pub target_repository: String,
    /// The repository the head commit is read from (a fork when it differs).
    pub source_repository: String,
    /// The pull request number.
    pub pull_request: u64,
    /// The commit the host's own diff compares the head with.
    pub base_commit: String,
    /// The head commit, to which the review is fixed.
    pub head_commit: String,
    /// The changed files stored in `pr/files.txt`.
    pub changed_files: u32,
    /// The total the host reported, when it reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_files: Option<u32>,
    /// Whether more than 1,000 files changed and only the first were kept.
    pub partial: bool,
    /// Changed files without stored content, by outcome name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub incomplete: BTreeMap<String, u32>,
    /// The SHA-256 of `review.json`.
    pub manifest_sha256: String,
}

impl ReviewStarted {
    /// Check the fields a hand-edited journal could change.
    fn validate(&self) -> Result<(), &'static str> {
        let commit_ok = |commit: &str| {
            COMMIT_HEX_LENGTHS.contains(&commit.len())
                && commit
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        if self.review_id.is_nil()
            || self.host.id.is_nil()
            || !text_ok(&self.host.name, 32)
            || !text_ok(&self.host.rest_origin, 512)
            || !text_ok(&self.target_repository, MAX_TEXT_FIELD_BYTES)
            || !text_ok(&self.source_repository, MAX_TEXT_FIELD_BYTES)
            || self.pull_request == 0
            || !commit_ok(&self.base_commit)
            || !commit_ok(&self.head_commit)
            || self.changed_files > MAX_FILE_COUNT
            || self
                .total_files
                .is_some_and(|total| total < self.changed_files)
            || (self.partial
                && self
                    .total_files
                    .is_some_and(|total| total <= self.changed_files))
            || !is_sha256(&self.manifest_sha256)
        {
            return Err("review.started has an invalid field");
        }
        let mut incomplete_files = 0_u32;
        for (outcome, count) in &self.incomplete {
            if !INCOMPLETE_OUTCOMES.contains(&outcome.as_str()) || *count == 0 {
                return Err("review.started names an unknown outcome");
            }
            incomplete_files = incomplete_files.saturating_add(*count);
        }
        // A file can be left without content for both of its versions, so the
        // counts name files, not versions, and cannot exceed the changed files.
        if incomplete_files > self.changed_files {
            return Err("review.started counts more incomplete files than changed files");
        }
        Ok(())
    }
}

/// `review.context` payload: the PR context message as it was given to the
/// model, with its digest.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewContext {
    /// The labelled, untrusted context text, at most 16 KiB.
    pub text: String,
    /// The SHA-256 of `text`.
    pub sha256: String,
    /// Whether every changed file's line fit in the message.
    pub complete: bool,
}

/// Who wrote a draft revision.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftAuthor {
    /// The model, through `review_draft_comment`.
    Model,
    /// The operator, in the Drafts tab.
    Operator,
}

/// A draft's kind.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftKind {
    /// The review's one summary comment.
    Summary,
    /// A comment on one line or a range of lines of a changed file.
    Inline,
}

/// Which version of a file an inline draft's lines are numbered in.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftSide {
    /// The head version, at the file's `new_path`.
    Head,
    /// The base version, at the file's `old_path`.
    Base,
}

/// `review.draft_set`: one revision of one draft.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DraftSet {
    /// The draft's identifier.
    pub draft_id: Uuid,
    /// The draft's revision, 1 for a new draft and one more for each change.
    pub revision: u64,
    /// Who wrote this revision.
    pub author: DraftAuthor,
    /// Summary or inline.
    pub kind: DraftKind,
    /// The changed file's review path. Inline drafts only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The side the lines are numbered in. Inline drafts only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<DraftSide>,
    /// The last (or only) line. Inline drafts only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The first line of a range, in the same hunk. Inline drafts only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    /// The comment text: 1 byte to 8 KiB, untrusted.
    pub body: String,
}

/// `review.draft_deleted`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DraftDeleted {
    /// The deleted draft's identifier.
    pub draft_id: Uuid,
    /// One more than the draft's last revision.
    pub revision: u64,
    /// Who deleted it.
    pub author: DraftAuthor,
}

/// `review.closed`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewClosed {
    /// Why the review closed.
    pub reason: ReviewCloseReason,
    /// Whether the review folder was deleted when this was recorded.
    pub folder_deleted: bool,
}

/// What `context` recorded about the PR context message.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContextRecord {
    /// The SHA-256 of the message.
    pub sha256: String,
    /// Whether every changed file's line fit.
    pub complete: bool,
}

/// The review state replay derives from the review events.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewState {
    /// The `review.started` record.
    pub started: ReviewStarted,
    /// The recorded context message, once it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextRecord>,
    /// The current drafts, in the order they were first set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drafts: Vec<DraftSet>,
    /// How many draft events the journal holds. The Drafts tab and a post name
    /// the set of drafts by this number.
    pub drafts_revision: u64,
    /// The closing record, once the review closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<ReviewClosed>,
}

/// A transcript entry for a review event.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "review_event", rename_all = "snake_case")]
pub enum ReviewEntry {
    /// The review started.
    Started {
        /// What it reviews.
        started: ReviewStarted,
    },
    /// The PR context message.
    Context {
        /// The labelled, untrusted text.
        text: String,
        /// The text's digest.
        sha256: String,
        /// Whether every changed file's line fit.
        complete: bool,
    },
    /// A draft was added or changed.
    DraftSet {
        /// The new revision.
        draft: DraftSet,
    },
    /// A draft was deleted.
    DraftDeleted {
        /// The deletion.
        deleted: DraftDeleted,
    },
    /// The review closed.
    Closed {
        /// The closing record.
        closed: ReviewClosed,
    },
}

/// One decoded review event.
#[derive(Clone, Debug)]
pub(super) enum ReviewEvent {
    Started(ReviewStarted),
    Context(ReviewContext),
    DraftSet(DraftSet),
    DraftDeleted(DraftDeleted),
    Closed(ReviewClosed),
}

impl ReviewEvent {
    /// The journal's `event_type` for this event.
    pub(super) const fn event_type(&self) -> &'static str {
        match self {
            Self::Started(_) => "review.started",
            Self::Context(_) => "review.context",
            Self::DraftSet(_) => "review.draft_set",
            Self::DraftDeleted(_) => "review.draft_deleted",
            Self::Closed(_) => "review.closed",
        }
    }

    /// The transcript entry the event becomes.
    pub(super) fn entry(&self) -> ReviewEntry {
        match self {
            Self::Started(started) => ReviewEntry::Started {
                started: started.clone(),
            },
            Self::Context(context) => ReviewEntry::Context {
                text: context.text.clone(),
                sha256: context.sha256.clone(),
                complete: context.complete,
            },
            Self::DraftSet(draft) => ReviewEntry::DraftSet {
                draft: draft.clone(),
            },
            Self::DraftDeleted(deleted) => ReviewEntry::DraftDeleted {
                deleted: deleted.clone(),
            },
            Self::Closed(closed) => ReviewEntry::Closed { closed: *closed },
        }
    }
}

/// Decode the payload of one `review.*` event.
pub(super) fn decode_event(event_type: &str, payload: Value) -> Result<ReviewEvent, SessionError> {
    Ok(match event_type {
        "review.started" => ReviewEvent::Started(decode_payload(payload)?),
        "review.context" => ReviewEvent::Context(decode_payload(payload)?),
        "review.draft_set" => ReviewEvent::DraftSet(decode_payload(payload)?),
        "review.draft_deleted" => ReviewEvent::DraftDeleted(decode_payload(payload)?),
        "review.closed" => ReviewEvent::Closed(decode_payload(payload)?),
        _ => return Err(SessionError::InvalidJournal("unknown event type")),
    })
}

/// Refuse an event that would start work in a closed review.
pub(super) fn ensure_open(snapshot: &SessionSnapshot) -> Result<(), SessionError> {
    if snapshot
        .review
        .as_ref()
        .is_some_and(|state| state.closed.is_some())
    {
        Err(SessionError::InvalidJournal(
            "a closed review cannot start a turn or take a message",
        ))
    } else {
        Ok(())
    }
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Non-empty text without control characters, within a byte limit.
fn text_ok(text: &str, limit: usize) -> bool {
    !text.is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
}

/// Whether `character` is a bidirectional embedding, override, or isolate
/// (U+202A to U+202E, U+2066 to U+2069): it reorders the text around it, so a
/// body that holds one can show an operator a comment that differs from the
/// one stored, or posted.
const fn is_bidi_control(character: char) -> bool {
    matches!(character as u32, 0x202A..=0x202E | 0x2066..=0x2069)
}

/// A draft body or context: control characters other than tab and line feed
/// are refused. The context is built by core from escaped text, so it needs
/// no more; a body comes from the model.
fn body_chars_ok(text: &str) -> bool {
    text.chars()
        .all(|character| character == '\t' || character == '\n' || !character.is_control())
}

/// Whether a draft body is acceptable: 1 byte to 8 KiB, tab and line feed the
/// only control characters, and no bidirectional embedding, override, or
/// isolate.
#[must_use]
pub fn draft_body_ok(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_DRAFT_BODY_BYTES
        && body_chars_ok(text)
        && !text.chars().any(is_bidi_control)
}

/// A body as a model sends it, with each carriage return and line feed pair
/// turned into one line feed, the line ending a recorded body has. A carriage
/// return on its own stays and makes [`draft_body_ok`] refuse the body.
#[must_use]
pub fn normalize_draft_body(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// Validate `event` against the state in `snapshot`, then apply it. Nothing
/// changes when it returns an error.
pub(super) fn apply(
    snapshot: &mut SessionSnapshot,
    event: &ReviewEvent,
) -> Result<(), &'static str> {
    if let ReviewEvent::Started(started) = event {
        if snapshot.review.is_some()
            || started.review_id != snapshot.workspace_id
            || !snapshot.messages.is_empty()
            || snapshot.active_turn.is_some()
        {
            return Err("review.started is not the review's first event");
        }
        started.validate()?;
        snapshot.review = Some(ReviewState {
            started: started.clone(),
            context: None,
            drafts: Vec::new(),
            drafts_revision: 0,
            closed: None,
        });
        return Ok(());
    }
    let active_turn = snapshot.active_turn.is_some();
    let Some(state) = snapshot.review.as_mut() else {
        return Err("a review event precedes review.started");
    };
    if state.closed.is_some() {
        return Err("a review event follows review.closed");
    }
    match event {
        // Handled before the state is borrowed; a second one is refused there.
        ReviewEvent::Started(_) => return Err("review.started is not the review's first event"),
        ReviewEvent::Context(context) => {
            if state.context.is_some()
                || active_turn
                || !snapshot.messages.is_empty()
                || context.text.is_empty()
                || context.text.len() > MAX_REVIEW_CONTEXT_BYTES
                || !body_chars_ok(&context.text)
                || !is_sha256(&context.sha256)
                || sha256_hex(context.text.as_bytes()) != context.sha256
            {
                return Err("review.context is invalid or not first");
            }
            state.context = Some(ContextRecord {
                sha256: context.sha256.clone(),
                complete: context.complete,
            });
            snapshot.messages.push(RecordedMessage {
                role: MessageRole::User,
                text: context.text.clone(),
                call_id: None,
                command_output: false,
            });
        }
        ReviewEvent::DraftSet(draft) => {
            validate_draft_shape(draft)?;
            let existing = state
                .drafts
                .iter()
                .position(|held| held.draft_id == draft.draft_id);
            match existing {
                None => {
                    if draft.revision != 1
                        || state.drafts.len() >= MAX_DRAFTS
                        || (draft.kind == DraftKind::Summary
                            && state
                                .drafts
                                .iter()
                                .any(|held| held.kind == DraftKind::Summary))
                    {
                        return Err("review.draft_set is not a new draft within the limits");
                    }
                    state.drafts.push(draft.clone());
                }
                Some(index) => {
                    let held = state.drafts.get(index).ok_or("draft index")?;
                    if draft.revision != held.revision.saturating_add(1)
                        || draft.kind != held.kind
                        || !may_change(draft.author, held.author)
                    {
                        return Err("review.draft_set does not follow the draft's revision");
                    }
                    state.drafts[index] = draft.clone();
                }
            }
            state.drafts_revision = state.drafts_revision.saturating_add(1);
        }
        ReviewEvent::DraftDeleted(deleted) => {
            let index = state
                .drafts
                .iter()
                .position(|held| held.draft_id == deleted.draft_id)
                .ok_or("review.draft_deleted names an unknown draft")?;
            let held = state.drafts.get(index).ok_or("draft index")?;
            if deleted.revision != held.revision.saturating_add(1)
                || !may_change(deleted.author, held.author)
            {
                return Err("review.draft_deleted does not follow the draft's revision");
            }
            state.drafts.remove(index);
            state.drafts_revision = state.drafts_revision.saturating_add(1);
        }
        ReviewEvent::Closed(closed) => {
            if active_turn {
                return Err("review.closed during an active turn");
            }
            state.closed = Some(*closed);
        }
    }
    Ok(())
}

/// The model may change a draft only while the model wrote its latest
/// revision, so it never overwrites or deletes what the operator edited.
fn may_change(author: DraftAuthor, held: DraftAuthor) -> bool {
    author == DraftAuthor::Operator || held == DraftAuthor::Model
}

fn validate_draft_shape(draft: &DraftSet) -> Result<(), &'static str> {
    if draft.draft_id.is_nil() || draft.revision == 0 || !draft_body_ok(&draft.body) {
        return Err("review.draft_set has an invalid draft or body");
    }
    match draft.kind {
        DraftKind::Summary => {
            if draft.path.is_some()
                || draft.side.is_some()
                || draft.line.is_some()
                || draft.start_line.is_some()
            {
                return Err("a summary draft names no path or line");
            }
        }
        DraftKind::Inline => {
            let line = draft.line.ok_or("an inline draft needs a line")?;
            let path = draft
                .path
                .as_deref()
                .ok_or("an inline draft needs a path")?;
            if !text_ok(path, MAX_PATH_BYTES)
                || draft.side.is_none()
                || line == 0
                || draft
                    .start_line
                    .is_some_and(|start| start == 0 || start > line)
            {
                return Err("an inline draft has an invalid path or line");
            }
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct ContextPayload<'a> {
    text: &'a str,
    sha256: &'a str,
    complete: bool,
}

impl SessionJournal {
    /// The review state, when this session is a review.
    #[must_use]
    pub fn review(&self) -> Option<&ReviewState> {
        self.snapshot.review.as_ref()
    }

    /// Record `review.started`. It must be the session's first event after
    /// `session.started`, and the review identifier must equal the session's
    /// workspace identifier.
    ///
    /// # Errors
    ///
    /// [`SessionError::InvalidValue`] for a field or state the replay rules
    /// refuse, or the journal's own write errors.
    pub fn record_review_started(&mut self, started: ReviewStarted) -> Result<(), SessionError> {
        self.record_review_event(&ReviewEvent::Started(started))
    }

    /// Record the PR context message as the session's first message. `text` is
    /// the complete labelled message and must fit 16 KiB.
    ///
    /// # Errors
    ///
    /// As [`Self::record_review_started`].
    pub fn record_review_context(
        &mut self,
        text: &str,
        complete: bool,
    ) -> Result<(), SessionError> {
        self.record_review_event(&ReviewEvent::Context(ReviewContext {
            text: text.to_owned(),
            sha256: sha256_hex(text.as_bytes()),
            complete,
        }))
    }

    /// Record one revision of a draft and return the drafts revision.
    ///
    /// # Errors
    ///
    /// As [`Self::record_review_started`].
    pub fn record_review_draft(&mut self, draft: DraftSet) -> Result<u64, SessionError> {
        self.record_review_event(&ReviewEvent::DraftSet(draft))?;
        Ok(self.drafts_revision())
    }

    /// Record the deletion of a draft and return the drafts revision.
    ///
    /// # Errors
    ///
    /// As [`Self::record_review_started`].
    pub fn record_review_draft_deleted(
        &mut self,
        deleted: DraftDeleted,
    ) -> Result<u64, SessionError> {
        self.record_review_event(&ReviewEvent::DraftDeleted(deleted))?;
        Ok(self.drafts_revision())
    }

    /// Record that the review closed. The session keeps its history, but no
    /// later turn, message, or draft is accepted.
    ///
    /// # Errors
    ///
    /// As [`Self::record_review_started`]; also while a turn is active.
    pub fn record_review_closed(
        &mut self,
        reason: ReviewCloseReason,
        folder_deleted: bool,
    ) -> Result<(), SessionError> {
        self.record_review_event(&ReviewEvent::Closed(ReviewClosed {
            reason,
            folder_deleted,
        }))
    }

    fn drafts_revision(&self) -> u64 {
        self.snapshot
            .review
            .as_ref()
            .map_or(0, |state| state.drafts_revision)
    }

    /// Validate the event against a copy of the state, append it, and only
    /// then keep the new state.
    fn record_review_event(&mut self, event: &ReviewEvent) -> Result<(), SessionError> {
        self.ensure_mutable()?;
        if self.snapshot.archived {
            return Err(SessionError::InvalidValue(
                "archived sessions cannot be changed",
            ));
        }
        let mut next = self.snapshot.clone();
        apply(&mut next, event).map_err(SessionError::InvalidValue)?;
        let bytes = match event {
            ReviewEvent::Started(started) => self.append(event.event_type(), started)?,
            ReviewEvent::Context(context) => self.append(
                event.event_type(),
                &ContextPayload {
                    text: &context.text,
                    sha256: &context.sha256,
                    complete: context.complete,
                },
            )?,
            ReviewEvent::DraftSet(draft) => self.append(event.event_type(), draft)?,
            ReviewEvent::DraftDeleted(deleted) => self.append(event.event_type(), deleted)?,
            ReviewEvent::Closed(closed) => self.append(event.event_type(), closed)?,
        };
        self.snapshot = next;
        self.commit_accounting(bytes)
    }
}
