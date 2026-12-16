//! Trusted operator command runs behind the workspace `execute` preference.
//!
//! [`run`] checks the live settings, resolves the program through the
//! selected toolchain profile, records the intent in the run journal, runs the
//! process tree under native confinement, and records the outcome. Linux uses
//! Landlock and the seccomp socket filter; Windows uses the workspace
//! AppContainer and its recorded grants. Nothing falls back to an unconfined
//! run. No model tool calls this. See `docs/execution.md` and ADR-0030.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use omgcode_platform::broker::RelativePath;
use omgcode_platform::process::{
    self, AppliedConfinement, CapturedOutput, CheckedFolder, Confinement, NetworkAccess,
    ProcessError, ProcessOutcome, ProcessSpec, ResourceLimit, Termination, UnixSocketAccess,
};
use serde::Serialize;
use thiserror::Error;
use uuid::Uuid;

use crate::control::{
    ControlError, ControlSnapshot, ControlStore, ProfilePlatform, ToolchainProfile,
};
use crate::policy::{Access, PermissionSet, WorkspaceId};
use crate::run_journal::{
    ConfinementRecord, LimitKind, LimitsRecord, NetworkRecord, PendingRun, RunFinish, RunJournal,
    RunJournalError, RunResult, RunStart, SocketMode, UsageRecord, arguments_digest, describe,
};
use crate::session::{NativePath, SessionError};
use crate::storage::{self, LockedFile, StorageError};
use crate::workspace::DirectoryRecord;

mod credentialed;
mod gh_token;
mod git_reads;
mod refusal;

pub use crate::run_journal::RunAccount;
pub(crate) use gh_token::{argument_refusal as gh_argument_refusal, is_gh_program};
pub(crate) use git_reads::{GitReadLease, watch_git_read};

use refusal::ListedPaths;
pub use refusal::{RefusedPathRole, UngrantedRunPath};

pub use omgcode_platform::interrupt::{InterruptWatch, cancel_on_interrupt, watch_interrupt};
pub use omgcode_platform::process::{CancelSignal, ProcessLimits, TreeLimits};
pub use omgcode_platform::process::{
    MAX_CAPTURE_BYTES, MAX_DEADLINE, MAX_TREE_CPU_TIME, MAX_TREE_DISK_BYTES, MAX_TREE_MEMORY_BYTES,
    MAX_TREE_PROCESSES, MIN_TREE_DISK_BYTES, MIN_TREE_MEMORY_BYTES,
};

/// Default tree memory limit for a trusted run: 8 GiB.
pub const DEFAULT_TREE_MEMORY_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Default tree process limit for a trusted run. Linux counts threads too.
pub const DEFAULT_TREE_PROCESSES: u32 = 1024;
/// Default tree CPU-time limit for a trusted run: two CPU-hours.
pub const DEFAULT_TREE_CPU_TIME: Duration = Duration::from_secs(2 * 60 * 60);
/// Default tree disk limit for a trusted run: 8 GiB of growth.
pub const DEFAULT_TREE_DISK_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// How long to wait for another command's hold on the control journal.
const CONTROL_WAIT: Duration = Duration::from_secs(10);
const CONTROL_POLL: Duration = Duration::from_millis(20);
/// How often a run's watcher looks for a settings change.
const WATCH_POLL: Duration = Duration::from_millis(50);
/// How long a settings command waits for the runs it affects to stop.
pub const REVOCATION_WAIT: Duration = Duration::from_secs(60);
/// Directory of per-run owner locks inside the run journal's directory.
const OWNER_DIRECTORY: &str = "run-owners";
/// Linux devices a run may read. `/dev/null` is also writable.
#[cfg(target_os = "linux")]
const READ_ONLY_DEVICES: [&str; 3] = ["/dev/zero", "/dev/random", "/dev/urandom"];

/// One requested run. Paths and names here are operator input, not grants.
#[derive(Clone, Debug)]
pub struct RunRequest {
    /// The registered workspace to run in.
    pub workspace_id: WorkspaceId,
    /// The recorded toolchain profile name.
    pub profile: String,
    /// An absolute path, a bare name searched in the profile's `PATH`
    /// entries, or a workspace-relative path containing a separator.
    pub program: PathBuf,
    /// Arguments after the program, passed exactly.
    pub arguments: Vec<OsString>,
    /// Workspace-relative working directory; the workspace when `None`.
    pub working_directory: Option<PathBuf>,
    /// Ask for host-service Unix-socket access. Needs the workspace
    /// `host_services` preference; refused on Windows.
    pub host_services: bool,
    /// Ask for outbound IP network access. Needs the workspace
    /// `task_network` preference. On Linux the run can then reach any address,
    /// loopback included; on Windows only the internet. See ADR-0032.
    pub network: bool,
    /// Whether this request came from a model tool. Such a run also requires
    /// the live `model_tools` preference for its whole life; trusted CLI runs
    /// leave this false and are unaffected by later model-tool changes.
    pub model_tools: bool,
    /// Whether a standing `allow`, not a consumed approval, authorized this
    /// model run (ADR-0063). Such a run needs the effective model command
    /// state to be `allow` under the runner's own settings lock and for its
    /// whole life, so narrowing it to `prompt` or `deny` refuses or withdraws
    /// the run. Requires `model_tools`.
    pub standing_allow: bool,
    /// The source control accounts this run gets (ADR-0149): for a `git`
    /// command that reaches a remote, every account the workspace selects;
    /// for `gh`, the workspace's one `github` account. Each names the
    /// identifier read under the settings lock that admitted the call, and
    /// the runner refuses the run unless the workspace still selects each
    /// under it, so an account replaced under the same name never lends its
    /// token. The runner also requires the program and its arguments to pass
    /// the source control rules, and `network`. Empty passes no credential.
    pub accounts: Vec<RunAccount>,
    /// The tokens read from Git Credential Manager for the GCM logins among
    /// `accounts`, before the runner opened the settings. A token for any
    /// other account is not used.
    pub fetched_tokens: Vec<std::sync::Arc<crate::control::CredentialManagerToken>>,
    /// Deadline, output, cleanup, and tree bounds. Tree limits are required;
    /// a request without them is refused before anything is recorded.
    pub limits: ProcessLimits,
}

/// Output returned to the caller. It is never written to a journal.
#[derive(Clone, Debug, Serialize)]
pub struct CapturedText {
    /// The retained bytes as UTF-8, with invalid sequences replaced.
    pub text: String,
    /// Whether the retained bytes were valid UTF-8.
    pub utf8: bool,
    /// Every byte the tree wrote to this stream.
    pub total_bytes: u64,
    /// Whether bytes beyond the retention limit were discarded.
    pub truncated: bool,
}

impl CapturedText {
    fn from_output(output: &CapturedOutput) -> Self {
        Self {
            text: String::from_utf8_lossy(&output.bytes).into_owned(),
            utf8: std::str::from_utf8(&output.bytes).is_ok(),
            total_bytes: output.total_bytes,
            truncated: output.truncated(),
        }
    }
}

/// The result of a supervised run whose outcome was recorded.
#[derive(Clone, Debug, Serialize)]
pub struct RunReport {
    /// The recorded intent: profile, program, argument digest, and mode.
    pub start: RunStart,
    /// The recorded outcome.
    pub finish: RunFinish,
    /// Standard output.
    pub stdout: CapturedText,
    /// Standard error.
    pub stderr: CapturedText,
    /// The granted folders included in the sandbox at admission.
    #[serde(skip)]
    pub(crate) granted_folder_ids: Vec<WorkspaceId>,
    /// Whether the Linux per-run scratch directory was removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scratch_removed: Option<bool>,
    /// Why a settings change stopped the run, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revoked_because: Option<&'static str>,
}

/// Runs and model Git reads that a settings change no longer allowed.
#[derive(Debug, Default, Serialize)]
pub struct WithdrawnRuns {
    /// Runs that stopped and whose outcome was recorded.
    pub stopped: Vec<Uuid>,
    /// Runs not observed to stop: their supervisor is still live, cleanup
    /// was unconfirmed, or the supervisor ended without an outcome, including
    /// a run acknowledged without one.
    pub unconfirmed: Vec<Uuid>,
    /// Model Git reads admitted before the change that were still live at
    /// the deadline, or whose worker was not confirmed stopped, named by
    /// their lease id (ADR-0133).
    pub unconfirmed_git_reads: Vec<Uuid>,
}

/// Recent run records for trusted inspection.
#[derive(Debug, Serialize)]
pub struct RunAuditView {
    /// Runs whose outcome is missing or needs acknowledgement.
    pub pending: Vec<PendingRun>,
    /// Validated journal events, oldest first.
    pub entries: Vec<serde_json::Value>,
}

/// Receipt for an archived run journal.
#[derive(Debug, Serialize)]
pub struct RunsArchived {
    /// Lossless path of the archived journal.
    pub archive: NativePath,
    /// SHA-256 of the exact archived bytes.
    pub sha256: String,
    /// Number of archived events, including the header.
    pub event_count: usize,
}

/// A run failure. Variants with a `run_id` were recorded in the run journal.
#[derive(Debug, Error)]
pub enum RunError {
    /// Settings could not be read or failed a check.
    #[error("workspace control failed: {0}")]
    Control(#[from] ControlError),
    /// The run journal could not be opened or written.
    #[error("run journal failed: {0}")]
    Journal(#[from] RunJournalError),
    /// The settings do not allow this run. Nothing was recorded.
    #[error("run refused: {0}")]
    Refused(&'static str),
    /// The run's supervising process is still live, so its record cannot be
    /// acknowledged yet.
    #[error("run {0} is still live; stop it before acknowledging it")]
    Live(Uuid),
    /// A profile directory was moved, replaced, or removed. Nothing was
    /// recorded. Remove the profile and add it again.
    #[error("toolchain profile is stale: {0}")]
    StaleProfile(&'static str),
    /// The program could not be resolved inside the allowed directories.
    #[error("program refused: {0}")]
    Program(&'static str),
    /// A credentialed run's program or repository failed a source control
    /// check (ADR-0149). The text names what failed, never a path or token.
    #[error("source control run refused: {0}")]
    SourceControl(String),
    /// A path could not be checked or encoded.
    #[error("run preparation failed: {0}")]
    Io(#[from] io::Error),
    /// A limit is out of range. Nothing was recorded.
    #[error("run limits are out of range: {0}")]
    InvalidLimits(#[source] ProcessError),
    /// Tree limits cannot be applied on this host, for example because a
    /// Linux runner is not in a delegated cgroup. Nothing was recorded.
    #[error("tree limits cannot be applied: {0}")]
    Limits(#[source] ProcessError),
    /// The intent was recorded, but nothing started. The outcome is recorded.
    #[error("run {run_id} did not start: {source}")]
    NotStarted {
        run_id: Uuid,
        #[source]
        source: ProcessError,
    },
    /// The intent was recorded, but the workspace's AppContainer cannot use
    /// one of the run's paths at the level the run needs, so nothing started.
    /// The outcome is recorded as `not_started`. The text names the path's
    /// role and the missing access, never the path, because a model receives
    /// it (ADR-0106); [`UngrantedRunPath::path`] has the path.
    #[error("run {run_id} did not start: {refusal}")]
    NotGranted {
        run_id: Uuid,
        refusal: Box<UngrantedRunPath>,
    },
    /// The program started, but supervision failed. The tree was observed
    /// empty and the outcome is recorded.
    #[error("run {run_id} failed during supervision: {source}")]
    Supervision {
        run_id: Uuid,
        #[source]
        source: ProcessError,
    },
    /// The tree was not observed empty; processes may remain. The run stays
    /// pending until it is acknowledged.
    #[error("run {run_id} cleanup was not confirmed; processes may remain: {source}")]
    CleanupUnconfirmed {
        run_id: Uuid,
        #[source]
        source: ProcessError,
    },
    /// The run ended, but its outcome could not be recorded. It stays
    /// pending. The report is returned so the output is not lost.
    #[error("run {} ended, but its outcome could not be recorded: {source}", report.start.run_id)]
    OutcomeNotRecorded {
        report: Box<RunReport>,
        #[source]
        source: RunJournalError,
    },
}

impl From<StorageError> for RunError {
    fn from(error: StorageError) -> Self {
        Self::Journal(error.into())
    }
}

impl From<SessionError> for RunError {
    fn from(error: SessionError) -> Self {
        Self::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            error.to_string(),
        ))
    }
}

/// Everything a run needs, checked while the control journal was locked.
struct Prepared {
    start: RunStart,
    spec: ProcessSpec,
    confinement: Confinement,
    granted_folder_ids: Vec<WorkspaceId>,
    scratch: Option<Scratch>,
    /// What each path core listed is for, to name a refused one.
    listed: ListedPaths,
    /// The secret texts a credentialed run got, kept to replace them in the
    /// run's output (ADR-0149).
    secrets: Vec<crate::control::Zeroizing<Vec<u8>>>,
}

/// The Linux per-run scratch directory, removed after the run.
struct Scratch {
    path: PathBuf,
    removed: bool,
}

impl Scratch {
    /// Remove the directory tree without following links inside it.
    fn remove(&mut self) -> bool {
        self.removed = fs::remove_dir_all(&self.path).is_ok();
        self.removed
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.removed {
            // Best effort on an early return; failures are reported only by
            // the explicit `remove` on the normal path.
            self.remove();
        }
    }
}

/// The lock a run's supervising process holds from before its intent is
/// recorded until its outcome is recorded. Other commands use it to tell a
/// live run from one whose supervisor ended.
struct OwnerLock {
    file: Option<LockedFile>,
    path: PathBuf,
}

impl OwnerLock {
    fn acquire(journal_root: &Path, run_id: Uuid) -> Result<Self, RunError> {
        storage::create_private_directories(&journal_root.join(OWNER_DIRECTORY))?;
        let path = owner_path(journal_root, run_id);
        let file = storage::open_locked_file(&path, true)?;
        Ok(Self {
            file: Some(file),
            path,
        })
    }

    /// Release the lock, then remove its file. A file left behind is
    /// unlocked, so it never marks a run as live.
    fn release(mut self) -> io::Result<()> {
        drop(self.file.take());
        fs::remove_file(&self.path)
    }
}

impl Drop for OwnerLock {
    fn drop(&mut self) {
        // Fallback on an early return: closing the handle releases the lock,
        // and removal is best effort for the reason given on `release`.
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn owner_path(journal_root: &Path, run_id: Uuid) -> PathBuf {
    journal_root
        .join(OWNER_DIRECTORY)
        .join(format!("{run_id}.lock"))
}

/// The state of a run's supervising process.
enum Owner {
    /// It still holds its lock.
    Live,
    /// It released its lock, which is now held here, or left no lock file.
    Ended(Option<LockedFile>),
}

/// Probe a run's owner lock. On Windows, removing a released lock file opens
/// it for deletion, and an open made at that moment fails with a sharing
/// violation; that is retried for up to [`CONTROL_WAIT`], since the removal
/// ends at once.
fn probe_owner(journal_root: &Path, run_id: Uuid) -> Result<Owner, RunError> {
    let path = owner_path(journal_root, run_id);
    let until = Instant::now() + CONTROL_WAIT;
    loop {
        match storage::open_locked_file(&path, false) {
            Ok(file) => return Ok(Owner::Ended(Some(file))),
            Err(StorageError::Busy) => return Ok(Owner::Live),
            Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Owner::Ended(None));
            }
            Err(StorageError::Io(error))
                if storage::is_sharing_violation(&error) && Instant::now() < until =>
            {
                thread::sleep(CONTROL_POLL);
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Check, record, run, and record the outcome of one command.
///
/// The control and run journal locks are held only while checking and while
/// appending, never while the program runs, so concurrent runs and settings
/// commands can proceed. While the program runs, a watcher rereads the
/// settings after each change. When they no longer allow the run, it stops
/// the whole tree and the outcome is `revoked`. `cancel` terminates the whole
/// tree; the outcome is then `cancelled`.
pub fn run(
    data_root: &Path,
    request: &RunRequest,
    cancel: &CancelSignal,
) -> Result<RunReport, RunError> {
    let platform = ProfilePlatform::current().ok_or(RunError::Refused(
        "trusted runs exist only on Linux and Windows",
    ))?;
    let control_path = ControlStore::journal_path(data_root);
    let (
        journal_root,
        store_id,
        mut prepared,
        owner,
        baseline,
        events,
        revocations,
        model_revocations,
    ) = {
        let control = open_control(data_root)?;
        let (journal_root, store_id) = control.file_audit_context()?;
        let prepared = prepare(&control, request, platform, &journal_root, data_root)?;
        // Taken under the control lock, so every later change is seen.
        let baseline = stamp(&control_path)?;
        let events = control.event_count();
        let revocations = control.grant_revocations(request.workspace_id);
        let model_revocations = control.model_tool_revocations(request.workspace_id);
        // Checked under the control lock that also records the start, so no
        // other run of the workspace starts in between (ADR-0149, item 13).
        runs_alone(&journal_root, store_id, &prepared.start)?;
        let owner = OwnerLock::acquire(&journal_root, prepared.start.run_id)?;
        let mut journal = RunJournal::open(&journal_root, store_id)?;
        journal.start(prepared.start.clone())?;
        (
            journal_root,
            store_id,
            prepared,
            owner,
            baseline,
            events,
            revocations,
            model_revocations,
        )
    };
    let run_id = prepared.start.run_id;
    let stop = CancelSignal::new();
    let done = AtomicBool::new(false);
    let revoked = OnceLock::new();
    let result = thread::scope(|scope| {
        let watch = Watch {
            data_root,
            control_path: &control_path,
            start: &prepared.start,
            revocations,
            model_revocations,
            caller: cancel,
            stop: &stop,
            done: &done,
            revoked: &revoked,
        };
        scope.spawn(move || watch.run(baseline, events));
        let result = process::run_confined(
            &prepared.spec,
            &prepared.confinement,
            &request.limits,
            &stop,
        );
        done.store(true, Ordering::SeqCst);
        result
    });
    let revoked_because = revoked.get().copied();
    let scratch_removed = prepared.scratch.as_mut().map(Scratch::remove);
    let (finish, outcome, failure) =
        settle(run_id, result, revoked_because.is_some(), &prepared.listed);
    let report = RunReport {
        start: prepared.start,
        finish,
        stdout: captured(outcome.as_ref().map(|o| &o.stdout), &prepared.secrets),
        stderr: captured(outcome.as_ref().map(|o| &o.stderr), &prepared.secrets),
        granted_folder_ids: prepared.granted_folder_ids,
        scratch_removed,
        revoked_because,
    };
    let recorded = RunJournal::open(&journal_root, store_id)
        .and_then(|mut journal| journal.finish(run_id, finish));
    // Only after the outcome is recorded may other commands treat the run
    // as ended. A failed removal leaves an unlocked file, which is harmless.
    let _ = owner.release();
    if let Err(source) = recorded {
        return Err(RunError::OutcomeNotRecorded {
            report: Box::new(report),
            source,
        });
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(report),
    }
}

/// The text of one captured stream, with a credentialed run's secrets
/// replaced (ADR-0147, ADR-0149). The byte count and whether bytes were
/// discarded are those of what the run wrote, not of the replaced text.
fn captured(
    output: Option<&CapturedOutput>,
    secrets: &[crate::control::Zeroizing<Vec<u8>>],
) -> CapturedText {
    let Some(output) = output else {
        return CapturedText::from_output(&CapturedOutput::default());
    };
    let mut captured = CapturedText::from_output(output);
    if !secrets.is_empty() {
        let mut redacted = output.bytes.clone();
        for secret in secrets {
            redacted = gh_token::redact(&redacted, secret, output.truncated());
        }
        captured.utf8 = std::str::from_utf8(&redacted).is_ok();
        captured.text = String::from_utf8_lossy(&redacted).into_owned();
    }
    captured
}

/// Why a run may not start beside the live runs of its workspace: a
/// credentialed run starts only when no other run of its workspace is live,
/// and no run starts beside a live credentialed one (ADR-0149, item 13). A
/// pending run whose supervisor is gone is not live.
const NOT_ALONE: &str = "a credentialed git or gh run runs alone in its workspace, and another \
     run of the workspace is still running; wait for it to finish";

fn runs_alone(journal_root: &Path, store_id: Uuid, start: &RunStart) -> Result<(), RunError> {
    let Some(journal) = RunJournal::open_existing(journal_root, store_id)? else {
        return Ok(());
    };
    for other in journal.pending_starts() {
        if other.workspace_id != start.workspace_id || other.run_id == start.run_id {
            continue;
        }
        if (start.accounts.is_empty() && other.accounts.is_empty())
            || !matches!(probe_owner(journal_root, other.run_id)?, Owner::Live)
        {
            continue;
        }
        return Err(RunError::Refused(NOT_ALONE));
    }
    Ok(())
}

/// The size and modification time of the control journal.
type Stamp = (u64, Option<SystemTime>);

fn stamp(path: &Path) -> io::Result<Stamp> {
    let metadata = fs::symlink_metadata(path)?;
    Ok((metadata.len(), metadata.modified().ok()))
}

/// Watches one run: forwards the caller's cancellation, and stops the run
/// when the recorded settings no longer allow it.
struct Watch<'a> {
    data_root: &'a Path,
    control_path: &'a Path,
    start: &'a RunStart,
    /// Container revocations of the workspace recorded when the run started.
    revocations: u64,
    /// `model_tools` true-to-false changes recorded when the run started.
    model_revocations: u64,
    caller: &'a CancelSignal,
    stop: &'a CancelSignal,
    done: &'a AtomicBool,
    revoked: &'a OnceLock<&'static str>,
}

impl Watch<'_> {
    fn run(&self, mut seen: Stamp, mut events: usize) {
        while !self.done.load(Ordering::SeqCst) {
            if self.caller.is_cancelled() {
                self.stop.cancel();
            }
            if let Some(reason) = self.recheck(&mut seen, &mut events) {
                let _ = self.revoked.set(reason);
                self.stop.cancel();
                return;
            }
            thread::sleep(WATCH_POLL);
        }
    }

    /// Reread the settings when the journal changed. Settings that cannot be
    /// read withdraw the run; another command's lock is retried next poll.
    /// `events` is how many settings events this watcher has checked.
    fn recheck(&self, seen: &mut Stamp, events: &mut usize) -> Option<&'static str> {
        let Ok(current) = stamp(self.control_path) else {
            return Some("the settings could not be read");
        };
        if current == *seen {
            return None;
        }
        match ControlStore::open_existing_since(self.data_root, *events) {
            Ok(Some((mut control, history))) => {
                *seen = current;
                *events = control.event_count();
                withdrawn_since(&mut control, history, self.start)
                    .or_else(|| {
                        // A disable followed by a re-enable can happen between
                        // polls, so the current value alone is not enough. The
                        // durable count records the withdrawal.
                        (control.model_tool_revocations(self.start.workspace_id)
                            != self.model_revocations)
                            .then_some("the workspace model_tools preference was revoked")
                    })
                    .or_else(|| {
                        // A grant can be added and revoked between two polls, so
                        // its state alone can miss a revocation; the count cannot.
                        (control.grant_revocations(self.start.workspace_id) != self.revocations)
                            .then_some("a container grant of this workspace was revoked")
                    })
            }
            Ok(None) => Some("the settings were removed"),
            Err(ControlError::Busy) => None,
            Err(_) => Some("the settings could not be read"),
        }
    }
}

/// Why the settings withdrew a started run, if they did, in any state of
/// `history` (oldest first) or in the live settings of `control`.
///
/// A change undone between two polls, such as `execute` turned off and on
/// again, leaves the live settings allowing the run. The state after that
/// change is still in `history`, so the run is still withdrawn (ADR-0061).
fn withdrawn_since(
    control: &mut ControlStore,
    history: Vec<ControlSnapshot>,
    start: &RunStart,
) -> Option<&'static str> {
    history
        .into_iter()
        .find_map(|state| control.as_of(state, |settings| withdrawn(settings, start)))
        .or_else(|| withdrawn(control, start))
}

/// Why the recorded settings no longer allow a started run, if they don't.
/// Settings commands and run watchers use this same rule.
fn withdrawn(control: &ControlStore, start: &RunStart) -> Option<&'static str> {
    let Some(registration) = control.workspace(start.workspace_id) else {
        return Some("the workspace is no longer registered");
    };
    if let Err(reason) = permitted(
        registration.permissions(),
        start.unix_sockets == SocketMode::HostServices,
        start.network.is_some(),
    ) {
        return Some(reason);
    }
    match control.profile(&start.profile_name) {
        Some(status) if status.profile().id() == start.profile_id => {}
        _ => return Some("the toolchain profile was removed"),
    }
    if !control.profile_assigned(start.workspace_id, start.profile_id) {
        return Some("the toolchain profile was unassigned from the workspace");
    }
    if start.model_origin && !registration.permissions().model_tools {
        return Some("the workspace model_tools preference is disabled");
    }
    if start.standing_allow
        && !allows_unattended(registration.permissions(), start.network.is_some())
    {
        return Some(STANDING_ALLOW_WITHDRAWN);
    }
    // ADR-0149 ended the per-profile bindings of ADR-0147, so a run that
    // got a token through one is withdrawn.
    if start.github_host.is_some() {
        return Some("the GitHub token binding this run used no longer exists");
    }
    // Each account is compared by its immutable identifier, so an account
    // removed and added again under the same name never keeps an old run.
    if start.accounts.iter().any(|account| {
        !control.source_control_selections().iter().any(|selection| {
            selection.workspace_id() == start.workspace_id && selection.host_id() == account.host_id
        })
    }) {
        return Some("the workspace no longer selects a source control account this run uses");
    }
    match (
        start.package_cache_root.as_ref(),
        control.package_cache_root(start.workspace_id),
    ) {
        (None, None) => {}
        (Some(recorded), Some(current)) if recorded.same_directory(current) => {}
        _ => return Some("the workspace package cache root changed"),
    }
    let Ok(scope) = control.file_scope(start.workspace_id) else {
        return Some("the workspace is outside the development root");
    };
    workspace_access(control, start.workspace_id, &scope.workspace, true).err()
}

/// Why a run authorized by a standing `allow` may no longer start or
/// continue.
const STANDING_ALLOW_WITHDRAWN: &str =
    "the workspace no longer allows this model command without an approval";

/// Why a run of a profile not assigned to its workspace is refused
/// (ADR-0107). The command tool sends this text to a model, so it names no
/// path.
const PROFILE_NOT_ASSIGNED: &str = "the toolchain profile is not assigned to this workspace; \
     assign it in the settings window or with `omgcode workspace profile-assign`";

/// Whether the settings still let a model command run without an approval.
/// A standing-allow run is checked against this under the runner's settings
/// lock, because the turn released its own lock before the run (ADR-0063).
/// A networked model run, which only a bound `gh` is, also needs
/// `task_network` at `allow`, as the turn required (ADR-0147).
const fn allows_unattended(permissions: PermissionSet, network: bool) -> bool {
    matches!(permissions.model_command(), Access::Allow)
        && (!network || matches!(permissions.task_network, Access::Allow))
}

/// The preferences a run needs for its whole life. A run writes inside the
/// workspace, so it needs `read` and `write` as well as `execute`.
fn permitted(
    permissions: PermissionSet,
    host_services: bool,
    network: bool,
) -> Result<(), &'static str> {
    if !permissions.execute.permits() {
        return Err("the workspace execute preference is disabled");
    }
    if !permissions.read.permits() || !permissions.write.permits() {
        return Err("the workspace read and write preferences must both be enabled");
    }
    if host_services && !permissions.host_services.permits() {
        return Err("the workspace host_services preference is disabled");
    }
    if network && !permissions.task_network.permits() {
        return Err("the workspace task_network preference is disabled");
    }
    Ok(())
}

/// The workspace must hold an active read-write grant. Before a run starts,
/// no grant of the workspace may be pending or being revoked. During a run,
/// a pending grant only adds access, so only a revocation withdraws it.
#[cfg(windows)]
pub(crate) fn workspace_access(
    control: &ControlStore,
    workspace_id: WorkspaceId,
    workspace: &DirectoryRecord,
    running: bool,
) -> Result<(), &'static str> {
    use crate::control::{ContainerGrantAccess, ContainerGrantState};

    let grants: Vec<_> = control
        .container_grants()
        .iter()
        .filter(|status| status.grant().workspace_id() == workspace_id)
        .collect();
    let unsettled = if running {
        grants
            .iter()
            .any(|status| status.state() == ContainerGrantState::Revoking)
    } else {
        control.has_unsettled_grant(workspace_id)
    };
    if unsettled {
        return Err(if running {
            "a container grant of this workspace is being revoked"
        } else {
            "a container grant of this workspace is pending or being revoked; revoke it first"
        });
    }
    if !grants.iter().any(|status| {
        status.state() == ContainerGrantState::Active
            && status.grant().access() == ContainerGrantAccess::ReadWrite
            && status.grant().directory().same_directory(workspace)
    }) {
        return Err(if running {
            "the workspace read-write container grant was revoked"
        } else {
            "the workspace's sandbox has no read-write grant on the workspace folder; grant it first under Settings, Advanced, Container grants, or with `omgcode workspace container-grant`"
        });
    }
    Ok(())
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn workspace_access(
    _control: &ControlStore,
    _workspace_id: WorkspaceId,
    _workspace: &DirectoryRecord,
    _running: bool,
) -> Result<(), &'static str> {
    Ok(())
}

/// The pending runs of one workspace: runs with no outcome yet and runs
/// whose cleanup was unconfirmed.
///
/// `workspace container-revoke` calls this while it holds the control lock,
/// before it records the revocation. Runs start only under that lock, so the
/// result is exactly the runs that started before the revocation, which it
/// then passes to [`stop_withdrawn_runs`].
pub fn workspace_runs(
    control: &ControlStore,
    workspace_id: WorkspaceId,
) -> Result<Vec<Uuid>, RunError> {
    let (journal_root, store_id) = control.file_audit_context()?;
    let Some(journal) = RunJournal::open_existing(&journal_root, store_id)? else {
        return Ok(Vec::new());
    };
    // A workspace and its session worktrees share one container, so a grant
    // of any of them can withdraw the runs of all (ADR-0164).
    let owner = control.settings_owner(workspace_id);
    Ok(journal
        .pending_starts()
        .into_iter()
        .filter(|start| {
            start.workspace_id == workspace_id
                || control.settings_owner(start.workspace_id) == owner
        })
        .map(|start| start.run_id)
        .collect())
}

/// The pending runs of every workspace, each with its workspace.
///
/// An operator change that revokes container grants (ADR-0107) calls this
/// under the control lock before it records anything, then waits for the
/// runs that [`Revocations::withdrawn_runs`](crate::control::Revocations::withdrawn_runs)
/// selects: the runs of each workspace whose grant it tried to revoke.
pub fn pending_runs(control: &ControlStore) -> Result<Vec<(WorkspaceId, Uuid)>, RunError> {
    let (journal_root, store_id) = control.file_audit_context()?;
    let Some(journal) = RunJournal::open_existing(&journal_root, store_id)? else {
        return Ok(Vec::new());
    };
    Ok(journal
        .pending_starts()
        .into_iter()
        .map(|start| (start.workspace_id, start.run_id))
        .collect())
}

/// The pending runs that the settings in `control` no longer allow.
///
/// A settings change calls this while it still holds the control lock, right
/// after it records the change, and passes the result to
/// [`stop_withdrawn_runs`]. A later change that restores access cannot then
/// hide these runs from the stop check. Their watchers stop them in any case:
/// a watcher checks every settings state recorded since it last read them
/// (ADR-0061). Runs the change leaves allowed are not listed.
///
/// # Errors
///
/// Fails if the run journal cannot be read. The change is already recorded
/// and the watchers still stop the runs; the caller still waits for what
/// the settings withdraw, then reports that the runs were not all checked.
pub fn withdrawn_runs(control: &ControlStore) -> Result<Vec<Uuid>, RunError> {
    let (journal_root, store_id) = control.file_audit_context()?;
    let Some(journal) = RunJournal::open_existing(&journal_root, store_id)? else {
        return Ok(Vec::new());
    };
    Ok(journal
        .pending_starts()
        .into_iter()
        .filter(|start| withdrawn(control, start).is_some())
        .map(|start| start.run_id)
        .collect())
}

/// Wait for every pending run that the recorded settings no longer allow,
/// and every pending run in `also_withdrawn`, to stop and record its outcome.
///
/// Settings commands that can withdraw access call this after their change
/// is recorded and their control lock is released, so each run's watcher can
/// read the change. A run counts as stopped only when its supervisor released
/// its owner lock and an outcome other than `cleanup_unconfirmed` is recorded.
/// A run whose cleanup was unconfirmed, or which was acknowledged without an
/// outcome, may still have processes, so it is reported as unconfirmed, as is
/// a run still live when `wait` ends. The caller must not report the change
/// as complete while any run is unconfirmed. Model Git reads admitted under
/// earlier settings are waited for until the same deadline, and those still
/// live are listed in `unconfirmed_git_reads`.
pub fn stop_withdrawn_runs(
    data_root: &Path,
    wait: Duration,
    also_withdrawn: &[Uuid],
) -> Result<WithdrawnRuns, RunError> {
    let (journal_root, store_id, revision, affected) = {
        let control = open_control(data_root)?;
        let (journal_root, store_id) = control.file_audit_context()?;
        let affected: Vec<Uuid> = match RunJournal::open_existing(&journal_root, store_id)? {
            Some(journal) => journal
                .pending_starts()
                .into_iter()
                .filter(|start| {
                    also_withdrawn.contains(&start.run_id) || withdrawn(&control, start).is_some()
                })
                .map(|start| start.run_id)
                .collect(),
            None => Vec::new(),
        };
        (journal_root, store_id, control.revision(), affected)
    };
    let until = Instant::now() + wait;
    let mut runs = if affected.is_empty() {
        WithdrawnRuns::default()
    } else {
        for run_id in &affected {
            // A run still live at the deadline stays pending and is reported below.
            while matches!(probe_owner(&journal_root, *run_id)?, Owner::Live)
                && Instant::now() < until
            {
                thread::sleep(CONTROL_POLL);
            }
        }
        let journal = RunJournal::open(&journal_root, store_id)?;
        confirm_stopped(&journal_root, &journal, affected)?
    };
    // Every model Git read admitted under earlier settings is stopped by its
    // own watcher; one still live at the deadline is reported separately.
    runs.unconfirmed_git_reads = git_reads::wait_for_git_reads(&journal_root, revision, until)?;
    Ok(runs)
}

/// Split withdrawn runs into those observed to stop and the rest. The owner
/// lock is probed again after the journal is read, so a run whose supervisor
/// is still live is never counted as stopped.
fn confirm_stopped(
    journal_root: &Path,
    journal: &RunJournal,
    affected: Vec<Uuid>,
) -> Result<WithdrawnRuns, RunError> {
    let mut runs = WithdrawnRuns::default();
    for run_id in affected {
        let recorded = matches!(
            journal.outcome(run_id),
            Some(result) if result != RunResult::CleanupUnconfirmed
        );
        if recorded && matches!(probe_owner(journal_root, run_id)?, Owner::Ended(_)) {
            runs.stopped.push(run_id);
        } else {
            runs.unconfirmed.push(run_id);
        }
    }
    Ok(runs)
}

/// Map the runner's result to a recorded outcome and, for failures, an error.
/// A tree stopped because access was withdrawn is recorded as `revoked`. A
/// refused path is named by its role in `listed`.
fn settle(
    run_id: Uuid,
    result: Result<ProcessOutcome, ProcessError>,
    revoked: bool,
    listed: &ListedPaths,
) -> (RunFinish, Option<ProcessOutcome>, Option<RunError>) {
    match result {
        Ok(outcome) => {
            let finish = RunFinish {
                result: match outcome.termination {
                    Termination::Exited { code } => RunResult::Exited { code },
                    Termination::Signalled { signal } => RunResult::Signalled { signal },
                    Termination::DeadlineExceeded => RunResult::DeadlineExceeded,
                    Termination::Cancelled if revoked => RunResult::Revoked,
                    Termination::Cancelled => RunResult::Cancelled,
                    Termination::LimitExceeded { limit } => RunResult::LimitExceeded {
                        limit: match limit {
                            ResourceLimit::Memory => LimitKind::Memory,
                            ResourceLimit::Processes => LimitKind::Processes,
                            ResourceLimit::CpuTime => LimitKind::CpuTime,
                            ResourceLimit::Disk => LimitKind::Disk,
                        },
                    },
                },
                confinement: Some(record_confinement(outcome.confinement)),
                elapsed_ms: millis(outcome.elapsed),
                stdout_bytes: outcome.stdout.total_bytes,
                stderr_bytes: outcome.stderr.total_bytes,
                usage: outcome.usage.map(|usage| UsageRecord {
                    cpu_ms: millis(usage.cpu_time),
                    peak_memory_bytes: usage.peak_memory_bytes,
                    peak_disk_bytes: usage.peak_disk_bytes,
                }),
            };
            (finish, Some(outcome), None)
        }
        Err(source) => {
            let (result, error) = match source {
                ProcessError::Supervision(_) => (
                    RunResult::SupervisionFailed,
                    RunError::Supervision { run_id, source },
                ),
                ProcessError::CleanupUnconfirmed(_) => (
                    RunResult::CleanupUnconfirmed,
                    RunError::CleanupUnconfirmed { run_id, source },
                ),
                ProcessError::Ungranted(ungranted) => (
                    RunResult::NotStarted,
                    RunError::NotGranted {
                        run_id,
                        refusal: Box::new(listed.refusal(*ungranted)),
                    },
                ),
                source => (
                    RunResult::NotStarted,
                    RunError::NotStarted { run_id, source },
                ),
            };
            let finish = RunFinish {
                result,
                confinement: (result != RunResult::NotStarted).then_some(platform_confinement()),
                elapsed_ms: 0,
                stdout_bytes: 0,
                stderr_bytes: 0,
                usage: None,
            };
            (finish, None, Some(error))
        }
    }
}

/// The confinement a started run had when the runner reported no outcome.
/// Linux reports its ABI only in an outcome, so a failed run records ABI 0.
fn platform_confinement() -> ConfinementRecord {
    if cfg!(windows) {
        ConfinementRecord::AppContainer
    } else {
        ConfinementRecord::Landlock { abi: 0 }
    }
}

fn record_confinement(applied: AppliedConfinement) -> ConfinementRecord {
    match applied {
        AppliedConfinement::Landlock { abi, .. } => ConfinementRecord::Landlock { abi },
        // `run_confined` never reports an unconfined run; record the
        // container either way rather than claim less than applied.
        AppliedConfinement::AppContainer { .. } | AppliedConfinement::Unconfined => {
            ConfinementRecord::AppContainer
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Run every check that needs the settings, and build the spec, the
/// confinement, and the intent record.
fn prepare(
    control: &ControlStore,
    request: &RunRequest,
    platform: ProfilePlatform,
    data_root: &Path,
    credential_root: &Path,
) -> Result<Prepared, RunError> {
    // The platform runner checks these again, but only after the intent is
    // recorded; check them here so an out-of-range value records nothing.
    let limits = request.limits.validate().map_err(RunError::InvalidLimits)?;
    let tree = limits.tree.ok_or(RunError::Refused(
        "a trusted run needs tree limits; none were given",
    ))?;
    let disk = tree.max_disk_bytes.ok_or(RunError::Refused(
        "a trusted run needs a disk limit; none was given",
    ))?;
    let registration = control
        .workspace(request.workspace_id)
        .ok_or(ControlError::UnknownWorkspace)?;
    let permissions = registration.permissions();
    let scope = control.file_scope(request.workspace_id)?;
    if request.host_services && platform == ProfilePlatform::Windows {
        return Err(RunError::Refused(
            "host-service access is not available on Windows",
        ));
    }
    if request.model_tools && !permissions.model_tools {
        return Err(RunError::Refused(
            "the workspace model_tools preference is disabled",
        ));
    }
    // The turn chose a standing allow under a settings lock it released
    // before calling the runner. Recheck it under this lock so a change to
    // `prompt` or `deny` in between cannot start an unapproved run.
    if request.standing_allow
        && !(request.model_tools && allows_unattended(permissions, request.network))
    {
        return Err(RunError::Refused(STANDING_ALLOW_WITHDRAWN));
    }
    permitted(permissions, request.host_services, request.network).map_err(RunError::Refused)?;
    let status = control
        .profile(&request.profile)
        .ok_or(ControlError::UnknownProfile)?;
    let profile = status.profile();
    if profile.platform() != platform {
        return Err(RunError::Refused(
            "the profile was declared on another platform",
        ));
    }
    // A workspace runs only the profiles assigned to it (ADR-0107).
    if !control.profile_assigned(request.workspace_id, profile.id()) {
        return Err(RunError::Refused(PROFILE_NOT_ASSIGNED));
    }
    let root_folders = current_roots(control, profile)?;
    let roots: Vec<PathBuf> = root_folders.iter().map(|root| root.path.clone()).collect();
    // On Linux this needs a delegated cgroup; without one nothing is recorded.
    process::check_tree_limits().map_err(RunError::Limits)?;
    let workspace = native_form(scope.workspace.live_path()?)?;
    let working_directory = working_directory(&scope.workspace, &workspace, request)?;
    let path_entries = profile
        .path_entries()
        .iter()
        .map(|entry| {
            if entry.is_current()? {
                native_form(entry.live_path()?)
            } else {
                Err(RunError::StaleProfile(
                    "a PATH entry was moved, replaced, or removed",
                ))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let program = resolve_program(
        &request.program,
        &path_entries,
        profile.read_only_roots(),
        &scope.workspace,
        &workspace,
    )?;
    // A credentialed run is checked and its tokens read under this settings
    // lock, before anything is recorded (ADR-0149).
    let credentialed = if request.accounts.is_empty() {
        None
    } else {
        Some(credentialed::prepare(&credentialed::CredentialedRequest {
            control,
            data_root: credential_root,
            workspace_id: request.workspace_id,
            workspace: &scope.workspace,
            workspace_path: &workspace,
            working_directory: &working_directory,
            profile,
            path_entries: &path_entries,
            requested_program: &request.program,
            program: &program,
            arguments: &request.arguments,
            network: request.network,
            accounts: &request.accounts,
            fetched: &request.fetched_tokens,
        })?)
    };
    let run_id = Uuid::new_v4();
    let search_path = std::env::join_paths(&path_entries)
        .map_err(|_| RunError::Refused("a PATH entry contains the platform's list separator"))?;
    let mut environment = vec![(OsString::from("PATH"), search_path)];
    let listed_roots = roots.clone();
    let PlatformSetup {
        mut confinement,
        scratch,
        support_paths,
        package_cache,
    } = platform_setup(
        control,
        request,
        &scope.workspace,
        &workspace,
        roots,
        data_root,
        run_id,
        &mut environment,
    )?;
    for variable in profile.environment() {
        // A legacy profile may declare a runner-owned variable. The runner's
        // value was already set above and takes precedence; do not let the
        // profile override it.
        if crate::control::is_reserved_variable(variable.name()) {
            continue;
        }
        // A credentialed run's own variables replace any the profile sets
        // that could redirect a token, Git, or its configuration (ADR-0149).
        if credentialed.is_some() && credentialed::replaced_variable(variable.name()) {
            continue;
        }
        environment.push((variable.name().into(), variable.value().into()));
    }
    let (accounts, secrets) = match credentialed {
        Some(credentialed) => {
            environment.extend(credentialed.environment);
            (credentialed.accounts, credentialed.secrets)
        }
        None => (Vec::new(), Vec::new()),
    };
    // Folders granted to the workspace with `execute` join the sandbox after
    // every other entry, so the profile roots keep their positions (ADR-0118).
    #[cfg_attr(not(target_os = "linux"), expect(unused_mut))]
    let mut granted = granted_folder_roots(control, request.workspace_id)?;
    confinement.read_only.extend(granted.read_only);
    confinement.read_write.extend(granted.read_write);
    // A worktree workspace's Git folder lies in the parent's `.git`, its
    // recorded common folder, which joins a Linux sandbox read-write so Git
    // in the worktree can commit. On Windows the parent's container, which
    // the worktree shares, already holds it (ADR-0164).
    #[cfg(target_os = "linux")]
    if let Some((common, path)) = worktree_common_folder(control, request.workspace_id)? {
        confinement.read_write.push(path.clone());
        granted.checked.push(common.checked_folder(path)?);
    }
    // Bind each folder that was checked against its record to that record's
    // identity, so a folder moved into its place since is refused (ADR-0135).
    confinement.checked = bound_folders(
        &scope.workspace,
        &workspace,
        root_folders,
        granted.checked,
        control
            .package_cache_root(request.workspace_id)
            .zip(package_cache.as_deref()),
    )?;
    let package_cache_root = control.package_cache_root(request.workspace_id).cloned();
    let start = RunStart {
        run_id,
        workspace_id: request.workspace_id,
        settings_revision: control.revision(),
        profile_id: profile.id(),
        profile_name: profile.name().to_owned(),
        profile_revision: status.revision(),
        program: NativePath::from_path(&program)?,
        argument_count: request.arguments.len(),
        arguments_sha256: arguments_digest(&request.arguments),
        working_directory: NativePath::from_path(&working_directory)?,
        unix_sockets: if request.host_services {
            SocketMode::HostServices
        } else {
            SocketMode::PairsOnly
        },
        limits: Some(LimitsRecord {
            max_memory_bytes: tree.max_memory_bytes,
            max_processes: tree.max_processes,
            max_cpu_ms: millis(tree.max_cpu_time),
            max_disk_bytes: Some(disk),
        }),
        network: if request.network {
            Some(NetworkRecord {
                support_paths: support_paths
                    .iter()
                    .map(|path| NativePath::from_path(path))
                    .collect::<Result<_, _>>()?,
            })
        } else {
            None
        },
        package_cache: package_cache.is_some(),
        package_cache_root,
        model_origin: request.model_tools,
        standing_allow: request.standing_allow,
        github_host: None,
        github_host_id: None,
        accounts,
    };
    let listed = ListedPaths {
        profile: profile.name().to_owned(),
        roots: listed_roots,
        package_cache,
        workspace,
        granted_folders: granted.listed,
    };
    Ok(Prepared {
        start,
        spec: ProcessSpec {
            program,
            arguments: request.arguments.clone(),
            working_directory,
            environment,
        },
        confinement,
        granted_folder_ids: granted.ids,
        scratch,
        listed,
        secrets,
    })
}

/// Every folder a run's sandbox is bound to (ADR-0135): the workspace, the
/// profile roots, the granted folders, and the package cache when one is
/// listed, each with its record's identity and creation time. Each listed
/// folder is refused unless it is still the one recorded.
fn bound_folders(
    workspace_record: &DirectoryRecord,
    workspace: &Path,
    roots: Vec<CheckedFolder>,
    granted: Vec<CheckedFolder>,
    package_cache: Option<(&DirectoryRecord, &Path)>,
) -> Result<Vec<CheckedFolder>, RunError> {
    let mut checked = vec![workspace_record.checked_folder(workspace.to_path_buf())?];
    checked.extend(roots);
    checked.extend(granted);
    if let Some((record, cache)) = package_cache {
        checked.push(record.checked_folder(cache.to_path_buf())?);
    }
    Ok(checked)
}

/// Recheck each profile root and return its live path with its recorded
/// identity and creation time.
fn current_roots(
    control: &ControlStore,
    profile: &ToolchainProfile,
) -> Result<Vec<CheckedFolder>, RunError> {
    profile
        .read_only_roots()
        .iter()
        .map(|root| {
            if !root.is_current()? {
                return Err(RunError::StaleProfile(
                    "a read-only root was moved, replaced, or removed",
                ));
            }
            control.check_toolchain_root(root)?;
            Ok(root.checked_folder(native_form(root.live_path()?)?)?)
        })
        .collect()
}

/// The sandbox paths of the folders granted to a workspace with `execute`
/// (ADR-0118), as live native paths.
pub(crate) struct GrantedRoots {
    /// Folders a command may read and run: `execute` without `write`.
    pub(crate) read_only: Vec<PathBuf>,
    /// Folders a command may also change: `execute` with `write`.
    pub(crate) read_write: Vec<PathBuf>,
    /// The scope IDs of the folders the command can use.
    ids: Vec<WorkspaceId>,
    /// Every listed folder by name, for naming it in a refusal.
    pub(crate) listed: Vec<(String, PathBuf)>,
    /// Every listed folder with its recorded identity.
    pub(crate) checked: Vec<CheckedFolder>,
}

/// Recheck and list the workspace's granted folders that a command may use.
/// A folder without `execute` is for the file tools and adds nothing. A folder
/// that was moved, replaced, or removed, or that now overlaps application
/// storage, refuses the run rather than silently dropping access.
pub(crate) fn granted_folder_roots(
    control: &ControlStore,
    workspace_id: WorkspaceId,
) -> Result<GrantedRoots, RunError> {
    let mut roots = GrantedRoots {
        read_only: Vec::new(),
        read_write: Vec::new(),
        ids: Vec::new(),
        listed: Vec::new(),
        checked: Vec::new(),
    };
    for folder in control.granted_folders(workspace_id) {
        let access = folder.access();
        if !access.execute {
            continue;
        }
        control
            .check_scope_directory(folder.id())
            .map_err(|_| RunError::Refused("a granted folder was moved, replaced, or removed"))?;
        let path = native_form(folder.directory().live_path()?)?;
        roots.ids.push(folder.id());
        roots.listed.push((folder.name().to_owned(), path.clone()));
        roots
            .checked
            .push(folder.directory().checked_folder(path.clone())?);
        if access.write {
            roots.read_write.push(path);
        } else {
            roots.read_only.push(path);
        }
    }
    Ok(roots)
}

/// Resolve the working directory inside the workspace.
fn working_directory(
    record: &DirectoryRecord,
    workspace: &Path,
    request: &RunRequest,
) -> Result<PathBuf, RunError> {
    let Some(relative) = &request.working_directory else {
        return Ok(workspace.to_path_buf());
    };
    RelativePath::new(relative)
        .map_err(|_| RunError::Refused("the working directory must be workspace-relative"))?;
    let directory = DirectoryRecord::capture(&workspace.join(relative))?;
    if !record.contains(&directory)? {
        return Err(RunError::Refused(
            "the working directory must stay inside the workspace",
        ));
    }
    native_form(directory.live_path()?)
}

/// Find the program and require it to lie inside a profile root or the
/// workspace. The path that runs is the one found, before links resolve.
fn resolve_program(
    program: &Path,
    path_entries: &[PathBuf],
    roots: &[DirectoryRecord],
    workspace_record: &DirectoryRecord,
    workspace: &Path,
) -> Result<PathBuf, RunError> {
    let mut components = program.components();
    let bare = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    let candidate = if bare {
        search(program, path_entries).ok_or(RunError::Program(
            "no profile PATH entry contains this program",
        ))?
    } else if program.is_absolute() {
        program.to_path_buf()
    } else {
        RelativePath::new(program).map_err(|_| {
            RunError::Program("a relative program path must stay inside the workspace")
        })?;
        workspace.join(program)
    };
    let resolved = fs::canonicalize(&candidate)
        .map_err(|_| RunError::Program("the program does not exist"))?;
    if !fs::metadata(&resolved).is_ok_and(|metadata| metadata.is_file()) {
        return Err(RunError::Program("the program is not a regular file"));
    }
    let parent = resolved
        .parent()
        .ok_or(RunError::Program("the program has no parent directory"))?;
    let directory = DirectoryRecord::capture(parent)?;
    let mut allowed = workspace_record.contains(&directory)?;
    for root in roots {
        allowed = allowed || root.contains(&directory)?;
    }
    if !allowed {
        return Err(RunError::Program(
            "the program must lie inside a profile root or the workspace",
        ));
    }
    native_form(candidate)
}

/// Whether a bare `program` is on `profile`'s current `PATH` entries, as the
/// runner searches them. Entries moved or replaced since they were recorded
/// are skipped. The runner repeats every check, the root check included, when
/// it runs.
pub(crate) fn profile_finds(profile: &crate::control::ToolchainProfile, program: &Path) -> bool {
    let entries: Vec<PathBuf> = profile
        .path_entries()
        .iter()
        .filter(|entry| entry.is_current().unwrap_or(false))
        .filter_map(|entry| entry.live_path().ok())
        .filter_map(|path| native_form(path).ok())
        .collect();
    search(program, &entries).is_some()
}

/// Search the profile's `PATH` entries, never the caller's. On Windows a
/// name without an extension also matches `<name>.exe`.
fn search(name: &Path, path_entries: &[PathBuf]) -> Option<PathBuf> {
    for entry in path_entries {
        let mut names = vec![entry.join(name)];
        if cfg!(windows) && name.extension().is_none() {
            names.insert(0, entry.join(name).with_extension("exe"));
        }
        if let Some(found) = names.into_iter().find(|path| path.is_file()) {
            return Some(found);
        }
    }
    None
}

/// The platform network mode a request selects.
#[cfg(any(target_os = "linux", windows))]
fn network_access(request: &RunRequest) -> NetworkAccess {
    if request.network {
        NetworkAccess::Internet
    } else {
        NetworkAccess::Denied
    }
}

/// What [`platform_setup`] builds for one run.
struct PlatformSetup {
    confinement: Confinement,
    /// The Linux per-run scratch directory.
    scratch: Option<Scratch>,
    /// The resolver and certificate paths added for network access.
    support_paths: Vec<PathBuf>,
    /// The package cache root the run lists, if any.
    package_cache: Option<PathBuf>,
}

/// Build the platform confinement and the runner-owned variables.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn platform_setup(
    control: &ControlStore,
    request: &RunRequest,
    _workspace_record: &DirectoryRecord,
    workspace: &Path,
    roots: Vec<PathBuf>,
    data_root: &Path,
    run_id: Uuid,
    environment: &mut Vec<(OsString, OsString)>,
) -> Result<PlatformSetup, RunError> {
    let parent = data_root.join("run-scratch");
    crate::storage::create_private_directories(&parent)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let path = parent.join(run_id.to_string());
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&path)?;
    }
    let scratch = Scratch {
        path: path.clone(),
        removed: false,
    };
    for name in ["HOME", "TMPDIR", "XDG_CACHE_HOME"] {
        environment.push((name.into(), path.clone().into_os_string()));
    }
    let mut read_only = roots;
    read_only.extend(
        READ_ONLY_DEVICES
            .iter()
            .map(PathBuf::from)
            .filter(|device| device.exists()),
    );
    let support_paths = if request.network {
        process::network_support_paths()?
    } else {
        Vec::new()
    };
    read_only.extend(support_paths.iter().cloned());
    // Expose only this workspace's fetched-package cache. Application storage
    // otherwise stays outside the run's view.
    let package_cache = package_cache_path(control, data_root, request.workspace_id);
    if let Some(cache) = &package_cache {
        read_only.push(cache.clone());
        environment.push(("OMGCODE_PACKAGE_CACHE".into(), cache.as_os_str().to_owned()));
    }
    let confinement = Confinement {
        read_only,
        read_write: vec![workspace.to_path_buf(), path, PathBuf::from("/dev/null")],
        unix_sockets: if request.host_services {
            UnixSocketAccess::HostServices
        } else {
            UnixSocketAccess::PairsOnly
        },
        network: network_access(request),
        container: None,
        checked: Vec::new(),
    };
    Ok(PlatformSetup {
        confinement,
        scratch: Some(scratch),
        support_paths,
        package_cache,
    })
}

/// The private package cache for one workspace, when it exists as a plain
/// directory. A configured root outside application storage takes precedence.
/// Linux falls back to its application-storage cache; Windows has no fallback.
/// A link or other entry is not exposed.
fn package_cache_path(
    control: &ControlStore,
    data_root: &Path,
    workspace_id: WorkspaceId,
) -> Option<PathBuf> {
    let path = match control.package_cache_root(workspace_id) {
        Some(root) => {
            if !root.is_current().ok()? {
                return None;
            }
            root.live_path().ok()?
        }
        None => {
            #[cfg(target_os = "linux")]
            {
                data_root
                    .join("package-cache")
                    .join(workspace_id.to_string())
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = data_root;
                return None;
            }
        }
    };
    // Normalize a recorded Windows path to the drive-letter form tools accept.
    let path = native_form(path).ok()?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Some(path),
        _ => None,
    }
}

/// Build the platform confinement and the runner-owned variables. Windows
/// adds no support paths for network access: name resolution and
/// certificates come from system services.
///
/// The workspace must hold an active read-write grant, and no grant of the
/// workspace may be pending or being revoked. Profile roots are checked
/// against their live ACLs by the runner; roots that every application
/// package can read need no grant.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn platform_setup(
    control: &ControlStore,
    request: &RunRequest,
    workspace_record: &DirectoryRecord,
    workspace: &Path,
    roots: Vec<PathBuf>,
    data_root: &Path,
    _run_id: Uuid,
    environment: &mut Vec<(OsString, OsString)>,
) -> Result<PlatformSetup, RunError> {
    use crate::control::container_name;

    workspace_access(control, request.workspace_id, workspace_record, false)
        .map_err(RunError::Refused)?;
    // A worktree workspace runs in its parent's container (ADR-0164).
    let name = container_name(control.settings_owner(request.workspace_id))?;
    let home = native_form(omgcode_platform::container::profile_folder(&name)?)?;
    let local = std::env::var_os("LOCALAPPDATA").ok_or(RunError::Refused(
        "LOCALAPPDATA must be set to start a container process",
    ))?;
    environment.push(("LOCALAPPDATA".into(), local));
    for name in ["SystemRoot", "windir"] {
        if let Some(value) = std::env::var_os(name) {
            environment.push((name.into(), value));
        }
    }
    environment.push(("HOME".into(), home.clone().into_os_string()));
    environment.push(("USERPROFILE".into(), home.into_os_string()));
    let package_cache = package_cache_path(control, data_root, request.workspace_id);
    let mut read_only = roots;
    if let Some(cache) = &package_cache {
        read_only.push(cache.clone());
        environment.push(("OMGCODE_PACKAGE_CACHE".into(), cache.as_os_str().to_owned()));
    }
    let mut read_write = vec![workspace.to_path_buf()];
    // A workspace and its session worktrees share one container, which can
    // write each of their folders: the parent's holds the worktrees' Git
    // folders in `.git`, and each worktree has its own grant. Every other one
    // of those folders joins the writable roots, so that the container's
    // access is checked and growth there counts against the disk limit
    // (ADR-0164). A folder that is no longer the recorded one is left out:
    // the container's grant follows the folder, not the path.
    for (id, folder) in container_siblings(control, request.workspace_id) {
        // A sibling with no recorded grant gives the container no access to
        // its folder: a worktree whose removal revoked its grant but kept the
        // folder. Only a grant that is pending or being revoked refuses.
        let granted = control
            .container_grants()
            .iter()
            .any(|status| status.grant().workspace_id() == id);
        if !granted || !folder.is_current()? {
            continue;
        }
        workspace_access(control, id, folder, false).map_err(|_| {
            RunError::Refused(
                "a container grant of a workspace that shares this sandbox, its parent or one of \
                 its session worktrees, is pending or being revoked; finish that change, or \
                 `omgcode workspace remove-worktree` for a worktree, first",
            )
        })?;
        read_write.push(native_form(folder.live_path()?)?);
    }
    let confinement = Confinement {
        read_only,
        read_write,
        unix_sockets: UnixSocketAccess::PairsOnly,
        network: network_access(request),
        container: Some(name),
        checked: Vec::new(),
    };
    Ok(PlatformSetup {
        confinement,
        scratch: None,
        support_paths: Vec::new(),
        package_cache,
    })
}

/// The other workspaces that run in the container of `workspace`, with their
/// recorded folders: its parent and the parent's other session worktrees for
/// a worktree, or its worktrees for a parent (ADR-0164).
/// A worktree workspace's recorded common folder, the parent's `.git`, with
/// its native path, or `None` for any other workspace (ADR-0164). It joins a
/// Linux command run's sandbox read-write, bound to its identity, and a
/// credentialed run checks its configuration. A `.git` that was moved or
/// replaced since it was recorded is refused.
pub(super) fn worktree_common_folder(
    control: &ControlStore,
    workspace_id: WorkspaceId,
) -> Result<Option<(&DirectoryRecord, PathBuf)>, RunError> {
    let Some(record) = control.worktree(workspace_id) else {
        return Ok(None);
    };
    let common = record.common_git();
    if !common.is_current()? {
        return Err(RunError::Refused(
            "the parent repository's .git folder was moved, replaced, or removed",
        ));
    }
    let path = native_form(common.live_path()?)?;
    Ok(Some((common, path)))
}

#[cfg_attr(all(not(windows), not(test)), expect(dead_code))]
fn container_siblings(
    control: &ControlStore,
    workspace: WorkspaceId,
) -> Vec<(WorkspaceId, &DirectoryRecord)> {
    let owner = control.settings_owner(workspace);
    let mut siblings = Vec::new();
    if owner != workspace
        && let Some(parent) = control.workspace(owner)
    {
        siblings.push((owner, parent.directory_record()));
    }
    for worktree in control.worktrees() {
        if worktree.parent_id() == owner && worktree.id() != workspace {
            siblings.push((worktree.id(), worktree.directory()));
        }
    }
    siblings
}

#[cfg(not(any(target_os = "linux", windows)))]
#[allow(clippy::too_many_arguments)]
fn platform_setup(
    _control: &ControlStore,
    _request: &RunRequest,
    _workspace_record: &DirectoryRecord,
    _workspace: &Path,
    _roots: Vec<PathBuf>,
    _data_root: &Path,
    _run_id: Uuid,
    _environment: &mut Vec<(OsString, OsString)>,
) -> Result<PlatformSetup, RunError> {
    Err(RunError::Refused(
        "trusted runs exist only on Linux and Windows",
    ))
}

/// Use the ordinary drive-letter form of a canonical Windows path, which
/// tools accept more widely than the `\\?\` form. Other prefixes, such as
/// network shares, are refused.
#[cfg(windows)]
pub(crate) fn native_form(path: PathBuf) -> Result<PathBuf, RunError> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::Prefix;
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => Ok(path),
            Prefix::VerbatimDisk(_) => {
                let units: Vec<u16> = path.as_os_str().encode_wide().skip(4).collect();
                Ok(PathBuf::from(OsString::from_wide(&units)))
            }
            _ => Err(RunError::Refused(
                "run paths must be on a local drive letter",
            )),
        },
        _ => Err(RunError::Refused("run paths must be absolute")),
    }
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn native_form(path: PathBuf) -> Result<PathBuf, RunError> {
    Ok(path)
}

/// Open existing settings, waiting briefly for another command's lock.
fn open_control(data_root: &Path) -> Result<ControlStore, RunError> {
    let until = Instant::now() + CONTROL_WAIT;
    loop {
        match ControlStore::open_existing(data_root) {
            Ok(Some(store)) => return Ok(store),
            Ok(None) => {
                return Err(RunError::Refused("workspace control is not initialized"));
            }
            Err(ControlError::Busy) if Instant::now() < until => thread::sleep(CONTROL_POLL),
            Err(error) => return Err(error.into()),
        }
    }
}

/// Recent run records and pending runs.
pub fn audit(data_root: &Path, limit: usize) -> Result<RunAuditView, RunError> {
    let control = open_control(data_root)?;
    let (root, store_id) = control.file_audit_context()?;
    let journal = RunJournal::open(&root, store_id)?;
    Ok(RunAuditView {
        pending: journal.pending().to_vec(),
        entries: describe(journal.entries(limit)?)?,
    })
}

/// The result of [`audit_existing`].
#[derive(Debug)]
pub enum RecentRuns {
    /// The newest events, oldest first.
    Events(RunAuditView),
    /// No settings store or no run journal exists. Nothing was created.
    Absent,
    /// The settings store or the run journal is locked by another holder.
    Busy,
}

/// Recent run records for a read-only view (ADR-0086).
///
/// Unlike [`audit`], it never creates the settings store, the run journal, or
/// a directory, and it never waits: a lock held by another holder is reported
/// as [`RecentRuns::Busy`] at once. A run holds the settings lock and the
/// journal lock only while it records its start, and the journal lock again
/// only while it records its finish, not while the program runs, so `Busy` is
/// brief.
pub fn audit_existing(data_root: &Path, limit: usize) -> Result<RecentRuns, RunError> {
    let control = match ControlStore::open_existing(data_root) {
        Ok(Some(store)) => store,
        Ok(None) => return Ok(RecentRuns::Absent),
        Err(ControlError::Busy) => return Ok(RecentRuns::Busy),
        Err(error) => return Err(error.into()),
    };
    let (root, store_id) = control.file_audit_context()?;
    // The settings store stays open across the read. [`archive`] moves the
    // journal holding only that lock, after it releases the journal's own,
    // and a Windows journal handle denies delete sharing, so a read opened
    // in that gap would make the archive fail. The journal is bounded by
    // its byte and event limits, and the desktop waits two seconds for the
    // store, so this read delays a send or a settings change, not refuses it.
    let journal = match RunJournal::try_open_existing(&root, store_id) {
        Ok(Some(journal)) => journal,
        Ok(None) => return Ok(RecentRuns::Absent),
        Err(RunJournalError::Busy) => return Ok(RecentRuns::Busy),
        Err(error) => return Err(error.into()),
    };
    Ok(RecentRuns::Events(RunAuditView {
        pending: journal.pending().to_vec(),
        entries: describe(journal.entries(limit)?)?,
    }))
}

/// Records from an archived run journal of this store.
pub fn audit_archive(
    data_root: &Path,
    path: &Path,
    limit: usize,
) -> Result<RunAuditView, RunError> {
    let control = open_control(data_root)?;
    let (_, store_id) = control.file_audit_context()?;
    // A bare file name names a file in the current directory.
    let parent = match path.parent() {
        Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
        Some(parent) => parent,
        None => return Err(RunError::Refused("the archive needs a parent directory")),
    };
    let directory = control.file_archive_directory(parent)?;
    let name = path
        .file_name()
        .ok_or(RunError::Refused("the archive needs a file name"))?;
    let journal = RunJournal::open_archive(&directory.join(name), store_id)?;
    Ok(RunAuditView {
        pending: journal.pending().to_vec(),
        entries: describe(journal.entries(limit)?)?,
    })
}

/// Clear a pending run after inspection. This retries nothing.
///
/// A run whose supervising process is still live is refused: its outcome is
/// still to come. A Linux run whose caller ended early can leave its scratch
/// directory; it is removed here. The result says whether one was found and
/// removed.
pub fn acknowledge(data_root: &Path, run_id: Uuid) -> Result<Option<bool>, RunError> {
    let control = open_control(data_root)?;
    let (root, store_id) = control.file_audit_context()?;
    // The released owner lock stays held here until the record is written.
    let Owner::Ended(owner) = probe_owner(&root, run_id)? else {
        return Err(RunError::Live(run_id));
    };
    RunJournal::open(&root, store_id)?.acknowledge(run_id)?;
    if owner.is_some() {
        drop(owner);
        let _ = fs::remove_file(owner_path(&root, run_id));
    }
    let scratch = root.join("run-scratch").join(run_id.to_string());
    Ok(match fs::symlink_metadata(&scratch) {
        Ok(metadata) if metadata.is_dir() => Some(fs::remove_dir_all(&scratch).is_ok()),
        _ => None,
    })
}

/// Move a run journal with no pending runs into an existing private
/// directory outside development data. The control lock is held throughout.
pub fn archive(data_root: &Path, archive_directory: &Path) -> Result<RunsArchived, RunError> {
    let control = open_control(data_root)?;
    let (root, store_id) = control.file_audit_context()?;
    let directory = control.file_archive_directory(archive_directory)?;
    let archived = RunJournal::archive(&root, store_id, &directory)?;
    Ok(RunsArchived {
        archive: NativePath::from_path(&archived.path)?,
        sha256: archived.sha256,
        event_count: archived.event_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Access;
    use crate::run_journal::arguments_digest;

    /// A registered workspace whose settings allow runs, and the journal
    /// root the runs use.
    fn store(directory: &Path) -> (PathBuf, WorkspaceId, PathBuf, Uuid) {
        let data = directory.join("data");
        let root = directory.join("dev");
        let workspace = root.join("work");
        fs::create_dir_all(&workspace).expect("workspace");
        let mut control = ControlStore::open(&data).expect("control store");
        control.set_development_root(&root, 0).expect("root");
        let id = control
            .register_workspace(&workspace, control.revision())
            .expect("register")
            .id();
        let permissions = PermissionSet {
            execute: Access::Prompt,
            ..PermissionSet::default()
        };
        control
            .set_permissions(id, permissions, control.revision())
            .expect("permissions");
        let (journal_root, store_id) = control.file_audit_context().expect("context");
        (data, id, journal_root, store_id)
    }

    /// A run of a profile that was never recorded, so the settings no longer
    /// allow it.
    fn withdrawn_start(workspace_id: WorkspaceId) -> RunStart {
        RunStart {
            run_id: Uuid::new_v4(),
            workspace_id,
            settings_revision: 3,
            profile_id: Uuid::new_v4(),
            profile_name: "removed".into(),
            profile_revision: 2,
            program: NativePath::from_path(&std::env::temp_dir().join("tool"))
                .expect("native path"),
            argument_count: 0,
            arguments_sha256: arguments_digest(&[]),
            working_directory: NativePath::from_path(&std::env::temp_dir()).expect("native path"),
            unix_sockets: SocketMode::PairsOnly,
            limits: None,
            network: None,
            package_cache: false,
            package_cache_root: None,
            model_origin: false,
            standing_allow: false,
            github_host: None,
            github_host_id: None,
            accounts: Vec::new(),
        }
    }

    fn finished(result: RunResult) -> RunFinish {
        RunFinish {
            result,
            confinement: Some(platform_confinement()),
            elapsed_ms: 1,
            stdout_bytes: 0,
            stderr_bytes: 0,
            usage: None,
        }
    }

    /// A path the container cannot use is a `not_started` run with no
    /// confinement, like any other refused start, and its error names the
    /// path's role instead of the path. Other start failures are unchanged.
    #[test]
    fn an_ungranted_path_is_recorded_as_not_started_and_named_by_its_role() {
        use omgcode_platform::container::ContainerAccess;
        use omgcode_platform::process::{ConfinementEntry, UngrantedPath};

        let base = std::env::temp_dir().join("omgcode-settle-user");
        let root = base.join("toolchain-kappa");
        let listed = ListedPaths {
            profile: "tools".into(),
            roots: vec![base.join("system-lambda"), root.clone()],
            package_cache: None,
            workspace: base.join("work-mu"),
            granted_folders: Vec::new(),
        };
        let run_id = Uuid::new_v4();
        let ungranted = UngrantedPath {
            entry: ConfinementEntry::ReadOnly(1),
            path: root.clone(),
            needed: ContainerAccess::ReadExecute,
            granted: None,
        };
        let (finish, outcome, failure) = settle(
            run_id,
            Err(ProcessError::Ungranted(Box::new(ungranted))),
            false,
            &listed,
        );
        assert_eq!(finish.result, RunResult::NotStarted);
        assert!(finish.confinement.is_none(), "{finish:?}");
        assert!(outcome.is_none());
        let Some(RunError::NotGranted {
            run_id: refused,
            refusal,
        }) = failure
        else {
            panic!("expected a refused path, got {failure:?}");
        };
        assert_eq!(refused, run_id);
        assert_eq!(
            refusal.role(),
            &RefusedPathRole::ProfileRoot {
                profile: "tools".into(),
                number: 2,
            }
        );
        assert_eq!(refusal.path(), root);
        let text = RunError::NotGranted { run_id, refusal }.to_string();
        assert!(
            text.starts_with(&format!(
                "run {run_id} did not start: the workspace's sandbox has no access to root 2 of toolchain profile `tools`"
            )),
            "{text}"
        );
        assert!(!text.contains("omgcode-settle-user"), "{text}");
        assert!(!text.contains("toolchain-kappa"), "{text}");

        let missing = io::Error::new(io::ErrorKind::NotFound, "no profile");
        let (finish, _, failure) = settle(
            run_id,
            Err(ProcessError::Confinement(missing)),
            false,
            &listed,
        );
        assert_eq!(finish.result, RunResult::NotStarted);
        assert!(
            matches!(failure, Some(RunError::NotStarted { .. })),
            "{failure:?}"
        );
    }

    /// A run of a recorded profile, so the settings still allow it on Linux.
    #[cfg(target_os = "linux")]
    fn allowed_start(data: &Path, directory: &Path, workspace_id: WorkspaceId) -> RunStart {
        let tools = directory.join("tools");
        fs::create_dir(&tools).expect("tools");
        let mut control = ControlStore::open(data).expect("control store");
        let profile = control
            .add_profile(
                &crate::control::ProfileDeclaration {
                    name: "kept".into(),
                    read_only_roots: vec![tools],
                    path_entries: Vec::new(),
                    environment: Vec::new(),
                },
                control.revision(),
            )
            .expect("profile");
        control
            .assign_profile(workspace_id, "kept", control.revision())
            .expect("assign profile");
        let mut start = withdrawn_start(workspace_id);
        start.profile_id = profile.id();
        start.profile_name = "kept".into();
        start
    }

    /// A withdrawn run whose cleanup was unconfirmed may still have
    /// processes, so a settings change never reports it stopped.
    /// Direct callers get the same range checks as the CLI flags, before
    /// anything is recorded.
    #[test]
    fn out_of_range_limits_are_refused_before_recording() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, _store_id) = store(directory.path());
        let roomy = process::TreeLimits {
            max_memory_bytes: 1024 * 1024 * 1024,
            max_processes: 64,
            max_cpu_time: Duration::from_secs(60),
            max_disk_bytes: Some(1024 * 1024 * 1024),
        };
        let cases = [
            process::TreeLimits {
                max_memory_bytes: 1024 * 1024,
                ..roomy
            },
            process::TreeLimits {
                max_processes: 0,
                ..roomy
            },
            process::TreeLimits {
                max_cpu_time: Duration::ZERO,
                ..roomy
            },
            process::TreeLimits {
                max_disk_bytes: Some(1024),
                ..roomy
            },
            process::TreeLimits {
                max_disk_bytes: Some(MAX_TREE_DISK_BYTES + 1),
                ..roomy
            },
        ];
        for tree in cases {
            let request = RunRequest {
                workspace_id,
                profile: "system".into(),
                program: PathBuf::from("true"),
                arguments: Vec::new(),
                working_directory: None,
                host_services: false,
                network: false,
                model_tools: false,
                standing_allow: false,
                accounts: Vec::new(),
                fetched_tokens: Vec::new(),
                limits: ProcessLimits {
                    tree: Some(tree),
                    ..ProcessLimits::default()
                },
            };
            let result = run(&data, &request, &CancelSignal::new());
            assert!(
                matches!(result, Err(RunError::InvalidLimits(_))),
                "{tree:?}: {result:?}"
            );
        }
        assert!(!journal_root.join("runs-v1.jsonl").exists());
    }

    #[test]
    fn audit_existing_creates_nothing_and_reports_absence() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");

        // No settings store.
        assert!(matches!(
            audit_existing(&data, 10).expect("audit"),
            RecentRuns::Absent
        ));
        assert!(!data.exists());

        // A store, but no run journal.
        let (data, _workspace, journal_root, _store_id) = store(directory.path());
        assert!(matches!(
            audit_existing(&data, 10).expect("audit"),
            RecentRuns::Absent
        ));
        assert!(!journal_root.join("runs-v1.jsonl").exists());
    }

    #[test]
    fn audit_existing_lists_events_and_reports_a_held_lock_without_waiting() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, store_id) = store(directory.path());
        let start = withdrawn_start(workspace_id);
        let mut journal = RunJournal::open(&journal_root, store_id).expect("journal");
        journal.start(start).expect("start");

        // The writer still holds the journal lock.
        let began = Instant::now();
        let busy = audit_existing(&data, 10).expect("audit");
        assert!(matches!(busy, RecentRuns::Busy), "{busy:?}");
        assert!(began.elapsed() < Duration::from_secs(1));
        drop(journal);

        match audit_existing(&data, 10).expect("audit") {
            RecentRuns::Events(view) => assert_eq!(view.entries.len(), 2),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn withdrawn_runs_with_unconfirmed_cleanup_stay_unconfirmed() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, store_id) = store(directory.path());
        let start = withdrawn_start(workspace_id);
        let run_id = start.run_id;
        let mut journal = RunJournal::open(&journal_root, store_id).expect("journal");
        journal.start(start).expect("start");
        journal
            .finish(run_id, finished(RunResult::CleanupUnconfirmed))
            .expect("finish");
        drop(journal);
        let runs = stop_withdrawn_runs(&data, Duration::from_millis(100), &[]).expect("check");
        assert_eq!(runs.unconfirmed, vec![run_id]);
        assert!(runs.stopped.is_empty());
    }

    /// Acknowledging a run records no outcome, so it is not evidence that a
    /// withdrawn run stopped; only a recorded outcome is.
    #[test]
    fn acknowledged_runs_are_not_confirmed_as_stopped() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (_data, workspace_id, journal_root, store_id) = store(directory.path());
        let (abandoned, recorded) = (withdrawn_start(workspace_id), withdrawn_start(workspace_id));
        let (abandoned_id, recorded_id) = (abandoned.run_id, recorded.run_id);
        let mut journal = RunJournal::open(&journal_root, store_id).expect("journal");
        journal.start(abandoned).expect("start");
        journal.start(recorded).expect("start");
        journal.acknowledge(abandoned_id).expect("acknowledge");
        journal
            .finish(recorded_id, finished(RunResult::Revoked))
            .expect("finish");
        let runs = confirm_stopped(&journal_root, &journal, vec![abandoned_id, recorded_id])
            .expect("confirm");
        assert_eq!(runs.unconfirmed, vec![abandoned_id]);
        assert_eq!(runs.stopped, vec![recorded_id]);
    }

    /// A workspace and its session worktrees share one container, so a
    /// revocation of any of their grants lists the runs of all (ADR-0164).
    #[test]
    fn a_revocation_lists_the_runs_of_every_workspace_in_the_container() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, parent, journal_root, store_id) = store(directory.path());
        let mut control = open_control(&data).expect("control");
        fs::create_dir(directory.path().join("dev/work/.git")).expect("git folder");
        let other_folder = directory.path().join("dev/other");
        fs::create_dir(&other_folder).expect("other");
        let other = control
            .register_workspace(&other_folder, control.revision())
            .expect("other")
            .id();
        let root = control.prepare_worktree_root().expect("root");
        let folder = root
            .live_path()
            .expect("root path")
            .join("work-topic-a1b2c3");
        fs::create_dir(&folder).expect("worktree folder");
        let common = control.parent_common_git(parent).expect("common");
        let child = control
            .register_worktree(
                parent,
                &root,
                &folder,
                &common,
                "omgcode/topic-a1b2c3",
                control.revision(),
            )
            .expect("worktree")
            .id();
        assert_eq!(control.container_members(child), vec![parent, child]);
        assert_eq!(control.container_members(other), vec![other]);
        drop(control);
        let mut journal = RunJournal::open(&journal_root, store_id).expect("journal");
        let mut ids = Vec::new();
        for workspace in [parent, child, other] {
            let start = withdrawn_start(workspace);
            ids.push(start.run_id);
            journal.start(start).expect("start");
        }
        drop(journal);
        let control = open_control(&data).expect("control");
        for workspace in [parent, child] {
            let mut runs = workspace_runs(&control, workspace).expect("runs");
            runs.sort();
            let mut shared = vec![ids[0], ids[1]];
            shared.sort();
            assert_eq!(runs, shared);
        }
        assert_eq!(workspace_runs(&control, other).expect("runs"), vec![ids[2]]);
    }

    /// Runs that a container revocation names are waited for even when the
    /// remaining settings would allow them. Linux only, for the reason given
    /// on `allowed_runs_are_not_waited_for`.
    #[cfg(target_os = "linux")]
    #[test]
    fn named_runs_are_waited_for_even_when_allowed() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, store_id) = store(directory.path());
        let start = allowed_start(&data, directory.path(), workspace_id);
        let run_id = start.run_id;
        let _owner = OwnerLock::acquire(&journal_root, run_id).expect("owner lock");
        RunJournal::open(&journal_root, store_id)
            .expect("journal")
            .start(start)
            .expect("start");
        let control = open_control(&data).expect("control");
        assert_eq!(
            workspace_runs(&control, workspace_id).expect("runs"),
            vec![run_id]
        );
        assert!(
            workspace_runs(&control, WorkspaceId::fresh())
                .expect("runs")
                .is_empty()
        );
        drop(control);
        let runs =
            stop_withdrawn_runs(&data, Duration::from_millis(100), &[run_id]).expect("check");
        assert_eq!(runs.unconfirmed, vec![run_id]);
    }

    /// Only pending runs that the settings withdraw are listed. A run that
    /// recorded its outcome is not pending, so it is not listed again.
    #[test]
    fn withdrawn_runs_lists_only_pending_withdrawn_runs() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, store_id) = store(directory.path());
        let control = open_control(&data).expect("control");
        assert!(withdrawn_runs(&control).expect("no journal").is_empty());
        drop(control);
        let (pending, finished_start) =
            (withdrawn_start(workspace_id), withdrawn_start(workspace_id));
        let (pending_id, finished_id) = (pending.run_id, finished_start.run_id);
        let mut journal = RunJournal::open(&journal_root, store_id).expect("journal");
        journal.start(pending).expect("start");
        journal.start(finished_start).expect("start");
        journal
            .finish(finished_id, finished(RunResult::Revoked))
            .expect("finish");
        drop(journal);
        let control = open_control(&data).expect("control");
        assert_eq!(withdrawn_runs(&control).expect("runs"), vec![pending_id]);
    }

    /// A withdrawal undone before the watcher reads the settings still
    /// withdraws the run: the state after the withdrawal is in the history,
    /// while the live settings allow the run again (ADR-0061). A history
    /// that never withdrew the run leaves it alone. Linux only, for the
    /// reason given on `allowed_runs_are_not_waited_for`.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_withdrawal_undone_before_the_watcher_reads_still_withdraws_the_run() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, store_id) = store(directory.path());
        let start = allowed_start(&data, directory.path(), workspace_id);
        RunJournal::open(&journal_root, store_id)
            .expect("journal")
            .start(start.clone())
            .expect("start");
        let mut control = ControlStore::open(&data).expect("control store");
        let from = control.event_count();
        let allowed = control
            .workspace(workspace_id)
            .expect("registered")
            .permissions();
        let revoked = PermissionSet {
            execute: Access::Deny,
            ..allowed
        };
        control
            .set_permissions(workspace_id, revoked, control.revision())
            .expect("revoke");
        assert_eq!(
            withdrawn_runs(&control).expect("revoked"),
            vec![start.run_id]
        );
        control
            .set_permissions(workspace_id, allowed, control.revision())
            .expect("restore");
        assert!(withdrawn_runs(&control).expect("restored").is_empty());
        let count = control.event_count();
        drop(control);

        let (mut control, history) = ControlStore::open_existing_since(&data, from)
            .expect("replay")
            .expect("settings exist");
        assert!(
            withdrawn(&control, &start).is_none(),
            "live settings allow it"
        );
        assert_eq!(
            withdrawn_since(&mut control, history, &start),
            Some("the workspace execute preference is disabled")
        );
        drop(control);
        let (mut control, history) = ControlStore::open_existing_since(&data, count)
            .expect("replay")
            .expect("settings exist");
        assert_eq!(withdrawn_since(&mut control, history, &start), None);
    }

    /// The revocation count a run's watcher compares changes when a
    /// revocation of the workspace is requested. It survives the grant's
    /// removal and replay, and other workspaces keep their own count.
    #[test]
    fn revocation_counts_survive_the_removed_grant_and_replay() {
        use crate::control::ContainerGrantAccess;

        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, _journal_root, _store_id) = store(directory.path());
        let tools = directory.path().join("tools");
        fs::create_dir(&tools).expect("tools");
        let mut control = ControlStore::open(&data).expect("control store");
        let grant_id =
            control.test_record_grant(workspace_id, &tools, ContainerGrantAccess::ReadExecute);
        assert_eq!(control.grant_revocations(workspace_id), 0);
        assert_eq!(
            control.container_grant_workspace(grant_id),
            Some(workspace_id)
        );
        control.test_record_revocation(grant_id);
        assert_eq!(control.grant_revocations(workspace_id), 1);
        assert_eq!(control.grant_revocations(WorkspaceId::fresh()), 0);
        drop(control);
        let reopened = open_control(&data).expect("control");
        assert!(reopened.container_grants().is_empty());
        assert_eq!(reopened.grant_revocations(workspace_id), 1);
    }

    /// A withdrawn run is reported as unconfirmed while its supervisor is
    /// live and while its outcome is missing, and drops out once recorded.
    #[test]
    fn withdrawn_runs_are_confirmed_only_when_their_outcome_is_recorded() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, store_id) = store(directory.path());
        let start = withdrawn_start(workspace_id);
        let run_id = start.run_id;
        let owner = OwnerLock::acquire(&journal_root, run_id).expect("owner lock");
        RunJournal::open(&journal_root, store_id)
            .expect("journal")
            .start(start)
            .expect("start");

        // The supervisor still holds its lock, so the wait ends unconfirmed.
        let live = stop_withdrawn_runs(&data, Duration::from_millis(100), &[]).expect("check");
        assert_eq!(live.unconfirmed, vec![run_id]);
        assert!(live.stopped.is_empty());
        let error = acknowledge(&data, run_id).expect_err("a live run");
        assert!(matches!(error, RunError::Live(id) if id == run_id));

        // A supervisor that ended without an outcome is not a stopped run.
        drop(owner);
        let abandoned = stop_withdrawn_runs(&data, Duration::from_millis(100), &[]).expect("check");
        assert_eq!(abandoned.unconfirmed, vec![run_id]);

        let mut journal = RunJournal::open(&journal_root, store_id).expect("journal");
        journal
            .finish(
                run_id,
                RunFinish {
                    result: RunResult::Revoked,
                    confinement: Some(platform_confinement()),
                    elapsed_ms: 1,
                    stdout_bytes: 0,
                    stderr_bytes: 0,
                    usage: None,
                },
            )
            .expect("finish");
        drop(journal);
        let recorded = stop_withdrawn_runs(&data, Duration::from_millis(100), &[]).expect("check");
        assert!(recorded.unconfirmed.is_empty() && recorded.stopped.is_empty());
    }

    /// Network access needs the `task_network` preference on top of the
    /// execute, read, and write preferences, independently of host services.
    #[test]
    fn network_access_needs_the_task_network_preference() {
        let base = PermissionSet {
            execute: Access::Prompt,
            read: Access::Allow,
            write: Access::Prompt,
            ..PermissionSet::default()
        };
        let networked = PermissionSet {
            task_network: Access::Prompt,
            ..base
        };
        assert_eq!(permitted(base, false, false), Ok(()));
        assert_eq!(
            permitted(base, false, true),
            Err("the workspace task_network preference is disabled")
        );
        assert_eq!(permitted(networked, false, true), Ok(()));
        assert_eq!(
            permitted(networked, true, true),
            Err("the workspace host_services preference is disabled")
        );
        let no_execute = PermissionSet {
            execute: Access::Deny,
            ..networked
        };
        assert_eq!(
            permitted(no_execute, false, true),
            Err("the workspace execute preference is disabled")
        );
    }

    /// Turning `task_network` off withdraws a networked run but leaves a run
    /// without network access alone. Linux only, for the reason given on
    /// `allowed_runs_are_not_waited_for`.
    #[cfg(target_os = "linux")]
    #[test]
    fn disabling_task_network_withdraws_only_networked_runs() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, _journal_root, _store_id) = store(directory.path());
        let plain = allowed_start(&data, directory.path(), workspace_id);
        let mut networked = plain.clone();
        networked.network = Some(NetworkRecord {
            support_paths: Vec::new(),
        });
        let control = open_control(&data).expect("control");
        assert_eq!(withdrawn(&control, &plain), None);
        assert_eq!(
            withdrawn(&control, &networked),
            Some("the workspace task_network preference is disabled")
        );
        drop(control);
        let mut control = ControlStore::open(&data).expect("control store");
        let permissions = PermissionSet {
            execute: Access::Prompt,
            task_network: Access::Prompt,
            ..PermissionSet::default()
        };
        control
            .set_permissions(workspace_id, permissions, control.revision())
            .expect("permissions");
        drop(control);
        let control = open_control(&data).expect("control");
        assert_eq!(withdrawn(&control, &networked), None);
    }

    /// A standing-allow model run is refused before anything is recorded when
    /// the settings no longer allow model commands without an approval, even
    /// though they still permit an approved one (ADR-0063).
    #[test]
    fn a_standing_allow_run_is_refused_once_commands_need_approval() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, _store_id) = store(directory.path());
        let mut control = ControlStore::open(&data).expect("control store");
        control
            .set_permissions(
                workspace_id,
                PermissionSet {
                    model_tools: true,
                    execute: Access::Prompt,
                    read: Access::Allow,
                    write: Access::Allow,
                    ..PermissionSet::default()
                },
                control.revision(),
            )
            .expect("permissions");
        drop(control);
        for model_tools in [true, false] {
            let request = RunRequest {
                workspace_id,
                profile: "system".into(),
                program: PathBuf::from("true"),
                arguments: Vec::new(),
                working_directory: None,
                host_services: false,
                network: false,
                model_tools,
                standing_allow: true,
                accounts: Vec::new(),
                fetched_tokens: Vec::new(),
                limits: ProcessLimits {
                    tree: Some(process::TreeLimits {
                        max_memory_bytes: 1024 * 1024 * 1024,
                        max_processes: 64,
                        max_cpu_time: Duration::from_secs(60),
                        max_disk_bytes: Some(1024 * 1024 * 1024),
                    }),
                    ..ProcessLimits::default()
                },
            };
            let result = run(&data, &request, &CancelSignal::new());
            assert!(
                matches!(result, Err(RunError::Refused(STANDING_ALLOW_WITHDRAWN))),
                "{model_tools}: {result:?}"
            );
        }
        assert!(!journal_root.join("runs-v1.jsonl").exists());
    }

    /// A recorded profile that is not assigned to the workspace is refused
    /// before anything is recorded, and the refusal names no path (ADR-0107).
    #[test]
    fn a_profile_not_assigned_to_the_workspace_is_refused_before_recording() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, _store_id) = store(directory.path());
        let tools = directory.path().join("tools");
        fs::create_dir(&tools).expect("tools");
        let mut control = ControlStore::open(&data).expect("control store");
        control
            .add_profile(
                &crate::control::ProfileDeclaration {
                    name: "system".into(),
                    read_only_roots: vec![tools],
                    ..crate::control::ProfileDeclaration::default()
                },
                control.revision(),
            )
            .expect("profile");
        drop(control);
        let request = RunRequest {
            workspace_id,
            profile: "system".into(),
            program: PathBuf::from("true"),
            arguments: Vec::new(),
            working_directory: None,
            host_services: false,
            network: false,
            model_tools: false,
            standing_allow: false,
            accounts: Vec::new(),
            fetched_tokens: Vec::new(),
            limits: ProcessLimits {
                tree: Some(process::TreeLimits {
                    max_memory_bytes: 1024 * 1024 * 1024,
                    max_processes: 64,
                    max_cpu_time: Duration::from_secs(60),
                    max_disk_bytes: Some(1024 * 1024 * 1024),
                }),
                ..ProcessLimits::default()
            },
        };
        let result = run(&data, &request, &CancelSignal::new());
        assert!(
            matches!(result, Err(RunError::Refused(PROFILE_NOT_ASSIGNED))),
            "{result:?}"
        );
        assert!(!journal_root.join("runs-v1.jsonl").exists());
    }

    /// A credentialed run's secrets are replaced in its captured text, while
    /// the byte count and the truncation flag stay those of what it wrote
    /// (ADR-0147, ADR-0149). Without secrets the text is unchanged.
    #[test]
    fn captured_text_replaces_every_secret_and_keeps_the_counts() {
        let token = "github_pat_0123456789abcdefghij";
        let encoded = "eC1hY2Nlc3MtdG9rZW46Z2l0aHViX3BhdA==";
        let secrets = [
            crate::control::Zeroizing::new(encoded.as_bytes().to_vec()),
            crate::control::Zeroizing::new(token.as_bytes().to_vec()),
        ];
        let bytes = format!("user: {token}\nheader: Basic {encoded}\n").into_bytes();
        let written = u64::try_from(bytes.len()).expect("length");
        let output = CapturedOutput {
            bytes,
            total_bytes: written,
        };
        let replaced = captured(Some(&output), &secrets);
        assert!(!replaced.text.contains(token));
        assert!(!replaced.text.contains(encoded));
        assert!(replaced.text.contains("[redacted source control token]"));
        assert!(replaced.utf8);
        assert_eq!(replaced.total_bytes, written);
        assert!(!replaced.truncated);
        let plain = captured(Some(&output), &[]);
        assert!(plain.text.contains(token));
        assert_eq!(captured(None, &secrets).text, "");

        let cut = CapturedOutput {
            bytes: b"user: gith".to_vec(),
            total_bytes: 38,
        };
        let replaced = captured(Some(&cut), &secrets);
        assert_eq!(replaced.text, "user: [redacted source control token]");
        assert!(replaced.truncated);
        assert_eq!(replaced.total_bytes, 38);
    }

    /// Only an effective `allow` lets a model command run unattended.
    #[test]
    fn unattended_runs_need_every_command_preference_at_allow() {
        let all = PermissionSet {
            model_tools: true,
            execute: Access::Allow,
            read: Access::Allow,
            write: Access::Allow,
            ..PermissionSet::default()
        };
        assert!(allows_unattended(all, false));
        for narrowed in [
            PermissionSet {
                model_tools: false,
                ..all
            },
            PermissionSet {
                execute: Access::Prompt,
                ..all
            },
            PermissionSet {
                read: Access::Prompt,
                ..all
            },
            PermissionSet {
                write: Access::Deny,
                ..all
            },
        ] {
            assert!(!allows_unattended(narrowed, false), "{narrowed:?}");
        }
        // A networked run, a bound `gh` (ADR-0147), also needs `task_network`
        // at `allow`; `prompt` still permits an approved one.
        assert!(!allows_unattended(all, true));
        for task_network in [Access::Deny, Access::Prompt] {
            let networked = PermissionSet {
                task_network,
                ..all
            };
            assert!(!allows_unattended(networked, true), "{task_network:?}");
        }
        let networked = PermissionSet {
            task_network: Access::Allow,
            ..all
        };
        assert!(allows_unattended(networked, true));
        assert!(allows_unattended(networked, false));
    }

    /// A standing-allow run is withdrawn once its preferences leave `allow`,
    /// while an approved model run continues under `prompt`.
    #[cfg(target_os = "linux")]
    #[test]
    fn narrowing_to_prompt_withdraws_only_standing_allow_runs() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, _journal_root, _store_id) = store(directory.path());
        let mut approved = allowed_start(&data, directory.path(), workspace_id);
        approved.model_origin = true;
        let mut standing = approved.clone();
        standing.standing_allow = true;
        let mut control = ControlStore::open(&data).expect("control store");
        control
            .set_permissions(
                workspace_id,
                PermissionSet {
                    model_tools: true,
                    execute: Access::Allow,
                    read: Access::Allow,
                    write: Access::Allow,
                    ..PermissionSet::default()
                },
                control.revision(),
            )
            .expect("allow");
        drop(control);
        let control = open_control(&data).expect("control");
        assert_eq!(withdrawn(&control, &standing), None);
        assert_eq!(withdrawn(&control, &approved), None);
        drop(control);
        let mut control = ControlStore::open(&data).expect("control store");
        control
            .set_permissions(
                workspace_id,
                PermissionSet {
                    model_tools: true,
                    execute: Access::Prompt,
                    read: Access::Allow,
                    write: Access::Allow,
                    ..PermissionSet::default()
                },
                control.revision(),
            )
            .expect("prompt");
        drop(control);
        let control = open_control(&data).expect("control");
        assert_eq!(
            withdrawn(&control, &standing),
            Some(STANDING_ALLOW_WITHDRAWN)
        );
        assert_eq!(withdrawn(&control, &approved), None);
    }

    /// A run requested by the model also needs live `model_tools`; a trusted
    /// CLI run does not.
    #[cfg(target_os = "linux")]
    #[test]
    fn disabling_model_tools_withdraws_only_model_origin_runs() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, _journal_root, _store_id) = store(directory.path());
        let plain = allowed_start(&data, directory.path(), workspace_id);
        let mut model = plain.clone();
        model.model_origin = true;
        let control = open_control(&data).expect("control");
        assert_eq!(
            withdrawn(&control, &model),
            Some("the workspace model_tools preference is disabled")
        );
        assert_eq!(withdrawn(&control, &plain), None);
        let baseline = control.model_tool_revocations(workspace_id);
        drop(control);
        let mut control = ControlStore::open(&data).expect("control store");
        control
            .set_permissions(
                workspace_id,
                PermissionSet {
                    execute: Access::Prompt,
                    model_tools: true,
                    ..PermissionSet::default()
                },
                control.revision(),
            )
            .expect("permissions");
        control
            .set_permissions(
                workspace_id,
                PermissionSet {
                    execute: Access::Prompt,
                    ..PermissionSet::default()
                },
                control.revision(),
            )
            .expect("disable model tools");
        assert!(control.model_tool_revocations(workspace_id) > baseline);
        control
            .set_permissions(
                workspace_id,
                PermissionSet {
                    execute: Access::Prompt,
                    model_tools: true,
                    ..PermissionSet::default()
                },
                control.revision(),
            )
            .expect("re-enable model tools");
        drop(control);
        let control = open_control(&data).expect("control");
        // The current value allows the run again, but the durable count still
        // records the withdrawal, so a live watcher stops it.
        assert_eq!(withdrawn(&control, &model), None);
        assert!(control.model_tool_revocations(workspace_id) > baseline);
    }

    /// Unassigning the run's toolchain profile from its workspace withdraws
    /// the run, even though the profile itself is still recorded.
    #[cfg(target_os = "linux")]
    #[test]
    fn unassigning_the_profile_withdraws_the_run() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, _journal_root, _store_id) = store(directory.path());
        let start = allowed_start(&data, directory.path(), workspace_id);
        let control = open_control(&data).expect("control");
        assert_eq!(withdrawn(&control, &start), None);
        drop(control);
        let mut control = ControlStore::open(&data).expect("control store");
        control
            .unassign_profile(workspace_id, "kept", control.revision())
            .expect("unassign");
        drop(control);
        let control = open_control(&data).expect("control");
        assert!(control.profile("kept").is_some());
        assert_eq!(
            withdrawn(&control, &start),
            Some("the toolchain profile was unassigned from the workspace")
        );
    }

    /// A run that got a token is withdrawn once the workspace no longer
    /// selects an account it used (ADR-0149), and a run that got one through
    /// ADR-0147's binding, which no longer exists, always is; the same start
    /// without a token is not.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_token_run_without_its_binding_is_withdrawn() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, _journal_root, _store_id) = store(directory.path());
        let start = allowed_start(&data, directory.path(), workspace_id);
        let control = open_control(&data).expect("control");
        assert_eq!(withdrawn(&control, &start), None);

        let mut legacy = start.clone();
        legacy.github_host = Some("work".into());
        legacy.github_host_id = Some(Uuid::new_v4());
        assert_eq!(
            withdrawn(&control, &legacy),
            Some("the GitHub token binding this run used no longer exists")
        );

        let mut account = start;
        account.accounts = vec![RunAccount {
            name: "work".into(),
            host_id: Uuid::new_v4(),
        }];
        assert_eq!(
            withdrawn(&control, &account),
            Some("the workspace no longer selects a source control account this run uses")
        );
    }

    /// A configured cache-root change withdraws a run that holds the old
    /// exposure.
    #[cfg(target_os = "linux")]
    #[test]
    fn changing_the_package_cache_root_withdraws_the_run() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, _journal_root, _store_id) = store(directory.path());
        let mut start = allowed_start(&data, directory.path(), workspace_id);
        let cache = directory.path().join("cache");
        fs::create_dir(&cache).expect("cache root");
        start.package_cache_root = None;
        let control = open_control(&data).expect("control");
        assert_eq!(withdrawn(&control, &start), None);
        drop(control);
        let mut control = ControlStore::open(&data).expect("control store");
        control
            .set_package_cache_root(workspace_id, &cache, control.revision())
            .expect("cache root");
        drop(control);
        let control = open_control(&data).expect("control");
        assert_eq!(
            withdrawn(&control, &start),
            Some("the workspace package cache root changed")
        );
    }

    /// A live run that the settings still allow is not waited for. Linux
    /// only: on Windows the run would also need a real container grant on
    /// the workspace, which the CLI workflow tests cover.
    #[cfg(target_os = "linux")]
    #[test]
    fn allowed_runs_are_not_waited_for() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, workspace_id, journal_root, store_id) = store(directory.path());
        let start = allowed_start(&data, directory.path(), workspace_id);
        let _owner = OwnerLock::acquire(&journal_root, start.run_id).expect("owner lock");
        RunJournal::open(&journal_root, store_id)
            .expect("journal")
            .start(start)
            .expect("start");
        let none = stop_withdrawn_runs(&data, Duration::from_secs(5), &[]).expect("check");
        assert!(none.unconfirmed.is_empty() && none.stopped.is_empty());
    }

    /// A probe that meets a released owner lock while its supervisor removes
    /// it waits for the removal instead of failing. Windows only: there the
    /// removal opens the file for deletion, which the probe's open does not
    /// share, so the probe failed with `ERROR_SHARING_VIOLATION`.
    #[cfg(windows)]
    #[test]
    fn an_owner_probe_waits_while_the_released_lock_is_removed() {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE: u32 = 0x0001_0000;
        const SHARE_ALL: u32 = 0x0000_0007;

        let directory = tempfile::tempdir().expect("temporary directory");
        let journal_root = directory.path().to_path_buf();
        let run_id = Uuid::new_v4();
        // Release the lock but keep its file, as a supervisor leaves it just
        // before the removal.
        let mut lock = OwnerLock::acquire(&journal_root, run_id).expect("owner lock");
        drop(lock.file.take());
        drop(lock);
        let path = owner_path(&journal_root, run_id);
        assert!(path.is_file());
        // The handle a removal holds for its duration.
        let removal = fs::OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(SHARE_ALL)
            .open(&path)
            .expect("deletion handle");
        let open = storage::open_locked_file(&path, false).expect_err("sharing violation");
        assert!(
            matches!(&open, StorageError::Io(error) if storage::is_sharing_violation(error)),
            "{open:?}"
        );

        let (sender, receiver) = std::sync::mpsc::channel();
        let probe = thread::spawn({
            let journal_root = journal_root.clone();
            move || {
                let owner = probe_owner(&journal_root, run_id);
                let _ = sender.send(());
                owner
            }
        });
        assert!(
            receiver.recv_timeout(Duration::from_millis(300)).is_err(),
            "the probe returned while the removal was open"
        );
        drop(removal);
        // The probe may open the file first, which makes this removal fail;
        // either way it finds the lock released.
        let _ = fs::remove_file(&path);
        let owner = probe.join().expect("probe thread").expect("probe");
        assert!(matches!(owner, Owner::Ended(_)));
    }

    /// The entry a caller should hold for the folder at `path` now, read
    /// from the file system rather than from any record.
    fn folder_now(path: &Path) -> CheckedFolder {
        let folder = crate::workspace::open_directory(path).expect("folder");
        CheckedFolder {
            path: path.to_path_buf(),
            identity: omgcode_platform::directory_identity(&folder).expect("identity"),
            created: folder
                .metadata()
                .expect("metadata")
                .created()
                .expect("creation time"),
        }
    }

    /// Every profile root is listed with its recorded identity and creation
    /// time; dropping the entry would grant a replaced root (ADR-0135).
    #[test]
    fn current_roots_lists_every_profile_root_with_its_record() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, _workspace_id, _journal_root, _store_id) = store(directory.path());
        let roots: Vec<PathBuf> = ["tools", "libraries"]
            .iter()
            .map(|name| {
                let path = directory.path().join(name);
                fs::create_dir(&path).expect("root");
                fs::canonicalize(path).expect("canonical root")
            })
            .collect();
        let mut control = ControlStore::open(&data).expect("control store");
        control
            .add_profile(
                &crate::control::ProfileDeclaration {
                    name: "system".into(),
                    read_only_roots: roots.clone(),
                    ..crate::control::ProfileDeclaration::default()
                },
                control.revision(),
            )
            .expect("profile");
        let status = control.profile("system").expect("recorded profile");

        let checked = current_roots(&control, status.profile()).expect("roots");

        let expected: Vec<CheckedFolder> = roots
            .into_iter()
            .map(|path| folder_now(&native_form(path).expect("native form")))
            .collect();
        assert_eq!(checked, expected);
    }

    /// The run's bound folders are the workspace, every profile root, every
    /// granted folder, and the package cache when one is listed, each with
    /// its record's identity and creation time.
    #[test]
    fn bound_folders_list_the_workspace_roots_granted_folders_and_cache() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let folders: Vec<PathBuf> = ["work", "tools", "granted", "cache"]
            .iter()
            .map(|name| {
                let path = directory.path().join(name);
                fs::create_dir(&path).expect("folder");
                fs::canonicalize(path).expect("canonical folder")
            })
            .collect();
        let record = |index: usize| DirectoryRecord::capture(&folders[index]).expect("record");
        let roots = vec![record(1).checked_folder(folders[1].clone()).expect("root")];
        let granted = vec![
            record(2)
                .checked_folder(folders[2].clone())
                .expect("granted"),
        ];
        let workspace = record(0);
        let cache = record(3);

        let with_cache = bound_folders(
            &workspace,
            &folders[0],
            roots.clone(),
            granted.clone(),
            Some((&cache, &folders[3])),
        )
        .expect("bound folders");
        let without_cache =
            bound_folders(&workspace, &folders[0], roots, granted, None).expect("bound folders");

        let expected: Vec<CheckedFolder> = folders.iter().map(|path| folder_now(path)).collect();
        assert_eq!(with_cache, expected);
        assert_eq!(without_cache, expected[..3]);
    }

    /// A workspace and its session worktrees share a container, so each
    /// one's run lists every other one's folder (ADR-0164); an unrelated
    /// workspace is not among them.
    #[test]
    fn a_worktree_and_its_parent_and_siblings_share_their_folders() {
        let directory = tempfile::tempdir().expect("temp");
        let data = directory.path().join("data");
        let root = directory.path().join("dev");
        let app = root.join("app");
        let other = root.join("other");
        fs::create_dir_all(app.join(".git")).expect("app");
        fs::create_dir_all(&other).expect("other");
        let mut control = ControlStore::open(&data).expect("store");
        control.set_development_root(&root, 0).expect("root");
        let parent = control
            .register_workspace(&app, control.revision())
            .expect("app")
            .id();
        let unrelated = control
            .register_workspace(&other, control.revision())
            .expect("other")
            .id();
        let worktree_root = control.prepare_worktree_root().expect("worktree root");
        let common = control.parent_common_git(parent).expect("common");
        let mut worktree = |name: &str| {
            let folder = worktree_root.live_path().expect("root").join(name);
            fs::create_dir(&folder).expect("folder");
            control
                .register_worktree(
                    parent,
                    &worktree_root,
                    &folder,
                    &common,
                    &format!("omgcode/{name}"),
                    control.revision(),
                )
                .expect("worktree")
                .id()
        };
        let first = worktree("first");
        let second = worktree("second");
        let ids = |id| -> Vec<WorkspaceId> {
            container_siblings(&control, id)
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        };
        assert_eq!(ids(first), vec![parent, second]);
        assert_eq!(ids(second), vec![parent, first]);
        assert_eq!(ids(parent), vec![first, second]);
        assert!(ids(unrelated).is_empty());

        // A worktree's runs get the parent's `.git` as recorded, and a
        // replaced `.git` is refused; another workspace gets none.
        let (_, path) = worktree_common_folder(&control, first)
            .expect("common")
            .expect("a worktree");
        assert_eq!(
            fs::canonicalize(&path).expect("path"),
            fs::canonicalize(app.join(".git")).expect("git")
        );
        assert!(
            worktree_common_folder(&control, parent)
                .expect("parent")
                .is_none()
        );
        fs::remove_dir(app.join(".git")).expect("remove");
        fs::create_dir(app.join(".git")).expect("replace");
        assert!(matches!(
            worktree_common_folder(&control, first),
            Err(RunError::Refused(_))
        ));
    }
}
