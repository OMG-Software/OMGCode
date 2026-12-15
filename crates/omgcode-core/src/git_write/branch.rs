//! Create and delete local branches.

use std::fs;
use std::path::Path;

use gix::ObjectId;
use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};
use gix::refs::{FullName, Target};

use crate::git_read::layout::read_pointer;

use super::commit::signature;
use super::open::Opened;
use super::stage::classify;
use super::{
    Applied, Expectations, GitIdentity, GitWriteError, MAX_BRANCH_BYTES, Prepared, Review,
    unreadable,
};

/// The most linked worktrees whose `HEAD` is read for a checked-out branch.
pub(super) const MAX_WORKTREES: usize = 256;

/// The most local branches read to compare names without case.
pub(super) const MAX_BRANCHES: usize = 65_536;

/// Windows device names, which name a device in any folder and with any
/// extension.
const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Check a branch name without any I/O: valid under Git's reference rules as
/// `refs/heads/<name>`, at most [`MAX_BRANCH_BYTES`], not `HEAD`, not
/// starting with `-`, and with no component that is a Windows device name or
/// ends with `.`, which Windows drops, so that `a./b` and `a/b` would name
/// one loose reference file.
pub(super) fn validate_name(branch: &str) -> Result<(), GitWriteError> {
    if branch.is_empty()
        || branch.len() > MAX_BRANCH_BYTES
        || branch.starts_with('-')
        || branch == "HEAD"
        || branch == "@"
        || branch.chars().any(super::is_display_unsafe)
    {
        return Err(GitWriteError::InvalidArgument);
    }
    let reserved = branch.split('/').any(|component| {
        let stem = component.split('.').next().unwrap_or_default();
        component.ends_with('.') || RESERVED.iter().any(|name| stem.eq_ignore_ascii_case(name))
    });
    if reserved {
        return Err(GitWriteError::InvalidArgument);
    }
    full_name(branch).map(|_| ())
}

/// Whether `text` is the hexadecimal form of `id`.
fn matches_id(id: ObjectId, text: &str) -> bool {
    ObjectId::from_hex(text.as_bytes()).is_ok_and(|parsed| parsed == id)
}

pub(super) fn full_name(branch: &str) -> Result<FullName, GitWriteError> {
    FullName::try_from(format!("refs/heads/{branch}").as_str())
        .map_err(|_| GitWriteError::InvalidArgument)
}

/// A reference's current object, when it names one.
pub(super) fn reference_id(
    repository: &gix::Repository,
    name: &FullName,
) -> Result<Option<ObjectId>, GitWriteError> {
    match repository
        .try_find_reference(name.as_ref())
        .map_err(unreadable)?
    {
        None => Ok(None),
        Some(reference) => match &reference.inner().target {
            Target::Object(id) => Ok(Some(*id)),
            // A symbolic branch is not one this engine changes.
            Target::Symbolic(_) => Err(GitWriteError::Refused),
        },
    }
}

/// Every local branch's full name, at most [`MAX_BRANCHES`]; more is
/// [`GitWriteError::TooLarge`]. Loose and packed branches are both listed,
/// each by the name it is stored under.
fn branch_names(repository: &gix::Repository) -> Result<Vec<Vec<u8>>, GitWriteError> {
    let references = repository.references().map_err(unreadable)?;
    let mut names = Vec::new();
    for (seen, reference) in references
        .prefixed("refs/heads/")
        .map_err(unreadable)?
        .enumerate()
    {
        if seen >= MAX_BRANCHES {
            return Err(GitWriteError::TooLarge);
        }
        let reference = reference.map_err(|_| GitWriteError::Unreadable)?;
        names.push(reference.name().as_bstr().to_vec());
    }
    Ok(names)
}

/// Whether two full reference names name one loose reference file, or a file
/// and a folder of one name, on a filesystem that ignores ASCII case.
fn folded_clash(existing: &[u8], wanted: &[u8]) -> bool {
    let existing = existing.to_ascii_lowercase();
    let wanted = wanted.to_ascii_lowercase();
    let below = |longer: &[u8], shorter: &[u8]| {
        longer.len() > shorter.len()
            && longer.starts_with(shorter)
            && longer.get(shorter.len()) == Some(&b'/')
    };
    existing == wanted || below(&existing, &wanted) || below(&wanted, &existing)
}

/// Whether `one` and `other` name one branch: byte for byte, or without
/// ASCII case when `fold` is set because the repository's filesystem ignores
/// case.
fn same_branch(one: &str, other: &str, fold: bool) -> bool {
    if fold {
        one.eq_ignore_ascii_case(other)
    } else {
        one == other
    }
}

/// Refuse a name that exists, or that a directory-and-file clash with an
/// existing reference would make impossible. With `fold`, a branch whose name
/// differs only by case also clashes: its loose file is the same file, and a
/// new loose file would shadow a packed one.
pub(super) fn refuse_taken(
    repository: &gix::Repository,
    name: &FullName,
    fold: bool,
) -> Result<(), GitWriteError> {
    if fold {
        let wanted: &[u8] = name.as_bstr().as_ref();
        if branch_names(repository)?
            .iter()
            .any(|existing| folded_clash(existing, wanted))
        {
            return Err(GitWriteError::BranchExists);
        }
    }
    if repository
        .try_find_reference(name.as_ref())
        .map_err(unreadable)?
        .is_some()
    {
        return Err(GitWriteError::BranchExists);
    }
    let text = name.as_bstr().to_string();
    let mut prefix = String::new();
    let mut parts = text.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            break;
        }
        prefix.push_str(part);
        // `refs` and `refs/heads` are folders, never references.
        if prefix.matches('/').count() >= 2
            && repository
                .try_find_reference(prefix.as_str())
                .map_err(unreadable)?
                .is_some()
        {
            return Err(GitWriteError::BranchExists);
        }
        prefix.push('/');
    }
    let below = format!("{text}/");
    let references = repository.references().map_err(unreadable)?;
    let mut below_iter = references.prefixed(below.as_str()).map_err(unreadable)?;
    if below_iter.next().is_some() {
        return Err(GitWriteError::BranchExists);
    }
    Ok(())
}

/// The commit a new branch starts at.
fn target_commit(
    repository: &gix::Repository,
    revision: Option<&str>,
) -> Result<ObjectId, GitWriteError> {
    match revision {
        // A detached `HEAD` is a fine place to start a branch.
        None => match repository.head_commit() {
            Ok(commit) => Ok(commit.id),
            Err(_) => match repository.head() {
                Ok(head) if head.is_unborn() => Err(GitWriteError::UnbornHead),
                _ => Err(GitWriteError::Unreadable),
            },
        },
        Some(revision) => {
            let id = repository
                .rev_parse_single(revision)
                .map_err(|_| GitWriteError::UnknownRevision)?;
            let commit = id
                .object()
                .and_then(|object| object.peel_to_commit())
                .map_err(|_| GitWriteError::UnknownRevision)?;
            Ok(commit.id)
        }
    }
}

/// Read what creating `branch` depends on.
pub(super) fn prepare_create(
    opened: &Opened,
    branch: &str,
    revision: Option<&str>,
) -> Result<Prepared, GitWriteError> {
    let repository = opened.repository();
    let name = full_name(branch)?;
    refuse_taken(repository, &name, opened.settings.ignorecase())?;
    let target = target_commit(repository, revision)?;
    Ok(Prepared {
        review: Review::BranchCreate {
            branch: name.as_bstr().to_string(),
            target: target.to_string(),
        },
        expectations: Expectations::BranchCreate {
            target: target.to_string(),
        },
    })
}

/// Create `branch` at the commit `target` names, if that is still where
/// `revision` points and the branch is still free.
pub(super) fn apply_create(
    opened: &Opened,
    branch: &str,
    revision: Option<&str>,
    target: &str,
    identity: &GitIdentity,
) -> Result<Applied, GitWriteError> {
    let repository = opened.repository();
    let name = full_name(branch)?;
    refuse_taken(repository, &name, opened.settings.ignorecase())?;
    let now = target_commit(repository, revision)?;
    if !matches_id(now, target) {
        return Err(GitWriteError::Changed);
    }
    let message = format!("branch: Created from {}", revision.unwrap_or("HEAD"));
    let edit = RefEdit {
        change: Change::Update {
            log: LogChange {
                mode: RefLog::AndReference,
                force_create_reflog: false,
                message: message.into(),
            },
            expected: PreviousValue::MustNotExist,
            new: Target::Object(now),
        },
        name: name.clone(),
        deref: false,
    };
    edit_reference(repository, edit, identity)?;
    Ok(Applied::Branch {
        reference: name.as_bstr().to_string(),
        id: now.to_string(),
    })
}

/// Apply one reference edit, signed as `identity`.
fn edit_reference(
    repository: &gix::Repository,
    edit: RefEdit,
    identity: &GitIdentity,
) -> Result<(), GitWriteError> {
    let signature = signature(identity);
    let mut buffer = gix::date::parse::TimeBuf::default();
    let committer = signature.to_ref(&mut buffer);
    repository
        .edit_references_as([edit], Some(committer))
        .map(|_| ())
        .map_err(|error| match classify(&error) {
            // A compare-and-swap that failed means the branch moved.
            GitWriteError::Unreadable if error.is_conflict() => GitWriteError::Changed,
            other => other,
        })
}

/// Whether the rebase folder `folder` below a Git folder, if there is one,
/// names `wanted` as the branch being rebased. A folder whose `head-name`
/// cannot be read, or is neither `detached HEAD` nor a full reference name,
/// is refused: the question stays unanswered. With `fold` the names are
/// compared without ASCII case.
fn rebasing_branch(folder: &Path, wanted: &str, fold: bool) -> Result<bool, GitWriteError> {
    match fs::symlink_metadata(folder) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(GitWriteError::Unreadable),
    }
    let text = read_pointer(&folder.join("head-name"))?;
    let first = text.lines().next().unwrap_or_default().trim();
    if first == "detached HEAD" {
        return Ok(false);
    }
    // A name Git would not accept, such as `refs/heads/topic..`, names no
    // branch this check can rule out.
    if !first.starts_with("refs/") || FullName::try_from(first).is_err() {
        return Err(GitWriteError::Unreadable);
    }
    Ok(same_branch(first, wanted, fold))
}

/// Whether a branch is checked out, or being rebased, in the main worktree or
/// in a linked one: the `HEAD` of each Git folder below `common_dir`, and its
/// `rebase-merge` and `rebase-apply` folders, which name the branch of a
/// rebase whose `HEAD` is detached. With `fold` the names are compared
/// without ASCII case.
pub(super) fn checked_out_elsewhere(
    common_dir: &Path,
    name: &FullName,
    fold: bool,
) -> Result<bool, GitWriteError> {
    let mut folders = vec![common_dir.to_path_buf()];
    let worktrees = common_dir.join("worktrees");
    match fs::read_dir(&worktrees) {
        Ok(entries) => {
            // One entry beyond the limit is read so that a repository with
            // more linked worktrees than are scanned is refused, never
            // treated as having the branch free.
            for (seen, entry) in entries.enumerate() {
                if seen >= MAX_WORKTREES {
                    return Err(GitWriteError::TooLarge);
                }
                let entry = entry.map_err(unreadable)?;
                folders.push(entry.path());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(GitWriteError::Unreadable),
    }
    let wanted = name.as_bstr().to_string();
    for folder in folders {
        let file = folder.join("HEAD");
        match fs::symlink_metadata(&file) {
            Ok(_) => {}
            // A linked worktree whose folder has no `HEAD` is being made or
            // removed; any other failure leaves the question unanswered.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(GitWriteError::Unreadable),
        }
        let text = read_pointer(&file)?;
        let first = text.lines().next().unwrap_or_default();
        if first
            .strip_prefix("ref:")
            .map(str::trim)
            .is_some_and(|named| same_branch(named, &wanted, fold))
        {
            return Ok(true);
        }
        for rebase in ["rebase-merge", "rebase-apply"] {
            if rebasing_branch(&folder.join(rebase), &wanted, fold)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// What `HEAD` says for a branch delete. Unlike a commit, a delete is fine
/// from a detached `HEAD`: it has no branch name, so no branch is checked out
/// here, and its commit is what the merge check compares with.
struct DeleteHead {
    /// The branch `HEAD` names; unset when detached.
    branch: Option<String>,
    /// The commit `HEAD` reaches; unset when unborn.
    commit: Option<ObjectId>,
}

fn head_for_delete(repository: &gix::Repository) -> Result<DeleteHead, GitWriteError> {
    let head = repository.head().map_err(unreadable)?;
    if head.is_detached() {
        let commit = repository.head_commit().map_err(unreadable)?;
        return Ok(DeleteHead {
            branch: None,
            commit: Some(commit.id),
        });
    }
    let branch = head
        .referent_name()
        .map(|name| name.as_bstr().to_string())
        .ok_or(GitWriteError::Unreadable)?;
    let commit = if head.is_unborn() {
        None
    } else {
        Some(repository.head_commit().map_err(unreadable)?.id)
    };
    Ok(DeleteHead {
        branch: Some(branch),
        commit,
    })
}

/// Refuse a delete, when names are compared without case, unless exactly one
/// stored branch has the name, spelled as asked. A loose lookup of `Topic`
/// opens the file of `topic` there, so the delete would remove a branch
/// spelled otherwise, and two stored names that differ only by case cannot
/// be told apart.
fn refuse_folded_name(repository: &gix::Repository, name: &FullName) -> Result<(), GitWriteError> {
    let wanted: &[u8] = name.as_bstr().as_ref();
    let names = branch_names(repository)?;
    if !names.iter().any(|existing| existing.as_slice() == wanted) {
        return Err(GitWriteError::BranchMissing);
    }
    let same = names
        .iter()
        .filter(|existing| existing.eq_ignore_ascii_case(wanted))
        .count();
    if same > 1 {
        return Err(GitWriteError::Refused);
    }
    Ok(())
}

/// What deleting a branch finds: the tip, after every check. With
/// `expected_tip` set, a tip that differs is [`GitWriteError::Changed`], and
/// is reported before the merge check, which a moved tip may also fail.
fn find_deletable(
    opened: &Opened,
    branch: &str,
    expected_tip: Option<&str>,
) -> Result<(FullName, ObjectId), GitWriteError> {
    let repository = opened.repository();
    let name = full_name(branch)?;
    let fold = opened.settings.ignorecase();
    let tip = reference_id(repository, &name)?.ok_or(GitWriteError::BranchMissing)?;
    if fold {
        refuse_folded_name(repository, &name)?;
    }
    let head = head_for_delete(repository)?;
    let wanted = name.as_bstr().to_string();
    if head
        .branch
        .as_deref()
        .is_some_and(|branch| same_branch(branch, &wanted, fold))
        || checked_out_elsewhere(&opened.contained.common_dir, &name, fold)?
    {
        return Err(GitWriteError::BranchCheckedOut);
    }
    if expected_tip.is_some_and(|expected| !matches_id(tip, expected)) {
        return Err(GitWriteError::Changed);
    }
    let head_commit = head.commit.ok_or(GitWriteError::UnbornHead)?;
    // The tip must be a commit, and reachable from `HEAD`, as `git branch -d`.
    repository.find_commit(tip).map_err(unreadable)?;
    if tip != head_commit {
        let base = repository
            .merge_base(tip, head_commit)
            .map_err(unreadable)?
            .map(gix::Id::detach);
        if base != Some(tip) {
            return Err(GitWriteError::BranchNotMerged);
        }
    }
    Ok((name, tip))
}

/// Read what deleting `branch` depends on.
pub(super) fn prepare_delete(opened: &Opened, branch: &str) -> Result<Prepared, GitWriteError> {
    let (name, tip) = find_deletable(opened, branch, None)?;
    Ok(Prepared {
        review: Review::BranchDelete {
            branch: name.as_bstr().to_string(),
            tip: tip.to_string(),
        },
        expectations: Expectations::BranchDelete {
            tip: tip.to_string(),
        },
    })
}

/// Delete `branch` if it still points at `tip` and is still merged.
pub(super) fn apply_delete(
    opened: &Opened,
    branch: &str,
    tip: &str,
    identity: &GitIdentity,
) -> Result<Applied, GitWriteError> {
    let (name, now) = find_deletable(opened, branch, Some(tip))?;
    if !matches_id(now, tip) {
        return Err(GitWriteError::Changed);
    }
    let edit = RefEdit {
        change: Change::Delete {
            expected: PreviousValue::MustExistAndMatch(Target::Object(now)),
            log: RefLog::AndReference,
        },
        name: name.clone(),
        deref: false,
    };
    edit_reference(opened.repository(), edit, identity)?;
    Ok(Applied::Branch {
        reference: name.as_bstr().to_string(),
        id: now.to_string(),
    })
}
