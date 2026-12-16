//! Wire and host tests for the write requests (ADR-0134).

use std::fs;
use std::path::{Path, PathBuf};

use super::super::wire::{WRITE_REPLY_BYTES, WireAction};
use super::*;
use crate::git_read::MAX_PATH_BYTES;
use crate::git_write::{
    Applied, EntryState, Expectations, GitIdentity, GitWriteError, GitWriteRequest, MAX_PATHS,
    Prepared, Review, StageChange, StageExpectation, StageReview,
};

fn identity() -> GitIdentity {
    GitIdentity::new("Test Author", "test@example.invalid").expect("identity")
}

fn canonical(directory: &Path) -> PathBuf {
    fs::canonicalize(directory).expect("canonical")
}

fn serve_reply(request: &WireRequest) -> WireReply {
    let (result, output) = serve_bytes(&request.encode().expect("encode"));
    result.expect("served");
    WireReply::decode(&output, request.max_bytes).expect("reply")
}

fn stage(paths: &[&str]) -> GitWriteRequest {
    GitWriteRequest::Stage {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
    }
}

fn id(digit: char) -> String {
    digit.to_string().repeat(40)
}

fn prepared_stage(path: &str) -> Prepared {
    Prepared {
        expectations: Expectations::Stage {
            paths: vec![StageExpectation {
                path: path.to_owned(),
                new: Some(EntryState {
                    id: id('a'),
                    mode: 0o100_644,
                }),
                index: None,
            }],
        },
        review: Review::Stage {
            paths: vec![StageReview {
                path: path.to_owned(),
                change: StageChange::Added,
                size: Some(4),
            }],
        },
    }
}

fn encode(reply: &WireReply) -> Vec<u8> {
    serde_json::to_vec(reply).expect("encode")
}

#[test]
fn write_requests_survive_encoding_and_reading() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = canonical(temp.path());
    let prepare = WireRequest::prepare(&folder, &folder, &stage(&["a.txt"])).expect("prepare");
    let bytes = prepare.encode().expect("encode");
    let text = String::from_utf8(bytes.clone()).expect("utf-8");
    assert!(text.contains("\"version\":3"), "{text}");
    assert!(text.contains("\"prepare\""), "{text}");
    assert_eq!(WireRequest::read(bytes.as_slice()).expect("read"), prepare);
    prepare.check().expect("valid");
    assert_eq!(prepare.read_request(), None);

    let expectations = prepared_stage("a.txt").expectations;
    let apply = WireRequest::apply(
        &folder,
        &folder,
        &stage(&["a.txt"]),
        &expectations,
        Some(&identity()),
    )
    .expect("apply");
    let bytes = apply.encode().expect("encode");
    assert_eq!(WireRequest::read(bytes.as_slice()).expect("read"), apply);
    apply.check().expect("valid");
    assert!(matches!(apply.action, WireAction::Apply(_)));
}

#[test]
fn a_write_request_names_its_own_byte_limit() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = canonical(temp.path());
    for bad in [0, 100, WRITE_REPLY_BYTES + 1, usize::MAX] {
        let mut request =
            WireRequest::prepare(&folder, &folder, &stage(&["a.txt"])).expect("prepare");
        request.max_bytes = bad;
        assert!(request.check().is_err(), "{bad}");
        let bytes = serde_json::to_vec(&request).expect("bytes");
        assert!(matches!(
            serve_bytes(&bytes).0,
            Err(GitWorkerError::Failed(_))
        ));
    }
}

#[test]
fn the_largest_write_request_fits_the_request_limit() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = canonical(temp.path());
    // The most paths of the most bytes, in the request and again in its
    // expectations. The validator refuses control characters and backslashes,
    // so a quote is the character JSON doubles, and a path may be all quotes
    // after its two-digit prefix that keeps the paths distinct.
    let paths: Vec<String> = (0..MAX_PATHS)
        .map(|index| format!("{index:02}{}", "\"".repeat(MAX_PATH_BYTES - 2)))
        .collect();
    assert_eq!(paths.len(), 64);
    assert!(paths.iter().all(|path| path.len() == MAX_PATH_BYTES));
    assert_eq!(MAX_PATH_BYTES, 1024);
    let request = GitWriteRequest::Stage {
        paths: paths.clone(),
    };
    request.validate().expect("the validator accepts the paths");
    let expectations = Expectations::Stage {
        paths: paths
            .iter()
            .map(|path| StageExpectation {
                path: path.clone(),
                new: Some(EntryState {
                    id: id('a'),
                    mode: 0o100_644,
                }),
                index: Some(EntryState {
                    id: id('b'),
                    mode: 0o100_755,
                }),
            })
            .collect(),
    };
    let apply = WireRequest::apply(&folder, &folder, &request, &expectations, None).expect("apply");
    let bytes = apply.encode().expect("fits");
    assert!(
        bytes.len() > 128 * 1024,
        "the test needs more than a small limit: {}",
        bytes.len()
    );
}

#[test]
fn serve_prepares_and_applies_a_stage_and_a_commit() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = canonical(temp.path());
    repository(&folder, "first");
    fs::write(folder.join("b.txt"), b"bee\n").expect("file");

    let request = stage(&["b.txt"]);
    let WireReply::Prepared(prepared) =
        serve_reply(&WireRequest::prepare(&folder, &folder, &request).expect("request"))
    else {
        panic!("expected a prepared reply");
    };
    assert!(prepared_matches(&request, &prepared));
    let WireReply::Applied(applied) = serve_reply(
        &WireRequest::apply(&folder, &folder, &request, &prepared.expectations, None)
            .expect("request"),
    ) else {
        panic!("expected an applied reply");
    };
    assert!(applied_matches(&request, &applied));

    let commit = GitWriteRequest::Commit {
        message: "second".to_owned(),
    };
    let WireReply::Prepared(prepared) =
        serve_reply(&WireRequest::prepare(&folder, &folder, &commit).expect("request"))
    else {
        panic!("expected a prepared reply");
    };
    // Without an identity the worker refuses to sign.
    let without = WireRequest::apply(&folder, &folder, &commit, &prepared.expectations, None)
        .expect("request");
    assert_eq!(
        serve_reply(&without),
        WireReply::WriteError(GitWriteError::IdentityMissing)
    );
    let with = WireRequest::apply(
        &folder,
        &folder,
        &commit,
        &prepared.expectations,
        Some(&identity()),
    )
    .expect("request");
    let WireReply::Applied(applied) = serve_reply(&with) else {
        panic!("expected an applied reply");
    };
    assert!(matches!(applied, Applied::Commit { .. }));
}

#[test]
fn a_refused_write_is_a_served_error_code() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = canonical(temp.path());
    // Not a repository.
    let request = WireRequest::prepare(&folder, &folder, &stage(&["a.txt"])).expect("request");
    assert_eq!(
        serve_reply(&request),
        WireReply::WriteError(GitWriteError::NotRepository)
    );
    // An invalid path is refused by the engine as well as the host.
    repository(&folder, "first");
    let bad = WireRequest::prepare(&folder, &folder, &stage(&[".git/config"])).expect("request");
    assert_eq!(
        serve_reply(&bad),
        WireReply::WriteError(GitWriteError::PathRefused)
    );
    // Stale expectations.
    fs::write(folder.join("b.txt"), b"bee\n").expect("file");
    let request = stage(&["b.txt"]);
    let WireReply::Prepared(prepared) =
        serve_reply(&WireRequest::prepare(&folder, &folder, &request).expect("request"))
    else {
        panic!("expected a prepared reply");
    };
    fs::write(folder.join("b.txt"), b"changed\n").expect("file");
    let apply = WireRequest::apply(&folder, &folder, &request, &prepared.expectations, None)
        .expect("request");
    assert_eq!(
        serve_reply(&apply),
        WireReply::WriteError(GitWriteError::Changed)
    );
}

#[test]
fn a_write_request_with_an_unknown_field_is_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = canonical(temp.path());
    let request = WireRequest::prepare(&folder, &folder, &stage(&["a.txt"])).expect("request");
    let mut value: serde_json::Value =
        serde_json::from_slice(&request.encode().expect("encode")).expect("json");
    value["action"]["prepare"]["extra"] = serde_json::json!(1);
    let bytes = serde_json::to_vec(&value).expect("bytes");
    assert!(WireRequest::read(bytes.as_slice()).is_err());

    let mut value: serde_json::Value =
        serde_json::from_slice(&request.encode().expect("encode")).expect("json");
    value["action"] = serde_json::json!({"apply": {
        "request": {"operation": "stage", "paths": ["a"]},
        "expectations": {"operation": "stage", "paths": []},
        "identity": {"name": "a", "email": "b@c", "x": 1}
    }});
    let bytes = serde_json::to_vec(&value).expect("bytes");
    assert!(WireRequest::read(bytes.as_slice()).is_err());

    // An identity that the engine would refuse is refused on reading.
    value["action"] = serde_json::json!({"apply": {
        "request": {"operation": "commit", "message": "m"},
        "expectations": {"operation": "commit", "head": null, "branch": "refs/heads/m", "index_tree": id('a')},
        "identity": {"name": "<a>", "email": "b@c"}
    }});
    let bytes = serde_json::to_vec(&value).expect("bytes");
    assert!(WireRequest::read(bytes.as_slice()).is_err());
}

#[test]
fn a_hostile_write_reply_is_refused_or_cleaned() {
    let cap = WRITE_REPLY_BYTES;
    let good = prepared_stage("a.txt");
    assert!(WireReply::decode(&encode(&WireReply::Prepared(good.clone())), cap).is_ok());

    // An object id that is not 40 lowercase hexadecimal digits.
    for bad in ["", "abc", &"A".repeat(40), &"g".repeat(40), &"a".repeat(41)] {
        let mut prepared = good.clone();
        if let Expectations::Stage { paths } = &mut prepared.expectations {
            paths[0].new.as_mut().expect("new").id = (*bad).to_owned();
        }
        assert!(
            WireReply::decode(&encode(&WireReply::Prepared(prepared)), cap).is_err(),
            "{bad:?}"
        );
    }
    // More paths than a call may name.
    let mut many = good.clone();
    if let (Expectations::Stage { paths }, Review::Stage { paths: reviewed }) =
        (&mut many.expectations, &mut many.review)
    {
        let one = paths[0].clone();
        let one_review = reviewed[0].clone();
        paths.resize(65, one);
        reviewed.resize(65, one_review);
    }
    assert!(WireReply::decode(&encode(&WireReply::Prepared(many)), cap).is_err());

    // A commit review with more names than the limit, or a count that is
    // smaller than the names.
    let commit = |names: usize, count: usize| Prepared {
        expectations: Expectations::Commit {
            head: None,
            branch: "refs/heads/main".to_owned(),
            index_tree: id('c'),
        },
        review: Review::Commit {
            parent: None,
            branch: "refs/heads/main".to_owned(),
            staged: vec!["a".to_owned(); names],
            staged_count: count,
            message: "m".to_owned(),
        },
    };
    assert!(WireReply::decode(&encode(&WireReply::Prepared(commit(200, 200))), cap).is_ok());
    assert!(WireReply::decode(&encode(&WireReply::Prepared(commit(201, 201))), cap).is_err());
    assert!(WireReply::decode(&encode(&WireReply::Prepared(commit(2, 1))), cap).is_err());

    // A name that is not under refs/.
    let mut named = commit(1, 1);
    if let Review::Commit { branch, .. } = &mut named.review {
        *branch = "main".to_owned();
    }
    assert!(WireReply::decode(&encode(&WireReply::Prepared(named)), cap).is_err());

    // Control and bidirectional characters in a name and a message are
    // replaced.
    let mut dirty = commit(1, 1);
    if let Review::Commit {
        staged, message, ..
    } = &mut dirty.review
    {
        staged[0] = "a\u{1b}[31m\u{202e}b".to_owned();
        *message = "m\u{1b}\nline\u{202e}".to_owned();
    }
    let Ok(WireReply::Prepared(cleaned)) =
        WireReply::decode(&encode(&WireReply::Prepared(dirty)), cap)
    else {
        panic!("expected a prepared reply");
    };
    let Review::Commit {
        staged, message, ..
    } = cleaned.review
    else {
        panic!("expected a commit review");
    };
    assert_eq!(staged[0], "a\u{FFFD}[31m\u{FFFD}b");
    assert_eq!(message, "m\u{FFFD}\nline\u{FFFD}");

    // An applied reply with a bad id or reference.
    for applied in [
        Applied::Commit {
            commit: "x".to_owned(),
        },
        Applied::Index {
            index_tree: Some("zz".to_owned()),
        },
        Applied::Branch {
            reference: "main".to_owned(),
            id: id('a'),
        },
        Applied::Branch {
            reference: "refs/heads/a\nb".to_owned(),
            id: id('a'),
        },
    ] {
        assert!(
            WireReply::decode(&encode(&WireReply::Applied(applied.clone())), cap).is_err(),
            "{applied:?}"
        );
    }
    assert!(
        WireReply::decode(
            &encode(&WireReply::Applied(Applied::Index { index_tree: None })),
            cap
        )
        .is_ok()
    );

    // Unknown fields and unknown codes.
    for text in [
        r#"{"write_error":"git_made_up"}"#,
        r#"{"write_error":"git_changed","extra":1}"#,
        r#"{"applied":{"result":"commit","commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","x":1}}"#,
    ] {
        assert!(WireReply::decode(text.as_bytes(), cap).is_err(), "{text}");
    }
    assert_eq!(
        WireReply::decode(br#"{"write_error":"git_locked"}"#, cap).expect("code"),
        WireReply::WriteError(GitWriteError::Locked)
    );
}

#[test]
fn a_commit_on_a_branch_with_a_bidirectional_character_answers_its_request() {
    // The expectation keeps the branch byte for byte for the apply; the
    // review copy is cleaned for display. The two still answer one request.
    let branch = "refs/heads/a\u{202E}b";
    let commit = GitWriteRequest::Commit {
        message: "second".to_owned(),
    };
    let with_parent = |reviewed: &str, parent: Option<String>| Prepared {
        expectations: Expectations::Commit {
            head: Some(id('a')),
            branch: branch.to_owned(),
            index_tree: id('b'),
        },
        review: Review::Commit {
            parent,
            branch: reviewed.to_owned(),
            staged: vec!["a.txt".to_owned()],
            staged_count: 1,
            message: "second".to_owned(),
        },
    };
    let prepared = |reviewed: &str| with_parent(reviewed, Some(id('a')));
    assert!(prepared_matches(
        &commit,
        &prepared(&wire::clean(branch, false))
    ));
    assert!(!prepared_matches(&commit, &prepared("refs/heads/other")));
    // The parent shown is the head the approval binds.
    let cleaned = wire::clean(branch, false);
    assert!(!prepared_matches(
        &commit,
        &with_parent(&cleaned, Some(id('c')))
    ));
    assert!(!prepared_matches(&commit, &with_parent(&cleaned, None)));
}

#[test]
fn a_reply_must_answer_the_request_that_was_sent() {
    let asked = stage(&["a.txt"]);
    assert!(prepared_matches(&asked, &prepared_stage("a.txt")));
    // Another path, another operation, and a path list of another length.
    assert!(!prepared_matches(&asked, &prepared_stage("other.txt")));
    assert!(!prepared_matches(
        &stage(&["a.txt", "b.txt"]),
        &prepared_stage("a.txt")
    ));
    assert!(!prepared_matches(
        &GitWriteRequest::Unstage {
            paths: vec!["a.txt".to_owned()]
        },
        &prepared_stage("a.txt")
    ));
    let create = GitWriteRequest::BranchCreate {
        branch: "topic".to_owned(),
        revision: None,
    };
    let reply = Prepared {
        expectations: Expectations::BranchCreate { target: id('a') },
        review: Review::BranchCreate {
            branch: "refs/heads/topic".to_owned(),
            target: id('a'),
        },
    };
    assert!(prepared_matches(&create, &reply));
    let other = Prepared {
        review: Review::BranchCreate {
            branch: "refs/heads/other".to_owned(),
            target: id('a'),
        },
        ..reply
    };
    assert!(!prepared_matches(&create, &other));
    assert!(applied_matches(
        &create,
        &Applied::Branch {
            reference: "refs/heads/topic".to_owned(),
            id: id('a')
        }
    ));
    assert!(!applied_matches(
        &create,
        &Applied::Branch {
            reference: "refs/heads/other".to_owned(),
            id: id('a')
        }
    ));
    assert!(!applied_matches(
        &create,
        &Applied::Commit { commit: id('a') }
    ));
}

#[test]
fn a_commit_expectation_keeps_a_branch_name_byte_exact_and_the_review_is_cleaned() {
    let branch = "refs/heads/a\u{202e}b".to_owned();
    let prepared = Prepared {
        expectations: Expectations::Commit {
            head: None,
            branch: branch.clone(),
            index_tree: id('c'),
        },
        review: Review::Commit {
            parent: None,
            branch: branch.clone(),
            staged: vec!["a".to_owned()],
            staged_count: 1,
            message: "m".to_owned(),
        },
    };
    let reply = WireReply::decode(&encode(&WireReply::Prepared(prepared)), WRITE_REPLY_BYTES)
        .expect("decoded");
    let WireReply::Prepared(decoded) = reply else {
        panic!("not a prepared reply");
    };
    // What the engine compares on apply is the name it found.
    assert!(matches!(
        &decoded.expectations,
        Expectations::Commit { branch: kept, .. } if *kept == branch
    ));
    // What the reviewer reads has no bidirectional character.
    assert!(matches!(
        &decoded.review,
        Review::Commit { branch: shown, .. } if shown == "refs/heads/a\u{fffd}b"
    ));

    // The shape checks still apply to the expectation.
    for bad in ["main".to_owned(), format!("refs/{}", "x".repeat(10_000))] {
        let prepared = Prepared {
            expectations: Expectations::Commit {
                head: None,
                branch: bad,
                index_tree: id('c'),
            },
            review: Review::Commit {
                parent: None,
                branch: "refs/heads/main".to_owned(),
                staged: Vec::new(),
                staged_count: 0,
                message: "m".to_owned(),
            },
        };
        assert!(
            WireReply::decode(&encode(&WireReply::Prepared(prepared)), WRITE_REPLY_BYTES).is_err()
        );
    }
}

#[test]
fn worktree_requests_name_absolute_folders_and_no_common_folder() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = canonical(temp.path());
    let destination = folder.join("topic");
    let add = WireRequest::worktree_add(&folder, "omgcode/topic", &destination, None).expect("add");
    add.check().expect("valid");
    let bytes = add.encode().expect("encode");
    assert_eq!(WireRequest::read(bytes.as_slice()).expect("read"), add);
    assert_eq!(add.read_request(), None);
    // A worktree action runs on the parent repository and names no common
    // folder.
    let with_common = add.clone().with_common(Some(&folder)).expect("common");
    assert!(with_common.check().is_err());
    let relative =
        WireRequest::worktree_add(&folder, "omgcode/topic", Path::new("topic"), None).expect("add");
    assert!(relative.check().is_err());

    let remove = WireRequest::worktree_remove(&folder, &destination, Some("omgcode/topic"), None)
        .expect("remove");
    remove.check().expect("valid");
    let text = String::from_utf8(remove.encode().expect("encode")).expect("utf-8");
    assert!(text.contains("\"worktree_remove\""), "{text}");

    // A read of a worktree workspace names its common folder, which must be
    // absolute.
    let read = WireRequest::prepare(&folder, &folder, &stage(&["a.txt"]))
        .expect("prepare")
        .with_common(Some(Path::new("relative/.git")))
        .expect("common");
    assert!(read.check().is_err());
}

#[test]
fn a_worktree_reply_must_name_references_and_a_commit() {
    let id = "a".repeat(40);
    let good = WireReply::WorktreeAdded(crate::git_write::WorktreeAdded {
        branch: "refs/heads/omgcode/topic".to_owned(),
        base: "refs/remotes/origin/main".to_owned(),
        commit: id.clone(),
    });
    assert_eq!(
        WireReply::decode(&encode(&good), WRITE_REPLY_BYTES).expect("decode"),
        good
    );
    // A remote default branch longer than any session branch is still a
    // base the reply carries.
    let long = WireReply::WorktreeAdded(crate::git_write::WorktreeAdded {
        branch: "refs/heads/omgcode/topic".to_owned(),
        base: format!("refs/remotes/origin/{}", "d".repeat(300)),
        commit: id.clone(),
    });
    assert_eq!(
        WireReply::decode(&encode(&long), WRITE_REPLY_BYTES).expect("decode"),
        long
    );
    for (branch, base, commit) in [
        ("omgcode/topic", "refs/heads/main", id.as_str()),
        (
            "refs/heads/omgcode/topic",
            "refs/heads/m\u{1b}ain",
            id.as_str(),
        ),
        ("refs/heads/omgcode/topic", "refs/heads/main", "xyz"),
    ] {
        let bad = WireReply::WorktreeAdded(crate::git_write::WorktreeAdded {
            branch: branch.to_owned(),
            base: base.to_owned(),
            commit: commit.to_owned(),
        });
        assert!(WireReply::decode(&encode(&bad), WRITE_REPLY_BYTES).is_err());
    }
}

/// The sandbox entry for a worktree action's parent `.git` must be the folder
/// core recorded: one put in its place after the path check is refused.
#[cfg(target_os = "linux")]
#[test]
fn a_parent_git_folder_replaced_before_the_sandbox_is_bound_is_refused() {
    use crate::workspace::DirectoryRecord;
    let temp = tempfile::tempdir().expect("temp");
    let git = temp.path().join(".git");
    fs::create_dir(&git).expect("git");
    let recorded = DirectoryRecord::capture(&git).expect("record");
    let path = recorded.live_path().expect("path");
    let mut same = vec![recorded.checked_folder(path.clone()).expect("entry")];
    super::super::bind_recorded_git(&mut same, &recorded, &path).expect("the recorded folder");

    fs::rename(&git, temp.path().join("old")).expect("move away");
    fs::create_dir(&git).expect("replacement");
    let replacement = DirectoryRecord::capture(&git).expect("replacement record");
    let mut replaced = vec![replacement.checked_folder(path.clone()).expect("entry")];
    assert!(matches!(
        super::super::bind_recorded_git(&mut replaced, &recorded, &path),
        Err(GitWorkerError::Write(GitWriteError::Refused))
    ));
    assert!(matches!(
        super::super::bind_recorded_git(&mut [], &recorded, &path),
        Err(GitWorkerError::Write(GitWriteError::Refused))
    ));
}
