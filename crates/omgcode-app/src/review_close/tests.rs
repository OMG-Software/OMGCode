//! Finishing a closing against the real control journal and the real native
//! credential store. On Linux these need an unlocked Secret Service default
//! collection and fail without one.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use omgcode_core::control::{
    ControlStore, CredentialId, CredentialStore, NewReviewHost, ReviewCloseReason, Secret,
};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::review_host::ReviewHostKind;
use uuid::Uuid;

use super::{NoTurns, REMOVAL_INCOMPLETE, ReviewTurns, UnseenTurns, finish_closing};
use crate::review_host::remove_review_host_with;
use crate::test_support::{journal_credential_ids, private_data_root};

struct Fixture {
    data: PathBuf,
    credentials: CredentialStore,
    host_id: Uuid,
    host_credential: CredentialId,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let mut ids = vec![self.host_credential.clone()];
        ids.extend(journal_credential_ids(&self.data));
        for id in ids {
            let _ = self.credentials.delete(&id);
        }
    }
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    let mut store = ControlStore::open(&data).expect("control store");
    let credentials = CredentialStore::open(&data)
        .expect("a native credential store is required (on Linux, an unlocked Secret Service)");
    let revision = store.revision();
    let added = store
        .add_review_host(
            &credentials,
            &NewReviewHost {
                name: "acme",
                kind: ReviewHostKind::GitHub,
                base_url: None,
                organization: None,
            },
            &Secret::new(b"omgcode-review-close-token-7c1a".to_vec()).expect("token"),
            revision,
        )
        .expect("host");
    drop(store);
    Fixture {
        data,
        credentials,
        host_id: added.host_id,
        host_credential: added.binding.id().clone(),
        _directory: directory,
    }
}

/// An open review with a folder holding a file and a ledger.
fn open_review(fixture: &Fixture) -> (Uuid, PathBuf, PathBuf) {
    let id = Uuid::new_v4();
    let mut store = ControlStore::open(&fixture.data).expect("control store");
    let root = store.review_folder_root().expect("root");
    let folder = root.join(id.to_string());
    fs::create_dir_all(folder.join("scratch")).expect("folder");
    fs::write(folder.join("review.json"), b"{}").expect("file");
    let ledger = root.join(format!("{id}.ledger"));
    fs::write(&ledger, b"{}").expect("ledger");
    let workspace: WorkspaceId = id.to_string().parse().expect("id");
    store
        .create_review_workspace(workspace, fixture.host_id)
        .expect("review");
    (id, folder, ledger)
}

fn close(fixture: &Fixture, id: Uuid, reason: ReviewCloseReason) {
    let mut store = ControlStore::open(&fixture.data).expect("control store");
    let workspace: WorkspaceId = id.to_string().parse().expect("id");
    store
        .close_review_workspace(workspace, reason)
        .expect("close");
}

/// A caller whose turns do not end in time for the reviews it holds.
struct Stuck {
    asked: RefCell<Vec<Uuid>>,
    holding: Vec<Uuid>,
}

impl Stuck {
    fn holding(reviews: &[Uuid]) -> Self {
        Self {
            asked: RefCell::new(Vec::new()),
            holding: reviews.to_vec(),
        }
    }
}

impl ReviewTurns for Stuck {
    fn stop(&self, reviews: &[Uuid], _wait: Duration) -> Vec<Uuid> {
        self.asked.borrow_mut().extend_from_slice(reviews);
        reviews
            .iter()
            .copied()
            .filter(|review| !self.holding.contains(review))
            .collect()
    }
}

#[test]
fn a_closed_review_loses_its_folder_and_ledger() {
    let fixture = fixture();
    let (id, folder, ledger) = open_review(&fixture);
    close(&fixture, id, ReviewCloseReason::Removed);
    let removals = finish_closing(&fixture.data, &[id], &NoTurns);
    assert_eq!(removals.len(), 1);
    assert!(removals[0].folder_deleted);
    assert_eq!(removals[0].code(), None);
    assert!(!folder.exists());
    assert!(!ledger.exists());
    // Doing it again, as a retry does, still reports no folder left.
    assert!(finish_closing(&fixture.data, &[id], &NoTurns)[0].folder_deleted);
}

#[test]
fn a_ledger_file_that_stays_keeps_the_removal_incomplete_until_a_retry_removes_it() {
    let fixture = fixture();
    let (id, folder, ledger) = open_review(&fixture);
    let temporary = ledger.with_extension("ledger.tmp");
    let lock = ledger.with_extension("ledger.lock");
    fs::write(&lock, b"").expect("lock");
    // A directory where the temporary file goes cannot be removed as a file.
    fs::create_dir(&temporary).expect("blocker");
    close(&fixture, id, ReviewCloseReason::Removed);
    let removals = finish_closing(&fixture.data, &[id], &NoTurns);
    assert!(!removals[0].folder_deleted, "a ledger file is left");
    assert_eq!(removals[0].code(), Some(REMOVAL_INCOMPLETE));
    assert!(!folder.exists(), "the folder went");
    assert!(
        !ledger.exists() && !lock.exists(),
        "the files that could go did"
    );
    fs::remove_dir(&temporary).expect("unblock");
    assert!(finish_closing(&fixture.data, &[id], &NoTurns)[0].folder_deleted);
}

#[test]
fn turns_that_do_not_end_leave_the_folder_and_a_retry_deletes_it() {
    let fixture = fixture();
    let (id, folder, _) = open_review(&fixture);
    close(&fixture, id, ReviewCloseReason::Removed);
    let stuck = Stuck::holding(&[id]);
    let removals = finish_closing(&fixture.data, &[id], &stuck);
    assert_eq!(*stuck.asked.borrow(), vec![id]);
    assert!(!removals[0].folder_deleted);
    assert_eq!(removals[0].code(), Some(REMOVAL_INCOMPLETE));
    assert!(folder.join("review.json").is_file(), "nothing was deleted");
    assert!(finish_closing(&fixture.data, &[id], &NoTurns)[0].folder_deleted);
    assert!(!folder.exists());
}

#[test]
fn a_review_whose_turns_do_not_end_leaves_only_its_own_folder() {
    let fixture = fixture();
    let (held, held_folder, held_ledger) = open_review(&fixture);
    let (free, free_folder, free_ledger) = open_review(&fixture);
    close(&fixture, held, ReviewCloseReason::Removed);
    close(&fixture, free, ReviewCloseReason::Removed);
    let stuck = Stuck::holding(&[held]);

    let removals = finish_closing(&fixture.data, &[held, free], &stuck);

    assert_eq!(
        *stuck.asked.borrow(),
        vec![held, free],
        "one call, both asked"
    );
    assert!(!removals[0].folder_deleted);
    assert_eq!(removals[0].code(), Some(REMOVAL_INCOMPLETE));
    assert!(held_folder.join("review.json").is_file() && held_ledger.is_file());
    assert!(removals[1].folder_deleted);
    assert!(!free_folder.exists() && !free_ledger.exists());
    // A retry finishes the one that was left.
    assert!(finish_closing(&fixture.data, &[held], &NoTurns)[0].folder_deleted);
    assert!(!held_folder.exists());
}

#[test]
fn an_open_review_is_never_touched() {
    let fixture = fixture();
    let (id, folder, ledger) = open_review(&fixture);
    let removals = finish_closing(&fixture.data, &[id], &NoTurns);
    assert!(!removals[0].folder_deleted);
    assert!(folder.join("review.json").is_file());
    assert!(ledger.is_file());
}

#[test]
fn a_folder_that_is_no_longer_the_recorded_one_is_not_deleted() {
    let fixture = fixture();
    let (id, folder, _) = open_review(&fixture);
    close(&fixture, id, ReviewCloseReason::Removed);
    // The folder is swapped for another directory at the same place.
    fs::remove_dir_all(&folder).expect("remove original");
    fs::create_dir_all(&folder).expect("replacement");
    fs::write(folder.join("keep.txt"), b"not a review").expect("file");
    let removals = finish_closing(&fixture.data, &[id], &NoTurns);
    assert!(!removals[0].folder_deleted);
    assert_eq!(removals[0].code(), Some(REMOVAL_INCOMPLETE));
    assert!(folder.join("keep.txt").is_file(), "the replacement stays");
}

#[test]
fn an_unknown_identifier_deletes_nothing() {
    let fixture = fixture();
    let (_, folder, _) = open_review(&fixture);
    let removals = finish_closing(&fixture.data, &[Uuid::new_v4()], &NoTurns);
    assert!(!removals[0].folder_deleted);
    assert!(folder.is_dir());
}

#[test]
fn removing_a_host_closes_its_reviews_and_deletes_their_folders_before_its_token() {
    let fixture = fixture();
    let (first, first_folder, _) = open_review(&fixture);
    let (second, second_folder, _) = open_review(&fixture);
    let store = ControlStore::open(&fixture.data).expect("control store");
    let revision = store.revision();
    drop(store);
    let removal =
        remove_review_host_with(&fixture.data, "acme", revision, &NoTurns).expect("removal");
    assert!(removal.orphan.is_none(), "the token item was deleted");
    assert!(!first_folder.exists() && !second_folder.exists());
    assert_eq!(removal.reviews.len(), 2);
    assert!(removal.incomplete().is_empty());
    let store = ControlStore::open(&fixture.data).expect("control store");
    for id in [first, second] {
        let workspace: WorkspaceId = id.to_string().parse().expect("id");
        let review = store.review_workspace(workspace).expect("review");
        assert_eq!(review.closed(), Some(ReviewCloseReason::HostRemoved));
    }
}

#[test]
fn the_trusted_cli_removal_closes_the_reviews_and_deletes_no_folder() {
    // The desktop may be running a turn of these reviews in another process.
    let fixture = fixture();
    let (first, first_folder, first_ledger) = open_review(&fixture);
    let (second, second_folder, _) = open_review(&fixture);
    let store = ControlStore::open(&fixture.data).expect("control store");
    let revision = store.revision();
    drop(store);
    let removal = crate::remove_review_host(&fixture.data, "acme", revision).expect("removal");
    assert!(removal.orphan.is_none(), "the token item was deleted");
    assert!(first_folder.join("review.json").is_file());
    assert!(second_folder.join("review.json").is_file());
    assert!(
        first_ledger.is_file(),
        "the fetch ledger stays with its folder"
    );
    let mut left = removal.incomplete();
    left.sort();
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(left, expected);
    assert!(
        removal
            .reviews
            .iter()
            .all(|review| review.code() == Some(REMOVAL_INCOMPLETE))
    );
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_host("acme").is_none(), "the host is removed");
    for id in [first, second] {
        let workspace: WorkspaceId = id.to_string().parse().expect("id");
        let review = store.review_workspace(workspace).expect("review");
        assert_eq!(review.closed(), Some(ReviewCloseReason::HostRemoved));
    }
    drop(store);
    // The desktop application, which has stopped its own turns, finishes them.
    for removal in finish_closing(&fixture.data, &[first, second], &NoTurns) {
        assert!(removal.folder_deleted);
    }
    assert!(!first_folder.exists() && !second_folder.exists());
    assert!(!first_ledger.exists());
}

#[test]
fn a_caller_that_cannot_see_turns_deletes_nothing_and_never_says_they_ended() {
    let fixture = fixture();
    let (id, folder, ledger) = open_review(&fixture);
    close(&fixture, id, ReviewCloseReason::Removed);
    assert!(UnseenTurns.stop(&[id], Duration::ZERO).is_empty());
    let removals = finish_closing(&fixture.data, &[id], &UnseenTurns);
    assert!(!removals[0].folder_deleted);
    assert_eq!(removals[0].code(), Some(REMOVAL_INCOMPLETE));
    assert!(folder.join("review.json").is_file() && ledger.is_file());
}

#[test]
fn a_host_removal_stuck_on_a_turn_still_removes_the_host_and_keeps_the_folder() {
    let fixture = fixture();
    let (id, folder, _) = open_review(&fixture);
    let store = ControlStore::open(&fixture.data).expect("control store");
    let revision = store.revision();
    drop(store);
    let stuck = Stuck::holding(&[id]);
    let removal =
        remove_review_host_with(&fixture.data, "acme", revision, &stuck).expect("removal");
    assert!(removal.orphan.is_none());
    assert_eq!(*stuck.asked.borrow(), vec![id]);
    assert!(folder.is_dir(), "the folder waits for a retry");
    // The removal says which review was left, instead of reporting success.
    assert_eq!(removal.incomplete(), vec![id]);
    assert_eq!(removal.reviews[0].code(), Some(crate::REMOVAL_INCOMPLETE));
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_host("acme").is_none());
}
