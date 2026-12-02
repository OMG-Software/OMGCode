//! Trees from an index, and a flat view of a stored tree.
//!
//! A tree id is computed from the stage-0 index entries without writing an
//! object, so [`super::prepare`] can name the tree a commit would record and
//! stay read-only. [`super::apply`] builds the same trees and writes them.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use gix::ObjectId;
use gix::index::entry::{Flags, Mode, Stage};
use gix::objs::WriteTo;
use gix::objs::tree::{Entry as TreeEntry, EntryKind};

use super::{EntryState, GitWriteError, unreadable};

/// The most entries read from a stored tree.
pub(super) const MAX_ENTRIES: usize = 500_000;
/// The most trees read from a stored tree.
pub(super) const MAX_TREES: usize = 100_000;
/// The deepest directory nesting read from a stored tree.
const MAX_DEPTH: usize = 256;

/// One stage-0 entry of an index: its path, mode, and object id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Flat {
    pub(super) mode: Mode,
    pub(super) id: ObjectId,
}

/// The stage-0 entries of an index by path, and whether any entry has a
/// higher stage (an unmerged path).
///
/// `entries` holds every stage-0 entry the file has, for lookups of what the
/// index physically contains. An intent-to-add entry (`git add -N`) is in it
/// too, and also in `intent_to_add`, because it records no content: use
/// [`IndexEntries::tree_entries`] for a tree or a review.
pub(super) struct IndexEntries {
    pub(super) entries: BTreeMap<Vec<u8>, Flat>,
    pub(super) intent_to_add: BTreeSet<Vec<u8>>,
    pub(super) conflicted: bool,
}

impl IndexEntries {
    /// The entries a commit would record: `entries` without the
    /// intent-to-add ones.
    pub(super) fn tree_entries(&self) -> Cow<'_, BTreeMap<Vec<u8>, Flat>> {
        if self.intent_to_add.is_empty() {
            return Cow::Borrowed(&self.entries);
        }
        Cow::Owned(
            self.entries
                .iter()
                .filter(|(path, _)| !self.intent_to_add.contains(*path))
                .map(|(path, flat)| (path.clone(), flat.clone()))
                .collect(),
        )
    }

    /// Like [`IndexEntries::tree_entries`], consuming `self`.
    pub(super) fn into_tree_entries(mut self) -> BTreeMap<Vec<u8>, Flat> {
        for path in &self.intent_to_add {
            self.entries.remove(path);
        }
        self.entries
    }
}

pub(super) fn index_entries(state: &gix::index::State) -> IndexEntries {
    let mut entries = BTreeMap::new();
    let mut intent_to_add = BTreeSet::new();
    let mut conflicted = false;
    for entry in state.entries() {
        if entry.stage() == Stage::Unconflicted {
            let path = entry.path(state).to_vec();
            if entry.flags.contains(Flags::INTENT_TO_ADD) {
                intent_to_add.insert(path.clone());
            }
            entries.insert(
                path,
                Flat {
                    mode: entry.mode,
                    id: entry.id,
                },
            );
        } else {
            conflicted = true;
        }
    }
    IndexEntries {
        entries,
        intent_to_add,
        conflicted,
    }
}

/// The entry state an expectation records.
pub(super) fn state_of(flat: &Flat) -> EntryState {
    EntryState {
        id: flat.id.to_string(),
        mode: flat.mode.bits(),
    }
}

/// The tree-entry kind of an index mode. A directory mode is not an index
/// entry here.
fn kind_of(mode: Mode) -> Result<EntryKind, GitWriteError> {
    if mode == Mode::FILE {
        Ok(EntryKind::Blob)
    } else if mode == Mode::FILE_EXECUTABLE {
        Ok(EntryKind::BlobExecutable)
    } else if mode == Mode::SYMLINK {
        Ok(EntryKind::Link)
    } else if mode == Mode::COMMIT {
        Ok(EntryKind::Commit)
    } else {
        Err(GitWriteError::Unreadable)
    }
}

/// The index mode of a stored tree entry kind; `None` for a directory.
pub(super) fn mode_of(kind: EntryKind) -> Option<Mode> {
    match kind {
        EntryKind::Tree => None,
        EntryKind::Blob => Some(Mode::FILE),
        EntryKind::BlobExecutable => Some(Mode::FILE_EXECUTABLE),
        EntryKind::Link => Some(Mode::SYMLINK),
        EntryKind::Commit => Some(Mode::COMMIT),
    }
}

/// Refuse entries in which one path is a file and also the directory of
/// another, or whose nesting is deeper than [`MAX_DEPTH`] directories.
pub(super) fn check_layout(entries: &BTreeMap<Vec<u8>, Flat>) -> Result<(), GitWriteError> {
    for path in entries.keys() {
        let mut directories = 0_usize;
        for (at, byte) in path.iter().enumerate() {
            if *byte != b'/' {
                continue;
            }
            directories = directories.saturating_add(1);
            if directories > MAX_DEPTH {
                return Err(GitWriteError::TooLarge);
            }
            if path
                .get(..at)
                .is_some_and(|prefix| entries.contains_key(prefix))
            {
                return Err(GitWriteError::PathRefused);
            }
        }
    }
    Ok(())
}

enum Node {
    Leaf(EntryKind, ObjectId),
    Dir(BTreeMap<Vec<u8>, Node>),
}

/// The id of the tree `entries` make. With `write` set every tree object is
/// written; without it nothing is, and the id is computed from the encoding.
///
/// The tree must be one [`flatten`] reads back: at most [`MAX_ENTRIES`]
/// entries and [`MAX_TREES`] trees, the root counted, and [`MAX_DEPTH`]
/// nested directories. Every limit is checked while the nodes are built, so a
/// tree that is too large is [`GitWriteError::TooLarge`] before any object is
/// written.
pub(super) fn root_tree(
    repository: &gix::Repository,
    entries: &BTreeMap<Vec<u8>, Flat>,
    write: bool,
) -> Result<ObjectId, GitWriteError> {
    if entries.len() > MAX_ENTRIES {
        return Err(GitWriteError::TooLarge);
    }
    // The root counts, as it does in `flatten`.
    let mut trees = 1_usize;
    let mut root: BTreeMap<Vec<u8>, Node> = BTreeMap::new();
    for (path, flat) in entries {
        let kind = kind_of(flat.mode)?;
        let mut parts: Vec<&[u8]> = path.split(|byte| *byte == b'/').collect();
        let Some(name) = parts.pop() else {
            return Err(GitWriteError::Unreadable);
        };
        if name.is_empty() || parts.iter().any(|part| part.is_empty()) {
            return Err(GitWriteError::Unreadable);
        }
        // `emit` recurses once per directory, so the depth is bounded before
        // any node exists, by the limit `flatten` reads trees with.
        if parts.len() > MAX_DEPTH {
            return Err(GitWriteError::TooLarge);
        }
        let mut level = &mut root;
        for part in parts {
            if !level.contains_key(part) {
                if trees >= MAX_TREES {
                    return Err(GitWriteError::TooLarge);
                }
                trees = trees.saturating_add(1);
            }
            let node = level
                .entry(part.to_vec())
                .or_insert_with(|| Node::Dir(BTreeMap::new()));
            level = match node {
                Node::Dir(children) => children,
                // A file and a directory with one name.
                Node::Leaf(..) => return Err(GitWriteError::Unreadable),
            };
        }
        if level
            .insert(name.to_vec(), Node::Leaf(kind, flat.id))
            .is_some()
        {
            return Err(GitWriteError::Unreadable);
        }
    }
    emit(repository, &root, write)
}

fn emit(
    repository: &gix::Repository,
    level: &BTreeMap<Vec<u8>, Node>,
    write: bool,
) -> Result<ObjectId, GitWriteError> {
    let mut tree = gix::objs::Tree::empty();
    for (name, node) in level {
        let (kind, id) = match node {
            Node::Leaf(kind, id) => (*kind, *id),
            Node::Dir(children) => (EntryKind::Tree, emit(repository, children, write)?),
        };
        tree.entries.push(TreeEntry {
            mode: kind.into(),
            filename: name.as_slice().into(),
            oid: id,
        });
    }
    tree.entries.sort();
    if write {
        return repository
            .write_object(&tree)
            .map(gix::Id::detach)
            .map_err(super::unreadable);
    }
    let mut bytes = Vec::new();
    tree.write_to(&mut bytes).map_err(unreadable)?;
    gix::objs::compute_hash(repository.object_hash(), gix::objs::Kind::Tree, &bytes)
        .map_err(unreadable)
}

/// The blob, executable, link, and gitlink entries below `tree` by path.
pub(super) fn flatten(
    repository: &gix::Repository,
    tree: ObjectId,
) -> Result<BTreeMap<Vec<u8>, Flat>, GitWriteError> {
    let mut entries = BTreeMap::new();
    let mut stack = vec![(tree, Vec::<u8>::new(), 0usize)];
    let mut trees = 1usize;
    while let Some((id, prefix, depth)) = stack.pop() {
        let object = repository
            .find_object(id)
            .and_then(|object| object.try_into_tree())
            .map_err(unreadable)?;
        for entry in object.iter() {
            let entry = entry.map_err(unreadable)?;
            let mut path = prefix.clone();
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend_from_slice(entry.filename());
            let kind = entry.mode().kind();
            if let Some(mode) = mode_of(kind) {
                if entries.len() >= MAX_ENTRIES {
                    return Err(GitWriteError::TooLarge);
                }
                entries.insert(
                    path,
                    Flat {
                        mode,
                        id: entry.oid().to_owned(),
                    },
                );
            } else {
                if depth >= MAX_DEPTH || trees >= MAX_TREES {
                    return Err(GitWriteError::TooLarge);
                }
                trees = trees.saturating_add(1);
                stack.push((entry.oid().to_owned(), path, depth.saturating_add(1)));
            }
        }
    }
    Ok(entries)
}
