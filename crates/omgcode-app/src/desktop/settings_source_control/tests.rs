//! Tests for the source control login commands (ADR-0149).
//!
//! No test starts Git Credential Manager or a browser: every service here
//! replaces the login with a function that records what it was asked.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use omgcode_core::control::{ControlStore, CredentialManagerLogin};
use omgcode_core::review_host::{ReviewHostEndpoint, ReviewHostKind};
use omgcode_core::source_control::credential_manager::CredentialManagerError;
use omgcode_core::turn::CancelToken;

use super::super::error::DesktopError;
use super::super::settings_changes::{Confirmation, FolderPurpose, SettingsPrompt};
use super::super::wire::SettingsOverview;
use super::super::{DesktopConfig, DesktopService};
use super::{CredentialManagerLogIn, SourceControlLogInAgainRequest, SourceControlLogInRequest};
use crate::TokenSource;
use crate::test_support::private_data_root;

/// Answers confirmations in order and records each title and message.
struct Answers {
    answers: RefCell<VecDeque<bool>>,
    shown: RefCell<Vec<(&'static str, String)>>,
}

impl Answers {
    fn with(answers: &[bool]) -> Self {
        Self {
            answers: RefCell::new(answers.iter().copied().collect()),
            shown: RefCell::default(),
        }
    }
}

impl SettingsPrompt for Answers {
    fn pick_folder(&self, _purpose: FolderPurpose, _start: Option<&Path>) -> Option<PathBuf> {
        panic!("no folder dialog is expected");
    }

    fn confirm(&self, confirmation: &Confirmation) -> bool {
        self.shown
            .borrow_mut()
            .push((confirmation.title, confirmation.message.clone()));
        self.answers
            .borrow_mut()
            .pop_front()
            .expect("an unexpected confirmation")
    }
}

thread_local! {
    /// The username and `again` flag of each login the stand-in was asked
    /// for, on this test's thread.
    static ASKED: RefCell<Vec<(Option<String>, bool)>> = const { RefCell::new(Vec::new()) };
    /// The username the stand-in logs in as when none is asked for.
    static FOUND: Cell<&'static str> = const { Cell::new("someone") };
}

fn logs_in(
    _endpoint: &ReviewHostEndpoint,
    username: Option<&str>,
    again: bool,
    _cancel: &CancelToken,
) -> Result<CredentialManagerLogin, CredentialManagerError> {
    ASKED.with(|asked| {
        asked
            .borrow_mut()
            .push((username.map(str::to_owned), again));
    });
    let found = username.unwrap_or_else(|| FOUND.with(Cell::get));
    Ok(CredentialManagerLogin::new(found).expect("login"))
}

fn never(
    _: &ReviewHostEndpoint,
    _: Option<&str>,
    _: bool,
    _: &CancelToken,
) -> Result<CredentialManagerLogin, CredentialManagerError> {
    panic!("Git Credential Manager must not be started");
}

fn times_out(
    _: &ReviewHostEndpoint,
    _: Option<&str>,
    _: bool,
    _: &CancelToken,
) -> Result<CredentialManagerLogin, CredentialManagerError> {
    Err(CredentialManagerError::TimedOut)
}

fn is_cancelled(
    _: &ReviewHostEndpoint,
    _: Option<&str>,
    _: bool,
    _: &CancelToken,
) -> Result<CredentialManagerLogin, CredentialManagerError> {
    Err(CredentialManagerError::Cancelled)
}

struct Fixture {
    data: PathBuf,
    _directory: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");
        private_data_root(&data);
        drop(ControlStore::open(&data).expect("store"));
        Self {
            data,
            _directory: directory,
        }
    }

    fn service(&self, log_in: CredentialManagerLogIn) -> DesktopService {
        let mut service = DesktopService::open(DesktopConfig {
            data_root: self.data.clone(),
            // Never contacted: no turn is sent.
            endpoint: "http://127.0.0.1:9/v1".into(),
            token_source: TokenSource::Active,
            stream: false,
            claude_code: crate::desktop::ClaudeCodeHost::default(),
        })
        .expect("desktop service");
        let inner = Arc::get_mut(&mut service.inner).expect("a service no one else holds");
        inner.log_in_source_control = log_in;
        service
    }

    fn revision(&self) -> u64 {
        ControlStore::open(&self.data).expect("store").revision()
    }

    fn request(&self, name: &str, username: Option<&str>) -> SourceControlLogInRequest {
        SourceControlLogInRequest {
            revision: self.revision(),
            name: name.into(),
            kind: ReviewHostKind::GitHub,
            base_url: None,
            organization: None,
            username: username.map(str::to_owned),
        }
    }
}

fn account<'a>(
    overview: &'a SettingsOverview,
    name: &str,
) -> &'a super::super::wire::ReviewHostView {
    overview
        .review_hosts
        .iter()
        .find(|host| host.name == name)
        .expect("the account is listed")
}

#[test]
fn a_login_is_confirmed_then_recorded_with_its_username_only() {
    let fixture = Fixture::new();
    let declined = Answers::with(&[false]);
    let error = fixture
        .service(never)
        .settings_log_in_source_control(fixture.request("work", None), &declined)
        .expect_err("declined");
    assert_eq!(error.code(), "cancelled");
    let (title, message) = declined.shown.borrow()[0].clone();
    assert_eq!(title, "Log in through Git Credential Manager");
    for part in [
        "work",
        "Git Credential Manager",
        "https://github.com",
        "just before each use",
        // With no username, GCM may answer with a login it already holds.
        "already holds a login for this host",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    let before = fixture.revision();

    ASKED.with(|asked| asked.borrow_mut().clear());
    let accepted = Answers::with(&[true]);
    let overview = fixture
        .service(logs_in)
        .settings_log_in_source_control(fixture.request("work", None), &accepted)
        .expect("logged in");
    assert_eq!(overview.revision, before + 1);
    let listed = account(&overview, "work");
    assert_eq!(listed.credential_manager.as_deref(), Some("someone"));
    assert_eq!(listed.username, "someone");
    assert!(listed.token_readable);
    assert!(listed.sign_in.is_none());
    ASKED.with(|asked| assert_eq!(*asked.borrow(), [(None, false)]));

    // A second account of the same host names its username, which GCM is
    // asked to log in as.
    let named = fixture
        .service(logs_in)
        .settings_log_in_source_control(
            fixture.request("personal", Some("other")),
            &Answers::with(&[true]),
        )
        .expect("a second login");
    assert_eq!(
        account(&named, "personal").credential_manager.as_deref(),
        Some("other")
    );
    // The same login twice is refused by core, after GCM answered.
    let again = fixture
        .service(logs_in)
        .settings_log_in_source_control(
            fixture.request("duplicate", Some("other")),
            &Answers::with(&[true]),
        )
        .expect_err("the same login");
    assert_eq!(again.code(), "control", "{again}");
    // GCM finished before core refused, so the error says that GCM kept the
    // login.
    assert!(
        again
            .message()
            .contains("Adding the account again uses that login"),
        "{again}"
    );
}

#[test]
fn a_failed_or_cancelled_login_records_nothing() {
    let fixture = Fixture::new();
    let before = fixture.revision();
    let failed = fixture
        .service(times_out)
        .settings_log_in_source_control(fixture.request("work", None), &Answers::with(&[true]))
        .expect_err("timed out");
    assert_eq!(failed.code(), "credential");
    assert!(failed.message().contains("signin_required"), "{failed}");
    let cancelled = fixture
        .service(is_cancelled)
        .settings_log_in_source_control(fixture.request("work", None), &Answers::with(&[true]))
        .expect_err("cancelled");
    assert_eq!(cancelled.code(), "cancelled");
    assert_eq!(fixture.revision(), before);
}

#[test]
fn values_core_would_refuse_open_no_dialog() {
    let fixture = Fixture::new();
    let service = fixture.service(never);
    let silent = Answers::with(&[]);
    let mut stale = fixture.request("work", None);
    stale.revision += 1;
    let mut enterprise = fixture.request("work", None);
    enterprise.kind = ReviewHostKind::GitHubEnterprise;
    for (request, code) in [
        (fixture.request("work", Some("some:one")), "invalid_request"),
        (fixture.request(&"x".repeat(4096), None), "invalid_request"),
        (stale, "stale_revision"),
        (enterprise, "control"),
    ] {
        let error: DesktopError = service
            .settings_log_in_source_control(request, &silent)
            .expect_err("refused");
        assert_eq!(error.code(), code, "{error}");
    }
    assert!(silent.shown.borrow().is_empty());
}

#[test]
fn logging_in_again_has_gcm_forget_the_old_login_first() {
    let fixture = Fixture::new();
    fixture
        .service(logs_in)
        .settings_log_in_source_control(fixture.request("work", None), &Answers::with(&[true]))
        .expect("logged in");
    ASKED.with(|asked| asked.borrow_mut().clear());
    let answers = Answers::with(&[true]);
    let overview = fixture
        .service(logs_in)
        .settings_log_in_source_control_again(
            SourceControlLogInAgainRequest {
                revision: fixture.revision(),
                name: "work".into(),
            },
            &answers,
        )
        .expect("logged in again");
    let (title, message) = answers.shown.borrow()[0].clone();
    assert_eq!(title, "Log in again through Git Credential Manager");
    assert!(
        message.contains("forgets its saved credential for someone"),
        "{message}"
    );
    ASKED.with(|asked| {
        assert_eq!(*asked.borrow(), [(Some("someone".to_owned()), true)]);
    });
    assert_eq!(
        account(&overview, "work").credential_manager.as_deref(),
        Some("someone")
    );
    let unknown = fixture
        .service(never)
        .settings_log_in_source_control_again(
            SourceControlLogInAgainRequest {
                revision: fixture.revision(),
                name: "missing".into(),
            },
            &Answers::with(&[]),
        )
        .expect_err("unknown");
    assert_eq!(unknown.code(), "control");
}
