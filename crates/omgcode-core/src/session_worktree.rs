//! A session's own Git worktree (ADR-0163).
//!
//! Creating one names a branch and a folder from the session title, creates
//! the empty folder in the worktree root, registers it as a worktree
//! workspace of the parent, and has the confined Git worker add the worktree
//! on a new branch at the repository's main branch. A failure before the
//! worker succeeds undoes what was recorded. An optional `git fetch origin`
//! runs first through the trusted runner, in the parent's sandbox, with the
//! network and the parent's source control accounts.
//!
//! Removing one has the worker remove a clean worktree, deletes its branch
//! only when merged, removes the empty folder, and unregisters the worktree
//! workspace.
//!
//! No lock is held while the worker or the fetch runs.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use thiserror::Error;

use crate::control::{ControlError, ControlStore, ProfilePlatform, ProfileStatus};
use crate::git_worker::{
    GitWorkerError, GitWorkerScope, add_worktree_in_worker, remove_worktree_in_worker,
};
use crate::git_write::BranchOutcome;
use crate::policy::WorkspaceId;
use crate::run::{CancelSignal, ProcessLimits, RunRequest, TreeLimits};
use crate::run_journal::RunResult;
use crate::turn::CancelToken;
use crate::turn::command_accounts::{command_accounts, fetch_logins};
use crate::workspace::DirectoryRecord;

/// The prefix of every session branch.
pub const BRANCH_PREFIX: &str = "omgcode/";
/// The longest slug taken from a title or a folder name, in bytes.
const MAX_SLUG_BYTES: usize = 40;
/// Hexadecimal digits that keep two sessions of one title apart.
const SUFFIX_HEX: usize = 6;
/// Folder-name attempts before a clash is reported.
const NAME_ATTEMPTS: usize = 3;
/// The fetch's wall-clock deadline.
const FETCH_DEADLINE: Duration = Duration::from_secs(300);
/// Output a fetch may keep, per stream.
const FETCH_OUTPUT_BYTES: usize = 64 * 1024;
/// The most standard error a fetch failure repeats, in characters.
const FETCH_ERROR_CHARS: usize = 400;

/// Why a session worktree was not created or removed.
#[derive(Debug, Error)]
pub enum SessionWorktreeError {
    /// The settings refused or could not be read or written.
    #[error(transparent)]
    Control(#[from] ControlError),
    /// The Git worker refused or failed.
    #[error("{0}")]
    Worker(GitWorkerError),
    /// `git fetch origin` did not run or did not succeed.
    #[error("{0}")]
    Fetch(String),
    /// The operator cancelled.
    #[error("the worktree operation was cancelled")]
    Cancelled,
    /// The workspace is not a worktree workspace.
    #[error("the workspace is not a session worktree")]
    NotWorktree,
    /// The worktree's files were removed, but its folder or registration
    /// could not be.
    #[error("the worktree was removed, but {0}")]
    Incomplete(&'static str),
    /// A folder could not be created or removed.
    #[error("the worktree folder could not be changed: {0}")]
    Io(#[from] std::io::Error),
}

impl SessionWorktreeError {
    /// A stable code for the interface.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Control(ControlError::Worktree(refusal)) => refusal.code(),
            Self::Control(_) => "control",
            Self::Worker(GitWorkerError::Write(error)) => error.code(),
            Self::Worker(GitWorkerError::NotGranted) => "git_worker_not_granted",
            Self::Worker(GitWorkerError::NoProgram) => "git_worker_unavailable",
            Self::Worker(_) => "git_worker_failed",
            Self::Fetch(_) => "worktree_fetch_failed",
            Self::Cancelled => "cancelled",
            Self::NotWorktree => "not_a_worktree",
            Self::Incomplete(_) => "worktree_removal_incomplete",
            Self::Io(_) => "worktree_folder",
        }
    }
}

impl From<GitWorkerError> for SessionWorktreeError {
    fn from(error: GitWorkerError) -> Self {
        match error {
            GitWorkerError::Cancelled => Self::Cancelled,
            other => Self::Worker(other),
        }
    }
}

/// A session worktree to create.
#[derive(Clone, Copy, Debug)]
pub struct WorktreeCreateRequest<'a> {
    /// The ordinary workspace the session was started in.
    pub parent: WorkspaceId,
    /// The session title, from which the branch and folder are named.
    pub title: &'a str,
    /// The `omgcode` executable that serves the Git worker.
    pub program: &'a Path,
    /// Run `git fetch origin` in the parent first.
    pub fetch: bool,
}

/// A session worktree that was created.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedWorktree {
    /// The new worktree workspace.
    pub workspace_id: WorkspaceId,
    /// The worktree folder.
    pub path: PathBuf,
    /// The new branch, without `refs/heads/`.
    pub branch: String,
    /// The full name of the reference the branch started from.
    pub base: String,
    /// The commit the branch started at.
    pub commit: String,
}

/// What removing a session worktree did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemovedWorktree {
    /// What happened to the branch.
    pub branch: BranchOutcome,
}

/// Create a session worktree for `request.parent`.
///
/// # Errors
///
/// A [`SessionWorktreeError`]. Nothing stays recorded after a failure; a
/// worktree folder the worker left files in is kept, and Git may keep its
/// administrative entry until `git worktree prune`.
pub fn create_session_worktree(
    data_root: &Path,
    request: &WorktreeCreateRequest<'_>,
    cancel: &AtomicBool,
) -> Result<CreatedWorktree, SessionWorktreeError> {
    if request.fetch {
        fetch_origin(data_root, request.parent, cancel)?;
    }
    if cancel.load(Ordering::Acquire) {
        return Err(SessionWorktreeError::Cancelled);
    }
    let staged = stage_worktree(data_root, request)?;
    let added = add_worktree_in_worker(
        &staged.scope,
        &staged.branch,
        &staged.destination,
        staged.identity.as_ref(),
        cancel,
    );
    match added {
        Ok(added) => Ok(CreatedWorktree {
            workspace_id: staged.child,
            path: staged.path,
            branch: staged.branch,
            base: added.base,
            commit: added.commit,
        }),
        Err(error) => {
            undo(data_root, staged.child, &staged.path);
            Err(error.into())
        }
    }
}

/// What [`stage_worktree`] recorded and captured for the worker.
struct Staged {
    scope: GitWorkerScope,
    child: WorkspaceId,
    path: PathBuf,
    branch: String,
    destination: DirectoryRecord,
    identity: Option<crate::control::GitIdentity>,
}

/// Under one settings lock: the worktree root, the parent's `.git`, the
/// names, the empty folder, the registration, and on Windows the worktree
/// workspace's read-write grant on its folder.
fn stage_worktree(
    data_root: &Path,
    request: &WorktreeCreateRequest<'_>,
) -> Result<Staged, SessionWorktreeError> {
    let mut control = open_control(data_root)?;
    let scope = GitWorkerScope::capture(&control, request.parent, request.program)?;
    let root = control.prepare_worktree_root()?;
    let common = control.parent_common_git(request.parent)?;
    let parent_name = control
        .workspace(request.parent)
        .and_then(|workspace| workspace.directory_path())
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let root_path = root.live_path()?;
    let title_slug = slug(request.title, "session");
    let parent_slug = slug(&parent_name, "workspace");
    let (path, branch) = create_folder(&root_path, &parent_slug, &title_slug)?;
    let registration = match control.register_worktree(
        request.parent,
        &root,
        &path,
        &common,
        &branch,
        control.revision(),
    ) {
        Ok(registration) => registration,
        Err(error) => {
            let _ = fs::remove_dir(&path);
            return Err(error.into());
        }
    };
    let child = registration.id();
    #[cfg(windows)]
    if let Err(error) = control.grant_container_access(
        child,
        &path,
        crate::control::ContainerGrantAccess::ReadWrite,
        control.revision(),
    ) {
        drop(control);
        undo(data_root, child, &path);
        return Err(error.into());
    }
    let destination = match DirectoryRecord::capture(&path) {
        Ok(destination) => destination,
        Err(error) => {
            drop(control);
            undo(data_root, child, &path);
            return Err(error.into());
        }
    };
    let identity = control.git_identity();
    drop(control);
    Ok(Staged {
        scope,
        child,
        path,
        branch,
        destination,
        identity,
    })
}

/// Create a new, empty folder for the worktree and name its branch.
fn create_folder(
    root: &Path,
    parent_slug: &str,
    title_slug: &str,
) -> Result<(PathBuf, String), SessionWorktreeError> {
    let mut last = None;
    for _ in 0..NAME_ATTEMPTS {
        let suffix = suffix();
        let path = root.join(format!("{parent_slug}-{title_slug}-{suffix}"));
        match fs::create_dir(&path) {
            Ok(()) => return Ok((path, format!("{BRANCH_PREFIX}{title_slug}-{suffix}"))),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => last = Some(error),
            Err(error) => return Err(error.into()),
        }
    }
    Err(last
        .unwrap_or_else(|| std::io::Error::other("no free folder name"))
        .into())
}

/// Undo a creation that failed: unregister the worktree workspace, which
/// revokes its grant first, and remove its folder when it is empty. Best
/// effort: the failure that called this is what the caller reports.
fn undo(data_root: &Path, child: WorkspaceId, path: &Path) {
    if let Ok(mut control) = open_control(data_root) {
        let revision = control.revision();
        let _ = control.unregister_workspace_with_access(child, revision);
    }
    if fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none()) {
        let _ = fs::remove_dir(path);
    }
}

/// Remove the session worktree `workspace`. A worktree with changes or
/// untracked files, or a locked one, is refused and kept. With
/// `delete_branch`, its branch is deleted when it is merged into the
/// parent's `HEAD`.
///
/// The caller makes sure no running turn or open session uses the
/// worktree.
///
/// # Errors
///
/// A [`SessionWorktreeError`].
pub fn remove_session_worktree(
    data_root: &Path,
    workspace: WorkspaceId,
    program: &Path,
    delete_branch: bool,
    cancel: &AtomicBool,
) -> Result<RemovedWorktree, SessionWorktreeError> {
    let control = open_control(data_root)?;
    let record = control
        .worktree(workspace)
        .cloned()
        .ok_or(SessionWorktreeError::NotWorktree)?;
    control.check_worktree_scope(&record)?;
    let scope = GitWorkerScope::capture(&control, record.parent_id(), program)?;
    let identity = control.git_identity();
    let path = record.directory().live_path()?;
    drop(control);
    let removed = remove_worktree_in_worker(
        &scope,
        record.directory(),
        delete_branch.then(|| record.branch()),
        identity.as_ref(),
        cancel,
    )?;
    if !removed.files_removed {
        return Err(SessionWorktreeError::Incomplete(
            "files are left in its folder, which was kept",
        ));
    }
    if record.directory().is_current().unwrap_or(false) {
        match fs::remove_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(SessionWorktreeError::Incomplete(
                    "its empty folder could not be removed",
                ));
            }
        }
    }
    let mut control = open_control(data_root)?;
    let revision = control.revision();
    let unregistration = control.unregister_workspace_with_access(workspace, revision)?;
    if !unregistration.unregistered() {
        return Err(SessionWorktreeError::Incomplete(
            "its workspace registration could not be removed",
        ));
    }
    Ok(RemovedWorktree {
        branch: removed.branch,
    })
}

fn open_control(data_root: &Path) -> Result<ControlStore, SessionWorktreeError> {
    ControlStore::open_existing_waiting(data_root)?
        .ok_or(SessionWorktreeError::Control(ControlError::NoRoot))
}

/// Run `git fetch origin` in `parent` through the trusted runner: the
/// parent's sandbox, the network, and the source control accounts the
/// parent selects. It needs `execute`, `task_network`, and an assigned
/// toolchain profile that provides `git`.
fn fetch_origin(
    data_root: &Path,
    parent: WorkspaceId,
    cancel: &AtomicBool,
) -> Result<(), SessionWorktreeError> {
    let arguments = vec!["fetch".to_owned(), "origin".to_owned()];
    let control = open_control(data_root)?;
    control.check_not_worktree(parent)?;
    let profile = git_profile(&control, parent).ok_or_else(|| {
        SessionWorktreeError::Fetch(
            "No toolchain profile is assigned to this workspace, so git cannot fetch. Assign \
             the Git profile to the workspace in settings, or start the session without \
             fetching."
                .to_owned(),
        )
    })?;
    let selected = command_accounts(&control, parent, "git", &arguments)
        .map_err(|refusal| SessionWorktreeError::Fetch(refusal.message))?;
    drop(control);
    let token = CancelToken::new();
    let signal = CancelSignal::new();
    let stop = Arc::new(AtomicBool::new(false));
    std::thread::scope(|threads| {
        threads.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                if cancel.load(Ordering::Acquire) {
                    token.cancel();
                    signal.cancel();
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let result = run_fetch(
            data_root, parent, profile, arguments, selected, &token, &signal,
        );
        stop.store(true, Ordering::SeqCst);
        result
    })
}

fn run_fetch(
    data_root: &Path,
    parent: WorkspaceId,
    profile: String,
    arguments: Vec<String>,
    selected: crate::turn::command_accounts::CommandAccounts,
    token: &CancelToken,
    signal: &CancelSignal,
) -> Result<(), SessionWorktreeError> {
    let fetched = fetch_logins(&selected.logins, token).map_err(|_| {
        if token.is_cancelled() {
            SessionWorktreeError::Cancelled
        } else {
            SessionWorktreeError::Fetch(
                "A source control account of this workspace has no usable login in Git \
                 Credential Manager. Choose Log in again for it in settings, or start the \
                 session without fetching."
                    .to_owned(),
            )
        }
    })?;
    let request = RunRequest {
        workspace_id: parent,
        profile,
        program: PathBuf::from("git"),
        arguments: arguments.into_iter().map(OsString::from).collect(),
        working_directory: None,
        host_services: false,
        network: true,
        model_tools: false,
        standing_allow: false,
        accounts: selected.accounts,
        fetched_tokens: fetched,
        limits: ProcessLimits {
            deadline: FETCH_DEADLINE,
            max_stdout_bytes: FETCH_OUTPUT_BYTES,
            max_stderr_bytes: FETCH_OUTPUT_BYTES,
            tree: Some(TreeLimits {
                max_memory_bytes: 2 * 1024 * 1024 * 1024,
                max_processes: 64,
                max_cpu_time: Duration::from_secs(240),
                max_disk_bytes: Some(4 * 1024 * 1024 * 1024),
            }),
            ..ProcessLimits::default()
        },
    };
    let report = crate::run::run(data_root, &request, signal)
        .map_err(|error| SessionWorktreeError::Fetch(format!("git fetch origin: {error}")))?;
    match report.finish.result {
        RunResult::Exited { code: 0 } => Ok(()),
        RunResult::Cancelled => Err(SessionWorktreeError::Cancelled),
        result => {
            let detail: String = crate::git_worker::wire::clean(&report.stderr.text, false)
                .chars()
                .take(FETCH_ERROR_CHARS)
                .collect();
            Err(SessionWorktreeError::Fetch(format!(
                "git fetch origin did not succeed ({}): {detail}",
                describe(&result)
            )))
        }
    }
}

fn describe(result: &RunResult) -> String {
    match result {
        RunResult::Exited { code } => format!("exit code {code}"),
        RunResult::DeadlineExceeded => "deadline exceeded".to_owned(),
        other => format!("{other:?}").to_lowercase(),
    }
}

/// The toolchain profile a fetch uses: an assigned profile of this platform
/// whose name mentions Git, or else the first assigned one.
fn git_profile(control: &ControlStore, workspace: WorkspaceId) -> Option<String> {
    let platform = ProfilePlatform::current()?;
    let names: Vec<String> = control
        .profiles()
        .iter()
        .map(ProfileStatus::profile)
        .filter(|profile| {
            profile.platform() == platform && control.profile_assigned(workspace, profile.id())
        })
        .map(|profile| profile.name().to_owned())
        .collect();
    names
        .iter()
        .find(|name| name.to_ascii_lowercase().contains("git"))
        .or_else(|| names.first())
        .cloned()
}

/// A lowercase ASCII slug of `text`: letters and digits, other runs as one
/// `-`, at most [`MAX_SLUG_BYTES`], or `fallback` when nothing is left.
#[must_use]
pub fn slug(text: &str, fallback: &str) -> String {
    let mut slug = String::new();
    for character in text.chars() {
        if slug.len() >= MAX_SLUG_BYTES {
            break;
        }
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let trimmed = slug.trim_end_matches('-');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn suffix() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..SUFFIX_HEX].to_owned()
}

#[cfg(test)]
mod tests;
