//! Write and delete a linked worktree's files in process (ADR-0164).
//!
//! `gix` adds and removes a linked worktree with `std::fs::canonicalize`,
//! which fails inside the Windows container on Windows Server 2025
//! (ADR-0133), so the steps that call it are done here: the Git folder
//! `<common>/worktrees/<id>` and its link files, and the deletion of both
//! folders. `gix` still builds the index from the tree and checks the files
//! out, as its own add does. Every path is resolved with the platform's
//! resolution, and no program runs.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use gix::ObjectId;
use gix::refs::FullName;

use super::GitWriteError;
use super::open::Opened;
use super::worktree::ordinary_link;

/// The lock reason written while a worktree is added and removed once the
/// add is complete, as Git and `gix` write it.
pub(super) const ADD_LOCK: &str = "initializing";
/// The most names tried for a worktree's Git folder before the add is
/// refused.
const MAX_ID_ATTEMPTS: u32 = 1000;

/// Add a linked worktree on `branch`, whose tip has the root tree `tree`, at
/// `destination`, an empty folder, in the repository whose common folder is
/// `common_dir`.
///
/// The Git folder is written with an `initializing` lock, which is removed
/// only after the checkout and the index are complete. A failure deletes
/// what was written: the Git folder, and the files checked out into
/// `destination`, which stays.
///
/// # Errors
///
/// [`GitWriteError::WorktreeCheckoutIncomplete`] when a file could not be
/// checked out, [`GitWriteError::Unreadable`] when the add was stopped or a
/// file could not be written, and any other [`GitWriteError`].
pub(super) fn add(
    repo: &gix::Repository,
    common_dir: &Path,
    destination: &Path,
    branch: &FullName,
    tree: ObjectId,
    should_interrupt: &AtomicBool,
) -> Result<(), GitWriteError> {
    let destination = crate::git_read::layout::resolved(destination)?;
    let worktrees = common_dir.join("worktrees");
    ensure_real_folder(&worktrees)?;
    let git_dir = reserve_git_dir(&worktrees, &destination)?;
    let written = write_links(&git_dir, &destination, branch)
        .and_then(|()| check_out(repo, &git_dir, &destination, tree, should_interrupt))
        .and_then(|()| fs::remove_file(git_dir.join("locked")).map_err(super::unreadable));
    if let Err(error) = written {
        discard(&destination, &git_dir);
        return Err(error);
    }
    Ok(())
}

/// Create `<common>/worktrees` if it is missing and refuse it when it is
/// not a folder reached without a link.
fn ensure_real_folder(folder: &Path) -> Result<(), GitWriteError> {
    match fs::create_dir(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(GitWriteError::Unreadable),
    }
    let metadata = fs::symlink_metadata(folder).map_err(super::unreadable)?;
    if metadata.file_type().is_dir() {
        Ok(())
    } else {
        Err(GitWriteError::Refused)
    }
}

/// Create the worktree's Git folder under `worktrees`, named after the
/// destination's folder name, with a number added when that name is taken,
/// as Git names it.
fn reserve_git_dir(worktrees: &Path, destination: &Path) -> Result<PathBuf, GitWriteError> {
    let base = destination
        .file_name()
        .and_then(|name| name.to_str())
        .map(git_dir_name)
        .filter(|name| !name.is_empty())
        .ok_or(GitWriteError::WorktreeDestination)?;
    for attempt in 0..MAX_ID_ATTEMPTS {
        let name = if attempt == 0 {
            base.clone()
        } else {
            format!("{base}{attempt}")
        };
        let candidate = worktrees.join(name);
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(GitWriteError::Unreadable),
        }
    }
    Err(GitWriteError::Unreadable)
}

/// The folder name `name` with every character but an ASCII letter, digit,
/// `-`, or `_` replaced by `-`. Core names the folder `<slug>-<hex>` from
/// those characters already.
pub(super) fn git_dir_name(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '-'
            }
        })
        .collect()
}

/// Write the Git folder's files and the worktree's `.git` link, each naming
/// the other by an absolute path in the ordinary form Git writes.
fn write_links(git_dir: &Path, destination: &Path, branch: &FullName) -> Result<(), GitWriteError> {
    let write =
        |path: PathBuf, contents: &[u8]| fs::write(path, contents).map_err(super::unreadable);
    write(git_dir.join("locked"), format!("{ADD_LOCK}\n").as_bytes())?;
    write(
        git_dir.join("gitdir"),
        &[link_text(&destination.join(".git"))?, b"\n".to_vec()].concat(),
    )?;
    write(git_dir.join("commondir"), b"../..\n")?;
    write(
        git_dir.join("HEAD"),
        &[&b"ref: "[..], branch.as_bstr(), &b"\n"[..]].concat(),
    )?;
    let mut dot_git = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination.join(".git"))
        .map_err(super::unreadable)?;
    io::Write::write_all(
        &mut dot_git,
        &[b"gitdir: ".to_vec(), link_text(git_dir)?, b"\n".to_vec()].concat(),
    )
    .map_err(super::unreadable)
}

/// `path` as a link file names it: `/` separators, and on Windows without
/// the extended-length prefix, which Git for Windows refuses as possibly not
/// local ("dubious ownership").
fn link_text(path: &Path) -> Result<Vec<u8>, GitWriteError> {
    let text = gix::path::into_bstr(path).map_err(|_| GitWriteError::InvalidArgument)?;
    let text = gix::path::to_unix_separators_on_windows(text).into_owned();
    Ok(ordinary_link(&text).unwrap_or_else(|| text.into()))
}

/// Check the tree out into `destination` and write the worktree's index.
fn check_out(
    repo: &gix::Repository,
    git_dir: &Path,
    destination: &Path,
    tree: ObjectId,
    should_interrupt: &AtomicBool,
) -> Result<(), GitWriteError> {
    if should_interrupt.load(Ordering::Relaxed) {
        return Err(GitWriteError::Unreadable);
    }
    let (state, _) = repo
        .index_from_tree(&tree)
        .map_err(super::unreadable)?
        .into_parts();
    let mut index = gix::index::File::from_state(state, git_dir.join("index"));
    let mut options = repo
        .checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)
        .map_err(super::unreadable)?;
    options.destination_is_initially_empty = true;
    let objects = repo.objects.clone().into_arc().map_err(super::unreadable)?;
    let outcome = gix::worktree::state::checkout(
        &mut index,
        destination,
        objects,
        &gix::progress::Discard,
        &gix::progress::Discard,
        should_interrupt,
        options,
    )
    .map_err(super::unreadable)?;
    // `gix` reports a file it could not write, such as one of two names
    // differing only by case on a case-insensitive volume, in the outcome
    // rather than as an error. An incomplete checkout is taken back whole.
    if !outcome.collisions.is_empty() || !outcome.errors.is_empty() {
        return Err(GitWriteError::WorktreeCheckoutIncomplete);
    }
    if should_interrupt.load(Ordering::Relaxed) {
        return Err(GitWriteError::Unreadable);
    }
    index
        .write(gix::index::write::Options::default(), Default::default())
        .map_err(super::unreadable)
}

/// Delete what a failed add wrote. Best effort: the add has failed either
/// way, and a later removal finds what is left.
fn discard(destination: &Path, git_dir: &Path) {
    let _ = remove_contents(destination);
    let _ = remove_tree(git_dir);
}

/// Refuse a worktree with modified or untracked files, or an initialized
/// submodule, as `git worktree remove` without `--force` does.
///
/// # Errors
///
/// [`GitWriteError::WorktreeDirty`], or [`GitWriteError::Unreadable`] when
/// the worktree cannot be inspected.
pub(super) fn refuse_changes(linked: &Opened) -> Result<(), GitWriteError> {
    let repo = linked.repository();
    if has_submodule(linked)? {
        return Err(GitWriteError::WorktreeDirty);
    }
    let dirwalk = repo.dirwalk_options().map_err(super::unreadable)?;
    let mut changes = repo
        .status(gix::progress::Discard)
        .map_err(super::unreadable)?
        .index_worktree_options_mut(|options| {
            // Restore the walk even if `status.showUntrackedFiles=no`
            // disabled it, and stay on this thread: the worker's tree limits
            // count threads as processes.
            options.dirwalk_options = Some(dirwalk);
            options.thread_limit = Some(1);
        })
        .untracked_files(gix::status::UntrackedFiles::Files)
        .index_worktree_submodules(gix::status::Submodule::AsConfigured { check_dirty: true })
        .into_iter(None)
        .map_err(super::unreadable)?;
    match changes.next() {
        None => Ok(()),
        Some(Ok(_)) => Err(GitWriteError::WorktreeDirty),
        Some(Err(_)) => Err(GitWriteError::Unreadable),
    }
}

/// Whether the worktree has an initialized submodule: a submodule folder in
/// its Git folder, or a `.git` entry inside a submodule's path.
fn has_submodule(linked: &Opened) -> Result<bool, GitWriteError> {
    if fs::symlink_metadata(linked.contained.git_dir.join("modules")).is_ok() {
        return Ok(true);
    }
    let index = linked
        .repository()
        .index_or_empty()
        .map_err(super::unreadable)?;
    for entry in index.entries() {
        if entry.mode != gix::index::entry::Mode::COMMIT {
            continue;
        }
        let Ok(relative) = std::str::from_utf8(entry.path(&index)) else {
            return Ok(true);
        };
        if !crate::git_read::layout::is_safe_relative(relative) {
            return Ok(true);
        }
        if fs::symlink_metadata(linked.contained.root.join(relative).join(".git")).is_ok() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Delete a linked worktree's files and its Git folder `git_dir`, and the
/// `worktrees` folder when it is left empty. The worktree folder itself
/// stays, for core. Its `.git` link goes last, so a removal that stops part
/// way leaves a worktree Git still lists and a later removal finds.
///
/// # Errors
///
/// The first error from deleting an entry.
pub(super) fn remove(worktree: &Path, git_dir: &Path) -> io::Result<()> {
    remove_contents(worktree)?;
    remove_tree(git_dir)?;
    if let Some(worktrees) = git_dir.parent() {
        // Other worktrees may remain, as with Git.
        let _ = fs::remove_dir(worktrees);
    }
    Ok(())
}

/// Delete every entry of `folder`, its `.git` link last, and keep `folder`.
fn remove_contents(folder: &Path) -> io::Result<()> {
    let device = device_of(&fs::symlink_metadata(folder)?);
    let mut link = None;
    for entry in entries(folder)? {
        if entry.file_name() == Some(".git".as_ref()) {
            link = Some(entry);
            continue;
        }
        remove_entry(&entry, device)?;
    }
    match link {
        Some(link) => remove_entry(&link, device),
        None => Ok(()),
    }
}

/// Delete the folder `root` and everything in it, never following a link.
fn remove_tree(root: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    remove_entry(root, device_of(&metadata))
}

/// Delete `path`: a link itself, a file, or a folder with everything in it.
/// A folder on another device (a mount point) is refused, not entered.
fn remove_entry(path: &Path, device: Option<u64>) -> io::Result<()> {
    // Folders still to empty, each marked once its entries are pushed.
    let mut pending = vec![(path.to_path_buf(), false)];
    while let Some((current, emptied)) = pending.pop() {
        if emptied {
            fs::remove_dir(&current)?;
            continue;
        }
        let metadata = fs::symlink_metadata(&current)?;
        let kind = metadata.file_type();
        if kind.is_symlink() {
            remove_link(&current)?;
        } else if kind.is_dir() {
            if device_of(&metadata) != device {
                return Err(io::Error::other("a folder is on another device"));
            }
            pending.push((current.clone(), true));
            pending.extend(entries(&current)?.into_iter().map(|entry| (entry, false)));
        } else {
            remove_file(&current)?;
        }
    }
    Ok(())
}

/// The paths of the entries of `folder`.
fn entries(folder: &Path) -> io::Result<Vec<PathBuf>> {
    fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect()
}

/// Delete a link without following it. On Windows a link to a folder, and a
/// junction, are deleted as folders.
fn remove_link(path: &Path) -> io::Result<()> {
    fs::remove_file(path).or_else(|error| {
        if cfg!(windows) {
            fs::remove_dir(path)
        } else {
            Err(error)
        }
    })
}

/// Delete a file. On Windows a read-only file is made writable first, as Git
/// checks out no read-only files but a build may leave them.
fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied => {
            let mut permissions = fs::symlink_metadata(path)?.permissions();
            if !permissions.readonly() {
                return Err(error);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            fs::set_permissions(path, permissions)?;
            fs::remove_file(path)
        }
        other => other,
    }
}

/// The device a folder is on, on Unix, where a mount point is not entered.
#[cfg(unix)]
fn device_of(metadata: &fs::Metadata) -> Option<u64> {
    Some(std::os::unix::fs::MetadataExt::dev(metadata))
}

/// No device check on Windows, where a mounted folder is a junction, which
/// is deleted as a link and not entered.
#[cfg(not(unix))]
const fn device_of(_metadata: &fs::Metadata) -> Option<u64> {
    None
}
