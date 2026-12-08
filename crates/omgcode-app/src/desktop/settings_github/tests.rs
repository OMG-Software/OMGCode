//! Tests for the GitHub sign-in settings commands (ADR-0148).
//!
//! No test reaches GitHub or starts a browser: every service here replaces the
//! device flow and the page opener. The tests that store items use the real
//! control journal and the real native credential store, delete the items
//! they stored, and fail when one is left.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use omgcode_core::control::{
    ControlStore, CredentialError, CredentialId, CredentialStore, NewReviewHost, Secret, Zeroizing,
};
use omgcode_core::provider::github_device::record::companion_id;
use omgcode_core::provider::github_device::{GitHubAccount, GitHubSignInError, GitHubTokens};
use omgcode_core::review_host::ReviewHostKind;
use omgcode_core::turn::CancelToken;

use super::super::error::DesktopError;
use super::super::settings_changes::{Confirmation, FolderPurpose, SettingsPrompt};
use super::super::wire::SettingsOverview;
use super::super::{DesktopConfig, DesktopService};
use super::{GitHubFlowFactory, GitHubPageOpener, GitHubSignInRequest};
use crate::TokenSource;
use crate::github_sign_in::GitHubDeviceFlow;
use crate::test_support::{journal_credential_ids, private_data_root, reported_credential_ids};

const CLIENT: &str = "Ov23liDesktopTest01";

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

/// A flow that must not be reached.
struct Untouched;

impl GitHubDeviceFlow for Untouched {
    fn start(&mut self, _: &str, _: &CancelToken) -> Result<String, GitHubSignInError> {
        panic!("GitHub must not be asked");
    }

    fn finish(&mut self, _: &str, _: &CancelToken) -> Result<GitHubTokens, GitHubSignInError> {
        panic!("GitHub must not be polled");
    }

    fn account(
        &mut self,
        _: &GitHubTokens,
        _: &CancelToken,
    ) -> Result<GitHubAccount, GitHubSignInError> {
        panic!("GitHub must not be asked for the account");
    }
}

fn untouched() -> Box<dyn GitHubDeviceFlow> {
    Box::new(Untouched)
}

/// A flow that GitHub approves at once.
struct Approved;

impl GitHubDeviceFlow for Approved {
    fn start(&mut self, _: &str, _: &CancelToken) -> Result<String, GitHubSignInError> {
        Ok("WDJB-MJHT".to_owned())
    }

    fn finish(&mut self, _: &str, _: &CancelToken) -> Result<GitHubTokens, GitHubSignInError> {
        Ok(GitHubTokens {
            access_token: Zeroizing::new("ghu_desktop_sign_in_access_0b7e".to_owned()),
            refresh_token: None,
            expires_at: None,
            refresh_expires_at: None,
            scopes: vec!["repo".to_owned()],
        })
    }

    fn account(
        &mut self,
        _: &GitHubTokens,
        _: &CancelToken,
    ) -> Result<GitHubAccount, GitHubSignInError> {
        Ok(GitHubAccount {
            id: 77,
            login: "octo-cat".to_owned(),
        })
    }
}

fn approved() -> Box<dyn GitHubDeviceFlow> {
    Box::new(Approved)
}

/// A flow that GitHub approves, cancelled while the account is read: after
/// the token was issued and before it is recorded.
struct CancelledAfterIssue;

impl GitHubDeviceFlow for CancelledAfterIssue {
    fn start(&mut self, _: &str, _: &CancelToken) -> Result<String, GitHubSignInError> {
        Ok("WDJB-MJHT".to_owned())
    }

    fn finish(
        &mut self,
        client_id: &str,
        cancel: &CancelToken,
    ) -> Result<GitHubTokens, GitHubSignInError> {
        Approved.finish(client_id, cancel)
    }

    fn account(
        &mut self,
        _: &GitHubTokens,
        _: &CancelToken,
    ) -> Result<GitHubAccount, GitHubSignInError> {
        Err(GitHubSignInError::Cancelled)
    }
}

fn cancelled_after_issue() -> Box<dyn GitHubDeviceFlow> {
    Box::new(CancelledAfterIssue)
}

/// A flow whose token poll lost its answer, so GitHub may have issued a token.
struct LostPoll;

impl GitHubDeviceFlow for LostPoll {
    fn start(&mut self, _: &str, _: &CancelToken) -> Result<String, GitHubSignInError> {
        Ok("WDJB-MJHT".to_owned())
    }

    fn finish(&mut self, _: &str, _: &CancelToken) -> Result<GitHubTokens, GitHubSignInError> {
        Err(GitHubSignInError::TokenUncertain)
    }

    fn account(
        &mut self,
        _: &GitHubTokens,
        _: &CancelToken,
    ) -> Result<GitHubAccount, GitHubSignInError> {
        panic!("no token came back to read the account with");
    }
}

fn lost_poll() -> Box<dyn GitHubDeviceFlow> {
    Box::new(LostPoll)
}

fn opened(_: &CancelToken) -> Result<(), GitHubSignInError> {
    Ok(())
}

fn refused(_: &CancelToken) -> Result<(), GitHubSignInError> {
    Err(GitHubSignInError::Browser)
}

struct Fixture {
    data: PathBuf,
    /// Items an error named, which an incomplete record may not name.
    reported: RefCell<Vec<CredentialId>>,
    cleaned: Cell<bool>,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.cleaned.get() {
            return;
        }
        // A failed assertion got here first: report what stayed rather than
        // panic again while unwinding.
        for failure in self.clean_up() {
            eprintln!("a native item was left: {failure}");
        }
    }
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");
        private_data_root(&data);
        drop(ControlStore::open(&data).expect("control store"));
        Self {
            data,
            reported: RefCell::new(Vec::new()),
            cleaned: Cell::new(false),
            _directory: directory,
        }
    }

    /// Delete every item the journal or an error names, with each sign-in's
    /// second slot, and return each deletion that failed. An absent item, such
    /// as a second slot no refresh filled, is not a failure.
    fn clean_up(&self) -> Vec<String> {
        self.cleaned.set(true);
        let mut ids = journal_credential_ids(&self.data);
        ids.extend(self.reported.borrow().iter().cloned());
        if ids.is_empty() {
            return Vec::new();
        }
        let credentials = match CredentialStore::open(&self.data) {
            Ok(credentials) => credentials,
            Err(error) => return vec![format!("the credential store did not open: {error}")],
        };
        let companions: Vec<CredentialId> = ids.iter().map(companion_id).collect();
        ids.into_iter()
            .chain(companions)
            .filter_map(|id| match credentials.delete(&id) {
                Ok(()) | Err(CredentialError::NotFound) => None,
                Err(error) => Some(format!("{id}: {error}")),
            })
            .collect()
    }

    /// End a test that stored items: every one must be deleted.
    fn finish(self) {
        let failures = self.clean_up();
        assert!(failures.is_empty(), "native items were left: {failures:?}");
    }

    /// Sign `name` in, keeping any item the error names for the cleanup.
    fn sign_in(
        &self,
        service: &DesktopService,
        name: &str,
        client_id: &str,
        answers: &Answers,
    ) -> Result<SettingsOverview, DesktopError> {
        let result = service.settings_sign_in_github(self.request(name, client_id), answers);
        if let Err(error) = &result {
            self.reported
                .borrow_mut()
                .extend(reported_credential_ids(error.code(), error.message()));
        }
        result
    }

    fn service(&self, flow: GitHubFlowFactory, opener: GitHubPageOpener) -> DesktopService {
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
        inner.github_flow = flow;
        inner.open_github = opener;
        service
    }

    fn request(&self, name: &str, client_id: &str) -> GitHubSignInRequest {
        GitHubSignInRequest {
            revision: ControlStore::open(&self.data).expect("store").revision(),
            name: name.into(),
            client_id: client_id.into(),
        }
    }
}

#[test]
fn a_declined_confirmation_asks_github_nothing() {
    let fixture = Fixture::new();
    let service = fixture.service(untouched, opened);
    let answers = Answers::with(&[false]);
    let error = fixture
        .sign_in(&service, "github", CLIENT, &answers)
        .expect_err("declined");
    assert_eq!(error.code(), "cancelled");
    let shown = answers.shown.take();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "Sign in with GitHub");
    let message = &shown[0].1;
    assert!(message.contains("`repo` scope"), "{message}");
    assert!(message.contains("private ones included"), "{message}");
    assert!(
        message
            .contains("https://github.com/settings/connections/applications/Ov23liDesktopTest01"),
        "{message}"
    );
}

#[test]
fn a_refused_client_id_or_host_kind_shows_no_confirmation() {
    let fixture = Fixture::new();
    let service = fixture.service(untouched, opened);
    let answers = Answers::with(&[]);
    let error = fixture
        .sign_in(&service, "github", "bad id!", &answers)
        .expect_err("client id");
    assert_eq!(error.code(), "control");
    {
        let credentials = CredentialStore::open(&fixture.data).expect("credential store");
        let mut store = ControlStore::open(&fixture.data).expect("store");
        let revision = store.revision();
        let _host = store
            .add_review_host(
                &credentials,
                &NewReviewHost {
                    name: "gitlab",
                    kind: ReviewHostKind::GitLab,
                    base_url: None,
                    organization: None,
                },
                &Secret::new(b"glpat-desktop-sign-in-test-0001".to_vec()).expect("token"),
                revision,
            )
            .expect("gitlab host");
    }
    let error = fixture
        .sign_in(&service, "gitlab", CLIENT, &answers)
        .expect_err("kind");
    assert_eq!(error.code(), "control");
    assert!(answers.shown.take().is_empty());
    fixture.finish();
}

/// The window shows the code and the fixed page, so a browser that does not
/// open leaves the operator to open the page by hand, and the sign-in waits.
#[test]
fn a_browser_that_does_not_open_still_waits_for_the_code() {
    let fixture = Fixture::new();
    let service = fixture.service(approved, refused);
    let answers = Answers::with(&[true]);
    let overview = fixture
        .sign_in(&service, "github", CLIENT, &answers)
        .expect("signed in");
    assert!(
        overview
            .review_hosts
            .iter()
            .any(|host| host.name == "github")
    );
    let code = service.settings_github_sign_in_code();
    assert_eq!(code.code, None);
    assert_eq!(code.address, None);
    fixture.finish();
}

#[test]
fn an_approved_sign_in_adds_a_host_the_overview_shows_as_signed_in() {
    let fixture = Fixture::new();
    let service = fixture.service(approved, opened);
    let answers = Answers::with(&[true]);
    let overview = fixture
        .sign_in(&service, "github", CLIENT, &answers)
        .expect("signed in");
    let host = overview
        .review_hosts
        .iter()
        .find(|host| host.name == "github")
        .expect("host");
    assert!(host.token_readable);
    let sign_in = host.sign_in.as_ref().expect("signed in");
    assert_eq!(sign_in.login, "octo-cat");
    assert_eq!(sign_in.scopes, ["repo"]);
    assert_eq!(sign_in.client_id, CLIENT);
    assert_eq!(service.settings_github_sign_in_code().code, None);
    let serialized = serde_json::to_string(&overview).expect("json");
    assert!(!serialized.contains("ghu_desktop_sign_in_access_0b7e"));
    fixture.finish();
}

/// A cancel after GitHub issued the token is not the shared `cancelled` code,
/// which the window would show as "No change was made.": the error keeps the
/// page where the operator ends the token.
#[test]
fn a_cancel_after_github_issued_the_token_names_the_revoke_page() {
    let fixture = Fixture::new();
    let service = fixture.service(cancelled_after_issue, opened);
    let answers = Answers::with(&[true]);
    let error = fixture
        .sign_in(&service, "github", CLIENT, &answers)
        .expect_err("cancelled");
    assert_eq!(error.code(), "credential");
    assert!(
        error.message().starts_with("cancelled"),
        "{}",
        error.message()
    );
    assert!(
        error
            .message()
            .contains("https://github.com/settings/connections/applications/Ov23liDesktopTest01"),
        "{}",
        error.message()
    );
    let store = ControlStore::open(&fixture.data).expect("store");
    assert!(store.review_host("github").is_none());
    drop(store);
    fixture.finish();
}

/// A token poll whose answer was lost may have issued a token, so the window
/// says so and names the page that ends it.
#[test]
fn a_poll_whose_answer_was_lost_names_the_revoke_page() {
    let fixture = Fixture::new();
    let service = fixture.service(lost_poll, opened);
    let answers = Answers::with(&[true]);
    let error = fixture
        .sign_in(&service, "github", CLIENT, &answers)
        .expect_err("uncertain");
    assert!(
        error.message().starts_with("github_token_uncertain"),
        "{}",
        error.message()
    );
    assert!(
        error.message().contains("GitHub may have issued a token"),
        "{}",
        error.message()
    );
    assert!(
        error
            .message()
            .contains("https://github.com/settings/connections/applications/Ov23liDesktopTest01"),
        "{}",
        error.message()
    );
    let store = ControlStore::open(&fixture.data).expect("store");
    assert!(store.review_host("github").is_none());
    drop(store);
    fixture.finish();
}

#[test]
fn a_cancel_with_no_sign_in_running_does_nothing() {
    let fixture = Fixture::new();
    let service = fixture.service(untouched, opened);
    service.settings_cancel_github_sign_in();
    assert_eq!(service.settings_github_sign_in_code().code, None);
}
