//! Review host records against the real control journal and the real native
//! credential store. On Linux these need an unlocked Secret Service default
//! collection and fail without one. Tests of the replay rules need neither.

use super::*;
use std::cell::RefCell;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::control::{
    AuditEntry, FILE_NAME, MAX_BYTES, PackageAuth, PackageProfileDeclaration,
    ProviderProfileDeclaration, SubscriptionRegistration,
};
use crate::test_support::{error_credential_ids, journal_credential_ids, private_data_root};

const SENTINEL: &[u8] = b"omgcode-review-host-sentinel-token-5f2a";
const OTHER_SENTINEL: &[u8] = b"omgcode-review-host-other-token-91bc";
const REGISTRY: &str = "https://registry.example.com/api/";

struct Fixture {
    data: PathBuf,
    credentials: CredentialStore,
    /// Every native item the test stored, tracked when it was created, so the
    /// cleanup never depends on replaying the journal.
    tracked: RefCell<Vec<CredentialId>>,
    _directory: tempfile::TempDir,
}

impl Fixture {
    fn store(&self) -> ControlStore {
        ControlStore::open(&self.data).expect("control store")
    }

    /// Delete this item when the test ends, also after a failed assertion.
    fn track(&self, id: &CredentialId) {
        self.tracked.borrow_mut().push(id.clone());
    }

    /// The success of a store-and-bind call. A failure tracks every item the
    /// error names before it panics, so the cleanup does not depend on the
    /// journal having recorded a binding.
    fn stored<T>(&self, what: &str, result: Result<T, ReviewHostCredentialError>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => {
                for id in error_credential_ids(&error) {
                    self.track(&id);
                }
                panic!("{what} failed: {error:?}");
            }
        }
    }
}

impl Fixture {
    /// Delete the native items the test stored, and only those: every item the
    /// test tracked when it was created, and every item this fixture's own
    /// journal ever named, including one a rotation or a removal ended whose
    /// deletion failed. Another test or a real profile may hold items in the
    /// same native store, so nothing else is touched.
    ///
    /// A test can call this to prove the cleanup, because it checks the store
    /// itself and not the directory that is removed with the fixture.
    fn clean_up(&mut self) {
        let mut ids = std::mem::take(self.tracked.get_mut());
        ids.extend(journal_credential_ids(&self.data));
        for id in ids {
            // The operation under test may already have deleted it.
            let _ = self.credentials.delete(&id);
        }
    }
}

/// A test cleans up when it ends, also after a failed assertion.
impl Drop for Fixture {
    fn drop(&mut self) {
        self.clean_up();
    }
}

/// A private data root with a control journal and a native credential store.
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
        tracked: RefCell::new(Vec::new()),
        _directory: directory,
    }
}

fn secret(bytes: &[u8]) -> Secret {
    Secret::new(bytes.to_vec()).expect("secret")
}

fn journal(data: &Path) -> Vec<u8> {
    fs::read(data.join(FILE_NAME)).expect("journal bytes")
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn new_id() -> CredentialId {
    CredentialId::parse(&Uuid::new_v4().simple().to_string()).expect("id")
}

fn bound(id: &CredentialId) -> CredentialBinding {
    CredentialBinding::new(id.clone(), CredentialBackend::WindowsDpapi)
}

fn github(name: &str) -> NewReviewHost<'_> {
    NewReviewHost {
        name,
        kind: ReviewHostKind::GitHub,
        base_url: None,
        organization: None,
    }
}

fn enterprise<'a>(name: &'a str, base_url: &'a str) -> NewReviewHost<'a> {
    NewReviewHost {
        name,
        kind: ReviewHostKind::GitHubEnterprise,
        base_url: Some(base_url),
        organization: None,
    }
}

/// Add a host, and track its native item before anything else can fail, so a
/// later assertion cannot leave the item in the native store.
fn add(
    fixture: &Fixture,
    store: &mut ControlStore,
    host: &NewReviewHost<'_>,
    token: &[u8],
) -> ReviewHostAdded {
    let revision = store.revision();
    let added = fixture.stored(
        "add review host",
        store.add_review_host(&fixture.credentials, host, &secret(token), revision),
    );
    fixture.track(added.binding.id());
    added
}

fn record(
    name: &str,
    kind: ReviewHostKind,
    base_url: Option<&str>,
    organization: Option<&str>,
) -> ReviewHostRecord {
    ReviewHostRecord {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        kind,
        base_url: base_url.map(str::to_owned),
        organization: organization.map(str::to_owned),
    }
}

fn github_record(name: &str) -> ReviewHostRecord {
    record(name, ReviewHostKind::GitHub, None, None)
}

fn added(host: &ReviewHostRecord, id: &CredentialId) -> Action {
    Action::ReviewHostAdded {
        host: host.clone(),
        binding: Some(bound(id)),
        sign_in: None,
        credential_manager: None,
        username: None,
    }
}

fn removed(host_id: Uuid, id: &CredentialId) -> Action {
    Action::ReviewHostRemoved {
        host_id,
        credential_id: Some(id.clone()),
        closed_reviews: Vec::new(),
    }
}

fn invalid(result: Result<(), ControlError>) -> &'static str {
    match result {
        Err(ControlError::Invalid(reason)) => reason,
        other => panic!("expected an invalid record, got {other:?}"),
    }
}

/// A host and its token are recorded, replayed, listed, and removed without a
/// token byte in the journal, and the native item outlives the removal record.
#[test]
fn hosts_are_recorded_replayed_and_removed_without_token_bytes() {
    let fixture = fixture();
    let (data, credentials) = (&fixture.data, &fixture.credentials);
    let mut store = fixture.store();
    let revision = store.revision();
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    assert_eq!(store.revision(), revision + 1);
    assert_eq!(
        credentials
            .load(host.binding.id())
            .expect("stored")
            .expose(),
        SENTINEL
    );
    let status = store.review_host("acme-github").expect("host");
    assert_eq!(status.id(), host.host_id);
    assert_eq!(status.kind(), ReviewHostKind::GitHub);
    assert_eq!(status.rest_origin(), "https://api.github.com");
    assert_eq!(status.binding(), Some(&host.binding));
    let encoded = serde_json::to_value(store.snapshot()).expect("snapshot");
    let shown = &encoded["review_hosts"][0];
    assert_eq!(shown["name"], "acme-github");
    assert_eq!(shown["kind"], "github");
    assert_eq!(shown["rest_origin"], "https://api.github.com");
    assert_eq!(
        shown["binding"]["credential_id"],
        host.binding.id().as_str()
    );
    assert_eq!(shown["binding"]["backend"], credentials.backend().as_str());
    assert!(shown.get("base_url").is_none() && shown.get("organization").is_none());
    drop(store);
    let bytes = journal(data);
    assert!(contains(&bytes, b"review_host_added"));
    assert!(!contains(&bytes, SENTINEL));

    // Replay restores the host and its binding.
    let mut reopened = fixture.store();
    assert_eq!(
        reopened
            .review_host("acme-github")
            .map(ReviewHostStatus::id),
        Some(host.host_id)
    );
    let revision = reopened.revision();
    let unbinding = reopened
        .unbind_review_host("acme-github", revision)
        .expect("unbind");
    assert_eq!(reopened.revision(), revision + 1);
    assert!(reopened.review_host("acme-github").is_none());
    assert!(reopened.review_hosts().is_empty());
    assert_eq!(unbinding.host_id(), host.host_id);
    assert_eq!(unbinding.name(), "acme-github");
    assert_eq!(unbinding.credential_id(), Some(host.binding.id()));
    assert!(unbinding.closed_reviews().is_empty());
    // The removal is recorded first: the item still exists, and no record
    // names it, so nothing can send it.
    assert_eq!(
        credentials
            .load(host.binding.id())
            .expect("kept until finish")
            .expose(),
        SENTINEL
    );
    assert!(matches!(
        reopened.load_review_host(credentials, host.host_id, "https://api.github.com", None),
        Err(ReviewHostUseError::Changed)
    ));
    let removal = unbinding.finish(credentials);
    assert!(removal.orphan.is_none());
    assert_eq!(removal.removed, Some(host.binding.id().clone()));
    assert_eq!(removal.host_id, host.host_id);
    assert!(matches!(
        credentials.load(host.binding.id()),
        Err(CredentialError::NotFound)
    ));
    drop(reopened);
    let bytes = journal(data);
    assert!(contains(&bytes, b"review_host_removed"));
    assert!(!contains(&bytes, SENTINEL));
    assert!(fixture.store().review_hosts().is_empty());
}

/// An unbinding dropped without `finish` leaves an item no record names.
#[test]
fn an_unfinished_removal_leaves_an_unnamed_item_and_no_usable_host() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    let revision = store.revision();
    drop(
        store
            .unbind_review_host("acme-github", revision)
            .expect("unbind"),
    );
    assert!(store.review_hosts().is_empty());
    assert!(matches!(
        store.load_review_host(credentials, host.host_id, "https://api.github.com", None),
        Err(ReviewHostUseError::Changed)
    ));
    credentials
        .load(host.binding.id())
        .expect("the item is still there for the operator to delete");
}

/// The fixture's cleanup list names an item that a rotation or a removal ended,
/// not only the current bindings, so a failed deletion cannot leave one behind.
#[test]
fn the_journal_history_names_items_that_a_rotation_and_a_removal_ended() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let first = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    let revision = store.revision();
    let rotated = fixture.stored(
        "rotate",
        store.set_review_host_token(
            credentials,
            "acme-github",
            &secret(OTHER_SENTINEL),
            revision,
        ),
    );
    fixture.track(rotated.binding.id());
    let revision = store.revision();
    let removal = store
        .unbind_review_host("acme-github", revision)
        .expect("unbind")
        .finish(credentials);
    assert!(removal.orphan.is_none());
    drop(store);
    assert_eq!(
        journal_credential_ids(&fixture.data),
        vec![first.binding.id().clone(), rotated.binding.id().clone()],
        "neither item is bound now, and both are named"
    );
}

/// A removal names a stale revision or an unknown host before recording
/// anything.
#[test]
fn removing_an_unknown_host_or_with_a_stale_revision_is_refused() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let revision = store.revision();
    assert!(matches!(
        store.unbind_review_host("missing", revision),
        Err(ReviewHostCredentialError::Control(
            ControlError::UnknownReviewHost
        ))
    ));
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    assert!(matches!(
        store.unbind_review_host("acme-github", revision),
        Err(ReviewHostCredentialError::Control(
            ControlError::Conflict { .. }
        ))
    ));
    assert!(store.review_host("acme-github").is_some());
    credentials.load(host.binding.id()).expect("untouched");
}

/// A removal whose journal write may have reached the file keeps the token's
/// item and names it: replay then shows no host, so the error is the only
/// record of the identifier.
#[test]
fn an_uncertain_removal_names_the_token_it_keeps() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    store.fail_next_sync = true;
    let revision = store.revision();
    let error = store
        .unbind_review_host("acme-github", revision)
        .expect_err("uncertain");
    let ReviewHostCredentialError::RemovalUncertain { credential_id, .. } = &error else {
        panic!("expected an uncertain removal, got {error:?}");
    };
    assert_eq!(credential_id, host.binding.id());
    let text = error.to_string();
    assert!(text.contains(credential_id.as_str()), "{text}");
    assert!(!text.contains("sentinel"), "no token text: {text}");
    assert_eq!(
        credentials.load(credential_id).expect("kept").expose(),
        SENTINEL
    );
    drop(store);
    // The event reached the file, so replay removes the host and the item has
    // no record at all.
    let reopened = fixture.store();
    assert!(reopened.review_host("acme-github").is_none());
    credentials.load(host.binding.id()).expect("still there");
}

/// Names, endpoints, tokens, uniqueness, and the limit are checked before any
/// record or native item is written.
#[test]
fn invalid_requests_are_refused_before_anything_is_recorded() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    drop(add(&fixture, &mut store, &github("acme-github"), SENTINEL));
    drop(add(
        &fixture,
        &mut store,
        &enterprise("corp-ghe", "https://ghe.example.com"),
        SENTINEL,
    ));
    let before = (store.revision(), store.review_hosts().len());
    let long_name = "a".repeat(33);
    let refused = |store: &mut ControlStore, host: NewReviewHost<'_>, token: &[u8]| {
        let revision = store.revision();
        store
            .add_review_host(credentials, &host, &secret(token), revision)
            .expect_err("refused")
    };
    // A second account of a recorded endpoint is allowed (ADR-0149), so only
    // a recorded name is a duplicate.
    let cases: [(NewReviewHost<'_>, &[u8]); 9] = [
        (github(""), SENTINEL),
        (github("Bad Name"), SENTINEL),
        (github(&long_name), SENTINEL),
        // A name that is already recorded.
        (github("acme-github"), SENTINEL),
        // A fixed kind takes no base URL, a self-hosted kind needs a safe one.
        (enterprise("plain-http", "http://ghe.example.com"), SENTINEL),
        (enterprise("loopback", "https://localhost"), SENTINEL),
        (enterprise("literal", "https://10.0.0.5"), SENTINEL),
        // A token must be visible ASCII.
        (github("space-token"), &b"has a space"[..]),
        (github("newline-token"), &b"first\nsecond"[..]),
    ];
    for (host, token) in cases {
        let name = host.name.to_owned();
        let error = refused(&mut store, host, token);
        assert!(
            matches!(
                error,
                ReviewHostCredentialError::Control(ControlError::ReviewHostRefused(_))
            ),
            "{name}: {error:?}"
        );
        assert!(
            !error.to_string().contains("has a space"),
            "no refusal repeats a token: {error}"
        );
    }
    assert_eq!((store.revision(), store.review_hosts().len()), before);

    // A fixed kind with a base URL.
    let mut with_url = github("fixed-with-url");
    with_url.base_url = Some("https://github.example.com");
    assert!(matches!(
        refused(&mut store, with_url, SENTINEL),
        ReviewHostCredentialError::Control(ControlError::ReviewHostRefused(_))
    ));
    // A stale revision names the conflict the caller re-reads on.
    let stale = store
        .add_review_host(credentials, &github("fresh-github"), &secret(SENTINEL), 0)
        .expect_err("stale");
    assert!(matches!(
        stale,
        ReviewHostCredentialError::Control(ControlError::Conflict { .. })
    ));
    assert_eq!((store.revision(), store.review_hosts().len()), before);
    // Nothing a refused request carried reached the journal.
    let data = fixture.data.clone();
    drop(store);
    let bytes = journal(&data);
    assert!(!contains(&bytes, b"has a space") && !contains(&bytes, SENTINEL));
}

/// At most 16 hosts are recorded.
#[test]
fn the_sixteenth_host_is_the_last() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    for index in 0..MAX_REVIEW_HOSTS {
        let revision = store.next_revision().expect("revision");
        let record = record(
            &format!("host-{index}"),
            ReviewHostKind::GitHubEnterprise,
            Some(&format!("https://ghe{index}.example.com")),
            None,
        );
        store
            .append(added(&record, &new_id()), revision)
            .expect("record");
    }
    assert_eq!(store.review_hosts().len(), MAX_REVIEW_HOSTS);
    let revision = store.revision();
    let error = store
        .add_review_host(
            credentials,
            &github("one-too-many"),
            &secret(SENTINEL),
            revision,
        )
        .expect_err("limit");
    assert!(matches!(
        error,
        ReviewHostCredentialError::Control(ControlError::ReviewHostRefused(reason))
            if reason.contains("16")
    ));
}

/// A token set later is a new native item, bound before the old one is
/// deleted, and neither token enters the journal.
#[test]
fn setting_a_token_binds_a_new_item_and_deletes_the_old_one() {
    let fixture = fixture();
    let (data, credentials) = (&fixture.data, &fixture.credentials);
    let mut store = fixture.store();
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    let revision = store.revision();
    let set = fixture.stored(
        "set token",
        store.set_review_host_token(
            credentials,
            "acme-github",
            &secret(OTHER_SENTINEL),
            revision,
        ),
    );
    fixture.track(set.binding.id());
    assert_eq!(set.host_id, host.host_id);
    assert_eq!(set.replaced, Some(host.binding.id().clone()));
    assert!(set.orphan.is_none());
    assert_ne!(set.binding.id(), host.binding.id());
    assert_eq!(store.revision(), revision + 1);
    assert_eq!(
        store.review_host("acme-github").expect("host").binding(),
        Some(&set.binding)
    );
    assert_eq!(
        credentials.load(set.binding.id()).expect("new").expose(),
        OTHER_SENTINEL
    );
    assert!(matches!(
        credentials.load(host.binding.id()),
        Err(CredentialError::NotFound)
    ));
    drop(store);
    let bytes = journal(data);
    assert!(contains(&bytes, b"review_host_token_bound"));
    assert!(!contains(&bytes, SENTINEL) && !contains(&bytes, OTHER_SENTINEL));
    // Replay restores the new binding only.
    let reopened = fixture.store();
    assert_eq!(
        reopened.review_host("acme-github").expect("host").binding(),
        Some(&set.binding)
    );
}

/// An unknown host, a stale revision, and an invalid token change nothing and
/// leave the bound token in place.
#[test]
fn setting_a_token_refuses_what_it_cannot_bind() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    let revision = store.revision();
    assert!(matches!(
        store.set_review_host_token(credentials, "missing", &secret(OTHER_SENTINEL), revision),
        Err(ReviewHostCredentialError::Control(
            ControlError::UnknownReviewHost
        ))
    ));
    assert!(matches!(
        store.set_review_host_token(credentials, "acme-github", &secret(OTHER_SENTINEL), 0),
        Err(ReviewHostCredentialError::Control(
            ControlError::Conflict { .. }
        ))
    ));
    assert!(matches!(
        store.set_review_host_token(credentials, "acme-github", &secret(b"two words"), revision),
        Err(ReviewHostCredentialError::Control(
            ControlError::ReviewHostRefused(_)
        ))
    ));
    assert_eq!(store.revision(), revision);
    assert_eq!(
        store.review_host("acme-github").expect("host").binding(),
        Some(&host.binding)
    );
    assert_eq!(
        credentials.load(host.binding.id()).expect("kept").expose(),
        SENTINEL
    );
}

/// A binding whose journal write may have reached the file keeps the new item
/// and reports its identifier, and replay then shows the binding.
#[test]
fn an_uncertain_registration_keeps_the_token_it_may_name() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    store.fail_next_sync = true;
    let revision = store.revision();
    let error = store
        .add_review_host(
            credentials,
            &github("acme-github"),
            &secret(SENTINEL),
            revision,
        )
        .expect_err("uncertain");
    let ReviewHostCredentialError::BindingUncertain {
        credential_id,
        replaced,
        ..
    } = &error
    else {
        panic!("expected an uncertain binding, got {error:?}");
    };
    fixture.track(credential_id);
    assert!(replaced.is_none());
    let text = error.to_string();
    assert!(text.contains(credential_id.as_str()));
    assert!(!text.contains("sentinel"), "no token text: {text}");
    assert_eq!(
        credentials.load(credential_id).expect("kept").expose(),
        SENTINEL
    );
    drop(store);
    let reopened = fixture.store();
    assert_eq!(
        reopened.review_host("acme-github").map(|status| status
            .binding()
            .expect("binding")
            .id()
            .clone()),
        Some(credential_id.clone())
    );
}

/// A failed store-and-bind call tracks the item its error names before the
/// test panics, and the cleanup then deletes it from the native store, so the
/// cleanup does not depend on the journal.
#[test]
fn a_failed_call_tracks_the_item_its_error_names_before_it_panics() {
    let mut fixture = fixture();
    let mut store = fixture.store();
    store.fail_next_sync = true;
    let revision = store.revision();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        fixture.stored(
            "add",
            store.add_review_host(
                &fixture.credentials,
                &github("acme-github"),
                &secret(SENTINEL),
                revision,
            ),
        )
    }));
    assert!(outcome.is_err(), "the uncertain binding fails the call");
    let tracked = fixture.tracked.borrow().clone();
    assert_eq!(tracked.len(), 1, "the error names one item");
    fixture
        .credentials
        .load(&tracked[0])
        .expect("the item is kept until the fixture deletes it");
    // The store holds the journal's lock; the cleanup also reads the journal.
    drop(store);
    fixture.clean_up();
    assert!(
        matches!(
            fixture.credentials.load(&tracked[0]),
            Err(CredentialError::NotFound)
        ),
        "the cleanup deleted the item the error named"
    );
}

/// A token whose rebinding may have reached the file keeps both items.
#[test]
fn an_uncertain_rebinding_keeps_both_tokens() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    store.fail_next_sync = true;
    let revision = store.revision();
    let error = store
        .set_review_host_token(
            credentials,
            "acme-github",
            &secret(OTHER_SENTINEL),
            revision,
        )
        .expect_err("uncertain");
    let ReviewHostCredentialError::BindingUncertain {
        credential_id,
        replaced,
        ..
    } = &error
    else {
        panic!("expected an uncertain binding, got {error:?}");
    };
    fixture.track(credential_id);
    assert_eq!(replaced.as_ref(), Some(host.binding.id()));
    credentials.load(credential_id).expect("new item kept");
    credentials.load(host.binding.id()).expect("old item kept");
}

/// Only the recorded host and origin load, an unreadable token is an error and
/// never a request without one, and no message or `Debug` shows a token.
#[test]
fn loading_checks_the_host_and_its_recorded_origin() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);

    let loaded = store
        .load_review_host(credentials, host.host_id, "https://api.github.com", None)
        .expect("loaded");
    assert_eq!(loaded.host_id(), host.host_id);
    assert_eq!(loaded.credential_id(), Some(host.binding.id()));
    assert_eq!(loaded.endpoint().kind(), ReviewHostKind::GitHub);
    assert_eq!(
        loaded.client().expect("client").kind(),
        ReviewHostKind::GitHub
    );
    let debug = format!("{loaded:?}");
    assert!(
        debug.contains("<redacted>") && !debug.contains("sentinel"),
        "{debug}"
    );
    store
        .check_review_host_token(credentials, "acme-github")
        .expect("readable");

    // Another origin, an unknown identifier, and an unknown name.
    for (id, origin) in [
        (host.host_id, "https://api.github.example.com"),
        (Uuid::new_v4(), "https://api.github.com"),
    ] {
        let error = store
            .load_review_host(credentials, id, origin, None)
            .expect_err("changed");
        assert!(matches!(error, ReviewHostUseError::Changed));
        assert_eq!(error.code(), "review_host_changed");
    }
    assert!(matches!(
        store.check_review_host_token(credentials, "missing"),
        Err(ReviewHostUseError::Changed)
    ));

    // The token's item is gone.
    credentials.delete(host.binding.id()).expect("delete");
    let error = store
        .load_review_host(credentials, host.host_id, "https://api.github.com", None)
        .expect_err("unreadable");
    assert!(matches!(
        error,
        ReviewHostUseError::Store {
            error: CredentialError::NotFound,
            ..
        }
    ));
    assert_eq!(error.code(), "review_host_unavailable");
    assert!(error.to_string().contains(host.binding.id().as_str()));
    assert!(!error.to_string().contains("sentinel"));
    assert!(matches!(
        store.check_review_host_token(credentials, "acme-github"),
        Err(ReviewHostUseError::Store { .. })
    ));
}

/// A host removed and added again under its name is another host, so a review
/// that bound the old one never reads the new token.
#[test]
fn a_host_added_again_is_not_the_host_a_review_bound() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let old = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    let revision = store.revision();
    let removal = store
        .unbind_review_host("acme-github", revision)
        .expect("unbind")
        .finish(credentials);
    assert!(removal.orphan.is_none());
    let new = add(&fixture, &mut store, &github("acme-github"), OTHER_SENTINEL);
    assert_ne!(old.host_id, new.host_id);
    assert!(matches!(
        store.load_review_host(credentials, old.host_id, "https://api.github.com", None),
        Err(ReviewHostUseError::Changed)
    ));
    store
        .load_review_host(credentials, new.host_id, "https://api.github.com", None)
        .expect("the new host loads");
}

/// A token stored by another backend is refused and never guessed at.
#[test]
fn a_binding_from_another_backend_is_refused() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let other_backend = match credentials.backend() {
        CredentialBackend::WindowsDpapi => CredentialBackend::LinuxSecretService,
        CredentialBackend::LinuxSecretService => CredentialBackend::WindowsDpapi,
    };
    let host = github_record("acme-github");
    let revision = store.next_revision().expect("revision");
    store
        .append(
            Action::ReviewHostAdded {
                host: host.clone(),
                binding: Some(CredentialBinding::new(new_id(), other_backend)),
                sign_in: None,
                credential_manager: None,
                username: None,
            },
            revision,
        )
        .expect("record");
    let error = store
        .load_review_host(credentials, host.id, "https://api.github.com", None)
        .expect_err("another backend");
    assert!(matches!(error, ReviewHostUseError::OtherBackend { .. }));
    assert_eq!(error.code(), "review_host_unavailable");
}

/// Every kind records its endpoint fields and derives its REST origin.
#[test]
fn every_kind_is_recorded_with_its_rest_origin() {
    let fixture = fixture();
    let store = fixture.store();
    let mut state = store.snapshot.clone();
    let cases = [
        (ReviewHostKind::GitHub, None, None, "https://api.github.com"),
        (
            ReviewHostKind::GitHubEnterprise,
            Some("https://ghe.example.com"),
            None,
            "https://ghe.example.com",
        ),
        (ReviewHostKind::GitLab, None, None, "https://gitlab.com"),
        (
            ReviewHostKind::GitLabSelfManaged,
            Some("https://gitlab.example.com:8443/gitlab"),
            None,
            "https://gitlab.example.com:8443",
        ),
        (
            ReviewHostKind::AzureDevOps,
            None,
            Some("contoso"),
            "https://dev.azure.com",
        ),
        (
            ReviewHostKind::AzureDevOpsServer,
            Some("https://tfs.example.com/tfs/DefaultCollection"),
            None,
            "https://tfs.example.com",
        ),
        (
            ReviewHostKind::BitbucketCloud,
            None,
            None,
            "https://api.bitbucket.org",
        ),
        (
            ReviewHostKind::BitbucketDataCenter,
            Some("https://bitbucket.example.com"),
            None,
            "https://bitbucket.example.com",
        ),
    ];
    for (index, (kind, base_url, organization, origin)) in cases.into_iter().enumerate() {
        let host = record(&format!("host-{index}"), kind, base_url, organization);
        apply(&mut state, &added(&host, &new_id())).unwrap_or_else(|error| {
            panic!("{kind:?} was refused: {error:?}");
        });
        let status = state.review_hosts().last().expect("recorded");
        assert_eq!(status.rest_origin(), origin, "{kind:?}");
        assert_eq!(status.kind(), kind);
    }
    assert_eq!(state.review_hosts().len(), ReviewHostKind::ALL.len());
}

/// `plan_review_host` runs the endpoint, name, uniqueness, and limit checks
/// without recording or touching native storage.
#[test]
fn planning_a_host_validates_without_recording() {
    let fixture = fixture();
    let mut store = fixture.store();
    let planned = store
        .plan_review_host(&enterprise("corp-ghe", "https://ghe.example.com:8443/git"))
        .expect("plan");
    assert_eq!(planned.rest_origin(), "https://ghe.example.com:8443");
    assert!(store.review_hosts().is_empty());
    drop(add(&fixture, &mut store, &github("acme-github"), SENTINEL));
    assert!(matches!(
        store.plan_review_host(&github("acme-github")),
        Err(ControlError::ReviewHostRefused(_))
    ));
    assert!(matches!(
        store.plan_review_host(&enterprise("corp-ghe", "http://ghe.example.com")),
        Err(ControlError::ReviewHostRefused(_))
    ));
}

/// Replay refuses host records that break the record rules.
#[test]
fn replay_rejects_invalid_review_host_records() {
    let fixture = fixture();
    let store = fixture.store();
    let state = store.snapshot.clone();
    let enterprise_record =
        |name: &str, url: Option<&str>| record(name, ReviewHostKind::GitHubEnterprise, url, None);
    let mut nil = github_record("nil-id");
    nil.id = Uuid::nil();
    let mut not_random = github_record("not-random");
    not_random.id = Uuid::from_u128(1);
    for (label, host) in [
        (
            "a trailing slash",
            enterprise_record("ghe", Some("https://ghe.example.com/")),
        ),
        (
            "an uppercase host",
            enterprise_record("ghe", Some("https://GHE.example.com")),
        ),
        (
            "a plain-HTTP URL",
            enterprise_record("ghe", Some("http://ghe.example.com")),
        ),
        (
            "a loopback name",
            enterprise_record("ghe", Some("https://localhost")),
        ),
        ("a missing base URL", enterprise_record("ghe", None)),
        (
            "a base URL on a fixed kind",
            record(
                "gh",
                ReviewHostKind::GitHub,
                Some("https://ghe.example.com"),
                None,
            ),
        ),
        (
            "an organization on a self-hosted kind",
            record(
                "ghe",
                ReviewHostKind::GitHubEnterprise,
                Some("https://ghe.example.com"),
                Some("contoso"),
            ),
        ),
        ("an uppercase name", github_record("Upper")),
        ("an empty name", github_record("")),
        ("a nil identifier", nil),
        ("a non-random identifier", not_random),
    ] {
        let reason = invalid(apply(&mut state.clone(), &added(&host, &new_id())));
        assert!(!reason.is_empty(), "{label}");
    }

    // A recorded host cannot be duplicated by identifier, name, or
    // credential. A second account of the same endpoint is allowed
    // (ADR-0149).
    let mut state = state;
    let first = github_record("acme-github");
    let first_binding = new_id();
    apply(&mut state, &added(&first, &first_binding)).expect("first host");
    let mut same_id = enterprise_record("other-ghe", Some("https://ghe.example.com"));
    same_id.id = first.id;
    for (label, host, credential) in [
        ("identifier", same_id, new_id()),
        (
            "name",
            enterprise_record("acme-github", Some("https://ghe.example.com")),
            new_id(),
        ),
        (
            "credential",
            enterprise_record("other-ghe", Some("https://ghe.example.com")),
            first_binding.clone(),
        ),
    ] {
        let reason = invalid(apply(&mut state.clone(), &added(&host, &credential)));
        assert!(
            reason.contains("duplicate") || reason.contains("already bound"),
            "{label}: {reason}"
        );
    }

    // The sixteenth host fits and the seventeenth does not.
    for index in 1..MAX_REVIEW_HOSTS {
        let host = enterprise_record(
            &format!("host-{index}"),
            Some(&format!("https://ghe{index}.example.com")),
        );
        apply(&mut state, &added(&host, &new_id())).expect("within the limit");
    }
    assert_eq!(state.review_hosts().len(), MAX_REVIEW_HOSTS);
    let extra = enterprise_record("extra", Some("https://extra.example.com"));
    invalid(apply(&mut state, &added(&extra, &new_id())));
}

/// Replay refuses rebindings and removals that do not match the record.
#[test]
fn replay_rejects_inconsistent_token_and_removal_events() {
    let fixture = fixture();
    let store = fixture.store();
    let mut state = store.snapshot.clone();
    let host = github_record("acme-github");
    let id = new_id();
    apply(&mut state, &added(&host, &id)).expect("host");

    let rebind = |host_id: Uuid, id: &CredentialId| Action::ReviewHostTokenBound {
        host_id,
        binding: Some(bound(id)),
        sign_in: None,
        credential_manager: None,
        username: None,
    };
    // An unknown host, and the identifier the host already holds.
    invalid(apply(
        &mut state.clone(),
        &rebind(Uuid::new_v4(), &new_id()),
    ));
    invalid(apply(&mut state.clone(), &rebind(host.id, &id)));
    let rotated = new_id();
    apply(&mut state, &rebind(host.id, &rotated)).expect("rotation");
    assert_eq!(
        state.review_hosts()[0].binding().expect("binding").id(),
        &rotated
    );
    // The replaced identifier is free again only as a new binding.
    apply(&mut state.clone(), &rebind(host.id, &id)).expect("a deleted item's id is unbound");

    // A removal names the recorded host and its current binding.
    invalid(apply(&mut state.clone(), &removed(host.id, &id)));
    invalid(apply(
        &mut state.clone(),
        &removed(Uuid::new_v4(), &rotated),
    ));
    // No review is recorded yet, so a removal cannot close one.
    invalid(apply(
        &mut state.clone(),
        &Action::ReviewHostRemoved {
            host_id: host.id,
            credential_id: Some(rotated.clone()),
            closed_reviews: vec![Uuid::new_v4()],
        },
    ));
    apply(&mut state, &removed(host.id, &rotated)).expect("matching removal");
    assert!(state.review_hosts().is_empty());
    // The removal cannot repeat.
    invalid(apply(&mut state, &removed(host.id, &rotated)));
}

/// A credential belongs to one binding across hosts, provider profiles, and
/// package origins, in either direction.
#[test]
fn a_credential_is_never_bound_to_a_host_and_another_owner() {
    let fixture = fixture();
    let mut store = fixture.store();
    let revision = store.revision();
    store
        .add_provider_profile(
            &ProviderProfileDeclaration {
                name: "keys".into(),
                kind: "openai".into(),
                auth: "api_key".into(),
                endpoint: None,
            },
            revision,
        )
        .expect("provider profile");
    let revision = store.revision();
    store
        .add_package_profile(
            &PackageProfileDeclaration {
                name: "registries".into(),
                origins: vec![REGISTRY.into()],
            },
            revision,
        )
        .expect("package profile");
    let provider = store.provider_profile("keys").expect("keys").profile().id();
    let package = store
        .package_profile("registries")
        .expect("registries")
        .profile()
        .id();
    let mut append = |action: Action| {
        let revision = store.next_revision().expect("revision");
        store.append(action, revision)
    };

    // A host cannot take a credential a provider profile holds.
    let provider_id = new_id();
    append(Action::ProviderCredentialBound {
        profile_id: provider,
        binding: bound(&provider_id),
    })
    .expect("provider binding");
    let reason = invalid(append(added(&github_record("acme-github"), &provider_id)));
    assert!(reason.contains("already bound"), "{reason}");

    // A provider profile, a package origin, and a ChatGPT sign-in cannot take
    // a credential a host holds.
    let host_id = new_id();
    let host = github_record("acme-github");
    append(added(&host, &host_id)).expect("host");
    let reason = invalid(append(Action::ProviderCredentialBound {
        profile_id: provider,
        binding: bound(&host_id),
    }));
    assert!(reason.contains("review host"), "{reason}");
    let reason = invalid(append(Action::PackageCredentialBound {
        profile_id: package,
        origin: REGISTRY.to_owned(),
        auth: PackageAuth::Bearer,
        binding: bound(&host_id),
    }));
    assert!(reason.contains("review host"), "{reason}");
    let registration: SubscriptionRegistration = serde_json::from_value(serde_json::json!({
        "client_id": "app_client",
        "subject": "user-1",
        "host_id": format!("urn:uuid:{}", Uuid::new_v4()),
    }))
    .expect("registration");
    let reason = invalid(append(Action::ProviderSubscriptionBound {
        profile_id: provider,
        binding: bound(&host_id),
        registration,
    }));
    assert!(reason.contains("reuses"), "{reason}");

    // A second host cannot take it either.
    let second = record(
        "corp-ghe",
        ReviewHostKind::GitHubEnterprise,
        Some("https://ghe.example.com"),
        None,
    );
    let reason = invalid(append(added(&second, &host_id)));
    assert!(reason.contains("already bound"), "{reason}");
}

/// A journal that holds a host record the rules refuse is refused on open.
#[test]
fn a_tampered_journal_with_a_bad_host_is_refused_on_open() {
    let fixture = fixture();
    let data = &fixture.data;
    let mut store = fixture.store();
    let revision = store.next_revision().expect("revision");
    let host = record(
        "corp-ghe",
        ReviewHostKind::GitHubEnterprise,
        Some("https://ghe.example.com"),
        None,
    );
    store
        .append(added(&host, &new_id()), revision)
        .expect("record");
    drop(store);
    let bytes = journal(data);
    let mut entry: serde_json::Value = serde_json::from_slice(
        bytes
            .split(|byte| *byte == b'\n')
            .rfind(|line| !line.is_empty())
            .expect("last line"),
    )
    .expect("entry");
    // Append a second copy, with a new sequence, revision, and event, that
    // points the same record at a plain-HTTP address.
    entry["sequence"] = serde_json::json!(entry["sequence"].as_u64().expect("sequence") + 1);
    entry["revision"] = serde_json::json!(entry["revision"].as_u64().expect("revision") + 1);
    entry["event_id"] = serde_json::json!(Uuid::new_v4());
    entry["action"]["payload"]["host"]["id"] = serde_json::json!(Uuid::new_v4());
    entry["action"]["payload"]["host"]["name"] = serde_json::json!("other-ghe");
    entry["action"]["payload"]["host"]["base_url"] = serde_json::json!("http://other.example.com");
    entry["action"]["payload"]["binding"]["credential_id"] =
        serde_json::json!(Uuid::new_v4().simple().to_string());
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(data.join(FILE_NAME))
        .expect("journal");
    writeln!(file, "{entry}").expect("append");
    drop(file);
    assert!(
        matches!(ControlStore::open(data), Err(ControlError::Invalid(_))),
        "a plain-HTTP host must not replay"
    );
}

/// The largest removal event fits the reserve each recorded host keeps free.
#[test]
fn the_largest_removal_event_fits_its_reserve() {
    let entry = AuditEntry {
        schema_version: u32::MAX,
        store_id: Uuid::new_v4(),
        event_id: Uuid::new_v4(),
        sequence: u64::MAX,
        timestamp: "2026-11-18T19:15:40.641064900+14:00".into(),
        revision: u64::MAX,
        action: removed(Uuid::new_v4(), &new_id()),
    };
    let encoded = serde_json::to_vec(&entry).expect("event JSON");
    assert!(
        encoded.len() < REVIEW_HOST_REMOVAL_RESERVE_BYTES,
        "{} bytes",
        encoded.len()
    );
}

/// A journal filled to the reserve still lets the operator remove a host, and
/// refuses an addition and a new token.
#[test]
fn a_full_journal_still_removes_a_review_host() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let host = add(&fixture, &mut store, &github("acme-github"), SENTINEL);
    // Leave the removal reserve for the one host plus a little.
    store.bytes = MAX_BYTES - REVIEW_HOST_REMOVAL_RESERVE_BYTES - 64;
    let revision = store.revision();
    assert!(matches!(
        store.add_review_host(
            credentials,
            &enterprise("second-ghe", "https://ghe.example.com"),
            &secret(OTHER_SENTINEL),
            revision,
        ),
        Err(ReviewHostCredentialError::Control(
            ControlError::LimitReached
        ))
    ));
    assert!(matches!(
        store.set_review_host_token(
            credentials,
            "acme-github",
            &secret(OTHER_SENTINEL),
            revision
        ),
        Err(ReviewHostCredentialError::Control(
            ControlError::LimitReached
        ))
    ));
    assert_eq!(store.review_hosts().len(), 1);
    credentials
        .load(host.binding.id())
        .expect("the refused change did not delete the bound token");
    let removal = store
        .unbind_review_host("acme-github", revision)
        .expect("removal uses the reserve")
        .finish(credentials);
    assert!(removal.orphan.is_none());
    assert!(store.review_hosts().is_empty());
}

mod sign_in;
