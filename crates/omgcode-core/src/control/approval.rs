//! Trusted per-call approval records.
//!
//! An approval binds a future model-tool call to a session, workspace,
//! operation, exact request digest, and the settings revision in force when it
//! was requested. It stores no argument text. It is single-use and expires.
//! The `workspace_run_command` and `workspace_edit_file` model tools consume
//! records through [`ControlStore::consume_approval`], which every
//! host-changing model tool must call before its operation. A `file_write`
//! approval also records the operator's acknowledgement that other writers are
//! stopped, and consumption refuses one without it. See
//! `docs/agent-instructions.md`, ADR-0039, ADR-0040, and ADR-0043.
//!
//! Records live in their own rotating journal beside the settings log
//! (ADR-0140, [`journal`]). Approval events that earlier builds wrote to the
//! settings log still replay there, as history that cannot be listed,
//! decided, or consumed.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::web_hosts::ReviewedHost;
use super::{Action, ControlError, ControlSnapshot, ControlStore, valid_uuid};
use crate::policy::WorkspaceId;

mod journal;

use journal::ApprovalEvent;
pub(super) use journal::{ApprovalJournal, DEFAULT_LIMITS, Limits};

/// Most approval records a settings log written before ADR-0140 can hold.
const MAX_LEGACY_APPROVALS: usize = 256;
/// Most undecided approvals at once.
pub const MAX_PENDING_APPROVALS: usize = 64;
/// Shortest accepted approval lifetime.
pub const MIN_APPROVAL_TTL_SECS: u64 = 60;
/// Longest accepted approval lifetime.
pub const MAX_APPROVAL_TTL_SECS: u64 = 60 * 60;
/// Longest approval summary, in bytes.
pub const MAX_APPROVAL_SUMMARY_BYTES: usize = 256;

/// The model-tool operation an approval covers.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOperation {
    /// Start a confined command.
    Command,
    /// Replace or create a workspace file.
    FileWrite,
    /// Read one workspace file or list one directory under a `prompt` read
    /// preference (ADR-0063). Older readers refuse the spelling.
    FileRead,
    /// Perform a Git operation with remote access.
    GitPush,
    /// Stage, unstage, commit, or create or delete a branch with the model
    /// `workspace_git_write` tool (ADR-0134). The digest binds the arguments
    /// and the state its prepare step found. No writers-stopped
    /// acknowledgement applies. Older readers refuse the spelling.
    GitWrite,
    /// Fetch one URL for the model `web_fetch` tool (ADR-0098). The digest
    /// binds the exact URL, offset, and size. No writers-stopped
    /// acknowledgement applies.
    Network,
    /// Save one memory a model proposed with `memory_propose` (ADR-0169).
    /// The digest binds the scope and the exact text. Every proposal needs
    /// one; no writers-stopped acknowledgement applies. Older readers refuse
    /// the spelling.
    Memory,
}

impl ApprovalOperation {
    /// The stored spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::FileWrite => "file_write",
            Self::FileRead => "file_read",
            Self::GitPush => "git_push",
            Self::GitWrite => "git_write",
            Self::Network => "network",
            Self::Memory => "memory",
        }
    }

    /// Parse a stored or command-line spelling, case-insensitively.
    pub fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "command" => Some(Self::Command),
            "file_write" | "file-write" => Some(Self::FileWrite),
            "file_read" | "file-read" => Some(Self::FileRead),
            "git_push" | "git-push" => Some(Self::GitPush),
            "git_write" | "git-write" => Some(Self::GitWrite),
            "network" => Some(Self::Network),
            "memory" => Some(Self::Memory),
            _ => None,
        }
    }
}

/// The operator's decision.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approved,
    Denied,
}

/// The current state of one approval, computed with the current time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Approved,
    Denied,
    Consumed,
    Expired,
}

/// A requested approval, before a decision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRequest {
    id: Uuid,
    session_id: Uuid,
    #[serde(deserialize_with = "super::deserialize_workspace_id")]
    workspace_id: WorkspaceId,
    operation: ApprovalOperation,
    request_sha256: String,
    summary: String,
    settings_revision: u64,
    created_unix: u64,
    expires_unix: u64,
}

/// An internal approval record: the request plus its decision and use.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub(super) struct ApprovalRecord {
    request: ApprovalRequest,
    decision: Option<ApprovalDecision>,
    /// Whether the approving decision acknowledged that writers are stopped.
    #[serde(default)]
    writers_stopped: bool,
    consumed: bool,
}

/// An operator-facing approval view.
#[derive(Clone, Debug, Serialize)]
pub struct ApprovalStatus {
    pub id: Uuid,
    pub session_id: Uuid,
    pub workspace_id: WorkspaceId,
    pub operation: ApprovalOperation,
    pub request_sha256: String,
    pub summary: String,
    pub settings_revision: u64,
    pub created_unix: u64,
    pub expires_unix: u64,
    pub state: ApprovalState,
    /// Whether the approval acknowledged that other writers are stopped. Only
    /// a `file_write` approval can carry it, and only it requires it.
    pub writers_stopped: bool,
}

/// An operator's approval request, before validation.
#[derive(Clone, Debug)]
pub struct ApprovalDeclaration {
    pub session_id: Uuid,
    pub workspace_id: WorkspaceId,
    pub operation: ApprovalOperation,
    pub request_sha256: String,
    pub summary: String,
    pub ttl_secs: u64,
}

/// The exact request a consumer must match.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalBinding {
    pub session_id: Uuid,
    pub workspace_id: WorkspaceId,
    pub operation: ApprovalOperation,
    pub request_sha256: String,
}

/// The current Unix time in seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl ControlStore {
    /// The approval journal, opened at the first approval call of this hold
    /// of the settings store and kept until the store is dropped.
    ///
    /// The open is serialised, so two readers sharing this store never open
    /// the journal twice and find its lock busy. A failed open is retried by
    /// the next call.
    fn approval_journal(&self) -> Result<&ApprovalJournal, ControlError> {
        if let Some(journal) = self.approvals.get() {
            return Ok(journal);
        }
        // The guard protects no data, so a poisoned lock is still usable.
        let _opening = self
            .approvals_opening
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(journal) = self.approvals.get() {
            return Ok(journal);
        }
        let journal = self.open_approval_journal()?;
        Ok(self.approvals.get_or_init(|| journal))
    }

    fn approval_journal_mut(&mut self) -> Result<&mut ApprovalJournal, ControlError> {
        self.ensure_healthy()?;
        if self.approvals.get().is_none() {
            self.approvals = OnceLock::from(self.open_approval_journal()?);
        }
        self.approvals
            .get_mut()
            .ok_or(ControlError::ApprovalJournal("the journal is not open"))
    }

    /// Open the journal in this store's checked data folder. The settings
    /// store is held, which gives the lock order: settings, then approvals.
    fn open_approval_journal(&self) -> Result<ApprovalJournal, ControlError> {
        let (directory, store_id) = self.file_audit_context()?;
        ApprovalJournal::open(&directory, store_id, self.approval_limits())
    }

    /// Record a pending approval. This preserves the settings revision.
    pub fn request_approval(
        &mut self,
        declaration: &ApprovalDeclaration,
        now_unix: u64,
    ) -> Result<ApprovalStatus, ControlError> {
        if !valid_uuid(declaration.session_id) {
            return Err(ControlError::ApprovalRefused(
                "the session identifier must be a version 4 UUID",
            ));
        }
        if self.workspace(declaration.workspace_id).is_none() {
            return Err(ControlError::UnknownWorkspace);
        }
        if !valid_digest(&declaration.request_sha256) {
            return Err(ControlError::ApprovalRefused(
                "the request digest must be 64 lowercase hexadecimal characters",
            ));
        }
        if declaration.summary.is_empty()
            || declaration.summary.len() > MAX_APPROVAL_SUMMARY_BYTES
            || declaration.summary.contains('\0')
            || declaration.summary.chars().any(char::is_control)
        {
            return Err(ControlError::ApprovalRefused(
                "the summary must be 1 to 256 bytes without NUL or control characters",
            ));
        }
        if !(MIN_APPROVAL_TTL_SECS..=MAX_APPROVAL_TTL_SECS).contains(&declaration.ttl_secs) {
            return Err(ControlError::ApprovalRefused(
                "the approval lifetime must be 60 to 3600 seconds",
            ));
        }
        let settings_revision = self.revision();
        let journal = self.approval_journal_mut()?;
        if journal
            .records()
            .filter(|record| pending_at(record, now_unix))
            .count()
            >= MAX_PENDING_APPROVALS
        {
            return Err(ControlError::ApprovalRefused(
                "too many undecided approvals are pending",
            ));
        }
        let request = ApprovalRequest {
            id: Uuid::new_v4(),
            session_id: declaration.session_id,
            workspace_id: declaration.workspace_id,
            operation: declaration.operation,
            request_sha256: declaration.request_sha256.clone(),
            summary: declaration.summary.clone(),
            settings_revision,
            created_unix: now_unix,
            expires_unix: now_unix.saturating_add(declaration.ttl_secs),
        };
        validate_request(&request)?;
        journal.append(
            ApprovalEvent::Requested {
                request: request.clone(),
            },
            now_unix,
        )?;
        Ok(status_for(
            &ApprovalRecord {
                request,
                decision: None,
                writers_stopped: false,
                consumed: false,
            },
            now_unix,
        ))
    }

    /// Approve or deny one pending approval. This preserves the settings
    /// revision.
    ///
    /// Approving a `file_write` record is refused here: it needs the
    /// operator's writers-stopped acknowledgement through
    /// [`Self::approve_with_writers_stopped`]. Denial needs no acknowledgement.
    pub fn decide_approval(
        &mut self,
        approval_id: Uuid,
        approved: bool,
        now_unix: u64,
    ) -> Result<(), ControlError> {
        let record = self.decidable_record(approval_id, now_unix)?;
        if approved {
            self.check_settings_unchanged(record)?;
        }
        if approved && record.request.operation == ApprovalOperation::FileWrite {
            return Err(ControlError::ApprovalRefused(
                "approving a file_write request requires the writers-stopped acknowledgement",
            ));
        }
        self.approval_journal_mut()?.append(
            ApprovalEvent::Decided {
                approval_id,
                decision: if approved {
                    ApprovalDecision::Approved
                } else {
                    ApprovalDecision::Denied
                },
                writers_stopped: false,
            },
            now_unix,
        )
    }

    /// Approve one pending `file_write` record and record the operator's
    /// acknowledgement that every other writer to the target is stopped.
    ///
    /// The acknowledgement is an operating assumption, not enforced isolation:
    /// the checkpointed apply cannot detect a concurrent writer. Other
    /// operations refuse it. This preserves the settings revision.
    pub fn approve_with_writers_stopped(
        &mut self,
        approval_id: Uuid,
        now_unix: u64,
    ) -> Result<(), ControlError> {
        let record = self.decidable_record(approval_id, now_unix)?;
        self.check_settings_unchanged(record)?;
        if record.request.operation != ApprovalOperation::FileWrite {
            return Err(ControlError::ApprovalRefused(
                "the writers-stopped acknowledgement applies only to file_write requests",
            ));
        }
        self.approval_journal_mut()?.append(
            ApprovalEvent::Decided {
                approval_id,
                decision: ApprovalDecision::Approved,
                writers_stopped: true,
            },
            now_unix,
        )
    }

    /// Approve one pending `network` record and add the exact host of its
    /// reviewed URL to the workspace's `web_fetch` allowlist (ADR-0110).
    ///
    /// `host` comes from core's review of this approval, so it names the host
    /// of the request whose digest the record holds. The record must still be
    /// pending, `network`, bound to that digest, and requested under the
    /// current settings revision, and [`Self::allow_host_refusal`] must find
    /// nothing. The settings store does not record the URL itself.
    ///
    /// Both events are appended in this one hold of the settings store. The
    /// approval comes first, in the approval journal (ADR-0140), and preserves
    /// the revision; the host follows in the settings log and advances it.
    /// When both succeed, no other reader sees the approval without the host,
    /// and the approved record is bound to the revision before the host was
    /// listed, so it can never be consumed: a waiting turn dispatches the call
    /// again, and it runs under the standing allow of the listed host.
    ///
    /// If the host cannot be appended after the approval was, for example
    /// because the settings log is full, the approval stands without the host
    /// and the error is returned. The record then still matches the current
    /// revision, so it is an ordinary one-time approval that the waiting call
    /// consumes; no host is allowed. Before ADR-0140 a full settings log
    /// refused the approval itself.
    ///
    /// # Errors
    ///
    /// `UnknownApproval`; `ApprovalRefused` for a record that is decided,
    /// expired, not `network`, bound to another digest, or requested under
    /// another revision; `WebHost` with [`WebHostRefusal::FetchNotAllow`],
    /// `Duplicate`, or `TooMany`; and any failure to append.
    pub fn approve_and_allow_web_host(
        &mut self,
        host: &ReviewedHost,
        now_unix: u64,
    ) -> Result<(), ControlError> {
        let approval_id = host.approval_id();
        let record = self.decidable_record(approval_id, now_unix)?;
        if record.request.operation != ApprovalOperation::Network {
            return Err(ControlError::ApprovalRefused(
                "only a network approval can allow its host",
            ));
        }
        if record.request.request_sha256 != host.request_sha256() {
            return Err(ControlError::ApprovalRefused(
                "the request does not match the approval",
            ));
        }
        if record.request.settings_revision != self.revision() {
            return Err(ControlError::ApprovalRefused(
                "the settings changed after the approval was requested",
            ));
        }
        let workspace_id = record.request.workspace_id;
        if let Some(refusal) = self.allow_host_refusal(workspace_id, host.pattern()) {
            return Err(ControlError::WebHost(refusal));
        }
        let revision = self.revision();
        self.approval_journal_mut()?.append(
            ApprovalEvent::Decided {
                approval_id,
                decision: ApprovalDecision::Approved,
                writers_stopped: false,
            },
            now_unix,
        )?;
        // A worktree workspace's allowlist is its parent's, which the Allow
        // host confirmation names (ADR-0164).
        let owner = self.settings_owner(workspace_id);
        self.add_web_fetch_host(owner, host.pattern().as_str(), revision)
            .map(|_| ())
    }

    /// Refuse an approval of a record requested under earlier settings, as
    /// consuming it would. A denial grants nothing and stays possible, so the
    /// operator can clear a stale request.
    fn check_settings_unchanged(&self, record: &ApprovalRecord) -> Result<(), ControlError> {
        if record.request.settings_revision != self.revision() {
            return Err(ControlError::ApprovalRefused(
                "the settings changed after the approval was requested",
            ));
        }
        Ok(())
    }

    /// The undecided, unexpired record a decision may target.
    fn decidable_record(
        &self,
        approval_id: Uuid,
        now_unix: u64,
    ) -> Result<&ApprovalRecord, ControlError> {
        let record = self
            .approval_record(approval_id)?
            .ok_or(ControlError::UnknownApproval)?;
        if record.decision.is_some() {
            return Err(ControlError::ApprovalRefused(
                "this approval already has a decision",
            ));
        }
        if record.request.expires_unix <= now_unix {
            return Err(ControlError::ApprovalRefused("this approval has expired"));
        }
        Ok(record)
    }

    /// Consume an approved request once, after checking its exact binding and
    /// that the settings revision has not changed. A host-changing model tool
    /// must call this before the operation. A `file_write` record also needs
    /// the writers-stopped acknowledgement, which the approval journal
    /// requires on every approved `file_write` decision. This preserves the
    /// settings revision.
    pub fn consume_approval(
        &mut self,
        approval_id: Uuid,
        binding: &ApprovalBinding,
        now_unix: u64,
    ) -> Result<(), ControlError> {
        let record = self
            .approval_record(approval_id)?
            .ok_or(ControlError::UnknownApproval)?;
        if record.decision != Some(ApprovalDecision::Approved) {
            return Err(ControlError::ApprovalRefused(
                "the approval was not granted",
            ));
        }
        if record.consumed {
            return Err(ControlError::ApprovalRefused(
                "the approval was already consumed",
            ));
        }
        if record.request.operation == ApprovalOperation::FileWrite && !record.writers_stopped {
            return Err(ControlError::ApprovalRefused(
                "the file_write approval lacks the writers-stopped acknowledgement",
            ));
        }
        if record.request.expires_unix <= now_unix {
            return Err(ControlError::ApprovalRefused("this approval has expired"));
        }
        if record.request.session_id != binding.session_id
            || record.request.workspace_id != binding.workspace_id
            || record.request.operation != binding.operation
            || record.request.request_sha256 != binding.request_sha256
        {
            return Err(ControlError::ApprovalRefused(
                "the request does not match the approval",
            ));
        }
        if record.request.settings_revision != self.revision() {
            return Err(ControlError::ApprovalRefused(
                "the settings changed after the approval was requested",
            ));
        }
        self.approval_journal_mut()?
            .append(ApprovalEvent::Consumed { approval_id }, now_unix)
    }

    /// The status of one approval in the approval journal's live window, or
    /// `None` when it is unknown. Fails when the journal cannot be read.
    pub fn approval_status(
        &self,
        approval_id: Uuid,
        now_unix: u64,
    ) -> Result<Option<ApprovalStatus>, ControlError> {
        Ok(self
            .approval_record(approval_id)?
            .map(|record| status_for(record, now_unix)))
    }

    /// Every approval in the approval journal's live window, oldest first,
    /// with its current state. Fails when the journal cannot be read.
    pub fn approval_statuses(&self, now_unix: u64) -> Result<Vec<ApprovalStatus>, ControlError> {
        Ok(self
            .approval_journal()?
            .records()
            .map(|record| status_for(record, now_unix))
            .collect())
    }

    fn approval_record(&self, approval_id: Uuid) -> Result<Option<&ApprovalRecord>, ControlError> {
        Ok(self.approval_journal()?.record(approval_id))
    }
}

/// Whether a record still occupies a pending slot at `now`. An expired,
/// undecided record keeps its history but cannot be decided, so it must not
/// block a new request.
fn pending_at(record: &ApprovalRecord, now: u64) -> bool {
    record.decision.is_none() && record.request.expires_unix > now
}

/// Validate one approval action of a settings log written before ADR-0140,
/// during replay. These records are history: nothing lists, decides, or
/// consumes them, and no build appends one any more.
pub(super) fn apply_legacy(
    state: &mut ControlSnapshot,
    action: &Action,
    _revision: u64,
) -> Result<(), ControlError> {
    match action {
        Action::ApprovalRequested { request } => {
            validate_request(request)
                .map_err(|_| ControlError::Invalid("invalid approval request"))?;
            if state.legacy_approvals.len() >= MAX_LEGACY_APPROVALS
                || state
                    .legacy_approvals
                    .iter()
                    .any(|record| record.request.id == request.id)
                || !state
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.id == request.workspace_id)
                || state
                    .legacy_approvals
                    .iter()
                    .filter(|record| pending_at(record, request.created_unix))
                    .count()
                    >= MAX_PENDING_APPROVALS
            {
                return Err(ControlError::Invalid(
                    "invalid, duplicate, or excessive approval request",
                ));
            }
            state.legacy_approvals.push(ApprovalRecord {
                request: request.clone(),
                decision: None,
                writers_stopped: false,
                consumed: false,
            });
        }
        Action::ApprovalDecided {
            approval_id,
            decision,
            writers_stopped,
        } => {
            let record = state
                .legacy_approvals
                .iter_mut()
                .find(|record| record.request.id == *approval_id)
                .ok_or(ControlError::Invalid("decision for an unknown approval"))?;
            if record.decision.is_some() {
                return Err(ControlError::Invalid("duplicate approval decision"));
            }
            // Only an approved file_write decision can carry the
            // acknowledgement. Its absence still replays: logs before it
            // never recorded it.
            if *writers_stopped
                && (*decision != ApprovalDecision::Approved
                    || record.request.operation != ApprovalOperation::FileWrite)
            {
                return Err(ControlError::Invalid(
                    "a writers-stopped acknowledgement needs an approved file_write record",
                ));
            }
            record.decision = Some(*decision);
            record.writers_stopped = *writers_stopped;
        }
        Action::ApprovalConsumed { approval_id } => {
            let record = state
                .legacy_approvals
                .iter_mut()
                .find(|record| record.request.id == *approval_id)
                .ok_or(ControlError::Invalid("consumption of an unknown approval"))?;
            if record.decision != Some(ApprovalDecision::Approved) || record.consumed {
                return Err(ControlError::Invalid(
                    "consumption requires an unused approved record",
                ));
            }
            record.consumed = true;
        }
        _ => {}
    }
    Ok(())
}

fn status_for(record: &ApprovalRecord, now_unix: u64) -> ApprovalStatus {
    let state = if record.consumed {
        ApprovalState::Consumed
    } else {
        match record.decision {
            Some(ApprovalDecision::Denied) => ApprovalState::Denied,
            Some(ApprovalDecision::Approved) if record.request.expires_unix <= now_unix => {
                ApprovalState::Expired
            }
            Some(ApprovalDecision::Approved) => ApprovalState::Approved,
            None if record.request.expires_unix <= now_unix => ApprovalState::Expired,
            None => ApprovalState::Pending,
        }
    };
    ApprovalStatus {
        id: record.request.id,
        session_id: record.request.session_id,
        workspace_id: record.request.workspace_id,
        operation: record.request.operation,
        request_sha256: record.request.request_sha256.clone(),
        summary: record.request.summary.clone(),
        settings_revision: record.request.settings_revision,
        created_unix: record.request.created_unix,
        expires_unix: record.request.expires_unix,
        state,
        writers_stopped: record.writers_stopped,
    }
}

fn validate_request(request: &ApprovalRequest) -> Result<(), ControlError> {
    if !valid_uuid(request.id)
        || !valid_uuid(request.session_id)
        || !valid_digest(&request.request_sha256)
        || request.summary.is_empty()
        || request.summary.len() > MAX_APPROVAL_SUMMARY_BYTES
        || request.summary.contains('\0')
        || request.summary.chars().any(char::is_control)
        || request.expires_unix <= request.created_unix
        || request.expires_unix - request.created_unix > MAX_APPROVAL_TTL_SECS
    {
        return Err(ControlError::ApprovalRefused(
            "the approval request is invalid",
        ));
    }
    Ok(())
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[cfg(test)]
mod tests;
