//! Pull request reviews in the desktop service (ADR-0144,
//! [`docs/reviews.md`](../../../../docs/reviews.md) "Desktop").
//!
//! The `main` window lists the enabled review skills, starts a review from an
//! address, shows a start's progress, cancels it, shows what a review is about,
//! and removes a review. This module orders calls to core and shapes their
//! results; it grants nothing and decides nothing. Core parses the address,
//! sends every request to the host through its one client, writes the review
//! folder, and records the review.
//!
//! # Starting
//!
//! A start runs on its own named thread (`omgcode-review-start`) with a
//! `CancelToken` and a `FetchProgress` that the table shares with the thread.
//! At most two starts run at once; a third is refused with `busy`. The table
//! keeps at most 16 finished operations and evicts the oldest first. The
//! thread holds no service lock and no open settings store while it waits for
//! the host: core opens the store only to plan and, later, to record, and
//! releases it before every request.
//!
//! A start that was given the new-session dialog's choice redeems it only
//! after the fetch, inside core's `prepare` step, so a failed fetch does not
//! use up the confirmed provider setup. The settings-change flag is taken then
//! and kept until core has published the session's journal, as for an ordinary
//! session with a provider choice. A setup that has expired by then fails the
//! start: the review is closed and its folder deleted, and the operator
//! starts again.
//!
//! Every error text a start reports is fixed: the code and message of a core
//! [`ReviewError`](StartError), or the fixed text of a [`DesktopError`]. Nothing
//! a host or a pull request said reaches an error.
//!
//! # Shutdown
//!
//! [`DesktopService::shutdown`] closes the table, so no start begins, and
//! cancels every running start before it cancels turns. It joins the starts
//! within the grace period; the ones still running are reported.
//!
//! # Removing
//!
//! [`DesktopService::review_remove`] confirms natively, writes core's closing
//! record, then stops the review's turns and deletes its folder through
//! [`finish_closing`] with this service's own [`ReviewTurns`], and only then
//! records `review.closed` in the session's journal. No settings store and
//! no journal is held across the dialog or across the wait for turns. The
//! folder is deleted only by [`finish_closing`].

use std::collections::HashMap;
use std::sync::{Arc, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use omgcode_core::control::{ControlError, ReviewCloseReason};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::review::error::ReviewError as StartError;
use omgcode_core::review::fetch::FetchProgress;
use omgcode_core::review::start::{StartRequest, StartedReview, start_review};
use omgcode_core::review::summary::{ReviewSummary, read_summary, summary_scope};
use omgcode_core::review::url::{MAX_URL_BYTES, UrlRefusal};
use omgcode_core::session::{ReviewEntry, SessionInspection, SessionJournal, TranscriptEntryKind};
use omgcode_core::session_index::{ArchiveView, SessionQuery, SessionSort};
use omgcode_core::skills::{SkillName, SkillPurpose};
use omgcode_core::turn::{CancelToken, display_safe, display_safe_line};
use uuid::Uuid;

use super::error::DesktopError;
use super::sessions::refreshed_summary;
use super::settings_changes::{ChangeGuard, Confirmation, SettingsPrompt, confirm};
use super::wire::{
    ReviewInfoView, ReviewOperation, ReviewOperationError, ReviewOperationRequest,
    ReviewOperationState, ReviewProgressView, ReviewRemoveResult, ReviewSkillList, ReviewSkillView,
    ReviewStartRequest, SessionRequest, SessionSetupChoice,
};
use super::{DesktopService, Inner};
use crate::review_close::{ReviewTurns, finish_closing};

/// Most review starts that run at once.
const MAX_RUNNING_STARTS: usize = 2;
/// Most finished operations kept; the oldest is evicted first.
const MAX_FINISHED_STARTS: usize = 16;
/// Name of every start thread.
const START_THREAD_NAME: &str = "omgcode-review-start";
/// How often shutdown checks whether start threads have finished.
const SHUTDOWN_POLL: Duration = Duration::from_millis(10);
/// How long a start waits for another settings change to end before it gives
/// up redeeming its provider choice.
const SETTINGS_WAIT: Duration = Duration::from_secs(10);
/// Pause between attempts to take the settings-change flag.
const SETTINGS_POLL: Duration = Duration::from_millis(50);
/// How often removing a review checks whether its turns have ended.
const STOP_POLL: Duration = Duration::from_millis(25);
/// Most characters of a skill description the start dialog shows.
const MAX_SHOWN_DESCRIPTION_CHARS: usize = 300;
/// Most sessions one listing of a review's sessions reads.
const LISTING_LIMIT: usize = 5000;
/// Code and message of a start thread that ended without recording a result.
const STOPPED_CODE: &str = "internal";
const STOPPED_MESSAGE: &str = "The review start stopped unexpectedly.";

/// Why a review start failed: core's own refusal, or the desktop's.
enum StartFailure {
    Review(StartError),
    Desktop(DesktopError),
}

impl From<StartError> for StartFailure {
    fn from(error: StartError) -> Self {
        Self::Review(error)
    }
}

impl From<DesktopError> for StartFailure {
    fn from(error: DesktopError) -> Self {
        Self::Desktop(error)
    }
}

/// Where one operation stands.
#[derive(Clone)]
enum OperationState {
    Running,
    /// The review exists; this is its session.
    Done(Uuid),
    Failed(ReviewOperationError),
    Cancelled,
}

/// One review start.
struct Operation {
    progress: Arc<FetchProgress>,
    cancel: CancelToken,
    state: OperationState,
    /// The start thread, until it is joined.
    handle: Option<JoinHandle<()>>,
    /// Order in which finished operations finished; smaller is older.
    finished_order: u64,
}

/// All operations, keyed by identifier.
#[derive(Default)]
pub(super) struct ReviewOps {
    operations: HashMap<Uuid, Operation>,
    next_order: u64,
    /// Set by shutdown; no start begins afterwards.
    closed: bool,
}

impl ReviewOps {
    fn running_count(&self) -> usize {
        self.operations
            .values()
            .filter(|operation| matches!(operation.state, OperationState::Running))
            .count()
    }

    /// Operations whose thread has not been joined yet.
    fn unjoined_count(&self) -> usize {
        self.operations
            .values()
            .filter(|operation| operation.handle.is_some())
            .count()
    }

    /// End a running operation with `state`. A finished one is left as it is.
    fn finish(&mut self, id: Uuid, state: OperationState) {
        let order = self.next_order;
        if let Some(operation) = self.operations.get_mut(&id)
            && matches!(operation.state, OperationState::Running)
        {
            operation.state = state;
            operation.finished_order = order;
            self.next_order = order.saturating_add(1);
        }
    }

    /// Evict the oldest joined finished operations beyond the bound.
    fn evict_finished(&mut self) {
        loop {
            let mut finished: Vec<(Uuid, u64)> = self
                .operations
                .iter()
                .filter(|(_, operation)| {
                    !matches!(operation.state, OperationState::Running)
                        && operation.handle.is_none()
                })
                .map(|(id, operation)| (*id, operation.finished_order))
                .collect();
            if finished.len() <= MAX_FINISHED_STARTS {
                return;
            }
            finished.sort_by_key(|(_, order)| *order);
            match finished.first() {
                Some((oldest, _)) => {
                    self.operations.remove(oldest);
                }
                None => return,
            }
        }
    }
}

/// Starts that shutdown has asked to stop: how many were in flight, and when
/// the wait for them ends.
pub(super) struct StartShutdown {
    in_flight: usize,
    deadline: Option<Instant>,
}

impl Inner {
    fn lock_review_ops(&self) -> Result<MutexGuard<'_, ReviewOps>, DesktopError> {
        self.review_ops.lock().map_err(|_| DesktopError::poisoned())
    }

    /// Join start threads that have finished. A thread that panicked leaves its
    /// operation running, so it is recorded as failed with `internal`.
    fn reap_review_starts(&self) -> Result<(), DesktopError> {
        let finished: Vec<(Uuid, JoinHandle<()>)> = {
            let mut ops = self.lock_review_ops()?;
            let ids: Vec<Uuid> = ops
                .operations
                .iter()
                .filter(|(_, operation)| {
                    operation
                        .handle
                        .as_ref()
                        .is_some_and(JoinHandle::is_finished)
                })
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| {
                    ops.operations
                        .get_mut(&id)
                        .and_then(|operation| operation.handle.take())
                        .map(|handle| (id, handle))
                })
                .collect()
        };
        for (id, handle) in finished {
            // The thread already finished, so this join returns at once.
            if handle.join().is_err() {
                self.lock_review_ops()?.finish(
                    id,
                    OperationState::Failed(ReviewOperationError {
                        code: STOPPED_CODE.to_owned(),
                        message: STOPPED_MESSAGE.to_owned(),
                    }),
                );
            }
        }
        self.lock_review_ops()?.evict_finished();
        Ok(())
    }

    /// The title, author, and state in an open review's manifest, read with the
    /// settings store released, or `None` when the review is closed, its folder
    /// is not the recorded one, or its manifest is not the one it started
    /// with. The header then shows no title; nothing else is lost.
    fn review_summary(&self, review_id: Uuid, manifest_sha256: &str) -> Option<ReviewSummary> {
        let id: WorkspaceId = review_id.to_string().parse().ok()?;
        let scope = {
            let store = self.open_control().ok()??;
            summary_scope(&store, id).ok()?
        };
        read_summary(&scope, manifest_sha256).ok()
    }

    /// Record how a start ended.
    fn record_review_finish(&self, id: Uuid, state: OperationState) {
        // A poisoned table is reported to every caller of the service; the
        // thread has nothing left to do either way.
        if let Ok(mut ops) = self.lock_review_ops() {
            ops.finish(id, state);
        }
    }

    /// Cancel every running start, without closing the table. A start does not
    /// name its host here, and it sends authenticated requests with a token it
    /// loaded when it began, so the removal or the re-keying of any review host
    /// ends them all: the operator starts the review again. It is called once
    /// the change is recorded, and never for one that core refused. The cancel
    /// is cooperative: a start sends at most the request it is in. A start past
    /// its last check records its review unless the host is gone, which core's
    /// own re-check refuses; after a replaced token the review reads the new one.
    pub(super) fn cancel_review_starts(&self) {
        // A poisoned table is reported to every caller of the service; there
        // is nothing to cancel in it.
        if let Ok(ops) = self.lock_review_ops() {
            for operation in ops.operations.values() {
                if matches!(operation.state, OperationState::Running) {
                    operation.cancel.cancel();
                }
            }
        }
    }

    /// Close the table and cancel every running start, which is the first half
    /// of shutting starts down. `None` for a table that cannot be inspected.
    pub(super) fn begin_shutdown_review_starts(&self, grace: Duration) -> Option<StartShutdown> {
        let started = Instant::now();
        let mut ops = self.lock_review_ops().ok()?;
        ops.closed = true;
        for operation in ops.operations.values() {
            if matches!(operation.state, OperationState::Running) {
                operation.cancel.cancel();
            }
        }
        Some(StartShutdown {
            in_flight: ops.unjoined_count(),
            deadline: started.checked_add(grace),
        })
    }

    /// Wait for the starts that [`Self::begin_shutdown_review_starts`]
    /// cancelled, up to the grace period counted from the cancel request.
    /// Returns how many are still running.
    pub(super) fn finish_shutdown_review_starts(&self, begun: Option<StartShutdown>) -> usize {
        let Some(StartShutdown {
            in_flight,
            deadline,
        }) = begun
        else {
            return 0;
        };
        let mut remaining = in_flight;
        loop {
            if self.reap_review_starts().is_err() {
                break;
            }
            remaining = self
                .lock_review_ops()
                .map_or(remaining, |ops| ops.unjoined_count());
            let expired = deadline.is_none_or(|limit| Instant::now() >= limit);
            if remaining == 0 || expired {
                break;
            }
            thread::sleep(SHUTDOWN_POLL);
        }
        remaining
    }
}

/// Start `work` on its own thread as a new operation.
///
/// # Errors
///
/// `shutting_down` after shutdown began, `busy` while two starts run, and
/// `internal` when the thread cannot be started.
fn spawn_operation(
    inner: &Arc<Inner>,
    work: impl FnOnce(&Inner, &FetchProgress, &CancelToken) -> Result<StartedReview, StartFailure>
    + Send
    + 'static,
) -> Result<ReviewOperation, DesktopError> {
    inner.reap_review_starts()?;
    let id = Uuid::new_v4();
    let progress = Arc::new(FetchProgress::default());
    let cancel = CancelToken::new();
    let mut ops = inner.lock_review_ops()?;
    if ops.closed {
        return Err(DesktopError::shutting_down());
    }
    if ops.running_count() >= MAX_RUNNING_STARTS {
        return Err(DesktopError::review_starts_running());
    }
    let worker = Arc::clone(inner);
    let thread_progress = Arc::clone(&progress);
    let thread_cancel = cancel.clone();
    let handle = thread::Builder::new()
        .name(START_THREAD_NAME.to_owned())
        .spawn(move || {
            let outcome = match work(worker.as_ref(), thread_progress.as_ref(), &thread_cancel) {
                Ok(started) => OperationState::Done(started.session_id),
                Err(StartFailure::Review(StartError::Cancelled)) => OperationState::Cancelled,
                Err(failure) => OperationState::Failed(failure_of(&failure)),
            };
            worker.record_review_finish(id, outcome);
        })
        .map_err(|_| DesktopError::internal("The review start could not begin."))?;
    ops.operations.insert(
        id,
        Operation {
            progress,
            cancel,
            state: OperationState::Running,
            handle: Some(handle),
            finished_order: 0,
        },
    );
    drop(ops);
    Ok(ReviewOperation { operation_id: id })
}

/// The fixed code and message of a failed start. A core refusal's text is a
/// static string or a number; nothing a host sent is in it.
fn failure_of(failure: &StartFailure) -> ReviewOperationError {
    match failure {
        StartFailure::Review(error) => ReviewOperationError {
            code: error.code().to_owned(),
            message: error.to_string(),
        },
        StartFailure::Desktop(error) => ReviewOperationError {
            code: error.code().to_owned(),
            message: error.message().to_owned(),
        },
    }
}

/// What the start dialog asked for.
struct StartJob {
    address: String,
    skill: SkillName,
    setup: Option<SessionSetupChoice>,
}

/// Run one start: core fetches the review and, before its session is visible,
/// calls back to redeem the dialog's provider choice.
fn run_start(
    inner: &Inner,
    job: StartJob,
    progress: &FetchProgress,
    cancel: &CancelToken,
) -> Result<StartedReview, StartFailure> {
    let StartJob {
        address,
        skill,
        setup,
    } = job;
    // Kept from the redemption until core has published the session, as
    // `session_create` keeps it.
    let mut guard: Option<ChangeGuard<'_>> = None;
    let started = start_review(
        &StartRequest {
            data_directory: &inner.data_root,
            address: &address,
            skill: &skill,
        },
        progress,
        cancel,
        |session_id| {
            if let Some(choice) = setup {
                guard = Some(take_settings_flag(inner, cancel)?);
                if let Some(record) = inner.take_session_setup(choice)? {
                    inner.update_session_record(session_id, |_| record)?;
                }
            }
            Ok::<(), StartFailure>(())
        },
    );
    drop(guard);
    started
}

/// Take the one-settings-change-at-a-time flag, waiting briefly for a change
/// that is running. No lock and no store is held while waiting.
fn take_settings_flag<'a>(
    inner: &'a Inner,
    cancel: &CancelToken,
) -> Result<ChangeGuard<'a>, DesktopError> {
    let deadline = Instant::now().checked_add(SETTINGS_WAIT);
    loop {
        match ChangeGuard::take(&inner.settings_change) {
            Ok(guard) => return Ok(guard),
            Err(error) => {
                let expired = deadline.is_none_or(|limit| Instant::now() >= limit);
                if expired || cancel.is_cancelled() {
                    return Err(error);
                }
                thread::sleep(SETTINGS_POLL);
            }
        }
    }
}

/// What the settings store says about a session's review.
pub(super) struct ReviewRef {
    /// The review's identifier, which is its workspace identifier.
    pub(super) review_id: Uuid,
    /// Whether the review has not been closed.
    pub(super) open: bool,
}

impl Inner {
    /// The review a session belongs to, or `None` for any other session. The
    /// settings store is opened and released inside this call.
    pub(super) fn find_review(&self, session_id: Uuid) -> Result<Option<ReviewRef>, DesktopError> {
        let Some((recorded, _)) = self.session_recorded_workspace(session_id)? else {
            return Ok(None);
        };
        let Some(store) = self.open_control()? else {
            return Ok(None);
        };
        let found = store
            .review_workspace_for(recorded)
            .map(|review| ReviewRef {
                review_id: *review.id().as_uuid(),
                open: review.is_active(),
            });
        drop(store);
        Ok(found)
    }

    /// Whether the session belongs to a review, open or closed.
    pub(super) fn is_review_session(&self, session_id: Uuid) -> Result<bool, DesktopError> {
        Ok(self.find_review(session_id)?.is_some())
    }

    /// The review a session's journal recorded, read through the index.
    fn review_of_session(&self, session_id: Uuid) -> Result<Option<Uuid>, DesktopError> {
        self.with_index(|state| {
            state
                .index
                .session(session_id)
                .map_err(|error| DesktopError::from_index(&error))?
                .map(|session| session.workspace_id)
                .ok_or_else(|| DesktopError::not_found("session"))
        })
    }

    /// Cancel every running turn of the sessions of `reviews` and wait up to
    /// `wait` for them to end. Returns the reviews of which no turn is left
    /// running, so a turn that does not end leaves only its own review's
    /// folder. A running turn that cannot be matched to a session is not a
    /// proof that no turn of a review runs, so it ends the wait with none
    /// returned.
    fn stop_review_turns(&self, reviews: &[Uuid], wait: Duration) -> Vec<Uuid> {
        let deadline = Instant::now().checked_add(wait);
        loop {
            if self.reap().is_err() {
                return Vec::new();
            }
            let running = match self.lock_turns() {
                Ok(turns) => turns.running_ids(),
                Err(_) => return Vec::new(),
            };
            let mut belonging = Vec::new();
            let mut held = Vec::new();
            for session_id in running {
                match self.review_of_session(session_id) {
                    Ok(Some(review)) if reviews.contains(&review) => {
                        belonging.push(session_id);
                        if !held.contains(&review) {
                            held.push(review);
                        }
                    }
                    Ok(_) => {}
                    Err(_) => return Vec::new(),
                }
            }
            let ended = || -> Vec<Uuid> {
                reviews
                    .iter()
                    .copied()
                    .filter(|review| !held.contains(review))
                    .collect()
            };
            if belonging.is_empty() {
                return ended();
            }
            match self.lock_turns() {
                Ok(mut turns) => {
                    for session_id in &belonging {
                        turns.request_cancel(*session_id);
                    }
                }
                Err(_) => return Vec::new(),
            }
            if deadline.is_none_or(|limit| Instant::now() >= limit) {
                return ended();
            }
            thread::sleep(STOP_POLL);
        }
    }

    /// The sessions whose journals recorded `review_id`, `known` included.
    fn sessions_of_review(&self, review_id: Uuid, known: Uuid) -> Result<Vec<Uuid>, DesktopError> {
        let mut found = vec![known];
        self.with_index(|state| {
            state.refresh_bounded(false)?;
            for view in [ArchiveView::Active, ArchiveView::Archived] {
                let listing = state
                    .index
                    .sessions(&SessionQuery {
                        view,
                        sort: SessionSort::Created,
                        descending: false,
                        limit: LISTING_LIMIT,
                    })
                    .map_err(|error| DesktopError::from_index(&error))?;
                for session in listing.sessions {
                    if session.workspace_id == Some(review_id)
                        && !found.contains(&session.session_id)
                    {
                        found.push(session.session_id);
                    }
                }
            }
            Ok(())
        })?;
        Ok(found)
    }

    /// Record `review.closed` in one session's journal, once its turn has
    /// ended. It is skipped, never forced, for a session whose turn is still
    /// running or open, that is archived, that another process holds, or that
    /// already records the closing: the settings record is what stops the
    /// review, and a later removal records what is missing.
    fn record_review_closed(
        &self,
        session_id: Uuid,
        reason: ReviewCloseReason,
        folder_deleted: bool,
    ) {
        if self.is_running(session_id).unwrap_or(true) {
            return;
        }
        let Ok(path) = self.resolve_path(session_id) else {
            return;
        };
        let Ok(mut journal) = SessionJournal::open(&path) else {
            return;
        };
        let already = journal.review().is_none_or(|state| state.closed.is_some());
        if already || journal.snapshot().archived || journal.snapshot().active_turn.is_some() {
            return;
        }
        let recorded = journal.record_review_closed(reason, folder_deleted);
        drop(journal);
        if recorded.is_ok() {
            // The next listing shows the new event; a busy index can wait.
            let _ = refreshed_summary(self, session_id);
        }
    }
}

/// The desktop's way to stop the turns of a closing review (`ReviewTurns`):
/// it cancels each running turn of the review's sessions and waits.
pub(super) struct DesktopTurns<'a>(pub(super) &'a Inner);

impl ReviewTurns for DesktopTurns<'_> {
    fn stop(&self, reviews: &[Uuid], wait: Duration) -> Vec<Uuid> {
        self.0.stop_review_turns(reviews, wait)
    }

    fn host_unbound(&self) {
        self.0.cancel_review_starts();
    }
}

/// The native confirmation of removing a review. The label is the session's
/// title, display-safe, which core made from the repository and the number.
fn remove_confirmation(label: &str, open: bool) -> Confirmation {
    if open {
        Confirmation {
            title: "Remove a review",
            message: format!(
                "Remove the review {label}?\n\nThe review closes first: no turn or tool call runs for it afterwards, and a turn that is running is stopped. Then its folder, which holds the pull request's files and diffs and the scratch files, is deleted from this computer. The session and its transcript are kept. A closed review cannot be opened again, and nothing is posted to the host.",
            ),
        }
    } else {
        Confirmation {
            title: "Delete what is left of a review",
            message: format!(
                "The review {label} is already closed. Delete what is left of its folder, including the scratch files, from this computer?\n\nThe session and its transcript are kept, and the review stays closed.",
            ),
        }
    }
}

impl DesktopService {
    /// The enabled review skills, which a start can bind. A review skill is
    /// offered only while the application setting enables it, as core binds
    /// only such a skill (ADR-0142). The settings store is opened and released
    /// inside this call.
    ///
    /// # Errors
    ///
    /// `busy` when the settings store stays held, `control` when it is invalid.
    pub fn review_skills(&self) -> Result<ReviewSkillList, DesktopError> {
        let Some(store) = self.inner.open_control()? else {
            return Ok(ReviewSkillList { skills: Vec::new() });
        };
        let mut skills: Vec<ReviewSkillView> = store
            .skill_statuses(None)
            .into_iter()
            .map(|status| status.skill)
            .filter(|skill| {
                skill.purpose() == SkillPurpose::Review
                    && store.enabled_review_skill(skill.name()).is_some()
            })
            .map(|skill| ReviewSkillView {
                name: display_safe_line(skill.name().as_str()),
                description: display_safe_line(skill.description())
                    .chars()
                    .take(MAX_SHOWN_DESCRIPTION_CHARS)
                    .collect(),
            })
            .collect();
        drop(store);
        skills.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(ReviewSkillList { skills })
    }

    /// Start fetching a review on its own thread and return at once.
    ///
    /// Core parses the address against the recorded hosts, binds the review
    /// skill, fetches the pull request into a new review folder, and creates the
    /// review and its session. When `setup` is given, the dialog's provider
    /// choice is redeemed after the fetch, before the session exists. No
    /// confirmation is needed: the host's token was confirmed for its one
    /// origin when the host was added.
    ///
    /// # Errors
    ///
    /// `invalid_request` for an unusable skill name or a provider setup that
    /// expired, `review_address_unrecognised` for an address longer than core
    /// reads, `busy` while two starts run, and `shutting_down` after shutdown
    /// began. Everything else (an unknown host, a host that refuses, a skill that
    /// is not enabled) is reported by [`Self::review_progress`] as a failed
    /// operation with core's code.
    pub fn review_start(
        &self,
        request: ReviewStartRequest,
    ) -> Result<ReviewOperation, DesktopError> {
        let ReviewStartRequest {
            address,
            skill,
            setup,
        } = request;
        if address.is_empty() || address.len() > MAX_URL_BYTES {
            return Err(DesktopError::review(
                "review_address_unrecognised",
                UrlRefusal::Unrecognised.reason(),
            ));
        }
        let skill = SkillName::new(&skill)
            .map_err(|_| DesktopError::invalid_request("The review skill name is not valid."))?;
        if let Some(choice) = &setup {
            self.inner.check_session_setup(choice)?;
        }
        let job = StartJob {
            address,
            skill,
            setup,
        };
        spawn_operation(&self.inner, move |inner, progress, cancel| {
            run_start(inner, job, progress, cancel)
        })
    }

    /// Where a review start stands.
    ///
    /// # Errors
    ///
    /// `not_found` for an operation this service does not hold (it keeps the
    /// latest 16 finished ones), `busy`, or `internal`.
    pub fn review_progress(
        &self,
        request: ReviewOperationRequest,
    ) -> Result<ReviewProgressView, DesktopError> {
        self.inner.reap_review_starts()?;
        self.progress_view(request.operation_id)
    }

    /// Ask a running start to stop and report where it stands. The start ends
    /// at its next checkpoint, so the state can still be `running`; a start
    /// that already finished is unchanged.
    ///
    /// # Errors
    ///
    /// As [`Self::review_progress`].
    pub fn review_cancel(
        &self,
        request: ReviewOperationRequest,
    ) -> Result<ReviewProgressView, DesktopError> {
        {
            let ops = self.inner.lock_review_ops()?;
            let operation = ops
                .operations
                .get(&request.operation_id)
                .ok_or_else(|| DesktopError::not_found("review operation"))?;
            if matches!(operation.state, OperationState::Running) {
                operation.cancel.cancel();
            }
        }
        self.inner.reap_review_starts()?;
        self.progress_view(request.operation_id)
    }

    fn progress_view(&self, operation_id: Uuid) -> Result<ReviewProgressView, DesktopError> {
        let (snapshot, cancel_requested, state) = {
            let ops = self.inner.lock_review_ops()?;
            let operation = ops
                .operations
                .get(&operation_id)
                .ok_or_else(|| DesktopError::not_found("review operation"))?;
            (
                operation.progress.snapshot(),
                operation.cancel.is_cancelled(),
                operation.state.clone(),
            )
        };
        let (phase, done, total) = snapshot;
        let (state, error, session) = match state {
            OperationState::Running => (ReviewOperationState::Running, None, None),
            OperationState::Cancelled => (ReviewOperationState::Cancelled, None, None),
            OperationState::Failed(error) => (ReviewOperationState::Failed, Some(error), None),
            OperationState::Done(session_id) => (
                ReviewOperationState::Done,
                None,
                Some(refreshed_summary(&self.inner, session_id)?),
            ),
        };
        Ok(ReviewProgressView {
            operation_id,
            state,
            phase: phase.as_str().to_owned(),
            done,
            total,
            cancel_requested,
            error,
            session,
        })
    }

    /// What a review session reviews, from the session's own journal: the host,
    /// the repositories, the pull request, the commits, and the counts that
    /// `review.started` recorded, and the context message the model was given.
    ///
    /// Every text is untrusted, since a host or a pull request supplied it, and
    /// is escaped for display here. The title, author, and state of the pull
    /// request are in the review folder's `review.json`, which no function the
    /// application layer may call reads yet, so they are `null`.
    ///
    /// # Errors
    ///
    /// `not_found`, `invalid_request` for a session that is not a review,
    /// `busy` while a turn runs here for the session or another process holds
    /// the journal, `invalid_journal`, or `control`.
    pub fn review_info(&self, request: SessionRequest) -> Result<ReviewInfoView, DesktopError> {
        let inner = &self.inner;
        let review = inner
            .find_review(request.session_id)?
            .ok_or_else(|| DesktopError::invalid_request("This session is not a review."))?;
        if inner.is_running(request.session_id)? {
            return Err(DesktopError::busy());
        }
        let path = inner.resolve_path(request.session_id)?;
        let inspection = SessionInspection::inspect(&path)
            .map_err(|error| DesktopError::from_session(&error))?;
        let mut started = None;
        let mut context = None;
        for entry in &inspection.entries {
            if let TranscriptEntryKind::Review { event } = &entry.kind {
                match event {
                    ReviewEntry::Started { started: record } if started.is_none() => {
                        started = Some(record);
                    }
                    ReviewEntry::Context { text, complete, .. } if context.is_none() => {
                        context = Some((text, *complete));
                    }
                    _ => {}
                }
            }
            // `review.started` and `review.context` are a review's first two
            // events; nothing later is needed.
            if started.is_some() && context.is_some() {
                break;
            }
        }
        let started = started.ok_or_else(DesktopError::invalid_journal)?;
        // Only an open review has its manifest; a closed one shows none.
        let summary = if review.open {
            inner.review_summary(review.review_id, &started.manifest_sha256)
        } else {
            None
        };
        Ok(ReviewInfoView {
            review_id: review.review_id,
            open: review.open,
            host_name: display_safe_line(&started.host.name),
            host_kind: started.host.kind.as_str().to_owned(),
            rest_origin: display_safe_line(&started.host.rest_origin),
            target_repository: display_safe_line(&started.target_repository),
            source_repository: display_safe_line(&started.source_repository),
            pull_request: started.pull_request,
            base_commit: display_safe_line(&started.base_commit),
            head_commit: display_safe_line(&started.head_commit),
            changed_files: started.changed_files,
            total_files: started.total_files,
            partial: started.partial,
            incomplete: started.incomplete.clone(),
            title: summary.as_ref().map(|text| display_safe_line(&text.title)),
            author: summary.as_ref().map(|text| display_safe_line(&text.author)),
            state: summary.as_ref().map(|text| display_safe_line(&text.state)),
            context: context.map(|(text, _)| display_safe(text)),
            context_complete: context.map(|(_, complete)| complete),
        })
    }

    /// Remove a review, after a native confirmation that says the review's
    /// folder and scratch files are deleted and the session is kept.
    ///
    /// In this order: the settings record closes the review, so nothing starts
    /// or dispatches for it; its running turns are cancelled and waited for;
    /// its folder is deleted only if it is still the recorded one; and the
    /// session's journal records `review.closed`. A review that is already
    /// closed asks again and retries what is left, and never reopens.
    ///
    /// When the turns do not end within 60 seconds, or the folder cannot be
    /// fully deleted, the review stays closed, `folder_deleted` is `false`, and
    /// `code` is `review_removal_incomplete`: the operator can run this again.
    /// No settings store, journal, or lock is held across the dialog or the
    /// wait. The one-change-at-a-time flag is held only for the closing record,
    /// not across the dialog.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a session that is not a review, `cancelled` when
    /// the operator does not confirm, `settings_change_running` when another
    /// settings change still runs after the confirmation and a wait of ten
    /// seconds (nothing is changed, and the operator confirms again), `busy`,
    /// `not_found`, or `control`.
    pub fn review_remove(
        &self,
        request: SessionRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<ReviewRemoveResult, DesktopError> {
        self.remove_review(request, prompt, &CancelToken::new())
    }

    /// [`Self::review_remove`] with the token that ends the wait for the
    /// settings-change flag after the dialog.
    fn remove_review(
        &self,
        request: SessionRequest,
        prompt: &dyn SettingsPrompt,
        cancel: &CancelToken,
    ) -> Result<ReviewRemoveResult, DesktopError> {
        let inner = &self.inner;
        let review = inner
            .find_review(request.session_id)?
            .ok_or_else(|| DesktopError::invalid_request("This session is not a review."))?;
        let label = inner
            .with_index(|state| {
                Ok(state
                    .index
                    .session(request.session_id)
                    .ok()
                    .flatten()
                    .and_then(|session| session.title))
            })?
            .map_or_else(|| "(unnamed)".to_owned(), |title| display_safe_line(&title));
        confirm(prompt, &remove_confirmation(&label, review.open))?;
        // The flag that lets one settings change run at a time is taken only
        // now, for the closing record. Held across the dialog it would make a
        // start that has already downloaded a review fail when it needs the
        // flag, for as long as the dialog stays open.
        let guard = take_settings_flag(inner, cancel)?;
        // The dialog may have stayed open for a long time: the record is read
        // again, and a review that closed meanwhile (its host was removed) is
        // finished rather than refused.
        let reason = {
            let mut store = inner
                .open_control()?
                .ok_or_else(|| DesktopError::not_found("review"))?;
            let id = store
                .review_workspace_for(review.review_id)
                .map(omgcode_core::control::ReviewWorkspace::id)
                .ok_or_else(|| DesktopError::not_found("review"))?;
            match store.close_review_workspace(id, ReviewCloseReason::Removed) {
                Ok(()) | Err(ControlError::ReviewClosed) => {}
                Err(error) => return Err(DesktopError::from_control(&error)),
            }
            let reason = store
                .review_workspace(id)
                .and_then(omgcode_core::control::ReviewWorkspace::closed)
                .unwrap_or(ReviewCloseReason::Removed);
            drop(store);
            reason
        };
        // The closing record is written: nothing starts or dispatches. Other
        // settings changes may go on while the turns end.
        drop(guard);
        let removal = finish_closing(&inner.data_root, &[review.review_id], &DesktopTurns(inner))
            .into_iter()
            .next();
        let folder_deleted = removal.is_some_and(|removal| removal.folder_deleted);
        let code = removal
            .and_then(|removal| removal.code())
            .map(str::to_owned);
        // Best effort, and only once the turns have ended: the closing record
        // above is what stops the review.
        for session_id in inner.sessions_of_review(review.review_id, request.session_id)? {
            inner.record_review_closed(session_id, reason, folder_deleted);
        }
        Ok(ReviewRemoveResult {
            closed: true,
            folder_deleted,
            code,
        })
    }
}

#[cfg(test)]
mod tests;
