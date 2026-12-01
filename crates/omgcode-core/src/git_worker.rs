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
//!   and `/bin`. It has no writable folder, no network, and pairs-only Unix
//!   sockets, and it runs under tree limits for memory, processes, and CPU
//!   time and a 30 second wall deadline. A planted link or alternate that
//!   leads elsewhere is denied by the operating system. The layout checks
//!   inside [`crate::git_read`] are defence in depth.
//! - **On Windows** the container reads what it was granted. The workspace
//!   folder holds a read-write grant because every workspace does (ADR-0107);
//!   the worker's code never writes, but the sandbox does not enforce that
//!   there. The worker's program folder needs a recorded read-execute grant.
//!   Without both, nothing starts.
//! - **No disk limit applies:** the disk monitor measures writable roots and
//!   the worker has none.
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

use thiserror::Error;

use crate::control::{ControlStore, FileScope};
use crate::git_head::open_scope;
use crate::git_read::{GitReadOutput, GitReadRequest};
use crate::policy::WorkspaceId;
use crate::turn::MAX_READ_BYTES;

mod serve;
mod spawn;
mod wire;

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
    /// The worker ran and the read failed.
    #[error("the Git read failed: {message}")]
    Read {
        /// What kind of failure the worker reported.
        kind: GitWorkerErrorKind,
        /// A short message, bounded and cleaned by the host.
        message: String,
    },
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
    #[cfg_attr(not(windows), allow(dead_code))]
    workspace_id: WorkspaceId,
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
            workspace_id: workspace,
        })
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
    let Some(program) = program else {
        return false;
    };
    let Ok(program) = checked_program(program) else {
        return false;
    };
    registered_scope(control, workspace)
        .and_then(|file| check_grants(control, workspace, &file, &program))
        .is_ok()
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
    // The program must still be the file captured.
    if checked_program(&scope.program).ok().as_deref() != Some(scope.program.as_path()) {
        return Err(GitWorkerError::NoProgram);
    }
    let opened = open_scope(&scope.file).map_err(GitWorkerError::Failed)?;
    let workspace = native_form(opened.workspace_path)?;
    let wire = WireRequest::new(&workspace, &workspace, request, max_bytes)?;
    let setup = spawn::Setup {
        program: &scope.program,
        workspace: &workspace,
        #[cfg(windows)]
        container: crate::control::container_name(scope.workspace_id)
            .map_err(|_| GitWorkerError::Failed("the workspace container name is invalid"))?,
    };
    match spawn::run(&setup, &wire, cancel)? {
        WireReply::Ok(ok) => Ok(GitReadOutput {
            text: ok.text,
            truncated: ok.truncated,
        }),
        WireReply::Error(error) => Err(GitWorkerError::Read {
            kind: error.kind,
            message: error.message,
        }),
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

/// The Windows grants the worker needs, read from the control store: the
/// workspace's own read-write grant (the check a run makes), and an active
/// grant of at least read-execute on a folder that holds the program's.
#[cfg(windows)]
fn check_grants(
    control: &ControlStore,
    workspace: WorkspaceId,
    file: &FileScope,
    program: &Path,
) -> Result<(), GitWorkerError> {
    use crate::control::ContainerGrantState;
    use crate::workspace::DirectoryRecord;

    crate::run::workspace_access(control, workspace, &file.workspace, false)
        .map_err(|_| GitWorkerError::NotGranted)?;
    let folder = program.parent().ok_or(GitWorkerError::NoProgram)?;
    let folder = DirectoryRecord::capture(folder).map_err(|_| GitWorkerError::NoProgram)?;
    // Every grant is at least read-execute; a read-write grant is only ever on
    // the workspace folder.
    let covered = control.container_grants().iter().any(|status| {
        status.state() == ContainerGrantState::Active
            && status.grant().workspace_id() == workspace
            && status
                .grant()
                .directory()
                .contains(&folder)
                .unwrap_or(false)
    });
    if covered {
        Ok(())
    } else {
        Err(GitWorkerError::NotGranted)
    }
}

/// Linux has no container grants; the sandbox needs none.
#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
fn check_grants(
    _control: &ControlStore,
    _workspace: WorkspaceId,
    _file: &FileScope,
    _program: &Path,
) -> Result<(), GitWorkerError> {
    Ok(())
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
