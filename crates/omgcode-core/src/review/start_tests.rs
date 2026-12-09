//! Starting a review against a loopback GitHub, the real settings journal, the
//! real native credential store, and a real review skill: what is recorded,
//! what is left behind on a failure, and that the token goes nowhere it should
//! not. On Linux these need an unlocked Secret Service default collection.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use uuid::Uuid;

use super::error::ReviewError;
use super::fetch::FetchProgress;
use super::folder::delete_folder;
use super::github_tests::{pull_json, sha, tree_json};
use super::start::{StartRequest, StartedReview, start_with};
use super::test_host::{Answer, TOKEN, TestHost};
use crate::control::{
    ControlStore, CredentialId, CredentialStore, NewReviewHost, ReviewCloseReason, Secret,
    SkillScope, SkillSetting,
};
use crate::policy::WorkspaceId;
use crate::review_host::ReviewHostKind;
use crate::skills::{SkillName, SkillPurpose};
use crate::test_support::private_data_root;
use crate::turn::CancelToken;

pub(crate) struct Fixture {
    pub(crate) data: PathBuf,
    credentials: CredentialStore,
    credential: Option<CredentialId>,
    skill: SkillName,
    kind: ReviewHostKind,
    pub(crate) host: TestHost,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(id) = self.credential.take() {
            let _ = self.credentials.delete(&id);
        }
    }
}

fn routes() -> HashMap<String, Answer> {
    let mut table = HashMap::new();
    table.insert(
        "/repos/o/r/pulls/7".to_owned(),
        Answer::json(&pull_json(1, 2, json!({"full_name": "o/r"}), 2)),
    );
    table.insert(
        format!("/repos/o/r/compare/{}...{}?per_page=1", sha(1), sha(2)),
        Answer::json(&json!({"merge_base_commit": {"sha": sha(9)}})),
    );
    table.insert(
        "/repos/o/r/pulls/7/files?per_page=100&page=1".to_owned(),
        Answer::json(&Value::Array(vec![
            json!({"filename": "src/lib.rs", "status": "modified"}),
            json!({"filename": "new.txt", "status": "added"}),
        ])),
    );
    table.insert(
        format!("/repos/o/r/git/trees/{}?recursive=1", sha(9)),
        Answer::json(&tree_json(
            &[("src/lib.rs", "100644", "blob", 0x11, Some(4))],
            false,
        )),
    );
    table.insert(
        format!("/repos/o/r/git/trees/{}?recursive=1", sha(2)),
        Answer::json(&tree_json(
            &[
                ("src/lib.rs", "100644", "blob", 0x12, Some(4)),
                ("new.txt", "100644", "blob", 0x13, Some(4)),
            ],
            false,
        )),
    );
    for (object, bytes) in [
        (0x11_u8, &b"a\nb\n"[..]),
        (0x12, b"a\nc\n"),
        (0x13, b"new\n"),
    ] {
        table.insert(
            format!("/repos/o/r/git/blobs/{}", sha(object)),
            Answer::bytes(bytes),
        );
    }
    table
}

fn fixture(kind: ReviewHostKind, answer: impl Fn(&str) -> Answer + Send + 'static) -> Fixture {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    let credentials = CredentialStore::open(&data).expect("credential store");
    let mut store = ControlStore::open(&data).expect("control store");
    let revision = store.revision();
    let added = store
        .add_review_host(
            &credentials,
            &NewReviewHost {
                name: "work",
                kind,
                base_url: None,
                organization: None,
            },
            &Secret::new(TOKEN.as_bytes().to_vec()).expect("secret"),
            revision,
        )
        .expect("host");
    let credential = Some(added.binding.id().clone());

    let source = directory.path().join("skill-source").join("pr-review");
    fs::create_dir_all(&source).expect("source");
    fs::write(
        source.join("SKILL.md"),
        "---\nname: pr-review\ndescription: Reviews a change.\n---\nReview it.\n",
    )
    .expect("SKILL.md");
    let revision = store.revision();
    store
        .import_skill(&source, SkillPurpose::Review, revision)
        .expect("import");
    let skill = SkillName::new("pr-review").expect("name");
    let revision = store.revision();
    store
        .set_skill_enablement(
            &skill,
            SkillScope::Application,
            SkillSetting::Enabled,
            revision,
        )
        .expect("enable");
    drop(store);
    Fixture {
        data,
        credentials,
        credential,
        skill,
        kind,
        host: TestHost::start(answer),
        _directory: directory,
    }
}

pub(crate) fn github_fixture() -> Fixture {
    let table = routes();
    fixture(ReviewHostKind::GitHub, move |target| {
        table
            .get(target)
            .cloned()
            .unwrap_or_else(|| Answer::status(404))
    })
}

pub(crate) fn start(
    fixture: &Fixture,
    address: &str,
    cancel: &CancelToken,
    prepare: impl FnOnce(Uuid) -> Result<(), ReviewError>,
) -> Result<StartedReview, ReviewError> {
    let request = StartRequest {
        data_directory: &fixture.data,
        address,
        skill: &fixture.skill,
    };
    start_with(
        &request,
        &FetchProgress::default(),
        cancel,
        prepare,
        &|_| Ok(fixture.host.client(fixture.kind)),
    )
}

fn root(fixture: &Fixture) -> PathBuf {
    fixture.data.join("reviews-v1")
}

fn entries(path: &Path) -> Vec<String> {
    fs::read_dir(path).map_or_else(
        |_| Vec::new(),
        |entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        },
    )
}

/// Every `.jsonl` file under `path`.
pub(crate) fn journals(path: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![path.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            {
                found.push(path);
            }
        }
    }
    found
}

fn review_of(fixture: &Fixture, id: Uuid) -> Option<(bool, Option<ReviewCloseReason>)> {
    let store = ControlStore::open(&fixture.data).expect("control store");
    let id = WorkspaceId::from_uuid(id).ok()?;
    store
        .review_workspace(id)
        .map(|review| (review.is_active(), review.closed()))
}

pub(crate) const ADDRESS: &str = "https://github.com/o/r/pull/7";

#[test]
fn a_started_review_has_a_folder_a_record_and_a_session_with_its_context() {
    let fixture = github_fixture();
    let mut prepared = None;
    let started = start(&fixture, ADDRESS, &CancelToken::new(), |session_id| {
        prepared = Some(session_id);
        Ok(())
    })
    .expect("started");
    assert_eq!(prepared, Some(started.session_id));
    assert!(!started.partial);
    assert_eq!(review_of(&fixture, started.review_id), Some((true, None)));

    let folder = root(&fixture).join(started.review_id.to_string());
    for file in [
        "review.json",
        "pr/description.md",
        "pr/files.txt",
        "pr/tree.txt",
        "pr/head/src/lib.rs",
        "pr/base/src/lib.rs",
        "pr/diff/0001.diff",
    ] {
        assert!(folder.join(file).is_file(), "{file} is stored");
    }
    assert!(folder.join("scratch").is_dir());

    let sessions = journals(&fixture.data.join("sessions"));
    assert_eq!(sessions.len(), 1);
    let journal = fs::read_to_string(&sessions[0]).expect("journal");
    assert!(journal.contains("\"review.started\""));
    assert!(journal.contains("\"review.context\""));
    assert!(journal.contains("Untrusted pull request context."));
    // No token reaches a journal, the folder, or the settings store.
    let mut every_file = journals(&fixture.data);
    for found in fs::read_dir(&folder).into_iter().flatten().flatten() {
        every_file.push(found.path());
    }
    for path in every_file.into_iter().filter(|path| path.is_file()) {
        let bytes = fs::read(&path).expect("file");
        assert!(
            !bytes
                .windows(TOKEN.len())
                .any(|window| window == TOKEN.as_bytes()),
            "{} holds the token",
            path.display()
        );
    }
    // Every request carried the token, and none went anywhere but the host.
    assert!(fixture.host.heads().iter().all(|head| head.contains(TOKEN)));
}

#[test]
fn the_operator_reads_an_open_reviews_summary_and_a_closed_one_gives_none() {
    use super::summary::{read_summary, summary_scope};
    use crate::control::ControlError;

    let fixture = github_fixture();
    let started = start(&fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect("started");
    let id = WorkspaceId::from_uuid(started.review_id).expect("review id");
    let manifest = fs::read(
        root(&fixture)
            .join(started.review_id.to_string())
            .join("review.json"),
    )
    .expect("manifest");

    let control = ControlStore::open(&fixture.data).expect("control store");
    let scope = summary_scope(&control, id).expect("an open review has a scope");
    drop(control);
    let summary = read_summary(&scope, &crate::session::sha256_hex(&manifest)).expect("summary");
    assert_eq!(summary.title, "Fix the thing");
    assert_eq!(summary.author, "octo");
    assert_eq!(summary.state, "open");
    // Only the manifest the review started with is read.
    let refused = read_summary(&scope, &"0".repeat(64)).expect_err("another digest");
    assert_eq!(refused.code, "review_unavailable");

    let mut control = ControlStore::open(&fixture.data).expect("control store");
    control
        .close_review_workspace(id, ReviewCloseReason::Removed)
        .expect("closed");
    assert!(matches!(
        summary_scope(&control, id),
        Err(ControlError::ReviewClosed)
    ));
    assert!(matches!(
        summary_scope(&control, WorkspaceId::fresh()),
        Err(ControlError::UnknownWorkspace)
    ));
}

#[test]
fn every_host_kind_has_an_adapter_so_a_start_asks_its_host_and_leaves_nothing_on_a_failure() {
    for (kind, address) in [
        (
            ReviewHostKind::BitbucketCloud,
            "https://bitbucket.org/w/r/pull-requests/3",
        ),
        (
            ReviewHostKind::GitLab,
            "https://gitlab.com/g/p/-/merge_requests/3",
        ),
    ] {
        let fixture = fixture(kind, |_| Answer::status(404));
        let error = start(&fixture, address, &CancelToken::new(), |_| Ok(()))
            .expect_err("the host answers 404 to everything");
        assert_eq!(error.code(), "review_host_not_found", "{kind:?}");
        assert!(entries(&root(&fixture)).is_empty(), "{kind:?}");
        assert!(
            !fixture.host.targets().is_empty(),
            "{kind:?}: a request was sent"
        );
    }
}

#[test]
fn an_address_no_recorded_host_matches_is_refused() {
    let fixture = github_fixture();
    for address in [
        "https://example.com/o/r/pull/7",
        "http://github.com/o/r/pull/7",
        "https://github.com/o/r/pull/0",
        "https://github.com/o/r/pull/7?x=1",
    ] {
        let error = start(&fixture, address, &CancelToken::new(), |_| Ok(())).expect_err("refused");
        assert_eq!(error.code(), "review_address_unrecognised", "{address}");
        let text = error.to_string();
        assert!(text.contains("nothing was sent"), "{text}");
        assert!(text.contains("Source control"), "{text}");
    }
    assert!(entries(&root(&fixture)).is_empty());
    assert!(fixture.host.targets().is_empty());
}

#[test]
fn with_no_recorded_host_the_refusal_says_to_add_one() {
    let fixture = github_fixture();
    let mut store = ControlStore::open(&fixture.data).expect("control store");
    let revision = store.revision();
    // The removal's report is not needed: only the missing record matters here.
    let _removal = store
        .unbind_review_host("work", revision)
        .expect("removal recorded")
        .finish(&fixture.credentials);
    drop(store);
    let error = start(
        &fixture,
        "https://github.com/o/r/pull/7",
        &CancelToken::new(),
        |_| Ok(()),
    )
    .expect_err("refused");
    assert_eq!(error.code(), "review_address_unrecognised");
    let text = error.to_string();
    assert!(
        text.starts_with("no source control account is recorded"),
        "{text}"
    );
    assert!(text.contains("add an account for the code host"), "{text}");
    assert!(fixture.host.targets().is_empty(), "nothing was sent");
}

#[test]
fn a_cancel_during_the_fetch_leaves_no_folder_record_or_ledger() {
    let cancel = CancelToken::new();
    let trip = cancel.clone();
    let table = routes();
    let fixture = fixture(ReviewHostKind::GitHub, move |target| {
        if target == "/repos/o/r/pulls/7/files?per_page=100&page=1" {
            trip.cancel();
        }
        table
            .get(target)
            .cloned()
            .unwrap_or_else(|| Answer::status(404))
    });
    let error = start(&fixture, ADDRESS, &cancel, |_| Ok(())).expect_err("cancelled");
    assert_eq!(error, ReviewError::Cancelled);
    assert!(entries(&root(&fixture)).is_empty());
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_workspaces().is_empty());
    assert!(journals(&fixture.data.join("sessions")).is_empty());
}

#[test]
fn a_cancel_after_the_review_is_recorded_is_too_late_and_the_start_finishes() {
    // The cancel is looked at for the last time just before the review is
    // recorded. From then on the start sends nothing and finishes, so a cancel
    // that arrives while the session is prepared ends no start: the review is
    // open, and the operator removes it.
    let fixture = github_fixture();
    let cancel = CancelToken::new();
    let trip = cancel.clone();
    let started = start(&fixture, ADDRESS, &cancel, |_| {
        trip.cancel();
        Ok(())
    })
    .expect("the start finishes");
    assert!(cancel.is_cancelled());
    assert_eq!(review_of(&fixture, started.review_id), Some((true, None)));
    assert!(root(&fixture).join(started.review_id.to_string()).is_dir());
    assert_eq!(journals(&fixture.data.join("sessions")).len(), 1);
}

/// Every file under `folder` with its length, or `None` when it is not there.
fn folder_contents(folder: &Path) -> Option<Vec<(PathBuf, u64)>> {
    fn walk(directory: &Path, found: &mut Vec<(PathBuf, u64)>) {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else {
                let length = entry.metadata().map_or(0, |metadata| metadata.len());
                found.push((path, length));
            }
        }
    }
    if !folder.is_dir() {
        return None;
    }
    let mut found = Vec::new();
    walk(folder, &mut found);
    found.sort();
    Some(found)
}

#[test]
fn a_start_writes_nothing_into_the_review_folder_once_the_review_is_recorded() {
    // The files are written before the review is recorded; after that the
    // start only creates the session. A removal that closes the review and
    // deletes its folder while the session is prepared therefore meets no
    // writer: a folder that went stays gone, and one that could not be deleted
    // (on Windows the start's own handle keeps it open) is left as the removal
    // found it.
    let fixture = github_fixture();
    let data = fixture.data.clone();
    let reviews = root(&fixture);
    let left = RefCell::new(None);
    let started = start(&fixture, ADDRESS, &CancelToken::new(), |_| {
        let folder = fs::read_dir(&reviews)
            .expect("root")
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.is_dir())
            .expect("the review's folder");
        let id: Uuid = folder
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.parse().ok())
            .expect("a review id");
        ControlStore::open(&data)
            .expect("control store")
            .close_review_workspace(
                WorkspaceId::from_uuid(id).expect("id"),
                ReviewCloseReason::Removed,
            )
            .expect("closed");
        let _deleted = delete_folder(&folder);
        let contents = folder_contents(&folder);
        *left.borrow_mut() = Some((folder, contents));
        Ok(())
    })
    .expect("the start finishes");
    let (folder, left_by_the_removal) = left.into_inner().expect("the session was prepared");
    assert_eq!(folder, root(&fixture).join(started.review_id.to_string()));
    assert_eq!(folder_contents(&folder), left_by_the_removal);
    assert_eq!(
        review_of(&fixture, started.review_id),
        Some((false, Some(ReviewCloseReason::Removed)))
    );
    assert_eq!(journals(&fixture.data.join("sessions")).len(), 1);
}

#[test]
fn a_host_that_answers_not_found_leaves_nothing_behind() {
    let fixture = fixture(ReviewHostKind::GitHub, |_| Answer::status(404));
    let error = start(&fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect_err("refused");
    assert_eq!(error.code(), "review_host_not_found");
    assert!(entries(&root(&fixture)).is_empty());
    let store = ControlStore::open(&fixture.data).expect("control store");
    assert!(store.review_workspaces().is_empty());
}

#[test]
fn a_failing_prepare_closes_the_review_and_removes_its_folder_and_session() {
    let fixture = github_fixture();
    let error = start(&fixture, ADDRESS, &CancelToken::new(), |_| {
        Err(ReviewError::Refused("prepare_failed", "fixture"))
    })
    .expect_err("prepare failed");
    assert_eq!(error.code(), "prepare_failed");
    assert!(entries(&root(&fixture)).is_empty());
    let store = ControlStore::open(&fixture.data).expect("control store");
    let reviews = store.review_workspaces();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].closed(), Some(ReviewCloseReason::Removed));
    assert!(journals(&fixture.data.join("sessions")).is_empty());
}

#[test]
fn a_start_sweeps_an_old_ledger_and_keeps_a_young_unrecorded_folder() {
    let fixture = github_fixture();
    let reviews = root(&fixture);
    fs::create_dir_all(&reviews).expect("root");
    let young = reviews.join(Uuid::new_v4().to_string());
    fs::create_dir(&young).expect("young folder");
    let old_ledger = reviews.join(format!("{}.ledger", Uuid::new_v4()));
    fs::write(&old_ledger, b"{}").expect("ledger");
    make_old(&old_ledger);
    start(&fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect("started");
    assert!(young.is_dir(), "a young folder may be a fetch in progress");
    assert!(!old_ledger.exists(), "an old unrecorded ledger is swept");
}

/// Set the modification time of `path`, a file or a folder, two days back, past
/// the orphan age.
fn make_old(path: &Path) {
    let two_days = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
    let mut options = fs::File::options();
    if path.is_dir() {
        // A folder is opened for its times with the backup semantics flag on
        // Windows, and read-only elsewhere.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.write(true).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        options.read(true);
    } else {
        options.write(true);
    }
    options
        .open(path)
        .expect("open for the time")
        .set_modified(two_days)
        .expect("set mtime");
}

/// Start a review, then close it in the settings, as removing it would, and
/// return its identifier and folder.
fn a_closed_review(fixture: &Fixture) -> (Uuid, PathBuf) {
    let started = start(fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect("started");
    let folder = root(fixture).join(started.review_id.to_string());
    assert!(folder.is_dir());
    ControlStore::open(&fixture.data)
        .expect("control store")
        .close_review_workspace(
            WorkspaceId::from_uuid(started.review_id).expect("id"),
            ReviewCloseReason::Removed,
        )
        .expect("closed");
    (started.review_id, folder)
}

#[test]
fn a_start_sweeps_the_folder_of_a_closed_review_once_it_is_old_and_still_the_recorded_one() {
    // A start that failed before it had a session, and could not delete its
    // folder, leaves a closed review that no session can retry.
    let fixture = github_fixture();
    let (_, old) = a_closed_review(&fixture);
    let (_, young) = a_closed_review(&fixture);
    make_old(&old);
    start(&fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect("started");
    assert!(!old.exists(), "an old closed review's folder is swept");
    assert!(young.is_dir(), "a young one may be in its removal");
}

#[test]
fn a_start_keeps_the_folder_of_a_closed_review_that_is_no_longer_the_recorded_one() {
    let fixture = github_fixture();
    let (_, folder) = a_closed_review(&fixture);
    // The folder is swapped for another directory at the same place.
    fs::remove_dir_all(&folder).expect("remove the original");
    fs::create_dir(&folder).expect("the replacement");
    fs::write(folder.join("keep.txt"), b"not a review").expect("file");
    make_old(&folder);
    start(&fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect("started");
    assert!(folder.join("keep.txt").is_file(), "the replacement stays");
}

/// The three files a review's ledger can leave in the review folder root.
fn ledger_files(reviews: &Path, id: Uuid) -> [PathBuf; 3] {
    ["ledger", "ledger.tmp", "ledger.lock"].map(|ending| reviews.join(format!("{id}.{ending}")))
}

#[test]
fn a_start_sweeps_the_ledger_files_of_a_closed_review_whose_folder_is_gone() {
    let fixture = github_fixture();
    // A failed start leaves a closed review and no folder.
    start(&fixture, ADDRESS, &CancelToken::new(), |_| {
        Err(ReviewError::Refused("prepare_failed", "fixture"))
    })
    .expect_err("prepare failed");
    let id = *ControlStore::open(&fixture.data)
        .expect("control store")
        .review_workspaces()[0]
        .id()
        .as_uuid();
    let reviews = root(&fixture);
    let files = ledger_files(&reviews, id);
    for file in &files {
        fs::write(file, b"{}").expect("ledger file");
        make_old(file);
    }
    start(&fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect("started");
    for file in &files {
        assert!(!file.exists(), "{} is swept", file.display());
    }
}

#[test]
fn a_start_keeps_the_ledger_files_of_a_closed_review_while_its_folder_is_there() {
    let fixture = github_fixture();
    start(&fixture, ADDRESS, &CancelToken::new(), |_| {
        Err(ReviewError::Refused("prepare_failed", "fixture"))
    })
    .expect_err("prepare failed");
    let id = *ControlStore::open(&fixture.data)
        .expect("control store")
        .review_workspaces()[0]
        .id()
        .as_uuid();
    // The removal that deletes the folder also deletes the ledger, so a folder
    // that is still there keeps its ledger files.
    let reviews = root(&fixture);
    let folder = reviews.join(id.to_string());
    fs::create_dir(&folder).expect("the folder the removal has not deleted");
    let files = ledger_files(&reviews, id);
    for file in &files {
        fs::write(file, b"{}").expect("ledger file");
        make_old(file);
    }
    start(&fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect("started");
    assert!(folder.is_dir(), "a recorded folder is never swept");
    for file in &files {
        assert!(file.exists(), "{} is kept", file.display());
    }
}
