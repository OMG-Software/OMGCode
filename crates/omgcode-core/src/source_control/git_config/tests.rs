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
