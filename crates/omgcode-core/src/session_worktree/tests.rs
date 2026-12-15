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
    let (path, branch) = create_folder(temp.path(), "repo", "topic", suffix).expect("folder");
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("name");
    let random = branch.strip_prefix("omgcode/topic-").expect("branch");
    assert_eq!(random.len(), SUFFIX_HEX);
    assert_eq!(name, format!("repo-topic-{random}"));
    assert!(path.is_dir());
    assert!(crate::git_write::validate_branch_name(&branch).is_ok());

    // A folder that already exists is never reused: the next suffix is
    // tried, and the branch takes the folder's suffix.
    std::fs::create_dir(temp.path().join("repo-topic-aaaaaa")).expect("taken");
    let mut offered = ["aaaaaa", "bbbbbb"].into_iter().map(str::to_owned);
    let (path, branch) = create_folder(temp.path(), "repo", "topic", || {
        offered.next().expect("a suffix")
    })
    .expect("retried");
    assert_eq!(path, temp.path().join("repo-topic-bbbbbb"));
    assert_eq!(branch, "omgcode/topic-bbbbbb");

    // Every suffix taken is refused.
    assert!(create_folder(temp.path(), "repo", "topic", || "aaaaaa".to_owned()).is_err());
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
}
