//! The front-end-neutral desktop service (ADR-0044, ADR-0045, ADR-0046).
//!
//! [`DesktopService`] is what a thin shell adapter calls, one method per
//! command, from blocking tasks. It grants no authority. Every decision that
//! matters (workspace preferences, tool approvals, checkpointed edits,
//! confinement, journal validation) is made by `omgcode-core`; this module
//! orders calls to core, bounds them, and shapes their results for the
//! interface.
//!
//! # What the service never does
//!
//! - It accepts no filesystem path from a caller. Sessions are addressed by
//!   UUID, workspaces by their registered identifier, approvals by identifier.
//!   A journal path is resolved only through `SessionIndex::journal_path`.
//! - It returns no journal path and no absolute path except workspace folder
//!   display text, which is escaped by core's `display_safe_line`.
//! - It never returns, stores in a response, or logs the local server token.
//!   The token is resolved for one turn from the operator-chosen
//!   [`TokenSource`] (the environment, a provider profile's stored
//!   credential, ADR-0047, or the active connection chosen in the `settings`
//!   window, ADR-0064), held in a zeroing type with a redacted `Debug`,
//!   removed from every recorded and returned message, and dropped when the
//!   turn thread ends. Nothing is cached between turns. The `main` window
//!   cannot choose or see the source, and no window sees the token.
//!
//! # State and locks
//!
//! The service state is shared by the service and by each running chat turn's
//! thread through one `Arc`. It holds:
//!
//! | field | guards |
//! | --- | --- |
//! | `index` | the one `SessionIndex` connection and its refresh bookkeeping |
//! | `turns` | the table of chat turns, their cancel tokens and thread handles |
//! | `reviews` | outstanding single-use approval review tokens |
//! | `events` | the one chat event subscriber and the running turns' previews |
//! | `review_ops` | the table of pull request review starts, their cancel tokens and thread handles (ADR-0144) |
//! | `pending_cache` | an atomic copy of the last pending-approval count read |
//! | `approval_wait_observer` | the shell's one approval-wait observer (ADR-0105) |
//! | `session_choices` | the read-modify-write of `session-connections.json` (ADR-0071) |
//! | `updates` | the last update check's result and `updates.json` (ADR-0162) |
//!
//! **Lock order** when two are ever needed: `turns`, then `index`, then
//! `reviews`. The code takes one at a time. The `events` lock is never held
//! together with the `turns` lock (where both are needed, `turns` is taken and
//! released first) and never while `index` or `reviews` is taken. It is held
//! while a subscriber sink runs, so a sink must not block or call the service
//! (see [`ChatEventSink`]). The `approval_wait_observer` lock is held only to
//! clone or replace the observer, with no other lock, and never while the
//! observer runs. The `review_ops` lock is held for short bookkeeping only, with
//! no other lock. No service lock and no open
//! control store is held across provider I/O, a chat turn, a journal
//! inspection, a thread join, or a sleep. The one deliberate exception is the
//! `index` lock during a refresh: a refresh needs `&mut SessionIndex`, so it
//! holds the lock for at most two seconds plus one chunk of 200 journal
//! inspections. A poisoned lock never panics and is never ignored: the call
//! returns `DesktopError` code `internal`.
//!
//! # Chat turns
//!
//! `chat_send` validates everything that can be checked without running the
//! turn, reserves a slot in the table under the `turns` lock, and starts one
//! named thread (`omgcode-turn`). The thread owns the journal handle, the
//! clients, and the token for the whole turn. It opens the journal, runs the
//! turn, drops the journal (which releases the writer lock), refreshes that
//! one session in the index, and only then records the outcome in its slot and
//! pushes `finished` to the event subscriber. It does not hold the `turns` lock while the turn runs. At most two turns run at
//! once.
//!
//! The slot keeps the thread's `JoinHandle`. `chat_status`, `chat_send`, and
//! the session commands reap finished threads: they take the handle out of the
//! slot under the lock, join it after releasing the lock, and record a thread
//! that panicked as `failed` with `internal`. Finished results stay until the
//! next `chat_send` for that session; at most 64 finished entries are kept and
//! the oldest is evicted first.
//!
//! Cancellation is cooperative. A turn hands its `CancelToken` to the slot when
//! it streams, or when it is tool-enabled. A streamed model request watches the
//! token and stops within about 25 ms (ADR-0050). A text-only turn whose
//! request is not streamed has no token, so a cancel request on it changes
//! nothing and the status stays `running`.
//!
//! # Shutdown
//!
//! [`DesktopService::shutdown`] requests cancellation of every running turn
//! and polls `JoinHandle::is_finished` until the grace period ends. A streamed
//! request is interrupted, but a request that is not streamed cannot be, so
//! such a turn can outlast the grace period. Shutdown then returns without
//! waiting; the abandoned thread leaves
//! its journal with an open turn, which the operator can close later with the
//! interrupt command or the trusted CLI. After shutdown no new turn starts.
//! Shutdown first cancels every running pull request review start, so none
//! begins and none is left fetching, and joins them within the same grace period;
//! a start still running is reported in `review_starts_still_running`.

mod approvals;
mod chat;
mod claude_code_sign_in;
mod context_breakdown;
mod data_folder;
mod error;
mod events;
mod instructions;
mod memories;
mod preferences;
mod processes;
mod review_tokens;
mod reviews;
mod session_connections;
mod session_setup;
mod sessions;
mod settings;
mod settings_changes;
mod settings_chat;
mod settings_chatgpt;
mod settings_claude_code;
mod settings_discovery;
mod settings_execution;
mod settings_folders;
mod settings_github;
mod settings_repair;
mod settings_review_hosts;
mod settings_skills;
mod settings_source_control;
mod settings_web_hosts;
mod setup;
mod state;
mod terminal;
mod turns;
mod updates;
mod web_audit;
mod wire;
mod workspace_entries;
mod workspace_file;
mod workspaces;
mod worktrees;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

use omgcode_core::control::ProviderKind;
use omgcode_core::session_index::SessionIndex;
use uuid::Uuid;

pub use self::claude_code_sign_in::{ClaudeCodeHost, ClaudeCodeSignIn, start_claude_code_sign_in};
pub use self::error::DesktopError;
pub use self::events::ChatEventSink;
use self::events::EventHub;
pub use self::instructions::remove as remove_workspace_instructions;
pub use self::memories::{
    MemoriesView, MemoryAddRequest, MemoryDeleteRequest, MemoryErrorView, MemoryPreview,
    MemoryPreviewRequest, MemoryScopeKind, MemorySourceKind, MemorySwitchesRequest,
    MemoryUpdateRequest, MemoryView, MemoryWorkspaceView,
};
pub use self::processes::{
    ProcessEntry, ProcessLimit, ProcessResult, ProcessResultKind, ProcessState, RunDetails,
    SessionProcesses,
};
use self::review_tokens::ReviewTokens;
use self::reviews::ReviewOps;
pub use self::settings_changes::{Confirmation, FilePurpose, FolderPurpose, SettingsPrompt};
pub use self::settings_discovery::{
    DiscoveredProfilesRequest, MAX_SELECTED_PROPOSALS, ProposedRootView, ProposedVariableView,
    ToolchainDiscovery, ToolchainDiscoveryRequest, ToolchainProposalView, discovery_host,
};
pub use self::settings_execution::{
    ContainerAccessChoice, ContainerGrantRequest, ContainerRevokeRequest, EnvironmentEntry,
    GitWorkerGrantRequest, PackageProfileAddRequest, ProfileAssignmentRequest,
    ProfileRemoveRequest, ToolchainProfileAddRequest,
};
pub use self::settings_folders::{FolderAddRequest, FolderRemoveRequest, FolderSetRequest};
pub use self::settings_skills::{SkillChoice, SkillRemoveRequest, SkillStateRequest};
pub use self::settings_source_control::{
    SourceControlLogInAgainRequest, SourceControlLogInRequest, SourceControlSelectRequest,
};
pub use self::settings_web_hosts::WebHostChangeRequest;
use self::state::IndexState;
use self::terminal::TerminalHub;
pub use self::terminal::{
    CLOSE_GRACE as TERMINAL_CLOSE_GRACE, MAX_COLS as TERMINAL_MAX_COLS,
    MAX_INPUT_BYTES as TERMINAL_MAX_INPUT_BYTES,
    MAX_OUTSTANDING_BYTES as TERMINAL_MAX_OUTSTANDING_BYTES, MAX_ROWS as TERMINAL_MAX_ROWS,
    MAX_TERMINALS, TerminalAckRequest, TerminalCloseRequest, TerminalEvent, TerminalEventSink,
    TerminalInputRequest, TerminalOpenRequest, TerminalOpened, TerminalResizeRequest,
};
pub use self::turns::ShutdownReport;
use self::turns::TurnTable;
pub use self::updates::{
    AUTOMATIC_INTERVAL as UPDATE_CHECK_INTERVAL, UpdateCheckSetRequest, UpdateDismissRequest,
    UpdateDownloadRequest, UpdateDownloadResult, UpdateErrorView, UpdatePackageView, UpdateState,
    UpdateView,
};
pub use self::web_audit::{
    SessionWebAudit, WebAuditAuthorization, WebAuditEntry, WebAuditOutcome, WebAuditTarget,
};
pub use self::wire::{
    AllowHostView, ApiKeySetRequest, ApiKeyText, ApprovalDecideRequest, ApprovalDetail,
    ApprovalField, ApprovalList, ApprovalOperationDto, ApprovalRequest, ApprovalStateDto,
    ApprovalView, ApprovalsSummary, Binding, BranchState, BranchView, ChatBudgetsDto,
    ChatBudgetsSaveRequest, ChatDefaults, ChatDefaultsView, ChatEvent, ChatGptRequest,
    ChatGptSignInAddress, ChatGptSignOutResult, ChatModels, ChatOutcome, ChatPreferencesDto,
    ChatPreferencesSaveRequest, ChatSendRequest, ChatSettingsDto, ChatState, ChatStatus,
    ClaudeCodeAddRequest, ClaudeCodeConnectionRequest, ClaudeCodeGrantView, ClaudeCodeView,
    ComposerPreferencesDto, ConnectionAddRequest, ConnectionChoice, ConnectionChooseRequest,
    ConnectionOrigin, ConnectionRemoveRequest, ConnectionSelectRequest, ConnectionSourceView,
    ConnectionStatus, ConnectionStatusRequest, ConnectionView, ContainerGrantView,
    ContextBreakdown, ContextMeterDto, ContextPartDto, ContextPartId, Decision, EntryKind,
    GitHubSignInCode, GitHubSignInRequest, GitHubSignInView, GitIdentityRequest, GitIdentityView,
    GitIndexState, GitPathView, GitStatusState, GitStatusView, GitWorkerState, GitWorkerView,
    GitWorktreeState, GrantedFolderView, MessageRoleDto, ModelChoice, NewConnectionKind,
    PackageProfileView, PermissionFlags, PermissionsChangeRequest, PreferencesSource,
    ProviderProfileView, ReviewHostAddRequest, ReviewHostRemoveRequest, ReviewHostTokenRequest,
    ReviewHostView, ReviewInfoView, ReviewMark, ReviewOperation, ReviewOperationError,
    ReviewOperationRequest, ReviewOperationState, ReviewProgressView, ReviewRemoveResult,
    ReviewSkillList, ReviewSkillView, ReviewStartRequest, SearchHit, SearchRequest, SearchResult,
    SearchRoleDto, SessionContext, SessionCreateRequest, SessionEffortSelectRequest,
    SessionModelSelectRequest, SessionRequest, SessionSetup, SessionSetupChoice,
    SessionSetupProvider, SessionSkills, SessionStatus, SessionSummary, SessionTree,
    SettingsOverview, SettingsRevisionRequest, SettingsScope, SkillOverrideView, SkillSettingView,
    SnippetPart, SourceControlAccountChoice, ToolOutcomeDto, ToolchainProfileView, ToolsMode,
    TranscriptEntry, TranscriptPage, TranscriptRequest, TreeRequest, TreeSort, TreeView,
    WorkspaceAccountSelectRequest, WorkspaceChoice, WorkspaceGroup, WorkspaceInstructionsRequest,
    WorkspaceList, WorkspaceRevisionRequest, WorkspaceSettingsView,
};
pub use self::workspace_entries::WorkspaceEntriesRequest;
pub use self::workspace_file::{
    DiffRunKind, DiffRunView, FileDiffState, FileDiffView, FileHandlerView, FileHandlers, FileView,
    FileViewState, WorkspaceFileRequest, WorkspaceOpenWithRequest,
};
pub use self::worktrees::{WorktreeOffer, WorktreeRemoval, WorktreeRemoveRequest};
use crate::credential_source::resolve_connection_and_kind;
use crate::{
    AppError, ErrorKind, LmToken, LocalConnection, LocalEndpoint, TokenSource,
    resolve_local_endpoint,
};
/// The reasoning effort the wire types carry (ADR-0102), for the shell's
/// command arguments.
pub use omgcode_core::provider::ReasoningEffort;
/// The code host kinds a review host can be (ADR-0143), for the shell's
/// command arguments.
pub use omgcode_core::review_host::ReviewHostKind;
pub use omgcode_core::workspace_entries::{EntryClass, WorkspaceEntry, WorkspaceListing};

/// Fixed settings of one desktop process.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DesktopConfig {
    /// Trusted application storage. It comes from the operator, never from the
    /// interface.
    pub data_root: PathBuf,
    /// The launch endpoint. With an environment or injected token source it
    /// is the chat endpoint for the process lifetime, and a chat request whose
    /// endpoint differs byte-for-byte is refused. With a profile token source
    /// it is the profile's recorded endpoint, resolved once at launch; each
    /// turn resolves the profile again and refuses the turn with
    /// `endpoint_changed` when the profile's endpoint no longer equals it.
    /// With the active source it is the default used while no connection is
    /// selected in `settings` (ADR-0064).
    pub endpoint: String,
    /// Where each chat turn gets its endpoint and optional local server token.
    /// It is fixed for the process lifetime and never comes from the
    /// interface; only the `settings` window can change what an active source
    /// selects, among recorded profiles.
    pub token_source: TokenSource,
    /// Whether chat turns send streamed model requests and push their
    /// provisional text to the subscriber (ADR-0049). When `false`, turns send
    /// non-streaming requests and only `finished` events are pushed.
    pub stream: bool,
    /// The relay, program search, and sign-in folder for Claude Code
    /// connections (ADR-0111). [`ClaudeCodeHost::default`] has none, so a
    /// Claude Code turn fails with `claude_code_unusable` and Add is refused.
    pub claude_code: ClaudeCodeHost,
}

/// A replacement token supplier for an embedder or a test that must avoid the
/// process environment and the credential store.
///
/// [`DesktopService::open`] resolves `DesktopConfig::token_source` with
/// [`crate::resolve_local_connection`]; [`DesktopService::open_with_token_source`] uses this
/// function instead and ignores the configured source.
pub type InjectedTokenFn = fn() -> Result<Option<String>, AppError>;

/// How a turn obtains its token.
#[derive(Clone)]
enum TokenResolver {
    /// The production path: [`crate::resolve_local_connection`].
    Source(TokenSource),
    /// A test or embedder supplier.
    Injected(InjectedTokenFn),
}

impl TokenResolver {
    /// Resolve the endpoint and token for one turn. Nothing is retained.
    ///
    /// `launch_endpoint` is the endpoint this process was started with. An
    /// environment or injected source uses it. A profile source takes the
    /// profile's recorded endpoint instead, which must still equal the launch
    /// endpoint: a profile removed and added again with another endpoint while
    /// the process ran is refused with `endpoint_changed` (ADR-0048), because
    /// the webview and the window show the launch value.
    fn resolve(
        &self,
        data_root: &Path,
        launch_endpoint: &str,
    ) -> Result<LocalConnection, AppError> {
        self.resolve_with_kind(data_root, launch_endpoint)
            .map(|(connection, _)| connection)
    }

    /// [`Self::resolve`] with the kind of the selected profile, from the same
    /// read of the settings store. `None` for the launch or default endpoint
    /// and for a source fixed at launch, as [`Self::current_endpoint`] reports.
    fn resolve_with_kind(
        &self,
        data_root: &Path,
        launch_endpoint: &str,
    ) -> Result<(LocalConnection, Option<ProviderKind>), AppError> {
        match self {
            Self::Source(source) => {
                let (connection, kind) =
                    resolve_connection_and_kind(data_root, &source.connection(launch_endpoint))?;
                // An active source may change between turns; `chat_send`
                // compares its endpoint with the one the window was shown.
                if source.is_fixed() && connection.endpoint != launch_endpoint {
                    return Err(AppError::new(
                        ErrorKind::Credential,
                        "endpoint_changed: the provider profile's endpoint changed since launch; restart the application",
                    ));
                }
                Ok((connection, if source.is_fixed() { None } else { kind }))
            }
            Self::Injected(supplier) => Ok((
                LocalConnection {
                    endpoint: launch_endpoint.to_owned(),
                    token: supplier()?.map(LmToken::new),
                    plan: None,
                },
                None,
            )),
        }
    }

    /// Whether the endpoint is fixed for the process. Only the active source
    /// changes between turns.
    const fn is_fixed(&self) -> bool {
        match self {
            Self::Source(source) => source.is_fixed(),
            Self::Injected(_) => true,
        }
    }

    /// The endpoint the next turn would use, without its token. A fixed
    /// source answers with the launch endpoint; the active source reads the
    /// settings store.
    fn current_endpoint(
        &self,
        data_root: &Path,
        launch_endpoint: &str,
    ) -> Result<LocalEndpoint, AppError> {
        match self {
            Self::Source(source) if !source.is_fixed() => {
                resolve_local_endpoint(data_root, &source.connection(launch_endpoint))
            }
            Self::Source(_) | Self::Injected(_) => Ok(LocalEndpoint {
                endpoint: launch_endpoint.to_owned(),
                profile: None,
            }),
        }
    }
}

/// The state shared by the service and its turn threads.
///
/// Owners: the [`DesktopService`] and one clone per running turn thread. The
/// last owner frees it. There is no reference cycle: the thread handles that
/// the table keeps do not own this `Arc`.
struct Inner {
    data_root: PathBuf,
    endpoint: String,
    token: TokenResolver,
    /// Whether turns send streamed requests ([`DesktopConfig::stream`]).
    stream: bool,
    /// The Claude Code host ([`DesktopConfig::claude_code`]).
    claude_code: ClaudeCodeHost,
    index: Mutex<IndexState>,
    turns: Mutex<TurnTable>,
    reviews: Mutex<ReviewTokens>,
    /// The pull request review starts (ADR-0144). Keep every critical section
    /// to bookkeeping: a start's thread owns the fetch.
    review_ops: Mutex<ReviewOps>,
    /// The one chat event subscriber and the running turns' previews.
    events: Mutex<EventHub>,
    /// The last pending-approval count read, served when the settings store is
    /// busy. Advisory only; it authorizes nothing.
    pending_cache: AtomicU64,
    /// Called on a turn's thread each time the turn starts waiting for an
    /// approval decision, so the shell can show its approvals window
    /// (ADR-0105). It decides nothing. Each turn copies the observer when it
    /// starts. Owners: this field and the threads of turns started while it
    /// was set; the turn table keeps only a reader of each slot, without the
    /// observer, because it keeps finished slots. A shell observer may own a
    /// handle that reaches this service, which is a cycle;
    /// [`DesktopService::shutdown`] clears the field to end it, and a turn
    /// that outlives shutdown keeps its copy until its thread ends.
    approval_wait_observer: Mutex<Option<omgcode_core::turn::WaitObserver>>,
    /// Set while one settings change waits for the operator or applies, so
    /// a second change is refused rather than opening a second dialog.
    settings_change: AtomicBool,
    /// The workspace the `settings` window is scoped to, set by the `main`
    /// window's **Workspace settings** button. Display state only: it grants
    /// and removes no access. Keep every critical section to one read or write.
    settings_scope: Mutex<Option<Uuid>>,
    /// Serializes the read-modify-write cycles of the per-session choices file
    /// (ADR-0071). Held for file input and output only.
    session_choices: Mutex<()>,
    /// The worktree workspaces being removed (ADR-0164). A removal reserves
    /// its workspace here before its last checks; a restore, a session
    /// creation, or a turn start in a reserved workspace is refused, and each
    /// holds this lock from its check until its change is recorded. Lock
    /// order: this before the turn table and the index; nothing is locked
    /// inside a removal's reservation.
    worktree_removals: Mutex<std::collections::HashSet<Uuid>>,
    /// The single, short-lived provider setup for the new-session dialog.
    session_setup: Mutex<Option<session_setup::PreparedSession>>,
    /// Serializes the read-modify-write cycles of the chat preferences file
    /// and the workspace instruction files, which the `main` and `settings`
    /// windows both write (ADR-0080). Held for file input and output only.
    preferences: Mutex<()>,
    /// Serializes reads and writes of the setup guide's marker file
    /// (ADR-0152), and holds a first answer that could not be written yet.
    /// Held for that file's input and output only, never while the settings
    /// store is opened.
    setup: Mutex<Option<bool>>,
    /// The cancel token of the running ChatGPT sign-in, if any (ADR-0093).
    chatgpt_sign_in: Mutex<Option<omgcode_core::turn::CancelToken>>,
    /// The address of the running ChatGPT sign-in, held from the moment its
    /// browser step begins until the sign-in ends, so the `settings` window can
    /// show it (ADR-0127). Never stored, logged, or journaled.
    chatgpt_sign_in_address: Mutex<Option<String>>,
    /// Opens the ChatGPT sign-in address. Tests replace it.
    open_browser: settings_chatgpt::BrowserOpener,
    /// The cancel token of the running GitHub sign-in, if any (ADR-0148).
    github_sign_in: Mutex<Option<omgcode_core::turn::CancelToken>>,
    /// The user code of the running GitHub sign-in, held from the moment
    /// GitHub issues it until the sign-in ends, so the `settings` window can
    /// show it. Never stored, logged, or journaled.
    github_sign_in_code: Mutex<Option<String>>,
    /// Makes the GitHub side of a sign-in. Tests replace it.
    github_flow: settings_github::GitHubFlowFactory,
    /// Opens GitHub's device page. Tests replace it.
    open_github: settings_github::GitHubPageOpener,
    /// The cancel token of the running Git Credential Manager login, if any
    /// (ADR-0149).
    source_control_log_in: Mutex<Option<omgcode_core::turn::CancelToken>>,
    /// Runs a Git Credential Manager login. Tests replace it.
    log_in_source_control: settings_source_control::CredentialManagerLogIn,
    /// The operator's open terminals (ADR-0124). Closed by
    /// [`DesktopService::shutdown`]; each owns its threads.
    terminals: TerminalHub,
    /// The last update check's result and the read-modify-write cycles of
    /// `updates.json` (ADR-0162). Held for bookkeeping and that file only,
    /// never across a request, a dialog, or a download, and never with
    /// another service lock.
    updates: Mutex<updates::UpdateMemory>,
    /// Set while one update check or download runs (ADR-0162).
    update_busy: AtomicBool,
    /// GitHub and the running system. Tests replace it.
    update_backend: updates::UpdateBackend,
}

/// The desktop command service. See the [module documentation](self).
///
/// It is `Send + Sync`; a shell may keep one in application state and call it
/// from blocking tasks.
pub struct DesktopService {
    inner: Arc<Inner>,
}

impl DesktopService {
    /// Open the service for `config`, creating the session index directory.
    ///
    /// The index is not refreshed here. The local server token is resolved from
    /// `config.token_source` per chat turn; nothing is read or cached now.
    ///
    /// # Errors
    ///
    /// `busy` when another process holds the index database, `internal` when
    /// the index location is unusable.
    pub fn open(config: DesktopConfig) -> Result<Self, DesktopError> {
        let resolver = TokenResolver::Source(config.token_source.clone());
        Self::open_with(config, resolver)
    }

    /// Open the service with an [`InjectedTokenFn`] that replaces
    /// `config.token_source`, so a test can avoid the process environment and
    /// the credential store.
    ///
    /// # Errors
    ///
    /// The same as [`open`](Self::open).
    pub fn open_with_token_source(
        config: DesktopConfig,
        supplier: InjectedTokenFn,
    ) -> Result<Self, DesktopError> {
        Self::open_with(config, TokenResolver::Injected(supplier))
    }

    fn open_with(config: DesktopConfig, token: TokenResolver) -> Result<Self, DesktopError> {
        let index = SessionIndex::open(&config.data_root)
            .map_err(|error| DesktopError::from_index(&error))?;
        Ok(Self {
            inner: Arc::new(Inner {
                data_root: config.data_root,
                endpoint: config.endpoint,
                token,
                stream: config.stream,
                claude_code: config.claude_code,
                index: Mutex::new(IndexState::new(index)),
                turns: Mutex::new(TurnTable::default()),
                reviews: Mutex::new(ReviewTokens::default()),
                review_ops: Mutex::new(ReviewOps::default()),
                events: Mutex::new(EventHub::default()),
                pending_cache: AtomicU64::new(0),
                approval_wait_observer: Mutex::new(None),
                settings_change: AtomicBool::new(false),
                settings_scope: Mutex::new(None),
                session_choices: Mutex::new(()),
                worktree_removals: Mutex::default(),
                session_setup: Mutex::new(None),
                preferences: Mutex::new(()),
                setup: Mutex::new(None),
                chatgpt_sign_in: Mutex::new(None),
                chatgpt_sign_in_address: Mutex::new(None),
                open_browser: crate::open_system_browser,
                github_sign_in: Mutex::new(None),
                github_sign_in_code: Mutex::new(None),
                github_flow: settings_github::github_dot_com,
                open_github: crate::open_verification_page,
                source_control_log_in: Mutex::new(None),
                log_in_source_control: settings_source_control::log_in_with_credential_manager,
                terminals: TerminalHub::default(),
                updates: Mutex::new(updates::UpdateMemory::default()),
                update_busy: AtomicBool::new(false),
                update_backend: updates::UpdateBackend::github(),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_can_be_shared_between_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DesktopService>();
    }
}
