//! Create and remove a session's linked worktree in process (ADR-0164),
//! with `gix` and the steps in [`super::linked`]. No program runs: no hook,
//! no filter, no `git`.
//!
//! Both run in the confined Git worker. The host gives the worker the parent
//! repository's folders and the new worktree folder, which core created empty
//! in the worktree root, as the only writable places.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use gix::ObjectId;
use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};
use gix::refs::{FullName, Target};
use serde::{Deserialize, Serialize};

use crate::git_read::layout::Bounds;

use super::branch::{full_name, refuse_taken, validate_name};
use super::commit::signature;
use super::linked;
use super::open::{Opened, open_with};
use super::{Applied, Expectations, GitIdentity, GitWriteError, unreadable};

/// The references a new worktree may start from, in order of preference,
/// after the target of `refs/remotes/origin/HEAD`.
const BASE_CANDIDATES: [&str; 4] = [
    "refs/remotes/origin/main",
    "refs/remotes/origin/master",
    "refs/heads/main",
    "refs/heads/master",
];
/// The symbolic reference that names the remote's default branch.
const ORIGIN_HEAD: &str = "refs/remotes/origin/HEAD";
/// The longest full name of the reference a worktree may start from, which
/// the worker's reply carries back.
pub const MAX_BASE_BYTES: usize = 1024;

/// A new linked worktree on a new branch.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeAddRequest {
    /// The new branch, without `refs/heads/`.
    pub branch: String,
    /// The empty folder core created for the worktree.
    pub destination: std::path::PathBuf,
}

/// A worktree that was added.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeAdded {
    /// The new branch's full name.
    pub branch: String,
    /// The full name of the reference the branch started from.
    pub base: String,
    /// The commit the branch and the checkout are at, as hex.
    pub commit: String,
}

/// A linked worktree to remove.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeRemoveRequest {
    /// The worktree folder.
    pub worktree: std::path::PathBuf,
    /// The branch the worktree was made on, without `refs/heads/`, to delete
    /// when it is merged into the parent's `HEAD`; `None` keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branch: Option<String>,
}

/// What a removal did with the branch.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchOutcome {
    /// Not asked to delete it.
    Kept,
    /// Deleted.
    Deleted,
    /// Kept because its tip is not reachable from the parent's `HEAD`.
    KeptNotMerged,
    /// Kept because no commit identity is recorded to sign its deletion.
    KeptNoIdentity,
    /// Kept because it no longer exists or could not be checked.
    KeptUnavailable,
}

/// A worktree that was removed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeRemoved {
    /// Whether every file of the worktree folder was deleted. The folder
    /// itself may remain empty: the worker cannot delete it on Linux, where
    /// its parent is not writable, so core removes it.
    pub files_removed: bool,
    /// What happened to the branch.
    pub branch: BranchOutcome,
}

/// Overrides that give `gix` a reference-log identity, or turn the reference
/// log off when there is none, so a write never takes an identity from the
/// repository's own configuration (which the isolated open drops).
fn identity_overrides(identity: Option<&GitIdentity>) -> Vec<String> {
    // One checkout worker: the worker's tree limits count threads as
    // processes, and the linked worktree is opened with these options.
    let mut overrides = vec![String::from("checkout.workers=1")];
    match identity {
        Some(identity) => overrides.extend([
            format!("user.name={}", identity.name()),
            format!("user.email={}", identity.email()),
            format!("committer.name={}", identity.name()),
            format!("committer.email={}", identity.email()),
        ]),
        None => overrides.push(String::from("core.logAllRefUpdates=false")),
    }
    overrides
}

/// The reference a new worktree starts from and its commit.
fn resolve_base(repository: &gix::Repository) -> Result<(FullName, ObjectId), GitWriteError> {
    let mut candidates: Vec<FullName> = Vec::new();
    if let Some(head) = repository
        .try_find_reference(ORIGIN_HEAD)
        .map_err(unreadable)?
        && let Target::Symbolic(target) = &head.inner().target
        && target.as_bstr().starts_with(b"refs/remotes/origin/")
    {
        candidates.push(target.clone());
    }
    for name in BASE_CANDIDATES {
        candidates.push(FullName::try_from(name).map_err(unreadable)?);
    }
    for name in candidates {
        let Some(mut reference) = repository
            .try_find_reference(name.as_ref())
            .map_err(unreadable)?
        else {
            continue;
        };
        let commit = reference
            .peel_to_commit()
            .map_err(|_| GitWriteError::UnknownRevision)?;
        return Ok((name, commit.id));
    }
    Err(GitWriteError::WorktreeBaseMissing)
}

/// Open the parent repository, which must be a plain `<folder>/.git`.
fn open_parent(repository: &Path, identity: Option<&GitIdentity>) -> Result<Opened, GitWriteError> {
    let opened = open_with(
        repository,
        Bounds::folder(repository),
        identity_overrides(identity),
    )?;
    if opened.contained.git_dir != opened.contained.common_dir {
        // A worktree is made from an ordinary workspace only.
        return Err(GitWriteError::Refused);
    }
    Ok(opened)
}

/// Create `request.branch` at the tip of the main branch and add a linked
/// worktree on it at `request.destination`, an empty folder.
///
/// The branch is created with a compare-and-swap that requires it to be
/// absent. When the worktree cannot be added, the branch is deleted again if
/// it still points where it was created.
///
/// # Errors
///
/// [`GitWriteError::WorktreeBaseMissing`] when no main branch is found,
/// [`GitWriteError::BranchExists`], [`GitWriteError::WorktreeDestination`]
/// for a destination that is not an empty folder, and any other
/// [`GitWriteError`].
pub fn add_worktree(
    repository: &Path,
    request: &WorktreeAddRequest,
    identity: Option<&GitIdentity>,
    should_interrupt: &AtomicBool,
) -> Result<WorktreeAdded, GitWriteError> {
    validate_name(&request.branch)?;
    check_empty_destination(&request.destination)?;
    // The folder outlives a failed add, so core can revoke its grant.
    let _pin = pin_folder(&request.destination)?;
    let opened = open_parent(repository, identity)?;
    let repo = opened.repository();
    let name = full_name(&request.branch)?;
    refuse_taken(repo, &name, opened.settings.ignorecase())?;
    let (base, commit) = create_branch_at_base(repo, &name, identity)?;
    let tree = repo
        .find_commit(commit)
        .and_then(|found| found.tree_id())
        .map_err(super::unreadable)
        .map(gix::Id::detach);
    let added = tree.and_then(|tree| {
        linked::add(
            repo,
            &opened.contained.common_dir,
            &request.destination,
            &name,
            tree,
            should_interrupt,
        )
    });
    if let Err(error) = added {
        // What the add wrote is already deleted. Take the branch back too.
        let _ = take_back_branch(repo, name, commit, identity);
        return Err(error);
    }
    Ok(WorktreeAdded {
        branch: name.as_bstr().to_string(),
        base: base.as_bstr().to_string(),
        commit: commit.to_string(),
    })
}

/// Attempts at creating the branch while the base stays where it was read.
const BASE_ATTEMPTS: usize = 3;

/// Create the branch `name` at the base's commit, and return the base and
/// the commit. The base is read again after the branch is created: when it
/// still names the same commit, the branch was created at the base's tip as
/// it stood at that moment. When it moved in between, the branch is taken
/// back and the creation retried, and after [`BASE_ATTEMPTS`] the add is
/// refused as [`GitWriteError::Changed`].
fn create_branch_at_base(
    repo: &gix::Repository,
    name: &FullName,
    identity: Option<&GitIdentity>,
) -> Result<(FullName, ObjectId), GitWriteError> {
    for _ in 0..BASE_ATTEMPTS {
        let (base, commit) = resolve_base(repo)?;
        // Refused before anything changes, so the reply can always carry it.
        if base.as_bstr().len() > MAX_BASE_BYTES {
            return Err(GitWriteError::WorktreeBaseMissing);
        }
        let edit = RefEdit {
            change: Change::Update {
                log: LogChange {
                    mode: RefLog::AndReference,
                    force_create_reflog: false,
                    message: format!("branch: Created from {}", base.as_bstr()).into(),
                },
                expected: PreviousValue::MustNotExist,
                new: Target::Object(commit),
            },
            name: name.clone(),
            deref: false,
        };
        edit_reference(repo, edit, identity)?;
        if resolve_base(repo).is_ok_and(|now| now == (base.clone(), commit)) {
            return Ok((base, commit));
        }
        // A branch that cannot be taken back, because another writer changed
        // it, ends the attempts: retrying would only find it taken. Core's
        // cleanup takes back a branch with no commit of its own.
        if !take_back_branch(repo, name.clone(), commit, identity) {
            return Err(GitWriteError::Changed);
        }
    }
    Err(GitWriteError::Changed)
}

/// Delete the new branch `name` again, only if it still points at `commit`,
/// and say whether it was deleted. The add failed either way; a branch that
/// cannot be deleted is left for the operator, who sees the add fail.
fn take_back_branch(
    repo: &gix::Repository,
    name: FullName,
    commit: ObjectId,
    identity: Option<&GitIdentity>,
) -> bool {
    let undo = RefEdit {
        change: Change::Delete {
            expected: PreviousValue::MustExistAndMatch(Target::Object(commit)),
            log: RefLog::AndReference,
        },
        name,
        deref: false,
    };
    edit_reference(repo, undo, identity).is_ok()
}

/// The link file `text` with an extended-length path in its ordinary form:
/// `//?/C:/x` becomes `C:/x` and `//?/UNC/server/share/x` becomes
/// `//server/share/x`, after an optional `gitdir: ` prefix. `None` when the
/// path has no such prefix, or another kind (`//?/Volume{...}`), which is
/// left alone.
pub(super) fn ordinary_link(text: &[u8]) -> Option<Vec<u8>> {
    const VERBATIM: &[u8] = b"//?/";
    let (prefix, path) = match text.strip_prefix(b"gitdir: ") {
        Some(path) => (&b"gitdir: "[..], path),
        None => (&b""[..], text),
    };
    let rest = path.strip_prefix(VERBATIM)?;
    let ordinary: Vec<u8> = if let Some(unc) = rest.strip_prefix(b"UNC/") {
        [&b"//"[..], unc].concat()
    } else if rest.len() >= 3 && rest[0].is_ascii_alphabetic() && &rest[1..3] == b":/" {
        rest.to_vec()
    } else {
        return None;
    };
    Some([prefix, &ordinary[..]].concat())
}

/// Remove the linked worktree at `request.worktree`, refusing one with
/// modified or untracked files, an initialized submodule, or a lock, and
/// then delete the branch when asked and when it is merged into the parent's
/// `HEAD`.
///
/// # Errors
///
/// [`GitWriteError::WorktreeMissing`] when the folder is not a linked
/// worktree of the repository, [`GitWriteError::WorktreeDirty`],
/// [`GitWriteError::WorktreeLocked`], and any other [`GitWriteError`].
pub fn remove_worktree(
    repository: &Path,
    request: &WorktreeRemoveRequest,
    identity: Option<&GitIdentity>,
) -> Result<WorktreeRemoved, GitWriteError> {
    if let Some(branch) = &request.delete_branch {
        validate_name(branch)?;
    }
    let opened = open_parent(repository, identity)?;
    let repo = opened.repository();
    let wanted = crate::git_read::layout::resolved(&request.worktree)?;
    let Some(proxy) = find_worktree(repo, &wanted)? else {
        // Git no longer lists the worktree, or never did: a creation that
        // stopped after its branch, or a removal that stopped after Git's
        // entry. An empty folder holds nothing to lose; its branch is taken
        // back when it has no commit of its own.
        return match &request.delete_branch {
            Some(branch) if is_empty_folder(&wanted) && names_its_folder(branch, &wanted) => {
                Ok(WorktreeRemoved {
                    files_removed: true,
                    branch: take_back_unused_branch(&opened, branch, identity),
                })
            }
            _ => Err(GitWriteError::WorktreeMissing),
        };
    };
    // A worktree is locked as `initializing` while it is added, and unlocked
    // once the checkout is complete, so that lock is left only by an add
    // that was stopped: a worker that was killed, timed out, or crashed. No
    // session ever used such a worktree (core creates its session only
    // after the add), so it is removed with whatever the add checked out.
    // Any other lock is the operator's and refuses.
    let interrupted_add = proxy
        .lock_reason()
        .is_some_and(|reason| reason == linked::ADD_LOCK);
    if proxy.is_locked() && !interrupted_add {
        return Err(GitWriteError::WorktreeLocked);
    }
    let git_dir = crate::git_read::layout::resolved(proxy.git_dir())?;
    // The folder stays for core, which on Windows revokes the container's
    // grant on it first and then removes it (ADR-0164).
    let _pin = pin_folder(&wanted)?;
    // An earlier removal deleted the files, the `.git` link among them, but
    // not Git's entry, which still names this folder. The empty folder holds
    // nothing to lose.
    if is_empty_folder(&wanted) {
        linked::remove(&wanted, &git_dir).map_err(super::unreadable)?;
        let branch = match &request.delete_branch {
            None => BranchOutcome::Kept,
            Some(branch) => delete_branch_after(&opened, branch, &wanted, identity),
        };
        return Ok(WorktreeRemoved {
            files_removed: true,
            branch,
        });
    }
    // The folder's `.git` link must name the Git folder that names it, which
    // the contained open proves, before anything in it is deleted.
    let worktree = open_with(
        &wanted,
        Bounds {
            folder: &wanted,
            common: Some(&opened.contained.common_dir),
        },
        identity_overrides(identity),
    )
    .map_err(|_| GitWriteError::WorktreeMissing)?;
    if worktree.contained.git_dir != git_dir {
        return Err(GitWriteError::WorktreeMissing);
    }
    if !interrupted_add {
        linked::refuse_changes(&worktree)?;
    }
    drop(worktree);
    let removal = linked::remove(&wanted, &git_dir);
    // The folder itself cannot be removed inside the sandbox on Linux, which
    // grants no change to the worktree root, so the files are checked here
    // and core removes the empty folder. A removal that failed counts only
    // when the folder is empty and the registration is gone.
    let files_removed = match std::fs::read_dir(&wanted) {
        Ok(mut entries) => entries.next().is_none(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    };
    if removal.is_err() && (!files_removed || still_registered(repo, &wanted)?) {
        return Err(GitWriteError::Unreadable);
    }
    let branch = match &request.delete_branch {
        None => BranchOutcome::Kept,
        Some(_) if !files_removed => BranchOutcome::Kept,
        Some(branch) => delete_branch_after(&opened, branch, &wanted, identity),
    };
    Ok(WorktreeRemoved {
        files_removed,
        branch,
    })
}

/// A folder held open so that it cannot be deleted while this lives. On
/// Windows the handle does not share delete access; elsewhere the sandbox
/// grants no change to the worktree root, so nothing is held.
struct FolderPin {
    #[cfg(windows)]
    _handle: std::fs::File,
}

#[cfg(windows)]
fn pin_folder(folder: &Path) -> Result<FolderPin, GitWriteError> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let handle = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .map_err(|_| GitWriteError::Unreadable)?;
    Ok(FolderPin { _handle: handle })
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
const fn pin_folder(_folder: &Path) -> Result<FolderPin, GitWriteError> {
    Ok(FolderPin {})
}

/// Whether `folder` is an existing, empty folder.
fn is_empty_folder(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none())
}

/// The registration of the linked worktree at `wanted`, if any.
fn find_worktree<'repo>(
    repo: &'repo gix::Repository,
    wanted: &Path,
) -> Result<Option<gix::worktree::Proxy<'repo>>, GitWriteError> {
    for proxy in repo.worktrees().map_err(unreadable)? {
        let Ok(base) = proxy.base() else {
            continue;
        };
        if crate::git_read::layout::resolved(&base).ok().as_deref() == Some(wanted) {
            return Ok(Some(proxy));
        }
    }
    Ok(None)
}

/// Whether the repository still lists a linked worktree at `wanted`.
fn still_registered(repo: &gix::Repository, wanted: &Path) -> Result<bool, GitWriteError> {
    find_worktree(repo, wanted).map(|found| found.is_some())
}

/// Delete `branch` once the worktree at `folder` is removed. The
/// worktree's own branch (see [`names_its_folder`]) goes when nothing would
/// be lost: it is checked out nowhere and its tip is reachable from `HEAD`
/// or the base, so a branch at an `origin` base that the local branch has
/// not caught up with goes too, with or without an identity. Any other
/// branch goes only when it is merged into `HEAD`, as a model branch delete
/// would.
fn delete_branch_after(
    opened: &Opened,
    branch: &str,
    folder: &Path,
    identity: Option<&GitIdentity>,
) -> BranchOutcome {
    if names_its_folder(branch, folder) {
        take_back_unused_branch(opened, branch, identity)
    } else {
        delete_merged_branch(opened, branch, identity)
    }
}

/// Delete `branch` if it is merged into `HEAD`, as `git branch -d` would.
fn delete_merged_branch(
    opened: &Opened,
    branch: &str,
    identity: Option<&GitIdentity>,
) -> BranchOutcome {
    let Some(identity) = identity else {
        return BranchOutcome::KeptNoIdentity;
    };
    let tip = match super::branch::prepare_delete(opened, branch) {
        Ok(super::Prepared {
            expectations: Expectations::BranchDelete { tip },
            ..
        }) => tip,
        Err(GitWriteError::BranchNotMerged) => return BranchOutcome::KeptNotMerged,
        _ => return BranchOutcome::KeptUnavailable,
    };
    match super::branch::apply_delete(opened, branch, &tip, identity) {
        Ok(Applied::Branch { .. }) => BranchOutcome::Deleted,
        Err(GitWriteError::BranchNotMerged) => BranchOutcome::KeptNotMerged,
        _ => BranchOutcome::KeptUnavailable,
    }
}

/// Whether `branch` is the one core named with the worktree folder `folder`:
/// `omgcode/<slug>-<hex>`, whose six-digit suffix ends the folder's name as
/// `-<hex>`. Core creates the folder exclusively and records both together
/// (ADR-0164), so a branch that matches is that worktree's own.
fn names_its_folder(branch: &str, folder: &Path) -> bool {
    let Some((_, suffix)) = branch
        .strip_prefix("omgcode/")
        .and_then(|rest| rest.rsplit_once('-'))
    else {
        return false;
    };
    suffix.len() == 6
        && suffix
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        && folder
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(&format!("-{suffix}")))
}

/// Delete `branch` when it has no commit of its own, which nothing else
/// holds: its tip is reachable from `HEAD` or from the base a new worktree
/// starts at, and no worktree has it checked out. Unlike
/// [`delete_merged_branch`] it needs no identity, as the take-back of a
/// failed add does not; the reflog is written only with one.
fn take_back_unused_branch(
    opened: &Opened,
    branch: &str,
    identity: Option<&GitIdentity>,
) -> BranchOutcome {
    let repo = opened.repository();
    let Ok(name) = full_name(branch) else {
        return BranchOutcome::KeptUnavailable;
    };
    let tip = match super::branch::reference_id(repo, &name) {
        Ok(Some(tip)) => tip,
        // Already gone: nothing is left to take back.
        Ok(None) => return BranchOutcome::Deleted,
        Err(_) => return BranchOutcome::KeptUnavailable,
    };
    let fold = opened.settings.ignorecase();
    if !matches!(
        super::branch::checked_out_elsewhere(&opened.contained.common_dir, &name, fold),
        Ok(false)
    ) {
        return BranchOutcome::KeptUnavailable;
    }
    let head = repo.head_id().ok().map(gix::Id::detach);
    let base = resolve_base(repo).ok().map(|(_, commit)| commit);
    let reachable = |from: ObjectId| {
        from == tip
            || repo
                .merge_base(tip, from)
                .ok()
                .flatten()
                .is_some_and(|merge| merge.detach() == tip)
    };
    if !head.into_iter().chain(base).any(reachable) {
        return BranchOutcome::KeptNotMerged;
    }
    let undo = RefEdit {
        change: Change::Delete {
            expected: PreviousValue::MustExistAndMatch(Target::Object(tip)),
            log: RefLog::AndReference,
        },
        name,
        deref: false,
    };
    match edit_reference(repo, undo, identity) {
        Ok(()) => BranchOutcome::Deleted,
        Err(_) => BranchOutcome::KeptUnavailable,
    }
}

/// Refuse a destination that is not an existing, empty folder reached
/// without a link.
fn check_empty_destination(destination: &Path) -> Result<(), GitWriteError> {
    let metadata =
        std::fs::symlink_metadata(destination).map_err(|_| GitWriteError::WorktreeDestination)?;
    if !metadata.file_type().is_dir() {
        return Err(GitWriteError::WorktreeDestination);
    }
    let mut entries =
        std::fs::read_dir(destination).map_err(|_| GitWriteError::WorktreeDestination)?;
    if entries.next().is_some() {
        return Err(GitWriteError::WorktreeDestination);
    }
    Ok(())
}

/// Apply one reference edit, with `identity` in its log, or with no log when
/// there is no identity.
fn edit_reference(
    repository: &gix::Repository,
    edit: RefEdit,
    identity: Option<&GitIdentity>,
) -> Result<(), GitWriteError> {
    let signature = identity.map(signature);
    let mut buffer = gix::date::parse::TimeBuf::default();
    let committer = signature
        .as_ref()
        .map(|signature| signature.to_ref(&mut buffer));
    repository
        .edit_references_as([edit], committer)
        .map(|_| ())
        .map_err(|error| {
            if error.is_conflict() {
                GitWriteError::BranchExists
            } else {
                GitWriteError::Unreadable
            }
        })
}
