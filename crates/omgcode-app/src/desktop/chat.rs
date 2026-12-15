//! Chat commands: defaults, model list, send, status, cancel, and shutdown.

use std::sync::PoisonError;
use std::time::Duration;

use omgcode_core::session_index::IndexedState;
use uuid::Uuid;

use omgcode_core::skills::{MAX_SELECTED_SKILLS, SkillName};
use omgcode_core::turn::{ApprovalWaitSlot, WaitObserver};

use super::ChatEventSink;
use super::error::DesktopError;
use super::instructions;
use super::preferences::{
    self, COMPACT_THRESHOLD_MAX, COMPACT_THRESHOLD_MIN, COMPACT_THRESHOLD_STEP,
};
use super::session_connections::{CLAUDE_CODE_MODELS, SessionConnection, reasoning_efforts};
use super::turns::{MAX_RUNNING_TURNS, ShutdownReport, SlotState, TurnJob, spawn_turn};
use super::wire::{
    ChatDefaults, ChatModels, ChatPreferencesSaveRequest, ChatSendRequest, ChatSettingsDto,
    ChatState, ChatStatus, ModelChoice, PreferencesSource, SessionRequest,
};
use super::{DesktopService, Inner};
use crate::{ChatClients, ChatSettings, list_connection_models, validate_skill_selection};
use omgcode_core::control::ProviderKind;
use omgcode_core::turn::{MAX_TOOL_CALLS, MAX_TURN_DEADLINE};

/// Largest message accepted before core applies its own, smaller bound. It only
/// keeps an oversized request from being copied into a turn thread.
const MAX_MESSAGE_INPUT_BYTES: usize = 64 * 1024;
/// Largest custom-instruction text accepted before core applies its bound.
const MAX_INSTRUCTIONS_INPUT_BYTES: usize = 64 * 1024;

impl DesktopService {
    /// The settings the interface starts from: the endpoint the next turn
    /// would use with the saved chat preferences, or with an empty model and
    /// the CLI's budgets when none are saved (ADR-0059 decision 8).
    ///
    /// The endpoint is the launch endpoint when it is fixed, and otherwise
    /// the active connection selected in `settings` (ADR-0064). When the
    /// active connection cannot be read now, the launch default is shown and
    /// `chat_send` reports the precise failure.
    ///
    /// A preferences file that cannot be read or fails validation is reported
    /// as [`PreferencesSource::Unreadable`] and the built-in defaults apply,
    /// so a damaged file never blocks chat. Saving again replaces it.
    pub fn chat_defaults(&self) -> ChatDefaults {
        let (preferences, source) = match preferences::load(&self.inner.data_root) {
            Ok(Some(saved)) => (saved, PreferencesSource::Saved),
            Ok(None) => (preferences::built_in(), PreferencesSource::Defaults),
            Err(_) => (preferences::built_in(), PreferencesSource::Unreadable),
        };
        let endpoint = self
            .inner
            .token
            .current_endpoint(&self.inner.data_root, &self.inner.endpoint)
            .map_or_else(|_| self.inner.endpoint.clone(), |current| current.endpoint);
        ChatDefaults {
            settings: ChatSettingsDto {
                endpoint,
                model: preferences.model,
                context_tokens: preferences.context_tokens,
                max_output_tokens: preferences.max_output_tokens,
                max_tool_calls: preferences.max_tool_calls,
                turn_timeout_seconds: preferences.turn_timeout_seconds,
                request_timeout_seconds: preferences.request_timeout_seconds,
                instructions: preferences.instructions,
                compact_threshold: preferences.compact_threshold,
                auto_compact: preferences.auto_compact,
                // The effort is a per-session choice, never a saved default.
                reasoning_effort: None,
            },
            tool_call_limit_max: MAX_TOOL_CALLS,
            turn_timeout_seconds_max: MAX_TURN_DEADLINE.as_secs(),
            preferences: source,
            enter_to_send: preferences.enter_to_send,
            compact_threshold_min: COMPACT_THRESHOLD_MIN,
            compact_threshold_max: COMPACT_THRESHOLD_MAX,
            compact_threshold_step: COMPACT_THRESHOLD_STEP,
        }
    }

    /// List the models of the connection the session's next turn would use, so
    /// the composer offers a choice instead of a typed name (ADR-0066,
    /// ADR-0071).
    ///
    /// The connection is resolved for the session exactly as
    /// [`chat_send`](Self::chat_send) resolves it, its credential included, and the one request goes only to
    /// its validated endpoint, loopback or hosted. The list is untrusted provider text and
    /// grants nothing; `chat_send` still validates the chosen model. The list
    /// request has the core's ten-second deadline. A signed-in ChatGPT
    /// connection first gets its access token, which can wait up to 40
    /// seconds for the session lock and then run a refresh of up to 30
    /// seconds, so the call can block for about 80 seconds. Run it on a
    /// blocking task. A Claude Code connection sends no request: its list is
    /// the fixed aliases of ADR-0111.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session, `session_connection_stale` for a
    /// recorded choice that no longer holds, the application layer's
    /// `configuration` and `credential` codes for an unusable connection, and `provider` for a refused endpoint, a server
    /// that cannot be reached in time, a failure status, or a list outside the
    /// supported schema.
    pub fn chat_models(&self, request: SessionRequest) -> Result<ChatModels, DesktopError> {
        let inner = &self.inner;
        inner.resolve_path(request.session_id)?;
        let resolved = inner.resolve_session(request.session_id)?;
        let models = models_for_connection(&resolved)?;
        Ok(ChatModels {
            session_id: request.session_id,
            endpoint: resolved.connection.endpoint,
            kind: resolved.kind.map(ProviderKind::as_str),
            models,
        })
    }

    /// Save the composer's own chat defaults: the compaction settings and the
    /// send key (ADR-0080). The budgets and the global instructions keep their
    /// saved values; the `settings` window saves those.
    ///
    /// They grant nothing; `chat_send` validates every value when it is used.
    /// The file is replaced atomically in application storage, under the
    /// preferences lock that the `settings` window's save also takes.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a compaction threshold outside the slider's
    /// range; `preferences` when the saved file exists but cannot be read,
    /// before anything is written, or when the file cannot be written;
    /// `internal` for a poisoned lock.
    pub fn chat_preferences_save(
        &self,
        request: ChatPreferencesSaveRequest,
    ) -> Result<ChatDefaults, DesktopError> {
        let saved = request.preferences;
        if !(COMPACT_THRESHOLD_MIN..=COMPACT_THRESHOLD_MAX).contains(&saved.compact_threshold) {
            return Err(DesktopError::invalid_request(format!(
                "The compaction threshold must be from {COMPACT_THRESHOLD_MIN} to {COMPACT_THRESHOLD_MAX} tokens."
            )));
        }
        {
            let _lock = self
                .inner
                .preferences
                .lock()
                .map_err(|_| DesktopError::poisoned())?;
            preferences::update(&self.inner.data_root, |preferences| {
                preferences.compact_threshold = saved.compact_threshold;
                preferences.auto_compact = saved.auto_compact;
                preferences.enter_to_send = saved.enter_to_send;
            })?;
        }
        Ok(self.chat_defaults())
    }

    /// Start one chat turn and return at once with state `running`.
    ///
    /// Everything that can be checked without running the turn is checked
    /// first, so a bad endpoint, model, or session is refused synchronously.
    /// The turn then runs on its own thread; poll [`chat_status`](Self::chat_status).
    ///
    /// # Errors
    ///
    /// `invalid_request` (a fixed endpoint differs, empty or oversized
    /// message), `connection_changed` (the active connection's endpoint is
    /// not the one the window sent), `not_found`, `invalid_journal`, `busy`,
    /// `archived`, `turn_open`, `turn_running`, `too_many_turns`,
    /// `shutting_down`, `internal` (thread start failure), and the
    /// application layer's `provider`, `configuration`, and `credential`
    /// codes for unusable settings or token.
    pub fn chat_send(&self, request: ChatSendRequest) -> Result<ChatStatus, DesktopError> {
        let inner = &self.inner;
        let session_id = request.session_id;
        if inner.token.is_fixed() && request.settings.endpoint != inner.endpoint {
            return Err(DesktopError::invalid_request(
                "The endpoint is fixed by the application.",
            ));
        }
        if request.message.trim().is_empty() {
            return Err(DesktopError::invalid_request("The message is empty."));
        }
        if request.message.len() > MAX_MESSAGE_INPUT_BYTES
            || request.settings.instructions.len() > MAX_INSTRUCTIONS_INPUT_BYTES
        {
            return Err(DesktopError::invalid_request("The request is too large."));
        }
        let skills = selected_skills(&request.skills)?;
        inner.reap()?;
        check_slot(inner, session_id)?;

        // A fresh read of this one journal, so archive and open-turn state is
        // current. The path comes only from the index.
        let (session, path) = inner.with_index(|state| {
            let session = state
                .index
                .refresh_session(session_id)
                .map_err(|error| DesktopError::from_index(&error))?
                .ok_or_else(|| DesktopError::not_found("session"))?;
            let path = state
                .index
                .journal_path(session_id)
                .map_err(|error| DesktopError::from_index(&error))?
                .ok_or_else(|| DesktopError::not_found("session"))?;
            Ok((session, path))
        })?;
        match session.state {
            IndexedState::Invalid => return Err(DesktopError::invalid_journal()),
            IndexedState::Busy => return Err(DesktopError::busy()),
            IndexedState::Ok => {}
        }
        if session.archived {
            return Err(DesktopError::archived());
        }
        if session.active_turn.is_some() {
            return Err(DesktopError::turn_open());
        }
        // The window sends the global instructions; the session's workspace
        // adds its own from storage (ADR-0080). An unreadable file refuses
        // the turn rather than sending it without the operator's text. The
        // read holds the preferences lock that every writer of these files
        // holds, so it sees one whole save and never overlaps a replace or
        // removal.
        // A workspace that is no longer registered contributes none, even when
        // a file remains (ADR-0081). The registration is checked under the
        // same lock, which the window's unregister holds while it records the
        // removal and deletes the file, so the check cannot go stale before
        // the read. The settings store is opened after the preferences lock,
        // the order every save that reads settings uses.
        let workspace_instructions = match session.workspace_id {
            Some(workspace) => {
                let _lock = inner
                    .preferences
                    .lock()
                    .map_err(|_| DesktopError::poisoned())?;
                match inner.instructions_workspace(workspace)? {
                    Some(owner) => instructions::load(&inner.data_root, owner)
                        .map_err(|_| DesktopError::instructions_unreadable())?,
                    None => String::new(),
                }
            }
            None => String::new(),
        };
        let mut turn_settings = request.settings;
        turn_settings.instructions =
            instructions::compose(&turn_settings.instructions, &workspace_instructions)?;

        // Resolve the connection and build the clients now, so an unreadable
        // credential, a profile whose endpoint changed since launch, a bad
        // model, context, or endpoint is a synchronous error and no thread
        // starts. The connection is resolved again for every turn, so a
        // rotated credential applies to the next one. The resolved endpoint is
        // the only endpoint the turn uses. A fixed one equals the launch
        // endpoint, which was compared with the request above. The active
        // connection must equal what the window sent, so a change made in
        // `settings` after the window read it is never used unseen.
        let SessionConnection {
            connection,
            claude_code,
            ..
        } = inner.resolve_session(session_id)?;
        if connection.endpoint != turn_settings.endpoint {
            return Err(DesktopError::connection_changed());
        }
        // An effort the resolved connection does not take is refused here,
        // with a message, rather than as the client's configuration error
        // (ADR-0102).
        if turn_settings
            .reasoning_effort
            .is_some_and(|effort| !reasoning_efforts(&connection.endpoint).contains(&effort))
        {
            return Err(DesktopError::invalid_request(
                "This connection does not take a reasoning effort.",
            ));
        }
        let settings = chat_settings(turn_settings, connection.endpoint.clone());
        // A Claude Code connection resolves its checked paths through core
        // now, so a missing grant or relay refuses the turn before any
        // process starts (ADR-0111). It has no token.
        let clients = match &claude_code {
            Some(choice) => ChatClients::claude_code(&settings, inner.claude_code_paths(choice)?),
            None => ChatClients::for_connection(&settings, &connection),
        }
        .map_err(|error| DesktopError::from_app(&error))?;
        let token = connection.token;
        let approval_wait = match inner.current_approval_wait_observer()? {
            Some(observer) => ApprovalWaitSlot::new().with_observer(observer),
            None => ApprovalWaitSlot::new(),
        };
        // The table keeps finished slots, so it holds a reader: only the turn
        // thread's copy keeps the observer, which shutdown must be able to
        // release (ADR-0105).
        let awaited = approval_wait.reader();
        let job = TurnJob {
            session_id,
            path,
            message: request.message,
            settings,
            token,
            clients,
            skills,
            approval_wait,
        };

        // A worktree being removed starts no turn. The reservation lock is
        // held until the turn is in the table, where the removal's check
        // finds it (ADR-0163).
        let removals = inner.lock_worktree_removals()?;
        if session
            .workspace_id
            .is_some_and(|workspace| removals.contains(&workspace))
        {
            return Err(DesktopError::worktree_removing());
        }
        // Reserve the slot and start the thread under one lock hold, so two
        // racing calls cannot both pass the limits. Starting a thread does not
        // block; the thread waits for this lock only to store its cancel token.
        let mut turns = inner.lock_turns()?;
        if turns.is_closed() {
            return Err(DesktopError::shutting_down());
        }
        if turns.is_running(session_id) {
            return Err(DesktopError::turn_running());
        }
        if turns.running_count() >= MAX_RUNNING_TURNS {
            return Err(DesktopError::too_many_turns());
        }
        let handle = spawn_turn(inner, job)?;
        turns.insert_running(session_id, handle, awaited, claude_code.is_some());
        drop(turns);
        drop(removals);
        Ok(status_of(
            session_id,
            Some(&SlotState::Running {
                cancel_requested: false,
                cancel: None,
            }),
        ))
    }

    /// The state of a session's chat turn.
    ///
    /// Reaps finished turn threads first. A session this service has no record
    /// of is `idle`. A finished result stays until the next `chat_send` for the
    /// session.
    ///
    /// # Errors
    ///
    /// `internal` when the service state is unavailable.
    pub fn chat_status(&self, request: SessionRequest) -> Result<ChatStatus, DesktopError> {
        self.inner.reap()?;
        self.read_status(request.session_id)
    }

    /// Request cooperative cancellation of a running turn.
    ///
    /// Every turn, text-only or tool-enabled, streamed or not, hands its
    /// cancel token to the slot before its first model request, including the
    /// compaction requests before a turn (ADR-0051). A request is then seen at
    /// once: the model or compaction request in flight stops within about
    /// 25 ms, and the turn ends as `failed` with the error code `cancelled`
    /// (ADR-0050). A tool-enabled turn also checks the token between model
    /// rounds and tool calls. A cancel that arrives before the token is acted
    /// on when the token is handed over, which ends the turn before it is
    /// recorded. `cancelling` is reported only once a cancel token exists.
    ///
    /// # Errors
    ///
    /// `internal` when the service state is unavailable.
    pub fn chat_cancel(&self, request: SessionRequest) -> Result<ChatStatus, DesktopError> {
        self.inner.lock_turns()?.request_cancel(request.session_id);
        self.inner.reap()?;
        self.read_status(request.session_id)
    }

    /// Register the one chat event subscriber, replacing any earlier one, and
    /// replay the preview of every running turn (ADR-0049).
    ///
    /// The earlier subscriber receives nothing more. The replay holds, for each
    /// running turn that has started a model request, `request_started`, the
    /// text so far as `delta` events, and `preview_truncated` when the bound was
    /// reached, in ascending session order. Later events follow in order.
    ///
    /// Events are sent while the service's event lock is held, so the sink must
    /// return quickly, must not block, and must not call back into the service.
    /// A sink that returns `false` is dropped; no event is sent until the next
    /// subscription. No event or preview text is logged.
    ///
    /// # Errors
    ///
    /// `internal` when the event state is unavailable (a poisoned lock). Turn
    /// threads meet the same condition by dropping events; their turns are not
    /// affected.
    pub fn chat_subscribe(&self, sink: ChatEventSink) -> Result<(), DesktopError> {
        self.inner.lock_events()?.subscribe(sink);
        Ok(())
    }

    /// Register the one approval-wait observer, replacing any earlier one
    /// (ADR-0105). Turns started afterwards call it on their own thread each
    /// time they start waiting for an approval decision; a turn already
    /// running keeps the observer it started with. The observer must return
    /// promptly, must not panic, and must not call this service. It is told
    /// only that a wait began and can approve nothing.
    ///
    /// # Errors
    ///
    /// `internal` when the service state is unavailable.
    pub fn set_approval_wait_observer(&self, observer: WaitObserver) -> Result<(), DesktopError> {
        *self
            .inner
            .approval_wait_observer
            .lock()
            .map_err(|_| DesktopError::poisoned())? = Some(observer);
        Ok(())
    }

    /// Request cancellation of every running turn and wait up to `grace` for
    /// the turn threads to finish, polling for completion.
    ///
    /// Returns without waiting past `grace`. Every model and compaction
    /// request stops within about 25 ms (ADR-0051), so a turn waiting on the
    /// model finishes inside the grace period and leaves no open turn. A turn
    /// in a step that cannot be interrupted, such as a read, list, or edit tool
    /// call, can outlast the grace period: it is reported in `still_running`
    /// and may leave its journal with an open turn, which the operator can
    /// close later with the interrupt command. While a Claude Code turn runs,
    /// the wait is at least core's 30-second `CLAUDE_CODE_TURN_STOP_WAIT`,
    /// so its process tree can stop and be observed ended (ADR-0111). Every
    /// running review start is cancelled first and joined within the same
    /// grace period; one that is left is reported in `review_starts_still_running`.
    /// After shutdown, `chat_send` and `review_start` are refused.
    pub fn shutdown(&self, grace: Duration) -> ShutdownReport {
        // Review starts are cancelled before anything else: the table closes,
        // so none begins, and every running one is asked to stop fetching.
        let starts = self.inner.begin_shutdown_review_starts(grace);
        // Turns are stopped next: the table closes and every turn is asked to
        // cancel, so none starts, and none goes on sending model requests and
        // dispatching tools, while the terminals are closed. The grace period
        // for them counts from that request.
        let begun = self.inner.begin_shutdown_turns(grace);
        // Terminals hang up next and are ended within their own short grace
        // period, so a shell never outlives the application (ADR-0124). A
        // shell that the operating system did not end in that time is
        // reported, not hidden.
        let shells_still_running = self.inner.close_terminals();
        // The starts are joined before the turns are waited for, within the
        // grace period that began when they were cancelled.
        let review_starts_still_running = self.inner.finish_shutdown_review_starts(starts);
        let mut report = self.inner.finish_shutdown_turns(begun);
        report.shells_still_running = shells_still_running;
        report.review_starts_still_running = review_starts_still_running;
        // No turn starts after shutdown, so the observer is no longer needed.
        // Dropping it ends the cycle a shell observer may form with this
        // service. A poisoned lock is recovered: the value is a whole `Option`.
        self.inner
            .approval_wait_observer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        report
    }

    fn read_status(&self, session_id: Uuid) -> Result<ChatStatus, DesktopError> {
        let turns = self.inner.lock_turns()?;
        Ok(status_of(
            session_id,
            turns.slot(session_id).map(|slot| &slot.state),
        ))
    }
}

/// Read a provider's model list, or offer the fixed aliases for Claude Code.
pub(super) fn models_for_connection(
    resolved: &SessionConnection,
) -> Result<Vec<ModelChoice>, DesktopError> {
    if resolved.claude_code.is_some() {
        return Ok(CLAUDE_CODE_MODELS
            .iter()
            .map(|alias| ModelChoice {
                id: (*alias).to_owned(),
                cloud_tag: false,
            })
            .collect());
    }
    Ok(list_connection_models(&resolved.connection)
        .map_err(|error| DesktopError::from_app(&error))?
        .into_iter()
        .map(|model| ModelChoice {
            id: model.id,
            cloud_tag: model.cloud_tag,
        })
        .collect())
}

/// Refuse early when a turn for the session runs or the running limit is hit.
fn check_slot(inner: &Inner, session_id: Uuid) -> Result<(), DesktopError> {
    let turns = inner.lock_turns()?;
    if turns.is_closed() {
        return Err(DesktopError::shutting_down());
    }
    if turns.is_running(session_id) {
        return Err(DesktopError::turn_running());
    }
    if turns.running_count() >= MAX_RUNNING_TURNS {
        return Err(DesktopError::too_many_turns());
    }
    Ok(())
}

/// Parse the turn's skill names and check the selection shape (at most four,
/// none repeated). Whether each is registered and enabled for the session's
/// workspace is decided by the turn itself, which loads them from core.
fn selected_skills(names: &[String]) -> Result<Vec<SkillName>, DesktopError> {
    if names.len() > MAX_SELECTED_SKILLS {
        return Err(DesktopError::invalid_request(format!(
            "Select at most {MAX_SELECTED_SKILLS} skills for one turn."
        )));
    }
    let parsed = names
        .iter()
        .map(|name| {
            SkillName::new(name)
                .map_err(|_| DesktopError::invalid_request("A skill name is not valid."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    validate_skill_selection(&parsed).map_err(|error| DesktopError::from_app(&error))?;
    Ok(parsed)
}

fn chat_settings(settings: ChatSettingsDto, endpoint: String) -> ChatSettings {
    ChatSettings {
        endpoint,
        model: settings.model,
        context_tokens: settings.context_tokens,
        max_output_tokens: settings.max_output_tokens,
        max_tool_calls: settings.max_tool_calls,
        turn_timeout_seconds: settings.turn_timeout_seconds,
        request_timeout_seconds: settings.request_timeout_seconds,
        instructions: settings.instructions,
        compact_threshold: settings.compact_threshold,
        auto_compact: settings.auto_compact,
        reasoning_effort: settings.reasoning_effort,
    }
}

/// The wire status of a slot, or `idle` when there is none.
fn status_of(session_id: Uuid, state: Option<&SlotState>) -> ChatStatus {
    let (state, outcome, error) = match state {
        None => (ChatState::Idle, None, None),
        Some(SlotState::Running {
            cancel_requested,
            cancel,
        }) => (
            if *cancel_requested && cancel.is_some() {
                ChatState::Cancelling
            } else {
                ChatState::Running
            },
            None,
            None,
        ),
        Some(SlotState::Finished(result)) => match result.as_ref() {
            Ok(outcome) => (ChatState::Completed, Some(outcome.clone()), None),
            Err(error) => (ChatState::Failed, None, Some(error.clone())),
        },
    };
    ChatStatus {
        session_id,
        state,
        outcome,
        error,
    }
}

impl Inner {
    /// A copy of the registered approval-wait observer, if any (ADR-0105).
    /// The lock is held only to clone it.
    fn current_approval_wait_observer(&self) -> Result<Option<WaitObserver>, DesktopError> {
        Ok(self
            .approval_wait_observer
            .lock()
            .map_err(|_| DesktopError::poisoned())?
            .clone())
    }
}
