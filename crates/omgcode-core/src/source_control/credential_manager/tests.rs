use super::*;

fn endpoint(
    kind: ReviewHostKind,
    base: Option<&str>,
    organization: Option<&str>,
) -> ReviewHostEndpoint {
    ReviewHostEndpoint::new(kind, base, organization).expect("endpoint")
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).expect("text")
}

#[test]
fn a_request_names_the_host_of_the_first_web_root() {
    let github = request(&endpoint(ReviewHostKind::GitHub, None, None), None).expect("request");
    assert_eq!(text(&github), "protocol=https\nhost=github.com\n\n");
    let named = request(
        &endpoint(ReviewHostKind::GitLab, None, None),
        Some("someone"),
    )
    .expect("request");
    assert_eq!(
        text(&named),
        "protocol=https\nhost=gitlab.com\nusername=someone\n\n"
    );
    let azure = request(
        &endpoint(ReviewHostKind::AzureDevOps, None, Some("contoso")),
        None,
    )
    .expect("request");
    assert_eq!(
        text(&azure),
        "protocol=https\nhost=dev.azure.com\npath=contoso\n\n"
    );
    let enterprise = request(
        &endpoint(
            ReviewHostKind::GitHubEnterprise,
            Some("https://git.example.com:8443"),
            None,
        ),
        None,
    )
    .expect("request");
    assert_eq!(
        text(&enterprise),
        "protocol=https\nhost=git.example.com:8443\n\n"
    );
}

#[test]
fn an_answer_gives_the_username_and_token() {
    let (username, token) =
        parse(b"protocol=https\nhost=github.com\nusername=someone\npassword=gho_token\n")
            .expect("parsed");
    assert_eq!(username, "someone");
    assert_eq!(token.expose(), b"gho_token");
    let (_, token) = parse(b"username=someone\r\npassword=abc\r\n").expect("crlf");
    assert_eq!(token.expose(), b"abc");
}

#[test]
fn an_unusable_answer_is_refused() {
    for answer in [
        &b"username=someone\n"[..],
        b"password=abc\n",
        b"username=some:one\npassword=abc\n",
        b"username=someone\npassword=\n",
        b"username=someone\npassword=has space\n",
        b"",
    ] {
        assert!(
            parse(answer).is_err(),
            "{}",
            String::from_utf8_lossy(answer)
        );
    }
}

#[test]
fn a_failure_detail_is_one_bounded_line() {
    assert_eq!(
        detail(b"\n  fatal: no credential\nmore\n"),
        "fatal: no credential"
    );
    assert_eq!(detail(b""), "no reason was given");
    assert_eq!(
        detail("x".repeat(1000).as_bytes()).chars().count(),
        MAX_DETAIL_CHARS
    );
    assert!(!detail(b"bad\x1b[31m text").contains('\x1b'));
}

#[test]
fn codes_say_what_the_operator_does() {
    assert_eq!(
        CredentialManagerError::NotFound.code(),
        "credential_manager_unavailable"
    );
    assert_eq!(CredentialManagerError::Cancelled.code(), "cancelled");
    assert_eq!(CredentialManagerError::TimedOut.code(), "signin_required");
    assert_eq!(
        CredentialManagerError::OtherAccount.code(),
        "signin_required"
    );
}

/// The installed GCM passes the binary checks where Git for Windows ships it.
#[cfg(windows)]
#[test]
fn the_installed_credential_manager_is_found_where_present() {
    let shipped = std::env::var_os("ProgramFiles").is_some_and(|root| {
        super::super::binaries::WINDOWS_GIT_TREES
            .iter()
            .any(|tree| {
                PathBuf::from(&root)
                    .join("Git")
                    .join(tree)
                    .join("bin")
                    .join("git-credential-manager.exe")
                    .is_file()
            })
    });
    if shipped {
        assert!(CredentialManager::locate().is_ok());
    }
}

/// A stand-in GCM that reads its request and prints `answer` (one
/// `key=value` per line), or fails when `answer` is empty.
fn fake(directory: &std::path::Path, answer: &[&str]) -> CredentialManager {
    #[cfg(windows)]
    let path = {
        let path = directory.join("gcm.cmd");
        let mut script = String::from("@echo off\r\nmore > nul\r\n");
        for line in answer {
            script.push_str(&format!("echo {line}\r\n"));
        }
        if answer.is_empty() {
            script.push_str("echo fatal: no credential 1>&2\r\nexit /b 1\r\n");
        }
        std::fs::write(&path, script).expect("script");
        path
    };
    #[cfg(unix)]
    let path = {
        use std::os::unix::fs::PermissionsExt;
        let path = directory.join("gcm");
        let mut script = String::from("#!/bin/sh\ncat > /dev/null\n");
        for line in answer {
            script.push_str(&format!("echo '{line}'\n"));
        }
        if answer.is_empty() {
            script.push_str("echo 'fatal: no credential' >&2\nexit 1\n");
        }
        std::fs::write(&path, script).expect("script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
        path
    };
    CredentialManager::unchecked(path)
}

fn account(username: &str) -> CredentialManagerAccount {
    CredentialManagerAccount {
        host_id: Uuid::new_v4(),
        name: "work".to_owned(),
        endpoint: endpoint(ReviewHostKind::GitHub, None, None),
        username: username.to_owned(),
    }
}

/// A read sends the request on standard input and takes the account's
/// token from the answer; another username or a failure is refused.
#[test]
fn a_read_returns_the_logged_in_accounts_token_only() {
    let directory = tempfile::tempdir().expect("directory");
    let cancel = CancelToken::new();
    let manager = fake(
        directory.path(),
        &[
            "protocol=https",
            "host=github.com",
            "username=someone",
            "password=gho_token",
        ],
    );
    let login = account("someone");
    let token = manager.read(&login, &cancel).expect("token");
    assert_eq!(token.host_id(), login.host_id());
    assert!(matches!(
        manager.read(&account("another"), &cancel),
        Err(CredentialManagerError::OtherAccount)
    ));
    let failing = fake(directory.path(), &[]);
    match failing.read(&login, &cancel) {
        Err(CredentialManagerError::Failed { detail }) => {
            assert_eq!(detail, "fatal: no credential");
        }
        other => panic!("expected a failure, got {other:?}"),
    }
}

/// A cancelled read stops before GCM answers.
#[test]
fn a_cancelled_read_is_refused() {
    let directory = tempfile::tempdir().expect("directory");
    let cancel = CancelToken::new();
    cancel.cancel();
    let manager = fake(
        directory.path(),
        &["username=someone", "password=gho_token"],
    );
    assert!(matches!(
        manager.read(&account("someone"), &cancel),
        Err(CredentialManagerError::Cancelled)
    ));
}
