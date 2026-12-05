use super::*;

fn refusal(arguments: &[&str]) -> Option<&'static str> {
    argument_refusal(arguments)
}

/// The allowed commands pass with ordinary arguments.
#[test]
fn allowed_commands_with_ordinary_arguments_pass() {
    for arguments in [
        &[
            "pr",
            "view",
            "109",
            "--repo",
            "OMG-Software/OMGCode",
            "--comments",
        ][..],
        &["pr", "diff", "109", "-R", "OMG-Software/OMGCode"],
        &["issue", "list", "--state", "open", "--limit", "20"],
        &["api", "repos/OMG-Software/OMGCode/pulls/109/comments"],
        &["api", "graphql", "-f", "query=query { viewer { login } }"],
        &["run", "list", "--workflow", "ci.yml"],
        &["repo", "view", "github.com/OMG-Software/OMGCode"],
        &["release", "list"],
        &["search", "prs", "--author", "@me"],
        &["label", "list"],
        &["status"],
        &["workflow", "list"],
    ] {
        assert_eq!(refusal(arguments), None, "{arguments:?}");
    }
}

/// No command, another command, a global flag first, and the commands that
/// start Git are refused.
#[test]
fn other_commands_are_refused() {
    for arguments in [
        &[][..],
        &["auth", "token"],
        &["auth", "status"],
        &["alias", "set", "x", "!cmd"],
        &["extension", "install", "owner/gh-x"],
        &["config", "set", "pager", "more"],
        &["codespace", "ssh"],
        &["browse"],
        &["gist", "create", "secret.txt"],
        &["copilot", "suggest"],
        &["--version"],
        &["help"],
        &["PR", "list"],
        &["x-extension"],
    ] {
        assert_eq!(refusal(arguments), Some(NO_COMMAND), "{arguments:?}");
    }
    assert_eq!(refusal(&["repo", "clone", "a/b"]), Some(STARTS_GIT));
    assert_eq!(refusal(&["pr", "checkout", "1"]), Some(STARTS_GIT));
}

/// An argument that could send the token to another host is refused: a URL,
/// `--hostname`, and a `*.ghe.com` or `github.localhost` name in any case.
#[test]
fn another_token_host_is_refused() {
    for arguments in [
        &["pr", "view", "https://github.com/a/b/pull/1"][..],
        &["api", "https://example.com/x"],
        &["api", "--hostname", "example.com", "user"],
        &["api", "--hostname=example.com", "user"],
        &["pr", "list", "--repo", "tenant.ghe.com/a/b"],
        &["pr", "list", "-Rtenant.GHE.COM/a/b"],
        &["repo", "view", "GitHub.localhost/a/b"],
        &["api", "repos/a/b", "-H", "Host: x.ghe.com"],
    ] {
        assert_eq!(refusal(arguments), Some(OTHER_HOST), "{arguments:?}");
    }
    // `--hostnames` is not `--hostname`.
    assert_eq!(refusal(&["api", "--hostnames"]), None);
}

/// `--web`, `-w`, and a short-flag group that holds `w` are refused.
#[test]
fn browser_flags_are_refused() {
    for arguments in [
        &["pr", "view", "1", "--web"][..],
        &["pr", "view", "1", "--web=true"],
        &["pr", "create", "-w"],
        &["pr", "create", "-dw"],
    ] {
        assert_eq!(refusal(arguments), Some(OPENS_BROWSER), "{arguments:?}");
    }
    assert_eq!(refusal(&["pr", "list", "--workflow-free"]), None);
}

/// Only `gh` by its bare name is the profile's `gh`.
#[test]
fn only_the_bare_name_is_gh() {
    assert!(is_gh_program(Path::new("gh")));
    assert_eq!(is_gh_program(Path::new("gh.exe")), cfg!(windows));
    assert_eq!(is_gh_program(Path::new("GH")), cfg!(windows));
    for program in ["ghx", "./gh", "bin/gh", "cmd", "git"] {
        assert!(!is_gh_program(Path::new(program)), "{program}");
    }
}

/// Every whole occurrence is replaced, and a prefix of at least eight bytes
/// that ends the output; a shorter prefix and other text are kept.
#[test]
fn redaction_replaces_the_token_and_a_truncated_prefix() {
    let token = b"ghp_0123456789abcdef";
    let marker = String::from_utf8_lossy(REDACTED).into_owned();
    let redact_text = |text: &[u8]| String::from_utf8(redact(text, token)).expect("UTF-8");

    assert_eq!(
        redact_text(b"a ghp_0123456789abcdef b ghp_0123456789abcdef"),
        format!("a {marker} b {marker}")
    );
    assert_eq!(redact_text(b"head ghp_01234"), format!("head {marker}"));
    assert_eq!(redact_text(b"head ghp_012"), "head ghp_012");
    assert_eq!(redact_text(b"nothing here"), "nothing here");
    assert_eq!(redact_text(b""), "");
    assert_eq!(redact(b"abc", b""), b"abc");
}

/// The variables that could redirect the token or its configuration are
/// left out of a bound run, in any case.
#[test]
fn redirecting_variables_are_replaced() {
    for name in [
        "GH_TOKEN",
        "gh_host",
        "GH_CONFIG_DIR",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "PAGER",
        "BROWSER",
        "SSL_CERT_FILE",
    ] {
        assert!(replaced_variable(name), "{name}");
    }
    for name in ["PATH", "LANG", "TZ", "RUSTUP_HOME"] {
        assert!(!replaced_variable(name), "{name}");
    }
}
