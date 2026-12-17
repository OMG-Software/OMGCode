//! One chat turn against the selected model connection, without any front end.
//!
//! This module performs no printing, no environment reads, no argument
//! parsing, and never exits the process. Whether the turn offers workspace
//! tools is decided from live settings by the core; this module grants no
//! authority. The settings store is opened and dropped inside its own steps and
//! is never held while a model request is in flight.

mod memories;
mod output;
mod preflight;
mod project;
mod skills;
mod stream;
mod text;
mod tools;

use std::path::Path;
use std::time::Duration;

use omgcode_core::context::DEFAULT_COMPACT_THRESHOLD;
use omgcode_core::control::ClaudeCodePaths;
use omgcode_core::memory::MemoriesPrompt;
use omgcode_core::prompt::{
    self, BASE_PROMPT, BASE_PROMPT_VERSION, ProjectInstructionsPrompt, SkillPrompt,
};
use omgcode_core::provider::claude_code::{ClaudeCodeClient, ClaudeCodeConfig};
use omgcode_core::provider::{
    LocalModelClient, LocalModelConfig, MAX_REQUEST_TIMEOUT, ReasoningEffort,
};
use omgcode_core::session::{ManifestMemory, ManifestSkill, RequestManifest, SessionJournal};
use omgcode_core::skills::SkillName;
use omgcode_core::turn::{
    ApprovalWaitSlot, CancelToken, DEFAULT_MAX_TOOL_CALLS, MAX_TOOL_CALLS, MAX_TURN_DEADLINE,
};

pub(crate) use self::memories::always_sent_bytes as always_sent_memory_bytes;
pub use self::output::ChatTurnOutput;
pub(crate) use self::preflight::{NextTurnExtras, NextTurnParts, estimate_next_turn_parts};
pub use self::skills::{LoadedSkillSummary, validate_selection as validate_skill_selection};
use crate::context::summary_output_tokens;
use crate::credential_source::{LmToken, LocalConnection};
use crate::error::{AppError, ErrorKind};
use crate::model_client::ModelClient;
use crate::secrets::redact_known_secret;
use crate::tool_mode::{ToolMode, select};

/// Default cooperative deadline for a tool-enabled chat turn, in seconds.
///
/// A turn that reads, writes, and checks several files makes several model
/// requests in sequence, each bounded by the chat completion timeout
/// ([`DEFAULT_REQUEST_TIMEOUT_SECONDS`]). Two minutes (ADR-0077) proved too
/// short for a multi-step turn, and a ChatGPT plan request alone could take
/// up to 120 seconds (ADR-0093), so the default was five minutes (ADR-0112). A tool-enabled turn may now make
/// up to 1000 calls, so it is thirty minutes (ADR-0129). It applies only where
/// nothing is saved: a value the operator saved is never raised for them.
pub const DEFAULT_TURN_TIMEOUT_SECONDS: u64 = 1800;

/// Default chat completion timeout: the total deadline of one model request
/// to an OpenAI-compatible connection, Chat Completions or the ChatGPT plan
/// route's Responses, in seconds (ADR-0150). Hosted reasoning models often
/// took longer than the fixed thirty seconds that applied before. It applies
/// only where nothing is saved.
pub const DEFAULT_REQUEST_TIMEOUT_SECONDS: u64 = 1800;

/// Selected model, budgets, and user-level preferences for chat turns.
///
/// The settings carry no credential. They are user preferences and cannot
/// replace the compiled base prompt or grant any workspace authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChatSettings {
    /// A literal loopback HTTP URL with an explicit port and `/v1` path.
    pub endpoint: String,
    /// The model identifier already available to the selected server.
    pub model: String,
    /// Validated context capacity for the selected loaded model.
    pub context_tokens: u64,
    /// Output reserve for each model request.
    pub max_output_tokens: u32,
    /// Maximum model tool calls in this turn, across all responses.
    pub max_tool_calls: usize,
    /// Cooperative deadline for tool-enabled turns, excluding approval waits.
    pub turn_timeout_seconds: u64,
    /// Total deadline of each model request to an OpenAI-compatible
    /// connection, including compaction requests (ADR-0150). A Claude Code
    /// connection uses the turn timeout instead.
    pub request_timeout_seconds: u64,
    /// User-level preferences, sent as untrusted-origin custom instructions.
    pub instructions: String,
    /// Compact before a turn when the conservative estimate reaches this value.
    pub compact_threshold: u64,
    /// Whether to compact at the effective trigger before a turn.
    pub auto_compact: bool,
    /// The reasoning effort every chat request of the turn sends, or `None`
    /// for none (ADR-0102). Compaction requests never send one. A connection
    /// that takes no effort refuses a turn that names one before any request.
    pub reasoning_effort: Option<ReasoningEffort>,
}

impl ChatSettings {
    /// Settings with the CLI's defaults for everything but the model and its context.
    pub fn new(endpoint: impl Into<String>, model: impl Into<String>, context_tokens: u64) -> Self {
        Self {
            endpoint: endpoint.into(),
            model: model.into(),
            context_tokens,
            max_output_tokens: 1024,
            max_tool_calls: DEFAULT_MAX_TOOL_CALLS,
            turn_timeout_seconds: DEFAULT_TURN_TIMEOUT_SECONDS,
            request_timeout_seconds: DEFAULT_REQUEST_TIMEOUT_SECONDS,
            instructions: String::new(),
            compact_threshold: DEFAULT_COMPACT_THRESHOLD,
            auto_compact: false,
            reasoning_effort: None,
        }
    }
}

/// Check the turn's tool-call budget, turn timeout, and chat completion
/// timeout against their bounds.
pub(crate) fn validate_turn_budgets(
    max_tool_calls: usize,
    timeout_seconds: u64,
    request_timeout_seconds: u64,
) -> Result<(), String> {
    if !(1..=MAX_TOOL_CALLS).contains(&max_tool_calls) {
        return Err(format!(
            "Tool calls per turn must be between 1 and {MAX_TOOL_CALLS}."
        ));
    }
    let max_timeout_seconds = MAX_TURN_DEADLINE.as_secs();
    if !(1..=max_timeout_seconds).contains(&timeout_seconds) {
        return Err(format!(
            "Tool-enabled turn timeout must be between 1 and {max_timeout_seconds} seconds."
        ));
    }
    let max_request_seconds = MAX_REQUEST_TIMEOUT.as_secs();
    if !(1..=max_request_seconds).contains(&request_timeout_seconds) {
        return Err(format!(
            "Chat completion timeout must be between 1 and {max_request_seconds} seconds."
        ));
    }
    Ok(())
}

/// [`validate_turn_budgets`] for one turn's settings, as a configuration error.
fn validate_settings_budgets(settings: &ChatSettings) -> Result<(), AppError> {
    validate_turn_budgets(
        settings.max_tool_calls,
        settings.turn_timeout_seconds,
        settings.request_timeout_seconds,
    )
    .map_err(|message| AppError::new(ErrorKind::Configuration, message))
}

/// The inputs of one chat turn.
///
/// It has no `Debug` implementation because `token` is a credential.
pub struct ChatTurnInput<'a> {
    /// The current user request. Known-token text is removed before use.
    pub message: &'a str,
    /// The model and budgets for this turn.
    pub settings: &'a ChatSettings,
    /// The optional local server token, used for the request header and for
    /// removing the same text from everything recorded or sent. It is borrowed
    /// for the call and never stored, logged, or serialized.
    pub token: Option<&'a str>,
    /// Skills the operator selected for this turn only, at most four and none
    /// repeated. Each must be registered and enabled for the session's
    /// workspace, or the turn is refused before any model request. A skill is
    /// untrusted text: it grants no permission and is never recorded in the
    /// session history, replayed, or compacted. Pass `&[]` for none.
    pub skills: &'a [SkillName],
    /// The `omgcode` executable that serves the hidden `git-worker`
    /// subcommand, which a tool-enabled turn runs `workspace_git_read` in
    /// (ADR-0133). `None` leaves the tool out of the turn. Core still checks
    /// the program and, on Windows, the recorded container grants before it
    /// offers the tool; naming a program grants nothing.
    pub git_worker: Option<&'a Path>,
}

/// One provisional event of a streamed model request (ADR-0049).
///
/// Streamed text is provisional and untrusted. The journal, not this text, is
/// the record: a request that fails later leaves text that was never a reply.
/// The turn has already removed the known server token from `Text`, but the
/// text is otherwise as the model sent it, so a front end must render it as
/// text, never as markup or terminal control data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChatStreamEvent<'a> {
    /// A model request of the turn is about to start. Text of earlier requests
    /// of the same turn is superseded.
    RequestStarted,
    /// A non-empty piece of assistant text of the current request.
    Text(&'a str),
}

/// Optional callbacks and cancellation source a front end can supply to a turn.
///
/// Every turn has one cancel token, created before compaction and before any
/// model request (ADR-0051). Cancellation is cooperative: the core checks it
/// between rounds and tool calls, and every model request, streamed or not,
/// including the compaction requests before a turn, watches it and stops
/// within about 25 ms (ADR-0050, ADR-0051). A tool call already running is
/// not interrupted, except a command, whose run is cancelled. One hook
/// delivers the token, and the other streams provisional text.
#[derive(Default)]
pub struct ChatHooks<'a> {
    /// The token the turn uses. When `None`, the turn creates its own. A front
    /// end that must be able to cancel before the turn starts, such as an
    /// interrupt watcher installed beforehand, supplies it here. A token
    /// already set when the turn starts ends it as cancelled before any model
    /// request.
    pub cancel: Option<CancelToken>,
    /// Called once with a clone of the turn's token, after the session checks
    /// and before the compaction check and the first model request, on both
    /// the text-only and the tool-enabled path. The callback runs on the
    /// turn's thread and must not block; hand the token to another thread and
    /// return.
    pub on_cancel_token: Option<&'a mut dyn FnMut(CancelToken)>,
    /// When set, every model request of the turn is streamed and this callback
    /// receives [`ChatStreamEvent::RequestStarted`] before each request and
    /// [`ChatStreamEvent::Text`] for each piece. It runs on the turn's thread
    /// while the response is being read, so it must not block and must not
    /// hold a lock that the turn's caller needs. When `None`, every request is
    /// non-streaming. Compaction requests are never streamed, and tool-call
    /// names and arguments are never passed to it.
    pub on_stream: Option<&'a mut dyn FnMut(ChatStreamEvent<'_>)>,
    /// Wait inside the turn for the operator to decide each approval a model
    /// call records, then complete the same call (ADR-0063). The turn
    /// publishes the call it waits on in the slot, so the approvals window
    /// can review it while the turn holds the journal. The desktop shell sets
    /// it; `None` keeps the earlier behaviour, where the model must repeat the
    /// call in a later turn. Cancellation still interrupts the wait.
    pub approval_wait: Option<ApprovalWaitSlot>,
}

/// The two validated model clients a turn uses.
///
/// Building them validates the endpoint and token before any storage is
/// opened. The clients keep their own copy of the token header; they do not
/// implement `Debug` output of it.
pub struct ChatClients {
    chat: ModelClient,
    summary: ModelClient,
}

impl ChatClients {
    /// Validate `settings` and build the chat client and the summary client.
    ///
    /// Only the chat client sends the settings' reasoning effort; the summary
    /// client sends none (ADR-0102). Both take the chat completion timeout as
    /// each request's deadline (ADR-0150).
    ///
    /// Returns `configuration` for an out-of-range turn budget or timeout and
    /// `provider` for an unusable endpoint, model budget, or token, or for an
    /// effort the endpoint does not take. No network request is made.
    pub fn new(settings: &ChatSettings, token: Option<&str>) -> Result<Self, AppError> {
        validate_settings_budgets(settings)?;
        let request_timeout = Duration::from_secs(settings.request_timeout_seconds);
        let chat = LocalModelClient::new(
            LocalModelConfig {
                base_url: settings.endpoint.clone(),
                model: settings.model.clone(),
                context_tokens: settings.context_tokens,
                max_output_tokens: settings.max_output_tokens,
            },
            // The client owns its header; the caller keeps one copy for redaction.
            token.map(str::to_owned),
        )
        .and_then(|client| client.with_request_timeout(request_timeout))
        .and_then(|client| client.with_reasoning_effort(settings.reasoning_effort))
        .map_err(AppError::provider)?;
        let summary = LocalModelClient::new(
            LocalModelConfig {
                base_url: settings.endpoint.clone(),
                model: settings.model.clone(),
                context_tokens: settings.context_tokens,
                max_output_tokens: summary_output_tokens(settings.context_tokens),
            },
            token.map(str::to_owned),
        )
        .and_then(|client| client.with_request_timeout(request_timeout))
        .map_err(AppError::provider)?;
        Ok(Self {
            chat: chat.into(),
            summary: summary.into(),
        })
    }

    /// Build the clients for a recorded Claude Code connection whose paths
    /// [`crate::resolve_claude_code`] resolved (ADR-0109). Each model request
    /// may wait for the process up to the turn timeout. The summary client
    /// sends no effort.
    ///
    /// # Errors
    ///
    /// `configuration` for an out-of-range turn budget, and `provider` for a
    /// model name, output budget, or effort the connection does not take. No
    /// process is started.
    pub fn claude_code(settings: &ChatSettings, paths: ClaudeCodePaths) -> Result<Self, AppError> {
        validate_settings_budgets(settings)?;
        let chat = ClaudeCodeClient::new(ClaudeCodeConfig {
            program: paths.program,
            config_folder: paths.config_folder,
            runtime_folder: paths.runtime_folder,
            relay_program: paths.relay_program,
            container: paths.container,
            model: settings.model.clone(),
            effort: settings.reasoning_effort,
            max_output_tokens: settings.max_output_tokens,
            request_timeout: Duration::from_secs(settings.turn_timeout_seconds),
            watch: paths.watch,
            checked: paths.checked,
        })
        .map_err(AppError::provider)?;
        let summary = chat.for_summaries(summary_output_tokens(settings.context_tokens));
        Ok(Self {
            chat: chat.into(),
            summary: summary.into(),
        })
    }

    /// Build the clients for a resolved connection: plan-backed clients that
    /// share one token source for a signed-in ChatGPT profile (ADR-0093), and
    /// [`Self::new`] with the connection's token otherwise.
    ///
    /// # Errors
    ///
    /// As [`Self::new`]; a plan connection also refuses any endpoint other
    /// than OpenAI's.
    pub fn for_connection(
        settings: &ChatSettings,
        connection: &LocalConnection,
    ) -> Result<Self, AppError> {
        let Some(plan) = &connection.plan else {
            return Self::new(settings, connection.token.as_ref().map(LmToken::expose));
        };
        validate_settings_budgets(settings)?;
        let build = |max_output_tokens, reasoning_effort| {
            LocalModelClient::chatgpt(
                LocalModelConfig {
                    base_url: settings.endpoint.clone(),
                    model: settings.model.clone(),
                    context_tokens: settings.context_tokens,
                    max_output_tokens,
                },
                plan.tokens(),
            )
            .and_then(|client| {
                client.with_request_timeout(Duration::from_secs(settings.request_timeout_seconds))
            })
            .and_then(|client| client.with_reasoning_effort(reasoning_effort))
            .map_err(AppError::provider)
        };
        Ok(Self {
            chat: build(settings.max_output_tokens, settings.reasoning_effort)?.into(),
            // Compaction sends no effort (ADR-0102 decision 6).
            summary: build(summary_output_tokens(settings.context_tokens), None)?.into(),
        })
    }
}

/// The pieces of one turn after secret redaction, shared by its steps.
struct Turn<'a> {
    message: &'a str,
    instructions: &'a str,
    settings: &'a ChatSettings,
    token: Option<&'a str>,
    data_root: &'a Path,
    /// The turn's one cancel token, shared by compaction and every request.
    cancel: &'a CancelToken,
    /// The verified skills sent with this turn's requests only.
    skills: &'a [SkillPrompt],
    /// The workspace's `AGENTS.md`, sent with this turn's requests only
    /// (ADR-0125). Only a tool-enabled turn has one.
    project_instructions: Option<&'a ProjectInstructionsPrompt>,
    /// The saved memories chosen for this turn, sent with its requests only
    /// (ADR-0169). Text-only and tool-enabled turns both carry them.
    memories: Option<&'a MemoriesPrompt>,
    /// The Git worker program of a tool-enabled turn (ADR-0133).
    git_worker: Option<&'a Path>,
}

/// Run one chat turn, building the clients from the settings first.
///
/// This is the whole turn for a caller that supplies only settings, a message,
/// and the optional token. See [`run_chat_turn_with_clients`] for the order of
/// checks and the errors.
pub fn run_chat_turn(
    journal: &mut SessionJournal,
    data_root: &Path,
    input: &ChatTurnInput<'_>,
    hooks: &mut ChatHooks<'_>,
) -> Result<ChatTurnOutput, AppError> {
    let clients = ChatClients::new(input.settings, input.token)?;
    run_chat_turn_with_clients(journal, data_root, input, &clients, hooks)
}

/// Run one chat turn with clients built earlier by [`ChatClients::new`].
///
/// Deterministic failures return before the turn starts: an archived session or
/// an incomplete previous turn (`session`), unreadable settings (`control`),
/// an unreachable context trigger without auto-compaction (`context`), and a
/// prompt that cannot be assembled (`prompt`). After the turn starts, a failed
/// provider request or runtime is recorded in the journal where the core can
/// do so, and an uncertain storage failure is reported, never papered over.
///
/// A cancelled turn returns `cancelled` (ADR-0051). A cancellation during the
/// compaction before a turn records nothing, because neither the compaction
/// nor the turn was recorded yet; a cancellation after the turn started is
/// recorded with the failure reason `cancelled` and leaves no open turn.
///
/// The message and instructions are cleaned of the known token before use. The
/// token is used only for redaction and is never part of any returned error.
pub fn run_chat_turn_with_clients(
    journal: &mut SessionJournal,
    data_root: &Path,
    input: &ChatTurnInput<'_>,
    clients: &ChatClients,
    hooks: &mut ChatHooks<'_>,
) -> Result<ChatTurnOutput, AppError> {
    let settings = input.settings;
    let message = redact_known_secret(input.message, input.token);
    let instructions = redact_known_secret(&settings.instructions, input.token);
    let cancel = hooks.cancel.clone().unwrap_or_default();
    // Selection shape errors precede every other check, so nothing is
    // recorded or requested for a malformed selection.
    skills::validate_selection(input.skills)?;
    validate_settings_budgets(settings)?;
    let mut turn = Turn {
        message: &message,
        instructions: &instructions,
        settings,
        token: input.token,
        data_root,
        cancel: &cancel,
        skills: &[],
        project_instructions: None,
        memories: None,
        git_worker: input.git_worker,
    };
    if journal.snapshot().archived {
        return Err(AppError::new(
            ErrorKind::Session,
            "Restore the archived session before chatting",
        ));
    }
    if journal.snapshot().active_turn.is_some() {
        return Err(AppError::new(
            ErrorKind::Session,
            tools::ACTIVE_TURN_MESSAGE,
        ));
    }
    // An older journal cannot record an effort in its manifest (ADR-0102), so
    // a turn that would send one is refused before anything is recorded.
    if clients.chat.reasoning_effort().is_some() && !journal.supports_reasoning_effort() {
        return Err(AppError::new(
            ErrorKind::Session,
            "A reasoning effort can be chosen only in a version 3 session",
        ));
    }
    // The front end can cancel from here on, which covers the compaction
    // requests below as well as the turn's own requests.
    if let Some(hook) = hooks.on_cancel_token.as_deref_mut() {
        hook(cancel.clone());
    }
    let mode = select(data_root, journal)?;
    // A closed review runs no turn, even when its journal never recorded the
    // close, so no compaction or provider request follows.
    if matches!(
        mode,
        ToolMode::Disabled {
            reason: "review_closed"
        }
    ) {
        return Err(AppError::review_closed());
    }
    // A bound `gh` (ADR-0147) or a review's own fetch may load a GitHub
    // sign-in's token during a tool turn, so the sign-ins this workspace can
    // use are refreshed now, outside every settings lock (ADR-0148). A turn
    // without tools and hosts the workspace cannot use contact nothing. A
    // failure shows when a load refuses an expired token.
    if let ToolMode::Enabled { workspace_id, .. } = &mode {
        let _failures = omgcode_core::control::refresh_github_sign_ins_for_workspace(
            data_root,
            *workspace_id,
            &cancel,
        );
    }
    // Loading precedes the compaction check and every model request. A skill
    // that is unavailable or changed refuses the turn with nothing recorded.
    let loaded_skills = skills::load_selected(data_root, journal, input.skills, input.token)?;
    turn.skills = &loaded_skills;
    let tools_enabled = matches!(mode, ToolMode::Enabled { .. });
    let tool_schema_bytes = mode.schema_bytes().unwrap_or(0);
    let skill_extra = skills::context_bytes(&loaded_skills);
    // A tool-enabled turn reads the workspace's AGENTS.md before the trigger,
    // so the estimate counts it (ADR-0125). It is read at most once per turn,
    // and a turn without tools reads nothing.
    let loaded_project = match &mode {
        ToolMode::Enabled { workspace_id, .. } => {
            project::load(data_root, journal, *workspace_id, input.token)
        }
        ToolMode::Disabled { .. } => None,
    };
    turn.project_instructions = loaded_project.as_ref();
    let project_extra = project::context_bytes(turn.project_instructions);
    // Memories are chosen once per turn from the operator's message, before
    // the trigger, so the estimate counts them (ADR-0169).
    let loaded_memories = memories::load(data_root, journal, &message, input.token);
    turn.memories = loaded_memories.as_ref();
    let memories_extra = memories::context_bytes(turn.memories);
    // The effort field is sent with every request of the turn, so the trigger
    // counts it as the client's own checks do (ADR-0102).
    let fixed_extra = skill_extra
        .saturating_add(project_extra)
        .saturating_add(memories_extra)
        .saturating_add(tool_schema_bytes)
        .saturating_add(preflight::effort_extra_bytes(
            clients.chat.reasoning_effort(),
        ));
    // A review closed since `select` sends no compaction request.
    crate::tool_mode::refuse_closed_review(data_root, journal)?;
    let meter =
        preflight::preflight_context(journal, &turn, &clients.summary, fixed_extra, tools_enabled)?;
    // Compaction requests can take long; a selection withdrawn or a review
    // closed meanwhile stops the turn before its first request.
    skills::recheck(data_root, journal, &loaded_skills)?;
    crate::tool_mode::refuse_closed_review(data_root, journal)?;
    let manifest = RequestManifest {
        project_instructions: None,
        base_prompt: BASE_PROMPT.to_owned(),
        prompt_version: BASE_PROMPT_VERSION.to_owned(),
        prompt_sha256: prompt::base_prompt_sha256(),
        custom_instructions: instructions.clone(),
        model: settings.model.clone(),
        base_url: settings.endpoint.clone(),
        context_tokens: settings.context_tokens,
        max_output_tokens: settings.max_output_tokens,
        tool_schema_version: None,
        tools: None,
        skills: loaded_skills
            .iter()
            .map(|skill| ManifestSkill {
                skill_id: skill.skill_id,
                name: skill.name.clone(),
                skill_md_sha256: skill.skill_md_sha256.clone(),
            })
            .collect(),
        // What the chat client sends, not what was asked for.
        reasoning_effort: clients.chat.reasoning_effort(),
        memories: ManifestMemory::from_prompt(turn.memories),
    };
    // Live settings decide whether this turn offers the workspace tools.
    match mode {
        ToolMode::Enabled { workspace_id, .. } => tools::run(
            journal,
            workspace_id,
            &clients.chat,
            &turn,
            manifest,
            meter,
            hooks,
        )
        .map(ChatTurnOutput::tools),
        ToolMode::Disabled { reason } => text::run(
            journal,
            &clients.chat,
            &turn,
            reason,
            manifest,
            meter,
            hooks,
        )
        .map(ChatTurnOutput::text),
    }
}
