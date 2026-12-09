//! Tests for the review host settings commands (ADR-0143).
//!
//! They use the real control journal and the real native credential store, so
//! the order of the store, the record, and the deletion is the one a user
//! sees. A made-up token stands in for a real one, and no test reaches a host.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use omgcode_core::control::{
    ControlStore, CredentialBinding, CredentialId, CredentialStore, NewReviewHost, ReviewHostAdded,
    Secret,
};
use omgcode_core::review_host::ReviewHostKind;
use serde_json::json;

use super::super::settings_changes::{Confirmation, FolderPurpose, SettingsPrompt};
use super::super::wire::{
    ReviewHostAddRequest, ReviewHostRemoveRequest, ReviewHostTokenRequest, SettingsOverview,
};
use super::super::{ClaudeCodeHost, DesktopConfig, DesktopService};
use crate::TokenSource;
use crate::test_support::{
    error_credential_ids, journal_credential_ids, private_data_root, reported_credential_ids,
};

/// A made-up token. It never reaches a host.
const TOKEN: &str = "rh_tok_0123456789abcdefABCDEF";
/// A second made-up token.
const NEXT_TOKEN: &str = "rh_tok_next_9876543210zyxwvu";

/// Answers confirmations in order and keeps each one.
struct Answers {
    answers: RefCell<VecDeque<bool>>,
    shown: RefCell<Vec<Confirmation>>,
}

impl Answers {
    fn with(answers: &[bool]) -> Self {
        Self {
            answers: RefCell::new(answers.iter().copied().collect()),
            shown: RefCell::default(),
        }
    }

    fn none() -> Self {
        Self::with(&[])
    }

    fn shown(&self) -> Vec<Confirmation> {
        self.shown.take()
    }
}

impl SettingsPrompt for Answers {
    fn pick_folder(&self, _purpose: FolderPurpose, _start: Option<&Path>) -> Option<PathBuf> {
        panic!("no folder dialog is expected");
    }

    fn confirm(&self, confirmation: &Confirmation) -> bool {
        self.shown.borrow_mut().push(confirmation.clone());
        self.answers
            .borrow_mut()
            .pop_front()
            .expect("an unexpected confirmation")
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    data: PathBuf,
    service: DesktopService,
    /// Items that a failed command reported in its error, and items a test
    /// added to the store directly. The journal may never name one, so the
    /// cleanup takes it from here.
    reported: RefCell<Vec<CredentialId>>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");
        private_data_root(&data);
        let service = DesktopService::open(DesktopConfig {
            data_root: data.clone(),
            // Never contacted: no turn is sent.
            endpoint: "http://127.0.0.1:9/v1".into(),
            token_source: TokenSource::Active,
            stream: false,
            claude_code: ClaudeCodeHost::default(),
        })
        .expect("desktop service");
        Self {
            _directory: directory,
            data,
            service,
            reported: RefCell::default(),
        }
    }

    /// Add a host to the store directly, as another process would. The item
    /// is tracked at once, and a failed call tracks the items its error names
    /// before the test panics, so the cleanup does not wait for a journal
    /// record.
    fn add_directly(&self, host: &NewReviewHost<'_>) -> ReviewHostAdded {
        let mut store = self.store();
        let revision = store.revision();
        let secret = Secret::new(TOKEN.as_bytes().to_vec()).expect("a secret");
        match store.add_review_host(&self.credentials(), host, &secret, revision) {
            Ok(added) => {
                self.reported.borrow_mut().push(added.binding.id().clone());
                added
            }
            Err(error) => {
                self.reported
                    .borrow_mut()
                    .extend(error_credential_ids(&error));
                panic!("a direct add failed: {error:?}");
            }
        }
    }

    /// Keep what a failed command reports, then return the result unchanged.
    fn noting(
        &self,
        result: Result<SettingsOverview, super::super::DesktopError>,
    ) -> Result<SettingsOverview, super::super::DesktopError> {
        if let Err(error) = &result {
            self.reported
                .borrow_mut()
                .extend(reported_credential_ids(error.code(), error.message()));
        }
        result
    }

    fn store(&self) -> ControlStore {
        ControlStore::open(&self.data).expect("control store")
    }

    fn revision(&self) -> u64 {
        self.store().revision()
    }

    fn credentials(&self) -> CredentialStore {
        CredentialStore::open(&self.data).expect("credential store")
    }

    /// The binding the named host holds now.
    fn binding(&self, name: &str) -> CredentialBinding {
        self.store()
            .review_host(name)
            .expect("a recorded host")
            .binding()
            .expect("a token account")
            .clone()
    }

    fn add(
        &self,
        body: serde_json::Value,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, super::super::DesktopError> {
        let mut body = body;
        body["revision"] = json!(self.revision());
        let request: ReviewHostAddRequest = serde_json::from_value(body).expect("a request");
        self.noting(self.service.settings_add_review_host(request, prompt))
    }

    fn set_token(
        &self,
        name: &str,
        token: &str,
    ) -> Result<SettingsOverview, super::super::DesktopError> {
        let request: ReviewHostTokenRequest = serde_json::from_value(json!({
            "revision": self.revision(),
            "name": name,
            "token": token,
        }))
        .expect("a request");
        self.noting(self.service.settings_set_review_host_token(request))
    }

    fn remove(
        &self,
        name: &str,
        prompt: &dyn SettingsPrompt,
    ) -> Result<SettingsOverview, super::super::DesktopError> {
        self.noting(self.service.settings_remove_review_host(
            ReviewHostRemoveRequest {
                revision: self.revision(),
                name: name.to_owned(),
            },
            prompt,
        ))
    }

    /// Whether a made-up token is readable under this binding.
    fn token_present(&self, binding: &CredentialBinding) -> bool {
        self.credentials().load(binding.id()).is_ok()
    }
}

/// A test deletes the native items its own journal ever named, and the ones a
/// failed command reported, also after a failed assertion, and nothing else:
/// another test or a real profile may hold items in the same native store. The
/// history includes an item that a rotation or a removal ended and could not
/// delete, which no current binding names.
impl Drop for Fixture {
    fn drop(&mut self) {
        let Ok(credentials) = CredentialStore::open(&self.data) else {
            return;
        };
        let mut ids = std::mem::take(self.reported.get_mut());
        ids.extend(journal_credential_ids(&self.data));
        for id in ids {
            // The service may already have deleted it, or a test may have
            // deleted it to show an unreadable token.
            let _ = credentials.delete(&id);
        }
    }
}

fn github(name: &str) -> serde_json::Value {
    json!({ "name": name, "kind": "github", "token": TOKEN })
}

fn enterprise(name: &str, base_url: &str) -> serde_json::Value {
    json!({
        "name": name,
        "kind": "github_enterprise",
        "base_url": base_url,
        "token": TOKEN,
    })
}

/// Every file under `directory` that holds `needle`.
fn files_holding(directory: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).expect("read directory") {
            let entry = entry.expect("directory entry");
            let kind = entry.file_type().expect("file type");
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                let bytes = fs::read(entry.path()).expect("read file");
                if bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes())
                {
                    found.push(entry.path());
                }
            }
        }
    }
    found
}

#[test]
fn adding_a_host_confirms_it_then_records_it_with_a_readable_token() {
    let fixture = Fixture::new();
    let answers = Answers::with(&[true]);
    let before = fixture.revision();
    let overview = fixture.add(github("work"), &answers).expect("added");
    assert!(fixture.revision() > before);

    let [host] = overview.review_hosts.as_slice() else {
        panic!("one host expected: {:?}", overview.review_hosts);
    };
    assert_eq!(host.name, "work");
    assert_eq!(host.kind, "github");
    assert_eq!(host.rest_origin, "https://api.github.com");
    assert!(host.token_readable);

    let [confirmation] = answers.shown().try_into().expect("one confirmation");
    assert_eq!(confirmation.title, "Add a review host and store its token");
    assert!(
        confirmation.message.contains("https://api.github.com"),
        "{}",
        confirmation.message
    );
    assert!(confirmation.message.contains("work"));
    assert!(!confirmation.message.contains(TOKEN));
    // A named provider's address was not typed, so no private-network note.
    assert!(!confirmation.message.contains("private network"));
    assert!(fixture.token_present(&fixture.binding("work")));
}

#[test]
fn a_self_hosted_confirmation_names_the_address_and_the_private_network_rule() {
    let fixture = Fixture::new();
    let answers = Answers::with(&[true]);
    let overview = fixture
        .add(enterprise("ghe", "https://ghe.example.com/api"), &answers)
        .expect("added");
    let [host] = overview.review_hosts.as_slice() else {
        panic!("one host expected");
    };
    assert_eq!(host.kind, "github_enterprise");
    assert_eq!(
        host.base_url.as_deref(),
        Some("https://ghe.example.com/api")
    );
    // The token goes to the origin, not to the path.
    assert_eq!(host.rest_origin, "https://ghe.example.com");
    let [confirmation] = answers.shown().try_into().expect("one confirmation");
    assert!(
        confirmation.message.contains("https://ghe.example.com"),
        "{}",
        confirmation.message
    );
    assert!(confirmation.message.contains("private network"));
    assert!(confirmation.message.contains("loopback"));
}

#[test]
fn declining_the_confirmation_records_and_stores_nothing() {
    let fixture = Fixture::new();
    let before = fixture.revision();
    let answers = Answers::with(&[false]);
    let error = fixture.add(github("work"), &answers).expect_err("declined");
    assert_eq!(error.code(), "cancelled");
    assert_eq!(answers.shown().len(), 1);
    {
        // Released before the scan: an open store holds a lock on its journal.
        let store = fixture.store();
        assert_eq!(store.revision(), before);
        assert!(store.review_hosts().is_empty());
    }
    assert!(files_holding(&fixture.data, TOKEN).is_empty());
}

#[test]
fn a_request_core_would_refuse_is_refused_before_any_dialog() {
    let fixture = Fixture::new();
    let never = Answers::none();
    let before = fixture.revision();

    let mut cases: Vec<(&str, serde_json::Value, &str)> = vec![
        // Core's rules, shown without a dialog.
        (
            "an upper-case name",
            json!({"name": "Work", "kind": "github", "token": TOKEN}),
            "control",
        ),
        (
            "an empty name",
            json!({"name": "", "kind": "github", "token": TOKEN}),
            "control",
        ),
        (
            "a base URL on a fixed kind",
            json!({"name": "a", "kind": "github", "base_url": "https://x.example.com", "token": TOKEN}),
            "control",
        ),
        (
            "a self-hosted kind without a base URL",
            json!({"name": "a", "kind": "gitlab_self_managed", "token": TOKEN}),
            "control",
        ),
        (
            "a plain-text address",
            enterprise("a", "http://ghe.example.com"),
            "control",
        ),
        (
            "a base URL that is not in normal form",
            enterprise("a", "https://ghe.example.com/"),
            "control",
        ),
        (
            "a loopback address",
            enterprise("a", "https://127.0.0.1"),
            "control",
        ),
        (
            "an organization on a kind that takes none",
            json!({"name": "a", "kind": "github", "organization": "acme", "token": TOKEN}),
            "control",
        ),
        (
            "a token with a space",
            json!({"name": "a", "kind": "github", "token": "has a space"}),
            "control",
        ),
        (
            "a token with a non-ASCII character",
            json!({"name": "a", "kind": "github", "token": "tok\u{e9}n"}),
            "control",
        ),
        // The window's own input checks.
        (
            "an empty token",
            json!({"name": "a", "kind": "github", "token": ""}),
            "invalid_request",
        ),
        (
            "a token with a line break",
            json!({"name": "a", "kind": "github", "token": "tok\nen"}),
            "invalid_request",
        ),
        (
            "an over-long name",
            json!({"name": "a".repeat(300), "kind": "github", "token": TOKEN}),
            "invalid_request",
        ),
        (
            "an over-long base URL",
            json!({
                "name": "a",
                "kind": "github_enterprise",
                "base_url": format!("https://{}.example.com", "a".repeat(400)),
                "token": TOKEN,
            }),
            "invalid_request",
        ),
    ];
    // A duplicate is refused too, once a host exists.
    fixture
        .add(github("work"), &Answers::with(&[true]))
        .expect("first host");
    let recorded = fixture.revision();
    cases.push(("a duplicate name", github("work"), "control"));
    // A second account of the same host is allowed (ADR-0149), but not with
    // a username Git cannot send.
    cases.push((
        "a username with a colon",
        json!({"name": "again", "kind": "github", "token": TOKEN, "username": "a:b"}),
        "invalid_request",
    ));

    for (label, body, code) in cases {
        let error = fixture.add(body, &never).expect_err(label);
        assert_eq!(error.code(), code, "{label}: {error}");
        assert!(!error.to_string().contains(TOKEN), "{label}: {error}");
    }
    assert!(never.shown().is_empty(), "a dialog was shown");
    assert!(recorded > before, "the first host was not recorded");
    assert_eq!(fixture.revision(), recorded, "a refusal recorded something");
    assert_eq!(fixture.store().review_hosts().len(), 1);
}

#[test]
fn a_stale_revision_is_refused_before_the_dialog_and_after_it() {
    let fixture = Fixture::new();
    let never = Answers::none();
    let request: ReviewHostAddRequest = serde_json::from_value(json!({
        "revision": fixture.revision() + 7,
        "name": "work",
        "kind": "github",
        "token": TOKEN,
    }))
    .expect("a request");
    let error = fixture
        .service
        .settings_add_review_host(request, &never)
        .expect_err("stale");
    assert_eq!(error.code(), "stale_revision");
    assert!(never.shown().is_empty());

    // A change made while the dialog is open makes the confirmed change stale.
    struct ChangesWhileAsking<'a>(&'a Fixture);
    impl SettingsPrompt for ChangesWhileAsking<'_> {
        fn pick_folder(&self, _: FolderPurpose, _: Option<&Path>) -> Option<PathBuf> {
            None
        }
        fn confirm(&self, _confirmation: &Confirmation) -> bool {
            // The service holds its one-change flag but not the journal, so
            // another process (the trusted CLI) can change the settings now.
            drop(self.0.add_directly(&NewReviewHost {
                name: "other",
                kind: ReviewHostKind::GitHub,
                base_url: None,
                organization: None,
            }));
            true
        }
    }
    let error = fixture
        .add(
            json!({"name": "work", "kind": "github_enterprise", "base_url": "https://ghe.example.com", "token": TOKEN}),
            &ChangesWhileAsking(&fixture),
        )
        .expect_err("stale after the dialog");
    assert_eq!(error.code(), "stale_revision");
    let store = fixture.store();
    assert!(store.review_host("other").is_some());
    assert!(store.review_host("work").is_none());
}

#[test]
fn setting_a_token_binds_a_new_item_deletes_the_old_one_and_shows_no_dialog() {
    let fixture = Fixture::new();
    fixture
        .add(github("work"), &Answers::with(&[true]))
        .expect("added");
    let old = fixture.binding("work");
    let overview = fixture.set_token("work", NEXT_TOKEN).expect("token set");
    let new = fixture.binding("work");
    assert_ne!(old.id(), new.id());
    assert!(!fixture.token_present(&old), "the old item survived");
    assert!(fixture.token_present(&new));
    let [host] = overview.review_hosts.as_slice() else {
        panic!("one host expected");
    };
    assert!(host.token_readable);
    assert!(files_holding(&fixture.data, NEXT_TOKEN).is_empty());
}

#[test]
fn setting_a_token_refuses_what_it_cannot_bind() {
    let fixture = Fixture::new();
    fixture
        .add(github("work"), &Answers::with(&[true]))
        .expect("added");
    let before = fixture.revision();
    let binding = fixture.binding("work");

    let error = fixture
        .set_token("nobody", NEXT_TOKEN)
        .expect_err("unknown");
    assert_eq!(error.code(), "control");
    let error = fixture.set_token("work", "has a space").expect_err("bad");
    assert_eq!(error.code(), "control");
    let error = fixture.set_token("work", "").expect_err("empty");
    assert_eq!(error.code(), "invalid_request");
    let error = fixture
        .set_token(&"a".repeat(300), NEXT_TOKEN)
        .expect_err("long");
    assert_eq!(error.code(), "invalid_request");
    for error in [
        fixture.set_token("work", "has a space").expect_err("bad"),
        fixture.set_token("work", "").expect_err("empty"),
    ] {
        assert!(!error.to_string().contains("has a space"), "{error}");
    }

    let stale: ReviewHostTokenRequest = serde_json::from_value(json!({
        "revision": before + 5, "name": "work", "token": NEXT_TOKEN,
    }))
    .expect("a request");
    let error = fixture
        .service
        .settings_set_review_host_token(stale)
        .expect_err("stale");
    assert_eq!(error.code(), "stale_revision");

    assert_eq!(fixture.revision(), before);
    assert_eq!(fixture.binding("work").id(), binding.id());
    assert!(fixture.token_present(&binding));
}

#[test]
fn removing_a_host_confirms_it_records_the_removal_and_deletes_the_token() {
    let fixture = Fixture::new();
    fixture
        .add(github("work"), &Answers::with(&[true]))
        .expect("added");
    fixture
        .add(
            enterprise("ghe", "https://ghe.example.com"),
            &Answers::with(&[true]),
        )
        .expect("second host");
    let binding = fixture.binding("work");
    let kept = fixture.binding("ghe");

    let answers = Answers::with(&[true]);
    let overview = fixture.remove("work", &answers).expect("removed");
    let [confirmation] = answers.shown().try_into().expect("one confirmation");
    assert_eq!(confirmation.title, "Remove the review host and its token");
    assert!(confirmation.message.contains("work"));
    assert!(confirmation.message.contains("delete its stored token"));
    // No review is bound yet, so the confirmation closes none.
    assert!(!confirmation.message.contains("closes"));

    let names: Vec<_> = overview
        .review_hosts
        .iter()
        .map(|host| host.name.as_str())
        .collect();
    assert_eq!(names, ["ghe"]);
    assert!(fixture.store().review_host("work").is_none());
    assert!(!fixture.token_present(&binding), "the token survived");
    assert!(
        fixture.token_present(&kept),
        "another host's token was lost"
    );
}

#[test]
fn declining_a_removal_changes_nothing() {
    let fixture = Fixture::new();
    fixture
        .add(github("work"), &Answers::with(&[true]))
        .expect("added");
    let binding = fixture.binding("work");
    let before = fixture.revision();
    let error = fixture
        .remove("work", &Answers::with(&[false]))
        .expect_err("declined");
    assert_eq!(error.code(), "cancelled");
    assert_eq!(fixture.revision(), before);
    assert!(fixture.store().review_host("work").is_some());
    assert!(fixture.token_present(&binding));
}

#[test]
fn removing_an_unknown_host_or_with_a_stale_revision_is_refused_before_the_dialog() {
    let fixture = Fixture::new();
    fixture
        .add(github("work"), &Answers::with(&[true]))
        .expect("added");
    let never = Answers::none();
    let error = fixture.remove("nobody", &never).expect_err("unknown");
    assert_eq!(error.code(), "control");
    let error = fixture
        .service
        .settings_remove_review_host(
            ReviewHostRemoveRequest {
                revision: fixture.revision() + 3,
                name: "work".into(),
            },
            &never,
        )
        .expect_err("stale");
    assert_eq!(error.code(), "stale_revision");
    let error = fixture
        .remove(&"a".repeat(300), &never)
        .expect_err("too long");
    assert_eq!(error.code(), "invalid_request");
    assert!(never.shown().is_empty());
    assert!(fixture.store().review_host("work").is_some());
}

#[test]
fn a_removal_confirmation_counts_the_reviews_it_closes() {
    // No review exists until review folders do, so the count is only
    // exercised through the text builder.
    let none = super::removal_confirmation("work", "GitHub", 0);
    let one = super::removal_confirmation("work", "GitHub", 1);
    let many = super::removal_confirmation("work", "GitHub", 3);
    assert!(!none.message.contains("closes"));
    assert!(one.message.contains("closes the 1 review bound"));
    assert!(many.message.contains("closes the 3 reviews bound"));
}

#[test]
fn no_token_reaches_the_journal_the_overview_or_an_error() {
    let fixture = Fixture::new();
    let overview = fixture
        .add(github("work"), &Answers::with(&[true]))
        .expect("added");
    let overview_after = fixture.set_token("work", NEXT_TOKEN).expect("token set");
    for text in [format!("{overview:?}"), format!("{overview_after:?}")] {
        assert!(!text.contains(TOKEN) && !text.contains(NEXT_TOKEN));
    }
    let wire = serde_json::to_string(&overview_after).expect("overview as JSON");
    assert!(
        !wire.contains(TOKEN) && !wire.contains(NEXT_TOKEN),
        "{wire}"
    );
    for token in [TOKEN, NEXT_TOKEN] {
        assert!(
            files_holding(&fixture.data, token).is_empty(),
            "a file holds a token"
        );
    }

    // A request's Debug text never shows the token.
    let request: ReviewHostAddRequest = serde_json::from_value(json!({
        "revision": 1, "name": "work", "kind": "github", "token": TOKEN,
    }))
    .expect("a request");
    assert!(!format!("{request:?}").contains(TOKEN));
    let request: ReviewHostTokenRequest = serde_json::from_value(json!({
        "revision": 1, "name": "work", "token": TOKEN,
    }))
    .expect("a request");
    assert!(!format!("{request:?}").contains(TOKEN));
}

#[test]
fn a_request_with_an_unknown_field_or_kind_does_not_deserialize() {
    for body in [
        json!({"revision": 1, "name": "a", "kind": "github", "token": TOKEN, "extra": 1}),
        json!({"revision": 1, "name": "a", "kind": "GitHub", "token": TOKEN}),
        json!({"revision": 1, "name": "a", "kind": "bitbucket", "token": TOKEN}),
        json!({"revision": 1, "name": "a", "token": TOKEN}),
        json!({"revision": 1, "name": "a", "kind": "github"}),
    ] {
        assert!(
            serde_json::from_value::<ReviewHostAddRequest>(body).is_err(),
            "a bad request deserialized"
        );
    }
    assert!(
        serde_json::from_value::<ReviewHostTokenRequest>(
            json!({"revision": 1, "name": "a", "token": TOKEN, "base_url": "x"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ReviewHostRemoveRequest>(
            json!({"revision": 1, "name": "a", "token": TOKEN})
        )
        .is_err()
    );
}

#[test]
fn a_host_whose_token_cannot_be_read_is_shown_as_unreadable() {
    let fixture = Fixture::new();
    fixture
        .add(github("work"), &Answers::with(&[true]))
        .expect("added");
    let binding = fixture.binding("work");
    // Delete the item behind the host's back, as an operator could.
    fixture
        .credentials()
        .delete(binding.id())
        .expect("delete the item");
    let overview = fixture.service.settings_overview().expect("overview");
    let [host] = overview.review_hosts.as_slice() else {
        panic!("one host expected");
    };
    assert!(!host.token_readable);
}
