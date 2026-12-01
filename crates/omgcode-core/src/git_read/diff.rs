//! Unified diffs of the worktree, the index, and a commit.
//!
//! Content is compared as stored: no attribute, filter, textconv, or external
//! driver is applied. A side larger than [`LARGE_BYTES`] or with a NUL byte in
//! its first [`BINARY_PROBE`] bytes is reported as differing, never shown.
//!
//! Limits of the comparison:
//!
//! - The unstaged diff compares a worktree file whose blob holds no CR after
//!   converting CRLF to LF, so an empty diff does not prove that the stored
//!   bytes equal the file. The conversion does not apply to a file larger
//!   than [`READ_LIMIT`].
//! - An index entry whose recorded stat data matches its file and is not
//!   racily clean is trusted as unchanged without reading the file, as Git
//!   does.
//! - An unmerged path is listed as `* Unmerged path <name>` in both diffs and
//!   is not compared. A gitlink (submodule pointer) is compared by its id as
//!   `Subproject commit <id>` in the staged diff and in a commit diff; the
//!   unstaged diff skips it, because it would have to open the submodule. No
//!   submodule is opened and no gitlink id is looked up as an object.
//! - A worktree file that cannot be read is listed as not read, with a reason,
//!   never as changed.
//! - A path with a non-UTF-8 byte is read on Unix when its bytes are safe, and
//!   refused on Windows.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use gix::ObjectId;
use gix::diff::blob::unified_diff::{ConsumeHunk, ContextSize, DiffLineKind, HunkHeader};
use gix::diff::blob::{Algorithm, Diff, InternedInput, UnifiedDiff};
use gix::object::tree::EntryKind;

use omgcode_platform::resolve::resolve_path;

use super::layout::{is_safe_relative, open_unfollowed};
use super::output::{Output, clean, clean_line};
use super::{Context, GitReadError, GitReadRequest};

/// A side larger than this many bytes is not shown.
const LARGE_BYTES: u64 = 1024 * 1024;
/// A NUL byte in this many leading bytes marks content as binary.
const BINARY_PROBE: usize = 8000;
/// The largest worktree file read to find out whether it changed.
pub(super) const READ_LIMIT: u64 = 16 * 1024 * 1024;
/// The most files one diff lists.
const MAX_FILES: usize = 1000;
/// The most entries one tree or the index contributes.
const MAX_ENTRIES: usize = 200_000;
/// The most trees one flattening reads.
pub(super) const MAX_TREES: usize = 100_000;
/// The deepest tree nesting followed.
pub(super) const MAX_DEPTH: usize = 256;

/// A tree or index entry that names a blob.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stored {
    id: ObjectId,
    kind: EntryKind,
    /// The index entry's stat data, kept only when the entry is not racily
    /// clean. It is not part of the identity.
    stat: Option<gix::index::entry::Stat>,
}

impl PartialEq for Stored {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.kind == other.kind
    }
}

impl Eq for Stored {}

type Entries = BTreeMap<Vec<u8>, Stored>;

/// The index entries a diff compares, and the paths the index holds unmerged.
struct IndexView {
    /// The stage 0 entries that match the filter.
    entries: Entries,
    /// The paths that match the filter and have an entry at a stage above 0.
    unmerged: BTreeSet<Vec<u8>>,
}

/// One side of a changed file.
enum Side {
    Stored(Stored),
    /// A worktree file: its kind, and its bytes unless it is too large.
    Worktree {
        kind: EntryKind,
        bytes: Option<Vec<u8>>,
    },
}

/// A repository-relative path filter: one exact path or a directory prefix.
pub(super) struct PathFilter(Option<Vec<u8>>);

impl PathFilter {
    pub(super) fn new(path: Option<&str>) -> Self {
        Self(path.map(|text| text.strip_suffix('/').unwrap_or(text).as_bytes().to_vec()))
    }

    fn matches(&self, path: &[u8]) -> bool {
        self.0
            .as_ref()
            .is_none_or(|filter| path == filter.as_slice() || is_below(path, filter))
    }

    /// Whether the folder `dir` can hold a path that matches.
    fn may_contain(&self, dir: &[u8]) -> bool {
        self.0.as_ref().is_none_or(|filter| {
            dir == filter.as_slice() || is_below(filter, dir) || is_below(dir, filter)
        })
    }
}

/// Whether `path` lies below the folder `folder`.
fn is_below(path: &[u8], folder: &[u8]) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.first() == Some(&b'/'))
}

/// `diff` for a request: worktree against index, or index against `HEAD`.
///
/// The staged diff compares every stage 0 entry, including a gitlink and a
/// sparse-checkout (`SKIP_WORKTREE`) entry. The unstaged diff skips both: a
/// sparse path has no worktree file, and a gitlink would need the submodule
/// opened, which this reader never does. An unmerged path is listed in both
/// and excluded from the comparison.
pub(super) fn working_or_staged(
    context: &Context<'_>,
    request: &GitReadRequest,
    out: &mut Output,
) -> Result<(), GitReadError> {
    let filter = PathFilter::new(request.path.as_deref());
    let view = index_entries(context, &filter, !request.staged)?;
    if request.staged {
        let mut head = match head_tree(context)? {
            Some(tree) => flatten_tree(context, tree, &filter)?,
            None => Entries::new(),
        };
        for path in &view.unmerged {
            head.remove(path);
        }
        return diff_entries(context, &head, &view.entries, &view.unmerged, out);
    }
    let keys: BTreeSet<&Vec<u8>> = view.entries.keys().chain(view.unmerged.iter()).collect();
    let mut files = 0usize;
    for path in keys {
        context.check()?;
        if view.unmerged.contains(path) {
            if !begin_file(&mut files, out) || !out.push(&unmerged_line(path)) {
                break;
            }
            continue;
        }
        let Some(stored) = view.entries.get(path) else {
            continue;
        };
        let Some(side) = worktree_side(context, path, *stored)? else {
            continue;
        };
        if !begin_file(&mut files, out) {
            break;
        }
        let new = match side {
            Worktree::Missing => None,
            Worktree::Present(side) => Some(side),
            Worktree::NotRead(reason) => {
                let name = clean_line(path);
                let text = format!(
                    "diff --git a/{name} b/{name}\nWorktree file {name} was not read: {reason}\n"
                );
                if !out.push(&text) {
                    break;
                }
                continue;
            }
        };
        if !render(context, out, path, Some(Side::Stored(*stored)), new)? {
            break;
        }
    }
    Ok(())
}

/// The line that stands for an unmerged path.
fn unmerged_line(path: &[u8]) -> String {
    format!("* Unmerged path {}\n", clean_line(path))
}

/// The diff of a commit's tree against its first parent's tree, which is
/// empty for a root commit.
pub(super) fn commit_diff(
    context: &Context<'_>,
    commit: &gix::Commit<'_>,
    path: Option<&str>,
    out: &mut Output,
) -> Result<(), GitReadError> {
    let filter = PathFilter::new(path);
    let tree = commit
        .tree_id()
        .map_err(|_| GitReadError::Unreadable("a commit tree cannot be read"))?
        .detach();
    let new = flatten_tree(context, tree, &filter)?;
    let old = match commit.parent_ids().next() {
        Some(parent) => {
            let parent = parent
                .object()
                .and_then(|object| object.peel_to_commit())
                .map_err(|_| GitReadError::Unreadable("a parent commit cannot be read"))?;
            let tree = parent
                .tree_id()
                .map_err(|_| GitReadError::Unreadable("a commit tree cannot be read"))?
                .detach();
            flatten_tree(context, tree, &filter)?
        }
        None => Entries::new(),
    };
    diff_entries(context, &old, &new, &BTreeSet::new(), out)
}

/// Count one more listed file. Returns `false` when the file limit is hit.
fn begin_file(files: &mut usize, out: &mut Output) -> bool {
    if *files >= MAX_FILES {
        out.mark_truncated();
        return false;
    }
    *files = files.saturating_add(1);
    true
}

fn head_tree(context: &Context<'_>) -> Result<Option<ObjectId>, GitReadError> {
    match context.repository.head_commit() {
        Ok(commit) => commit
            .tree_id()
            .map(|id| Some(id.detach()))
            .map_err(|_| GitReadError::Unreadable("the HEAD tree cannot be read")),
        Err(_) => match context.repository.head() {
            Ok(head) if head.is_unborn() => Ok(None),
            _ => Err(GitReadError::Unreadable("HEAD cannot be read")),
        },
    }
}

/// The index entries that match `filter`: the blob, executable, and link
/// entries at stage 0, and the paths with an entry at a higher stage.
///
/// With `for_worktree` the caller will read the worktree files, so a path that
/// could leave the worktree is refused, and a `SKIP_WORKTREE` entry and a
/// gitlink are left out. Without it a gitlink is kept and so is a
/// `SKIP_WORKTREE` entry, because the index still records it.
fn index_entries(
    context: &Context<'_>,
    filter: &PathFilter,
    for_worktree: bool,
) -> Result<IndexView, GitReadError> {
    let index = context
        .repository
        .index_or_empty()
        .map_err(|_| GitReadError::Unreadable("the index cannot be read"))?;
    let mut entries = Entries::new();
    let mut unmerged = BTreeSet::new();
    for entry in index.entries() {
        context.check()?;
        let path: &[u8] = entry.path(&index);
        if entry.flags.stage_raw() != 0 {
            if filter.matches(path) {
                if entries.len().saturating_add(unmerged.len()) >= MAX_ENTRIES {
                    return Err(GitReadError::Unreadable("the index is too large"));
                }
                unmerged.insert(path.to_vec());
            }
            continue;
        }
        if for_worktree
            && entry
                .flags
                .contains(gix::index::entry::Flags::SKIP_WORKTREE)
        {
            continue;
        }
        let Some(kind) = entry.mode.to_tree_entry_mode().map(|mode| mode.kind()) else {
            continue;
        };
        let wanted = match kind {
            EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => true,
            EntryKind::Commit => !for_worktree,
            EntryKind::Tree => false,
        };
        if !wanted || !filter.matches(path) {
            continue;
        }
        if for_worktree && !is_safe_path(path) {
            return Err(GitReadError::Refused("the index names an unsafe path"));
        }
        if entries.len() >= MAX_ENTRIES {
            return Err(GitReadError::Unreadable("the index is too large"));
        }
        let options = gix::index::entry::stat::Options::default();
        let stat = (!entry.stat.is_racy(index.timestamp(), options)).then_some(entry.stat);
        entries.insert(
            path.to_vec(),
            Stored {
                id: entry.id,
                kind,
                stat,
            },
        );
    }
    Ok(IndexView { entries, unmerged })
}

/// Whether a repository path is safe to join onto the worktree folder: the
/// same rules as [`is_safe_relative`], applied to bytes when the path is not
/// UTF-8. On Windows a path that is not UTF-8 is not safe.
fn is_safe_path(path: &[u8]) -> bool {
    if let Ok(text) = std::str::from_utf8(path) {
        return is_safe_relative(text);
    }
    #[cfg(unix)]
    {
        !path.is_empty()
            && !path.starts_with(b"/")
            && !path.iter().any(|byte| matches!(byte, 0 | b'\\'))
            && path
                .split(|byte| *byte == b'/')
                .all(|part| !matches!(part, b"" | b"." | b".."))
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// The native path of a repository path that passed [`is_safe_path`], or
/// `None` when this system cannot represent it.
fn native_path(path: &[u8]) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(path)))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(path).ok().map(PathBuf::from)
    }
}

/// Count one more tree scheduled for reading. The root counts as the first.
pub(super) fn count_tree(trees: &mut usize) -> Result<(), GitReadError> {
    if *trees >= MAX_TREES {
        return Err(GitReadError::Unreadable("the tree is too large"));
    }
    *trees = trees.saturating_add(1);
    Ok(())
}

/// The blob, executable, link, and gitlink entries below `tree` that match
/// `filter`, reading only the trees that can hold one. A gitlink is kept as
/// its recorded id and is never looked up.
fn flatten_tree(
    context: &Context<'_>,
    tree: ObjectId,
    filter: &PathFilter,
) -> Result<Entries, GitReadError> {
    let unreadable = GitReadError::Unreadable("a tree cannot be read");
    let mut entries = Entries::new();
    let mut stack = vec![(tree, Vec::<u8>::new(), 0usize)];
    let mut trees = 1usize;
    while let Some((id, prefix, depth)) = stack.pop() {
        context.check()?;
        let object = context
            .repository
            .find_object(id)
            .and_then(|object| object.try_into_tree())
            .map_err(|_| unreadable)?;
        for entry in object.iter() {
            let entry = entry.map_err(|_| unreadable)?;
            let mut path = prefix.clone();
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend_from_slice(entry.filename());
            let kind = entry.mode().kind();
            match kind {
                EntryKind::Tree => {
                    if filter.may_contain(&path) {
                        if depth >= MAX_DEPTH {
                            return Err(GitReadError::Unreadable("the tree is too deep"));
                        }
                        count_tree(&mut trees)?;
                        stack.push((entry.oid().to_owned(), path, depth.saturating_add(1)));
                    }
                }
                _ => {
                    if filter.matches(&path) {
                        if entries.len() >= MAX_ENTRIES {
                            return Err(GitReadError::Unreadable("the tree is too large"));
                        }
                        entries.insert(
                            path,
                            Stored {
                                id: entry.oid().to_owned(),
                                kind,
                                stat: None,
                            },
                        );
                    }
                }
            }
        }
    }
    Ok(entries)
}

/// Render the differences between two sorted entry sets, and list each path
/// in `unmerged` as unmerged. The caller removes those paths from both sets.
fn diff_entries(
    context: &Context<'_>,
    old: &Entries,
    new: &Entries,
    unmerged: &BTreeSet<Vec<u8>>,
    out: &mut Output,
) -> Result<(), GitReadError> {
    let keys: BTreeSet<&Vec<u8>> = old
        .keys()
        .chain(new.keys())
        .chain(unmerged.iter())
        .collect();
    let mut files = 0usize;
    for key in keys {
        context.check()?;
        if unmerged.contains(key) {
            if !begin_file(&mut files, out) || !out.push(&unmerged_line(key)) {
                break;
            }
            continue;
        }
        let (before, after) = (old.get(key), new.get(key));
        if before == after {
            continue;
        }
        if !begin_file(&mut files, out) {
            break;
        }
        if !render(
            context,
            out,
            key,
            before.map(|stored| Side::Stored(*stored)),
            after.map(|stored| Side::Stored(*stored)),
        )? {
            break;
        }
    }
    Ok(())
}

/// The state of an index entry's worktree file.
enum Worktree {
    Missing,
    Present(Side),
    /// The file could not be read, for the reason given. It is not a change.
    NotRead(&'static str),
}

/// The bytes hashed per step of a file too large to read.
const HASH_CHUNK: usize = 64 * 1024;

/// The kind a regular worktree file has: the stored kind, or a plain blob
/// when the index entry is a link. The execute bit is not read, so a change
/// of only that bit is not reported: the reader cannot see `core.fileMode`,
/// and a file system that records no such bit, such as a Windows folder
/// mounted in WSL, would otherwise show every file as changed (ADR-0133).
fn regular_file_kind(stored: EntryKind) -> EntryKind {
    match stored {
        EntryKind::Link => EntryKind::Blob,
        other => other,
    }
}

/// Whether a worktree side with `id` and `kind` is the stored entry. A plain
/// file that holds a link's stored target text is the link, as a checkout
/// with `core.symlinks` off writes it; the reader cannot see that setting.
fn is_stored(stored: Stored, id: ObjectId, kind: EntryKind) -> bool {
    id == stored.id
        && (kind == stored.kind || (stored.kind == EntryKind::Link && kind == EntryKind::Blob))
}

/// The Git blob id of a file of `length` bytes, hashed in chunks of
/// [`HASH_CHUNK`] with a check for an interrupt between them. The inner error
/// is the reason the file was not read.
fn hash_large_file(
    context: &Context<'_>,
    file: fs::File,
    length: u64,
) -> Result<Result<ObjectId, &'static str>, GitReadError> {
    let mut hasher = gix::hash::hasher(context.repository.object_hash());
    hasher.update(&gix::objs::encode::loose_header(
        gix::object::Kind::Blob,
        length,
    ));
    let mut reader = file.take(length);
    let mut buffer = vec![0u8; HASH_CHUNK];
    let mut total = 0u64;
    loop {
        context.check()?;
        let count = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(Err("it cannot be read")),
        };
        let Some(chunk) = buffer.get(..count) else {
            return Ok(Err("it cannot be read"));
        };
        hasher.update(chunk);
        total = total.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
    }
    if total != length {
        return Ok(Err("it changed while it was read"));
    }
    hasher
        .try_finalize()
        .map(Ok)
        .map_err(|_| GitReadError::Unreadable("a file cannot be hashed"))
}

/// Compare an index entry with its worktree file. `None` means unchanged.
///
/// A link is never followed: a symbolic link is compared by its target text.
/// A regular file is read only when its resolved path stays inside the
/// worktree, through one handle opened without following a link at the path
/// and checked to be a regular file.
/// A folder above the file that is swapped for a link between the canonical
/// check and the open is not detected: closing that would need opens relative
/// to each checked folder. The worker's sandbox bounds what such a swap can
/// reach (ADR-0133). A file that cannot be read is [`Worktree::NotRead`], never a
/// change.
///
/// An entry whose stat data matches the file, and is not racily clean, is
/// unchanged without a read, before its path is resolved, so a clean tree
/// costs one metadata read per file; nothing is opened for it. A file larger than [`READ_LIMIT`] is unchanged
/// when it has the blob's size and its hash is the blob's id; it is hashed in
/// chunks, and no line-ending conversion applies to it.
fn worktree_side(
    context: &Context<'_>,
    path: &[u8],
    stored: Stored,
) -> Result<Option<Worktree>, GitReadError> {
    let other = |kind| {
        Ok(Some(Worktree::Present(Side::Worktree {
            kind,
            bytes: None,
        })))
    };
    let not_read = |reason| Ok(Some(Worktree::NotRead(reason)));
    let Some(relative) = native_path(path) else {
        return not_read("its path is not valid on this system");
    };
    let full = context.worktree.join(relative);
    let metadata = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(Worktree::Missing));
        }
        Err(_) => return not_read("it cannot be read"),
    };
    let hash_kind = context.repository.object_hash();
    let (kind, mut data) = if metadata.file_type().is_symlink() {
        let Ok(target) = fs::read_link(&full) else {
            return not_read("it cannot be read");
        };
        let Ok(bytes) = gix::path::into_bstr(target).map(|text| text.as_ref().to_vec()) else {
            return not_read("its link target is not valid on this system");
        };
        (EntryKind::Link, bytes)
    } else if metadata.is_file() {
        if stat_matches(&full, stored) {
            return Ok(None);
        }
        let Ok(real) = resolve_path(&full) else {
            return not_read("it cannot be read");
        };
        if !real.starts_with(context.worktree) {
            return not_read("it resolves outside the worktree");
        }
        let kind = regular_file_kind(stored.kind);
        // The file is opened once, without following a link swapped in
        // since the checks above, and the opened handle must still be a
        // regular file; its own size is used from here on.
        let Ok(file) = open_unfollowed(&full) else {
            return not_read("it cannot be read");
        };
        let Ok(metadata) = file.metadata() else {
            return not_read("it cannot be read");
        };
        if !metadata.is_file() {
            return not_read("it changed while it was read");
        }
        if metadata.len() > READ_LIMIT {
            let same_size = context
                .repository
                .find_header(stored.id)
                .is_ok_and(|header| header.size() == metadata.len());
            if !same_size {
                return other(kind);
            }
            let id = match hash_large_file(context, file, metadata.len())? {
                Ok(id) => id,
                Err(reason) => return not_read(reason),
            };
            return if is_stored(stored, id, kind) {
                Ok(None)
            } else {
                other(kind)
            };
        }
        let mut bytes = Vec::new();
        if file
            .take(READ_LIMIT.saturating_add(1))
            .read_to_end(&mut bytes)
            .is_err()
        {
            return not_read("it cannot be read");
        }
        (kind, bytes)
    } else {
        return not_read("it is not a file or link");
    };
    let id = gix::objs::compute_hash(hash_kind, gix::object::Kind::Blob, &data)
        .map_err(|_| GitReadError::Unreadable("a file cannot be hashed"))?;
    if is_stored(stored, id, kind) {
        return Ok(None);
    }
    // A checkout that converts line endings stores LF in the blob and CRLF in
    // the file. The conversion is done here, in process, only when the blob
    // itself holds no CR, so no configuration or attribute is read.
    if kind != EntryKind::Link && has_crlf(&data) && !blob_has_cr(context, stored.id) {
        let converted = crlf_to_lf(&data);
        let id = gix::objs::compute_hash(hash_kind, gix::object::Kind::Blob, &converted)
            .map_err(|_| GitReadError::Unreadable("a file cannot be hashed"))?;
        if is_stored(stored, id, kind) {
            return Ok(None);
        }
        data = converted;
    }
    let shown = u64::try_from(data.len()).is_ok_and(|length| length <= LARGE_BYTES);
    Ok(Some(Worktree::Present(Side::Worktree {
        kind,
        bytes: shown.then_some(data),
    })))
}

/// Whether the index entry's recorded stat data matches the file, and the
/// entry is not racily clean, so the file is unchanged without being read.
/// Any doubt is a mismatch, and the caller then hashes the file.
fn stat_matches(full: &Path, stored: Stored) -> bool {
    let Some(recorded) = stored.stat else {
        return false;
    };
    let Ok(metadata) = gix::index::fs::Metadata::from_path_no_follow(full) else {
        return false;
    };
    gix::index::entry::Stat::from_fs(&metadata)
        .is_ok_and(|actual| recorded.matches(&actual, gix::index::entry::stat::Options::default()))
}

fn has_crlf(data: &[u8]) -> bool {
    data.windows(2).any(|pair| pair == b"\r\n")
}

fn crlf_to_lf(data: &[u8]) -> Vec<u8> {
    let mut converted = Vec::with_capacity(data.len());
    let mut bytes = data.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte == b'\r' && bytes.peek() == Some(&b'\n') {
            continue;
        }
        converted.push(byte);
    }
    converted
}

/// Whether the stored blob holds a CR. A blob that is too large or cannot be
/// read counts as holding one, so nothing is converted.
fn blob_has_cr(context: &Context<'_>, id: ObjectId) -> bool {
    let Ok(header) = context.repository.find_header(id) else {
        return true;
    };
    if header.size() > READ_LIMIT {
        return true;
    }
    context
        .repository
        .find_object(id)
        .map_or(true, |object| object.data.contains(&b'\r'))
}

/// The content of one side: its mode text and its bytes, or `None` when it
/// is too large to show.
fn load(context: &Context<'_>, side: &Side) -> Result<(EntryKind, Option<Vec<u8>>), GitReadError> {
    match side {
        Side::Worktree { kind, bytes } => Ok((*kind, bytes.clone())),
        Side::Stored(stored) if stored.kind == EntryKind::Commit => {
            // A gitlink names a commit of another repository. It is shown as
            // its id and never looked up.
            let text = format!("Subproject commit {}\n", stored.id);
            Ok((stored.kind, Some(text.into_bytes())))
        }
        Side::Stored(stored) => {
            let unreadable = GitReadError::Unreadable("an object cannot be read");
            let header = context
                .repository
                .find_header(stored.id)
                .map_err(|_| unreadable)?;
            if header.size() > LARGE_BYTES {
                return Ok((stored.kind, None));
            }
            let object = context
                .repository
                .find_object(stored.id)
                .map_err(|_| unreadable)?;
            Ok((stored.kind, Some(object.detach().data)))
        }
    }
}

fn mode_text(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::BlobExecutable => "100755",
        EntryKind::Link => "120000",
        EntryKind::Tree => "040000",
        EntryKind::Commit => "160000",
        EntryKind::Blob => "100644",
    }
}

/// Write the diff of one file. Returns `false` when the output is full.
fn render(
    context: &Context<'_>,
    out: &mut Output,
    path: &[u8],
    old: Option<Side>,
    new: Option<Side>,
) -> Result<bool, GitReadError> {
    let name = clean_line(path);
    let before = old.as_ref().map(|side| load(context, side)).transpose()?;
    let after = new.as_ref().map(|side| load(context, side)).transpose()?;
    let mut head = format!("diff --git a/{name} b/{name}\n");
    match (&before, &after) {
        (None, Some((kind, _))) => head.push_str(&format!("new file mode {}\n", mode_text(*kind))),
        (Some((kind, _)), None) => {
            head.push_str(&format!("deleted file mode {}\n", mode_text(*kind)));
        }
        (Some((was, _)), Some((now, _))) if was != now => head.push_str(&format!(
            "old mode {}\nnew mode {}\n",
            mode_text(*was),
            mode_text(*now)
        )),
        _ => {}
    }
    if !out.push(&head) {
        return Ok(false);
    }
    let empty = Vec::new();
    let before_bytes = before.as_ref().map(|(_, bytes)| bytes);
    let after_bytes = after.as_ref().map(|(_, bytes)| bytes);
    let unshown = |bytes: Option<&Option<Vec<u8>>>| match bytes {
        Some(None) => true,
        Some(Some(data)) => is_binary(data),
        None => false,
    };
    if unshown(before_bytes) || unshown(after_bytes) {
        return Ok(out.push(&format!("Binary or large file {name} differs\n")));
    }
    let old_data = before_bytes.and_then(Option::as_ref).unwrap_or(&empty);
    let new_data = after_bytes.and_then(Option::as_ref).unwrap_or(&empty);
    if old_data == new_data {
        return Ok(true);
    }
    let from = if before.is_some() {
        format!("a/{name}")
    } else {
        "/dev/null".to_owned()
    };
    let to = if after.is_some() {
        format!("b/{name}")
    } else {
        "/dev/null".to_owned()
    };
    if !out.push(&format!("--- {from}\n+++ {to}\n")) {
        return Ok(false);
    }
    let input = InternedInput::new(old_data.as_slice(), new_data.as_slice());
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let writer = HunkWriter { out };
    match UnifiedDiff::new(&diff, &input, writer, ContextSize::symmetrical(3)).consume() {
        Ok(()) => Ok(true),
        // The only error the writer returns is a full output.
        Err(_) => Ok(false),
    }
}

fn is_binary(data: &[u8]) -> bool {
    data.iter().take(BINARY_PROBE).any(|byte| *byte == 0)
}

/// A hunk range as Git prints it: `start,len`, with the length left out when
/// it is 1 and the start one lower when the length is 0.
fn range(start: u32, length: u32) -> String {
    match length {
        0 => format!("{},0", start.saturating_sub(1)),
        1 => start.to_string(),
        _ => format!("{start},{length}"),
    }
}

/// Writes hunks into the bounded output and stops when it is full.
struct HunkWriter<'a> {
    out: &'a mut Output,
}

impl ConsumeHunk for HunkWriter<'_> {
    type Out = ();

    fn consume_hunk(
        &mut self,
        header: HunkHeader,
        lines: &[(DiffLineKind, &[u8])],
    ) -> std::io::Result<()> {
        let full = || std::io::Error::other("the output is full");
        let line = format!(
            "@@ -{} +{} @@\n",
            range(header.before_hunk_start, header.before_hunk_len),
            range(header.after_hunk_start, header.after_hunk_len)
        );
        if !self.out.push(&line) {
            return Err(full());
        }
        for (kind, content) in lines {
            let mut text = String::new();
            text.push(kind.to_prefix());
            text.push_str(&clean(content));
            if !content.ends_with(b"\n") {
                text.push_str("\n\\ No newline at end of file\n");
            }
            if !self.out.push(&text) {
                return Err(full());
            }
        }
        Ok(())
    }

    fn finish(self) -> Self::Out {}
}
