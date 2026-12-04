//! Removing a review host against the real control journal and the real native
//! credential store. On Linux these need an unlocked Secret Service default
//! collection and fail without one.

use std::cell::RefCell;
use std::path::PathBuf;

use omgcode_core::control::{
    ControlError, ControlStore, CredentialError, CredentialId, CredentialStore, NewReviewHost,
    ReviewHostCredentialError, Secret,
};
use omgcode_core::review_host::ReviewHostKind;

use super::remove_review_host;
use crate::test_support::{error_credential_ids, journal_credential_ids, private_data_root};

const TOKEN: &[u8] = b"omgcode-app-review-host-token-3e7d";

struct Fixture {
    data: PathBuf,
    credentials: CredentialStore,
    /// The native items this test stored. They are deleted when it ends, also
    /// after a failed assertion, and nothing else is: another test or a real
    /// profile may hold items in the same native store.
    created: RefCell<Vec<CredentialId>>,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // What the test stored, and what its journal ever named, so an item
        // that a removal ended and could not delete is found too.
        let mut ids = std::mem::take(self.created.get_mut());
        ids.extend(journal_credential_ids(&self.data));
        for id in ids {
            // The operation under test may already have deleted it.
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

fn add_github(fixture: &Fixture, name: &str) -> omgcode_core::control::ReviewHostAdded {
    let mut store = ControlStore::open(&fixture.data).expect("control store");
    let revision = store.revision();
    let added = store.add_review_host(
        &fixture.credentials,
        &NewReviewHost {
            name,
            kind: ReviewHostKind::GitHub,
            base_url: None,
            organization: None,
        },
        &Secret::new(TOKEN.to_vec()).expect("token"),
        revision,
    );
    let host = match added {
        Ok(host) => host,
        Err(error) => {
            // An item the failed call left may be named nowhere else.
            fixture
                .created
                .borrow_mut()
                .extend(error_credential_ids(&error));
            panic!("add host failed: {error:?}");
        }
    };
    fixture.created.borrow_mut().push(host.binding.id().clone());
    host
}

/// The record is written and the native item is deleted, in that order.
#[test]
fn a_removal_records_the_host_then_deletes_the_token() {
    let fixture = fixture();
    let host = add_github(&fixture, "acme-github");
    let revision = ControlStore::open(&fixture.data).expect("store").revision();

    let removal = remove_review_host(&fixture.data, "acme-github", revision).expect("removed");

    assert_eq!(removal.host_id, host.host_id);
    assert_eq!(removal.name, "acme-github");
    assert_eq!(removal.removed, *host.binding.id());
    assert!(removal.closed_reviews.is_empty());
    assert!(removal.orphan.is_none());
    let store = ControlStore::open(&fixture.data).expect("store");
    assert!(store.review_hosts().is_empty());
    assert_eq!(store.revision(), revision + 1);
    assert!(matches!(
        fixture.credentials.load(host.binding.id()),
        Err(CredentialError::NotFound)
    ));
}

/// A stale revision, an unknown name, and a data root with no settings change
/// nothing, and the token stays readable.
#[test]
fn a_refused_removal_changes_nothing() {
    let fixture = fixture();
    let host = add_github(&fixture, "acme-github");
    let revision = ControlStore::open(&fixture.data).expect("store").revision();

    assert!(matches!(
        remove_review_host(&fixture.data, "acme-github", revision - 1),
        Err(ReviewHostCredentialError::Control(
            ControlError::Conflict { .. }
        ))
    ));
    assert!(matches!(
        remove_review_host(&fixture.data, "missing", revision),
        Err(ReviewHostCredentialError::Control(
            ControlError::UnknownReviewHost
        ))
    ));
    let store = ControlStore::open(&fixture.data).expect("store");
    assert_eq!(store.review_hosts().len(), 1);
    assert_eq!(store.revision(), revision);
    assert_eq!(
        fixture
            .credentials
            .load(host.binding.id())
            .expect("kept")
            .expose(),
        TOKEN
    );
}

/// A data root that was never initialised has no host to remove, and the
/// command creates no settings journal.
#[test]
fn removing_from_an_uninitialised_data_root_names_an_unknown_host() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    assert!(matches!(
        remove_review_host(&data, "acme-github", 0),
        Err(ReviewHostCredentialError::Control(
            ControlError::UnknownReviewHost
        ))
    ));
    assert!(ControlStore::open_existing(&data).expect("probe").is_none());
}
