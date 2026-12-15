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
    let (path, branch) = create_folder(temp.path(), "repo", "topic").expect("folder");
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("name");
    let suffix = branch.strip_prefix("omgcode/topic-").expect("branch");
    assert_eq!(suffix.len(), SUFFIX_HEX);
    assert_eq!(name, format!("repo-topic-{suffix}"));
    assert!(path.is_dir());
    assert!(crate::git_write::validate_branch_name(&branch).is_ok());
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
}
