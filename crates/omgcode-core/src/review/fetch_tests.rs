//! The fetch against a loopback GitHub: what is stored, what each outcome is,
//! and that nothing a pull request says can leave its folder or forge a line.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use uuid::Uuid;

use super::adapter::HostHttp;
use super::error::ReviewError;
use super::fetch::{FetchProgress, Phase, classify_bytes, fetch_review, plausible_repository};
use super::folder::ReviewFolder;
use super::github::{GitHubAdapter, Lookup};
use super::github_tests::{pull_json, sha, tree_json};
use super::model::{FileStatus, Manifest, Outcome, host_ref};
use super::test_host::{Answer, TOKEN, TestHost};
use crate::review_host::ReviewHostKind;
use crate::turn::CancelToken;

type Entry = (&'static str, &'static str, &'static str, u8, Option<u64>);

struct Scenario {
    files: Vec<Value>,
    base_tree: Vec<Entry>,
    head_tree: Vec<Entry>,
    blobs: Vec<(u8, Vec<u8>)>,
    changed: u32,
}

impl Scenario {
    fn routes(&self) -> HashMap<String, Answer> {
        let mut table = HashMap::new();
        table.insert(
            "/repos/o/r/pulls/7".to_owned(),
            Answer::json(&pull_json(1, 2, json!({"full_name": "o/r"}), self.changed)),
        );
        table.insert(
            format!("/repos/o/r/compare/{}...{}?per_page=1", sha(1), sha(2)),
            Answer::json(&json!({"merge_base_commit": {"sha": sha(9)}})),
        );
        table.insert(
            "/repos/o/r/pulls/7/files?per_page=100&page=1".to_owned(),
            Answer::json(&Value::Array(self.files.clone())),
        );
        table.insert(
            format!("/repos/o/r/git/trees/{}?recursive=1", sha(9)),
            Answer::json(&tree_json(&self.base_tree, false)),
        );
        table.insert(
            format!("/repos/o/r/git/trees/{}?recursive=1", sha(2)),
            Answer::json(&tree_json(&self.head_tree, false)),
        );
        for (object, bytes) in &self.blobs {
            table.insert(
                format!("/repos/o/r/git/blobs/{}", sha(*object)),
                Answer::bytes(bytes),
            );
        }
        table
    }
}

fn file(name: &str, status: &str, previous: Option<&str>) -> Value {
    let mut value = json!({"filename": name, "status": status});
    if let Some(previous) = previous {
        value["previous_filename"] = json!(previous);
    }
    value
}

fn scenario() -> Scenario {
    Scenario {
        files: vec![
            file("src/lib.rs", "modified", None),
            file("new.txt", "added", None),
            file("old.txt", "removed", None),
            file("moved.rs", "renamed", Some("orig.rs")),
            file("image.png", "modified", None),
            file("big.txt", "added", None),
            file("CON.txt", "added", None),
            file("l", "added", None),
            file("Dup.txt", "added", None),
            file("dup.txt", "added", None),
            file(".git/hooks/x", "added", None),
            file("missing.txt", "added", None),
        ],
        changed: 12,
        base_tree: vec![
            ("src/lib.rs", "100644", "blob", 0x11, Some(4)),
            ("old.txt", "100644", "blob", 0x14, Some(4)),
            ("orig.rs", "100644", "blob", 0x15, Some(2)),
            ("image.png", "100644", "blob", 0x16, Some(5)),
        ],
        head_tree: vec![
            ("src/lib.rs", "100644", "blob", 0x12, Some(4)),
            ("new.txt", "100644", "blob", 0x13, Some(4)),
            ("moved.rs", "100644", "blob", 0x15, Some(2)),
            ("image.png", "100644", "blob", 0x17, Some(5)),
            ("big.txt", "100644", "blob", 0x18, Some(2 * 1024 * 1024)),
            ("CON.txt", "100644", "blob", 0x19, Some(2)),
            ("l", "120000", "blob", 0x1a, Some(10)),
            ("Dup.txt", "100644", "blob", 0x1b, Some(2)),
            ("dup.txt", "100644", "blob", 0x1c, Some(2)),
            (".git/hooks/x", "100644", "blob", 0x1d, Some(2)),
            ("missing.txt", "100644", "blob", 0x1e, Some(2)),
            ("weird\nname", "100644", "blob", 0x1f, Some(2)),
        ],
        blobs: vec![
            (0x11, b"a\nb\n".to_vec()),
            (0x12, b"a\nc\n".to_vec()),
            (0x13, b"new\n".to_vec()),
            (0x14, b"old\n".to_vec()),
            (0x15, b"x\n".to_vec()),
            (0x16, b"old image\n".to_vec()),
            (0x17, b"\0\0bin".to_vec()),
            (0x19, b"c\n".to_vec()),
            (0x1a, b"src/lib.rs".to_vec()),
            (0x1b, b"A\n".to_vec()),
            (0x1c, b"a\n".to_vec()),
            (0x1d, b"h\n".to_vec()),
        ],
    }
}

struct Run {
    output: Result<super::fetch::FetchOutput, ReviewError>,
    folder: std::path::PathBuf,
    host: TestHost,
    progress: FetchProgress,
    _data: tempfile::TempDir,
}

fn run_with(answer: impl Fn(&str) -> Answer + Send + 'static, cancel: &CancelToken) -> Run {
    run_prepared(answer, cancel, |_| {})
}

/// Run a fetch into a folder that `prepare` has already written to.
fn run_prepared(
    answer: impl Fn(&str) -> Answer + Send + 'static,
    cancel: &CancelToken,
    prepare: impl FnOnce(&mut ReviewFolder),
) -> Run {
    let data = tempfile::tempdir().expect("data");
    let root = data.path().join("reviews-v1");
    let id = Uuid::new_v4();
    let (mut folder, path) = ReviewFolder::create(&root, id).expect("folder");
    prepare(&mut folder);
    let host = TestHost::start(answer);
    let client = host.client(ReviewHostKind::GitHub);
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, cancel, 6_000),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    let progress = FetchProgress::default();
    let output = fetch_review(
        &mut adapter,
        &mut folder,
        host_ref(
            Uuid::new_v4(),
            "work",
            ReviewHostKind::GitHub,
            "https://api.github.com",
        ),
        id,
        7,
        &progress,
        cancel,
    );
    Run {
        output,
        folder: path,
        host,
        progress,
        _data: data,
    }
}

fn run(scenario: &Scenario) -> Run {
    let table = scenario.routes();
    run_with(
        move |target| {
            table
                .get(target)
                .cloned()
                .unwrap_or_else(|| Answer::status(404))
        },
        &CancelToken::new(),
    )
}

fn read(folder: &std::path::Path, relative: &str) -> String {
    String::from_utf8(std::fs::read(folder.join(relative)).expect("stored file")).expect("utf8")
}

fn outcomes(
    manifest: &Manifest,
    number: usize,
) -> (Option<Outcome>, Option<Outcome>, Option<Outcome>) {
    let file = &manifest.files[number - 1];
    (
        file.base.as_ref().map(|record| record.outcome),
        file.head.as_ref().map(|record| record.outcome),
        file.diff.as_ref().map(|record| record.outcome),
    )
}

#[test]
fn a_fetch_stores_what_is_text_and_records_why_it_stored_nothing_else() {
    let run = run(&scenario());
    let output = run.output.as_ref().expect("fetch");
    let manifest = &output.manifest;
    assert_eq!(manifest.files.len(), 12);
    assert!(!manifest.partial);
    assert_eq!(manifest.base_commit, sha(9));
    assert_eq!(manifest.head_commit, sha(2));
    assert_eq!(manifest.pull_request, 7);

    // 1 modified: both versions and a diff.
    assert_eq!(
        outcomes(manifest, 1),
        (
            Some(Outcome::Stored),
            Some(Outcome::Stored),
            Some(Outcome::Stored)
        )
    );
    assert_eq!(read(&run.folder, "pr/base/src/lib.rs"), "a\nb\n");
    assert_eq!(read(&run.folder, "pr/head/src/lib.rs"), "a\nc\n");
    let diff = read(&run.folder, "pr/diff/0001.diff");
    assert!(diff.contains("-b\n") && diff.contains("+c\n"), "{diff}");
    // 2 added, 3 removed, 4 renamed with its previous path as the base.
    assert_eq!(
        outcomes(manifest, 2),
        (None, Some(Outcome::Stored), Some(Outcome::Stored))
    );
    assert_eq!(
        outcomes(manifest, 3),
        (Some(Outcome::Stored), None, Some(Outcome::Stored))
    );
    assert_eq!(read(&run.folder, "pr/base/orig.rs"), "x\n");
    assert_eq!(read(&run.folder, "pr/head/moved.rs"), "x\n");
    assert_eq!(manifest.files[3].status, FileStatus::Renamed);
    // 5 binary head, 6 over 1 MiB, 7 a Windows device name.
    assert_eq!(
        outcomes(manifest, 5),
        (Some(Outcome::Stored), Some(Outcome::Binary), None)
    );
    assert_eq!(outcomes(manifest, 6).1, Some(Outcome::TooLarge));
    assert_eq!(outcomes(manifest, 7).1, Some(Outcome::UnportablePath));
    // 8 a link keeps its target and stores nothing.
    let link = manifest.files[7].head.as_ref().expect("head");
    assert_eq!(link.outcome, Outcome::Link);
    assert_eq!(link.note.as_deref(), Some("src/lib.rs"));
    // 9 and 10 differ only in case: the second is refused.
    assert_eq!(outcomes(manifest, 9).1, Some(Outcome::Stored));
    assert_eq!(outcomes(manifest, 10).1, Some(Outcome::UnportablePath));
    // 11 would write under .git, 12 is in the tree but its blob is missing.
    assert_eq!(outcomes(manifest, 11).1, Some(Outcome::UnportablePath));
    let missing = manifest.files[11].head.as_ref().expect("head");
    assert_eq!(missing.outcome, Outcome::FetchFailed);
    assert_eq!(missing.code.as_deref(), Some("review_host_not_found"));
    assert!(!run.folder.join("pr/head/.git").exists());
    assert!(!run.folder.join("pr/head/CON.txt").exists());
    // No diff for a file with a version left out.
    for number in [5, 6, 7, 8, 10, 11, 12] {
        assert_eq!(outcomes(manifest, number).2, None, "file {number}");
    }
    let counts = manifest.incomplete_counts();
    assert_eq!(counts.get("binary"), Some(&1));
    assert_eq!(counts.get("too_large"), Some(&1));
    assert_eq!(counts.get("unportable_path"), Some(&3));
    assert_eq!(counts.get("link"), Some(&1));
    assert_eq!(counts.get("fetch_failed"), Some(&1));
    assert_eq!(counts.len(), 5);
    assert_eq!(run.progress.snapshot(), (Phase::Done, 12, 12));
}

#[test]
fn an_entry_the_volume_already_holds_makes_a_version_unportable_and_the_fetch_goes_on() {
    // The case fold found no collision, but the volume has an entry under the
    // name: here a file where a version is to go, and a file where a folder
    // is to go. Neither may end the fetch or replace the entry.
    let table = scenario().routes();
    let run = run_prepared(
        move |target| {
            table
                .get(target)
                .cloned()
                .unwrap_or_else(|| Answer::status(404))
        },
        &CancelToken::new(),
        |folder| {
            folder
                .write("pr/head/new.txt", b"held\n")
                .expect("a file of the name");
            folder
                .write("pr/head/src", b"held\n")
                .expect("a file where a folder is needed");
        },
    );
    let output = run.output.as_ref().expect("the fetch finishes");
    let manifest = &output.manifest;
    assert_eq!(manifest.files.len(), 12);
    // 1 src/lib.rs: the head would sit below the file `src`. Its base is fine.
    assert_eq!(outcomes(manifest, 1).0, Some(Outcome::Stored));
    assert_eq!(outcomes(manifest, 1).1, Some(Outcome::UnportablePath));
    assert_eq!(outcomes(manifest, 1).2, None);
    // 2 new.txt: the file of that name is not replaced.
    assert_eq!(outcomes(manifest, 2).1, Some(Outcome::UnportablePath));
    assert_eq!(read(&run.folder, "pr/head/new.txt"), "held\n");
    assert_eq!(read(&run.folder, "pr/head/src"), "held\n");
    // The files after them are still stored.
    assert_eq!(outcomes(manifest, 3).0, Some(Outcome::Stored));
    assert_eq!(outcomes(manifest, 4).1, Some(Outcome::Stored));
    assert_eq!(run.progress.snapshot(), (Phase::Done, 12, 12));
}

#[test]
fn the_lists_are_one_line_per_entry_and_hold_no_forged_line() {
    let run = run(&scenario());
    let output = run.output.as_ref().expect("fetch");
    let tree = read(&run.folder, "pr/tree.txt");
    let lines: Vec<&str> = tree.lines().collect();
    assert!(lines.contains(&"src/lib.rs") && lines.contains(&"moved.rs"));
    assert!(
        !tree.contains("weird"),
        "a name with a newline is never listed"
    );
    assert_eq!(output.manifest.tree.entries, 12);
    assert_eq!(
        usize::try_from(output.manifest.tree.listed).unwrap(),
        lines.len()
    );
    assert!(!output.manifest.tree.complete);
    let list = read(&run.folder, "pr/files.txt");
    assert_eq!(list.lines().count(), 12);
    assert!(list.lines().next().expect("line").starts_with(
        "0001\tmodified\tsrc/lib.rs\tsrc/lib.rs\tbase=stored\thead=stored\tdiff=stored"
    ));
    assert!(list.contains("head=link:src/lib.rs"));
    assert!(list.contains("head=fetch_failed:review_host_not_found"));
}

#[test]
fn the_manifest_is_written_last_matches_its_digest_and_holds_no_secret() {
    let run = run(&scenario());
    let output = run.output.as_ref().expect("fetch");
    let bytes = std::fs::read(run.folder.join("review.json")).expect("manifest");
    assert_eq!(crate::session::sha256_hex(&bytes), output.manifest_sha256);
    assert_eq!(Manifest::from_bytes(&bytes).expect("read"), output.manifest);
    for text in [
        String::from_utf8_lossy(&bytes).into_owned(),
        read(&run.folder, "pr/files.txt"),
        read(&run.folder, "pr/description.md"),
    ] {
        assert!(!text.contains(TOKEN));
    }
    assert!(read(&run.folder, "pr/description.md").starts_with("# Fix the thing\n"));
    // The token went to the host with every request.
    assert!(run.host.heads().iter().all(|head| head.contains(TOKEN)));
}

#[test]
fn a_list_shorter_than_the_reported_total_makes_the_review_partial() {
    let mut scenario = scenario();
    scenario.files.truncate(2);
    scenario.changed = 5;
    let run = run(&scenario);
    let output = run.output.as_ref().expect("fetch");
    assert!(output.manifest.partial);
    assert_eq!(output.manifest.total_files, Some(5));
    assert_eq!(output.manifest.files.len(), 2);
}

#[test]
fn a_cancel_during_the_fetch_stops_it_and_never_writes_the_manifest() {
    let cancel = CancelToken::new();
    let table = scenario().routes();
    let trip = cancel.clone();
    let run = run_with(
        move |target| {
            if target.contains("/git/blobs/") {
                trip.cancel();
            }
            table
                .get(target)
                .cloned()
                .unwrap_or_else(|| Answer::status(404))
        },
        &cancel,
    );
    assert_eq!(run.output.as_ref().unwrap_err(), &ReviewError::Cancelled);
    assert!(!run.folder.join("review.json").exists());
}

#[test]
fn an_unauthorised_blob_ends_the_fetch_instead_of_recording_every_file_as_failed() {
    let table = scenario().routes();
    let run = run_with(
        move |target| {
            if target.contains("/git/blobs/") {
                return Answer::status(401);
            }
            table
                .get(target)
                .cloned()
                .unwrap_or_else(|| Answer::status(404))
        },
        &CancelToken::new(),
    );
    let error = run.output.as_ref().unwrap_err();
    assert_eq!(error.code(), "review_host_failing");
    // The operator is told that the token was refused, not that the host fails.
    let text = error.to_string();
    assert!(text.contains("refused the token"), "{text}");
    assert!(text.contains("status 401"), "{text}");
    assert!(!run.folder.join("review.json").exists());
}

#[test]
fn a_head_that_is_not_a_commit_is_refused_before_anything_is_stored() {
    let mut table = scenario().routes();
    let mut pull = pull_json(1, 2, json!({"full_name": "o/r"}), 1);
    pull["head"]["sha"] = json!("not-a-commit");
    table.insert("/repos/o/r/pulls/7".to_owned(), Answer::json(&pull));
    let run = run_with(
        move |target| {
            table
                .get(target)
                .cloned()
                .unwrap_or_else(|| Answer::status(404))
        },
        &CancelToken::new(),
    );
    assert_eq!(run.output.as_ref().unwrap_err(), &ReviewError::Malformed);
    assert!(!run.folder.join("pr/description.md").exists());
}

#[test]
fn bytes_are_stored_only_when_they_are_small_text() {
    assert_eq!(classify_bytes(b"fn main() {}\n"), Ok(()));
    assert_eq!(classify_bytes(b""), Ok(()));
    assert_eq!(classify_bytes(b"a\0b"), Err(Outcome::Binary));
    assert_eq!(classify_bytes(&[0xff, 0xfe, b'a']), Err(Outcome::Binary));
    // A NUL after the first 8 KiB is valid UTF-8 and is stored: the check is
    // the contract's, not a stricter one.
    let mut late = vec![b'a'; 9 * 1024];
    late[9000] = 0;
    assert_eq!(classify_bytes(&late), Ok(()));
    assert_eq!(
        classify_bytes(&vec![b'a'; 1024 * 1024 + 1]),
        Err(Outcome::TooLarge)
    );
    assert_eq!(classify_bytes(&vec![b'a'; 1024 * 1024]), Ok(()));
}

#[test]
fn the_progress_counter_is_shared_with_a_poller() {
    let progress = Arc::new(FetchProgress::default());
    assert_eq!(progress.snapshot().0, Phase::Starting);
    assert_eq!(Phase::Versions.as_str(), "file_versions");
}

#[test]
fn a_repository_name_of_any_host_form_is_plausible_and_a_hostile_one_is_not() {
    for name in [
        "owner/repo",
        "group/sub/project",
        "My Project/My Repo",
        "~user/slug",
        "KEY/slug",
    ] {
        assert!(plausible_repository(name), "{name}");
    }
    let too_long = format!("a/{}", "b".repeat(1_100));
    for name in [
        "",
        "no-slash",
        " a/b",
        "a/b ",
        "a/b\n",
        "a/\u{202e}b\u{0}",
        too_long.as_str(),
    ] {
        assert!(!plausible_repository(name), "{name:?}");
    }
}
