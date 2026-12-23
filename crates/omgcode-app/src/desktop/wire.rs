//! Request and response shapes of the desktop command surface.
//!
//! These types are the Rust side of the wire contract that the interface
//! declares in `crates/omgcode-desktop/ui/src/ipc/types.ts`. Field names are
//! `snake_case`; an optional value that the interface types as `T | null` is
//! always present and serializes as `null` when absent.
//!
//! Requests derive `Deserialize` with `deny_unknown_fields`, so a caller cannot
//! smuggle an extra field, and no request type carries a filesystem path.
//! Responses derive `Serialize` only. Every response label that comes from
//! recorded data has already passed through core's display-safe escaping where
//! the service contract says so; transcript text, tool arguments, and search
//! snippets are returned as recorded and must be rendered as text.

use omgcode_core::control::{ApprovalOperation, ApprovalState};
use omgcode_core::policy::{Access, WriteToolAccess};
use omgcode_core::provider::ReasoningEffort;
use omgcode_core::session::{MessageRole, MessageSource, ToolOutcome};
use omgcode_core::turn::DEFAULT_MAX_TOOL_CALLS;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

use super::error::DesktopError;
use crate::chat::{DEFAULT_REQUEST_TIMEOUT_SECONDS, DEFAULT_TURN_TIMEOUT_SECONDS};

/// Whether a listing or search covers active or archived sessions.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeView {
    /// Sessions that are not archived.
    Active,
    /// Archived sessions.
    Archived,
}

/// The key a session listing sorts by.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeSort {
    /// Time of the last complete event.
    Updated,
    /// Time of the session start.
    Created,
    /// Title, case-insensitive.
    Title,
}

/// Arguments of `session_tree`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TreeRequest {
    /// Active or archived sessions.
    pub view: TreeView,
    /// The sort key.
    pub sort: TreeSort,
    /// Sort largest or latest first (last to first for titles).
    pub descending: bool,
}

/// Arguments of `session_search`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    /// The text to search for. It is never search-engine syntax.
    pub query: String,
    /// Active or archived sessions.
    pub view: TreeView,
    /// Most hits to return, clamped to 1 through 200.
    pub limit: u32,
}

/// Arguments of `session_transcript`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TranscriptRequest {
    /// The session to read.
    pub session_id: Uuid,
    /// Return entries with a larger sequence number; `null` starts at the top.
    pub after_seq: Option<u64>,
    /// Most entries to return, clamped to 1 through 200.
    pub limit: u32,
}

/// Arguments of every command that names only a session.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SessionRequest {
    /// The session to act on.
    pub session_id: Uuid,
}

/// Arguments of `session_create`. A caller names a registered workspace by
/// identifier and never supplies a path.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SessionCreateRequest {
    /// A workspace the operator registered with the trusted CLI.
    pub workspace_id: Uuid,
    /// The new session's title; core validates it.
    pub title: String,
    /// Initial provider, model, and effort from the new-session dialog.
    pub setup: Option<SessionSetupChoice>,
    /// Create a Git worktree for the session on a new branch from the main
    /// branch, and run the session in it (ADR-0164). Off when absent.
    #[serde(default)]
    pub worktree: bool,
    /// With `worktree`, run `git fetch origin` in the workspace first, which
    /// needs task networking and a Git toolchain profile.
    #[serde(default)]
    pub fetch: bool,
}

/// The provider the new-session dialog is asking to use.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionSetupProvider {
    /// Follow the global choice, or use the provider fixed at launch.
    Follow,
    /// Select and pin the built-in default endpoint.
    Default,
    /// Select and pin a registered profile.
    Profile {
        /// The recorded profile name.
        name: String,
    },
    /// Read models again for a provider this dialog already confirmed.
    Refresh {
        /// The current prepared provider's identifier.
        setup_id: Uuid,
    },
}

/// A new session's settings. The token is valid only for the provider setup
/// Rust prepared for this dialog.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SessionSetupChoice {
    /// Opaque, single-use identifier from the provider setup.
    pub setup_id: Uuid,
    /// The exact model the dialog selected, or an empty string.
    pub model: String,
    /// The choice to send to the provider, if any.
    pub reasoning_effort: Option<ReasoningEffort>,
}

/// A provider that has passed native setup, and its model and effort options.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SessionSetup {
    /// The setup identifier to submit with session creation.
    pub setup_id: Uuid,
    /// The resolved provider's display information.
    pub connection: ConnectionView,
    /// The model preference when the session follows the current provider.
    pub model: String,
    /// The models the connection reported, or an empty list on failure.
    pub models: Vec<ModelChoice>,
    /// The effort choices supported by this provider.
    pub reasoning_efforts: Vec<ReasoningEffort>,
    /// The model list error, when one occurred. Session creation remains possible.
    pub list_error: Option<String>,
}

/// Chat settings as the interface sends and receives them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSettingsDto {
    /// Must equal the endpoint the service was opened with.
    pub endpoint: String,
    /// The model identifier available on the selected server.
    pub model: String,
    /// Validated context capacity of the loaded model.
    pub context_tokens: u64,
    /// Output reserve for each model request.
    pub max_output_tokens: u32,
    /// Tool-call budget for the turn. Omitted fields read as the built-in default.
    #[serde(default = "default_max_tool_calls")]
    pub max_tool_calls: usize,
    /// Cooperative deadline for a tool-enabled turn, in seconds.
    #[serde(default = "default_turn_timeout_seconds")]
    pub turn_timeout_seconds: u64,
    /// Chat completion timeout: the deadline of each model request, in
    /// seconds (ADR-0150). Omitted fields read as the built-in default.
    #[serde(default = "default_request_timeout_seconds")]
    pub request_timeout_seconds: u64,
    /// The global custom instructions, sent as untrusted-origin user-level
    /// preferences. `chat_send` adds the session workspace's own instructions
    /// from storage (ADR-0080).
    pub instructions: String,
    /// Compact before a turn when the estimate reaches this value.
    pub compact_threshold: u64,
    /// Whether to compact at the effective trigger before a turn.
    pub auto_compact: bool,
    /// The reasoning effort the turn's chat requests send, or `null` (or
    /// absent) for none (ADR-0102). Only the seven documented names are
    /// accepted. `chat_send` refuses one the session's connection does not
    /// take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
}

/// Arguments of `chat_send`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChatSendRequest {
    /// The session to chat in.
    pub session_id: Uuid,
    /// The user's message.
    pub message: String,
    /// Model and budgets for this turn.
    pub settings: ChatSettingsDto,
    /// Names of skills the operator selected for this turn only (ADR-0057).
    /// Each must be enabled for the session's workspace. Empty for none.
    pub skills: Vec<String>,
}

/// Arguments of `approval_detail`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRequest {
    /// The approval record to review.
    pub id: Uuid,
}

/// The operator's decision.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Grant the approval.
    Approve,
    /// Refuse the approval.
    Deny,
    /// Grant a `network` approval and add the exact host its review found to
    /// the workspace's `web_fetch` allowlist, after a native confirmation
    /// (ADR-0110). Offered only where [`ApprovalDetail::allow_host`] is
    /// [`AllowHostView::Offered`].
    AllowHost,
}

/// Arguments of `approval_decide`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDecideRequest {
    /// The approval record to decide.
    pub id: Uuid,
    /// Approve or deny.
    pub decision: Decision,
    /// The operator's writers-stopped acknowledgement; used for `file_write`.
    pub writers_stopped: bool,
    /// The token `approval_detail` returned; required to approve.
    pub review_token: Option<String>,
}

/// How a session is doing, for display.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// Nothing is running and no turn is open.
    Idle,
    /// A chat turn is running in this service.
    Running,
    /// The journal records a turn that never finished.
    TurnOpen,
    /// Another process holds the journal.
    Busy,
    /// The journal failed validation.
    Invalid,
}

/// Whether a review session's review is open or closed (ADR-0144). Read from
/// the settings store's review workspace record, never from the journal.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewMark {
    /// The review accepts turns and tool calls.
    Open,
    /// The review was closed: nothing starts or dispatches for it.
    Closed,
}

/// One session as the tree, search, and lifecycle commands show it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SessionSummary {
    /// The session identifier.
    pub session_id: Uuid,
    /// Display-safe title, or a fixed placeholder when none is known.
    pub title: String,
    /// RFC 3339 start time, when known.
    pub created_at: Option<String>,
    /// RFC 3339 time of the last event, when known.
    pub updated_at: Option<String>,
    /// The session's status.
    pub status: SessionStatus,
    /// Whether the session is archived.
    pub archived: bool,
    /// Number of complete journal events.
    pub event_count: u64,
    /// Stable failure code for an `invalid` journal.
    pub invalid_code: Option<String>,
    /// `open` or `closed` for a session of a review workspace, and `null` for
    /// every other session.
    pub review: Option<ReviewMark>,
}

/// Sessions that share a recorded workspace folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WorkspaceGroup {
    /// An opaque stable identifier of the folder.
    pub group_id: String,
    /// Display-safe folder text. Never used to open anything.
    pub folder_display: String,
    /// The group's sessions in listing order.
    pub sessions: Vec<SessionSummary>,
}

/// The `session_tree` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SessionTree {
    /// Groups in order of first appearance. A review session is never in one.
    pub groups: Vec<WorkspaceGroup>,
    /// The sessions of review workspaces, open and closed, in listing order.
    pub reviews: Vec<SessionSummary>,
    /// How many sessions the view holds before the listing limit applied.
    pub indexed_sessions: u64,
    /// Directory entries the last refresh skipped as links or unrecognized.
    pub skipped_entries: u64,
}

/// One review skill the operator enabled, as the start dialog lists it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewSkillView {
    /// The skill's name, as `review_start` takes it.
    pub name: String,
    /// The skill's display-safe description.
    pub description: String,
}

/// The `review_skills` response: effectively enabled review skills only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewSkillList {
    /// The skills in name order.
    pub skills: Vec<ReviewSkillView>,
}

/// Arguments of `review_start`. A caller names an address and a skill and
/// never supplies a path, a host, or a token.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReviewStartRequest {
    /// The pull request address the operator typed. Core parses it.
    pub address: String,
    /// The name of an enabled review skill.
    pub skill: String,
    /// Initial provider, model, and effort from the new-session dialog.
    pub setup: Option<SessionSetupChoice>,
}

/// The `review_start` response.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewOperation {
    /// Names the running start for `review_progress` and `review_cancel`.
    pub operation_id: Uuid,
}

/// Arguments of `review_progress` and `review_cancel`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReviewOperationRequest {
    /// The operation `review_start` returned.
    pub operation_id: Uuid,
}

/// Where a review start stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewOperationState {
    /// The start is still fetching.
    Running,
    /// The review exists and its session was created.
    Done,
    /// The start failed; `error` says why.
    Failed,
    /// A cancel request ended the start.
    Cancelled,
}

/// Why a review start failed. Both texts are fixed; none comes from a host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewOperationError {
    /// The stable failure code.
    pub code: String,
    /// The fixed message for the code.
    pub message: String,
}

/// The `review_progress` and `review_cancel` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewProgressView {
    /// The operation this describes.
    pub operation_id: Uuid,
    /// Where the start stands.
    pub state: ReviewOperationState,
    /// The fetch phase: `starting`, `pull_request`, `changed_files`,
    /// `head_tree`, `file_versions`, `manifest`, or `done`.
    pub phase: String,
    /// Files done in the current phase.
    pub done: u32,
    /// Changed files the review fetches.
    pub total: u32,
    /// Whether a cancel request was made.
    pub cancel_requested: bool,
    /// Only when `state` is `failed`.
    pub error: Option<ReviewOperationError>,
    /// Only when `state` is `done`; its `review` is `open`.
    pub session: Option<SessionSummary>,
}

/// The `review_remove` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewRemoveResult {
    /// Whether the review is closed. It is when the command returns at all.
    pub closed: bool,
    /// Whether the review folder was deleted.
    pub folder_deleted: bool,
    /// `review_removal_incomplete` when the folder is left, else `null`.
    pub code: Option<String>,
}

/// The `review_info` response. Every text except the identifier and the
/// numbers is untrusted: it came from a host or a pull request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewInfoView {
    /// The review's identifier, which is its workspace identifier.
    pub review_id: Uuid,
    /// Whether the review is open.
    pub open: bool,
    /// The recorded review host's name.
    pub host_name: String,
    /// The recorded review host's kind.
    pub host_kind: String,
    /// The recorded review host's REST origin.
    pub rest_origin: String,
    /// The repository the pull request targets.
    pub target_repository: String,
    /// The repository the pull request comes from.
    pub source_repository: String,
    /// The pull request number.
    pub pull_request: u64,
    /// The base commit, as recorded.
    pub base_commit: String,
    /// The head commit, as recorded.
    pub head_commit: String,
    /// How many changed files the review fetched.
    pub changed_files: u32,
    /// How many files the host reported, when it did.
    pub total_files: Option<u32>,
    /// Whether the host's file list was cut short.
    pub partial: bool,
    /// Counts of files that were not fetched, by outcome.
    pub incomplete: BTreeMap<String, u32>,
    /// The pull request title, from `review.json`; `null` once closed.
    pub title: Option<String>,
    /// The pull request author, from `review.json`; `null` once closed.
    pub author: Option<String>,
    /// The pull request state, from `review.json`; `null` once closed.
    pub state: Option<String>,
    /// The recorded pull request context message.
    pub context: Option<String>,
    /// Whether that message holds the whole description.
    pub context_complete: Option<bool>,
}

/// A run of snippet text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SnippetPart {
    /// Recorded text.
    pub text: String,
    /// Whether the search matched this run.
    pub matched: bool,
}

/// What kind of text a search hit matched.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchRoleDto {
    /// A user message.
    User,
    /// An assistant message.
    Assistant,
    /// A tool result message.
    Tool,
    /// A compaction summary.
    Summary,
    /// The session title.
    Title,
}

/// One matching text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SearchHit {
    /// The session the text belongs to.
    pub session: SessionSummary,
    /// Display-safe folder text.
    pub folder_display: String,
    /// The journal sequence number, or `null` for a title.
    pub seq: Option<u64>,
    /// What matched.
    pub role: SearchRoleDto,
    /// Text around the match.
    pub snippet: Vec<SnippetPart>,
}

/// The `session_search` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SearchResult {
    /// Hits in relevance order.
    pub hits: Vec<SearchHit>,
    /// Whether more hits exist than the limit allowed.
    pub truncated: bool,
}

/// The role of a recorded message.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRoleDto {
    /// A user message.
    User,
    /// An assistant message.
    Assistant,
    /// A tool result message.
    Tool,
}

impl From<MessageRole> for MessageRoleDto {
    fn from(role: MessageRole) -> Self {
        match role {
            MessageRole::User => Self::User,
            MessageRole::Assistant => Self::Assistant,
            MessageRole::Tool => Self::Tool,
        }
    }
}

/// The core-observed outcome of a tool call.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcomeDto {
    /// The operation completed.
    Succeeded,
    /// The request failed.
    Failed,
    /// Policy denied the operation.
    Denied,
}

impl From<ToolOutcome> for ToolOutcomeDto {
    fn from(outcome: ToolOutcome) -> Self {
        match outcome {
            ToolOutcome::Succeeded => Self::Succeeded,
            ToolOutcome::Failed => Self::Failed,
            ToolOutcome::Denied => Self::Denied,
        }
    }
}

/// The recorded origin label of a message, as text.
pub(super) const fn source_label(source: MessageSource) -> &'static str {
    match source {
        MessageSource::UserCli => "user_cli",
        MessageSource::Provider => "provider",
        MessageSource::CoreTool => "core_tool",
    }
}

/// The recorded data of one transcript event. All text is untrusted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntryKind {
    /// A user, assistant, or tool message.
    Message {
        /// Display role.
        role: MessageRoleDto,
        /// Recorded origin label.
        source: String,
        /// Message text as recorded.
        text: String,
        /// Tool call identifier, only on tool messages.
        call_id: Option<String>,
    },
    /// A turn began.
    TurnStarted {
        /// The turn identifier.
        request_id: Uuid,
    },
    /// A turn completed.
    TurnCompleted {
        /// The turn identifier.
        request_id: Uuid,
    },
    /// A turn failed.
    TurnFailed {
        /// The turn identifier.
        request_id: Uuid,
        /// The recorded failure code.
        code: Option<String>,
    },
    /// The model asked for a tool call.
    ToolRequested {
        /// The turn identifier.
        request_id: Uuid,
        /// Provider call identifier.
        call_id: String,
        /// Requested tool name.
        tool: String,
        /// Exact arguments text as recorded.
        arguments: String,
    },
    /// Core recorded a tool call's outcome.
    ToolCompleted {
        /// The turn identifier.
        request_id: Uuid,
        /// Provider call identifier.
        call_id: String,
        /// The observed outcome.
        outcome: ToolOutcomeDto,
        /// Stable error code for a failed or denied call.
        code: Option<String>,
        /// Size of the rendered output.
        output_bytes: u64,
    },
    /// The descriptive part of a request manifest.
    RequestManifest {
        /// The turn identifier.
        request_id: Uuid,
        /// The model used.
        model: String,
        /// The compiled base prompt's version label.
        prompt_version: String,
        /// Tool names advertised to the model.
        tools: Vec<String>,
    },
    /// A summary replaced earlier messages.
    ContextCompacted {
        /// The summary text, which is untrusted model output.
        summary: String,
        /// How many messages it represents.
        compacted_messages: u64,
        /// The summarizer model.
        model: String,
    },
    /// A review event: the review started, its PR context, a draft, or its
    /// closing (ADR-0144). Every text in it is untrusted.
    Review {
        /// The recorded event.
        event: omgcode_core::session::ReviewEntry,
    },
    /// The session was archived.
    SessionArchived,
    /// The session was restored.
    SessionRestored,
}

/// One transcript event.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TranscriptEntry {
    /// Zero-based journal sequence number.
    pub seq: u64,
    /// RFC 3339 event time.
    pub timestamp: String,
    /// The event and its data.
    #[serde(flatten)]
    pub kind: EntryKind,
}

/// The `session_transcript` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TranscriptPage {
    /// The session, summarized from the inspection this page came from.
    pub session: SessionSummary,
    /// Display-safe folder text.
    pub folder_display: String,
    /// Entries in journal order.
    pub entries: Vec<TranscriptEntry>,
    /// The last returned sequence number when more entries remain.
    pub next_after_seq: Option<u64>,
    /// Whether bytes followed the last complete record when inspected.
    pub incomplete_tail: bool,
}

/// How full the model context is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ContextMeterDto {
    /// Conservative estimate of the input tokens.
    pub estimated_tokens: u64,
    /// The effective compaction trigger.
    pub trigger_tokens: u64,
    /// The model's context capacity.
    pub context_tokens: u64,
    /// Whether a compaction summary is active.
    pub compacted: bool,
}

/// Whether the turn offered workspace tools.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolsMode {
    /// Tools were offered.
    Enabled,
    /// A text-only turn.
    Disabled,
}

/// What a completed turn reports.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatOutcome {
    /// The provider finish reason.
    pub finish_reason: String,
    /// Whether tools were offered.
    pub tools_mode: ToolsMode,
    /// Why a text-only turn offered no tools.
    pub tools_disabled_reason: Option<String>,
    /// Model requests made; 0 for a text-only turn.
    pub rounds: u64,
    /// Tool calls dispatched; 0 for a text-only turn.
    pub tool_calls: u64,
    /// Saved tool results replaced by a withheld notice.
    pub withheld_tool_results: u64,
    /// The context accounting.
    pub context: Option<ContextMeterDto>,
}

/// The state of a session's chat turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatState {
    /// The service has no record for the session.
    Idle,
    /// A turn is running.
    Running,
    /// A turn is running and cancellation was requested.
    Cancelling,
    /// The last turn completed.
    Completed,
    /// The last turn failed.
    Failed,
}

/// The `chat_*` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatStatus {
    /// The session.
    pub session_id: Uuid,
    /// The turn state.
    pub state: ChatState,
    /// The outcome of a completed turn.
    pub outcome: Option<ChatOutcome>,
    /// The failure of a failed turn.
    pub error: Option<DesktopError>,
}

/// One pushed chat event (ADR-0049).
///
/// Events carry provisional text only. The journal and `chat_status` hold the
/// record; `Delta` text is already token-redacted but is otherwise as the model
/// sent it, so a front end must render it as text. The `kind` member names the
/// variant.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatEvent {
    /// A model request of the turn began. Earlier preview text is superseded.
    RequestStarted {
        /// The session.
        session_id: Uuid,
        /// The request number within the turn, counted from 1.
        request: u32,
    },
    /// Provisional assistant text of the current request, at most 1,024 bytes.
    Delta {
        /// The session.
        session_id: Uuid,
        /// The request number within the turn.
        request: u32,
        /// The text.
        text: String,
    },
    /// The 16 KiB preview bound was reached for this request; later text of the
    /// request is not sent.
    PreviewTruncated {
        /// The session.
        session_id: Uuid,
        /// The request number within the turn.
        request: u32,
    },
    /// The turn left `running`. The caller reads `chat_status`.
    Finished {
        /// The session.
        session_id: Uuid,
    },
}

/// A workspace the operator registered, with its saved preferences.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WorkspaceChoice {
    /// The workspace identifier.
    pub workspace_id: Uuid,
    /// Display-safe folder text.
    pub folder_display: String,
    /// The model-tools preference.
    pub model_tools: bool,
    /// The read preference: `deny`, `prompt`, or `allow`.
    pub read: Access,
    /// The write preference: `deny`, `prompt`, or `allow`.
    pub write: Access,
    /// The execute preference: `deny`, `prompt`, or `allow`.
    pub execute: Access,
    /// For a session worktree, the workspace it was made from, whose
    /// settings it follows (ADR-0164); `None` for an ordinary workspace.
    pub parent_workspace_id: Option<Uuid>,
    /// The names of the source control accounts the workspace uses, in the
    /// order they were selected (ADR-0183). A worktree has its parent's.
    pub source_control_accounts: Vec<String>,
}

/// A recorded source control account the new-session dialog can offer
/// (ADR-0183). It carries no username, token, or sign-in state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SourceControlAccountChoice {
    /// The account's recorded name.
    pub name: String,
    /// Its host in words, such as `GitHub`, for display only.
    pub host: String,
}

/// Arguments of `workspace_account_select` (ADR-0183).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceAccountSelectRequest {
    /// A registered workspace.
    pub workspace_id: Uuid,
    /// A recorded account name.
    pub account: String,
}

/// The `workspace_list` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WorkspaceList {
    /// Whether the operator selected a development root.
    pub development_root_set: bool,
    /// Registered workspaces.
    pub workspaces: Vec<WorkspaceChoice>,
    /// Every recorded source control account, in the order they were added.
    pub source_control_accounts: Vec<SourceControlAccountChoice>,
}

/// The `approvals_summary` response.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct ApprovalsSummary {
    /// How many approvals are pending.
    pub pending: u64,
}

/// What an approval covers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOperationDto {
    /// Start a confined command.
    Command,
    /// Replace a workspace file.
    FileWrite,
    /// Read a workspace file or list a directory (ADR-0063).
    FileRead,
    /// A Git operation with remote access.
    GitPush,
    /// A model Git write: stage, unstage, commit, or a branch (ADR-0134).
    GitWrite,
    /// One model `web_fetch` of an exact URL (ADR-0098).
    Network,
    /// Saving one memory a model proposed (ADR-0169).
    Memory,
}

impl From<ApprovalOperation> for ApprovalOperationDto {
    fn from(operation: ApprovalOperation) -> Self {
        match operation {
            ApprovalOperation::Command => Self::Command,
            ApprovalOperation::FileWrite => Self::FileWrite,
            ApprovalOperation::FileRead => Self::FileRead,
            ApprovalOperation::GitPush => Self::GitPush,
            ApprovalOperation::GitWrite => Self::GitWrite,
            ApprovalOperation::Network => Self::Network,
            ApprovalOperation::Memory => Self::Memory,
        }
    }
}

/// Where an approval stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStateDto {
    /// Waiting for a decision.
    Pending,
    /// Granted, not yet used.
    Approved,
    /// Refused.
    Denied,
    /// Used by exactly one call.
    Consumed,
    /// Past its lifetime.
    Expired,
}

impl From<ApprovalState> for ApprovalStateDto {
    fn from(state: ApprovalState) -> Self {
        match state {
            ApprovalState::Pending => Self::Pending,
            ApprovalState::Approved => Self::Approved,
            ApprovalState::Denied => Self::Denied,
            ApprovalState::Consumed => Self::Consumed,
            ApprovalState::Expired => Self::Expired,
        }
    }
}

/// One approval record, joined with its session's label.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ApprovalView {
    /// The approval identifier.
    pub id: Uuid,
    /// The session that asked.
    pub session_id: Uuid,
    /// Display-safe session title, when the index knows the session.
    pub session_title: Option<String>,
    /// Display-safe folder text, when the index knows the session.
    pub folder_display: Option<String>,
    /// What the approval covers.
    pub operation: ApprovalOperationDto,
    /// Display-safe one-line summary.
    pub summary: String,
    /// Where the approval stands.
    pub state: ApprovalStateDto,
    /// Unix time the request was recorded.
    pub created_unix: u64,
    /// Unix time the approval expires.
    pub expires_unix: u64,
    /// SHA-256 of the exact request the approval is bound to.
    pub request_sha256: String,
    /// Whether the operator acknowledged that other writers are stopped.
    pub writers_stopped: bool,
}

/// The `approvals_list` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ApprovalList {
    /// The service's current Unix time.
    pub now_unix: u64,
    /// Pending approvals first, then the most recent others.
    pub approvals: Vec<ApprovalView>,
}

/// One labelled, display-safe value of a reviewed request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ApprovalField {
    /// The field label.
    pub label: String,
    /// The display-safe value.
    pub value: String,
    /// Whether the value may span lines.
    pub multiline: bool,
}

/// Whether the recorded request that an approval is bound to was found.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Binding {
    /// A recorded request reproduces the approval's digest.
    Exact,
    /// Something of the right kind exists but nothing matches the digest.
    Stale,
    /// No recorded request exists to review.
    NotFound,
    /// A decided approval's request, found through the model action journal
    /// and the session journal rather than recomputed (ADR-0167). Shown for
    /// reading only, never with a token.
    Recorded,
    /// The records tie a decided approval to more than one different
    /// request, so none is shown (ADR-0167).
    Ambiguous,
}

/// The `approval_detail` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ApprovalDetail {
    /// The approval record.
    pub approval: ApprovalView,
    /// The review result.
    pub binding: Binding,
    /// The reviewed tool, only for an `exact` or `recorded` binding.
    pub tool: Option<String>,
    /// The reviewed fields, only for an `exact` or `recorded` binding.
    pub fields: Vec<ApprovalField>,
    /// A single-use token that allows one approve, only for an `exact`,
    /// pending approval.
    pub review_token: Option<String>,
    /// Whether a turn is waiting on this approval now (ADR-0063). Approving
    /// then runs the call in that turn; otherwise it only lets a later
    /// identical call run once.
    pub waiting: bool,
    /// Whether **Allow host** can approve this `web_fetch` request and list
    /// its exact host (ADR-0110). Present only for a pending, `exact` network
    /// review that carries a token; `null` otherwise. Advisory: the decision
    /// checks again in core.
    pub allow_host: Option<AllowHostView>,
}

/// Whether **Allow host** is offered for a reviewed web fetch, and why not
/// when it is not (ADR-0110).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AllowHostView {
    /// Allow host would approve the fetch and list this exact host.
    Offered {
        /// The canonical host name, such as `docs.example.com`.
        host: String,
    },
    /// The workspace's `web_fetch` is not `allow`, so a listed host would
    /// still ask.
    NotAllow,
    /// The workspace already lists the most hosts allowed.
    Full,
    /// The host is listed already or is not a valid host pattern.
    Unavailable,
}

/// Chat defaults the `main` window may save (ADR-0059 decision 8). They grant
/// nothing: `chat_send` validates every value again when it is used. The
/// endpoint is not a preference; it stays fixed by the application.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChatPreferencesDto {
    /// The model identifier to start from.
    pub model: String,
    /// The context size to start from; `0` means not set.
    pub context_tokens: u64,
    /// The output reserve to start from.
    pub max_output_tokens: u32,
    /// Tool-call budget to start from. Older files read as the built-in default.
    #[serde(default = "default_max_tool_calls")]
    pub max_tool_calls: usize,
    /// Cooperative deadline to start from. Older files read as the built-in default.
    #[serde(default = "default_turn_timeout_seconds")]
    pub turn_timeout_seconds: u64,
    /// Chat completion timeout to start from (ADR-0150). Older files read as
    /// the built-in default.
    #[serde(default = "default_request_timeout_seconds")]
    pub request_timeout_seconds: u64,
    /// Custom instructions to start from. Untrusted-origin text, as in a turn.
    pub instructions: String,
    /// The compaction threshold to start from.
    pub compact_threshold: u64,
    /// Whether auto-compaction starts enabled.
    pub auto_compact: bool,
    /// Whether Enter sends the message and Shift+Enter adds a newline. When
    /// `false`, Ctrl+Enter (Cmd+Enter on macOS) sends and Enter adds a
    /// newline. A keyboard choice of the composer only (ADR-0062). A file or
    /// request saved before the field existed reads as `true`.
    #[serde(default = "enter_to_send_default")]
    pub enter_to_send: bool,
}

const fn default_max_tool_calls() -> usize {
    DEFAULT_MAX_TOOL_CALLS
}

const fn default_turn_timeout_seconds() -> u64 {
    DEFAULT_TURN_TIMEOUT_SECONDS
}

const fn default_request_timeout_seconds() -> u64 {
    DEFAULT_REQUEST_TIMEOUT_SECONDS
}

/// The built-in "Enter to send" choice, also used for a file that predates it.
#[must_use]
pub const fn enter_to_send_default() -> bool {
    true
}

/// The chat defaults the `main` window's composer saves (ADR-0080): the
/// compaction settings and the send key. Every other saved field keeps its
/// value.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ComposerPreferencesDto {
    /// Compact before a turn when the estimate reaches this value. It must be
    /// within [`ChatDefaults::compact_threshold_min`] and
    /// [`ChatDefaults::compact_threshold_max`].
    pub compact_threshold: u64,
    /// Whether auto-compaction starts enabled.
    pub auto_compact: bool,
    /// Whether Enter sends the message (ADR-0062). A request without it reads
    /// as `true`, as the saved file does.
    #[serde(default = "enter_to_send_default")]
    pub enter_to_send: bool,
}

/// Arguments of `chat_preferences_save`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChatPreferencesSaveRequest {
    /// The composer's preferences to save.
    pub preferences: ComposerPreferencesDto,
}

/// The chat defaults the `settings` window saves beside the model connection
/// (ADR-0080). Every other saved field keeps its value. They grant nothing;
/// `chat_send` validates every value again.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChatBudgetsDto {
    /// Validated context capacity of the loaded model; positive.
    pub context_tokens: u64,
    /// Output reserve for each model request; positive.
    pub max_output_tokens: u32,
    /// Tool-call budget of a tool-enabled turn.
    pub max_tool_calls: usize,
    /// Cooperative deadline of a tool-enabled turn, in seconds.
    pub turn_timeout_seconds: u64,
    /// Chat completion timeout: the deadline of each model request, in
    /// seconds (ADR-0150).
    pub request_timeout_seconds: u64,
    /// Global custom instructions for every workspace. Untrusted-origin text.
    pub instructions: String,
}

/// Arguments of `settings_save_chat_defaults`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChatBudgetsSaveRequest {
    /// The defaults to save.
    pub defaults: ChatBudgetsDto,
}

/// Arguments of `settings_set_workspace_instructions`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceInstructionsRequest {
    /// A registered workspace.
    pub workspace_id: Uuid,
    /// The workspace's custom instructions; empty removes them.
    pub instructions: String,
}

/// The chat defaults the `settings` window shows beside the model connection
/// (ADR-0080).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatDefaultsView {
    /// The saved values, or the built-in ones.
    pub defaults: ChatBudgetsDto,
    /// Where `defaults` came from.
    pub source: PreferencesSource,
    /// Largest context size a save accepts (ADR-0126), so the window can
    /// refuse a larger one before sending it.
    pub context_tokens_max: u64,
    /// Largest output reserve the request type holds, so the window can
    /// refuse a larger one before sending it.
    pub max_output_tokens_max: u32,
    /// Largest supported tool-call limit.
    pub tool_call_limit_max: usize,
    /// Largest supported turn timeout, in seconds.
    pub turn_timeout_seconds_max: u64,
    /// Largest supported chat completion timeout, in seconds (ADR-0150).
    pub request_timeout_seconds_max: u64,
    /// Largest global instruction text a save accepts, in UTF-8 bytes: 16 KiB
    /// less the longest saved workspace text and the headings a turn adds,
    /// so the two always fit together. `None` when a workspace's saved text
    /// cannot be read now, so the room is unknown and a save of non-empty
    /// text is refused.
    pub instructions_max_bytes: Option<usize>,
}

/// Where the chat defaults came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferencesSource {
    /// No preferences are saved; built-in defaults apply.
    Defaults,
    /// Saved preferences apply.
    Saved,
    /// A preferences file exists but could not be read or failed validation.
    /// Built-in defaults apply. Saving again replaces the file.
    Unreadable,
}

/// The `chat_defaults` response.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatDefaults {
    /// The settings the composer starts from. The endpoint is the fixed one.
    pub settings: ChatSettingsDto,
    /// Largest supported value for the tool-call limit control.
    pub tool_call_limit_max: usize,
    /// Largest supported value for the turn timeout control.
    pub turn_timeout_seconds_max: u64,
    /// Where `settings` came from.
    pub preferences: PreferencesSource,
    /// Whether Enter sends the message (ADR-0062). It is not a turn setting,
    /// so it is not part of `settings`.
    pub enter_to_send: bool,
    /// Smallest compaction threshold the composer's slider offers (ADR-0080).
    pub compact_threshold_min: u64,
    /// Largest compaction threshold the composer's slider offers.
    pub compact_threshold_max: u64,
    /// The slider's step from `compact_threshold_min`; the built-in threshold
    /// sits on it (ADR-0091).
    pub compact_threshold_step: u64,
}

/// The `session_skills` response: skills the operator may select for one turn
/// in this session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SessionSkills {
    /// Whether the session's recorded workspace is registered here. When it
    /// is not, no skill can be selected.
    pub workspace_registered: bool,
    /// Names of the general skills effectively enabled for that workspace,
    /// in registration order. A review skill is never offered here, and a
    /// session that bound one at creation offers none (ADR-0142). A name is
    /// a validated skill name, not a path.
    pub skills: Vec<String>,
}

/// One registered workspace as the `settings` window shows it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct WorkspaceSettingsView {
    /// The workspace identifier.
    pub workspace_id: Uuid,
    /// For a session worktree, the workspace whose settings it follows
    /// (ADR-0164); its own settings cannot be changed.
    pub parent_workspace_id: Option<Uuid>,
    /// For a session worktree, its branch, display-safe.
    pub worktree_branch: Option<String>,
    /// Display-safe folder text.
    pub folder_display: String,
    /// The model-tools preference.
    pub model_tools: bool,
    /// The read preference.
    pub read: Access,
    /// The write preference.
    pub write: Access,
    /// The execute preference.
    pub execute: Access,
    /// The task-network preference.
    pub task_network: Access,
    /// The host-services preference.
    pub host_services: Access,
    /// The `web_fetch` preference.
    pub web_fetch: Access,
    /// The Git preference: the model Git write tool (ADR-0134).
    pub git: Access,
    /// Whether the Git tools, which run in the Git worker, are offered for this
    /// workspace, and if not, the first missing piece (ADR-0139).
    pub git_worker: GitWorkerView,
    /// The workspace's `web_fetch` host allowlist, canonical pattern text in
    /// the order added. Configuration only: it grants nothing while
    /// `web_fetch` is `deny`.
    pub web_fetch_hosts: Vec<String>,
    /// The folders outside the workspace that it may use (ADR-0118), in the
    /// order granted, at most 16. Configuration only.
    pub granted_folders: Vec<GrantedFolderView>,
    /// Per-tool limits on the five model file-write tools.
    pub write_tools: WriteToolAccess,
    /// The names of the toolchain profiles assigned to the workspace, in the
    /// order assigned (ADR-0107). Only these can run in it.
    pub profiles: Vec<String>,
    /// The names of the source control accounts the workspace uses
    /// (ADR-0149), in the order selected. Names only.
    pub source_control_accounts: Vec<String>,
    /// Display-safe text of the selected package cache root, if any.
    pub package_cache_root: Option<String>,
    /// The workspace's custom instructions (ADR-0080), empty when none are
    /// saved, or `None` when the saved file cannot be read. Operator-typed,
    /// untrusted-origin text; shown only as a form value.
    pub instructions: Option<String>,
    /// Largest text a save of this workspace's instructions accepts, in UTF-8
    /// bytes: 16 KiB less the saved global text and the headings a turn adds.
    /// `None` when the saved global text cannot be read now, so the room is
    /// unknown and a save of non-empty text is refused.
    pub instructions_max_bytes: Option<usize>,
}

/// Whether the Git tools are offered for a workspace, as the `settings` window
/// shows it (ADR-0139). Read from recorded grants and the program's file; it
/// says nothing about the workspace's preferences, and starts nothing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitWorkerView {
    /// The first missing piece, or `ready`.
    pub state: GitWorkerState,
    /// Display-safe text of the folder that holds the worker program, when
    /// `state` is `folder_not_granted`. For people to read; the grant command
    /// takes no path.
    pub folder_display: Option<String>,
}

/// The kinds of [`GitWorkerView`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitWorkerState {
    /// The tools are offered; the worker can still fail to start.
    Ready,
    /// No `omgcode` executable sits beside the desktop application.
    NoProgram,
    /// The workspace's recorded folder cannot be used now.
    Unavailable,
    /// Windows: the workspace's sandbox has no read-execute grant on the
    /// folder that holds the worker program.
    FolderNotGranted,
    /// Windows: the workspace's sandbox has no read-write grant on the
    /// workspace folder.
    WorkspaceNotGranted,
    /// Windows: a grant of the workspace is pending or being revoked, which
    /// refuses every run in it until that grant is revoked.
    GrantsUnsettled,
    /// Windows: the folder that holds the worker program cannot be opened
    /// now, so its grant cannot be checked.
    FolderUnavailable,
}

/// One folder outside a workspace that the operator granted to it, as the
/// `settings` window shows it (ADR-0118). Display text and flags only: the
/// window never receives a path to send back.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GrantedFolderView {
    /// The grant's identifier, which a change names it by.
    pub id: Uuid,
    /// The short name the model addresses the folder by (display-safe).
    pub name: String,
    /// Display-safe folder text. For people to read; never a path to reopen.
    pub folder_display: String,
    /// The model may read and list files in the folder.
    pub read: bool,
    /// The model may create, edit, rename, and delete files in the folder.
    pub write: bool,
    /// Model commands may use the folder.
    pub execute: bool,
}

/// Arguments of a settings change that names only the expected revision
/// (`settings_choose_root`, `settings_register_workspace`). The folder comes
/// from a native dialog that Rust opens, never from the caller (ADR-0059
/// decision 4).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SettingsRevisionRequest {
    /// The settings revision the window last read.
    pub revision: u64,
}

/// Arguments of `settings_set_git_identity`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GitIdentityRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The commit name, exactly as typed. Core validates it.
    pub name: String,
    /// The commit email, exactly as typed. Core validates it.
    pub email: String,
}

/// The application's Git commit identity (ADR-0134). Configuration only: it
/// grants nothing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitIdentityView {
    /// The author and committer name.
    pub name: String,
    /// The author and committer email.
    pub email: String,
}

/// Arguments of a settings change for one registered workspace
/// (`settings_choose_package_cache`, `settings_clear_package_cache`).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceRevisionRequest {
    /// A registered workspace identifier.
    pub workspace_id: Uuid,
    /// The settings revision the window last read.
    pub revision: u64,
}

/// The complete preference set a window asks for. Every flag is required,
/// so a missing field is an error rather than a silent default.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionFlags {
    /// Offer the local model the workspace tools.
    pub model_tools: bool,
    /// How reading workspace data is treated.
    pub read: Access,
    /// How writing workspace data is treated.
    pub write: Access,
    /// How process execution is treated.
    pub execute: Access,
    /// How task network access is treated.
    pub task_network: Access,
    /// How host-service Unix-socket access for a trusted `run` is treated.
    pub host_services: Access,
    /// How the model `web_fetch` tool is treated.
    pub web_fetch: Access,
    /// How the model Git write tool is treated (ADR-0134).
    pub git: Access,
    /// Per-tool limits that can only narrow `write`.
    pub write_tools: WriteToolAccess,
}

/// Arguments of `settings_set_permissions`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PermissionsChangeRequest {
    /// A registered workspace identifier.
    pub workspace_id: Uuid,
    /// The settings revision the window last read.
    pub revision: u64,
    /// The complete preference set wanted.
    pub permissions: PermissionFlags,
}

/// How this process obtains its model connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionSourceView {
    /// The `--endpoint` launch argument and `OMGCODE_LM_TOKEN`.
    Environment,
    /// A provider profile selected with `--provider-profile` at launch.
    Profile,
    /// The active connection chosen in `settings`, or the default endpoint
    /// and `OMGCODE_LM_TOKEN` while none is chosen (ADR-0064).
    Active,
    /// A token supplier injected by an embedder or a test.
    Injected,
}

/// The model connection of this process. The `settings` window and, since
/// ADR-0064, the `main` window's status bar receive it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ConnectionView {
    /// The endpoint the next turn uses.
    pub endpoint: String,
    /// Where the endpoint and token come from.
    pub source: ConnectionSourceView,
    /// The profile in use: the launch profile when `source` is `profile`, the
    /// active one when `source` is `active`, and `null` for the default.
    pub profile: Option<String>,
    /// That profile's provider kind, as the CLI names it, or `null`.
    pub kind: Option<&'static str>,
    /// Whether the profile uses subscription sign-in.
    pub subscription: bool,
    /// Whether the connection can be chosen: only when no launch argument
    /// fixed it.
    pub selectable: bool,
}

/// One recorded provider profile. It never carries a secret.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ProviderProfileView {
    /// The profile name.
    pub name: String,
    /// The provider kind, as the CLI names it.
    pub kind: &'static str,
    /// The authentication mode, as the CLI names it.
    pub auth: &'static str,
    /// The recorded endpoint, if any.
    pub endpoint: Option<String>,
    /// Whether a stored credential is bound. The credential itself is never
    /// read for this view.
    pub credential_bound: bool,
    /// Whether the profile can be chosen as a connection (ADR-0071,
    /// ADR-0092): a profile with a recorded endpoint and, for a hosted kind,
    /// a bound credential.
    pub selectable: bool,
    /// Whether it is the recorded active connection.
    pub active: bool,
    /// For a ChatGPT connection that has signed in, the account's email as
    /// its ID token gave it, for display only (ADR-0093).
    pub account_label: Option<String>,
    /// For a Claude Code connection, its program, sign-in folder, and
    /// container grants (ADR-0111). Omitted for every other kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude_code: Option<ClaudeCodeView>,
}

/// A recorded Claude Code connection's setup, for display only (ADR-0111).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ClaudeCodeView {
    /// Display-safe text of the `claude` program.
    pub program: String,
    /// Display-safe text of the sign-in folder.
    pub config_folder: String,
    /// The connection's container grants that are not confirmed revoked.
    /// Always empty outside Windows.
    pub grants: Vec<ClaudeCodeGrantView>,
}

/// One grant to a Claude Code connection's container.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ClaudeCodeGrantView {
    /// `program`, `configuration`, `runtime`, or `relay`.
    pub role: &'static str,
    /// Display-safe text of the granted folder.
    pub directory: String,
    /// `pending`, `active`, or `revoking`.
    pub state: &'static str,
}

/// Arguments of `settings_add_claude_code` (ADR-0111). The program and the
/// sign-in folder come from native dialogs, never from the webview.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeCodeAddRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The new connection's name.
    pub name: String,
}

/// Arguments of `settings_grant_claude_code` and
/// `settings_revoke_claude_code` (ADR-0111).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClaudeCodeConnectionRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A recorded Claude Code connection's name.
    pub name: String,
}

/// Arguments of `settings_sign_in_chatgpt` and `settings_sign_out_chatgpt`
/// (ADR-0093).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChatGptRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The connection's name. Sign-in records an `openai` subscription
    /// profile with this name when none exists.
    pub name: String,
}

/// The result of `settings_chatgpt_sign_in_address` (ADR-0127): the address of
/// the running ChatGPT sign-in, for the operator to paste into a browser when
/// the system browser did not open. `None` before the sign-in's browser step
/// begins, after it ends, and when none runs.
///
/// The address holds the sign-in's `state` and `nonce` and the PKCE challenge,
/// never the PKCE verifier, a token, or a callback. It is shown, never stored.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatGptSignInAddress {
    /// The address, or `None`.
    pub address: Option<String>,
}

/// Arguments of `settings_sign_in_github` (ADR-0148).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GitHubSignInRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The review host's name. A name no host has adds a `github` host.
    pub name: String,
    /// The operator's OAuth app's client ID, which is public.
    pub client_id: String,
}

/// The result of `settings_github_sign_in_code` (ADR-0148): the user code of
/// the running GitHub sign-in and the fixed page to enter it on. Both are
/// `None` before GitHub issued the code, after the sign-in ends, and when
/// none runs. The device code and every token stay in Rust.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitHubSignInCode {
    /// The code to type on GitHub, such as `WDJB-MJHT`.
    pub code: Option<String>,
    /// `https://github.com/login/device` while a code is shown.
    pub address: Option<String>,
}

/// The result of `settings_sign_out_chatgpt`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatGptSignOutResult {
    /// The settings after the sign-out.
    pub overview: SettingsOverview,
    /// Whether OpenAI confirmed the revocation. The local sign-out is
    /// recorded either way.
    pub revoked: bool,
}

/// Where a session's effective connection comes from (ADR-0071).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionOrigin {
    /// A launch argument fixed the connection for every session.
    Launch,
    /// The operator chose this connection for the session and confirmed it.
    Session,
    /// The session has no connection of its own: the default endpoint or the
    /// global selection made in `settings`.
    Default,
}

/// Arguments of `connection_status`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConnectionStatusRequest {
    /// The open session, or `null` when none is open, which describes the
    /// default connection.
    pub session_id: Option<Uuid>,
}

/// The `main` window's view of a session's model connection (ADR-0064,
/// ADR-0071).
///
/// It names connections only: a profile's name, provider kind, and endpoint,
/// all display-safe. It never carries a credential or says whether one is
/// stored.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ConnectionStatus {
    /// The connection the session's next turn uses. When `stale` is set it is
    /// the connection that was recorded for the session, which the next turn
    /// refuses.
    pub connection: ConnectionView,
    /// Where `connection` comes from.
    pub origin: ConnectionOrigin,
    /// The model chosen for the session, or the saved chat preference's model
    /// when the session has none. Empty when neither exists.
    pub model: String,
    /// The reasoning effort chosen for the session, or `null` for none
    /// (ADR-0102).
    pub reasoning_effort: Option<ReasoningEffort>,
    /// The efforts `connection` takes, from the least reasoning to the most:
    /// every documented value, or none when the connection takes no effort.
    pub reasoning_efforts: Vec<ReasoningEffort>,
    /// Whether the session's recorded connection can no longer be used as
    /// recorded (its profile is gone, not selectable, or has another
    /// endpoint). The next turn is refused with `session_connection_stale`
    /// until the operator chooses again.
    pub stale: bool,
    /// Whether `session-connections.json` could not be read. It is then treated
    /// as empty and replaced by the next recorded choice.
    pub session_choices_unreadable: bool,
    /// The profiles that can be chosen, in recorded order: local profiles with
    /// an endpoint, and hosted profiles with a bound credential. Empty
    /// when a launch argument fixed the connection.
    pub choices: Vec<ConnectionChoice>,
}

/// The models a session's connection reports, for the composer's model choice
/// (ADR-0066, ADR-0071).
///
/// Every id is untrusted provider text, already refused by core when it is
/// empty, over 256 bytes, or holds a control or bidirectional formatting
/// character. The list grants nothing: `chat_send` validates the chosen model
/// as it validates a typed one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatModels {
    /// The session that asked. The window keeps an answer only for the session
    /// and request it is still showing.
    pub session_id: Uuid,
    /// The endpoint that was asked, for display.
    pub endpoint: String,
    /// The provider kind of the profile that was asked, or `null` for the
    /// launch or default endpoint.
    pub kind: Option<&'static str>,
    /// The reported models, sorted by id.
    pub models: Vec<ModelChoice>,
}

/// One model the composer may offer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ModelChoice {
    /// The exact id `chat_send` sends as `model`.
    pub id: String,
    /// Whether the id carries Ollama's cloud tag, so the model runs on
    /// Ollama's hosted service. A naming convention, not proof either way.
    pub cloud_tag: bool,
}

/// One connection the status bar may offer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ConnectionChoice {
    /// The profile name.
    pub name: String,
    /// The provider kind's stored spelling, such as `lm_studio` or `deepseek`.
    pub kind: &'static str,
    /// The recorded endpoint.
    pub endpoint: String,
    /// Whether the profile uses subscription sign-in.
    pub subscription: bool,
    /// Whether it is the session's current connection.
    pub active: bool,
}

/// Arguments of `connection_select`, from the `main` window. It names a
/// session and a profile only; Rust asks for a native confirmation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConnectionChooseRequest {
    /// The session the choice is for.
    pub session_id: Uuid,
    /// A recorded profile name, or `null` for the default endpoint.
    pub profile: Option<String>,
}

/// Arguments of `session_model_select`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SessionModelSelectRequest {
    /// The session the model is for.
    pub session_id: Uuid,
    /// The model id. Empty clears the session's model.
    pub model: String,
}

/// Arguments of `session_effort_select` (ADR-0102).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SessionEffortSelectRequest {
    /// The session the effort is for.
    pub session_id: Uuid,
    /// One of the seven documented names, or `null` to send no effort.
    pub reasoning_effort: Option<ReasoningEffort>,
}

/// What the status bar shows about a session's workspace (ADR-0064).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SessionContext {
    /// Whether the session's recorded workspace is registered here.
    pub workspace_registered: bool,
    /// The Git branch that workspace has checked out.
    pub branch: BranchView,
}

/// The parts of a context estimate, in display order (ADR-0087).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextPartId {
    /// The compiled base prompt and its message overhead.
    System,
    /// The saved global custom instructions.
    GlobalInstructions,
    /// The session's workspace custom instructions and the headings that join
    /// the two texts.
    WorkspaceInstructions,
    /// The advertised workspace tool definitions.
    Tools,
    /// The active compaction summary.
    Summary,
    /// The retained conversation after the compaction boundary.
    History,
    /// The saved memories marked **Always send** that apply to the session
    /// (ADR-0169). Word-matched memories depend on the next message and are
    /// not counted.
    Memories,
    /// Skills selected for one turn. Always `included: false`.
    Skills,
    /// The fixed overhead no part owns: the instructions label and the
    /// instruction message's overhead.
    Framing,
}

/// One part of the context estimate. It carries no instruction or message
/// text, only numbers and fixed codes.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ContextPartDto {
    /// Which part this is.
    pub id: ContextPartId,
    /// Its conservative token estimate; zero when not included.
    pub tokens: u64,
    /// Whether the next turn would send this part.
    pub included: bool,
    /// For `history`, the retained messages after the compaction boundary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub messages: Option<u64>,
    /// A fixed code that says why the part is not included, such as
    /// `preference_disabled`, `workspace_unregistered`, `no_compaction`,
    /// `none_saved`, or `selected_per_turn`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

/// What the next turn of a session would send, by part (ADR-0087).
///
/// The estimate is the one the pre-turn trigger uses, without the new user
/// message, and the parts add up to `estimated_input_tokens`. Nothing was sent
/// to a model and nothing was recorded to produce it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ContextBreakdown {
    /// The session the estimate is for.
    pub session_id: Uuid,
    /// Every part, in display order, including those not included.
    pub parts: Vec<ContextPartDto>,
    /// The sum of the parts, in estimated tokens.
    pub estimated_input_tokens: u64,
    /// The output reserve of the saved chat budgets.
    pub max_output_tokens: u32,
    /// The estimate at which compaction triggers. Without a known capacity it
    /// is the saved threshold alone.
    pub effective_trigger: u64,
    /// The saved compaction threshold. `effective_trigger` is below it only
    /// when the saved context size leaves less input room than the threshold.
    pub compact_threshold: u64,
    /// Set only when the saved context size, not the threshold, keeps
    /// `effective_trigger` below the threshold: the smallest context size at
    /// which the trigger would be the threshold. `null` when the threshold
    /// applies, and when no context size is saved.
    pub context_needed_for_threshold: Option<u64>,
    /// The saved context capacity; `null` when none is saved.
    pub context_tokens: Option<u64>,
    /// Whether compaction before a turn is on.
    pub auto_compaction: bool,
    /// A fixed label of what the estimate covers.
    pub estimate_scope: &'static str,
    /// Provider-reported tokens recorded in the session, as decimal strings to
    /// preserve precision at the webview boundary. Missing counts are null.
    pub total_input_tokens: Option<String>,
    /// Provider-reported output tokens recorded in the session.
    pub total_output_tokens: Option<String>,
    /// The sum of the recorded input and output when both are available.
    pub total_combined_tokens: Option<String>,
}

/// A workspace's Git branch, read from `HEAD` for display only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct BranchView {
    /// What `HEAD` says.
    pub state: BranchState,
    /// The branch name, or the abbreviated commit when detached. Display-safe.
    pub name: Option<String>,
    /// A fixed reason when `state` is `unavailable`. Never file content.
    pub note: Option<String>,
}

/// The kinds of [`BranchView`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchState {
    /// A branch is checked out.
    Branch,
    /// A commit is checked out without a branch.
    Detached,
    /// The workspace is not the top folder of a Git repository, or is not
    /// registered.
    None,
    /// A `.git` entry exists but the branch cannot be shown.
    Unavailable,
}

/// What the Git status tab shows about a session's workspace (ADR-0085).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitStatusView {
    /// The Git branch that workspace has checked out.
    pub branch: BranchView,
    /// Whether the workspace is a repository and its status could be read.
    pub state: GitStatusState,
    /// A fixed reason when `state` is `unavailable`. Never file content.
    pub note: Option<String>,
    /// The changed paths, sorted by path, at most 1,000.
    pub paths: Vec<GitPathView>,
    /// Whether more paths changed than are listed.
    pub truncated: bool,
}

/// The kinds of [`GitStatusView`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitStatusState {
    /// The status was read. `paths` may be empty.
    Ready,
    /// The workspace folder is not a Git repository.
    NotRepository,
    /// A repository exists but its status cannot be shown.
    Unavailable,
}

/// One changed path of a [`GitStatusView`], for display only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitPathView {
    /// The path relative to the workspace, display-safe. A trailing `/` marks
    /// an untracked folder. It is text to show; it names a file only when
    /// `openable` is set.
    pub path: String,
    /// The path names a file that `workspace_file_view` and
    /// `workspace_file_handlers` accept when it is split at `/` (ADR-0155):
    /// valid Unicode shown unchanged, not a folder, not deleted, and every
    /// component acceptable. Rust checks the components again on use.
    pub openable: bool,
    /// The `HEAD`-to-index state, if any.
    pub index: Option<GitIndexState>,
    /// The index-to-worktree state, if any.
    pub worktree: Option<GitWorktreeState>,
}

/// How a path differs between `HEAD` and the index.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitIndexState {
    /// Added.
    Added,
    /// Modified.
    Modified,
    /// Deleted.
    Deleted,
    /// Renamed.
    Renamed,
    /// A file became a link or the reverse.
    TypeChange,
}

/// How a path differs between the index and the worktree.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitWorktreeState {
    /// Modified.
    Modified,
    /// Deleted.
    Deleted,
    /// Not tracked.
    Untracked,
    /// An unresolved merge conflict.
    Conflicted,
}

/// A provider the `settings` window may add (ADR-0064, ADR-0071, ADR-0092):
/// any provider kind, by its stored spelling. An unknown spelling fails to
/// deserialize, so it never reaches the service.
pub type NewConnectionKind = omgcode_core::control::ProviderKind;

/// A secret typed into a write-only field of the `settings` window (ADR-0059
/// decision 6).
///
/// The text is zeroed when dropped and its `Debug` form is fixed text, so no
/// log, assertion message, or error built from a request can show it. It has
/// no `Serialize` implementation and no accessor outside the service, which
/// moves it into core's zeroing `Secret`. Zeroing reduces, but cannot
/// guarantee, the removal of copies that the IPC layer or the operating system
/// make before the text reaches this type.
pub struct ApiKeyText(zeroize::Zeroizing<String>);

impl<'de> Deserialize<'de> for ApiKeyText {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|text| Self(zeroize::Zeroizing::new(text)))
    }
}

impl ApiKeyText {
    /// Copy the text into core's zeroing secret type, which applies the
    /// non-empty and size bounds the CLI applies. Text with a control
    /// character is refused: it could not be a bearer token, and a header
    /// value must not carry one. The original is zeroed when `self` drops.
    ///
    /// `None` for an empty key, one over core's bound, or one containing a
    /// control character. The caller reports one fixed message for all three.
    pub(crate) fn into_secret(self) -> Option<omgcode_core::control::Secret> {
        // The bound comes first, so an oversized key is neither scanned nor copied.
        if self.0.len() > omgcode_core::control::MAX_SECRET_BYTES
            || self.0.chars().any(char::is_control)
        {
            return None;
        }
        omgcode_core::control::Secret::new(self.0.as_bytes().to_vec()).ok()
    }
}

impl std::fmt::Debug for ApiKeyText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ApiKeyText(<redacted>)")
    }
}

/// Arguments of `settings_select_connection`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConnectionSelectRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A recorded profile name, or `null` for the default endpoint.
    pub profile: Option<String>,
}

/// Arguments of `settings_add_connection`. Core validates every value with
/// the rule the CLI's `provider-profile-add` uses.
///
/// A local kind needs `endpoint` and takes no `api_key`. A named hosted kind
/// takes an `api_key` and no `endpoint`: Rust supplies its one fixed endpoint.
/// `openai_compatible` takes both. A request that breaks the rule for its
/// kind is refused as `invalid_request` before anything is recorded. `Debug` never shows the key.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionAddRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The new profile name.
    pub name: String,
    /// The provider.
    pub kind: NewConnectionKind,
    /// A loopback `http://<IP>:<port>/v1` endpoint for a local kind, or an
    /// HTTPS base URL for `openai_compatible`.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// The API key, for a hosted kind only.
    #[serde(default)]
    pub api_key: Option<ApiKeyText>,
}

/// Arguments of `settings_set_api_key`. `Debug` never shows the key.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiKeySetRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A recorded hosted profile.
    pub name: String,
    /// The new API key.
    pub api_key: ApiKeyText,
}

/// Arguments of `settings_remove_connection`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConnectionRemoveRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A recorded profile name.
    pub name: String,
}

/// Arguments of `settings_add_review_host` (ADR-0143). Core validates every
/// value with the rule the CLI's `review-host add` uses, and `kind` is one of
/// the eight stored spellings or the request fails to deserialize. `Debug`
/// never shows the token.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewHostAddRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// The new host's name.
    pub name: String,
    /// The kind of code host.
    pub kind: omgcode_core::review_host::ReviewHostKind,
    /// The base URL of a self-hosted kind.
    #[serde(default)]
    pub base_url: Option<String>,
    /// The organization of an `azure_devops` host.
    #[serde(default)]
    pub organization: Option<String>,
    /// The host's token, typed once into a write-only field.
    pub token: ApiKeyText,
    /// The username Git sends with the token over HTTPS (ADR-0149). `None`
    /// uses the kind's usual one.
    #[serde(default)]
    pub username: Option<String>,
}

/// Arguments of `settings_set_review_host_token`. `Debug` never shows the
/// token.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewHostTokenRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A recorded host name.
    pub name: String,
    /// The new token.
    pub token: ApiKeyText,
    /// The username Git sends with the token over HTTPS (ADR-0149). `None`
    /// uses the kind's usual one.
    #[serde(default)]
    pub username: Option<String>,
}

/// Arguments of `settings_remove_review_host`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReviewHostRemoveRequest {
    /// The settings revision the window last read.
    pub revision: u64,
    /// A recorded host name.
    pub name: String,
}

/// One recorded review host. It never carries a token, and its identifier
/// stays in Rust: a request names the host by its name and revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReviewHostView {
    /// The host's name.
    pub name: String,
    /// The kind, as the CLI names it.
    pub kind: &'static str,
    /// A short label for the kind.
    pub kind_label: &'static str,
    /// The operator-typed base URL of a self-hosted kind, display-safe.
    pub base_url: Option<String>,
    /// The organization of an Azure DevOps Services host, display-safe.
    pub organization: Option<String>,
    /// The origin the token is sent to.
    pub rest_origin: String,
    /// Whether the token can be read from protected storage now. A token that
    /// cannot be read stops every operation on the host, with no fallback.
    /// Always `true` for a Git Credential Manager login, which has no stored
    /// token: GCM is asked for it only when the account is used.
    pub token_readable: bool,
    /// The username of the account's Git Credential Manager login, or `None`
    /// when OMGCode stores its token (ADR-0149).
    pub credential_manager: Option<String>,
    /// The username Git sends with the token over HTTPS, display-safe.
    pub username: String,
    /// The GitHub sign-in that holds the token, or `None` for a pasted token
    /// (ADR-0148).
    pub sign_in: Option<GitHubSignInView>,
}

/// A review host's GitHub sign-in, for display. It holds no token.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitHubSignInView {
    /// The account's login, display-safe.
    pub login: String,
    /// The scopes GitHub granted.
    pub scopes: Vec<String>,
    /// The OAuth app's client ID, display-safe.
    pub client_id: String,
    /// The page where the operator ends the app's access on GitHub.
    pub revoke_page: String,
}

/// One recorded toolchain profile. Variable values are not shown.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ToolchainProfileView {
    /// The profile name.
    pub name: String,
    /// `linux` or `windows`.
    pub platform: &'static str,
    /// Display-safe read-only roots.
    pub read_only_roots: Vec<String>,
    /// Display-safe `PATH` entries.
    pub path_entries: Vec<String>,
    /// Names of the extra environment variables.
    pub environment_names: Vec<String>,
}

/// One recorded package-network profile. Configuration only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PackageProfileView {
    /// The profile name.
    pub name: String,
    /// The declared origins.
    pub origins: Vec<String>,
    /// How many origins have a bound registry credential.
    pub credentials_bound: u64,
}

/// One recorded container grant.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ContainerGrantView {
    /// The grant identifier.
    pub grant_id: Uuid,
    /// The workspace whose container holds the grant.
    pub workspace_id: Uuid,
    /// Display-safe text of the granted directory.
    pub directory: String,
    /// `read_execute` or `read_write`.
    pub access: &'static str,
    /// `pending`, `active`, or `revoking`.
    pub state: &'static str,
}

/// One workspace's override of a skill's application setting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct SkillOverrideView {
    /// The workspace.
    pub workspace_id: Uuid,
    /// Whether the override enables the skill there.
    pub enabled: bool,
}

/// One registered skill's settings. The description and body are not shown:
/// they come from the imported package and are untrusted text (ADR-0059).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SkillSettingView {
    /// The validated skill name.
    pub name: String,
    /// `general` (the **Skills** page, per-turn selection) or `review` (the
    /// **Review skills** page, bound by a review session), chosen at import
    /// (ADR-0142).
    pub purpose: &'static str,
    /// The application setting, or `null` when unset (disabled).
    pub application: Option<bool>,
    /// Workspace overrides. A review skill has none.
    pub workspace_overrides: Vec<SkillOverrideView>,
}

/// The view of the trusted configuration that every `settings` window command
/// returns, for the `settings` window only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SettingsOverview {
    /// The global settings revision. A change must name it.
    pub revision: u64,
    /// Display-safe development root, if one is set.
    pub development_root: Option<String>,
    /// Display-safe worktree root the operator chose or the first worktree
    /// recorded, if any (ADR-0164).
    pub worktree_root: Option<String>,
    /// Display-safe default worktree root, `<development root>/.worktrees`,
    /// used when none is recorded; `None` without a development root.
    pub worktree_root_default: Option<String>,
    /// Registered workspaces.
    pub workspaces: Vec<WorkspaceSettingsView>,
    /// This process's model connection.
    pub connection: ConnectionView,
    /// Recorded provider profiles.
    pub provider_profiles: Vec<ProviderProfileView>,
    /// Recorded toolchain profiles.
    pub toolchain_profiles: Vec<ToolchainProfileView>,
    /// The platform a toolchain profile must name to run, and so to be
    /// assigned, here: `linux` or `windows`, or `null` where no profile runs.
    pub profile_platform: Option<&'static str>,
    /// Recorded package-network profiles.
    pub package_profiles: Vec<PackageProfileView>,
    /// Recorded container grants.
    pub container_grants: Vec<ContainerGrantView>,
    /// Whether this platform can record and apply container grants (Windows).
    pub container_grants_supported: bool,
    /// Registered skills and their settings.
    pub skills: Vec<SkillSettingView>,
    /// Recorded review hosts, in the order they were added (ADR-0143).
    pub review_hosts: Vec<ReviewHostView>,
    /// The chat defaults shown beside the model connection (ADR-0080).
    pub chat: ChatDefaultsView,
    /// The Git commit identity, or `null` when none is recorded (ADR-0134).
    pub git_identity: Option<GitIdentityView>,
    /// The workspace the window is scoped to, or `null` for the full view. It
    /// is display state only: it grants and removes nothing.
    pub scope: Option<SettingsScope>,
    /// Whether the first-run setup guide was finished or skipped (ADR-0152).
    /// While it is not, the window opens on the guide. It grants nothing.
    pub setup_finished: bool,
    /// The workspace a registration recorded, new or the existing one for the
    /// same folder, and absent from every other overview. The window selects
    /// it (ADR-0152). It grants nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registered_workspace_id: Option<Uuid>,
}

/// The `settings` window's scope: one registered workspace chosen by the `main`
/// window's **Workspace settings** button (ADR-0071).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct SettingsScope {
    /// The workspace shown. It may have been unregistered since it was set.
    pub workspace_id: Uuid,
}
