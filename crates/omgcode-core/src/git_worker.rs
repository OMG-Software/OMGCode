//! Read a repository for the model in a confined worker (ADR-0133).
//!
//! A model tool returns repository content, and the model can shape `.git`
//! with a command: a link at `.git/refs/heads`, or an `alternates` file, would
//! make a read in the trusted process follow the operator's authority to
//! another repository. So the read runs in a separate process, the hidden
//! `omgcode git-worker` subcommand, started through
//! `spawn_confined_streaming` in the workspace's own sandbox.
//!
//! # Security assumptions
//!
//! - **The sandbox is the boundary.** The worker may read the workspace
//!   folder, its own program's folder, and on Linux `/usr`, `/lib`, `/lib64`,
//!   and `/bin`. A read run has no writable folder. A write run
//!   ([`prepare_in_worker`], [`apply_in_worker`], ADR-0134) may also change
//!   the repository's Git folder and common folder, which the layout checks
//!   prove lie inside the workspace; the worktree stays read-only on Linux.
//!   Neither has a network or more than pairs-only Unix sockets, and both run
//!   under tree limits for memory, processes, and CPU time and a 30 second
//!   wall deadline. A planted link or alternate that leads elsewhere is
//!   denied by the operating system. The layout checks inside
//!   [`crate::git_read`] are defence in depth.
//! - **On Windows** the container reads what it was granted. The workspace
//!   folder holds a read-write grant because every workspace does (ADR-0107),
//!   and a write run's two folders lie inside it, so a write run needs no
//!   grant beyond the two a read run needs. The worker's code writes only the
//!   Git folders, but the sandbox does not enforce that there. The worker's
//!   program folder needs a recorded read-execute grant. Without both,
//!   nothing starts.
//! - **No disk limit applies:** the disk monitor measures writable roots and
//!   a read run has none. A write run has the repository's folders, but its
//!   input is bounded instead: 64 paths, 32 MiB per file and 128 MiB in all,
//!   and a 4,000 character message.
//! - **The reply is untrusted.** The host bounds it, parses it strictly, and
//!   re-cleans its text before it reaches the model. A worker that exits
//!   badly, runs too long, or is cancelled is stopped and its tree is observed
//!   empty before the call returns.
//! - **No fallback.** If the platform cannot confine or limit the tree, for
//!   example Linux without a delegated cgroup v2, the call returns
//!   [`GitWorkerError::Unavailable`]; it never starts an unconfined reader.
//! - **The worker reads no environment variable, control store, or data
//!   root.** [`serve`] touches only the folders its request names.
//!
//! # Locks
//!
//! [`GitWorkerScope::capture`] needs the control store, so a caller takes it
//! under the control lock and releases the lock. [`read_in_worker`] takes
//! no lock and can run for up to 30 seconds, as [`crate::git_status`] does.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "linux")]
use omgcode_platform::broker::RelativePath;
use omgcode_platform::process::CheckedFolder;
use thiserror::Error;

use crate::control::{ContainerGrant, ContainerGrantAccess, ControlError, ControlStore, FileScope};
use crate::git_head::open_scope;
use crate::git_read::layout::{Bounds, writable_folders, writable_folders_in};
use crate::git_read::{GitReadError, GitReadOutput, GitReadRequest};
use crate::git_write::{
    Applied, Expectations, GitIdentity, GitWriteError, GitWriteRequest, Prepared, Review,
    WorktreeAdded, WorktreeRemoved,
};
use crate::policy::WorkspaceId;
use crate::turn::MAX_READ_BYTES;
use crate::workspace::DirectoryRecord;

mod serve;
mod spawn;
pub(crate) mod wire;

pub use serve::serve;
pub use wire::{GitWorkerErrorKind, MAX_REQUEST_BYTES};

use wire::{WireReply, WireRequest};

/// Why a worker read produced no output. The messages are short and carry no
/// repository content and no worker standard error.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum GitWorkerError {
    /// There is no usable worker program.
    #[error("no Git worker program is available")]
    NoProgram,
    /// On Windows, the workspace container lacks a recorded grant the worker
    /// needs.
    #[error("the workspace container has no grant for the Git worker")]
    NotGranted,
    /// This platform or session cannot confine the worker.
    #[error("the Git worker cannot run here: {0}")]
    Unavailable(&'static str),
    /// The worker ran past its deadline.
    #[error("the Git worker took too long")]
    TimedOut,
    /// The caller cancelled the read.
    #[error("the Git read was cancelled")]
    Cancelled,
    /// The worker or its protocol failed.
    #[error("the Git worker failed: {0}")]
    Failed(&'static str),
    /// The worker's processes were not confirmed stopped, so they may still
    /// run. The caller keeps the read's lease until it exits (ADR-0133).
    #[error("the Git worker could not be confirmed stopped")]
    CleanupUnconfirmed,
    /// The worker ran and the write engine refused or failed. The message is
    /// fixed by the error's code.
    #[error("the Git write failed: {0}")]
    Write(GitWriteError),
    /// The worker ran and the read failed.
    #[error("the Git read failed: {message}")]
    Read {
        /// What kind of failure the worker reported.
        kind: GitWorkerErrorKind,
        /// A short message, bounded and cleaned by the host.
        message: String,
    },
    /// No worker process was started, for the reason inside, so a write
    /// changed nothing. Callers read the reason through [`Self::reason`].
    #[error("{0}")]
    NotStarted(Box<GitWorkerError>),
}

impl GitWorkerError {
    /// The failure itself, without the [`Self::NotStarted`] wrapper.
    #[must_use]
    pub fn reason(&self) -> &Self {
        match self {
            Self::NotStarted(reason) => reason.reason(),
            other => other,
        }
    }

    /// Mark a failure that happened before any worker process existed.
    fn not_started(self) -> Self {
        match self {
            Self::NotStarted(_) => self,
            other => Self::NotStarted(Box::new(other)),
        }
    }
}

/// A workspace's recorded folder and its worker program, taken under the
/// control lock so the read can run after the lock is released.
///
/// The program is canonical and was a regular file when captured. The
/// workspace is opened again by its recorded identity for each read, so a
/// replaced folder is refused. A grant revoked after capture is caught by the
/// runner's own live check on Windows.
pub struct GitWorkerScope {
    file: FileScope,
    program: PathBuf,
    /// The workspace whose container the worker runs in: the parent of a
    /// worktree workspace, which shares its container (ADR-0164).
    #[cfg_attr(not(windows), allow(dead_code))]
    container_owner: WorkspaceId,
    /// A worktree workspace's recorded common folder, the parent's `.git`.
    common: Option<DirectoryRecord>,
}

impl GitWorkerScope {
    /// Take the scope of a registered workspace. The caller holds the control
    /// lock (it has the open `control` store) and must release it before
    /// [`read_in_worker`].
    ///
    /// `program` is the `omgcode` executable that serves the `git-worker`
    /// subcommand. On Windows the workspace container must hold an active
    /// recorded read-write grant on the workspace folder and an active
    /// recorded grant of at least read-execute that covers the program's
    /// folder, and none of its grants may be pending or being revoked.
    ///
    /// # Errors
    ///
    /// [`GitWorkerError::NoProgram`] for a program that is not an absolute
    /// regular file, [`GitWorkerError::NotGranted`] for a missing Windows
    /// grant, and [`GitWorkerError::Failed`] for an unknown workspace or an
    /// unusable scope.
    pub fn capture(
        control: &ControlStore,
        workspace: WorkspaceId,
        program: &Path,
    ) -> Result<Self, GitWorkerError> {
        let program = checked_program(program)?;
        let file = registered_scope(control, workspace)?;
        check_grants(control, workspace, &file, &program)?;
        Ok(Self {
            file,
            program,
            container_owner: control.settings_owner(workspace),
            common: control
                .worktree(workspace)
                .map(|record| record.common_git().clone()),
        })
    }

    /// Whether this is the scope of a worktree workspace.
    #[must_use]
    pub fn is_worktree(&self) -> bool {
        self.common.is_some()
    }
}

/// Whether the Git tools are offered for a workspace, and if not, the first
/// missing piece, which the `settings` window shows (ADR-0139). It reads
/// recorded state and the program's file only and starts nothing, so a later
/// read can still fail. It says nothing about the workspace's preferences.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkerState {
    /// The tools are offered: there is a program, and on Windows both grants
    /// are recorded and active. The worker can still fail to start, for
    /// example on Linux outside a delegated cgroup v2.
    Ready,
    /// No worker program was given, or it is not an absolute regular file.
    NoProgram,
    /// The workspace is not registered, or its recorded scope cannot be used.
    Unavailable,
    /// Windows: no active grant of the workspace's sandbox covers `folder`,
    /// the folder that holds the worker program. A grant recorded on an
    /// earlier copy of the folder at the same path does not count: grants
    /// are bound to a folder's identity, not its path.
    FolderNotGranted {
        /// The program's canonical folder, which needs read and execute.
        folder: PathBuf,
    },
    /// Windows: the workspace's sandbox has no active read-write grant on
    /// the workspace folder. Every run needs it (ADR-0104).
    WorkspaceNotGranted,
    /// Windows: a grant of the workspace, on any folder, is pending or being
    /// revoked, so every run of the workspace is refused until it settles.
    /// Granting again cannot help; revoking that grant can.
    GrantsUnsettled,
    /// Windows: the program is there, but the folder that holds it cannot be
    /// opened now, so whether a grant covers it cannot be told.
    FolderUnavailable,
}

/// The worker's state for a workspace now: see [`WorkerState`]. On Windows
/// an unsettled grant is checked first, since it refuses every run whatever
/// else is granted; then the program folder's grant before the workspace
/// folder's, since every registered workspace normally holds the second
/// (ADR-0107).
#[must_use]
pub fn worker_state(
    control: &ControlStore,
    workspace: WorkspaceId,
    program: Option<&Path>,
) -> WorkerState {
    let Some(program) = program else {
        return WorkerState::NoProgram;
    };
    let Ok(program) = checked_program(program) else {
        return WorkerState::NoProgram;
    };
    let Ok(file) = registered_scope(control, workspace) else {
        return WorkerState::Unavailable;
    };
    state_of_grants(missing_grant(control, workspace, &file, &program))
}

/// The state for what [`missing_grant`] found about a program that exists.
/// Its only failure is a program folder that cannot be opened, which is not
/// a missing program.
fn state_of_grants(missing: Result<Option<MissingGrant>, GitWorkerError>) -> WorkerState {
    match missing {
        Ok(None) => WorkerState::Ready,
        Ok(Some(MissingGrant::ProgramFolder(folder))) => WorkerState::FolderNotGranted { folder },
        Ok(Some(MissingGrant::Workspace)) => WorkerState::WorkspaceNotGranted,
        Ok(Some(MissingGrant::Unsettled)) => WorkerState::GrantsUnsettled,
        Err(_) => WorkerState::FolderUnavailable,
    }
}

/// Whether the tool can be offered for a workspace now: there is a worker
/// program, and on Windows the two grants are recorded and active. This reads
/// recorded state only; it starts nothing, so a later read can still fail.
#[must_use]
pub fn worker_offerable(
    control: &ControlStore,
    workspace: WorkspaceId,
    program: Option<&Path>,
) -> bool {
    worker_state(control, workspace, program) == WorkerState::Ready
}

/// Whether granting `folder` for the worker would hand a workspace's sandbox
/// a whole drive or the operator's home: a filesystem or drive root, or the
/// home folder or one of its ancestors. When the home folder cannot be found,
/// every folder but a root is refused. The `settings` window picks the
/// worker's folder itself, so it refuses such a folder rather than ask
/// (ADR-0139). It is the check every grant of a folder outside a workspace
/// makes, so `folder` may be in either Windows form; the window passes
/// [`WorkerFolder::path`].
#[must_use]
pub fn too_broad_to_grant(folder: &Path) -> bool {
    crate::control::broad_folder(folder).is_some()
}

/// The worker's folder, held from the confirmation that names it to its
/// grant (ADR-0139). Its identity is captured before the confirmation, so
/// [`grant_worker_folder`] reaches only the folder the operator confirmed,
/// never one put at the same path while the confirmation was open.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerFolder {
    path: PathBuf,
    directory: DirectoryRecord,
}

impl WorkerFolder {
    /// Capture the identity of the folder at `path`, the one
    /// [`WorkerState::FolderNotGranted`] names, and name it by its own
    /// canonical path, not `path`. A link put at `path` before the capture is
    /// followed here, so the breadth check and the confirmation, which use
    /// [`Self::path`], see the folder that is granted.
    ///
    /// # Errors
    ///
    /// [`GitWorkerError::NoProgram`] when the folder cannot be opened or its
    /// canonical path is not on a local drive letter.
    pub fn capture(path: &Path) -> Result<Self, GitWorkerError> {
        let directory = DirectoryRecord::capture(path).map_err(|_| GitWorkerError::NoProgram)?;
        let path = directory
            .live_path()
            .ok()
            .and_then(|canonical| native_form(canonical).ok())
            .ok_or(GitWorkerError::NoProgram)?;
        Ok(Self { path, directory })
    }

    /// The captured folder's canonical path, as the breadth check and the
    /// confirmation use it.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Grant `workspace`'s container read and execute on the worker folder the
/// operator confirmed, as [`ControlStore::grant_container_access`] does, but
/// refused before anything is recorded when the folder at its path is no
/// longer the one [`WorkerFolder::capture`] saw (ADR-0139).
///
/// # Errors
///
/// As [`ControlStore::grant_container_access`];
/// [`ControlError::GrantRefused`] when the folder changed after it was
/// captured.
pub fn grant_worker_folder(
    control: &mut ControlStore,
    workspace: WorkspaceId,
    folder: &WorkerFolder,
    expected_revision: u64,
) -> Result<ContainerGrant, ControlError> {
    control.grant_confirmed_container_access(
        workspace,
        &folder.path,
        Some(&folder.directory),
        ContainerGrantAccess::ReadExecute,
        expected_revision,
    )
}

/// Read a repository in a confined worker.
///
/// Call this with no lock held. It blocks for at most the worker's 30 second
/// deadline. When `cancel` is set the worker's tree is stopped and observed
/// empty, and [`GitWorkerError::Cancelled`] is returned. `max_bytes` must be
/// from 1 to the file read tool's limit.
///
/// # Errors
///
/// A [`GitWorkerError`]; nothing is partly returned.
pub fn read_in_worker(
    scope: &GitWorkerScope,
    request: &GitReadRequest,
    max_bytes: usize,
    cancel: &AtomicBool,
) -> Result<GitReadOutput, GitWorkerError> {
    if !(1..=MAX_READ_BYTES).contains(&max_bytes) {
        return Err(GitWorkerError::Failed("the byte limit is out of range"));
    }
    if let Err(error) = request.validate() {
        let (kind, message) = wire::GitWorkerErrorKind::of(error);
        return Err(GitWorkerError::Read { kind, message });
    }
    match dispatch(scope, &Action::Read { request, max_bytes }, cancel)? {
        WireReply::Ok(ok) => Ok(GitReadOutput {
            text: ok.text,
            truncated: ok.truncated,
        }),
        WireReply::Error(error) => Err(GitWorkerError::Read {
            kind: error.kind,
            message: error.message,
        }),
        _ => Err(GitWorkerError::Failed(
            "the worker's reply is of another kind",
        )),
    }
}

/// Prepare a Git write in a confined worker: read what it depends on and
/// return the expectations to approve and apply, and a review. Nothing is
/// written, but the worker is a write run, with the repository's Git folder
/// and common folder writable, so a prepare and an apply share one sandbox.
///
/// Call this with no lock held. It blocks for at most the worker's 30 second
/// deadline, and stops and observes the tree empty when `cancel` is set, as
/// [`read_in_worker`] does.
///
/// # Errors
///
/// [`GitWorkerError::Write`] with a [`GitWriteError`] when the engine
/// refused; every other [`GitWorkerError`] as for a read. A reply is
/// accepted only for the request that was sent: paths and names that the
/// worker returns must equal the request's.
pub fn prepare_in_worker(
    scope: &GitWorkerScope,
    request: &GitWriteRequest,
    cancel: &AtomicBool,
) -> Result<Prepared, GitWorkerError> {
    request.validate().map_err(GitWorkerError::Write)?;
    match dispatch(scope, &Action::Prepare(request), cancel)? {
        WireReply::Prepared(prepared) => {
            if prepared_matches(request, &prepared) {
                Ok(prepared)
            } else {
                Err(GitWorkerError::Failed(
                    "the worker's reply does not answer the request",
                ))
            }
        }
        WireReply::WriteError(error) => Err(GitWorkerError::Write(error)),
        WireReply::Error(error) => Err(GitWorkerError::Read {
            kind: error.kind,
            message: error.message,
        }),
        _ => Err(GitWorkerError::Failed(
            "the worker's reply is of another kind",
        )),
    }
}

/// Apply a prepared Git write in a confined worker. The worker recomputes
/// what `expectations` describe and returns [`GitWriteError::Changed`] when
/// anything differs; only then does it write.
///
/// `identity` signs a commit, a branch creation, and a branch deletion, and
/// is required for them. Nothing is retried: after a result that is not a
/// definite refusal (a timeout, a cancellation, or a failure) the write may
/// or may not have happened, so the caller must read the repository again
/// before it acts (ADR-0134).
///
/// Call this with no lock held. It blocks for at most the worker's 30 second
/// deadline, and stops and observes the tree empty when `cancel` is set.
///
/// # Errors
///
/// As [`prepare_in_worker`].
pub fn apply_in_worker(
    scope: &GitWorkerScope,
    request: &GitWriteRequest,
    expectations: &Expectations,
    identity: Option<&GitIdentity>,
    cancel: &AtomicBool,
) -> Result<Applied, GitWorkerError> {
    request.validate().map_err(GitWorkerError::Write)?;
    if request.needs_identity() && identity.is_none() {
        return Err(GitWorkerError::Write(GitWriteError::IdentityMissing));
    }
    let action = Action::Apply {
        request,
        expectations,
        identity,
    };
    match dispatch(scope, &action, cancel)? {
        WireReply::Applied(applied) => {
            if applied_matches(request, &applied) {
                Ok(applied)
            } else {
                Err(GitWorkerError::Failed(
                    "the worker's reply does not answer the request",
                ))
            }
        }
        WireReply::WriteError(error) => Err(GitWorkerError::Write(error)),
        WireReply::Error(error) => Err(GitWorkerError::Read {
            kind: error.kind,
            message: error.message,
        }),
        _ => Err(GitWorkerError::Failed(
            "the worker's reply is of another kind",
        )),
    }
}

/// Add a session worktree in a confined worker (ADR-0164): create `branch`
/// at the repository's main branch and check it out into `destination`, the
/// empty folder core created in the worktree root. `scope` is the parent
/// workspace's; the run may change its Git folders and `destination` only.
///
/// Call this with no lock held. It blocks for at most ten minutes, and stops
/// and observes the tree empty when `cancel` is set. After any failure other
/// than a refusal the branch or the worktree may exist, so the caller removes
/// what is left before it reports the failure.
///
/// # Errors
///
/// [`GitWorkerError::Write`] when the engine refused, and every other
/// [`GitWorkerError`] as for a read.
pub(crate) fn add_worktree_in_worker(
    scope: &GitWorkerScope,
    parent_git: &DirectoryRecord,
    branch: &str,
    destination: &DirectoryRecord,
    identity: Option<&GitIdentity>,
    cancel: &AtomicBool,
) -> Result<WorktreeAdded, GitWorkerError> {
    crate::git_write::validate_branch_name(branch).map_err(GitWorkerError::Write)?;
    let action = Action::WorktreeAdd {
        parent_git,
        branch,
        destination,
        identity,
    };
    match dispatch(scope, &action, cancel)? {
        WireReply::WorktreeAdded(added) if added.branch == format!("refs/heads/{branch}") => {
            Ok(added)
        }
        WireReply::WriteError(error) => Err(GitWorkerError::Write(error)),
        WireReply::Error(error) => Err(GitWorkerError::Read {
            kind: error.kind,
            message: error.message,
        }),
        _ => Err(GitWorkerError::Failed(
            "the worker's reply does not answer the request",
        )),
    }
}

/// Remove a session worktree in a confined worker (ADR-0164). A worktree
/// with changes or untracked files, or one that is locked, is refused.
/// `delete_branch` is deleted only when it is merged into the parent's
/// `HEAD`. The worker cannot remove the worktree folder itself on Linux: the
/// caller removes it once [`WorktreeRemoved::files_removed`] says it is empty.
///
/// # Errors
///
/// As [`add_worktree_in_worker`].
pub(crate) fn remove_worktree_in_worker(
    scope: &GitWorkerScope,
    parent_git: &DirectoryRecord,
    worktree: &DirectoryRecord,
    delete_branch: Option<&str>,
    identity: Option<&GitIdentity>,
    cancel: &AtomicBool,
) -> Result<WorktreeRemoved, GitWorkerError> {
    if let Some(branch) = delete_branch {
        crate::git_write::validate_branch_name(branch).map_err(GitWorkerError::Write)?;
    }
    let action = Action::WorktreeRemove {
        parent_git,
        worktree,
        delete_branch,
        identity,
    };
    match dispatch(scope, &action, cancel)? {
        WireReply::WorktreeRemoved(removed) => Ok(removed),
        WireReply::WriteError(error) => Err(GitWorkerError::Write(error)),
        WireReply::Error(error) => Err(GitWorkerError::Read {
            kind: error.kind,
            message: error.message,
        }),
        _ => Err(GitWorkerError::Failed(
            "the worker's reply does not answer the request",
        )),
    }
}

/// What one worker run is asked to do.
enum Action<'a> {
    Read {
        request: &'a GitReadRequest,
        max_bytes: usize,
    },
    Prepare(&'a GitWriteRequest),
    Apply {
        request: &'a GitWriteRequest,
        expectations: &'a Expectations,
        identity: Option<&'a GitIdentity>,
    },
    /// `parent_git` is the parent's `.git` the worktree was recorded with;
    /// the run is refused when the repository's Git folder is another.
    WorktreeAdd {
        parent_git: &'a DirectoryRecord,
        branch: &'a str,
        destination: &'a DirectoryRecord,
        identity: Option<&'a GitIdentity>,
    },
    WorktreeRemove {
        parent_git: &'a DirectoryRecord,
        worktree: &'a DirectoryRecord,
        delete_branch: Option<&'a str>,
        identity: Option<&'a GitIdentity>,
    },
}

/// Start one worker for `action` and return its reply.
///
/// A write run adds the repository's Git folder and common folder to the
/// sandbox's writable folders; a read run has none. The workspace folder stays
/// read-only on Linux. On Windows the container's recorded read-write grant on
/// the workspace folder, which [`GitWorkerScope::capture`] already requires
/// of every worker, covers them.
///
/// Every failure before [`spawn::run`] is [`GitWorkerError::NotStarted`].
fn dispatch(
    scope: &GitWorkerScope,
    action: &Action<'_>,
    cancel: &AtomicBool,
) -> Result<WireReply, GitWorkerError> {
    let staged = stage_run(scope, action).map_err(GitWorkerError::not_started)?;
    let budget = match action {
        Action::WorktreeAdd { .. } | Action::WorktreeRemove { .. } => spawn::Budget::WORKTREE,
        Action::Read { .. } | Action::Prepare(_) | Action::Apply { .. } => spawn::Budget::TOOL,
    };
    let setup = spawn::Setup {
        program: &scope.program,
        workspace: &staged.workspace,
        writable: &staged.writable,
        readable: &staged.readable,
        budget,
        checked: &staged.checked,
        #[cfg(windows)]
        container: crate::control::container_name(scope.container_owner).map_err(|_| {
            GitWorkerError::Failed("the workspace container name is invalid").not_started()
        })?,
    };
    spawn::run(&setup, &staged.wire, cancel)
}

/// Everything one run needs, read before any worker starts.
struct StagedRun {
    workspace: PathBuf,
    wire: WireRequest,
    writable: Vec<PathBuf>,
    readable: Vec<PathBuf>,
    checked: Vec<CheckedFolder>,
}

/// The workspace folder, the request, the writable and extra readable
/// folders, and the folders the sandbox binds to what was checked, for one
/// run, all read before any worker starts.
///
/// A worktree workspace's run reads its recorded common folder, the parent's
/// `.git`, and a write run may change that folder, which holds the
/// worktree's own Git folder. Adding or removing a session worktree runs on
/// the parent repository with the worktree folder writable (ADR-0164).
fn stage_run(scope: &GitWorkerScope, action: &Action<'_>) -> Result<StagedRun, GitWorkerError> {
    // The program must still be the file captured.
    if checked_program(&scope.program).ok().as_deref() != Some(scope.program.as_path()) {
        return Err(GitWorkerError::NoProgram);
    }
    let opened = open_scope(&scope.file).map_err(GitWorkerError::Failed)?;
    let workspace = native_form(opened.workspace_path.clone())?;
    let common = scope.common.as_ref().map(current_path).transpose()?;
    let mut extra: Vec<(PathBuf, &DirectoryRecord)> = Vec::new();
    // The parent's `.git` of a worktree action, which the sandbox must bind
    // to the identity core recorded, not to whatever folder is there when
    // the sandbox is set up.
    let mut recorded_git: Option<(PathBuf, &DirectoryRecord)> = None;
    let (wire, writable, readable) = match action {
        Action::Read { request, max_bytes } => (
            WireRequest::new(&workspace, &workspace, request, *max_bytes)?
                .with_common(common.as_deref())?,
            Vec::new(),
            common.iter().cloned().collect(),
        ),
        Action::Prepare(request) => (
            WireRequest::prepare(&workspace, &workspace, request)?
                .with_common(common.as_deref())?,
            write_folders(&workspace, common.as_deref())?,
            Vec::new(),
        ),
        Action::Apply {
            request,
            expectations,
            identity,
        } => (
            WireRequest::apply(&workspace, &workspace, request, expectations, *identity)?
                .with_common(common.as_deref())?,
            write_folders(&workspace, common.as_deref())?,
            Vec::new(),
        ),
        Action::WorktreeAdd {
            parent_git,
            branch,
            destination,
            identity,
        } => {
            if common.is_some() {
                return Err(GitWorkerError::Write(GitWriteError::Refused));
            }
            let path = current_path(destination)?;
            let mut writable = write_folders(&workspace, None)?;
            recorded_git = Some((require_recorded_git(&writable, parent_git)?, *parent_git));
            writable.push(path.clone());
            let wire = WireRequest::worktree_add(&workspace, branch, &path, *identity)?;
            extra.push((path, *destination));
            (wire, writable, Vec::new())
        }
        Action::WorktreeRemove {
            parent_git,
            worktree,
            delete_branch,
            identity,
        } => {
            if common.is_some() {
                return Err(GitWorkerError::Write(GitWriteError::Refused));
            }
            let path = current_path(worktree)?;
            let mut writable = write_folders(&workspace, None)?;
            recorded_git = Some((require_recorded_git(&writable, parent_git)?, *parent_git));
            writable.push(path.clone());
            let wire = WireRequest::worktree_remove(&workspace, &path, *delete_branch, *identity)?;
            extra.push((path, *worktree));
            (wire, writable, Vec::new())
        }
    };
    let mut checked = checked_folders(scope, &opened, &workspace, &writable)?;
    if let Some((path, record)) = &recorded_git {
        bind_recorded_git(&mut checked, record, path)?;
    }
    add_checked(&mut checked, scope.common.as_ref(), common.as_deref())?;
    for (path, record) in &extra {
        add_checked(&mut checked, Some(record), Some(path))?;
    }
    Ok(StagedRun {
        workspace,
        wire,
        writable,
        readable,
        checked,
    })
}

/// Refuse a worktree add or remove whose repository Git folder, found in the
/// parent workspace, is not the `.git` the worktree was recorded with: a
/// `.git` replaced since staging must not get the branch or lose its entry
/// (ADR-0164). The sandbox then binds the folder found to its identity.
fn require_recorded_git(
    writable: &[PathBuf],
    parent_git: &DirectoryRecord,
) -> Result<PathBuf, GitWorkerError> {
    let recorded = current_path(parent_git)?;
    if writable.contains(&recorded) {
        Ok(recorded)
    } else {
        Err(GitWorkerError::Write(GitWriteError::Refused))
    }
}

/// Require the sandbox's entry for the parent's `.git` at `path` to be the
/// folder `record` names. The entry was opened when the sandbox was set up,
/// after [`require_recorded_git`] checked the path, so a folder put in its
/// place in between is refused here rather than granted. Windows lists no
/// entries: its access comes from the container's recorded grants.
fn bind_recorded_git(
    checked: &mut [CheckedFolder],
    record: &DirectoryRecord,
    path: &Path,
) -> Result<(), GitWorkerError> {
    #[cfg(target_os = "linux")]
    {
        let expected = record
            .checked_folder(path.to_path_buf())
            .map_err(|_| GitWorkerError::Write(GitWriteError::Unreadable))?;
        let entry = checked
            .iter()
            .find(|entry| entry.path == path)
            .ok_or(GitWorkerError::Write(GitWriteError::Refused))?;
        if *entry != expected {
            return Err(GitWorkerError::Write(GitWriteError::Refused));
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (checked, record, path);
    Ok(())
}

/// The live path of a recorded folder, refused when the folder at its path
/// is no longer the recorded one.
fn current_path(record: &DirectoryRecord) -> Result<PathBuf, GitWorkerError> {
    match record.is_current() {
        Ok(true) => {}
        _ => return Err(GitWorkerError::Write(GitWriteError::Refused)),
    }
    let path = record
        .live_path()
        .map_err(|_| GitWorkerError::Write(GitWriteError::Unreadable))?;
    native_form(path)
}

/// Bind a folder outside the workspace to its recorded identity, on Linux,
/// so the sandbox grants it only while it is still that folder (ADR-0135).
/// Windows lists none.
#[cfg_attr(not(target_os = "linux"), allow(clippy::unnecessary_wraps))]
fn add_checked(
    checked: &mut Vec<CheckedFolder>,
    record: Option<&DirectoryRecord>,
    path: Option<&Path>,
) -> Result<(), GitWorkerError> {
    #[cfg(target_os = "linux")]
    if let (Some(record), Some(path)) = (record, path) {
        checked.push(
            record
                .checked_folder(path.to_path_buf())
                .map_err(|_| GitWorkerError::Write(GitWriteError::Unreadable))?,
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (checked, record, path);
    Ok(())
}

/// The Git folder and common folder of the repository at `workspace`, in the
/// ordinary form of the platform. Both must lie inside the workspace, except
/// that a worktree workspace's folders lie in its recorded common folder,
/// which is then the one writable folder: the worktree's own Git folder is
/// inside it.
fn write_folders(workspace: &Path, common: Option<&Path>) -> Result<Vec<PathBuf>, GitWorkerError> {
    let found = match common {
        None => writable_folders(workspace, workspace),
        Some(common) => writable_folders_in(
            workspace,
            Bounds {
                folder: workspace,
                common: Some(common),
            },
        ),
    };
    if let Some(common) = common {
        found.map_err(write_layout_error)?;
        return Ok(vec![common.to_path_buf()]);
    }
    let folders = found.map_err(write_layout_error)?;
    folders.into_iter().map(native_form).collect()
}

fn write_layout_error(error: GitReadError) -> GitWorkerError {
    match error {
        GitReadError::NotRepository => GitWorkerError::Write(GitWriteError::NotRepository),
        GitReadError::Refused(_) => GitWorkerError::Write(GitWriteError::Refused),
        GitReadError::InvalidArgument(_)
        | GitReadError::UnknownRevision
        | GitReadError::Interrupted
        | GitReadError::Unreadable(_) => GitWorkerError::Write(GitWriteError::Unreadable),
    }
}

/// The workspace, with its recorded identity, and each writable folder, with
/// the identity of the folder opened beneath the workspace's retained handle
/// without following a link or crossing a mount. The sandbox grants a listed
/// folder only while it is still that folder, so a folder moved into the Git
/// folder's place after the layout check is refused (ADR-0135). Windows
/// lists none: its access comes from the container's recorded grants.
#[cfg(target_os = "linux")]
fn checked_folders(
    scope: &GitWorkerScope,
    opened: &crate::git_head::OpenedScope,
    workspace: &Path,
    writable: &[PathBuf],
) -> Result<Vec<CheckedFolder>, GitWorkerError> {
    let mut checked = vec![
        scope
            .file
            .workspace
            .checked_folder(workspace.to_path_buf())
            .map_err(|_| GitWorkerError::Write(GitWriteError::Unreadable))?,
    ];
    for folder in writable {
        // A folder outside the workspace is a recorded folder, bound by
        // `add_checked` to its own record.
        if scope.common.is_some() || !folder.starts_with(workspace) {
            continue;
        }
        // The layout checks put each folder inside the workspace, so a path
        // that is not beneath it, or not a valid broker path, is refused as
        // the layout would be.
        let relative = folder
            .strip_prefix(workspace)
            .ok()
            .and_then(|relative| RelativePath::new(relative).ok())
            .ok_or(GitWorkerError::Write(GitWriteError::Refused))?;
        let (identity, created) = opened
            .workspace
            .folder_identity_and_created(&relative)
            .map_err(|error| GitWorkerError::Write(folder_identity_error(&error)))?;
        checked.push(CheckedFolder {
            path: folder.clone(),
            identity,
            created,
        });
    }
    Ok(checked)
}

/// What a failed open of a Git folder beneath the workspace means. A folder
/// on another mount (`EXDEV`), reached through a link (`ELOOP`), or that is
/// not a folder (`ENOTDIR`) is refused, as the layout checks refuse such a
/// folder. Anything else is a failure to read it, not a refusal.
#[cfg(target_os = "linux")]
fn folder_identity_error(error: &std::io::Error) -> GitWriteError {
    match error.raw_os_error() {
        Some(libc::EXDEV | libc::ELOOP | libc::ENOTDIR) => GitWriteError::Refused,
        _ => GitWriteError::Unreadable,
    }
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::unnecessary_wraps)]
fn checked_folders(
    _scope: &GitWorkerScope,
    _opened: &crate::git_head::OpenedScope,
    _workspace: &Path,
    _writable: &[PathBuf],
) -> Result<Vec<CheckedFolder>, GitWorkerError> {
    Ok(Vec::new())
}

/// Whether a prepared write answers `request`: the same operation, and the
/// paths and names it carries are the ones that were asked for. An
/// expectation stays byte-exact for apply while its review copy is cleaned
/// for display, so names are compared in their cleaned form.
fn prepared_matches(request: &GitWriteRequest, prepared: &Prepared) -> bool {
    match (request, &prepared.expectations, &prepared.review) {
        (
            GitWriteRequest::Stage { paths },
            Expectations::Stage { paths: expected },
            Review::Stage { paths: reviewed },
        ) => {
            same_paths(paths, expected.iter().map(|item| item.path.as_str()))
                && same_paths(paths, reviewed.iter().map(|item| item.path.as_str()))
        }
        (
            GitWriteRequest::Unstage { paths },
            Expectations::Unstage { paths: expected },
            Review::Unstage { paths: reviewed },
        ) => {
            same_paths(paths, expected.iter().map(|item| item.path.as_str()))
                && same_paths(paths, reviewed.iter().map(String::as_str))
        }
        (
            GitWriteRequest::Commit { message },
            Expectations::Commit { branch, head, .. },
            Review::Commit {
                branch: reviewed,
                message: shown,
                parent,
                ..
            },
        ) => wire::clean(branch, false) == *reviewed && same_text(message, shown) && head == parent,
        (
            GitWriteRequest::BranchCreate { branch, .. },
            Expectations::BranchCreate { target },
            Review::BranchCreate {
                branch: reviewed,
                target: shown,
            },
        ) => *reviewed == format!("refs/heads/{branch}") && target == shown,
        (
            GitWriteRequest::BranchDelete { branch },
            Expectations::BranchDelete { tip },
            Review::BranchDelete {
                branch: reviewed,
                tip: shown,
            },
        ) => *reviewed == format!("refs/heads/{branch}") && tip == shown,
        _ => false,
    }
}

/// Whether the shown message is the requested one once the host has cleaned
/// it as it cleans every reply text.
fn same_text(requested: &str, shown: &str) -> bool {
    wire::clean(requested, true) == shown
}

fn same_paths<'a>(requested: &[String], returned: impl Iterator<Item = &'a str>) -> bool {
    let returned: Vec<&str> = returned.collect();
    returned.len() == requested.len()
        && requested
            .iter()
            .zip(returned)
            .all(|(asked, found)| asked == found)
}

/// Whether an applied write answers `request`.
fn applied_matches(request: &GitWriteRequest, applied: &Applied) -> bool {
    match (request, applied) {
        (
            GitWriteRequest::Stage { .. } | GitWriteRequest::Unstage { .. },
            Applied::Index { .. },
        )
        | (GitWriteRequest::Commit { .. }, Applied::Commit { .. }) => true,
        (
            GitWriteRequest::BranchCreate { branch, .. } | GitWriteRequest::BranchDelete { branch },
            Applied::Branch { reference, .. },
        ) => *reference == format!("refs/heads/{branch}"),
        _ => false,
    }
}

/// The recorded scope of a registered workspace, not of a granted folder.
fn registered_scope(
    control: &ControlStore,
    workspace: WorkspaceId,
) -> Result<FileScope, GitWorkerError> {
    if control.workspace(workspace).is_none() {
        return Err(GitWorkerError::Failed("the workspace is not registered"));
    }
    control
        .file_scope(workspace)
        .map_err(|_| GitWorkerError::Failed("the workspace scope is unavailable"))
}

/// The canonical form of `program`, which must be an absolute regular file.
fn checked_program(program: &Path) -> Result<PathBuf, GitWorkerError> {
    if !program.is_absolute() {
        return Err(GitWorkerError::NoProgram);
    }
    let canonical = fs::canonicalize(program)
        .ok()
        .and_then(|path| native_form(path).ok())
        .ok_or(GitWorkerError::NoProgram)?;
    match fs::symlink_metadata(&canonical) {
        Ok(metadata) if metadata.is_file() => Ok(canonical),
        _ => Err(GitWorkerError::NoProgram),
    }
}

/// A Windows grant the worker lacks.
#[cfg_attr(not(windows), allow(dead_code))]
enum MissingGrant {
    /// No active grant covers the program's folder, given here.
    ProgramFolder(PathBuf),
    /// The workspace folder has no active read-write grant.
    Workspace,
    /// A grant of the workspace is pending or being revoked.
    Unsettled,
}

/// Fail with [`GitWorkerError::NotGranted`] unless the worker has every
/// grant it needs.
fn check_grants(
    control: &ControlStore,
    workspace: WorkspaceId,
    file: &FileScope,
    program: &Path,
) -> Result<(), GitWorkerError> {
    match missing_grant(control, workspace, file, program)? {
        None => Ok(()),
        Some(_) => Err(GitWorkerError::NotGranted),
    }
}

/// The first Windows grant the worker lacks, read from the control store:
/// none of the workspace's grants pending or being revoked, an active grant
/// of at least read-execute on a folder that holds the program's, then the
/// workspace's own read-write grant. The first and last are the checks a run
/// makes before it starts.
///
/// # Errors
///
/// [`GitWorkerError::NoProgram`] when the program's folder cannot be opened.
#[cfg(windows)]
fn missing_grant(
    control: &ControlStore,
    workspace: WorkspaceId,
    file: &FileScope,
    program: &Path,
) -> Result<Option<MissingGrant>, GitWorkerError> {
    use crate::control::ContainerGrantState;

    if control.has_unsettled_grant(workspace) {
        return Ok(Some(MissingGrant::Unsettled));
    }
    let folder = program.parent().ok_or(GitWorkerError::NoProgram)?;
    let record = DirectoryRecord::capture(folder).map_err(|_| GitWorkerError::NoProgram)?;
    // Every grant is at least read-execute; a read-write grant is only ever on
    // the workspace folder. `contains` compares live folder identities, so a
    // grant on a folder since replaced at the same path covers nothing.
    let covered = control.container_grants().iter().any(|status| {
        status.state() == ContainerGrantState::Active
            && status.grant().workspace_id() == control.settings_owner(workspace)
            && status
                .grant()
                .directory()
                .contains(&record)
                .unwrap_or(false)
    });
    if !covered {
        return Ok(Some(MissingGrant::ProgramFolder(folder.to_path_buf())));
    }
    if crate::run::workspace_access(control, workspace, &file.workspace, false).is_err() {
        return Ok(Some(MissingGrant::Workspace));
    }
    Ok(None)
}

/// Linux has no container grants; the sandbox needs none.
#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
fn missing_grant(
    _control: &ControlStore,
    _workspace: WorkspaceId,
    _file: &FileScope,
    _program: &Path,
) -> Result<Option<MissingGrant>, GitWorkerError> {
    Ok(None)
}

/// The ordinary drive-letter form of a canonical Windows path, which the
/// runner and tools accept more widely than `\\?\`. Other prefixes are refused.
#[cfg(windows)]
fn native_form(path: PathBuf) -> Result<PathBuf, GitWorkerError> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, Prefix};
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => Ok(path),
            Prefix::VerbatimDisk(_) => {
                let units: Vec<u16> = path.as_os_str().encode_wide().skip(4).collect();
                Ok(PathBuf::from(OsString::from_wide(&units)))
            }
            _ => Err(GitWorkerError::Failed(
                "paths must be on a local drive letter",
            )),
        },
        _ => Err(GitWorkerError::Failed("paths must be absolute")),
    }
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
fn native_form(path: PathBuf) -> Result<PathBuf, GitWorkerError> {
    Ok(path)
}

#[cfg(test)]
mod tests;
