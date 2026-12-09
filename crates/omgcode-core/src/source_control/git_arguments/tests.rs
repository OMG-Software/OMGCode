use super::*;

fn refusal(arguments: &[&str]) -> Option<&'static str> {
    argument_refusal(arguments)
}

#[test]
fn remote_commands_with_ordinary_arguments_pass() {
    for arguments in [
        &["push", "origin", "main"][..],
        &["push", "-u", "origin", "feature"],
        &["push", "--force-with-lease", "origin", "HEAD:main"],
        &["fetch", "--prune", "origin"],
        &["fetch", "-u", "origin"],
        &["pull", "--rebase", "origin", "main"],
        &["clone", "https://github.com/owner/repo.git", "repo"],
        &["clone", "--depth", "1", "https://gitlab.com/group/project"],
        &["ls-remote", "--heads", "origin"],
        &["push", "--", "origin", "main"],
    ] {
        assert_eq!(refusal(arguments), None, "{arguments:?}");
    }
}

#[test]
fn the_subcommand_must_come_first() {
    for arguments in [
        &["-c", "http.extraHeader=x", "push"][..],
        &["-C", "elsewhere", "fetch"],
        &["--git-dir=other", "pull"],
        &["status"],
        &[],
    ] {
        assert_eq!(refusal(arguments), Some(NOT_FIRST), "{arguments:?}");
    }
    assert_eq!(credentialed_subcommand(&["push", "origin"]), Some("push"));
    assert_eq!(credentialed_subcommand(&["commit", "-m", "x"]), None);
    assert!(starts_with_option(&["-c", "a=b", "push"]));
    assert!(!starts_with_option(&["push"]));
}

#[test]
fn options_that_run_programs_or_read_configuration_are_refused() {
    for arguments in [
        &["fetch", "--upload-pack=evil", "origin"][..],
        &["fetch", "--upload-pack", "evil", "origin"],
        &["fetch", "--upload", "evil"],
        &["push", "--receive-pack=evil", "origin"],
        &["push", "--exec=evil", "origin"],
        &["clone", "--template=hooks", "https://github.com/a/b"],
        &[
            "clone",
            "--config=core.hooksPath=x",
            "https://github.com/a/b",
        ],
        &["clone", "-c", "core.hooksPath=x", "https://github.com/a/b"],
        &["clone", "-u", "evil", "https://github.com/a/b"],
        &["clone", "-qu", "evil", "https://github.com/a/b"],
        &["ls-remote", "-u", "evil", "origin"],
        &["pull", "--recurse-submodules", "origin"],
        &["clone", "--shallow-submodules", "https://github.com/a/b"],
    ] {
        assert_eq!(refusal(arguments), Some(REFUSED_OPTION), "{arguments:?}");
    }
}

#[test]
fn remotes_other_than_https_are_refused() {
    for arguments in [
        &["clone", "http://github.com/a/b"][..],
        &["clone", "ssh://git@github.com/a/b"],
        &["clone", "git@github.com:a/b.git"],
        &["fetch", "ext::sh -c evil"],
        &["fetch", "file:///elsewhere"],
        &["push", "--", "git://example.com/a"],
    ] {
        assert_eq!(refusal(arguments), Some(NOT_HTTPS), "{arguments:?}");
    }
    // A local path and a drive-letter path are not addresses.
    assert_eq!(
        refusal(&["clone", "https://github.com/a/b", "C:\\work"]),
        None
    );
    assert_eq!(refusal(&["fetch", "origin", "main:main"]), None);
}

#[test]
fn only_the_bare_name_is_git() {
    assert!(is_git_program(Path::new("git")));
    assert!(!is_git_program(Path::new("tools/git")));
    assert!(!is_git_program(Path::new("gitk")));
    assert_eq!(
        is_git_program(Path::new("GIT.EXE")),
        cfg!(windows),
        "Windows compares names without case"
    );
}

#[test]
fn refusal_texts_have_no_runs_of_spaces() {
    for text in [NOT_FIRST, REFUSED_OPTION, NOT_HTTPS, NOT_TEXT] {
        assert!(!text.contains("  "), "{text}");
    }
}
