//! A GitHub sign-in against the real control journal and the real native
//! credential store, with a fake device flow, so no test contacts GitHub. On
//! Linux these need an unlocked Secret Service default collection.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use omgcode_core::control::{
    ControlError, ControlStore, CredentialId, CredentialStore, NewReviewHost,
    ReviewHostCredentialError, Secret, Zeroizing,
};
use omgcode_core::provider::github_device::record::companion_id;
use omgcode_core::provider::github_device::{GitHubAccount, GitHubSignInError, GitHubTokens};
use omgcode_core::review_host::ReviewHostKind;
use omgcode_core::turn::CancelToken;

use super::{GitHubDeviceFlow, GitHubSignInFailure, GitHubSignedIn, sign_in_with_github};
use crate::test_support::{error_credential_ids, journal_credential_ids, private_data_root};

const CLIENT: &str = "Ov23liAppTestClient01";
const ACCESS: &str = "ghu_app_sign_in_access_5c2b";
const PASTED: &[u8] = b"ghp_app_sign_in_pasted_token_19f4";

struct Fixture {
    data: PathBuf,
    credentials: CredentialStore,
    created: RefCell<Vec<CredentialId>>,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let mut ids = std::mem::take(self.created.get_mut());
        ids.extend(journal_credential_ids(&self.data));
        // A sign-in's companion slot is named by no journal record.
        let companions: Vec<CredentialId> = ids.iter().map(companion_id).collect();
        for id in ids.into_iter().chain(companions) {
            let _ = self.credentials.delete(&id);
        }
    }
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    drop(ControlStore::open(&data).expect("control store"));
    let credentials = CredentialStore::open(&data)
        .expect("a native credential store is required (on Linux, an unlocked Secret Service)");
    Fixture {
        data,
        credentials,
        created: RefCell::new(Vec::new()),
        _directory: directory,
    }
}

impl Fixture {
    fn revision(&self) -> u64 {
        ControlStore::open(&self.data)
            .expect("control store")
            .revision()
    }

    fn sign_in(
        &self,
        name: &str,
        flow: &mut FakeFlow<'_>,
        cancel: &CancelToken,
    ) -> Result<GitHubSignedIn, GitHubSignInFailure> {
        let revision = self.revision();
        self.sign_in_at(name, CLIENT, revision, flow, cancel)
    }

    fn sign_in_at(
        &self,
        name: &str,
        client_id: &str,
        revision: u64,
        flow: &mut FakeFlow<'_>,
        cancel: &CancelToken,
    ) -> Result<GitHubSignedIn, GitHubSignInFailure> {
        let result = sign_in_with_github(
            &self.data,
            name,
            client_id,
            revision,
            flow,
            &mut flow_show_result,
            cancel,
        );
        match &result {
            Ok(signed_in) => self
                .created
                .borrow_mut()
                .push(signed_in.credential_id.clone()),
            Err(GitHubSignInFailure::Record(error)) => {
                self.created
                    .borrow_mut()
                    .extend(error_credential_ids(error));
            }
            Err(_) => {}
        }
        result
    }

    fn add_pasted(&self, name: &str, kind: ReviewHostKind, base_url: Option<&str>) {
        let mut store = ControlStore::open(&self.data).expect("control store");
        let revision = store.revision();
        let added = store
            .add_review_host(
                &self.credentials,
                &NewReviewHost {
                    name,
                    kind,
                    base_url,
                    organization: None,
                },
                &Secret::new(PASTED.to_vec()).expect("token"),
                revision,
            )
            .expect("add pasted host");
        self.created.borrow_mut().push(added.binding.id().clone());
    }

    /// Whether a review would load the host's token, and whether its bound
    /// item holds `token`. The loaded token itself stays inside core.
    fn holds_token(&self, name: &str, token: &str) -> bool {
        let store = ControlStore::open(&self.data).expect("control store");
        let status = store.review_host(name).expect("host");
        let loaded = store
            .load_review_host(&self.credentials, status.id(), status.rest_origin())
            .expect("load");
        let item = self.credentials.load(loaded.credential_id()).expect("item");
        String::from_utf8_lossy(item.expose()).contains(token)
    }
}

/// A user code that a show callback refuses, to end a sign-in there.
const REFUSED_CODE: &str = "REFU-SED0";

fn flow_show_result(code: &str) -> Result<(), GitHubSignInError> {
    if code == REFUSED_CODE {
        Err(GitHubSignInError::Browser)
    } else {
        Ok(())
    }
}

/// A device flow that answers from fixed values and counts its calls.
struct FakeFlow<'a> {
    user_code: &'static str,
    started: Cell<u32>,
    finished: Cell<u32>,
    expiring: bool,
    /// Run while "waiting on GitHub", after the code was shown.
    during_wait: Option<Box<dyn FnMut() + 'a>>,
    /// Told once the account was read, just before the sign-in records.
    after_account: Option<std::sync::mpsc::Sender<()>>,
    finish_error: Option<GitHubSignInError>,
    /// The scopes GitHub grants.
    scopes: Vec<String>,
}

impl FakeFlow<'_> {
    fn new() -> Self {
        Self {
            user_code: "ABCD-1234",
            started: Cell::new(0),
            finished: Cell::new(0),
            expiring: true,
            during_wait: None,
            after_account: None,
            finish_error: None,
            scopes: vec!["repo".to_owned()],
        }
    }
}

impl GitHubDeviceFlow for FakeFlow<'_> {
    fn start(
        &mut self,
        client_id: &str,
        _cancel: &CancelToken,
    ) -> Result<String, GitHubSignInError> {
        assert_eq!(client_id, CLIENT);
        self.started.set(self.started.get() + 1);
        Ok(self.user_code.to_owned())
    }

    fn finish(
        &mut self,
        _client_id: &str,
        _cancel: &CancelToken,
    ) -> Result<GitHubTokens, GitHubSignInError> {
        self.finished.set(self.finished.get() + 1);
        if let Some(during) = self.during_wait.as_mut() {
            during();
        }
        if let Some(error) = self.finish_error {
            return Err(error);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        let tokens = GitHubTokens {
            access_token: Zeroizing::new(ACCESS.to_owned()),
            refresh_token: self
                .expiring
                .then(|| Zeroizing::new("ghr_app_sign_in_refresh_8e01".to_owned())),
            expires_at: self.expiring.then_some(now + 8 * 60 * 60),
            refresh_expires_at: self.expiring.then_some(now + 180 * 24 * 60 * 60),
            scopes: self.scopes.clone(),
        };
        Ok(tokens)
    }

    fn account(
        &mut self,
        tokens: &GitHubTokens,
        _cancel: &CancelToken,
    ) -> Result<GitHubAccount, GitHubSignInError> {
        assert_eq!(tokens.access_token.as_str(), ACCESS);
        if let Some(read) = &self.after_account {
            // The receiver may have given up; the sign-in goes on either way.
            let _ = read.send(());
        }
        Ok(GitHubAccount {
            id: 583_231,
            login: "octo-cat".to_owned(),
        })
    }
}

#[test]
fn a_sign_in_adds_a_github_host_whose_token_reviews_load() {
    let fixture = fixture();
    let mut flow = FakeFlow::new();
    let signed_in = fixture
        .sign_in("github", &mut flow, &CancelToken::new())
        .expect("sign-in");
    assert!(signed_in.added);
    assert_eq!(signed_in.login, "octo-cat");
    assert_eq!(signed_in.scopes, ["repo"]);
    assert!(signed_in.expiring);
    assert!(signed_in.orphans.is_empty());
    assert_eq!(signed_in.revision, fixture.revision());
    assert!(fixture.holds_token("github", ACCESS));
    let store = ControlStore::open(&fixture.data).expect("control store");
    let status = store.review_host("github").expect("host");
    assert_eq!(status.kind(), ReviewHostKind::GitHub);
    let sign_in = status.sign_in().expect("signed in");
    assert_eq!(sign_in.login(), "octo-cat");
    assert_eq!(sign_in.client_id(), CLIENT);
}

#[test]
fn a_sign_in_replaces_a_pasted_token_and_deletes_it() {
    let fixture = fixture();
    fixture.add_pasted("github", ReviewHostKind::GitHub, None);
    let pasted_id = fixture.created.borrow()[0].clone();
    let mut flow = FakeFlow::new();
    flow.expiring = false;
    let signed_in = fixture
        .sign_in("github", &mut flow, &CancelToken::new())
        .expect("sign-in");
    assert!(!signed_in.added);
    assert!(!signed_in.expiring);
    assert!(signed_in.orphans.is_empty(), "{:?}", signed_in.orphans);
    assert!(fixture.holds_token("github", ACCESS));
    assert!(
        fixture.credentials.load(&pasted_id).is_err(),
        "the pasted token's item was deleted"
    );
}

#[test]
fn a_host_of_another_kind_is_refused_before_github_is_asked() {
    let fixture = fixture();
    fixture.add_pasted("gitlab", ReviewHostKind::GitLab, None);
    let mut flow = FakeFlow::new();
    let error = fixture
        .sign_in("gitlab", &mut flow, &CancelToken::new())
        .expect_err("refused");
    assert!(
        matches!(
            error,
            GitHubSignInFailure::Settings(ControlError::ReviewHostRefused(_))
        ),
        "{error:?}"
    );
    assert_eq!(flow.started.get(), 0);
}

#[test]
fn an_invalid_client_id_or_a_stale_revision_is_refused_before_github_is_asked() {
    let fixture = fixture();
    let mut flow = FakeFlow::new();
    let revision = fixture.revision();
    let error = fixture
        .sign_in_at(
            "github",
            "bad id!",
            revision,
            &mut flow,
            &CancelToken::new(),
        )
        .expect_err("client id");
    assert!(
        matches!(error, GitHubSignInFailure::Settings(_)),
        "{error:?}"
    );
    let error = fixture
        .sign_in_at(
            "github",
            CLIENT,
            revision + 1,
            &mut flow,
            &CancelToken::new(),
        )
        .expect_err("stale");
    assert!(
        matches!(
            error,
            GitHubSignInFailure::Settings(ControlError::Conflict { .. })
        ),
        "{error:?}"
    );
    assert_eq!(flow.started.get(), 0);
}

#[test]
fn a_settings_change_while_waiting_on_github_leaves_the_tokens_unrecorded() {
    let fixture = fixture();
    let data = fixture.data.clone();
    let credentials = &fixture.credentials;
    let created = &fixture.created;
    let mut flow = FakeFlow::new();
    flow.during_wait = Some(Box::new(move || {
        let mut store = ControlStore::open(&data).expect("control store");
        let revision = store.revision();
        let added = store
            .add_review_host(
                credentials,
                &NewReviewHost {
                    name: "other",
                    kind: ReviewHostKind::GitHubEnterprise,
                    base_url: Some("https://ghe.example.com"),
                    organization: None,
                },
                &Secret::new(PASTED.to_vec()).expect("token"),
                revision,
            )
            .expect("concurrent change");
        created.borrow_mut().push(added.binding.id().clone());
    }));
    let error = fixture
        .sign_in("github", &mut flow, &CancelToken::new())
        .expect_err("stale");
    assert!(
        matches!(
            error,
            GitHubSignInFailure::Record(ReviewHostCredentialError::Control(
                ControlError::Conflict { .. }
            ))
        ),
        "{error:?}"
    );
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_host("github").is_none());
}

#[test]
fn a_refused_browser_ends_the_sign_in_before_github_is_polled() {
    let fixture = fixture();
    let mut flow = FakeFlow::new();
    flow.user_code = REFUSED_CODE;
    let error = fixture
        .sign_in("github", &mut flow, &CancelToken::new())
        .expect_err("browser");
    assert!(
        matches!(
            error,
            GitHubSignInFailure::SignIn(GitHubSignInError::Browser)
        ),
        "{error:?}"
    );
    assert_eq!(flow.finished.get(), 0);
}

#[test]
fn a_cancel_or_a_refusal_on_github_records_nothing() {
    let fixture = fixture();
    let mut flow = FakeFlow::new();
    flow.finish_error = Some(GitHubSignInError::AccessDenied);
    let error = fixture
        .sign_in("github", &mut flow, &CancelToken::new())
        .expect_err("denied");
    assert!(
        matches!(
            error,
            GitHubSignInFailure::SignIn(GitHubSignInError::AccessDenied)
        ),
        "{error:?}"
    );
    let cancel = CancelToken::new();
    let mut flow = FakeFlow::new();
    let cancel_during = cancel.clone();
    flow.during_wait = Some(Box::new(move || cancel_during.cancel()));
    let error = fixture
        .sign_in("github", &mut flow, &cancel)
        .expect_err("cancelled");
    // GitHub issued the token before the cancel was seen, so the failure
    // says that it was not recorded.
    assert!(
        matches!(
            error,
            GitHubSignInFailure::Unrecorded(GitHubSignInError::Cancelled)
        ),
        "{error:?}"
    );
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_host("github").is_none());
}

#[test]
fn a_cancel_while_recording_waits_for_the_settings_leaves_the_token_unrecorded() {
    let fixture = fixture();
    let cancel = CancelToken::new();
    // While GitHub is "waiting", another writer takes the settings store and
    // keeps it until the sign-in has read the account, the last step before
    // it opens the settings to record. The writer then cancels and only after
    // that lets the store go, so whenever the sign-in gets the store, the
    // cancel is already set. The sign-in checks the cancel only once after
    // reading the account, after it got the store, so without that check
    // this sign-in would be recorded. Every wait is bounded: the writer waits
    // at most ten seconds for the signal, and the sign-in at most
    // `CONTROL_BUSY_WAIT` for the store.
    let data = fixture.data.clone();
    let canceller = cancel.clone();
    let (account_read, account_seen) = std::sync::mpsc::channel();
    let account_seen = Cell::new(Some(account_seen));
    let holder: RefCell<Option<std::thread::JoinHandle<bool>>> = RefCell::new(None);
    let mut flow = FakeFlow::new();
    flow.after_account = Some(account_read);
    flow.during_wait = Some(Box::new(|| {
        let store = ControlStore::open(&data).expect("held store");
        let canceller = canceller.clone();
        let account_seen = account_seen.take().expect("one wait");
        *holder.borrow_mut() = Some(std::thread::spawn(move || {
            let signalled = account_seen
                .recv_timeout(std::time::Duration::from_secs(10))
                .is_ok();
            canceller.cancel();
            drop(store);
            signalled
        }));
    }));
    let error = fixture
        .sign_in("github", &mut flow, &cancel)
        .expect_err("cancelled");
    let signalled = holder
        .borrow_mut()
        .take()
        .expect("the writer started")
        .join()
        .expect("writer");
    assert!(signalled, "the sign-in read the account");
    assert!(
        matches!(
            error,
            GitHubSignInFailure::Unrecorded(GitHubSignInError::Cancelled)
        ),
        "{error:?}"
    );
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_host("github").is_none());
}

#[test]
fn a_poll_whose_answer_was_lost_names_the_revoke_page() {
    let fixture = fixture();
    let mut flow = FakeFlow::new();
    flow.finish_error = Some(GitHubSignInError::TokenUncertain);
    let error = fixture
        .sign_in("github", &mut flow, &CancelToken::new())
        .expect_err("uncertain");
    assert!(
        matches!(
            error,
            GitHubSignInFailure::Unrecorded(GitHubSignInError::TokenUncertain)
        ),
        "{error:?}"
    );
    assert!(
        error.to_string().contains("may have issued a token"),
        "{error}"
    );
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_host("github").is_none());
}

#[test]
fn a_token_without_the_repo_scope_is_not_recorded() {
    let fixture = fixture();
    let mut flow = FakeFlow::new();
    flow.scopes = vec!["read:user".to_owned()];
    let error = fixture
        .sign_in("github", &mut flow, &CancelToken::new())
        .expect_err("scope");
    assert!(
        matches!(
            error,
            GitHubSignInFailure::Unrecorded(GitHubSignInError::ScopeMissing)
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains("not recorded"), "{error}");
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_host("github").is_none());
}
