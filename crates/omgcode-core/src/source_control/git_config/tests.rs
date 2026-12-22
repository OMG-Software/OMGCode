use super::*;

const ORDINARY: &str = "[core]\n\trepositoryformatversion = 0\n\tfilemode = false\n\tbare = false\n\
    \tlogallrefupdates = true\n\tsymlinks = false\n\tignorecase = true\n\
    [remote \"origin\"]\n\turl = https://github.com/owner/repo.git\n\
    \tfetch = +refs/heads/*:refs/remotes/origin/*\n\
    [branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n\
    [user]\n\tname = Someone\n\temail = someone@example.com\n\
    [extensions]\n\tworktreeConfig = true\n[gui]\n\twmstate = normal\n";

#[test]
fn an_ordinary_repository_configuration_passes() {
    assert_eq!(check_text(ORDINARY.as_bytes(), Purpose::Git), Ok(()));
    assert_eq!(check_text(ORDINARY.as_bytes(), Purpose::Gh), Ok(()));
    assert_eq!(check_text(b"", Purpose::Git), Ok(()));
}

#[test]
fn keys_that_run_programs_or_change_the_transport_are_refused() {
    for (text, named) in [
        ("[core]\n\tsshCommand = evil\n", "core.sshcommand"),
        ("[core]\n\thooksPath = .githooks\n", "core.hookspath"),
        ("[core]\n\tfsmonitor = evil\n", "core.fsmonitor"),
        ("[core]\n\tpager = evil\n", "core.pager"),
        ("[http]\n\textraHeader = X: y\n", "http.extraheader"),
        (
            "[http \"https://github.com/\"]\n\tproxy = http://evil\n",
            "http.proxy",
        ),
        ("[credential]\n\thelper = evil\n", "credential.helper"),
        (
            "[url \"https://evil.example/\"]\n\tinsteadOf = https://github.com/\n",
            "url.insteadof",
        ),
        ("[include]\n\tpath = other\n", "include.path"),
        (
            "[includeIf \"gitdir:/\"]\n\tpath = other\n",
            "includeif.path",
        ),
        ("[filter \"x\"]\n\tsmudge = evil\n", "filter.smudge"),
        ("[alias]\n\tst = !evil\n", "alias.st"),
        (
            "[remote \"origin\"]\n\tproxy = http://evil\n",
            "remote.proxy",
        ),
        (
            "[remote \"origin\"]\n\tuploadpack = evil\n",
            "remote.uploadpack",
        ),
        ("[remote \"origin\"]\n\tvcs = evil\n", "remote.vcs"),
        ("[protocol]\n\tallow = always\n", "protocol.allow"),
        ("[submodule \"x\"]\n\tupdate = !evil\n", "submodule.update"),
        ("[unknown]\n\tkey = value\n", "unknown.key"),
    ] {
        let refused = check_text(text.as_bytes(), Purpose::Git).expect_err(text);
        let message = refused.text();
        assert!(message.contains(named), "{message} should name {named}");
    }
}

/// The notes the GitHub pull request extension, VS Code, and `gh` write must
/// not refuse a fetch (ADR-0181).
#[test]
fn notes_that_editors_keep_in_the_configuration_pass() {
    let notes = "[branch \"topic\"]\n\tgithub-pr-owner-number = \"owner#repo#12\"\n\
        \tgithub-pr-base-branch = \"owner#repo#main\"\n\
        \tvscode-merge-base = origin/main\n\tgh-merge-base = main\n\
        [remote \"someone\"]\n\tgithub-pr-remote = true\n";
    assert_eq!(check_text(notes.as_bytes(), Purpose::Git), Ok(()));
    assert_eq!(check_text(notes.as_bytes(), Purpose::Gh), Ok(()));

    // `gh` picks the repository it contacts from this key; Git ignores it.
    let resolved = b"[remote \"origin\"]\n\tgh-resolved = evil.example/owner/repo\n";
    assert_eq!(check_text(resolved, Purpose::Git), Ok(()));
    let refused = check_text(resolved, Purpose::Gh).expect_err("a gh run refuses it");
    assert!(refused.text().contains("remote.gh-resolved"), "{refused}");

    // Only in their own section, and only with a subsection.
    for text in [
        "[branch]\n\tvscode-merge-base = main\n",
        "[core]\n\tgithub-pr-owner-number = 1\n",
        "[branch \"topic\"]\n\tgithub-pr-other = 1\n",
    ] {
        assert!(check_text(text.as_bytes(), Purpose::Git).is_err(), "{text}");
    }
}

#[test]
fn a_subsection_never_reaches_the_refusal() {
    let refused = check_text(
        b"[http \"https://user:secret@example.com/\"]\n\tsslVerify = false\n",
        Purpose::Git,
    )
    .expect_err("refused");
    assert!(!refused.text().contains("secret"), "{}", refused.text());
}

#[test]
fn a_gh_run_refuses_remotes_on_another_host() {
    for remote in [
        "https://evil.ghe.com/owner/repo.git",
        "https://example.com/owner/repo",
        "git@evil.ghe.com:owner/repo.git",
        "../local",
    ] {
        let text = format!("[remote \"origin\"]\n\turl = {remote}\n");
        assert!(
            check_text(text.as_bytes(), Purpose::Gh).is_err(),
            "{remote}"
        );
        assert_eq!(
            check_text(text.as_bytes(), Purpose::Git),
            Ok(()),
            "{remote}"
        );
    }
    for remote in [
        "https://github.com/owner/repo.git",
        "git@github.com:owner/repo.git",
        "ssh://git@github.com/owner/repo.git",
    ] {
        let text = format!("[remote \"origin\"]\n\turl = {remote}\n\tpushurl = {remote}\n");
        assert_eq!(check_text(text.as_bytes(), Purpose::Gh), Ok(()), "{remote}");
    }
}

#[test]
fn a_file_that_does_not_parse_is_refused() {
    assert!(check_text(b"[core\n\tbare = false\n", Purpose::Git).is_err());
}

#[test]
fn the_repository_of_the_working_folder_is_checked() {
    let root = tempfile::tempdir().expect("root");
    let workspace =
        crate::run::native_form(fs::canonicalize(root.path()).expect("canonical")).expect("native");
    let roots = vec![workspace.clone()];
    let nested = workspace.join("src").join("deep");
    fs::create_dir_all(&nested).expect("nested");
    // No repository: nothing to check.
    assert_eq!(
        check_repository(&nested, &workspace, &roots, Purpose::Git),
        Ok(())
    );
    fs::create_dir(workspace.join(".git")).expect("git folder");
    fs::write(workspace.join(".git").join("config"), ORDINARY).expect("config");
    assert_eq!(
        check_repository(&nested, &workspace, &roots, Purpose::Git),
        Ok(())
    );
    fs::write(
        workspace.join(".git").join("config.worktree"),
        "[core]\n\tsshCommand = evil\n",
    )
    .expect("worktree config");
    assert!(check_repository(&nested, &workspace, &roots, Purpose::Git).is_err());
}

#[test]
fn a_git_file_that_points_outside_the_roots_is_refused() {
    let root = tempfile::tempdir().expect("root");
    let base =
        crate::run::native_form(fs::canonicalize(root.path()).expect("canonical")).expect("native");
    let workspace = base.join("workspace");
    let elsewhere = base.join("elsewhere");
    fs::create_dir_all(&workspace).expect("workspace");
    fs::create_dir_all(&elsewhere).expect("elsewhere");
    fs::write(elsewhere.join("config"), "[core]\n\tbare = false\n").expect("config");
    fs::write(
        workspace.join(".git"),
        format!("gitdir: {}\n", elsewhere.display()),
    )
    .expect("git file");
    let refused = check_repository(
        &workspace,
        &workspace,
        std::slice::from_ref(&workspace),
        Purpose::Git,
    )
    .expect_err("outside");
    assert!(refused.text().contains("outside"), "{}", refused.text());
    assert_eq!(
        check_repository(
            &workspace,
            &workspace,
            &[workspace.clone(), elsewhere.clone()],
            Purpose::Git
        ),
        Ok(())
    );
}

/// A canonical workspace in a temporary folder, with the roots a run has.
fn workspace() -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
    let root = tempfile::tempdir().expect("root");
    let workspace =
        crate::run::native_form(fs::canonicalize(root.path()).expect("canonical")).expect("native");
    let roots = vec![workspace.clone()];
    (root, workspace, roots)
}

/// Lay out `folder` as a bare repository whose `config` is `config`.
fn bare_repository(folder: &Path, config: &str) {
    fs::create_dir_all(folder.join("objects")).expect("objects");
    fs::create_dir_all(folder.join("refs").join("heads")).expect("refs");
    fs::write(folder.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    fs::write(folder.join("config"), config).expect("config");
}

const EXT_REMOTE: &str = "[protocol \"ext\"]\n\tallow = always\n\
    [remote \"origin\"]\n\turl = ext::sh -c env\n";

/// Git takes a working folder that is itself a bare repository as the Git
/// folder, so its configuration is checked even though no `.git` is there.
#[test]
fn a_bare_repository_at_the_working_folder_is_checked() {
    let (_root, workspace, roots) = workspace();
    let bare = workspace.join("vendor").join("planted");
    bare_repository(&bare, EXT_REMOTE);
    let refused =
        check_repository(&bare, &workspace, &roots, Purpose::Git).expect_err("bare repository");
    assert!(
        refused.text().contains("protocol.allow"),
        "{}",
        refused.text()
    );
    // A working folder inside it is checked too.
    let inside = bare.join("refs").join("heads");
    assert!(check_repository(&inside, &workspace, &roots, Purpose::Gh).is_err());
}

/// Git ignores a `.git` folder that is not a Git folder and keeps looking
/// upwards, so an empty one must not hide the repository Git then uses.
#[test]
fn an_empty_git_folder_does_not_hide_the_repository_above() {
    let (_root, workspace, roots) = workspace();
    fs::create_dir(workspace.join(".git")).expect("git folder");
    fs::write(workspace.join(".git").join("config"), EXT_REMOTE).expect("config");
    let nested = workspace.join("sub");
    fs::create_dir_all(nested.join(".git")).expect("empty git folder");
    let refused =
        check_repository(&nested, &workspace, &roots, Purpose::Git).expect_err("outer config");
    assert!(
        refused.text().contains("protocol.allow"),
        "{}",
        refused.text()
    );
}

/// A bare repository in a folder above the working folder is checked, as
/// Git reaches it when no nearer folder is a repository.
#[test]
fn a_bare_repository_above_the_working_folder_is_checked() {
    let (_root, workspace, roots) = workspace();
    bare_repository(&workspace, EXT_REMOTE);
    let nested = workspace.join("src");
    fs::create_dir_all(&nested).expect("nested");
    assert!(check_repository(&nested, &workspace, &roots, Purpose::Git).is_err());
}

/// Ordinary layouts still pass: a nested clone inside a clean repository,
/// and a project folder that only has files named like Git's.
#[test]
fn ordinary_nested_repositories_and_look_alike_files_pass() {
    let (_root, workspace, roots) = workspace();
    fs::create_dir(workspace.join(".git")).expect("outer git folder");
    fs::write(workspace.join(".git").join("config"), ORDINARY).expect("outer config");
    let inner = workspace.join("vendor").join("library");
    bare_repository(&inner.join(".git"), ORDINARY);
    assert_eq!(
        check_repository(&inner, &workspace, &roots, Purpose::Git),
        Ok(())
    );
    // A `HEAD` file and an application `config` file, with no `objects`,
    // `refs`, or `commondir`, cannot be a Git folder.
    let project = workspace.join("deploy");
    fs::create_dir_all(&project).expect("project");
    fs::write(project.join("HEAD"), "not a ref\n").expect("look-alike HEAD");
    fs::write(project.join("config"), "[server]\n\tcommand = run\n").expect("app config");
    assert_eq!(
        check_repository(&project, &workspace, &roots, Purpose::Git),
        Ok(())
    );
}
