//! Session worktrees (ADR-0164): adding a linked worktree on a new branch
//! from the main branch, removing it, and reading and writing inside it with
//! the parent's `.git` as the recorded common folder. The `git` oracle checks
//! what the engine wrote when it is installed.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::test_support::{commit, git, git_available, identity, stage, with_commit, write};
use super::*;

fn add_request(branch: &str, destination: &Path) -> WorktreeAddRequest {
    WorktreeAddRequest {
        branch: branch.to_owned(),
        destination: destination.to_path_buf(),
    }
}

/// A parent repository with one commit and an empty destination folder.
fn scene() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (temp, work) = with_commit();
    let destination = temp.path().join("worktrees").join("work-topic");
    fs::create_dir_all(&destination).expect("destination");
    (temp, work, destination)
}

fn head_id(work: &Path, reference: &str) -> String {
    let repository = gix::open_opts(work, gix::open::Options::isolated()).expect("open");
    repository
        .find_reference(reference)
        .expect("reference")
        .peel_to_commit()
        .expect("commit")
        .id
        .to_string()
}

#[test]
fn a_worktree_is_added_on_a_new_branch_from_the_main_branch() {
    let (_temp, work, destination) = scene();
    let identity = identity();
    let added = add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        Some(&identity),
        &AtomicBool::new(false),
    )
    .expect("added");
    assert_eq!(added.branch, "refs/heads/omgcode/topic");
    assert_eq!(added.base, "refs/heads/main");
    assert_eq!(added.commit, head_id(&work, "refs/heads/main"));
    assert_eq!(
        fs::read(destination.join("a.txt")).expect("checked out"),
        b"one\ntwo\n"
    );
    assert!(destination.join(".git").is_file());
    if git_available() {
        assert_eq!(git(&destination, &["status", "--porcelain"]), "");
        assert_eq!(
            git(&destination, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
            "omgcode/topic"
        );
        let list = git(&work, &["worktree", "list", "--porcelain"]);
        assert!(list.contains("branch refs/heads/omgcode/topic"), "{list}");
    }
}

#[test]
fn origin_head_is_preferred_over_the_local_main_branch() {
    let (_temp, work, destination) = scene();
    let first = head_id(&work, "refs/heads/main");
    write(&work, "b.txt", b"later\n");
    stage(&work, &["b.txt"]);
    commit(&work, "second");
    // The remote's default branch is still at the first commit.
    let remotes = work.join(".git/refs/remotes/origin");
    fs::create_dir_all(&remotes).expect("remotes");
    fs::write(remotes.join("trunk"), format!("{first}\n")).expect("origin/trunk");
    fs::write(remotes.join("HEAD"), "ref: refs/remotes/origin/trunk\n").expect("origin/HEAD");
    let added = add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        None,
        &AtomicBool::new(false),
    )
    .expect("added");
    assert_eq!(added.base, "refs/remotes/origin/trunk");
    assert_eq!(added.commit, first);
    assert!(!destination.join("b.txt").exists());
}

/// A worktree's own branch at an `origin` base ahead of the local `HEAD`
/// holds no commit of its own, so its removal deletes it, also with no
/// identity; a branch that is not the folder's own keeps the merged rule.
#[test]
fn a_worktrees_own_branch_at_a_base_ahead_of_head_goes_with_it() {
    let (temp, work, _) = scene();
    let first = head_id(&work, "refs/heads/main");
    write(&work, "b.txt", b"later\n");
    stage(&work, &["b.txt"]);
    commit(&work, "second");
    let second = head_id(&work, "refs/heads/main");
    let remotes = work.join(".git/refs/remotes/origin");
    fs::create_dir_all(&remotes).expect("remotes");
    fs::write(remotes.join("main"), format!("{second}\n")).expect("origin/main");
    fs::write(work.join(".git/refs/heads/main"), format!("{first}\n")).expect("main");
    let destination = temp.path().join("worktrees").join("work-topic-a1b2c3");
    fs::create_dir_all(&destination).expect("destination");
    let added = add_worktree(
        &work,
        &add_request("omgcode/topic-a1b2c3", &destination),
        None,
        &AtomicBool::new(false),
    )
    .expect("added");
    assert_eq!(added.commit, second);
    let removed = remove_worktree(
        &work,
        &WorktreeRemoveRequest {
            worktree: destination,
            delete_branch: Some("omgcode/topic-a1b2c3".to_owned()),
        },
        None,
    )
    .expect("removed");
    assert_eq!(removed.branch, BranchOutcome::Deleted);
    assert!(!work.join(".git/refs/heads/omgcode/topic-a1b2c3").exists());

    let other = temp.path().join("worktrees").join("work-other");
    fs::create_dir_all(&other).expect("destination");
    add_worktree(
        &work,
        &add_request("omgcode/other", &other),
        None,
        &AtomicBool::new(false),
    )
    .expect("added");
    let removed = remove_worktree(
        &work,
        &WorktreeRemoveRequest {
            worktree: other,
            delete_branch: Some("omgcode/other".to_owned()),
        },
        None,
    )
    .expect("removed");
    assert_eq!(removed.branch, BranchOutcome::KeptNoIdentity);
}

#[test]
fn a_worktree_is_added_without_an_identity_and_writes_no_branch_log() {
    let (_temp, work, destination) = scene();
    add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        None,
        &AtomicBool::new(false),
    )
    .expect("added");
    assert!(!work.join(".git/logs/refs/heads/omgcode/topic").exists());
    assert!(destination.join("a.txt").is_file());
}

/// A parent whose `objects/info/alternates` is an empty file, as Claude
/// Code's sandbox leaves it, gets a worktree; before ADR-0165 the add was
/// refused as `git_refused`.
#[test]
fn a_worktree_is_added_when_the_parent_has_an_empty_alternates_file() {
    let (_temp, work, destination) = scene();
    let info = work.join(".git/objects/info");
    fs::create_dir_all(&info).expect("info");
    fs::write(info.join("alternates"), b"").expect("alternates");
    let added = add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        Some(&identity()),
        &AtomicBool::new(false),
    )
    .expect("added");
    assert_eq!(added.commit, head_id(&work, "refs/heads/main"));
}

#[test]
fn an_existing_branch_or_a_used_folder_is_refused_and_nothing_changes() {
    let (_temp, work, destination) = scene();
    let interrupt = AtomicBool::new(false);
    assert_eq!(
        add_worktree(&work, &add_request("main", &destination), None, &interrupt),
        Err(GitWriteError::BranchExists)
    );
    assert_eq!(fs::read_dir(&destination).expect("dir").count(), 0);
    write(&destination, "stray.txt", b"x");
    assert_eq!(
        add_worktree(
            &work,
            &add_request("omgcode/topic", &destination),
            None,
            &interrupt
        ),
        Err(GitWriteError::WorktreeDestination)
    );
    assert!(!work.join(".git/refs/heads/omgcode").exists());
    assert_eq!(
        add_worktree(&work, &add_request("-bad", &destination), None, &interrupt),
        Err(GitWriteError::InvalidArgument)
    );
}

#[test]
fn a_repository_without_a_main_branch_is_refused() {
    let (_temp, work, destination) = scene();
    let heads = work.join(".git/refs/heads");
    fs::rename(heads.join("main"), heads.join("trunk")).expect("rename");
    fs::write(work.join(".git/HEAD"), "ref: refs/heads/trunk\n").expect("HEAD");
    assert_eq!(
        add_worktree(
            &work,
            &add_request("omgcode/topic", &destination),
            None,
            &AtomicBool::new(false)
        ),
        Err(GitWriteError::WorktreeBaseMissing)
    );
}

#[test]
fn reads_and_writes_inside_a_worktree_need_the_recorded_common_folder() {
    let (_temp, work, destination) = scene();
    let identity = identity();
    add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        Some(&identity),
        &AtomicBool::new(false),
    )
    .expect("added");
    let common = work.join(".git");
    let status = crate::git_read::GitReadRequest {
        operation: crate::git_read::GitReadOperation::Status,
        revision: None,
        path: None,
        staged: false,
        limit: None,
    };
    // Without the parent's `.git` the layout is outside the boundary.
    assert!(matches!(
        crate::git_read::read_repository(
            &destination,
            &destination,
            &status,
            4096,
            &AtomicBool::new(false)
        ),
        Err(crate::git_read::GitReadError::Refused(_))
    ));
    crate::git_read::read_repository_in(
        &destination,
        &destination,
        Some(&common),
        &status,
        4096,
        &AtomicBool::new(false),
    )
    .expect("status with the common folder");
    // A different common folder is refused.
    let other = tempfile::tempdir().expect("other");
    assert!(
        crate::git_read::read_repository_in(
            &destination,
            &destination,
            Some(other.path()),
            &status,
            4096,
            &AtomicBool::new(false),
        )
        .is_err()
    );

    // Stage and commit inside the worktree.
    write(&destination, "c.txt", b"new\n");
    let request = GitWriteRequest::Stage {
        paths: vec!["c.txt".to_owned()],
    };
    let prepared =
        prepare_in(&destination, &destination, Some(&common), &request).expect("prepare");
    apply_in(
        &destination,
        &destination,
        Some(&common),
        &request,
        &prepared.expectations,
        None,
    )
    .expect("stage");
    let request = GitWriteRequest::Commit {
        message: "work".to_owned(),
    };
    let prepared =
        prepare_in(&destination, &destination, Some(&common), &request).expect("prepare");
    apply_in(
        &destination,
        &destination,
        Some(&common),
        &request,
        &prepared.expectations,
        Some(&identity),
    )
    .expect("commit");
    assert_ne!(
        head_id(&work, "refs/heads/omgcode/topic"),
        head_id(&work, "refs/heads/main")
    );
}

#[test]
fn a_clean_worktree_is_removed_and_a_merged_branch_deleted() {
    let (_temp, work, destination) = scene();
    let identity = identity();
    add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        Some(&identity),
        &AtomicBool::new(false),
    )
    .expect("added");
    let removed = remove_worktree(
        &work,
        &WorktreeRemoveRequest {
            worktree: destination.clone(),
            delete_branch: Some("omgcode/topic".to_owned()),
        },
        Some(&identity),
    )
    .expect("removed");
    assert!(removed.files_removed);
    assert_eq!(removed.branch, BranchOutcome::Deleted);
    assert!(!work.join(".git/worktrees/work-topic").exists());
    if git_available() {
        let list = git(&work, &["worktree", "list", "--porcelain"]);
        assert!(!list.contains("omgcode/topic"), "{list}");
        assert_eq!(git(&work, &["branch", "--list", "omgcode/topic"]), "");
    }
}

/// A worktree still locked as `initializing` was left by an add that was
/// stopped, so it is removed with whatever it checked out; a lock with any
/// other reason is the operator's and refuses.
#[test]
fn a_worktree_left_by_a_stopped_add_is_removed_despite_its_lock() {
    let (_temp, work, destination) = scene();
    let identity = identity();
    add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        Some(&identity),
        &AtomicBool::new(false),
    )
    .expect("added");
    let lock = work.join(".git/worktrees/work-topic/locked");
    let request = WorktreeRemoveRequest {
        worktree: destination.clone(),
        delete_branch: Some("omgcode/topic".to_owned()),
    };
    fs::write(&lock, b"kept by the operator\n").expect("lock");
    assert_eq!(
        remove_worktree(&work, &request, Some(&identity)),
        Err(GitWriteError::WorktreeLocked)
    );
    assert!(destination.join("a.txt").exists());

    // As a stopped add leaves it: locked, with a file the checkout had not
    // yet recorded.
    fs::write(&lock, b"initializing\n").expect("lock");
    fs::write(destination.join("partial.txt"), b"x").expect("partial");
    let removed = remove_worktree(&work, &request, Some(&identity)).expect("removed");
    assert!(removed.files_removed);
    assert_eq!(removed.branch, BranchOutcome::Deleted);
    assert!(!work.join(".git/worktrees/work-topic").exists());
}

#[test]
fn a_dirty_worktree_is_kept_and_an_unmerged_branch_survives_removal() {
    let (_temp, work, destination) = scene();
    let identity = identity();
    add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        Some(&identity),
        &AtomicBool::new(false),
    )
    .expect("added");
    write(&destination, "untracked.txt", b"work in progress\n");
    let request = WorktreeRemoveRequest {
        worktree: destination.clone(),
        delete_branch: Some("omgcode/topic".to_owned()),
    };
    assert_eq!(
        remove_worktree(&work, &request, Some(&identity)),
        Err(GitWriteError::WorktreeDirty)
    );
    assert!(destination.join("untracked.txt").is_file());

    // Commit it on the branch: the worktree is clean, the branch unmerged.
    let common = work.join(".git");
    for request in [
        GitWriteRequest::Stage {
            paths: vec!["untracked.txt".to_owned()],
        },
        GitWriteRequest::Commit {
            message: "keep".to_owned(),
        },
    ] {
        let prepared =
            prepare_in(&destination, &destination, Some(&common), &request).expect("prepare");
        apply_in(
            &destination,
            &destination,
            Some(&common),
            &request,
            &prepared.expectations,
            Some(&identity),
        )
        .expect("apply");
    }
    let removed = remove_worktree(&work, &request, Some(&identity)).expect("removed");
    assert!(removed.files_removed);
    assert_eq!(removed.branch, BranchOutcome::KeptNotMerged);
    assert!(work.join(".git/refs/heads/omgcode/topic").is_file());
}

/// A creation that stopped after its branch and before Git listed the
/// worktree leaves an empty folder and the branch. Removing it takes the
/// branch back, with or without an identity, while it has no commit of its
/// own; without a branch asked for, it is refused as before.
#[test]
fn a_branch_left_by_a_stopped_creation_is_taken_back_when_unused() {
    let (temp, work, _) = scene();
    let destination = temp.path().join("worktrees").join("work-topic-a1b2c3");
    fs::create_dir_all(&destination).expect("destination");
    super::test_support::run(
        &work,
        &super::test_support::create_request("omgcode/topic-a1b2c3", None),
    )
    .expect("branch");
    assert!(work.join(".git/refs/heads/omgcode/topic-a1b2c3").is_file());
    let request = |branch: Option<&str>| WorktreeRemoveRequest {
        worktree: destination.clone(),
        delete_branch: branch.map(str::to_owned),
    };
    assert_eq!(
        remove_worktree(&work, &request(None), None),
        Err(GitWriteError::WorktreeMissing)
    );
    // A branch that is not this folder's own is never touched, however
    // unused: its name must end in the folder's suffix.
    super::test_support::run(
        &work,
        &super::test_support::create_request("omgcode/other-ffffff", None),
    )
    .expect("other");
    for unrelated in ["omgcode/other-ffffff", "main", "omgcode/topic"] {
        assert_eq!(
            remove_worktree(&work, &request(Some(unrelated)), None),
            Err(GitWriteError::WorktreeMissing),
            "{unrelated}"
        );
    }
    assert!(work.join(".git/refs/heads/omgcode/other-ffffff").is_file());
    let removed =
        remove_worktree(&work, &request(Some("omgcode/topic-a1b2c3")), None).expect("removed");
    assert!(removed.files_removed);
    assert_eq!(removed.branch, BranchOutcome::Deleted);
    assert!(!work.join(".git/refs/heads/omgcode/topic-a1b2c3").exists());
    assert!(destination.is_dir(), "the folder is left for core");

    // A branch with a commit of its own is kept.
    if git_available() {
        let tree = git(&work, &["rev-parse", "HEAD^{tree}"]);
        let own = git(
            &work,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit-tree",
                tree.trim(),
                "-p",
                "HEAD",
                "-m",
                "own work",
            ],
        );
        git(
            &work,
            &["update-ref", "refs/heads/omgcode/own-a1b2c3", own.trim()],
        );
        let removed =
            remove_worktree(&work, &request(Some("omgcode/own-a1b2c3")), None).expect("removed");
        assert_eq!(removed.branch, BranchOutcome::KeptNotMerged);
        assert_eq!(
            git(&work, &["rev-parse", "refs/heads/omgcode/own-a1b2c3"]).trim(),
            own.trim()
        );
    }

    // A folder with files that Git does not list is not touched.
    write(&destination, "left.txt", b"x");
    assert_eq!(
        remove_worktree(&work, &request(Some("omgcode/topic-a1b2c3")), None),
        Err(GitWriteError::WorktreeMissing)
    );
}

#[test]
fn a_folder_that_is_not_a_worktree_of_the_repository_is_refused() {
    let (temp, work, _destination) = scene();
    let stray = temp.path().join("stray");
    fs::create_dir(&stray).expect("stray");
    assert_eq!(
        remove_worktree(
            &work,
            &WorktreeRemoveRequest {
                worktree: stray,
                delete_branch: None,
            },
            None
        ),
        Err(GitWriteError::WorktreeMissing)
    );
}

/// Git for Windows refuses a worktree whose links name an extended-length
/// path, so the links are rewritten in the form Git itself writes.
#[test]
fn an_extended_length_link_is_written_in_its_ordinary_form() {
    use super::worktree::ordinary_link;
    assert_eq!(
        ordinary_link(b"gitdir: //?/R:/tmp/work/.git/worktrees/topic\n").as_deref(),
        Some(&b"gitdir: R:/tmp/work/.git/worktrees/topic\n"[..])
    );
    assert_eq!(
        ordinary_link(b"//?/C:/w/topic/.git\n").as_deref(),
        Some(&b"C:/w/topic/.git\n"[..])
    );
    assert_eq!(
        ordinary_link(b"gitdir: //?/UNC/server/share/work/.git/worktrees/topic\n").as_deref(),
        Some(&b"gitdir: //server/share/work/.git/worktrees/topic\n"[..])
    );
    // An ordinary link, and a volume path that has no ordinary form, stay.
    assert_eq!(ordinary_link(b"gitdir: C:/w/.git/worktrees/topic\n"), None);
    assert_eq!(ordinary_link(b"/home/w/.git/worktrees/topic\n"), None);
    assert_eq!(ordinary_link(b"//?/Volume{1234}/w/.git\n"), None);
}

/// The worktree's Git folder is named after its folder, with a number added
/// when that name is taken, and the links Git follows name each other.
#[test]
fn a_taken_git_folder_name_gets_a_number_and_the_links_name_each_other() {
    let (_temp, work, destination) = scene();
    fs::create_dir_all(work.join(".git/worktrees/work-topic")).expect("taken");
    add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        Some(&identity()),
        &AtomicBool::new(false),
    )
    .expect("added");
    let resolved = |path: &Path| crate::git_read::layout::resolved(path).expect("resolved");
    let git_dir = resolved(&work.join(".git/worktrees/work-topic1"));
    // Each link is in the ordinary form Git writes: `/` separators and no
    // Windows extended-length prefix, naming the other end.
    let link = fs::read_to_string(destination.join(".git")).expect("link");
    let link = link
        .trim_end()
        .strip_prefix("gitdir: ")
        .expect("gitdir prefix");
    let back = fs::read_to_string(git_dir.join("gitdir")).expect("gitdir");
    let back = back.trim_end();
    for text in [link, back] {
        assert!(!text.contains('\\') && !text.starts_with("//?/"), "{text}");
    }
    assert_eq!(resolved(Path::new(link)), git_dir);
    assert_eq!(
        resolved(Path::new(back)),
        resolved(&destination.join(".git"))
    );
    assert_eq!(
        fs::read(git_dir.join("commondir")).expect("commondir"),
        b"../..\n"
    );
    assert!(
        !git_dir.join("locked").exists(),
        "a complete add is unlocked"
    );
    assert!(git_dir.join("index").is_file());
    if git_available() {
        assert_eq!(git(&destination, &["status", "--porcelain"]), "");
    }
}

/// An add that is stopped deletes what it wrote and takes its branch back.
#[test]
fn a_stopped_add_leaves_no_git_folder_files_or_branch() {
    let (_temp, work, destination) = scene();
    assert_eq!(
        add_worktree(
            &work,
            &add_request("omgcode/topic", &destination),
            Some(&identity()),
            &AtomicBool::new(true),
        ),
        Err(GitWriteError::Unreadable)
    );
    let left: Vec<_> = fs::read_dir(work.join(".git/worktrees"))
        .expect("worktrees")
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(fs::read_dir(&destination).expect("folder").next().is_none());
    assert!(!work.join(".git/refs/heads/omgcode/topic").exists());
}

#[test]
fn a_git_folder_name_keeps_only_plain_characters() {
    assert_eq!(
        super::linked::git_dir_name("fix-login-a1b2c3"),
        "fix-login-a1b2c3"
    );
    assert_eq!(super::linked::git_dir_name("a b.c/d\u{e9}"), "a-b-c-d-");
}

/// Removal deletes a link in the worktree, never what it points at.
#[cfg(unix)]
#[test]
fn removal_deletes_a_link_and_not_what_it_points_at() {
    let (temp, work, destination) = scene();
    let identity = identity();
    add_worktree(
        &work,
        &add_request("omgcode/topic", &destination),
        Some(&identity),
        &AtomicBool::new(false),
    )
    .expect("added");
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).expect("outside");
    fs::write(outside.join("keep.txt"), b"keep").expect("keep");
    fs::create_dir(destination.join("nested")).expect("nested");
    std::os::unix::fs::symlink(&outside, destination.join("nested/link")).expect("link");
    // A stopped add's lock skips the check for untracked files, so the link
    // is removed with the rest.
    fs::write(
        work.join(".git/worktrees/work-topic/locked"),
        b"initializing\n",
    )
    .expect("lock");
    let removed = remove_worktree(
        &work,
        &WorktreeRemoveRequest {
            worktree: destination.clone(),
            delete_branch: None,
        },
        Some(&identity),
    )
    .expect("removed");
    assert!(removed.files_removed);
    assert!(outside.join("keep.txt").is_file());
    assert!(fs::read_dir(&destination).expect("folder").next().is_none());
}
