//! Open one repository and prove that everything it reads lies inside a
//! boundary folder.
//!
//! Two layouts are accepted: a plain `<worktree>/.git` folder, and a linked
//! worktree whose `.git` file names `<common>/worktrees/<id>`, where
//! `<common>` is a `.git` folder inside the boundary. Anything else is
//! refused. The checks run twice: on the pointer files before `gix` follows
//! them, and on what `gix` resolved after it opened.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use omgcode_platform::resolve::resolve_path;

use crate::git_open::open_options;

use super::GitReadError;

/// The most bytes read from a pointer file (`.git`, `commondir`).
const POINTER_LIMIT: u64 = 4096;

/// Entries of the Git folder that must not be links, so no read leaves the
/// boundary through them.
const PLAIN_ENTRIES: [&str; 2] = ["HEAD", "index"];
/// Entries of the common folder that must not be links.
const COMMON_ENTRIES: [&str; 7] = [
    "config",
    "refs",
    "packed-refs",
    "objects",
    "objects/info",
    "objects/pack",
    "worktrees",
];

/// How the repository is laid out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Layout {
    Plain,
    Linked,
}

/// A repository opened with the isolated options, and its proven layout.
pub(super) struct Contained {
    pub(super) repository: gix::Repository,
    /// The canonical worktree folder.
    pub(super) root: PathBuf,
    /// The canonical common folder, which holds the refs, objects, and the
    /// `worktrees` folder.
    pub(super) common_dir: PathBuf,
}

/// Open exactly `worktree`, with no search of parent folders.
///
/// # Errors
///
/// [`GitReadError::NotRepository`] when `worktree` has no `.git` entry,
/// [`GitReadError::Refused`] for any layout or link that could read outside
/// `boundary`, and [`GitReadError::Unreadable`] when a path cannot be
/// resolved or the repository cannot be opened.
pub(super) fn open_contained(worktree: &Path, boundary: &Path) -> Result<Contained, GitReadError> {
    let boundary = canonical(boundary)?;
    let root = canonical(worktree)?;
    if !root.starts_with(&boundary) {
        return Err(GitReadError::Refused(
            "the worktree is outside the boundary",
        ));
    }
    let layout = classify(&root, &boundary)?;
    let repository = gix::open_opts(&root, open_options())
        .map_err(|_| GitReadError::Unreadable("the repository cannot be opened"))?;
    let common_dir = verify(&repository, &root, &boundary, layout)?;
    Ok(Contained {
        repository,
        root,
        common_dir,
    })
}

/// Resolve a path with every link followed. `fs::canonicalize` fails inside
/// the Windows container on Windows Server 2025, so the platform's
/// resolution is used (ADR-0133).
fn canonical(path: &Path) -> Result<PathBuf, GitReadError> {
    resolve_path(path).map_err(|_| GitReadError::Unreadable("a path cannot be resolved"))
}

/// Read a pointer file of at most [`POINTER_LIMIT`] bytes.
///
/// A link at the path itself is never followed: on Unix the open uses
/// `O_NOFOLLOW` and fails on a link, and on Windows it opens a reparse point
/// itself, which the handle check then refuses. On Unix the file is also
/// opened non-blocking, so a FIFO or device planted at the path cannot hold
/// the open. The opened handle must be a regular file before any byte is
/// read. The folders above the file were resolved and checked by the caller.
pub(super) fn read_pointer(path: &Path) -> Result<String, GitReadError> {
    let file = match open_unfollowed(path) {
        Ok(file) => file,
        Err(_) if fs::symlink_metadata(path).is_ok_and(|entry| entry.file_type().is_symlink()) => {
            return Err(GitReadError::Refused("a Git pointer file is a link"));
        }
        Err(_) => {
            return Err(GitReadError::Unreadable(
                "a Git pointer file cannot be read",
            ));
        }
    };
    let kind = file
        .metadata()
        .map_err(|_| GitReadError::Unreadable("a Git pointer file cannot be read"))?
        .file_type();
    if kind.is_symlink() {
        return Err(GitReadError::Refused("a Git pointer file is a link"));
    }
    if !kind.is_file() {
        return Err(GitReadError::Refused(
            "a Git pointer file is not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(POINTER_LIMIT.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| GitReadError::Unreadable("a Git pointer file cannot be read"))?;
    if u64::try_from(bytes.len()).map_or(true, |length| length > POINTER_LIMIT) {
        return Err(GitReadError::Refused("a Git pointer file is too large"));
    }
    String::from_utf8(bytes).map_err(|_| GitReadError::Refused("a Git pointer file is not text"))
}

/// Open `path` for reading without following a link at the path itself: on
/// Unix with `O_NOFOLLOW`, which fails on a link, and on Windows by opening a
/// reparse point itself, which the caller's handle check then refuses. On
/// Unix the open is also non-blocking, so a FIFO or device planted at the
/// path cannot hold it. The caller must check that the handle is a regular
/// file before reading.
pub(super) fn open_unfollowed(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// `FILE_FLAG_OPEN_REPARSE_POINT`: open a link itself, not its target.
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(OPEN_REPARSE_POINT);
    }
    options.open(path)
}

/// Resolve a path that a pointer file names, relative to `base`.
fn resolve(base: &Path, text: &str) -> Result<PathBuf, GitReadError> {
    let text = text.trim_end_matches(['\n', '\r']);
    if text.is_empty() || text.contains('\0') {
        return Err(GitReadError::Refused("a Git pointer file names no folder"));
    }
    canonical(&base.join(text))
}

fn inside(path: &Path, boundary: &Path) -> Result<(), GitReadError> {
    if path.starts_with(boundary) {
        Ok(())
    } else {
        Err(GitReadError::Refused(
            "the repository lies outside the boundary",
        ))
    }
}

/// Decide the layout from the `.git` entry and check its pointers, without
/// opening the repository.
fn classify(root: &Path, boundary: &Path) -> Result<Layout, GitReadError> {
    let dot_git = root.join(".git");
    let metadata = match fs::symlink_metadata(&dot_git) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(GitReadError::NotRepository);
        }
        Err(_) => return Err(GitReadError::Unreadable("the .git entry cannot be read")),
    };
    if metadata.file_type().is_symlink() {
        return Err(GitReadError::Refused("the .git entry is a link"));
    }
    if metadata.is_dir() {
        // A plain Git folder must be its own common folder.
        if fs::symlink_metadata(dot_git.join("commondir")).is_ok() {
            return Err(GitReadError::Refused(
                "the .git folder names a common folder",
            ));
        }
        // `gix` reads HEAD and the configuration while it opens, so the
        // links are refused before the open as well as after it.
        refuse_links(&dot_git, &PLAIN_ENTRIES)?;
        refuse_links(&dot_git, &COMMON_ENTRIES)?;
        return Ok(Layout::Plain);
    }
    if !metadata.is_file() {
        return Err(GitReadError::Refused("the .git entry is a special entry"));
    }
    let pointer = read_pointer(&dot_git)?;
    let target = pointer
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .ok_or(GitReadError::Refused(
            "the .git file is not a gitdir pointer",
        ))?;
    let git_dir = resolve(root, target)?;
    inside(&git_dir, boundary)?;
    let common = resolve(&git_dir, &read_pointer(&git_dir.join("commondir"))?)?;
    inside(&common, boundary)?;
    refuse_links(&git_dir, &PLAIN_ENTRIES)?;
    refuse_links(&common, &COMMON_ENTRIES)?;
    Ok(Layout::Linked)
}

/// Check what `gix` resolved. Returns the canonical common folder.
fn verify(
    repository: &gix::Repository,
    root: &Path,
    boundary: &Path,
    layout: Layout,
) -> Result<PathBuf, GitReadError> {
    let workdir = repository
        .workdir()
        .ok_or(GitReadError::Refused("the repository is bare"))?;
    if canonical(workdir)? != root {
        return Err(GitReadError::Refused(
            "the worktree is not the one asked for",
        ));
    }
    let git_dir = canonical(repository.git_dir())?;
    let common_dir = canonical(repository.common_dir())?;
    inside(&git_dir, boundary)?;
    inside(&common_dir, boundary)?;
    match layout {
        Layout::Plain => {
            if git_dir != canonical(&root.join(".git"))? || common_dir != git_dir {
                return Err(GitReadError::Refused(
                    "the Git folder is not <worktree>/.git",
                ));
            }
        }
        Layout::Linked => {
            let in_worktrees = git_dir
                .parent()
                .filter(|parent| parent.file_name().is_some_and(|name| name == "worktrees"));
            let is_dot_git = common_dir.file_name().is_some_and(|name| name == ".git");
            let linked = in_worktrees.and_then(Path::parent) == Some(common_dir.as_path());
            if !(linked && is_dot_git) {
                return Err(GitReadError::Refused(
                    "the linked worktree is not <common>/.git/worktrees/<id>",
                ));
            }
        }
    }
    refuse_links(&git_dir, &PLAIN_ENTRIES)?;
    refuse_links(&common_dir, &COMMON_ENTRIES)?;
    // `objects/info/alternates` would make `gix` read objects from other
    // object folders, which can lie anywhere. `gix` has no switch to turn
    // alternates off, so the file is refused.
    match fs::symlink_metadata(common_dir.join("objects/info/alternates")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(GitReadError::Unreadable(
                "the object folder cannot be checked",
            ));
        }
        Ok(_) => {
            return Err(GitReadError::Refused(
                "the repository uses alternate objects",
            ));
        }
    }
    inside(&canonical(&common_dir.join("objects"))?, boundary)?;
    Ok(common_dir)
}

/// Refuse a link at any of `names` below `folder`. A missing entry is fine.
fn refuse_links(folder: &Path, names: &[&str]) -> Result<(), GitReadError> {
    for name in names {
        match fs::symlink_metadata(folder.join(name)) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(GitReadError::Refused("a Git entry is a link"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(GitReadError::Unreadable("a Git entry cannot be checked")),
        }
    }
    Ok(())
}

/// Whether `path` is a safe repository-relative path that names no parent,
/// current, or empty component and cannot leave the worktree when joined to
/// it.
pub(super) fn is_safe_relative(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains(['\0', '\\']) {
        return false;
    }
    #[cfg(windows)]
    if path.contains(':') {
        return false;
    }
    path.split('/').all(|part| !matches!(part, "" | "." | ".."))
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}
