//! The journal scan that fixtures use to find the native items they delete,
//! and the script writer that tests which run a script use.

use std::fs;
#[cfg(unix)]
use std::path::Path;

use uuid::Uuid;

use super::{JOURNAL_FILE, error_credential_ids, journal_credential_ids};
use crate::control::{
    ControlError, CredentialError, CredentialId, ReviewHostCredentialError as Failed,
};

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

/// Runs `count` scripts, each written by `write` just before it runs, while
/// two other threads keep starting children, and returns how many runs
/// failed and how many children the other threads started.
#[cfg(unix)]
fn run_scripts_while_spawning(count: usize, write: impl Fn(&Path, &str)) -> (usize, u64) {
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let folder = tempfile::tempdir().expect("script folder");
    let stop = Arc::new(AtomicBool::new(false));
    let spawners: Vec<_> = (0..2)
        .map(|_| {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut started = 0_u64;
                while !stop.load(Ordering::Relaxed) {
                    let status = Command::new("/bin/true")
                        .stdin(Stdio::null())
                        .status()
                        .expect("start a background child");
                    assert!(status.success(), "{status}");
                    started += 1;
                }
                started
            })
        })
        .collect();
    let mut failed = 0;
    for index in 0..count {
        let path = folder.path().join(format!("script-{index}"));
        write(&path, "#!/bin/sh\necho ran\n");
        let ran = Command::new(&path)
            .env_clear()
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|output| output.status.success() && output.stdout == b"ran\n");
        if !ran {
            failed += 1;
        }
    }
    stop.store(true, Ordering::Relaxed);
    let started = spawners
        .into_iter()
        .map(|spawner| spawner.join().expect("background spawner"))
        .sum();
    (failed, started)
}

/// A script that `write_script` wrote runs even while other threads start
/// children, which a script written through `std::fs::write` does not
/// (`ETXTBSY`), because a child cloned meanwhile can hold it open for writing.
#[cfg(unix)]
#[test]
fn a_written_script_runs_while_other_threads_start_children() {
    let (failed, started) = run_scripts_while_spawning(200, super::write_script);
    assert!(started > 0, "the background threads started no child");
    assert_eq!(failed, 0, "{failed} of 200 scripts did not run");
}
