use super::*;

#[test]
fn a_slug_keeps_ascii_letters_and_digits() {
    assert_eq!(slug("Fix the Login bug!", "x"), "fix-the-login-bug");
    assert_eq!(slug("  --Ünïcode__ name  ", "x"), "n-code-name");
    assert_eq!(slug("日本語", "session"), "session");
    assert_eq!(slug("", "session"), "session");
    let long = slug(&"a".repeat(100), "x");
    assert_eq!(long.len(), MAX_SLUG_BYTES);
}

#[test]
fn a_new_folder_and_branch_share_a_suffix_and_a_clash_is_retried() {
    let temp = tempfile::tempdir().expect("temp");
    let (path, branch) =
        create_folder(temp.path(), "repo", "topic", |_| false, suffix).expect("folder");
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("name");
    let random = branch.strip_prefix("omgcode/topic-").expect("branch");
    assert_eq!(random.len(), SUFFIX_HEX);
    assert_eq!(name, format!("repo-topic-{random}"));
    assert!(path.is_dir());
    assert!(crate::git_write::validate_branch_name(&branch).is_ok());

    // A folder that already exists is never reused or changed: the next
    // suffix is tried, and the branch takes the folder's suffix. A root of
    // its own keeps the random suffix above out of the way.
    let clash = tempfile::tempdir().expect("temp");
    let taken = clash.path().join("repo-topic-aaaaaa");
    std::fs::create_dir(&taken).expect("taken");
    std::fs::write(taken.join("marker"), b"keep").expect("marker");
    let mut offered = ["aaaaaa", "bbbbbb"].into_iter().map(str::to_owned);
    let (path, branch) = create_folder(
        clash.path(),
        "repo",
        "topic",
        |_| false,
        || offered.next().expect("a suffix"),
    )
    .expect("retried");
    assert_eq!(path, clash.path().join("repo-topic-bbbbbb"));
    assert_eq!(branch, "omgcode/topic-bbbbbb");
    assert_eq!(
        std::fs::read(taken.join("marker")).expect("marker"),
        b"keep"
    );
    assert_eq!(std::fs::read_dir(&taken).expect("taken").count(), 1);

    // A suffix whose branch exists is skipped too, and creates no folder.
    let mut offered = ["cccccc", "dddddd"].into_iter().map(str::to_owned);
    let (path, branch) = create_folder(
        clash.path(),
        "repo",
        "topic",
        |branch| branch == "omgcode/topic-cccccc",
        || offered.next().expect("a suffix"),
    )
    .expect("retried");
    assert_eq!(branch, "omgcode/topic-dddddd");
    assert_eq!(path, clash.path().join("repo-topic-dddddd"));
    assert!(!clash.path().join("repo-topic-cccccc").exists());

    // Every suffix taken is refused.
    assert!(
        create_folder(
            clash.path(),
            "repo",
            "topic",
            |_| false,
            || "aaaaaa".to_owned()
        )
        .is_err()
    );
}

/// A branch is found as a loose reference or a `packed-refs` line, and a
/// name that is only a prefix of another is not.
#[test]
fn a_branch_is_found_loose_or_packed() {
    let temp = tempfile::tempdir().expect("temp");
    let git = temp.path().join(".git");
    std::fs::create_dir_all(git.join("refs/heads/omgcode")).expect("refs");
    let common = DirectoryRecord::capture(&git).expect("record");
    assert!(!branch_exists(&common, "omgcode/topic-aaaaaa"));
    std::fs::write(git.join("refs/heads/omgcode/topic-aaaaaa"), b"0\n").expect("loose");
    assert!(branch_exists(&common, "omgcode/topic-aaaaaa"));
    std::fs::write(
        git.join("packed-refs"),
        b"# pack-refs with: peeled fully-peeled sorted\r\n\
          1111111111111111111111111111111111111111 refs/heads/omgcode/topic-bbbbbb\r\n",
    )
    .expect("packed");
    assert!(branch_exists(&common, "omgcode/topic-bbbbbb"));
    assert!(!branch_exists(&common, "omgcode/topic-bbb"));
    assert!(!branch_exists(&common, "topic-bbbbbb"));
}

#[test]
fn an_error_code_names_the_refusal() {
    assert_eq!(
        SessionWorktreeError::Control(ControlError::Worktree(
            crate::control::WorktreeRefusal::ParentNotRepository
        ))
        .code(),
        crate::control::WorktreeRefusal::ParentNotRepository.code()
    );
    assert_eq!(
        SessionWorktreeError::from(GitWorkerError::Write(
            crate::git_write::GitWriteError::WorktreeDirty
        ))
        .code(),
        "git_worktree_dirty"
    );
    assert_eq!(
        SessionWorktreeError::from(GitWorkerError::Cancelled).code(),
        "cancelled"
    );
    // A cancellation before the worker started is still a cancellation.
    assert_eq!(
        SessionWorktreeError::from(GitWorkerError::NotStarted(Box::new(
            GitWorkerError::Cancelled
        )))
        .code(),
        "cancelled"
    );
    assert_eq!(
        SessionWorktreeError::from(GitWorkerError::NotStarted(Box::new(GitWorkerError::Write(
            crate::git_write::GitWriteError::WorktreeDirty
        ))))
        .code(),
        "git_worktree_dirty"
    );
    assert_eq!(
        SessionWorktreeError::CleanupIncomplete {
            failure: Box::new(SessionWorktreeError::Cancelled),
            workspace: crate::policy::WorkspaceId::fresh(),
        }
        .code(),
        "worktree_cleanup_incomplete"
    );
    let kept = SessionWorktreeError::BranchKept {
        failure: Box::new(SessionWorktreeError::Cancelled),
        branch: "omgcode/topic-a1b2c3".to_owned(),
    };
    assert_eq!(kept.code(), "worktree_branch_kept");
    assert!(kept.to_string().contains("omgcode/topic-a1b2c3"), "{kept}");
}

/// A failed creation is taken back only when the worker left nothing: files
/// in the folder or Git's entry for it keep the registration, which the
/// failure then names, for `omgcode workspace remove-worktree`.
#[test]
fn a_failed_creation_keeps_its_registration_while_anything_is_left() {
    let temp = tempfile::tempdir().expect("temp");
    let data = temp.path().join("data");
    let root = temp.path().join("projects");
    let parent_folder = root.join("app");
    std::fs::create_dir_all(parent_folder.join(".git")).expect("parent");
    let mut control = ControlStore::open(&data).expect("store");
    control.set_development_root(&root, 0).expect("root");
    let revision = control.revision();
    let parent = control
        .register_workspace(&parent_folder, revision)
        .expect("parent")
        .id();
    let worktree_root = control.prepare_worktree_root().expect("worktree root");
    let folder = worktree_root
        .live_path()
        .expect("root path")
        .join("app-topic");
    std::fs::create_dir(&folder).expect("folder");
    let common = control.parent_common_git(parent).expect("common");
    let revision = control.revision();
    let child = control
        .register_worktree(
            parent,
            &worktree_root,
            &folder,
            &common,
            "omgcode/topic",
            revision,
        )
        .expect("worktree")
        .id();
    drop(control);
    let registered = |id| {
        ControlStore::open(&data)
            .expect("store")
            .worktree(id)
            .is_some()
    };
    let failure = || SessionWorktreeError::Incomplete("the add failed");

    // A file the worker left keeps the registration and the folder.
    std::fs::write(folder.join("left.txt"), b"x").expect("file");
    match undone(
        &data,
        Path::new("/nonexistent/omgcode"),
        child,
        failure(),
        BranchAfter::Untouched,
    ) {
        SessionWorktreeError::CleanupIncomplete { workspace, .. } => assert_eq!(workspace, child),
        other => panic!("expected an incomplete cleanup: {other:?}"),
    }
    assert!(registered(child));
    std::fs::remove_file(folder.join("left.txt")).expect("remove");

    // So does Git's entry for the worktree.
    let entry = parent_folder
        .join(".git")
        .join("worktrees")
        .join("app-topic");
    std::fs::create_dir_all(&entry).expect("entry");
    std::fs::write(
        entry.join("gitdir"),
        format!("{}\n", folder.join(".git").display()),
    )
    .expect("link");
    assert!(matches!(
        undone(
            &data,
            Path::new("/nonexistent/omgcode"),
            child,
            failure(),
            BranchAfter::Untouched,
        ),
        SessionWorktreeError::CleanupIncomplete { .. }
    ));
    assert!(registered(child));
    std::fs::remove_dir_all(&entry).expect("prune");

    // Nothing left: the failure is reported as it was, the folder is removed,
    // and the workspace unregistered.
    assert!(matches!(
        undone(
            &data,
            Path::new("/nonexistent/omgcode"),
            child,
            failure(),
            BranchAfter::Untouched,
        ),
        SessionWorktreeError::Incomplete("the add failed")
    ));
    assert!(!folder.exists());
    assert!(!registered(child));
}

/// The trusted CLI's removal needs every session of the worktree archived,
/// as the desktop's does; sessions of other workspaces do not count.
#[test]
fn removal_needs_every_session_of_the_worktree_archived() {
    use crate::session::SessionJournal;
    let temp = tempfile::tempdir().expect("temp");
    let data = temp.path().join("data");
    let folder = temp.path().join("worktree");
    std::fs::create_dir_all(&folder).expect("folder");
    let worktree: WorkspaceId = uuid::Uuid::new_v4().to_string().parse().expect("id");
    let other: WorkspaceId = uuid::Uuid::new_v4().to_string().parse().expect("id");
    check_sessions_settled(&data, worktree).expect("no sessions");

    // Closed at once: on Windows a journal held open by its writer reads as
    // busy, and a busy journal of unknown workspace keeps every worktree.
    drop(
        SessionJournal::create_with_workspace_id(&data, &folder, "Elsewhere", other)
            .expect("other"),
    );
    let mut journal =
        SessionJournal::create_with_workspace_id(&data, &folder, "Mine", worktree).expect("mine");
    let id = journal.snapshot().session_id;
    match check_sessions_settled(&data, worktree) {
        Err(error @ SessionWorktreeError::InUse) => assert_eq!(error.code(), "worktree_in_use"),
        other => panic!("expected in use: {other:?}"),
    }
    journal.archive().expect("archive");
    drop(journal);
    check_sessions_settled(&data, worktree).expect("archived");

    // The rule itself: the session being archived counts as archived, and a
    // busy journal of unknown workspace keeps the worktree.
    let mut index = SessionIndex::open(&data).expect("index");
    index.refresh(100).expect("refresh");
    let mut sessions = index
        .workspace_sessions(*worktree.as_uuid())
        .expect("sessions");
    sessions[0].archived = false;
    assert!(!sessions_allow_removal(None, &sessions, &[]));
    assert!(sessions_allow_removal(Some(id), &sessions, &[]));
    assert!(!sessions_allow_removal(
        Some(uuid::Uuid::new_v4()),
        &sessions,
        &[]
    ));
    let mut busy = sessions[0].clone();
    busy.workspace_id = None;
    busy.state = IndexedState::Busy;
    assert!(!sessions_allow_removal(Some(id), &sessions, &[busy]));
}

/// Only a worker that was stopped after it started may have left the
/// recorded branch behind, so only then does cleanup take it back. One that
/// answered took back its own, and a branch it left is named; one that found
/// the branch taken or never started made none, which is left alone.
#[test]
fn only_a_stopped_worker_lets_cleanup_take_the_branch_back() {
    use crate::git_write::GitWriteError;
    assert_eq!(
        branch_after(&GitWorkerError::TimedOut),
        BranchAfter::Stopped
    );
    assert_eq!(
        branch_after(&GitWorkerError::Cancelled),
        BranchAfter::Stopped
    );
    assert_eq!(
        branch_after(&GitWorkerError::Failed("crashed")),
        BranchAfter::Stopped
    );
    assert_eq!(
        branch_after(&GitWorkerError::Write(
            GitWriteError::WorktreeCheckoutIncomplete
        )),
        BranchAfter::Answered
    );
    assert_eq!(
        branch_after(&GitWorkerError::Write(GitWriteError::BranchExists)),
        BranchAfter::Untouched
    );
    assert_eq!(
        branch_after(&GitWorkerError::NotStarted(Box::new(
            GitWorkerError::Cancelled
        ))),
        BranchAfter::Untouched
    );
}

/// A failed fetch names the accounts it had. Only a refusal by the host adds
/// advice, and Git's text is escaped and bounded (ADR-0183).
#[test]
fn a_failed_fetch_names_its_accounts_and_explains_a_refusal() {
    // The texts are not printed: the code scan takes anything built from
    // `accounts` for a secret, and these hold account names only.
    let exited = RunResult::Exited { code: 128 };
    let work = ["work".to_owned()];
    let github = "remote: Write access to repository not granted.\nfatal: unable to access \
                  'https://github.com/o/r.git/': The requested URL returned error: 403\n";
    let refused = fetch_failure(&exited, github, &work);
    for part in [
        "git fetch origin did not succeed (exit code 128): ",
        "Write access to repository not granted.",
        "The fetch had the source control account work.",
        "check that an account is for origin's host",
        "approved by the organization",
        "turn on another account in the workspace's settings, under Source control accounts.",
    ] {
        assert!(refused.contains(part), "{part}");
    }

    for stderr in [
        "fatal: Authentication failed for 'https://github.com/o/r.git/'",
        "remote: Repository not found.",
        "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
        "fatal: could not read Password for 'https://me@gitlab.com': terminal prompts disabled",
        // What Git prints for a 404, such as GitLab's for a hidden project.
        "remote: The project could not be found.\nfatal: repository 'https://gitlab.com/o/r.git/' not found\n",
        "The requested URL returned error: 401",
    ] {
        let text = fetch_failure(&exited, stderr, &work);
        assert!(
            text.contains("The host refused access or hides the repository."),
            "{stderr}"
        );
    }

    let none = fetch_failure(&exited, github, &[]);
    assert!(
        none.contains("The workspace uses no source control account. A private repository needs")
    );
    assert!(!none.contains("The host refused access or hides the repository."));

    // Another failure names the accounts and gives no advice about access.
    let two = ["work".to_owned(), "lab".to_owned()];
    let offline = fetch_failure(&exited, "fatal: Could not resolve host: github.com", &two);
    assert!(offline.ends_with("The fetch had the source control accounts work, lab."));

    // A missing branch is not a refusal by the host.
    let branch = fetch_failure(&exited, "fatal: couldn't find remote ref main", &work);
    assert!(branch.ends_with("The fetch had the source control account work."));

    // Git's text stays one escaped, bounded line, so it cannot imitate ours.
    let hostile = format!("a\u{1b}[31m\nThe fetch had{}", "x".repeat(5000));
    let shown = fetch_failure(&exited, &hostile, &work);
    assert_eq!(shown.lines().count(), 2);
    assert!(!shown.contains('\u{1b}'));
    assert!(shown.len() < 1200);
}
