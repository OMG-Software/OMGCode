//! Commit the index on the current branch.

use std::collections::BTreeMap;

use gix::ObjectId;

use super::open::Opened;
use super::stage::{classify, load_index};
use super::tree::{self, Flat};
use super::{
    Applied, Expectations, GitIdentity, GitWriteError, MAX_MESSAGE_CHARS, MAX_REVIEW_NAME_BYTES,
    MAX_REVIEW_PATHS, Prepared, Review, unreadable,
};

/// Check a commit message without any I/O: one to [`MAX_MESSAGE_CHARS`]
/// characters, not blank, with no NUL and no control character other than a
/// line break or a tab.
pub(super) fn validate_message(message: &str) -> Result<(), GitWriteError> {
    let count = message.chars().count();
    if !(1..=MAX_MESSAGE_CHARS).contains(&count)
        || message.trim().is_empty()
        || message
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(GitWriteError::InvalidArgument);
    }
    Ok(())
}

/// What `HEAD` names.
pub(super) struct HeadState {
    /// The commit; `None` for an unborn branch.
    pub(super) commit: Option<ObjectId>,
    /// The full name of the branch.
    pub(super) branch: String,
}

/// Read `HEAD`. A detached `HEAD` is refused.
pub(super) fn head_state(repository: &gix::Repository) -> Result<HeadState, GitWriteError> {
    let head = repository.head().map_err(unreadable)?;
    if head.is_detached() {
        return Err(GitWriteError::DetachedHead);
    }
    let branch = head
        .referent_name()
        .map(|name| name.as_bstr().to_string())
        .ok_or(GitWriteError::Unreadable)?;
    if head.is_unborn() {
        return Ok(HeadState {
            commit: None,
            branch,
        });
    }
    let commit = repository.head_commit().map_err(unreadable)?;
    Ok(HeadState {
        commit: Some(commit.id),
        branch,
    })
}

/// A signature for `identity` at the current time. Configuration is never
/// consulted, so the repository's own identity cannot be used.
pub(super) fn signature(identity: &GitIdentity) -> gix::actor::Signature {
    gix::actor::Signature {
        name: identity.name().into(),
        email: identity.email().into(),
        time: gix::date::Time::now_utc(),
    }
}

/// What a commit now depends on, and the entries it would record.
struct Snapshot {
    expectations: Expectations,
    entries: BTreeMap<Vec<u8>, Flat>,
    parent_tree: BTreeMap<Vec<u8>, Flat>,
    parent_tree_id: Option<ObjectId>,
    head: HeadState,
    /// The index records what the parent's tree already has.
    empty: bool,
}

/// What a merge, cherry-pick, revert, sequence, rebase, or `git am` leaves in
/// a worktree's own Git folder while it is unfinished. Each of these can stop
/// with `HEAD` still on a branch.
const IN_PROGRESS: [&str; 6] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "sequencer",
    "rebase-merge",
    "rebase-apply",
];

/// Refuse a commit while another Git operation is unfinished: any entry of
/// [`IN_PROGRESS`] in this worktree's own Git folder (the admin folder of a
/// linked worktree, not the common folder). A plain commit would drop the
/// operation's second parent or authorship and leave its state behind. The
/// state is [`GitWriteError::ConflictedIndex`]: the operation is not finished.
/// An entry that cannot be checked refuses as unreadable.
fn refuse_operation_in_progress(opened: &Opened) -> Result<(), GitWriteError> {
    for name in IN_PROGRESS {
        match std::fs::symlink_metadata(opened.contained.git_dir.join(name)) {
            Ok(_) => return Err(GitWriteError::ConflictedIndex),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(GitWriteError::Unreadable),
        }
    }
    Ok(())
}

fn snapshot(opened: &Opened) -> Result<Snapshot, GitWriteError> {
    let repository = opened.repository();
    refuse_operation_in_progress(opened)?;
    let head = head_state(repository)?;
    let loaded = load_index(opened)?;
    let entries = tree::index_entries(&loaded.file);
    if entries.conflicted {
        return Err(GitWriteError::ConflictedIndex);
    }
    // An intent-to-add entry records no content and is not committed.
    let projected = entries.into_tree_entries();
    let index_tree = tree::root_tree(repository, &projected, false)?;
    let (parent_tree_id, parent_tree) = match head.commit {
        None => (None, BTreeMap::new()),
        Some(commit) => {
            let id = repository
                .find_commit(commit)
                .and_then(|commit| commit.tree_id())
                .map_err(unreadable)?
                .detach();
            (Some(id), tree::flatten(repository, id)?)
        }
    };
    let empty = repository.empty_tree().id;
    let empty = index_tree == parent_tree_id.unwrap_or(empty);
    Ok(Snapshot {
        empty,
        expectations: Expectations::Commit {
            head: head.commit.map(|id| id.to_string()),
            branch: head.branch.clone(),
            index_tree: index_tree.to_string(),
        },
        entries: projected,
        parent_tree,
        parent_tree_id,
        head,
    })
}

/// The paths that differ between the parent's tree and the index, sorted.
fn changed_paths(old: &BTreeMap<Vec<u8>, Flat>, new: &BTreeMap<Vec<u8>, Flat>) -> Vec<Vec<u8>> {
    let mut changed: Vec<Vec<u8>> = new
        .iter()
        .filter(|(path, flat)| old.get(*path) != Some(flat))
        .map(|(path, _)| path.clone())
        .collect();
    changed.extend(old.keys().filter(|path| !new.contains_key(*path)).cloned());
    changed.sort();
    changed
}

/// A path name for a review: lossy text with control and bidirectional
/// characters replaced, then cut to [`MAX_REVIEW_NAME_BYTES`]. Cleaning first
/// keeps the host's own clean-and-measure check true for any staged path: a
/// replacement character is longer than the byte it replaces.
fn review_name(path: &[u8]) -> String {
    let text = crate::git_worker::wire::clean(&String::from_utf8_lossy(path), false);
    let mut end = text.len().min(MAX_REVIEW_NAME_BYTES);
    while end > 0 && !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or_default().to_owned()
}

/// Read what a commit depends on.
pub(super) fn prepare(opened: &Opened, message: &str) -> Result<Prepared, GitWriteError> {
    let snapshot = snapshot(opened)?;
    if snapshot.empty {
        return Err(GitWriteError::NothingToCommit);
    }
    let changed = changed_paths(&snapshot.parent_tree, &snapshot.entries);
    let staged_count = changed.len();
    let staged = changed
        .iter()
        .take(MAX_REVIEW_PATHS)
        .map(|path| review_name(path))
        .collect();
    Ok(Prepared {
        review: Review::Commit {
            parent: snapshot.head.commit.map(|id| id.to_string()),
            branch: snapshot.head.branch,
            staged,
            staged_count,
            message: message.to_owned(),
        },
        expectations: snapshot.expectations,
    })
}

/// Commit the index if it and `HEAD` are what `expectations` say.
pub(super) fn apply(
    opened: &Opened,
    message: &str,
    expectations: &Expectations,
    identity: &GitIdentity,
) -> Result<Applied, GitWriteError> {
    let snapshot = snapshot(opened)?;
    if snapshot.expectations != *expectations {
        return Err(GitWriteError::Changed);
    }
    // The expectation came from a prepare that found something to commit; a
    // hand-made one that matches an empty index still commits nothing.
    if snapshot.empty {
        return Err(GitWriteError::NothingToCommit);
    }
    let repository = opened.repository();
    let written = tree::root_tree(repository, &snapshot.entries, true)?;
    // The written tree is the one that was reviewed, by construction; a
    // difference means the encoding changed under us.
    if Some(written.to_string())
        != match expectations {
            Expectations::Commit { index_tree, .. } => Some(index_tree.clone()),
            _ => None,
        }
    {
        return Err(GitWriteError::Changed);
    }
    let signature = signature(identity);
    let mut buffer = gix::date::parse::TimeBuf::default();
    let committer = signature.to_ref(&mut buffer);
    let mut text = message.to_owned();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let _ = snapshot.parent_tree_id;
    let commit = repository
        .commit_as(
            committer,
            committer,
            "HEAD",
            text,
            written,
            snapshot.head.commit,
        )
        .map_err(|error| match classify(&error) {
            // A compare-and-swap that failed means `HEAD` moved.
            GitWriteError::Unreadable if error.is_conflict() => GitWriteError::Changed,
            other => other,
        })?;
    Ok(Applied::Commit {
        commit: commit.detach().to_string(),
    })
}
