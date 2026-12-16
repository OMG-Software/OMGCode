//! Open one repository and prove that everything it reads lies inside a
//! boundary folder.
//!
//! Two layouts are accepted: a plain `<worktree>/.git` folder, and a linked
//! worktree whose `.git` file names `<common>/worktrees/<id>`, where
//! `<common>` is a `.git` folder inside the boundary, or is exactly the
//! boundary's recorded common folder: the parent repository's `.git` of a
//! worktree workspace (ADR-0164). Anything else is refused. The checks run twice: on the pointer files before `gix` follows
//! them, and on what `gix` resolved after it opened.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use omgcode_platform::resolve::resolve_path;

use crate::git_open::open_options;

use super::GitReadError;

/// The most bytes read from a pointer file (`.git`, `commondir`).
const POINTER_LIMIT: u64 = 4096;

/// The largest `config` or `config.worktree` a repository may have. `gix`
/// reads each whole while it opens, so the sizes are checked before the open.
pub(crate) const CONFIG_LIMIT: u64 = 1024 * 1024;

/// Entries of the Git folder that must not be links, so no read leaves the
/// boundary through them. `gix` reads `config.worktree` whole while it opens
/// when `extensions.worktreeConfig` is set, so a link there would also escape
/// the size check.
const PLAIN_ENTRIES: [&str; 3] = ["HEAD", "index", "config.worktree"];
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

/// The folders a repository may be read from: `folder`, which holds the
/// worktree, and for a worktree workspace the parent repository's `.git`
/// folder, which may lie outside it (ADR-0164).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds<'a> {
    /// The boundary folder.
    pub(crate) folder: &'a Path,
    /// A common folder outside `folder` that a linked worktree may name.
    pub(crate) common: Option<&'a Path>,
}

impl<'a> Bounds<'a> {
    /// Only `folder`.
    pub(crate) const fn folder(folder: &'a Path) -> Self {
        Self {
            folder,
            common: None,
        }
    }
}

/// [`Bounds`] with every path resolved.
struct Resolved {
    folder: PathBuf,
    common: Option<PathBuf>,
}

impl Resolved {
    fn new(bounds: Bounds<'_>) -> Result<Self, GitReadError> {
        Ok(Self {
            folder: canonical(bounds.folder)?,
            common: bounds.common.map(canonical).transpose()?,
        })
    }

    /// Whether a Git folder or an object folder may lie at `path`: inside the
    /// boundary folder, or inside the recorded common folder.
    fn holds(&self, path: &Path) -> bool {
        path.starts_with(&self.folder)
            || self
                .common
                .as_ref()
                .is_some_and(|common| path.starts_with(common))
    }

    /// Whether a common folder may be `path`: inside the boundary folder, or
    /// exactly the recorded common folder.
    fn holds_common(&self, path: &Path) -> bool {
        path.starts_with(&self.folder) || self.common.as_deref() == Some(path)
    }
}

/// A repository opened with the isolated options, and its proven layout.
pub(crate) struct Contained {
    pub(crate) repository: gix::Repository,
    /// The canonical worktree folder.
    pub(crate) root: PathBuf,
    /// The canonical common folder, which holds the refs, objects, and the
    /// `worktrees` folder.
    pub(crate) common_dir: PathBuf,
    /// The canonical Git folder: the common folder for a plain layout, and
    /// `<common>/worktrees/<id>` for a linked worktree.
    pub(crate) git_dir: PathBuf,
}

/// Open exactly `worktree`, with no search of parent folders, and prove that
/// everything it reads lies within `bounds`.
///
/// # Errors
///
/// [`GitReadError::NotRepository`] when `worktree` has no `.git` entry,
/// [`GitReadError::Refused`] for any layout or link that could read outside
/// `bounds`, and [`GitReadError::Unreadable`] when a path cannot be resolved
/// or the repository cannot be opened.
pub(crate) fn open_contained_in(
    worktree: &Path,
    bounds: Bounds<'_>,
) -> Result<Contained, GitReadError> {
    open_contained_with_in(worktree, bounds, open_options())
}

/// [`open_contained_in`] with caller-built open options. The options must
/// keep the section filter of [`open_options`]; the Git write engine adds
/// configuration overrides to them and nothing else.
pub(crate) fn open_contained_with_in(
    worktree: &Path,
    bounds: Bounds<'_>,
    options: gix::open::Options,
) -> Result<Contained, GitReadError> {
    let boundary = Resolved::new(bounds)?;
    let root = canonical(worktree)?;
    if !root.starts_with(&boundary.folder) {
        return Err(GitReadError::Refused(
            "the worktree is outside the boundary",
        ));
    }
    let (layout, git_dir, common) = classify(&root, &boundary)?;
    if oversized_config(&git_dir, &common)? {
        return Err(GitReadError::Refused(
            "a Git configuration file is too large",
        ));
    }
    let repository = gix::open_opts(&root, options)
        .map_err(|_| GitReadError::Unreadable("the repository cannot be opened"))?;
    let (common_dir, git_dir) = verify(&repository, &root, &boundary, layout)?;
    Ok(Contained {
        repository,
        root,
        common_dir,
        git_dir,
    })
}

/// The folders a Git write needs writable: the Git folder and the common
/// folder (the same folder for a plain layout), after the layout checks that
/// an open makes on the pointer files. Each lies inside `boundary`.
///
/// The host calls this to build a sandbox, so it reads only the `.git`
/// pointer file and `commondir`, each at most 4 KiB and never through a link.
pub(crate) fn writable_folders(
    worktree: &Path,
    boundary: &Path,
) -> Result<Vec<PathBuf>, GitReadError> {
    writable_folders_in(worktree, Bounds::folder(boundary))
}

/// [`writable_folders`] within `bounds`. For a worktree workspace the common
/// folder is the recorded one outside the boundary folder.
pub(crate) fn writable_folders_in(
    worktree: &Path,
    bounds: Bounds<'_>,
) -> Result<Vec<PathBuf>, GitReadError> {
    let boundary = Resolved::new(bounds)?;
    let root = canonical(worktree)?;
    if !root.starts_with(&boundary.folder) {
        return Err(GitReadError::Refused(
            "the worktree is outside the boundary",
        ));
    }
    let (_, git_dir, common) = classify(&root, &boundary)?;
    let mut folders = vec![git_dir];
    if !folders.contains(&common) {
        folders.push(common);
    }
    Ok(folders)
}

/// Whether the repository at `worktree` has a `config` or `config.worktree`
/// larger than [`CONFIG_LIMIT`], after the layout checks on the pointer
/// files. The write engine asks first, so its refusal names the size.
#[cfg(test)]
pub(crate) fn config_oversized(worktree: &Path, boundary: &Path) -> Result<bool, GitReadError> {
    config_oversized_in(worktree, Bounds::folder(boundary))
}

/// [`config_oversized`] within `bounds`.
pub(crate) fn config_oversized_in(
    worktree: &Path,
    bounds: Bounds<'_>,
) -> Result<bool, GitReadError> {
    let boundary = Resolved::new(bounds)?;
    let root = canonical(worktree)?;
    if !root.starts_with(&boundary.folder) {
        return Err(GitReadError::Refused(
            "the worktree is outside the boundary",
        ));
    }
    let (_, git_dir, common) = classify(&root, &boundary)?;
    oversized_config(&git_dir, &common)
}

/// Whether `config` in the common folder or `config.worktree` in the Git
/// folder is larger than [`CONFIG_LIMIT`]. A missing file is fine. An entry
/// that is not a regular file (a FIFO, socket, device, or link) is refused
/// before its size is read. The size is the entry's own.
fn oversized_config(git_dir: &Path, common: &Path) -> Result<bool, GitReadError> {
    for path in [common.join("config"), git_dir.join("config.worktree")] {
        match fs::symlink_metadata(&path) {
            // A FIFO, socket, device, or link has length 0 and would pass the
            // size check, and `gix` would open it (a FIFO blocks).
            Ok(metadata) if !metadata.file_type().is_file() => {
                return Err(GitReadError::Refused(
                    "a Git configuration file is not a regular file",
                ));
            }
            Ok(metadata) if metadata.len() > CONFIG_LIMIT => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(GitReadError::Unreadable(
                    "a Git configuration file cannot be checked",
                ));
            }
        }
    }
    Ok(false)
}

/// `path` with every link followed, as the layout checks compare paths.
pub(crate) fn resolved(path: &Path) -> Result<PathBuf, GitReadError> {
    canonical(path)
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
pub(crate) fn read_pointer(path: &Path) -> Result<String, GitReadError> {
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
pub(crate) fn open_unfollowed(path: &Path) -> std::io::Result<fs::File> {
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

fn inside(path: &Path, boundary: &Resolved) -> Result<(), GitReadError> {
    if boundary.holds(path) {
        Ok(())
    } else {
        Err(GitReadError::Refused(
            "the repository lies outside the boundary",
        ))
    }
}

/// Refuse a common folder that is neither inside the boundary folder nor
/// exactly the recorded common folder.
fn inside_common(path: &Path, boundary: &Resolved) -> Result<(), GitReadError> {
    if boundary.holds_common(path) {
        Ok(())
    } else {
        Err(GitReadError::Refused(
            "the repository lies outside the boundary",
        ))
    }
}

/// Decide the layout from the `.git` entry and check its pointers, without
/// opening the repository.
fn classify(root: &Path, boundary: &Resolved) -> Result<(Layout, PathBuf, PathBuf), GitReadError> {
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
        return Ok((Layout::Plain, dot_git.clone(), dot_git));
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
    inside_common(&common, boundary)?;
    // The host builds a write sandbox from these folders, so their shape is
    // checked here, before any grant, as well as after `gix` opens.
    linked_shape(&git_dir, &common)?;
    refuse_links(&git_dir, &PLAIN_ENTRIES)?;
    refuse_links(&common, &COMMON_ENTRIES)?;
    Ok((Layout::Linked, git_dir, common))
}

/// Check what `gix` resolved. Returns the canonical common folder and Git
/// folder.
fn verify(
    repository: &gix::Repository,
    root: &Path,
    boundary: &Resolved,
    layout: Layout,
) -> Result<(PathBuf, PathBuf), GitReadError> {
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
    inside_common(&common_dir, boundary)?;
    match layout {
        Layout::Plain => {
            if git_dir != canonical(&root.join(".git"))? || common_dir != git_dir {
                return Err(GitReadError::Refused(
                    "the Git folder is not <worktree>/.git",
                ));
            }
        }
        Layout::Linked => linked_shape(&git_dir, &common_dir)?,
    }
    refuse_links(&git_dir, &PLAIN_ENTRIES)?;
    refuse_links(&common_dir, &COMMON_ENTRIES)?;
    // `objects/info/alternates` would make `gix` read objects from other
    // object folders, which can lie anywhere. `gix` has no switch to turn
    // alternates off, so the file is refused unless it is an empty regular
    // file with one link, which names no folder: sandboxes such as Claude
    // Code's leave one in place to stop a write there (ADR-0165). A link, or
    // a hard link whose other name may lie outside the repository, is
    // refused even when empty. The file can change after this check, as a
    // missing one can be created; the confined worker's sandbox is the
    // boundary for that (ADR-0133).
    let alternates = common_dir.join("objects/info/alternates");
    match fs::symlink_metadata(&alternates) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(GitReadError::Unreadable(
                "the object folder cannot be checked",
            ));
        }
        Ok(metadata) if metadata.file_type().is_file() && is_empty_single_link(&alternates) => {}
        Ok(_) => {
            return Err(GitReadError::Refused(
                "the repository uses alternate objects",
            ));
        }
    }
    inside(&canonical(&common_dir.join("objects"))?, boundary)?;
    Ok((common_dir, git_dir))
}

/// Whether the file at `path`, opened without following a link, is a
/// regular, non-reparse file with exactly one link and no bytes (ADR-0165).
/// Any failure to open or inspect it counts as not empty.
fn is_empty_single_link(path: &Path) -> bool {
    open_unfollowed(path).is_ok_and(|file| {
        omgcode_platform::validate_journal_handle(&file).is_ok()
            && file.metadata().is_ok_and(|metadata| metadata.len() == 0)
    })
}

/// Require a linked worktree's Git folder to be `<common>/worktrees/<id>`
/// and its common folder to be a `.git` folder, both canonical.
fn linked_shape(git_dir: &Path, common_dir: &Path) -> Result<(), GitReadError> {
    let in_worktrees = git_dir
        .parent()
        .filter(|parent| parent.file_name().is_some_and(|name| name == "worktrees"));
    let is_dot_git = common_dir.file_name().is_some_and(|name| name == ".git");
    let linked = in_worktrees.and_then(Path::parent) == Some(common_dir);
    if linked && is_dot_git {
        Ok(())
    } else {
        Err(GitReadError::Refused(
            "the linked worktree is not <common>/.git/worktrees/<id>",
        ))
    }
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
pub(crate) fn is_safe_relative(path: &str) -> bool {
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
