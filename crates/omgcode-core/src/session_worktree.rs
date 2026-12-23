//! A session's own Git worktree (ADR-0164).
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

use crate::control::{ControlError, ControlStore, ProfilePlatform, ProfileStatus, WorktreeRecord};
use crate::git_worker::{
    GitWorkerError, GitWorkerScope, add_worktree_in_worker, remove_worktree_in_worker,
};
use crate::git_write::{BranchOutcome, GitWriteError};
use crate::policy::WorkspaceId;
use crate::run::{CancelSignal, ProcessLimits, RunRequest, TreeLimits};
use crate::run_journal::RunResult;
use crate::session_index::{IndexError, IndexedSession, IndexedState, SessionIndex};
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
    /// Creating failed, and what it recorded could not all be undone: the
    /// worktree workspace is still registered.
    #[error(
        "{failure}. The new worktree workspace {workspace} could not be removed again; remove \
         it with `omgcode workspace remove-worktree {workspace}`"
    )]
    CleanupIncomplete {
        /// Why creating failed.
        failure: Box<SessionWorktreeError>,
        /// The worktree workspace that stays registered.
        workspace: WorkspaceId,
    },
    /// Creating failed and its worktree was taken back, but the new branch
    /// could not be: it is checked out elsewhere or has a commit of its own.
    #[error(
        "{failure}. The new worktree was removed, but its branch {branch} was kept; delete it \
         with your own Git if you do not want it"
    )]
    BranchKept {
        /// Why creating failed.
        failure: Box<SessionWorktreeError>,
        /// The branch that stays.
        branch: String,
    },
    /// A session that records the worktree is not archived, or its journal,
    /// or one whose workspace is unknown, is held by a writer.
    #[error(
        "a session that uses the worktree is not archived or is in use; archive it and stop its \
         turns first"
    )]
    InUse,
    /// The session index could not be read.
    #[error("the sessions could not be read: {0}")]
    Index(#[from] IndexError),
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
            Self::Worker(error) => match error.reason() {
                GitWorkerError::Write(error) => error.code(),
                GitWorkerError::NotGranted => "git_worker_not_granted",
                GitWorkerError::NoProgram => "git_worker_unavailable",
                _ => "git_worker_failed",
            },
            Self::Fetch(_) => "worktree_fetch_failed",
            Self::Cancelled => "cancelled",
            Self::NotWorktree => "not_a_worktree",
            Self::Incomplete(_) => "worktree_removal_incomplete",
            Self::CleanupIncomplete { .. } => "worktree_cleanup_incomplete",
            Self::BranchKept { .. } => "worktree_branch_kept",
            Self::InUse => "worktree_in_use",
            Self::Index(_) => "index",
            Self::Io(_) => "worktree_folder",
        }
    }
}

impl From<GitWorkerError> for SessionWorktreeError {
    fn from(error: GitWorkerError) -> Self {
        // A cancellation seen before the worker started is still one.
        if matches!(error.reason(), GitWorkerError::Cancelled) {
            Self::Cancelled
        } else {
            Self::Worker(error)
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
    // Nothing starts, not even the fetch, for a request already cancelled.
    if cancel.load(Ordering::Acquire) {
        return Err(SessionWorktreeError::Cancelled);
    }
    if request.fetch {
        fetch_origin(data_root, request.parent, cancel)?;
    }
    if cancel.load(Ordering::Acquire) {
        return Err(SessionWorktreeError::Cancelled);
    }
    let staged = stage_worktree(data_root, request)?;
    let added = add_worktree_in_worker(
        &staged.scope,
        &staged.parent_git,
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
        // A worker whose stop was not confirmed may still be writing: what
        // was recorded stays, for the operator to remove.
        Err(error) if matches!(error.reason(), GitWorkerError::CleanupUnconfirmed) => {
            Err(SessionWorktreeError::CleanupIncomplete {
                failure: Box::new(error.into()),
                workspace: staged.child,
            })
        }
        Err(error) => {
            let branch = branch_after(&error);
            Err(undone(
                data_root,
                request.program,
                staged.child,
                error.into(),
                branch,
            ))
        }
    }
}

/// What [`stage_worktree`] recorded and captured for the worker.
struct Staged {
    scope: GitWorkerScope,
    /// The parent's `.git`, as the worktree was recorded with it.
    parent_git: DirectoryRecord,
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
    // A branch left by an earlier attempt is not reused either.
    let taken = |branch: &str| branch_exists(&common, branch);
    let (path, branch) = create_folder(&root_path, &parent_slug, &title_slug, taken, suffix)?;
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
        return Err(undone(
            data_root,
            request.program,
            child,
            error.into(),
            BranchAfter::Untouched,
        ));
    }
    // The checkout goes into the folder the registration recorded, by its
    // identity; a folder put in its place since is refused.
    let Some(record) = control.worktree(child).cloned() else {
        drop(control);
        return Err(undone(
            data_root,
            request.program,
            child,
            ControlError::Invalid("a recorded worktree is missing").into(),
            BranchAfter::Untouched,
        ));
    };
    let identity = control.git_identity();
    drop(control);
    Ok(Staged {
        scope,
        parent_git: record.common_git().clone(),
        destination: record.directory().clone(),
        child,
        path,
        branch,
        identity,
    })
}

/// Create a new, empty folder for the worktree and name its branch.
fn create_folder(
    root: &Path,
    parent_slug: &str,
    title_slug: &str,
    branch_taken: impl Fn(&str) -> bool,
    mut suffix: impl FnMut() -> String,
) -> Result<(PathBuf, String), SessionWorktreeError> {
    let mut last = None;
    for _ in 0..NAME_ATTEMPTS {
        let suffix = suffix();
        let branch = format!("{BRANCH_PREFIX}{title_slug}-{suffix}");
        if branch_taken(&branch) {
            last = Some(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
            continue;
        }
        let path = root.join(format!("{parent_slug}-{title_slug}-{suffix}"));
        match fs::create_dir(&path) {
            Ok(()) => return Ok((path, branch)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => last = Some(error),
            Err(error) => return Err(error.into()),
        }
    }
    Err(last
        .unwrap_or_else(|| std::io::Error::other("no free folder name"))
        .into())
}

/// Undo a creation that failed with `failure`, and return what to report:
/// `failure` itself when everything was taken back,
/// [`SessionWorktreeError::BranchKept`] naming a branch that stays, or
/// [`SessionWorktreeError::CleanupIncomplete`] naming the workspace that
/// stays registered.
fn undone(
    data_root: &Path,
    program: &Path,
    child: WorkspaceId,
    failure: SessionWorktreeError,
    branch: BranchAfter,
) -> SessionWorktreeError {
    match undo(data_root, program, child, branch) {
        Undone::All => failure,
        Undone::BranchKept(branch) => SessionWorktreeError::BranchKept {
            failure: Box::new(failure),
            branch,
        },
        Undone::Incomplete => SessionWorktreeError::CleanupIncomplete {
            failure: Box::new(failure),
            workspace: child,
        },
    }
}

/// What a failed creation may have left of the recorded branch, which core
/// recorded, absent, before the worker ran (ADR-0164).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BranchAfter {
    /// Nothing was created: the worker never started, or refused the branch
    /// as taken (`git_branch_exists`), or the failure came before it ran. A
    /// branch of that name is someone else's and is left alone.
    Untouched,
    /// The worker answered and took back what it created itself, which can
    /// fail; a branch that is still there is named, not deleted.
    Answered,
    /// The worker was stopped, timed out, was cancelled, or crashed after it
    /// started, so it may have left its branch: cleanup takes it back when it
    /// has no commit of its own, and names it otherwise.
    Stopped,
}

/// What the worker's `error` says about the recorded branch.
fn branch_after(error: &GitWorkerError) -> BranchAfter {
    match error {
        GitWorkerError::NotStarted(_) | GitWorkerError::Write(GitWriteError::BranchExists) => {
            BranchAfter::Untouched
        }
        GitWorkerError::Write(_) | GitWorkerError::Read { .. } => BranchAfter::Answered,
        _ => BranchAfter::Stopped,
    }
}

/// How far a failed creation was taken back.
enum Undone {
    /// The worktree, its branch, and its registration are gone.
    All,
    /// The worktree and its registration are gone; the branch stays.
    BranchKept(String),
    /// The registration stays, for `omgcode workspace remove-worktree`.
    Incomplete,
}

/// Take back a failed creation of the worktree workspace `child` as a
/// removal would ([`remove_session_worktree`]): a clean checkout and Git's
/// entry go, and, after a [`BranchAfter::Stopped`] worker, a branch with no
/// commit of its own; anything it cannot take back keeps the registration
/// for `omgcode workspace remove-worktree`. Nothing interrupts it. A branch
/// the creation made that survives a cleanup that otherwise finished is
/// named.
fn undo(data_root: &Path, program: &Path, child: WorkspaceId, branch: BranchAfter) -> Undone {
    let Some(record) = open_control(data_root)
        .ok()
        .and_then(|control| control.worktree(child).cloned())
    else {
        return Undone::Incomplete;
    };
    let stop = AtomicBool::new(false);
    let take_back = branch == BranchAfter::Stopped;
    match remove_session_worktree(data_root, child, program, take_back, &stop) {
        Ok(_)
            if branch != BranchAfter::Untouched
                && branch_exists(record.common_git(), record.branch()) =>
        {
            Undone::BranchKept(record.branch().to_owned())
        }
        Ok(_) => Undone::All,
        Err(_) => Undone::Incomplete,
    }
}

/// Whether the sessions read from the journals let the worktree whose
/// sessions are `sessions` be removed. Every session of the worktree must
/// have been read now (`ok`), since a busy journal's row keeps an older
/// archive state; every one except `archived_now`, the session being
/// archived by the caller, must be archived; and no journal whose workspace
/// is unknown may be held by a writer, since it may be one of them
/// ([`SessionIndex::unidentified_sessions`]).
#[must_use]
pub fn sessions_allow_removal(
    archived_now: Option<uuid::Uuid>,
    sessions: &[IndexedSession],
    unknown: &[IndexedSession],
) -> bool {
    archived_now.is_none_or(|id| sessions.iter().any(|session| session.session_id == id))
        && sessions.iter().all(|session| {
            session.state == IndexedState::Ok
                && (Some(session.session_id) == archived_now || session.archived)
        })
        && !unknown
            .iter()
            .any(|session| session.state == IndexedState::Busy)
}

/// The most journals the removal check reads, in chunks.
const REMOVAL_CHECK_CHUNK: usize = 1000;

/// Read every session journal under `data_root` and refuse when a session of
/// the worktree `workspace` is not archived, or one may be in use, by
/// [`sessions_allow_removal`]. For a caller, such as the trusted CLI, that
/// has no session being archived and no turns of its own to stop.
///
/// # Errors
///
/// [`SessionWorktreeError::InUse`] when a session could use the worktree,
/// or an index failure as [`SessionWorktreeError::Index`].
pub fn check_sessions_settled(
    data_root: &Path,
    workspace: WorkspaceId,
) -> Result<(), SessionWorktreeError> {
    let mut index = SessionIndex::open(data_root)?;
    while index.refresh(REMOVAL_CHECK_CHUNK)?.remaining > 0 {}
    let sessions = index.workspace_sessions(*workspace.as_uuid())?;
    let unknown = index.unidentified_sessions()?;
    if sessions_allow_removal(None, &sessions, &unknown) {
        Ok(())
    } else {
        Err(SessionWorktreeError::InUse)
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
    let path = record.directory().live_path()?;
    let state = folder_state(&record, &path)?;
    let listed = git_lists(record.common_git(), &path)?;
    let branch = match (state, listed) {
        // Files to remove, or Git's entry for an emptied folder: the worker
        // removes them.
        (FolderState::Files, _) | (FolderState::Empty, true) => {
            control.check_worktree_scope(&record)?;
            let scope = GitWorkerScope::capture(&control, record.parent_id(), program)?;
            let identity = control.git_identity();
            drop(control);
            let removed = remove_worktree_in_worker(
                &scope,
                record.common_git(),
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
            removed.branch
        }
        // Git still lists a worktree whose folder is gone: its entry is left
        // for the operator, since nothing shows what happened to the files.
        (FolderState::Gone, true) => {
            return Err(SessionWorktreeError::Incomplete(
                "its folder is gone but Git still lists it; run `git worktree prune` in the \
                 parent repository and remove it again",
            ));
        }
        // Git does not list the worktree: an earlier removal finished in
        // Git, or a creation stopped after its branch. With the folder still
        // there and the branch asked for, the worker takes the branch back
        // when it has no commit of its own.
        (FolderState::Empty, false)
            if delete_branch && branch_exists(record.common_git(), record.branch()) =>
        {
            control.check_worktree_scope(&record)?;
            let scope = GitWorkerScope::capture(&control, record.parent_id(), program)?;
            let identity = control.git_identity();
            drop(control);
            remove_worktree_in_worker(
                &scope,
                record.common_git(),
                record.directory(),
                Some(record.branch()),
                identity.as_ref(),
                cancel,
            )?
            .branch
        }
        // Only the folder or the registration is left. The branch is kept.
        (FolderState::Empty | FolderState::Gone, false) => {
            drop(control);
            BranchOutcome::Kept
        }
    };
    settle(data_root, workspace, &record, &path)?;
    Ok(RemovedWorktree { branch })
}

/// What is at a worktree's recorded path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FolderState {
    /// The recorded folder, with entries in it.
    Files,
    /// The recorded folder, empty.
    Empty,
    /// Nothing.
    Gone,
}

/// What is at `path`, refused as incomplete when it is not the recorded
/// folder or cannot be checked, so the registration stays for a retry.
fn folder_state(record: &WorktreeRecord, path: &Path) -> Result<FolderState, SessionWorktreeError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(FolderState::Gone),
        Err(_) => {
            return Err(SessionWorktreeError::Incomplete(
                "its folder could not be checked, and was left",
            ));
        }
        Ok(_) => {}
    }
    if !record.directory().is_current().unwrap_or(false) {
        return Err(SessionWorktreeError::Incomplete(
            "the folder at its path is not the recorded one, or could not be checked, and was \
             left",
        ));
    }
    let mut entries = fs::read_dir(path).map_err(|_| {
        SessionWorktreeError::Incomplete("its folder could not be read, and was left")
    })?;
    Ok(if entries.next().is_some() {
        FolderState::Files
    } else {
        FolderState::Empty
    })
}

/// The most bytes of `packed-refs` read for [`branch_exists`].
const PACKED_REFS_BYTES: u64 = 16 * 1024 * 1024;

/// Whether the repository whose `.git` is `common` may have the local branch
/// `branch`: a loose reference file, or a line of `packed-refs`, read as data
/// and only compared. Anything that cannot be read counts as present, so a
/// name is never reused and a branch never missed.
fn branch_exists(common: &DirectoryRecord, branch: &str) -> bool {
    use std::io::Read as _;
    let Ok(git) = common.live_path() else {
        return true;
    };
    match fs::symlink_metadata(git.join("refs").join("heads").join(branch)) {
        Ok(_) => return true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return true,
    }
    let packed = git.join("packed-refs");
    match fs::symlink_metadata(&packed) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Ok(metadata) if metadata.is_file() => {}
        _ => return true,
    }
    let mut text = Vec::new();
    let read = fs::File::open(&packed)
        .and_then(|file| file.take(PACKED_REFS_BYTES + 1).read_to_end(&mut text));
    if read.is_err() || text.len() as u64 > PACKED_REFS_BYTES {
        return true;
    }
    let wanted = format!(" refs/heads/{branch}");
    text.split(|byte| *byte == b'\n').any(|line| {
        line.strip_suffix(b"\r")
            .unwrap_or(line)
            .ends_with(wanted.as_bytes())
    })
}

/// The most bytes read from a `gitdir` link in the parent's `.git`.
const GITDIR_LINK_BYTES: u64 = 4096;

/// Whether the parent repository whose `.git` is `common` still lists a
/// linked worktree at `folder`: an entry under `worktrees` whose `gitdir`
/// link names `<folder>/.git`. The links are read as data and only compared;
/// no program runs and no configuration is read.
fn git_lists(common: &DirectoryRecord, folder: &Path) -> Result<bool, SessionWorktreeError> {
    use std::io::Read as _;
    if !common.is_current().unwrap_or(false) {
        return Err(SessionWorktreeError::Incomplete(
            "the parent repository's .git folder was moved, replaced, or removed",
        ));
    }
    let entries = match fs::read_dir(common.live_path()?.join("worktrees")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    // Git writes the link in the ordinary path form; a recorded Windows path
    // may be in the extended form, so both are compared.
    let wanted = folder.join(".git");
    let ordinary = crate::run::native_form(wanted.clone()).unwrap_or_else(|_| wanted.clone());
    for entry in entries {
        let link = entry?.path().join("gitdir");
        let mut text = String::new();
        match fs::File::open(&link) {
            Ok(file) => {
                if file
                    .take(GITDIR_LINK_BYTES)
                    .read_to_string(&mut text)
                    .is_err()
                {
                    continue;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
        let named = Path::new(text.trim_end_matches(['\r', '\n']));
        if named == wanted || named == ordinary {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Revoke the worktree workspace's own container grants, remove its folder
/// if it is still the recorded, empty one, and only then unregister it.
/// Each step leaves the registration until the last, so a failure can be
/// retried with [`remove_session_worktree`].
fn settle(
    data_root: &Path,
    workspace: WorkspaceId,
    record: &WorktreeRecord,
    path: &Path,
) -> Result<(), SessionWorktreeError> {
    let mut control = open_control(data_root)?;
    let grants: Vec<uuid::Uuid> = control
        .container_grants()
        .iter()
        .filter(|status| status.grant().workspace_id() == workspace)
        .map(|status| status.grant().id())
        .collect();
    // The revocation withdraws the runs of every workspace that shares the
    // container, the parent and its other worktrees, which can write this
    // folder; they are listed under the lock, before anything is revoked.
    let affected = if grants.is_empty() {
        Ok(Vec::new())
    } else {
        crate::run::workspace_runs(&control, workspace)
    };
    for grant in &grants {
        control.revoke_container_grant(*grant).map_err(|_| {
            SessionWorktreeError::Incomplete(
                "its container grant could not be revoked, so its folder and registration were \
                 kept",
            )
        })?;
    }
    drop(control);
    if !grants.is_empty() {
        let withdrawn = crate::run::stop_withdrawn_runs(
            data_root,
            crate::run::REVOCATION_WAIT,
            affected.as_deref().unwrap_or(&[]),
        );
        if !withdrawn.is_ok_and(|withdrawn| {
            withdrawn.unconfirmed.is_empty() && withdrawn.unconfirmed_git_reads.is_empty()
        }) || affected.is_err()
        {
            return Err(SessionWorktreeError::Incomplete(
                "its container grant was revoked, but the runs of the workspaces that share its \
                 container were not all observed to stop, so its folder and registration were \
                 kept; inspect them with `omgcode runs audit`",
            ));
        }
    }
    if folder_state(record, path)? != FolderState::Gone {
        fs::remove_dir(path).map_err(|_| {
            SessionWorktreeError::Incomplete(
                "its folder is not empty or could not be removed, and was kept with its \
                 registration",
            )
        })?;
    }
    let mut control = open_control(data_root)?;
    let revision = control.revision();
    let unregistration = control.unregister_workspace_with_access(workspace, revision)?;
    if !unregistration.unregistered() {
        return Err(SessionWorktreeError::Incomplete(
            "its workspace registration could not be removed",
        ));
    }
    Ok(())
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
            "No toolchain profile assigned to this workspace has git on its PATH, so git cannot \
             fetch. Assign the Git profile to the workspace in settings, or start the session \
             without fetching."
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
    let accounts: Vec<String> = selected
        .accounts
        .iter()
        .map(|account| crate::turn::display_safe_line(&account.name))
        .collect();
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
        result => Err(SessionWorktreeError::Fetch(fetch_failure(
            &result,
            &report.stderr.text,
            &accounts,
        ))),
    }
}

/// What Git prints when a host refuses a credential, asks for one, or hides a
/// repository the credential does not cover. Git's own wording, in lower case.
const ACCESS_REFUSALS: [&str; 6] = [
    "returned error: 403",
    "returned error: 401",
    "authentication failed",
    "could not read username",
    "could not read password",
    "repository not found",
];

/// Whether Git's text says that the host refused access or hides the
/// repository. For a 404 Git prints `repository '<url>' not found`, so the
/// address splits that phrase.
fn access_refused(stderr: &str) -> bool {
    let text = stderr.to_lowercase();
    ACCESS_REFUSALS.iter().any(|phrase| text.contains(phrase))
        || text
            .lines()
            .any(|line| line.contains("repository '") && line.trim_end().ends_with("' not found"))
}

/// The text of a fetch that ran and did not succeed, shown beside the
/// new-session controls: Git's message escaped for display, the source
/// control accounts the fetch had, by name, and, when Git reports that the
/// host refused access, what to check (ADR-0183). The host's words only choose
/// that fixed advice; they decide nothing else.
fn fetch_failure(result: &RunResult, stderr: &str, accounts: &[String]) -> String {
    let shown: String = stderr.chars().take(FETCH_ERROR_CHARS).collect();
    let detail = crate::turn::display_safe_line(shown.trim());
    let used = match accounts {
        [] => "The workspace uses no source control account.".to_owned(),
        [name] => format!("The fetch had the source control account {name}."),
        names => format!(
            "The fetch had the source control accounts {}.",
            names.join(", ")
        ),
    };
    let advice = match (access_refused(stderr), accounts.is_empty()) {
        (false, _) => "",
        (true, true) => {
            " A private repository needs one: turn one on in the workspace's settings, under Source control accounts."
        }
        (true, false) => {
            " The host refused access or hides the repository. A token is sent only to its own \
             account's host, so check that an account is for origin's host. Then check that its \
             token has not expired, covers this repository, may read its contents, and is \
             approved by the organization that owns it, or turn on another account in the \
             workspace's settings, under Source control accounts."
        }
    };
    format!(
        "git fetch origin did not succeed ({}): {detail}\n{used}{advice}",
        describe(result)
    )
}

fn describe(result: &RunResult) -> String {
    match result {
        RunResult::Exited { code } => format!("exit code {code}"),
        RunResult::DeadlineExceeded => "deadline exceeded".to_owned(),
        other => format!("{other:?}").to_lowercase(),
    }
}

/// The toolchain profile a fetch uses: of the assigned profiles of this
/// platform whose `PATH` has `git`, one whose name mentions Git, or else the
/// first.
fn git_profile(control: &ControlStore, workspace: WorkspaceId) -> Option<String> {
    let platform = ProfilePlatform::current()?;
    let names: Vec<String> = control
        .profiles()
        .iter()
        .map(ProfileStatus::profile)
        .filter(|profile| {
            profile.platform() == platform
                && control.profile_assigned(workspace, profile.id())
                && crate::run::profile_finds(profile, Path::new("git"))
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
