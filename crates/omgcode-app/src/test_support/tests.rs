//! The journal scan that fixtures use to find the native items they delete.

use std::fs;

use omgcode_core::control::{
    ControlError, CredentialError, CredentialId, ReviewHostCredentialError as Failed,
};
use uuid::Uuid;

use super::{JOURNAL_FILE, error_credential_ids, journal_credential_ids, reported_credential_ids};

fn new_id() -> CredentialId {
    CredentialId::parse(&Uuid::new_v4().simple().to_string()).expect("id")
}

fn data_with(lines: &[String]) -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("temporary directory");
    fs::write(directory.path().join(JOURNAL_FILE), lines.join("\n")).expect("journal");
    directory
}

fn bound(id: &CredentialId) -> String {
    format!(
        r#"{{"revision":1,"action":{{"type":"review_host_added","binding":{{"credential_id":"{}"}}}}}}"#,
        id.as_str()
    )
}

fn filler(revision: usize) -> String {
    format!(r#"{{"revision":{revision},"action":{{"type":"workspace_registered"}}}}"#)
}

/// `ControlStore::audit` returns the newest 100 entries, so an identifier named
/// before them would be skipped by a scan that used it.
#[test]
fn an_identifier_named_before_the_newest_hundred_entries_is_found() {
    let (first, last) = (new_id(), new_id());
    let mut lines = vec![bound(&first)];
    lines.extend((2..=150).map(filler));
    lines.push(bound(&last));
    let directory = data_with(&lines);
    assert_eq!(journal_credential_ids(directory.path()), vec![first, last]);
}

/// A profile removal records the bindings it ended in an array.
#[test]
fn identifiers_in_a_credential_ids_array_are_found_once_in_order() {
    let (first, second, third) = (new_id(), new_id(), new_id());
    let removal = format!(
        r#"{{"revision":2,"action":{{"type":"package_profile_removed","credential_ids":["{}","{}","{}"]}}}}"#,
        second.as_str(),
        first.as_str(),
        second.as_str()
    );
    let directory = data_with(&[bound(&first), removal, bound(&third)]);
    assert_eq!(
        journal_credential_ids(directory.path()),
        vec![first, second, third]
    );
}

#[test]
fn a_data_root_without_a_journal_names_nothing() {
    let directory = tempfile::tempdir().expect("temporary directory");
    assert!(journal_credential_ids(directory.path()).is_empty());
}

/// An error that leaves an item behind names it, so a fixture can track it
/// before it panics, whether or not the journal recorded a binding.
#[test]
fn a_failed_call_names_every_item_it_may_have_left() {
    let (new, old) = (new_id(), new_id());
    assert!(error_credential_ids(&Failed::Control(ControlError::UnknownReviewHost)).is_empty());
    assert!(error_credential_ids(&Failed::Credential(CredentialError::NotFound)).is_empty());
    let errors = [
        Failed::Unrecorded {
            error: ControlError::UnknownReviewHost,
            credential_id: new.clone(),
            cleanup: CredentialError::NotFound,
        },
        Failed::Unstored {
            error: CredentialError::NotFound,
            credential_id: new.clone(),
            cleanup: CredentialError::NotFound,
        },
        Failed::RemovalUncertain {
            error: ControlError::UnknownReviewHost,
            credential_id: new.clone(),
        },
        Failed::BindingUncertain {
            error: ControlError::UnknownReviewHost,
            credential_id: new.clone(),
            replaced: None,
        },
    ];
    for error in &errors {
        assert_eq!(error_credential_ids(error), vec![new.clone()], "{error:?}");
    }
    let rebinding = Failed::BindingUncertain {
        error: ControlError::UnknownReviewHost,
        credential_id: new.clone(),
        replaced: Some(old.clone()),
    };
    assert_eq!(error_credential_ids(&rebinding), vec![new, old]);
}

/// The desktop error names its items in the message, under three codes.
#[test]
fn a_reported_error_names_its_items_once_in_order() {
    let (new, old, host) = (new_id(), new_id(), new_id());
    let message = format!(
        "The binding of {new} may or may not be recorded. If it is bound, the token it replaced, {old}, was not deleted; {new} again. Host {host}.",
    );
    let found = reported_credential_ids("credential_binding_uncertain", &message);
    // The host identifier has the same shape, and is read too: deleting an
    // item that does not exist is harmless, and the cleanup ignores it.
    assert_eq!(found, vec![new.clone(), old.clone(), host]);
    for code in ["credential_orphaned", "credential_removal_uncertain"] {
        assert_eq!(
            reported_credential_ids(code, &format!("kept {new}")),
            vec![new.clone()],
            "{code}"
        );
    }
}

#[test]
fn a_message_under_another_code_or_without_an_identifier_names_nothing() {
    let id = new_id();
    for code in ["control", "credential_not_found", ""] {
        assert!(
            reported_credential_ids(code, &format!("item {id}")).is_empty(),
            "{code}"
        );
    }
    let short = &id.as_str()[..31];
    let long = format!("{}0", id.as_str());
    for message in [
        "",
        "no identifier here",
        short,
        long.as_str(),
        "not-hex-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
    ] {
        assert!(
            reported_credential_ids("credential_orphaned", message).is_empty(),
            "{message}"
        );
    }
}
