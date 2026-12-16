//! The Git status of a registered workspace, read for display only
//! (ADR-0085).
//!
//! This reads the repository with the pure-Rust `gix` library and runs no
//! program. Git metadata is untrusted: a model with write access can edit
//! `.git/config` and `.gitattributes`, and a Git implementation that honours
//! `filter.<name>.clean`, `filter.<name>.process`, or `core.fsmonitor` would
//! run the program those keys name. Four controls keep that from happening:
//!
//! - The repository is opened with `gix`'s isolated permissions: no system,
//!   global, user, or environment configuration, no `include` or
//!   `includeIf`, and no Git installation is consulted.
//! - A section filter rejects every section that comes from the repository's
//!   own `.git/config` or worktree configuration. `gix` builds its filter
//!   drivers and diff drivers only from accepted sections, so no
//!   `filter.<name>.*` or `diff.<name>.*` command is ever known to the
//!   status run, and a `filter=<name>` attribute then names no driver.
//!   Built-in conversions (end-of-line, `text`, `ident`) stay in process.
//! - The `gix` crate is built without its `fsmonitor` feature, so nothing
//!   reads `core.fsmonitor`, and without any network, credential, or
//!   transport client feature.
//! - The status run neither writes the index nor any other file, checks
//!   out nothing, and ignores submodules.
//!
//! The scope is the registered workspace: the same anchored open as the
//! branch reader ([`crate::git_head`]), then a repository opened at exactly
//! that folder with no search of parent folders. A `.git` file (a linked
//! worktree or a submodule) is not followed, so the repository cannot lie
//! outside the workspace.
//!
//! Residual reads, none of which runs a program: the repository's own
//! `.git/config` is parsed for values such as `core.autocrlf`, and the
//! ignore, attributes, object, and index files the repository names are read.
//! A configured `core.excludesFile`, `core.attributesFile`, or
//! `objects/info/alternates` entry can name a file outside the workspace; its
//! content only changes which paths are listed, and it is never shown.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gix::bstr::ByteSlice;
use gix::status::index_worktree::Item as WorktreeItem;

use crate::control::{ControlError, ControlStore, FileScope};
use crate::git_head::{MAX_HEAD_BYTES, OpenedScope, open_recorded, open_scope};
use crate::git_open::open_options;
use crate::policy::WorkspaceId;
use crate::workspace::DirectoryRecord;
use omgcode_platform::broker::{self, RelativePath, Workspace, is_missing_entry};

/// The most changed paths reported. More set `truncated`.
pub const MAX_CHANGED_PATHS: usize = 1000;
/// The longest time one status run may take before it is interrupted.
pub const STATUS_DEADLINE: Duration = Duration::from_secs(10);
/// The most renames the index-to-`HEAD` comparison considers.
const RENAME_LIMIT: usize = 100;
/// How often the watchdog checks a caller's interrupt flag.
const INTERRUPT_POLL: Duration = Duration::from_millis(50);

/// How a path differs between `HEAD` and the index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndexChange {
    /// Present in the index, absent from `HEAD`.
    Added,
    /// Content or mode differs.
    Modified,
    /// Present in `HEAD`, absent from the index.
    Deleted,
    /// Moved from another path.
    Renamed,
    /// A file became a link or the reverse.
    TypeChange,
}

/// How a path differs between the index and the worktree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorktreeChange {
    /// Content or mode differs, or an intent-to-add entry exists.
    Modified,
    /// Present in the index, absent from the worktree.
    Deleted,
    /// Not tracked. A folder is one entry.
    Untracked,
    /// An unresolved merge conflict.
    Conflicted,
}

/// One changed path. A path may differ in both comparisons.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangedPath {
    /// The path relative to the workspace, with `/` separators and a trailing
    /// `/` for an untracked folder. Lossy for non-Unicode names, so it is for
    /// display only and must never be used as a path.
    pub path: String,
    /// The native path is not valid UTF-8, so `path` has replacement
    /// characters and names no file.
    pub lossy: bool,
    /// The `HEAD`-to-index state, if any.
    pub index: Option<IndexChange>,
    /// The index-to-worktree state, if any.
    pub worktree: Option<WorktreeChange>,
    /// Git records the entry, or finds it on disk, as something other than a
    /// regular file: a symbolic link, a submodule, a folder, or a type change.
    /// Such a path is never offered for viewing or opening (ADR-0155).
    pub not_file: bool,
}

/// The result of reading a workspace's status.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkspaceStatus {
    /// The workspace folder has no `.git` entry.
    NotRepository,
    /// The repository could not be read. The text is fixed, never file
    /// content.
    Unavailable(&'static str),
    /// The changed paths, sorted by path, at most [`MAX_CHANGED_PATHS`].
    Changes {
        /// The changed paths.
        paths: Vec<ChangedPath>,
        /// Whether more paths changed than are listed.
        truncated: bool,
    },
}

/// A registered workspace's recorded folders, taken while the control store is
/// open so the status can be read after it is released.
///
/// A status run can take up to [`STATUS_DEADLINE`], and an open control store
/// is the settings lock, so holding it for the run would refuse a send or a
/// settings change as busy. [`workspace_status`] still opens the workspace by
/// the recorded native identities, so a replaced folder is refused. A
/// workspace unregistered between the two calls is read once more for display,
/// which grants nothing.
pub struct StatusScope {
    file: FileScope,
    /// A session worktree's recorded common folder, the parent's `.git`
    /// (ADR-0164).
    common: Option<DirectoryRecord>,
}

/// Where a diff checks the object files before it reads one: the anchored
/// handle of the folder that holds `objects`, and the path of `objects` in
/// it.
pub(crate) struct ObjectsHandle {
    pub(crate) handle: Workspace,
    pub(crate) objects: &'static str,
}

/// Take the scope of a registered workspace for [`workspace_status`].
///
/// # Errors
///
/// The control errors of [`ControlStore`] for an unknown workspace, a missing
/// development root, or an unhealthy store.
pub fn status_scope(
    control: &ControlStore,
    workspace_id: WorkspaceId,
) -> Result<StatusScope, ControlError> {
    Ok(StatusScope {
        file: control.file_scope(workspace_id)?,
        common: control
            .worktree(workspace_id)
            .map(|record| record.common_git().clone()),
    })
}

/// Read the status of a workspace whose scope [`status_scope`] took. Call it
/// after the control store is released.
///
/// Every repository problem is a [`WorkspaceStatus::Unavailable`] or
/// [`WorkspaceStatus::NotRepository`] value.
#[must_use]
pub fn workspace_status(scope: &StatusScope) -> WorkspaceStatus {
    match open_repository(scope) {
        Ok((repository, _)) => status_of(&repository),
        Err(status) => status,
    }
}

/// Open the repository of a workspace whose scope [`status_scope`] took, as
/// [`workspace_status`] does: through the anchored workspace handle, with
/// `gix`'s isolated options and the section filter, and only when it is the
/// plain `<workspace>/.git` repository. Call it after the control store is
/// released. The anchored workspace handle is returned with it, so a caller
/// can check a repository file without following a link.
///
/// # Errors
///
/// The [`WorkspaceStatus::NotRepository`] or [`WorkspaceStatus::Unavailable`]
/// value to report instead.
pub(crate) fn open_repository(
    scope: &StatusScope,
) -> Result<(gix::Repository, ObjectsHandle), WorkspaceStatus> {
    let OpenedScope {
        workspace_path,
        workspace,
        ..
    } = open_scope(&scope.file).map_err(WorkspaceStatus::Unavailable)?;
    if let Some(common) = &scope.common {
        return open_worktree(&workspace_path, &workspace, common);
    }
    // `.git/HEAD` read through the anchored handle proves `.git` is a real
    // folder inside the workspace, not a link or a pointer file.
    let head = RelativePath::new(Path::new(".git/HEAD"))
        .and_then(|path| workspace.read(&path, MAX_HEAD_BYTES));
    if let Err(error) = head {
        // `.git/HEAD` below a `.git` file fails as "not a directory", not as a
        // missing entry, so every failure names what `.git` is.
        return Err(without_head(&workspace, is_missing_entry(&error)));
    }
    open_directory(&workspace_path).map(|repository| {
        (
            repository,
            ObjectsHandle {
                handle: workspace,
                objects: ".git/objects",
            },
        )
    })
}

/// Open a session worktree's repository (ADR-0164): `.git` must be a file
/// read through the anchored handle, and `gix` must find the worktree at the
/// workspace folder, its common folder at the recorded parent `.git`, and its
/// own Git folder in that folder's `worktrees`. Objects are then checked
/// through the parent `.git`'s own handle.
fn open_worktree(
    workspace_path: &Path,
    workspace: &Workspace,
    common: &DirectoryRecord,
) -> Result<(gix::Repository, ObjectsHandle), WorkspaceStatus> {
    let pointer =
        RelativePath::new(Path::new(".git")).and_then(|path| workspace.read(&path, MAX_HEAD_BYTES));
    match pointer {
        Ok(_) => {}
        Err(error) if is_missing_entry(&error) => return Err(WorkspaceStatus::NotRepository),
        Err(_) => {
            return Err(WorkspaceStatus::Unavailable(
                "the worktree's .git entry is not a file",
            ));
        }
    }
    let (common_path, handle) = open_recorded(common).map_err(WorkspaceStatus::Unavailable)?;
    // The pointer files are checked to stay within the worktree and the
    // recorded common folder before `gix` reads anything they name.
    let bounds = crate::git_read::layout::Bounds {
        folder: workspace_path,
        common: Some(&common_path),
    };
    let Ok(contained) = crate::git_read::layout::open_contained_in(workspace_path, bounds) else {
        return Err(WorkspaceStatus::Unavailable(
            "the repository cannot be read",
        ));
    };
    let repository = contained.repository;
    if !is_worktree_of(&repository, workspace_path, &common_path) {
        return Err(WorkspaceStatus::Unavailable(
            "the worktree is not linked to the parent repository",
        ));
    }
    Ok((
        repository,
        ObjectsHandle {
            handle,
            objects: "objects",
        },
    ))
}

/// Whether `repository` is the linked worktree at `directory` of the
/// repository whose Git folder is `common`.
fn is_worktree_of(repository: &gix::Repository, directory: &Path, common: &Path) -> bool {
    let canonical = |path: &Path| std::fs::canonicalize(path).ok();
    let (Some(workdir), Some(expected), Some(common)) = (
        repository.workdir().and_then(canonical),
        canonical(directory),
        canonical(common),
    ) else {
        return false;
    };
    let (Some(common_dir), Some(git_dir)) = (
        canonical(repository.common_dir()),
        canonical(repository.git_dir()),
    ) else {
        return false;
    };
    workdir == expected
        && common_dir == common
        && git_dir.parent() == Some(common.join("worktrees").as_path())
}

/// Name what `.git` is when `.git/HEAD` could not be read: nothing, a pointer
/// file, a folder whose `HEAD` is missing or unreadable, or a link or special
/// entry, each through the anchored handle, so nothing is followed.
fn without_head(workspace: &Workspace, head_missing: bool) -> WorkspaceStatus {
    let Ok(git) = RelativePath::new(Path::new(".git")) else {
        return WorkspaceStatus::Unavailable("the .git entry cannot be read");
    };
    match workspace.read(&git, MAX_HEAD_BYTES) {
        Err(error) if is_missing_entry(&error) => WorkspaceStatus::NotRepository,
        // A readable file is the pointer of a linked worktree or a submodule.
        Ok(_) => WorkspaceStatus::Unavailable(
            "the .git entry is a file, so linked worktrees and submodules are not shown",
        ),
        // A folder the handle can list has a missing or unreadable `HEAD`;
        // anything else is a link or a special entry, which is never followed.
        Err(_) => match workspace.list(&git, 1, broker::MAX_DIRECTORY_NAME_UNITS) {
            Ok(_) if head_missing => WorkspaceStatus::Unavailable("the .git folder has no HEAD"),
            Ok(_) => WorkspaceStatus::Unavailable("the .git/HEAD file cannot be read"),
            Err(_) => WorkspaceStatus::Unavailable(
                "the .git entry is a link or special entry and is not followed",
            ),
        },
    }
}

/// The status of the repository whose worktree is exactly `directory`, for
/// tests that have no registered workspace.
#[cfg(test)]
pub(crate) fn status_of_directory(directory: &Path) -> WorkspaceStatus {
    match open_directory(directory) {
        Ok(repository) => status_of(&repository),
        Err(status) => status,
    }
}

/// Open the repository whose worktree is exactly `directory`.
fn open_directory(directory: &Path) -> Result<gix::Repository, WorkspaceStatus> {
    let Ok(repository) = gix::open_opts(directory, open_options()) else {
        return Err(WorkspaceStatus::Unavailable(
            "the repository cannot be read",
        ));
    };
    if !is_exactly(&repository, directory) {
        return Err(WorkspaceStatus::Unavailable(
            "the repository is not the workspace's own",
        ));
    }
    Ok(repository)
}

/// The changed paths of an opened repository.
fn status_of(repository: &gix::Repository) -> WorkspaceStatus {
    match collect(repository, None) {
        Ok((paths, truncated)) => WorkspaceStatus::Changes { paths, truncated },
        Err(CollectFailure::Unavailable(reason)) => WorkspaceStatus::Unavailable(reason),
        Err(CollectFailure::Interrupted) => {
            WorkspaceStatus::Unavailable("the status run was interrupted")
        }
    }
}

/// Whether `repository` is the plain `<directory>/.git` repository: not bare,
/// its worktree is `directory`, and its Git folder is `directory/.git`. A
/// `core.worktree` or a `gitdir:` pointer that moved either is refused.
fn is_exactly(repository: &gix::Repository, directory: &Path) -> bool {
    let Some(workdir) = repository.workdir() else {
        return false;
    };
    let (Ok(expected), Ok(actual)) = (
        std::fs::canonicalize(directory),
        std::fs::canonicalize(workdir),
    ) else {
        return false;
    };
    let (Ok(expected_git), Ok(actual_git)) = (
        std::fs::canonicalize(directory.join(".git")),
        std::fs::canonicalize(repository.git_dir()),
    ) else {
        return false;
    };
    expected == actual && expected_git == actual_git
}

/// Why [`collect`] produced no list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CollectFailure {
    /// The caller's interrupt flag was set.
    Interrupted,
    /// The run failed or took longer than [`STATUS_DEADLINE`]. The text is
    /// fixed, never file content.
    Unavailable(&'static str),
}

/// Run the comparisons and merge them by path.
///
/// A watchdog thread sets the run's interrupt flag when [`STATUS_DEADLINE`]
/// passes or when `external` is set, which it polls every
/// [`INTERRUPT_POLL`].
pub(crate) fn collect(
    repository: &gix::Repository,
    external: Option<&AtomicBool>,
) -> Result<(Vec<ChangedPath>, bool), CollectFailure> {
    let interrupt = Arc::new(AtomicBool::new(false));
    let (finished, waiting) = mpsc::channel::<()>();
    let timed_out = AtomicBool::new(false);
    let (timed_out_flag, interrupt_flag) = (&timed_out, &*interrupt);
    let outcome = std::thread::scope(|scope| {
        let watchdog = std::thread::Builder::new()
            .name("omgcode-git-status-deadline".to_owned())
            .spawn_scoped(scope, move || {
                let started = Instant::now();
                loop {
                    match waiting.recv_timeout(INTERRUPT_POLL) {
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                    if started.elapsed() >= STATUS_DEADLINE {
                        timed_out_flag.store(true, Ordering::Release);
                        interrupt_flag.store(true, Ordering::Release);
                        return;
                    }
                    if external.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                        interrupt_flag.store(true, Ordering::Release);
                        return;
                    }
                }
            })
            .map_err(|_| CollectFailure::Unavailable("the status run cannot start"))?;
        let outcome = run(repository, &interrupt);
        drop(finished);
        // A watchdog that panicked enforced no deadline, so its result is
        // not trusted.
        let watched = watchdog.join().is_ok();
        Ok((outcome, watched))
    })?;
    let (outcome, watched) = outcome;
    if !watched {
        return Err(CollectFailure::Unavailable(
            "the status deadline watchdog failed",
        ));
    }
    // The flags are checked before the run's own result, because an
    // interrupted run can also fail: the timeout or cancellation is the
    // cause to report.
    if timed_out.load(Ordering::Acquire) {
        return Err(CollectFailure::Unavailable(
            "reading the status took too long",
        ));
    }
    if external.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(CollectFailure::Interrupted);
    }
    outcome.map_err(CollectFailure::Unavailable)
}

fn run(
    repository: &gix::Repository,
    interrupt: &Arc<AtomicBool>,
) -> Result<(Vec<ChangedPath>, bool), &'static str> {
    let rewrites = gix::diff::Rewrites {
        limit: RENAME_LIMIT,
        ..gix::diff::Rewrites::default()
    };
    let platform = repository
        .status(gix::progress::Discard)
        .map_err(|_| "the status cannot be computed")?
        .index_worktree_submodules(None)
        .index_worktree_rewrites(None)
        .tree_index_track_renames(gix::status::tree_index::TrackRenames::Given(rewrites))
        .untracked_files(gix::status::UntrackedFiles::Collapsed)
        .should_interrupt_owned(Arc::clone(interrupt));
    let iterator = platform
        .into_iter(Vec::<gix::bstr::BString>::new())
        .map_err(|_| "the status cannot be computed")?;

    let mut merged: BTreeMap<Vec<u8>, (Option<IndexChange>, Option<WorktreeChange>, bool)> =
        BTreeMap::new();
    let mut truncated = false;
    for item in iterator {
        let item = item.map_err(|_| "the status cannot be computed")?;
        let Some((path, index, worktree, not_file)) = classify(&item) else {
            continue;
        };
        if !merged.contains_key(&path) && merged.len() >= MAX_CHANGED_PATHS {
            truncated = true;
            break;
        }
        let entry = merged.entry(path).or_default();
        entry.0 = index.or(entry.0);
        entry.1 = worktree.or(entry.1);
        entry.2 |= not_file;
    }
    let paths = merged
        .into_iter()
        .map(|(path, (index, worktree, not_file))| {
            let (path, lossy) = match String::from_utf8(path) {
                Ok(path) => (path, false),
                Err(error) => (String::from_utf8_lossy(error.as_bytes()).into_owned(), true),
            };
            ChangedPath {
                path,
                lossy,
                index,
                worktree,
                not_file,
            }
        })
        .collect();
    Ok((paths, truncated))
}

/// A path, its index and worktree states, and whether it is not a regular file.
type Classified = (Vec<u8>, Option<IndexChange>, Option<WorktreeChange>, bool);

/// The index records a regular file, executable or not.
fn is_file_mode(mode: gix::index::entry::Mode) -> bool {
    mode.to_tree_entry_mode().is_some_and(|mode| {
        matches!(
            mode.kind(),
            gix::object::tree::EntryKind::Blob | gix::object::tree::EntryKind::BlobExecutable
        )
    })
}

/// The directory walk found a regular file.
fn is_file_on_disk(entry: &gix::dir::Entry) -> bool {
    entry.disk_kind == Some(gix::dir::entry::Kind::File)
}

fn classify(item: &gix::status::Item) -> Option<Classified> {
    use gix::status::Item;
    match item {
        Item::TreeIndex(change) => {
            use gix::diff::index::ChangeRef as Change;
            let (path, state, mode) = match change {
                Change::Addition {
                    location,
                    entry_mode,
                    ..
                } => (location, IndexChange::Added, *entry_mode),
                Change::Deletion {
                    location,
                    entry_mode,
                    ..
                } => (location, IndexChange::Deleted, *entry_mode),
                Change::Modification {
                    location,
                    previous_entry_mode,
                    entry_mode,
                    ..
                } => (
                    location,
                    if previous_entry_mode
                        .to_tree_entry_mode()
                        .map(|mode| mode.kind())
                        == entry_mode.to_tree_entry_mode().map(|mode| mode.kind())
                    {
                        IndexChange::Modified
                    } else {
                        IndexChange::TypeChange
                    },
                    *entry_mode,
                ),
                Change::Rewrite {
                    location,
                    entry_mode,
                    ..
                } => (location, IndexChange::Renamed, *entry_mode),
            };
            let not_file = state == IndexChange::TypeChange || !is_file_mode(mode);
            Some((path.as_bytes().to_vec(), Some(state), None, not_file))
        }
        Item::IndexWorktree(item) => {
            use gix::status::index_worktree::iter::Summary;
            let mut path = item.rela_path().as_bytes().to_vec();
            let summary = item.summary()?;
            let not_file = summary == Summary::TypeChange
                || match item {
                    WorktreeItem::Modification { entry, .. } => !is_file_mode(entry.mode),
                    WorktreeItem::DirectoryContents { entry, .. } => !is_file_on_disk(entry),
                    WorktreeItem::Rewrite { dirwalk_entry, .. } => !is_file_on_disk(dirwalk_entry),
                };
            let state = match summary {
                Summary::Removed => WorktreeChange::Deleted,
                Summary::Added => {
                    if matches!(
                        item,
                        WorktreeItem::DirectoryContents { entry, .. }
                            if entry.disk_kind.is_some_and(|kind| kind != gix::dir::entry::Kind::File
                                && kind != gix::dir::entry::Kind::Symlink)
                    ) && path.last() != Some(&b'/')
                    {
                        path.push(b'/');
                    }
                    WorktreeChange::Untracked
                }
                Summary::Conflict => WorktreeChange::Conflicted,
                Summary::Modified
                | Summary::TypeChange
                | Summary::IntentToAdd
                | Summary::Renamed
                | Summary::Copied => WorktreeChange::Modified,
            };
            Some((path, None, Some(state), not_file))
        }
    }
}

#[cfg(test)]
mod tests;
