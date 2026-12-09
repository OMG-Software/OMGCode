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
        &["fetch", "--depth=1", "-qj", "4", "origin"],
        &["pull", "--rebase", "origin", "main"],
        &["pull", "--rebase=merges", "-j4", "--ff-only", "origin"],
        &["clone", "https://github.com/owner/repo.git", "repo"],
        &["clone", "--depth", "1", "https://gitlab.com/group/project"],
        &[
            "clone",
            "-b",
            "main",
            "--single-branch",
            "https://github.com/a/b",
        ],
        &["clone", "-bmain", "https://github.com/a/b"],
        &["ls-remote", "--heads", "origin"],
        &["ls-remote", "--sort", "-refname", "origin"],
        &["push", "--", "origin", "main"],
        &["push", "--force-with-lease=main:abc123", "origin", "main"],
        &["push", "-o", "ci.skip", "origin", "main"],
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
        // Git takes any unambiguous abbreviation of a long option.
        &[
            "clone",
            "--con=http.proxy=http://proxy.example:8080",
            "https://github.com/a/b",
        ],
        &[
            "clone",
            "--conf=http.sslVerify=false",
            "https://github.com/a/b",
        ],
        &["clone", "--tem=hooks", "https://github.com/a/b"],
        &["fetch", "--upl=evil", "origin"],
        &["ls-remote", "--upl=evil", "origin"],
        // Even an abbreviation of an option the list takes.
        &["fetch", "--dep=1", "origin"],
        // Synonyms and options that name another remote or repository.
        &["clone", "--recursive", "https://github.com/a/b"],
        &["clone", "--recursive=sub", "https://github.com/a/b"],
        &[
            "clone",
            "--reference",
            "elsewhere",
            "https://github.com/a/b",
        ],
        &[
            "clone",
            "--bundle-uri=https://example.com/b",
            "https://github.com/a/b",
        ],
        &[
            "clone",
            "--separate-git-dir=elsewhere",
            "https://github.com/a/b",
        ],
        &["push", "--repo=https://example.com/a", "main"],
        &["fetch", "--multiple", "origin", "other"],
        &["ls-remote", "--exec=evil", "origin"],
        // A merge strategy names a program, and signing runs one.
        &["pull", "-s", "ours", "origin"],
        &["pull", "--strategy=ours", "origin"],
        &["pull", "-Xours", "origin"],
        &["pull", "--gpg-sign", "origin"],
        &["pull", "--verify-signatures", "origin"],
        &["push", "--signed", "origin"],
        &["push", "--recurse-submodules=on-demand", "origin"],
        // `fetch -u` is `--update-head-ok`, which only `git pull` needs.
        &["fetch", "-u", "origin"],
        // A flag given a value, an unknown letter, and Git's other end
        // marker.
        &["push", "--no-verify=yes", "origin"],
        &["fetch", "-qx", "origin"],
        &["clone", "--end-of-options", "https://github.com/a/b"],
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

/// Git takes the argument after an option that needs a value as that value,
/// even `--`, so `--` there does not end the options.
#[test]
fn an_options_value_is_skipped_as_git_skips_it() {
    for arguments in [
        &[
            "clone",
            "--branch",
            "--",
            "--config=core.hooksPath=x",
            "https://github.com/a/b",
        ][..],
        &["clone", "-b", "--", "-c", "a=b", "https://github.com/a/b"],
        &["fetch", "--depth", "--", "--upload-pack=evil", "origin"],
        &["push", "-o", "--", "--receive-pack=evil", "origin"],
    ] {
        assert_eq!(refusal(arguments), Some(REFUSED_OPTION), "{arguments:?}");
    }
    // A value is not the repository operand, so the address after it is.
    assert_eq!(
        refusal(&["clone", "--branch", "main", "git@github.com:a/b.git"]),
        Some(NOT_HTTPS)
    );
    assert_eq!(
        refusal(&["clone", "-o", "up", "ssh://git@github.com/a/b"]),
        Some(NOT_HTTPS)
    );
    // An optional value is only ever joined, so the next argument after
    // `pull -j` or `push --force-with-lease` is an operand.
    assert_eq!(
        refusal(&["pull", "-j", "git@github.com:a/b.git"]),
        Some(NOT_HTTPS)
    );
    assert_eq!(
        refusal(&["push", "--force-with-lease", "git@github.com:a/b.git"]),
        Some(NOT_HTTPS)
    );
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
