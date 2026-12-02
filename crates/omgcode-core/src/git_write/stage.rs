//! Stage and unstage: write blobs, and update the index through its lock
//! file.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use gix::ObjectId;
use gix::bstr::{BStr, ByteSlice};
use gix::index::entry::{Flags, Mode, Stage, Stat};
use sha2::{Digest, Sha256};

use crate::git_read::layout::open_unfollowed;

use super::open::Opened;
use super::tree::{self, Flat, IndexEntries};
use super::{
    Applied, EntryState, Expectations, GitWriteError, MAX_STAGE_FILE_BYTES, MAX_STAGE_TOTAL_BYTES,
    Prepared, Review, StageChange, StageExpectation, StageReview, UnstageExpectation, unreadable,
};

/// The most bytes of an index file read.
const MAX_INDEX_BYTES: u64 = 256 * 1024 * 1024;

/// The index as it was read, and a digest of the file it came from.
pub(super) struct LoadedIndex {
    pub(super) file: gix::index::File,
    digest: Option<[u8; 32]>,
}

/// A digest of the index file; `None` when there is none.
fn index_digest(path: &Path) -> Result<Option<[u8; 32]>, GitWriteError> {
    let file = match open_unfollowed(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(GitWriteError::Unreadable),
    };
    if !file.metadata().map_err(unreadable)?.is_file() {
        return Err(GitWriteError::Refused);
    }
    let mut hasher = Sha256::new();
    let mut taken = file.take(MAX_INDEX_BYTES.saturating_add(1));
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut total = 0_u64;
    loop {
        let read = taken.read(&mut buffer).map_err(unreadable)?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
        if total > MAX_INDEX_BYTES {
            return Err(GitWriteError::TooLarge);
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
    }
    Ok(Some(hasher.finalize().into()))
}

/// Read the index, or an empty one when there is no file. A file that
/// changes while it is read is [`GitWriteError::Changed`]. A split or sparse
/// index is refused, because writing it back would drop what it shares.
pub(super) fn load_index(opened: &Opened) -> Result<LoadedIndex, GitWriteError> {
    let repository = opened.repository();
    let path = repository.index_path();
    let before = index_digest(&path)?;
    let file = if before.is_some() {
        repository.open_index().map_err(unreadable)?
    } else {
        gix::index::File::from_state(
            gix::index::State::new(repository.object_hash()),
            path.clone(),
        )
    };
    if index_digest(&path)? != before {
        return Err(GitWriteError::Changed);
    }
    if file.link().is_some() || file.is_sparse() {
        return Err(GitWriteError::Refused);
    }
    Ok(LoadedIndex {
        file,
        digest: before,
    })
}

/// Write the index through its lock file. Nothing waits for a held lock
/// ([`GitWriteError::Locked`]).
///
/// The lock is taken first, and the file on disk is compared with the one that
/// was read only while it is held, so no other client can publish an index
/// between the comparison and the write; a changed file is
/// [`GitWriteError::Changed`], and the lock is released with nothing
/// published. The write is that of `gix::index::File::write` (default options,
/// default sharing permissions, the lock committed after a flush), in this
/// order.
pub(super) fn write_index(loaded: LoadedIndex) -> Result<(), GitWriteError> {
    let LoadedIndex { mut file, digest } = loaded;
    let path: PathBuf = file.path().to_path_buf();
    let lock = gix::lock::File::acquire_to_update_resource(
        &path,
        gix::lock::acquire::Fail::Immediately,
        None,
        Default::default(),
    )
    .map_err(|error| classify(&error))?;
    // Dropping `lock` on an early return removes the lock file.
    if index_digest(&path)? != digest {
        return Err(GitWriteError::Changed);
    }
    // The cached tree would describe entries that no longer exist.
    file.remove_tree();
    let mut writer = std::io::BufWriter::with_capacity(64 * 1024, lock);
    file.write_to(&mut writer, gix::index::write::Options::default())
        .map_err(|error| classify(&error))?;
    let lock = writer.into_inner().map_err(|_| GitWriteError::Unreadable)?;
    lock.commit().map_err(|_| GitWriteError::Unreadable)?;
    Ok(())
}

/// A failure of a `gix` write: a held lock is [`GitWriteError::Locked`],
/// everything else [`GitWriteError::Unreadable`].
pub(super) fn classify(error: &gix::error::Error) -> GitWriteError {
    let held = error
        .downcast_any_ref::<std::io::Error>()
        .is_some_and(|io| io.kind() == std::io::ErrorKind::AlreadyExists);
    if held || error.is_retryable() {
        GitWriteError::Locked
    } else {
        GitWriteError::Unreadable
    }
}

/// What a path in the index looks like to an expectation.
fn entry_state(entries: &IndexEntries, path: &str) -> Option<EntryState> {
    entries.entries.get(path.as_bytes()).map(tree::state_of)
}

fn hex(id: ObjectId) -> String {
    id.to_string()
}

/// A worktree item ready to stage.
struct Evaluated {
    /// The entry the path will have; `None` stages its removal.
    new: Option<Flat>,
    stat: Option<Stat>,
    size: Option<u64>,
    /// The blob content to write.
    content: Vec<u8>,
}

/// What every evaluation shares.
struct Context<'a> {
    opened: &'a Opened,
    state: &'a gix::index::State,
    entries: &'a IndexEntries,
    pipeline: gix::filter::Pipeline<'a>,
    pipeline_index: gix::worktree::IndexPersistedOrInMemory,
    attributes: gix::AttributeStack<'a>,
    budget: u64,
    /// The paths of this request that were checked for aliases, in order.
    checked: Vec<String>,
}

impl<'a> Context<'a> {
    fn new(
        opened: &'a Opened,
        state: &'a gix::index::State,
        entries: &'a IndexEntries,
    ) -> Result<Self, GitWriteError> {
        let repository = opened.repository();
        let (pipeline, pipeline_index) = repository.filter_pipeline(None).map_err(unreadable)?;
        let attributes = repository
            .attributes_only(
                state,
                gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
            )
            .map_err(unreadable)?;
        Ok(Self {
            opened,
            state,
            entries,
            pipeline,
            pipeline_index,
            attributes,
            budget: MAX_STAGE_TOTAL_BYTES,
            checked: Vec::new(),
        })
    }

    /// Refuse a path whose attributes name a filter driver or a
    /// working-tree encoding.
    fn refuse_filters(&mut self, path: &str) -> Result<(), GitWriteError> {
        let mut outcome = self
            .attributes
            .selected_attribute_matches(["filter", "working-tree-encoding"]);
        let platform = self.attributes.at_path(path, None).map_err(unreadable)?;
        platform.matching_attributes(&mut outcome);
        for found in outcome.iter_selected() {
            if matches!(
                found.assignment.state,
                gix::attrs::StateRef::Set | gix::attrs::StateRef::Value(_)
            ) {
                return Err(GitWriteError::FilterUnsupported);
            }
        }
        Ok(())
    }

    /// Whether `path` is a file, link, or removal that can be staged now.
    fn evaluate(&mut self, path: &str) -> Result<Evaluated, GitWriteError> {
        let key = path.as_bytes();
        let key_str: &BStr = key.as_bstr();
        // An unmerged path is resolved with a merge tool, not here.
        for stage in [Stage::Base, Stage::Ours, Stage::Theirs] {
            if self
                .state
                .entry_index_by_path_and_stage(key_str, stage)
                .is_some()
            {
                return Err(GitWriteError::ConflictedIndex);
            }
        }
        let existing = self.entries.entries.get(key);
        if existing.is_some_and(|flat| flat.mode == Mode::COMMIT) {
            return Err(GitWriteError::PathRefused);
        }
        // A path outside a sparse checkout has no file on disk by design;
        // staging it would record its deletion. Git's own `add` refuses it.
        if self
            .state
            .entry_by_path(key_str)
            .is_some_and(|entry| entry.flags.contains(Flags::SKIP_WORKTREE))
        {
            return Err(GitWriteError::PathRefused);
        }
        let root = &self.opened.contained.root;
        let found = inspect(root, path, self.budget)?;
        match found {
            // A folder where the entry's file was: the file is gone.
            Found::Absent | Found::Directory if existing.is_some() => Ok(Evaluated {
                new: None,
                stat: None,
                size: None,
                content: Vec::new(),
            }),
            Found::Absent => {
                if existing.is_some() {
                    Ok(Evaluated {
                        new: None,
                        stat: None,
                        size: None,
                        content: Vec::new(),
                    })
                } else {
                    Err(GitWriteError::PathRefused)
                }
            }
            Found::Directory | Found::Special => Err(GitWriteError::PathRefused),
            Found::Symlink(target) => {
                if !self.opened.settings.symlinks() {
                    return Err(GitWriteError::PathRefused);
                }
                self.refuse_aliases(path)?;
                self.take_budget(u64::try_from(target.len()).unwrap_or(u64::MAX))?;
                let id = blob_id(self.opened.repository(), &target)?;
                Ok(Evaluated {
                    new: Some(Flat {
                        mode: Mode::SYMLINK,
                        id,
                    }),
                    stat: stat_of_link(root, path),
                    size: Some(u64::try_from(target.len()).unwrap_or(u64::MAX)),
                    content: target,
                })
            }
            Found::File(file) => {
                let WorktreeFile {
                    bytes,
                    metadata,
                    stat,
                } = *file;
                self.refuse_aliases(path)?;
                let size_before = bytes.len();
                // Without `core.symlinks` a link is checked out as a plain
                // file holding its target. The entry stays a link, and the
                // bytes are its target, never converted or filtered.
                if existing.is_some_and(|flat| flat.mode == Mode::SYMLINK)
                    && !self.opened.settings.symlinks()
                {
                    self.take_budget(u64::try_from(size_before).unwrap_or(u64::MAX))?;
                    let id = blob_id(self.opened.repository(), &bytes)?;
                    return Ok(Evaluated {
                        new: Some(Flat {
                            mode: Mode::SYMLINK,
                            id,
                        }),
                        stat,
                        size: Some(u64::try_from(bytes.len()).unwrap_or(u64::MAX)),
                        content: bytes,
                    });
                }
                self.refuse_filters(path)?;
                self.take_budget(u64::try_from(size_before).unwrap_or(u64::MAX))?;
                let content = self.convert(path, bytes)?;
                if u64::try_from(content.len()).map_or(true, |size| size > MAX_STAGE_FILE_BYTES) {
                    return Err(GitWriteError::TooLarge);
                }
                let id = blob_id(self.opened.repository(), &content)?;
                let mode = self.file_mode(&metadata, existing);
                Ok(Evaluated {
                    new: Some(Flat { mode, id }),
                    stat,
                    size: Some(u64::try_from(content.len()).unwrap_or(u64::MAX)),
                    content,
                })
            }
        }
    }

    fn take_budget(&mut self, size: u64) -> Result<(), GitWriteError> {
        self.budget = self
            .budget
            .checked_sub(size)
            .ok_or(GitWriteError::TooLarge)?;
        Ok(())
    }

    /// The bytes Git stores for a worktree file: line endings and `ident`
    /// converted as the attributes and the five settings say. No driver runs.
    fn convert(&mut self, path: &str, bytes: Vec<u8>) -> Result<Vec<u8>, GitWriteError> {
        use gix::filter::plumbing::pipeline::convert::ToGitOutcome;
        let converted = {
            let outcome = self
                .pipeline
                .convert_to_git(&bytes[..], Path::new(path), &self.pipeline_index)
                .map_err(unreadable)?;
            match outcome {
                ToGitOutcome::Unchanged(_) => None,
                ToGitOutcome::Buffer(buffer) => Some(buffer.to_vec()),
                // Only an external driver makes a process; none is known.
                ToGitOutcome::Process(_) => return Err(GitWriteError::FilterUnsupported),
            }
        };
        Ok(converted.unwrap_or(bytes))
    }

    /// The mode a regular file gets. Without `core.filemode` the executable
    /// bit is not read from the file, and an entry keeps the mode it had.
    fn file_mode(&self, metadata: &fs::Metadata, existing: Option<&Flat>) -> Mode {
        if self.opened.settings.filemode() {
            return if is_executable(metadata) {
                Mode::FILE_EXECUTABLE
            } else {
                Mode::FILE
            };
        }
        match existing {
            Some(flat) if flat.mode == Mode::FILE_EXECUTABLE => Mode::FILE_EXECUTABLE,
            _ => Mode::FILE,
        }
    }

    /// Refuse a path that would put an entry and a directory with one name in
    /// the index, or that differs only by case from an entry when the
    /// filesystem ignores case.
    fn refuse_aliases(&mut self, path: &str) -> Result<(), GitWriteError> {
        let mut prefix = String::new();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            prefix.push_str(part);
            if self
                .state
                .entry_by_path(prefix.as_bytes().as_bstr())
                .is_some()
            {
                return Err(GitWriteError::PathRefused);
            }
            prefix.push('/');
        }
        let below = format!("{path}/");
        if self
            .state
            .prefixed_entries(below.as_bytes().as_bstr())
            .is_some_and(|entries| !entries.is_empty())
        {
            return Err(GitWriteError::PathRefused);
        }
        if self.opened.settings.ignorecase() {
            let same = |other: &BStr| case_alias(other.as_bytes(), path.as_bytes());
            if self
                .state
                .entries()
                .iter()
                .any(|entry| same(entry.path(self.state)))
            {
                return Err(GitWriteError::PathRefused);
            }
            // Two new paths of one request that differ only by case would
            // otherwise both be admitted, since neither is in the index yet.
            if self
                .checked
                .iter()
                .any(|earlier| same(earlier.as_bytes().as_bstr()))
            {
                return Err(GitWriteError::PathRefused);
            }
        }
        self.checked.push(path.to_owned());
        Ok(())
    }
}

/// Whether two index paths name one file or folder only on a filesystem that
/// ignores case: the first component where they differ differs only by ASCII
/// case. `Docs/a.md` and `docs/b.md` alias in their folder, `a.md` and `A.md`
/// in their name, and `docs` and `Docs/a.md` as a file and a folder.
fn case_alias(one: &[u8], other: &[u8]) -> bool {
    one.split(|byte| *byte == b'/')
        .zip(other.split(|byte| *byte == b'/'))
        .find(|(left, right)| left != right)
        .is_some_and(|(left, right)| left.eq_ignore_ascii_case(right))
}

fn is_executable(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o100 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

/// The id of a blob, computed without writing it.
fn blob_id(repository: &gix::Repository, bytes: &[u8]) -> Result<ObjectId, GitWriteError> {
    gix::objs::compute_hash(repository.object_hash(), gix::objs::Kind::Blob, bytes)
        .map_err(unreadable)
}

/// What the worktree has at a path.
enum Found {
    Absent,
    Directory,
    Special,
    Symlink(Vec<u8>),
    File(Box<WorktreeFile>),
}

/// A regular file that was read.
struct WorktreeFile {
    bytes: Vec<u8>,
    metadata: fs::Metadata,
    stat: Option<Stat>,
}

/// Look at `path` below `root` without following a link, at any component.
/// A file is read only up to the bytes `remaining` of the call's budget allow.
fn inspect(root: &Path, path: &str, remaining: u64) -> Result<Found, GitWriteError> {
    let mut current = root.to_path_buf();
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        current.push(part);
        let last = parts.peek().is_none();
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Found::Absent);
            }
            Err(_) => return Err(GitWriteError::Unreadable),
        };
        let kind = metadata.file_type();
        if !last {
            if kind.is_symlink() {
                return Err(GitWriteError::PathRefused);
            }
            if !kind.is_dir() {
                // A file where a folder was: nothing is at the path.
                return Ok(Found::Absent);
            }
            continue;
        }
        if kind.is_symlink() {
            let target = fs::read_link(&current).map_err(unreadable)?;
            return Ok(Found::Symlink(link_bytes(&target)?));
        }
        if kind.is_dir() {
            return Ok(Found::Directory);
        }
        if !kind.is_file() {
            return Ok(Found::Special);
        }
        return read_file(&current, remaining).map(|(bytes, metadata, stat)| {
            Found::File(Box::new(WorktreeFile {
                bytes,
                metadata,
                stat,
            }))
        });
    }
    Err(GitWriteError::InvalidArgument)
}

/// Read a regular file of at most [`MAX_STAGE_FILE_BYTES`] and at most
/// `remaining` bytes, opened without following a link and checked on the open
/// handle. One byte more than the limit is read, to tell a file that fits
/// exactly from one that grew; a file that fits is valid.
///
/// The stat that goes in the index is taken from the handle before and after
/// the read. A file that changed in between (or whose length is not what was
/// read) gets no stat, so the entry is stored with a zero stat and Git
/// compares its content later, rather than trusting a stat that could describe
/// bytes this call never hashed.
pub(super) fn read_file(
    path: &Path,
    remaining: u64,
) -> Result<(Vec<u8>, fs::Metadata, Option<Stat>), GitWriteError> {
    let file = open_unfollowed(path).map_err(|_| GitWriteError::PathRefused)?;
    let metadata = file.metadata().map_err(unreadable)?;
    if !metadata.is_file() {
        return Err(GitWriteError::PathRefused);
    }
    let limit = remaining.min(MAX_STAGE_FILE_BYTES);
    if metadata.len() > limit {
        return Err(GitWriteError::TooLarge);
    }
    let before = handle_stat(&file);
    let mut bytes = Vec::new();
    (&file)
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    let read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if read > limit {
        return Err(GitWriteError::TooLarge);
    }
    let after = handle_stat(&file);
    let stat = settled_stat(before, after, read, metadata.len());
    Ok((bytes, metadata, stat))
}

/// The stat to record for a file read: the one taken before and after the
/// read when they agree and the bytes read are the length the handle
/// reported, and none otherwise. A missing stat is stored as a zero stat,
/// which makes Git compare the content, so a file that changed during the
/// read cannot be recorded as unchanged while holding other bytes.
pub(super) fn settled_stat(
    before: Option<Stat>,
    after: Option<Stat>,
    read: u64,
    length: u64,
) -> Option<Stat> {
    match (before, after) {
        (Some(before), Some(after)) if before == after && read == length => Some(after),
        _ => None,
    }
}

/// The index stat of an open file, read from its handle.
fn handle_stat(file: &fs::File) -> Option<Stat> {
    let metadata = gix::index::fs::Metadata::from_file(file).ok()?;
    Stat::from_fs(&metadata).ok()
}

/// The bytes a link target is stored as: `/` separators and no conversion.
fn link_bytes(target: &Path) -> Result<Vec<u8>, GitWriteError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(target.as_os_str().as_bytes().to_vec())
    }
    #[cfg(not(unix))]
    {
        let text = target.to_str().ok_or(GitWriteError::PathRefused)?;
        Ok(text.replace('\\', "/").into_bytes())
    }
}

fn stat_of_link(root: &Path, path: &str) -> Option<Stat> {
    let metadata = gix::index::fs::Metadata::from_path_no_follow(&root.join(path)).ok()?;
    Stat::from_fs(&metadata).ok()
}

fn stage_change(index: Option<&EntryState>, new: Option<&EntryState>) -> StageChange {
    match (index, new) {
        (_, None) => StageChange::Removed,
        (None, Some(_)) => StageChange::Added,
        (Some(old), Some(new)) if old == new => StageChange::Unchanged,
        (Some(_), Some(_)) => StageChange::Modified,
    }
}

fn expectation_of(
    path: &str,
    evaluated: &Evaluated,
    index: Option<EntryState>,
) -> StageExpectation {
    StageExpectation {
        path: path.to_owned(),
        new: evaluated.new.as_ref().map(tree::state_of),
        index,
    }
}

/// Read what staging `paths` depends on.
pub(super) fn prepare_stage(opened: &Opened, paths: &[String]) -> Result<Prepared, GitWriteError> {
    let loaded = load_index(opened)?;
    let entries = tree::index_entries(&loaded.file);
    let mut context = Context::new(opened, &loaded.file, &entries)?;
    let mut expectations = Vec::new();
    let mut reviews = Vec::new();
    for path in paths {
        let evaluated = context.evaluate(path)?;
        let index = entry_state(&entries, path);
        let expectation = expectation_of(path, &evaluated, index);
        reviews.push(StageReview {
            path: path.clone(),
            change: stage_change(expectation.index.as_ref(), expectation.new.as_ref()),
            size: evaluated.size,
        });
        expectations.push(expectation);
    }
    Ok(Prepared {
        expectations: Expectations::Stage {
            paths: expectations,
        },
        review: Review::Stage { paths: reviews },
    })
}

/// One change to make to the index.
enum Update {
    Remove(Vec<u8>),
    Set {
        path: Vec<u8>,
        id: ObjectId,
        mode: Mode,
        stat: Stat,
    },
}

/// Apply updates to the in-memory index. A stage clears an updated entry's
/// skip-worktree, intent-to-add, and assume-valid flags, as `git add` does;
/// an unstage keeps skip-worktree and assume-valid, which say how the
/// working tree is checked out rather than what is staged.
fn update_index(file: &mut gix::index::File, updates: Vec<Update>, unstage: bool) {
    let removed: Vec<Vec<u8>> = updates
        .iter()
        .filter_map(|update| match update {
            Update::Remove(path) => Some(path.clone()),
            Update::Set { .. } => None,
        })
        .collect();
    if !removed.is_empty() {
        file.remove_entries(|_, path, entry| {
            entry.stage() == Stage::Unconflicted
                && removed
                    .iter()
                    .any(|gone| gone.as_slice() == path.as_bytes())
        });
    }
    // New entries are held back and pushed once every lookup is done, because
    // a lookup is a binary search that an unsorted push would break. A path
    // named twice in one batch still finds its earlier, held-back entry.
    let mut pending: BTreeMap<Vec<u8>, (Stat, ObjectId, Mode)> = BTreeMap::new();
    for update in updates {
        let Update::Set {
            path,
            id,
            mode,
            stat,
        } = update
        else {
            continue;
        };
        let cleared = if unstage {
            Flags::INTENT_TO_ADD
        } else {
            Flags::SKIP_WORKTREE | Flags::INTENT_TO_ADD | Flags::ASSUME_VALID
        };
        if let Some(entry) = file.entry_mut_by_path_and_stage(path.as_bstr(), Stage::Unconflicted) {
            entry.id = id;
            entry.mode = mode;
            entry.stat = stat;
            entry.flags.remove(cleared);
        } else {
            pending.insert(path, (stat, id, mode));
        }
    }
    if !pending.is_empty() {
        for (path, (stat, id, mode)) in pending {
            file.dangerously_push_entry(stat, id, Flags::empty(), mode, path.as_bstr());
        }
        file.sort_entries();
    }
}

fn index_tree_of(
    opened: &Opened,
    file: &gix::index::File,
) -> Result<Option<String>, GitWriteError> {
    let entries = tree::index_entries(file);
    // The layout of every entry, intent-to-add ones too, is checked whether
    // or not another path is unmerged, so an unrelated conflict cannot let a
    // file and a directory share a name.
    tree::check_layout(&entries.entries)?;
    let projected = entries.tree_entries();
    if entries.conflicted {
        return Ok(None);
    }
    tree::root_tree(opened.repository(), &projected, false).map(|id| Some(hex(id)))
}

/// Stage `paths` if they still match `expected`.
pub(super) fn apply_stage(
    opened: &Opened,
    paths: &[String],
    expected: &[StageExpectation],
) -> Result<Applied, GitWriteError> {
    if paths.len() != expected.len() {
        return Err(GitWriteError::Changed);
    }
    let mut loaded = load_index(opened)?;
    let entries = tree::index_entries(&loaded.file);
    let mut updates = Vec::new();
    {
        let mut context = Context::new(opened, &loaded.file, &entries)?;
        for (path, expectation) in paths.iter().zip(expected) {
            let evaluated = context.evaluate(path)?;
            let index = entry_state(&entries, path);
            if expectation_of(path, &evaluated, index) != *expectation {
                return Err(GitWriteError::Changed);
            }
            match &evaluated.new {
                None => updates.push(Update::Remove(path.as_bytes().to_vec())),
                Some(flat) => {
                    let written = opened
                        .repository()
                        .write_blob(&evaluated.content)
                        .map_err(unreadable)?
                        .detach();
                    if written != flat.id {
                        return Err(GitWriteError::Changed);
                    }
                    updates.push(Update::Set {
                        path: path.as_bytes().to_vec(),
                        id: flat.id,
                        mode: flat.mode,
                        stat: evaluated.stat.unwrap_or_default(),
                    });
                }
            }
        }
    }
    update_index(&mut loaded.file, updates, false);
    let index_tree = index_tree_of(opened, &loaded.file)?;
    write_index(loaded)?;
    Ok(Applied::Index { index_tree })
}

/// The tree of `HEAD`'s commit; `None` when `HEAD` is unborn.
pub(super) fn head_tree(repository: &gix::Repository) -> Result<Option<ObjectId>, GitWriteError> {
    match repository.head_commit() {
        Ok(commit) => commit
            .tree_id()
            .map(|id| Some(id.detach()))
            .map_err(unreadable),
        Err(_) => match repository.head() {
            Ok(head) if head.is_unborn() => Ok(None),
            _ => Err(GitWriteError::Unreadable),
        },
    }
}

/// What `HEAD` holds at a path an unstage resets.
enum Target {
    /// Nothing: the entry is removed.
    Absent,
    /// One file, link, or executable: the entry is set to it.
    Entry(Flat),
    /// A directory: the entry is replaced by every entry beneath it, with
    /// full paths.
    Directory(BTreeMap<Vec<u8>, Flat>),
}

/// What unstaging one path finds.
struct Unstaged {
    index: Option<EntryState>,
    /// The entry in `HEAD`'s tree; for a directory its tree id and mode.
    head: Option<EntryState>,
    target: Target,
}

impl Unstaged {
    /// The entries a reset sets, which a directory multiplies.
    fn restored(&self) -> usize {
        match &self.target {
            Target::Directory(below) => below.len(),
            _ => 0,
        }
    }
}

/// Add `found`'s restored entries to `total`, refusing more than the entries
/// a stored tree may hold.
fn count_restored(total: &mut usize, found: &Unstaged) -> Result<(), GitWriteError> {
    *total = total.saturating_add(found.restored());
    if *total > tree::MAX_ENTRIES {
        return Err(GitWriteError::TooLarge);
    }
    Ok(())
}

fn find_unstaged(
    repository: &gix::Repository,
    state: &gix::index::State,
    entries: &IndexEntries,
    head: Option<&gix::Tree<'_>>,
    path: &str,
) -> Result<Unstaged, GitWriteError> {
    let key = path.as_bytes();
    for stage in [Stage::Base, Stage::Ours, Stage::Theirs] {
        if state
            .entry_index_by_path_and_stage(key.as_bstr(), stage)
            .is_some()
        {
            return Err(GitWriteError::ConflictedIndex);
        }
    }
    let index = entries.entries.get(key);
    let found = match head {
        None => None,
        Some(tree) => tree
            .lookup_entry(path.split('/').map(str::as_bytes))
            .map_err(unreadable)?,
    };
    let (head, target) = match found {
        None => (None, Target::Absent),
        Some(entry) => match tree::mode_of(entry.mode().kind()) {
            Some(mode) => {
                let flat = Flat {
                    mode,
                    id: entry.object_id(),
                };
                (Some(tree::state_of(&flat)), Target::Entry(flat))
            }
            // A directory in `HEAD` where the index has a file: the file is
            // replaced by what `HEAD` holds beneath the path. Without an
            // index entry there is nothing bound to replace.
            None => {
                if index.is_none() {
                    return Err(GitWriteError::PathRefused);
                }
                let below = tree::flatten(repository, entry.object_id())?
                    .into_iter()
                    .map(|(name, flat)| {
                        let mut full = key.to_vec();
                        full.push(b'/');
                        full.extend_from_slice(&name);
                        (full, flat)
                    })
                    .collect::<BTreeMap<_, _>>();
                if below.values().any(|flat| flat.mode == Mode::COMMIT) {
                    return Err(GitWriteError::PathRefused);
                }
                let state = EntryState {
                    id: entry.object_id().to_string(),
                    mode: Mode::DIR.bits(),
                };
                (Some(state), Target::Directory(below))
            }
        },
    };
    if index.is_none() && head.is_none() {
        return Err(GitWriteError::PathRefused);
    }
    if index.is_some_and(|flat| flat.mode == Mode::COMMIT)
        || matches!(&target, Target::Entry(flat) if flat.mode == Mode::COMMIT)
    {
        return Err(GitWriteError::PathRefused);
    }
    Ok(Unstaged {
        index: index.map(tree::state_of),
        head,
        target,
    })
}

fn head_root<'a>(repository: &'a gix::Repository) -> Result<Option<gix::Tree<'a>>, GitWriteError> {
    match head_tree(repository)? {
        None => Ok(None),
        Some(id) => repository
            .find_object(id)
            .and_then(|object| object.try_into_tree())
            .map(Some)
            .map_err(unreadable),
    }
}

/// Read what unstaging `paths` depends on.
pub(super) fn prepare_unstage(
    opened: &Opened,
    paths: &[String],
) -> Result<Prepared, GitWriteError> {
    let loaded = load_index(opened)?;
    let entries = tree::index_entries(&loaded.file);
    let root = head_root(opened.repository())?;
    let mut expectations = Vec::new();
    let mut restored = 0_usize;
    for path in paths {
        let found = find_unstaged(
            opened.repository(),
            &loaded.file,
            &entries,
            root.as_ref(),
            path,
        )?;
        count_restored(&mut restored, &found)?;
        expectations.push(UnstageExpectation {
            path: path.clone(),
            index: found.index,
            head: found.head,
        });
    }
    Ok(Prepared {
        expectations: Expectations::Unstage {
            paths: expectations,
        },
        review: Review::Unstage {
            paths: paths.to_vec(),
        },
    })
}

/// Reset `paths` to `HEAD` if they still match `expected`.
pub(super) fn apply_unstage(
    opened: &Opened,
    paths: &[String],
    expected: &[UnstageExpectation],
) -> Result<Applied, GitWriteError> {
    if paths.len() != expected.len() {
        return Err(GitWriteError::Changed);
    }
    let mut loaded = load_index(opened)?;
    let entries = tree::index_entries(&loaded.file);
    let root = head_root(opened.repository())?;
    let mut updates = Vec::new();
    let mut restored = 0_usize;
    for (path, expectation) in paths.iter().zip(expected) {
        let found = find_unstaged(
            opened.repository(),
            &loaded.file,
            &entries,
            root.as_ref(),
            path,
        )?;
        count_restored(&mut restored, &found)?;
        let now = UnstageExpectation {
            path: path.clone(),
            index: found.index,
            head: found.head,
        };
        if now != *expectation {
            return Err(GitWriteError::Changed);
        }
        match found.target {
            Target::Absent => updates.push(Update::Remove(path.as_bytes().to_vec())),
            Target::Entry(flat) => updates.push(Update::Set {
                path: path.as_bytes().to_vec(),
                id: flat.id,
                mode: flat.mode,
                stat: Stat::default(),
            }),
            Target::Directory(below) => {
                updates.push(Update::Remove(path.as_bytes().to_vec()));
                for (full, flat) in below {
                    updates.push(Update::Set {
                        path: full,
                        id: flat.id,
                        mode: flat.mode,
                        stat: Stat::default(),
                    });
                }
            }
        }
    }
    update_index(&mut loaded.file, updates, true);
    let index_tree = index_tree_of(opened, &loaded.file)?;
    write_index(loaded)?;
    Ok(Applied::Index { index_tree })
}
