//! Unified diffs of the worktree, the index, and a commit.
//!
//! Content is compared as stored: no attribute, filter, textconv, or external
//! driver is applied. A side larger than [`LARGE_BYTES`] or with a NUL byte in
//! its first [`BINARY_PROBE`] bytes is reported as differing, never shown.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;

use gix::ObjectId;
use gix::diff::blob::unified_diff::{ConsumeHunk, ContextSize, DiffLineKind, HunkHeader};
use gix::diff::blob::{Algorithm, Diff, InternedInput, UnifiedDiff};
use gix::object::tree::EntryKind;

use super::layout::is_safe_relative;
use super::output::{Output, clean, clean_line};
use super::{Context, GitReadError, GitReadRequest};

/// A side larger than this many bytes is not shown.
const LARGE_BYTES: u64 = 1024 * 1024;
/// A NUL byte in this many leading bytes marks content as binary.
const BINARY_PROBE: usize = 8000;
/// The largest worktree file read to find out whether it changed.
const READ_LIMIT: u64 = 16 * 1024 * 1024;
/// The most files one diff lists.
const MAX_FILES: usize = 1000;
/// The most entries one tree or the index contributes.
const MAX_ENTRIES: usize = 200_000;
/// The most trees one flattening reads.
const MAX_TREES: usize = 100_000;
/// The deepest tree nesting followed.
const MAX_DEPTH: usize = 256;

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
pub(super) fn working_or_staged(
    context: &Context<'_>,
    request: &GitReadRequest,
    out: &mut Output,
) -> Result<(), GitReadError> {
    let filter = PathFilter::new(request.path.as_deref());
    let index = index_entries(context, &filter, !request.staged)?;
    if request.staged {
        let head = match head_tree(context)? {
            Some(tree) => flatten_tree(context, tree, &filter)?,
            None => Entries::new(),
        };
        return diff_entries(context, &head, &index, out);
    }
    let mut files = 0usize;
    for (path, stored) in &index {
        context.check()?;
        let Some(side) = worktree_side(context, path, *stored)? else {
            continue;
        };
        if !begin_file(&mut files, out) {
            break;
        }
        let new = match side {
            Worktree::Missing => None,
            Worktree::Present(side) => Some(side),
        };
        if !render(context, out, path, Some(Side::Stored(*stored)), new)? {
            break;
        }
    }
    Ok(())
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
    diff_entries(context, &old, &new, out)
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

/// The blob, executable, and link entries of the index at stage 0 that match
/// `filter`. With `safe_only`, a path that could leave the worktree is
/// refused, because the caller will read it.
fn index_entries(
    context: &Context<'_>,
    filter: &PathFilter,
    safe_only: bool,
) -> Result<Entries, GitReadError> {
    let index = context
        .repository
        .index_or_empty()
        .map_err(|_| GitReadError::Unreadable("the index cannot be read"))?;
    let mut entries = Entries::new();
    for entry in index.entries() {
        context.check()?;
        if entry.flags.stage_raw() != 0
            || entry
                .flags
                .contains(gix::index::entry::Flags::SKIP_WORKTREE)
        {
            continue;
        }
        let Some(kind) = entry.mode.to_tree_entry_mode().map(|mode| mode.kind()) else {
            continue;
        };
        if !matches!(
            kind,
            EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link
        ) {
            continue;
        }
        let path: &[u8] = entry.path(&index);
        if !filter.matches(path) {
            continue;
        }
        if safe_only && !std::str::from_utf8(path).is_ok_and(is_safe_relative) {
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
    Ok(entries)
}

/// The blob, executable, and link entries below `tree` that match `filter`,
/// reading only the trees that can hold one.
fn flatten_tree(
    context: &Context<'_>,
    tree: ObjectId,
    filter: &PathFilter,
) -> Result<Entries, GitReadError> {
    let unreadable = GitReadError::Unreadable("a tree cannot be read");
    let mut entries = Entries::new();
    let mut stack = vec![(tree, Vec::<u8>::new(), 0usize)];
    let mut trees = 0usize;
    while let Some((id, prefix, depth)) = stack.pop() {
        context.check()?;
        trees = trees.saturating_add(1);
        if trees > MAX_TREES {
            return Err(GitReadError::Unreadable("the tree is too large"));
        }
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
                    if depth < MAX_DEPTH && filter.may_contain(&path) {
                        stack.push((entry.oid().to_owned(), path, depth.saturating_add(1)));
                    }
                }
                EntryKind::Commit => {}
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

/// Render the differences between two sorted entry sets.
fn diff_entries(
    context: &Context<'_>,
    old: &Entries,
    new: &Entries,
    out: &mut Output,
) -> Result<(), GitReadError> {
    let keys: BTreeSet<&Vec<u8>> = old.keys().chain(new.keys()).collect();
    let mut files = 0usize;
    for key in keys {
        context.check()?;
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
}

/// Compare an index entry with its worktree file. `None` means unchanged.
///
/// A link is never followed: a symbolic link is compared by its target text.
/// A regular file is read only when its resolved path stays inside the
/// worktree.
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
    let Some(relative) = std::str::from_utf8(path).ok().map(Path::new) else {
        return other(stored.kind);
    };
    let full = context.worktree.join(relative);
    let metadata = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(Worktree::Missing));
        }
        Err(_) => return other(stored.kind),
    };
    let hash_kind = context.repository.object_hash();
    let (kind, mut data) = if metadata.file_type().is_symlink() {
        let Ok(target) = fs::read_link(&full) else {
            return other(EntryKind::Link);
        };
        let Ok(bytes) = gix::path::into_bstr(target).map(|text| text.as_ref().to_vec()) else {
            return other(EntryKind::Link);
        };
        (EntryKind::Link, bytes)
    } else if metadata.is_file() {
        let inside = fs::canonicalize(&full).is_ok_and(|real| real.starts_with(context.worktree));
        if !inside {
            return other(stored.kind);
        }
        let kind = if stored.kind == EntryKind::Link {
            EntryKind::Blob
        } else {
            stored.kind
        };
        if stat_matches(&full, stored) {
            return Ok(None);
        }
        if metadata.len() > READ_LIMIT {
            // Too large to hash: it differs only if its size differs.
            let same_size = context
                .repository
                .find_header(stored.id)
                .is_ok_and(|header| header.size() == metadata.len());
            return if same_size { Ok(None) } else { other(kind) };
        }
        let Ok(file) = fs::File::open(&full) else {
            return other(kind);
        };
        let mut bytes = Vec::new();
        if file
            .take(READ_LIMIT.saturating_add(1))
            .read_to_end(&mut bytes)
            .is_err()
        {
            return other(kind);
        }
        (kind, bytes)
    } else {
        return other(stored.kind);
    };
    let id = gix::objs::compute_hash(hash_kind, gix::object::Kind::Blob, &data)
        .map_err(|_| GitReadError::Unreadable("a file cannot be hashed"))?;
    if id == stored.id && kind == stored.kind {
        return Ok(None);
    }
    // A checkout that converts line endings stores LF in the blob and CRLF in
    // the file. The conversion is done here, in process, only when the blob
    // itself holds no CR, so no configuration or attribute is read.
    if kind != EntryKind::Link && has_crlf(&data) && !blob_has_cr(context, stored.id) {
        let converted = crlf_to_lf(&data);
        let id = gix::objs::compute_hash(hash_kind, gix::object::Kind::Blob, &converted)
            .map_err(|_| GitReadError::Unreadable("a file cannot be hashed"))?;
        if id == stored.id && kind == stored.kind {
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
