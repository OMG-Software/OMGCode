//! Tests for the GitHub sign-in settings commands (ADR-0148).
//!
//! No test reaches GitHub or starts a browser: every service here replaces the
//! device flow and the page opener. The one test that records a sign-in uses
//! the real control journal and the real native credential store, and deletes
//! the items it stored.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use omgcode_core::control::{
    ControlStore, CredentialId, CredentialStore, NewReviewHost, Secret, Zeroizing,
};
use omgcode_core::provider::github_device::record::companion_id;
use omgcode_core::provider::github_device::{GitHubAccount, GitHubSignInError, GitHubTokens};
use omgcode_core::review_host::ReviewHostKind;
use omgcode_core::turn::CancelToken;

use super::super::settings_changes::{Confirmation, FolderPurpose, SettingsPrompt};
use super::super::{DesktopConfig, DesktopService};
use super::{GitHubFlowFactory, GitHubPageOpener, GitHubSignInRequest};
use crate::TokenSource;
use crate::github_sign_in::GitHubDeviceFlow;
use crate::test_support::{journal_credential_ids, private_data_root};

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

    fn finish(
        &mut self,
        _: &str,
        _: &CancelToken,
    ) -> Result<(GitHubTokens, GitHubAccount), GitHubSignInError> {
        panic!("GitHub must not be polled");
    }
}

fn untouched() -> Box<dyn GitHubDeviceFlow> {
    Box::new(Untouched)
}

/// A flow that issues a code and must not be polled.
struct CodeOnly;

impl GitHubDeviceFlow for CodeOnly {
    fn start(&mut self, client_id: &str, _: &CancelToken) -> Result<String, GitHubSignInError> {
        assert_eq!(client_id, CLIENT);
        Ok("WDJB-MJHT".to_owned())
    }

    fn finish(
        &mut self,
        _: &str,
        _: &CancelToken,
    ) -> Result<(GitHubTokens, GitHubAccount), GitHubSignInError> {
        panic!("GitHub must not be polled");
    }
}

fn code_only() -> Box<dyn GitHubDeviceFlow> {
    Box::new(CodeOnly)
}

/// A flow that GitHub approves at once.
struct Approved;

impl GitHubDeviceFlow for Approved {
    fn start(&mut self, _: &str, _: &CancelToken) -> Result<String, GitHubSignInError> {
        Ok("WDJB-MJHT".to_owned())
    }

    fn finish(
        &mut self,
        _: &str,
        _: &CancelToken,
    ) -> Result<(GitHubTokens, GitHubAccount), GitHubSignInError> {
        Ok((
            GitHubTokens {
                access_token: Zeroizing::new("ghu_desktop_sign_in_access_0b7e".to_owned()),
                refresh_token: None,
                expires_at: None,
                refresh_expires_at: None,
                scopes: vec!["repo".to_owned()],
            },
            GitHubAccount {
                id: 77,
                login: "octo-cat".to_owned(),
            },
        ))
    }
}

fn approved() -> Box<dyn GitHubDeviceFlow> {
    Box::new(Approved)
}

fn opened(_: &CancelToken) -> Result<(), GitHubSignInError> {
    Ok(())
}

fn refused(_: &CancelToken) -> Result<(), GitHubSignInError> {
    Err(GitHubSignInError::Browser)
}

struct Fixture {
    data: PathBuf,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let Ok(credentials) = CredentialStore::open(&self.data) else {
            return;
        };
        let ids: Vec<CredentialId> = journal_credential_ids(&self.data);
        for id in ids
            .iter()
            .chain(ids.iter().map(companion_id).collect::<Vec<_>>().iter())
        {
            let _ = credentials.delete(id);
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
            _directory: directory,
        }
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
    let error = service
        .settings_sign_in_github(fixture.request("github", CLIENT), &answers)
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
    let error = service
        .settings_sign_in_github(fixture.request("github", "bad id!"), &answers)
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
    let error = service
        .settings_sign_in_github(fixture.request("gitlab", CLIENT), &answers)
        .expect_err("kind");
    assert_eq!(error.code(), "control");
    assert!(answers.shown.take().is_empty());
}

#[test]
fn a_browser_that_does_not_open_ends_the_sign_in_and_clears_the_code() {
    let fixture = Fixture::new();
    let service = fixture.service(code_only, refused);
    let answers = Answers::with(&[true]);
    let error = service
        .settings_sign_in_github(fixture.request("github", CLIENT), &answers)
        .expect_err("browser");
    assert_eq!(error.code(), "credential");
    assert!(
        error.message().starts_with("browser_unavailable"),
        "{}",
        error.message()
    );
    let code = service.settings_github_sign_in_code();
    assert_eq!(code.code, None);
    assert_eq!(code.address, None);
}

#[test]
fn an_approved_sign_in_adds_a_host_the_overview_shows_as_signed_in() {
    let fixture = Fixture::new();
    let service = fixture.service(approved, opened);
    let answers = Answers::with(&[true]);
    let overview = service
        .settings_sign_in_github(fixture.request("github", CLIENT), &answers)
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
}

#[test]
fn a_cancel_with_no_sign_in_running_does_nothing() {
    let fixture = Fixture::new();
    let service = fixture.service(untouched, opened);
    service.settings_cancel_github_sign_in();
    assert_eq!(service.settings_github_sign_in_code().code, None);
}
