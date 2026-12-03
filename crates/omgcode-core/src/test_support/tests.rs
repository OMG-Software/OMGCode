//! The journal scan that fixtures use to find the native items they delete.

use std::fs;

use uuid::Uuid;

use super::{JOURNAL_FILE, journal_credential_ids};
use crate::control::CredentialId;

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
fn text_that_is_not_an_identifier_or_not_json_is_skipped() {
    let id = new_id();
    let lines = [
        "not json at all".to_owned(),
        String::new(),
        r#"{"action":{"credential_id":"not an identifier","credential_ids":["nor this",7,null]}}"#
            .to_owned(),
        r#"{"action":{"credential_id":null,"credential_ids":"a string, not an array"}}"#.to_owned(),
        bound(&id),
    ];
    let directory = data_with(&lines);
    assert_eq!(journal_credential_ids(directory.path()), vec![id]);
}

#[test]
fn a_data_root_without_a_journal_names_nothing() {
    let directory = tempfile::tempdir().expect("temporary directory");
    assert!(journal_credential_ids(directory.path()).is_empty());
}
