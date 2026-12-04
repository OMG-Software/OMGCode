//! The table of chat turns and the thread that runs each one.
//!
//! A turn owns, for its whole life, the journal handle, the validated clients,
//! and the server token, all on its own thread. The table holds only what other
//! threads need: the state, the cancel token, and the `JoinHandle`. The table
//! lock is held for short bookkeeping and never while the turn runs, while a
//! thread is joined, or while the index is refreshed.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use omgcode_core::control::CLAUDE_CODE_TURN_STOP_WAIT;
use omgcode_core::session::SessionJournal;
use omgcode_core::skills::SkillName;
use omgcode_core::turn::{ApprovalWaitSlot, AwaitedCall, CancelToken};
use uuid::Uuid;

use super::Inner;
use super::error::DesktopError;
use super::wire::{ChatOutcome, ContextMeterDto, ToolsMode};
use crate::{
    ChatClients, ChatHooks, ChatSettings, ChatStreamEvent, ChatTurnInput, ChatTurnOutput, LmToken,
    run_chat_turn_with_clients,
};

/// Most chat turns that run at once.
pub(super) const MAX_RUNNING_TURNS: usize = 2;
/// Most finished results kept; the oldest is evicted first.
pub(super) const MAX_FINISHED_TURNS: usize = 64;
/// Name of every turn thread.
pub(super) const TURN_THREAD_NAME: &str = "omgcode-turn";
/// How often shutdown checks whether turn threads have finished.
const SHUTDOWN_POLL: Duration = Duration::from_millis(10);
/// Message of a turn thread that ended without recording a result.
const STOPPED_UNEXPECTEDLY: &str = "The chat turn stopped unexpectedly.";

/// Turns that shutdown has asked to stop: how many were in flight, and when the
/// wait for them ends.
pub(super) struct TurnShutdown {
    in_flight: usize,
    deadline: Option<Instant>,
}

/// What happened to the threads that were in flight when shutdown began.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShutdownReport {
    /// Turn threads that were in flight at the start and have finished.
    pub finished: usize,
    /// Turn threads still running when the grace period ended. Every model
    /// request, streamed or not, and every compaction request is interrupted
    /// by the cancel request (ADR-0051), so this is a turn in a step that
    /// cannot be interrupted, such as a read, list, or edit tool call, or one
    /// that has not yet handed over its token. Such a thread may still be
    /// waiting; its journal may be left with an open turn.
    pub still_running: usize,
    /// Terminal shells not confirmed gone when the terminals were closed: a
    /// shell that outlived its kill and its grace period, or one from a start
    /// that failed after it had begun, whose end could not be confirmed. It is
    /// the operating system that did not end them (ADR-0124).
    pub shells_still_running: usize,
    /// Pull request review starts still running when the grace period ended.
    /// Shutdown cancels each one before it cancels turns, and a start in a
    /// step that cannot be interrupted, such as writing the review's session,
    /// can outlast the grace period. Its review is closed and its folder
    /// deleted when it ends, or left for the next start's sweep (ADR-0144).
    pub review_starts_still_running: usize,
}

/// Where one session's turn stands.
pub(super) enum SlotState {
    /// The turn is running.
    Running {
        /// A cancel was requested (it may have no token to act on yet).
        cancel_requested: bool,
        /// The turn's cancel token, once the turn has handed it over. Every
        /// turn hands one over before its first model request (ADR-0051).
        cancel: Option<CancelToken>,
    },
    /// The turn ended.
    Finished(Box<Result<ChatOutcome, DesktopError>>),
}

/// One session's slot.
pub(super) struct Slot {
    pub(super) state: SlotState,
    /// The turn thread, until it is joined.
    handle: Option<JoinHandle<()>>,
    /// The call the running turn waits on, shared with the turn thread.
    awaited: ApprovalWaitSlot,
    /// Whether the turn runs through a Claude Code connection, whose process
    /// can take longer to stop than shutdown's grace (ADR-0111).
    claude_code: bool,
    /// Order in which finished slots were finished; smaller is older.
    finished_order: u64,
}

/// All slots, keyed by session.
#[derive(Default)]
pub(super) struct TurnTable {
    slots: HashMap<Uuid, Slot>,
    next_order: u64,
    /// Set by shutdown; no new turn starts afterwards.
    closed: bool,
}

impl TurnTable {
    pub(super) const fn is_closed(&self) -> bool {
        self.closed
    }

    pub(super) fn slot(&self, session_id: Uuid) -> Option<&Slot> {
        self.slots.get(&session_id)
    }

    pub(super) fn is_running(&self, session_id: Uuid) -> bool {
        self.slots
            .get(&session_id)
            .is_some_and(|slot| matches!(slot.state, SlotState::Running { .. }))
    }

    /// The call the session's running turn waits on, if it is waiting.
    pub(super) fn awaited_call(&self, session_id: Uuid) -> Option<AwaitedCall> {
        self.slots
            .get(&session_id)
            .filter(|slot| matches!(slot.state, SlotState::Running { .. }))
            .and_then(|slot| slot.awaited.current())
    }

    pub(super) fn running_ids(&self) -> HashSet<Uuid> {
        self.slots
            .iter()
            .filter(|(_, slot)| matches!(slot.state, SlotState::Running { .. }))
            .map(|(id, _)| *id)
            .collect()
    }

    pub(super) fn running_count(&self) -> usize {
        self.slots
            .values()
            .filter(|slot| matches!(slot.state, SlotState::Running { .. }))
            .count()
    }

    /// Whether a thread not joined yet runs a Claude Code turn.
    fn claude_code_unjoined(&self) -> bool {
        self.slots
            .values()
            .any(|slot| slot.claude_code && slot.handle.is_some())
    }

    /// Slots whose thread has not been joined yet.
    fn unjoined_count(&self) -> usize {
        self.slots
            .values()
            .filter(|slot| slot.handle.is_some())
            .count()
    }

    /// Insert a running slot, replacing a finished one for the same session and
    /// evicting the oldest joined finished slots beyond the bound.
    pub(super) fn insert_running(
        &mut self,
        session_id: Uuid,
        handle: JoinHandle<()>,
        awaited: ApprovalWaitSlot,
        claude_code: bool,
    ) {
        self.slots.insert(
            session_id,
            Slot {
                state: SlotState::Running {
                    cancel_requested: false,
                    cancel: None,
                },
                handle: Some(handle),
                awaited,
                claude_code,
                finished_order: 0,
            },
        );
        loop {
            let mut finished: Vec<(Uuid, u64)> = self
                .slots
                .iter()
                .filter(|(_, slot)| {
                    matches!(slot.state, SlotState::Finished(_)) && slot.handle.is_none()
                })
                .map(|(id, slot)| (*id, slot.finished_order))
                .collect();
            if finished.len() <= MAX_FINISHED_TURNS {
                return;
            }
            finished.sort_by_key(|(_, order)| *order);
            match finished.first() {
                Some((oldest, _)) => {
                    self.slots.remove(oldest);
                }
                None => return,
            }
        }
    }

    /// Record a cancel request. Returns without effect for a slot that is not running.
    pub(super) fn request_cancel(&mut self, session_id: Uuid) {
        if let Some(Slot {
            state:
                SlotState::Running {
                    cancel_requested,
                    cancel,
                },
            ..
        }) = self.slots.get_mut(&session_id)
        {
            *cancel_requested = true;
            if let Some(token) = cancel {
                token.cancel();
            }
        }
    }

    /// Request cancellation of every running turn.
    fn request_cancel_all(&mut self) {
        for slot in self.slots.values_mut() {
            if let SlotState::Running {
                cancel_requested,
                cancel,
            } = &mut slot.state
            {
                *cancel_requested = true;
                if let Some(token) = cancel {
                    token.cancel();
                }
            }
        }
    }

    /// Store the turn's cancel token, acting on an earlier request.
    fn store_cancel_token(&mut self, session_id: Uuid, token: CancelToken) {
        if let Some(Slot {
            state:
                SlotState::Running {
                    cancel_requested,
                    cancel,
                },
            ..
        }) = self.slots.get_mut(&session_id)
        {
            if *cancel_requested {
                token.cancel();
            }
            *cancel = Some(token);
        }
    }

    /// End a running slot with `result`.
    pub(super) fn finish(&mut self, session_id: Uuid, result: Result<ChatOutcome, DesktopError>) {
        let order = self.next_order;
        if let Some(slot) = self.slots.get_mut(&session_id)
            && matches!(slot.state, SlotState::Running { .. })
        {
            slot.state = SlotState::Finished(Box::new(result));
            slot.finished_order = order;
            self.next_order = order.saturating_add(1);
        }
    }
}

impl Inner {
    /// Join turn threads that have finished.
    ///
    /// Handles are taken out under the lock and joined after it is released. A
    /// thread that panicked leaves its slot `running`, so it is recorded as
    /// `failed` with `internal`.
    pub(super) fn reap(&self) -> Result<(), DesktopError> {
        let finished: Vec<(Uuid, JoinHandle<()>)> = {
            let mut turns = self.lock_turns()?;
            let ids: Vec<Uuid> = turns
                .slots
                .iter()
                .filter(|(_, slot)| slot.handle.as_ref().is_some_and(JoinHandle::is_finished))
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| {
                    turns
                        .slots
                        .get_mut(&id)
                        .and_then(|slot| slot.handle.take())
                        .map(|handle| (id, handle))
                })
                .collect()
        };
        for (session_id, handle) in finished {
            // The thread already finished, so this join returns at once.
            if handle.join().is_err() {
                self.lock_turns()?.finish(
                    session_id,
                    Err(DesktopError::internal(STOPPED_UNEXPECTEDLY)),
                );
            }
        }
        Ok(())
    }

    /// Close the turn table and request cancellation of every turn, which is
    /// the first half of shutting turns down. It is done before anything else
    /// that shutdown waits for, so no turn starts, and none goes on sending model
    /// requests and dispatching tools, while terminals are closed. While a Claude
    /// Code turn runs, the wait is at least [`CLAUDE_CODE_TURN_STOP_WAIT`], so its
    /// process tree can stop and be observed ended (ADR-0111). `None` for a table
    /// that cannot be inspected.
    pub(super) fn begin_shutdown_turns(&self, grace: Duration) -> Option<TurnShutdown> {
        let started = Instant::now();
        // A poisoned table cannot be inspected or cancelled; nothing is known to
        // be finished.
        let mut turns = self.lock_turns().ok()?;
        turns.closed = true;
        turns.request_cancel_all();
        let grace = if turns.claude_code_unjoined() {
            grace.max(CLAUDE_CODE_TURN_STOP_WAIT)
        } else {
            grace
        };
        Some(TurnShutdown {
            in_flight: turns.unjoined_count(),
            deadline: started.checked_add(grace),
        })
    }

    /// Wait for the turns that [`Self::begin_shutdown_turns`] cancelled, up to
    /// the grace period counted from the cancel request, and report.
    pub(super) fn finish_shutdown_turns(&self, begun: Option<TurnShutdown>) -> ShutdownReport {
        let Some(TurnShutdown {
            in_flight,
            deadline,
        }) = begun
        else {
            return ShutdownReport {
                finished: 0,
                still_running: 0,
                shells_still_running: 0,
                review_starts_still_running: 0,
            };
        };
        let mut remaining = in_flight;
        loop {
            if self.reap().is_err() {
                break;
            }
            remaining = self
                .lock_turns()
                .map_or(remaining, |turns| turns.unjoined_count());
            let expired = deadline.is_none_or(|limit| Instant::now() >= limit);
            if remaining == 0 || expired {
                break;
            }
            thread::sleep(SHUTDOWN_POLL);
        }
        ShutdownReport {
            finished: in_flight.saturating_sub(remaining),
            still_running: remaining,
            shells_still_running: 0,
            review_starts_still_running: 0,
        }
    }

    /// Hand the turn's cancel token to the slot.
    fn hand_over_cancel_token(&self, session_id: Uuid, token: CancelToken) {
        // A poisoned table is reported to every caller of the service; the
        // turn simply cannot be cancelled and runs to its deadline.
        if let Ok(mut turns) = self.lock_turns() {
            turns.store_cancel_token(session_id, token);
        }
    }

    /// Record the end of a turn.
    fn record_finish(&self, session_id: Uuid, result: Result<ChatOutcome, DesktopError>) {
        // A poisoned table is reported to every caller of the service; the
        // thread has nothing left to do either way.
        if let Ok(mut turns) = self.lock_turns() {
            turns.finish(session_id, result);
        }
    }
}

/// Everything a turn thread owns.
pub(super) struct TurnJob {
    pub(super) session_id: Uuid,
    pub(super) path: PathBuf,
    pub(super) message: String,
    pub(super) settings: ChatSettings,
    pub(super) token: Option<LmToken>,
    pub(super) clients: ChatClients,
    /// Skills the operator selected for this turn only. The turn loads them
    /// from core and refuses the turn when one is not enabled (ADR-0057).
    pub(super) skills: Vec<SkillName>,
    /// Where the turn publishes the call it waits on (ADR-0063). The slot in
    /// the turn table holds a clone, so a review can read it.
    pub(super) approval_wait: ApprovalWaitSlot,
}

/// Start the turn thread.
///
/// The caller holds the `turns` lock; the thread does not need it until it
/// stores its cancel token, so it waits there briefly if it is fast.
pub(super) fn spawn_turn(inner: &Arc<Inner>, job: TurnJob) -> Result<JoinHandle<()>, DesktopError> {
    let worker = Arc::clone(inner);
    thread::Builder::new()
        .name(TURN_THREAD_NAME.to_owned())
        .spawn(move || run_turn(&worker, job))
        .map_err(|_| DesktopError::internal("The chat turn could not be started."))
}

/// Ends a turn exactly once: records its result, then pushes `finished`.
///
/// Created at the top of the thread body. [`complete`](Self::complete) records
/// the result in the turn table and only then tells the event hub, so a caller
/// that reads `chat_status` after a `finished` event never sees `running`. If
/// the guard is dropped without completing, the thread is unwinding from a
/// panic: `Drop` records `internal` as the result first and then sends
/// `finished`, so the event is not lost. `Drop` takes locks only with
/// `if let Ok(..)`, so it cannot panic; a poisoned lock leaves the step undone.
///
/// The `turns` lock is released before the `events` lock is taken.
struct FinishGuard<'a> {
    inner: &'a Inner,
    session_id: Uuid,
    completed: bool,
}

impl<'a> FinishGuard<'a> {
    const fn new(inner: &'a Inner, session_id: Uuid) -> Self {
        Self {
            inner,
            session_id,
            completed: false,
        }
    }

    /// Record `result`, then push `finished`.
    fn complete(mut self, result: Result<ChatOutcome, DesktopError>) {
        self.completed = true;
        self.inner.record_finish(self.session_id, result);
        self.inner.events_finish(self.session_id);
    }
}

impl Drop for FinishGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.inner.record_finish(
                self.session_id,
                Err(DesktopError::internal(STOPPED_UNEXPECTEDLY)),
            );
            self.inner.events_finish(self.session_id);
        }
    }
}

/// The body of a turn thread.
fn run_turn(inner: &Inner, job: TurnJob) {
    let session_id = job.session_id;
    let guard = FinishGuard::new(inner, session_id);
    inner.events_begin(session_id);
    let result = execute(inner, &job);
    // The journal handle is gone, so the index can read the finished journal.
    // A failed refresh leaves the cache stale until the next listing refresh;
    // the journal remains the source of truth, so it is not a turn failure.
    drop(inner.with_index(|state| {
        state
            .index
            .refresh_session(session_id)
            .map_err(|error| DesktopError::from_index(&error))
    }));
    guard.complete(result);
}

/// Open the journal, run the turn, and drop the journal before returning.
fn execute(inner: &Inner, job: &TurnJob) -> Result<ChatOutcome, DesktopError> {
    let token = job.token.as_ref().map(LmToken::expose);
    let mut journal =
        SessionJournal::open(&job.path).map_err(|error| DesktopError::from_session(&error))?;
    let session_id = job.session_id;
    let mut hand_over = |cancel: CancelToken| inner.hand_over_cancel_token(session_id, cancel);
    let mut forward = |event: ChatStreamEvent<'_>| inner.events_stream(session_id, event);
    let mut hooks = ChatHooks {
        approval_wait: Some(job.approval_wait.clone()),
        cancel: None,
        on_cancel_token: Some(&mut hand_over),
        on_stream: if inner.stream {
            Some(&mut forward)
        } else {
            None
        },
    };
    let result = run_chat_turn_with_clients(
        &mut journal,
        &inner.data_root,
        &ChatTurnInput {
            message: &job.message,
            settings: &job.settings,
            token,
            skills: &job.skills,
            git_worker: inner.claude_code.relay.as_deref(),
        },
        &job.clients,
        &mut hooks,
    );
    drop(journal);
    match result {
        Ok(output) => Ok(outcome_of(&output)),
        Err(error) => {
            // Defence in depth: the application layer keeps the token out of
            // messages, and this removes it again if that ever failed.
            Err(DesktopError::from_app(&error).redacted(token))
        }
    }
}

/// Map a completed turn to the wire outcome.
fn outcome_of(output: &ChatTurnOutput) -> ChatOutcome {
    let context = output.context();
    let count =
        |value: Option<usize>| value.map_or(0, |count| u64::try_from(count).unwrap_or(u64::MAX));
    ChatOutcome {
        finish_reason: output.finish_reason().to_owned(),
        tools_mode: if output.tools_enabled() {
            ToolsMode::Enabled
        } else {
            ToolsMode::Disabled
        },
        tools_disabled_reason: output.disabled_reason().map(str::to_owned),
        rounds: count(output.rounds()),
        tool_calls: count(output.tool_calls()),
        withheld_tool_results: u64::try_from(output.withheld_tool_results()).unwrap_or(u64::MAX),
        context: Some(ContextMeterDto {
            estimated_tokens: context.estimated_input_tokens(),
            trigger_tokens: context.effective_trigger(),
            context_tokens: context.context_tokens(),
            compacted: context.compaction().is_some(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::wire::ChatEvent;
    use super::super::{ChatEventSink, DesktopConfig, DesktopService};
    use super::*;
    use crate::TokenSource;

    /// What the sink saw at each `finished` event: whether the table still
    /// held the slot as running, and a record of every event.
    struct Seen {
        events: Vec<ChatEvent>,
        running_at_finished: Vec<bool>,
    }

    fn service_with_slot(session_id: Uuid) -> (tempfile::TempDir, DesktopService) {
        let directory = tempfile::tempdir().expect("data root");
        let service = DesktopService::open(DesktopConfig {
            data_root: directory.path().to_path_buf(),
            endpoint: "http://127.0.0.1:1/v1".to_owned(),
            token_source: TokenSource::Environment,
            stream: true,
            claude_code: crate::desktop::ClaudeCodeHost::default(),
        })
        .expect("open service");
        let handle = thread::spawn(|| ());
        service.inner.lock_turns().expect("turns").insert_running(
            session_id,
            handle,
            ApprovalWaitSlot::new(),
            false,
        );
        (directory, service)
    }

    /// Subscribe a sink that notes the table state when `finished` arrives.
    ///
    /// The sink takes the `turns` lock while the hub lock is held. Production
    /// code never does; the test relies on the guard having released `turns`
    /// before it sends `finished`.
    fn watch(service: &DesktopService) -> Arc<Mutex<Seen>> {
        let seen = Arc::new(Mutex::new(Seen {
            events: Vec::new(),
            running_at_finished: Vec::new(),
        }));
        let writer = Arc::clone(&seen);
        let inner = Arc::clone(&service.inner);
        let sink: ChatEventSink = Box::new(move |event| {
            let mut log = writer.lock().expect("log");
            if let ChatEvent::Finished { session_id } = event {
                let running = inner
                    .lock_turns()
                    .map(|turns| turns.is_running(*session_id))
                    .expect("turns");
                log.running_at_finished.push(running);
            }
            log.events.push(event.clone());
            true
        });
        service.chat_subscribe(sink).expect("subscribe");
        seen
    }

    #[test]
    fn completing_records_the_result_and_then_sends_finished() {
        // Given a running slot and a subscriber.
        let session_id = Uuid::from_u128(7);
        let (_directory, service) = service_with_slot(session_id);
        let seen = watch(&service);
        service.inner.events_begin(session_id);

        // When the guard completes with an error result.
        FinishGuard::new(&service.inner, session_id)
            .complete(Err(DesktopError::internal("recorded result")));

        // Then the slot holds that result, and it was no longer running when
        // `finished` was sent.
        let table = service.inner.lock_turns().expect("turns");
        match table.slot(session_id).map(|slot| &slot.state) {
            Some(SlotState::Finished(result)) => {
                let error = result.as_ref().as_ref().expect_err("the given error");
                assert_eq!(error.message(), "recorded result");
            }
            _ => panic!("the slot is not finished"),
        }
        drop(table);
        let log = seen.lock().expect("log");
        assert_eq!(log.events, [ChatEvent::Finished { session_id }]);
        assert_eq!(log.running_at_finished, [false]);
    }

    #[test]
    fn dropping_an_uncompleted_guard_records_internal_and_then_sends_finished() {
        // Given a running slot and a subscriber.
        let session_id = Uuid::from_u128(8);
        let (_directory, service) = service_with_slot(session_id);
        let seen = watch(&service);
        service.inner.events_begin(session_id);

        // When the guard is dropped without completing, as in an unwind.
        {
            let _guard = FinishGuard::new(&service.inner, session_id);
        }

        // Then the slot holds `internal` and `finished` followed it.
        let table = service.inner.lock_turns().expect("turns");
        match table.slot(session_id).map(|slot| &slot.state) {
            Some(SlotState::Finished(result)) => {
                let error = result.as_ref().as_ref().expect_err("a failure");
                assert_eq!(error.code(), "internal");
                assert_eq!(error.message(), STOPPED_UNEXPECTEDLY);
            }
            _ => panic!("the slot is not finished"),
        }
        drop(table);
        let log = seen.lock().expect("log");
        assert_eq!(log.events, [ChatEvent::Finished { session_id }]);
        assert_eq!(log.running_at_finished, [false]);
    }
}
