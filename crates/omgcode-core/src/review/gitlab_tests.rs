//! The GitLab adapter, against a loopback host that answers in the shapes
//! GitLab documents. No real host was contacted.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use uuid::Uuid;

use super::adapter::{Commits, Fetched, HostHttp, PullRequestInfo, ReviewAdapter, Side};
use super::adapters::{adapter_for, pull_request_of, supports};
use super::error::ReviewError;
use super::fetch::{FetchProgress, fetch_review};
use super::folder::ReviewFolder;
use super::github::Lookup;
use super::gitlab::{
    Cursor, GitLabAdapter, count_of, cursor_of, next_link, subproject_commit, valid_project_path,
};
use super::model::{DiffRefs, FileStatus, Manifest, Outcome, ReportedPaths, host_ref};
use super::test_host::{Answer, TOKEN, TestHost};
use super::url::PullRequestRef;
use crate::review_host::{ReviewHostClient, ReviewHostKind};
use crate::turn::CancelToken;

const PROJECT: &str = "grp/sub/proj";
const ENCODED: &str = "grp%2Fsub%2Fproj";

fn sha(number: u8) -> String {
    format!("{number:040x}")
}

fn routes(table: Vec<(String, Answer)>) -> impl Fn(&str) -> Answer + Send + 'static {
    let table: HashMap<String, Answer> = table.into_iter().collect();
    move |target| {
        table
            .get(target)
            .cloned()
            .unwrap_or_else(|| Answer::status(404))
    }
}

fn new_adapter<'a>(
    client: &'a ReviewHostClient,
    cancel: &'a CancelToken,
    project: &str,
    iid: u64,
) -> GitLabAdapter<'a> {
    GitLabAdapter::new(HostHttp::new(client, cancel, 1_000), project, iid)
}

/// The merge request 7: base `1`, start `3`, head `2`, in project 10.
fn mr_json(source: Value, full: Value) -> Value {
    json!({
        "id": 99, "iid": 7, "title": "Fix the thing", "description": "Details.",
        "state": "opened", "author": {"username": "gl-user", "name": "Gl User"},
        "source_project_id": source, "target_project_id": 10,
        "sha": sha(2),
        "diff_refs": {"base_sha": sha(1), "start_sha": sha(3), "head_sha": sha(2)},
        "changes_count": "3",
        "references": {"short": "!7", "relative": "!7", "full": full}
    })
}

/// `mr_json` for another merge request of the same project.
fn mr_json_numbered(iid: u64, source: Value, full: &str) -> Value {
    let mut merge_request = mr_json(source, json!(full));
    merge_request["iid"] = json!(iid);
    merge_request
}

fn mr_target() -> String {
    format!("/projects/{ENCODED}/merge_requests/7")
}

fn diffs_target(page: usize) -> String {
    format!("/projects/{ENCODED}/merge_requests/7/diffs?per_page=20&page={page}")
}

fn tree_target(commit: &str, cursor: &str) -> String {
    format!(
        "/projects/{ENCODED}/repository/tree?recursive=true&ref={commit}&per_page=100&pagination=keyset{cursor}"
    )
}

fn raw_target(project: &str, path: &str, commit: &str) -> String {
    format!("/projects/{project}/repository/files/{path}/raw?ref={commit}")
}

/// One entry of the `diffs` list. `kind` is `modified`, `added`, `deleted`,
/// `renamed`, or `mode`. GitLab names the same path twice for an added or a
/// deleted file, which the entry copies.
fn entry(old: &str, new: &str, kind: &str) -> Value {
    json!({
        "old_path": old, "new_path": new,
        "a_mode": if kind == "added" { "0" } else { "100644" },
        "b_mode": match kind { "deleted" => "0", "mode" => "100755", _ => "100644" },
        "diff": if kind == "mode" { "" } else { "@@ -1 +1 @@\n-a\n+b" },
        "collapsed": false, "too_large": false,
        "new_file": kind == "added", "renamed_file": kind == "renamed",
        "deleted_file": kind == "deleted", "generated_file": false
    })
}

fn item(kind: &str, path: &str, mode: &str, id: u8) -> Value {
    json!({
        "id": sha(id), "name": path.rsplit('/').next(), "type": kind,
        "path": path, "mode": mode
    })
}

fn link_header(next: Option<&str>) -> String {
    let first =
        "<https://gitlab.example.com/api/v4/projects/10/x?page=1&per_page=20>; rel=\"first\"";
    match next {
        Some(next) => format!("<{next}>; rel=\"next\", {first}"),
        None => first.to_owned(),
    }
}

fn commits(base: u8, head: u8) -> Commits {
    Commits {
        target_repository: PROJECT.to_owned(),
        source_repository: "fork-owner/proj".to_owned(),
        base_commit: sha(base),
        head_commit: sha(head),
    }
}

/// The commits of a merge request from the same project.
fn same_project(base: u8, head: u8) -> Commits {
    Commits {
        source_repository: PROJECT.to_owned(),
        ..commits(base, head)
    }
}

fn info() -> PullRequestInfo {
    PullRequestInfo {
        title: String::new(),
        description: String::new(),
        author: String::new(),
        state: "open".to_owned(),
        target_repository: PROJECT.to_owned(),
        source_repository: PROJECT.to_owned(),
        base_commit: sha(1),
        head_commit: sha(2),
        total_files: None,
        diff_refs: None,
    }
}

fn full_page() -> Vec<Value> {
    (0..20)
        .map(|n| entry(&format!("f{n}"), &format!("f{n}"), "modified"))
        .collect()
}

// ---------------------------------------------------------------------------
// The merge request
// ---------------------------------------------------------------------------

#[test]
fn the_merge_request_is_read_with_its_diff_refs_and_a_fork_is_looked_up() {
    let host = TestHost::start(routes(vec![
        (
            mr_target(),
            Answer::json(&mr_json(json!(22), json!("grp/sub/proj!7"))),
        ),
        (
            "/projects/22".to_owned(),
            Answer::json(&json!({"id": 22, "path_with_namespace": "fork-owner/proj"})),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let found = adapter.pull_request().expect("merge request");
    assert_eq!(found.title, "Fix the thing");
    assert_eq!(found.description, "Details.");
    assert_eq!(found.author, "gl-user");
    assert_eq!(found.state, "open", "GitLab's `opened`");
    assert_eq!(found.target_repository, "grp/sub/proj");
    assert_eq!(found.source_repository, "fork-owner/proj");
    assert_eq!(found.base_commit, sha(1), "diff_refs.base_sha");
    assert_eq!(found.head_commit, sha(2), "diff_refs.head_sha");
    assert_eq!(found.total_files, Some(3), "changes_count is a string");
    assert_eq!(
        found.diff_refs,
        Some(DiffRefs {
            base_sha: sha(1),
            start_sha: sha(3),
            head_sha: sha(2)
        })
    );
    assert_eq!(adapter.requests_sent(), 2);
    // The project path is one encoded segment, and the fork is read by number.
    assert_eq!(host.targets(), [mr_target(), "/projects/22".to_owned()]);
}

#[test]
fn every_request_is_a_get_with_the_token_header_and_no_other_header() {
    let host = TestHost::start(routes(vec![
        (
            mr_target(),
            Answer::json(&mr_json(json!(10), json!("grp/sub/proj!7"))),
        ),
        (
            raw_target(ENCODED, "a.rs", &sha(2)),
            Answer::bytes(b"hello\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLabSelfManaged);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    adapter.pull_request().expect("merge request");
    adapter
        .fetch_version(&same_project(1, 2), Side::Head, "a.rs")
        .expect("file");
    let allowed = [
        "host",
        "user-agent",
        "accept",
        "accept-encoding",
        "private-token",
    ];
    let heads = host.heads();
    assert_eq!(heads.len(), 2);
    for head in &heads {
        let mut lines = head.lines();
        assert!(lines.next().is_some_and(|line| line.starts_with("GET ")));
        let mut names = Vec::new();
        for line in lines.take_while(|line| !line.is_empty()) {
            let name = line.split(':').next().unwrap_or_default().to_lowercase();
            assert!(allowed.contains(&name.as_str()), "{name}");
            names.push(name);
        }
        assert!(names.contains(&"private-token".to_owned()));
        assert!(head.contains(TOKEN));
        assert!(!head.to_lowercase().contains("authorization"));
        assert!(!head.to_lowercase().contains("content-length"));
    }
    // The merge request asks for JSON, the raw file for anything.
    assert!(heads[0].to_lowercase().contains("accept: application/json"));
    assert!(heads[1].to_lowercase().contains("accept: */*"));
}

#[test]
fn a_merge_request_in_the_same_project_or_from_a_deleted_fork_reads_the_target() {
    let host = TestHost::start(routes(vec![
        (
            mr_target(),
            Answer::json(&{
                let mut merged = mr_json(json!(10), json!("grp/sub/proj!7"));
                merged["state"] = json!("merged");
                merged
            }),
        ),
        (
            format!("/projects/{ENCODED}/merge_requests/8"),
            Answer::json(&mr_json_numbered(8, Value::Null, "grp/sub/proj!8")),
        ),
        (
            format!("/projects/{ENCODED}/merge_requests/9"),
            Answer::json(&mr_json_numbered(9, json!(33), "grp/sub/proj!9")),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let found = new_adapter(&client, &cancel, PROJECT, 7)
        .pull_request()
        .expect("same project");
    assert_eq!(found.state, "merged");
    assert_eq!(found.source_repository, PROJECT);
    assert_eq!(host.targets().len(), 1, "no project lookup");

    let deleted = new_adapter(&client, &cancel, PROJECT, 8)
        .pull_request()
        .expect("deleted fork");
    assert_eq!(deleted.source_repository, PROJECT);
    assert_eq!(host.targets().len(), 2, "no project lookup");

    // A fork the token cannot read answers 404 on its project: read the target.
    let private = new_adapter(&client, &cancel, PROJECT, 9)
        .pull_request()
        .expect("unreadable fork");
    assert_eq!(private.source_repository, PROJECT);
    assert_eq!(
        host.targets().last().map(String::as_str),
        Some("/projects/33")
    );
}

#[test]
fn a_host_that_answers_another_project_or_merge_request_is_refused() {
    let mut other_target = mr_json_numbered(12, json!(10), "grp/sub/proj!12");
    other_target["references"] = Value::Null;
    other_target["target_project_id"] = json!(11);
    let mut no_reference = mr_json_numbered(6, json!(10), "grp/sub/proj!6");
    no_reference["references"] = Value::Null;
    let table = vec![
        // The same project in another case is the project typed.
        (
            mr_target(),
            Answer::json(&mr_json(json!(10), json!("GRP/Sub/Proj!7"))),
        ),
        (
            format!("/projects/{ENCODED}/merge_requests/1"),
            Answer::json(&mr_json_numbered(1, json!(10), "evil/proj!1")),
        ),
        (
            format!("/projects/{ENCODED}/merge_requests/2"),
            Answer::json(&mr_json_numbered(2, json!(10), "grp/sub/proj!99")),
        ),
        (
            format!("/projects/{ENCODED}/merge_requests/3"),
            Answer::json(&mr_json_numbered(4, json!(10), "grp/sub/proj!3")),
        ),
        (
            format!("/projects/{ENCODED}/merge_requests/5"),
            Answer::json(&mr_json_numbered(5, json!(10), "../x!5")),
        ),
        // Without `references.full` the project is read.
        (
            format!("/projects/{ENCODED}/merge_requests/6"),
            Answer::json(&no_reference),
        ),
        (
            "/projects/10".to_owned(),
            Answer::json(&json!({"id": 10, "path_with_namespace": "grp/sub/proj"})),
        ),
        (
            format!("/projects/{ENCODED}/merge_requests/12"),
            Answer::json(&other_target),
        ),
        (
            "/projects/11".to_owned(),
            Answer::json(&json!({"id": 11, "path_with_namespace": "evil/proj"})),
        ),
    ];
    let host = TestHost::start(routes(table));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let read = |iid: u64| new_adapter(&client, &cancel, PROJECT, iid).pull_request();
    let found = read(7).expect("case-insensitive path");
    assert_eq!(found.target_repository, PROJECT, "the typed path is kept");
    assert_eq!(
        read(1).unwrap_err(),
        ReviewError::Malformed,
        "another project"
    );
    assert_eq!(
        read(2).unwrap_err(),
        ReviewError::Malformed,
        "another merge request"
    );
    assert_eq!(read(3).unwrap_err(), ReviewError::Malformed, "another iid");
    assert_eq!(
        read(5).unwrap_err(),
        ReviewError::Malformed,
        "a hostile path"
    );
    assert_eq!(read(6).expect("project lookup").target_repository, PROJECT);
    assert_eq!(
        read(12).unwrap_err(),
        ReviewError::Malformed,
        "the project lookup names another project"
    );
    // A path the adapter would not send is refused before any request.
    let before = host.targets().len();
    assert_eq!(
        new_adapter(&client, &cancel, "single", 7)
            .pull_request()
            .unwrap_err(),
        ReviewError::Malformed
    );
    assert_eq!(host.targets().len(), before);
}

#[test]
fn missing_or_hostile_diff_refs_are_a_malformed_response() {
    let upper = "A".repeat(40);
    let cases = [
        // A new merge request has none until GitLab has computed its diff.
        Value::Null,
        json!({"base_sha": sha(1), "start_sha": sha(3)}),
        json!({"base_sha": "abc", "start_sha": sha(3), "head_sha": sha(2)}),
        json!({"base_sha": upper, "start_sha": sha(3), "head_sha": sha(2)}),
        json!({"base_sha": sha(1), "start_sha": "../../x", "head_sha": sha(2)}),
        json!({"base_sha": sha(1), "start_sha": sha(3), "head_sha": null}),
    ];
    for refs in cases {
        let mut merge_request = mr_json(json!(10), json!("grp/sub/proj!7"));
        merge_request["diff_refs"] = refs;
        let host = TestHost::start(routes(vec![(mr_target(), Answer::json(&merge_request))]));
        let client = host.client(ReviewHostKind::GitLab);
        let cancel = CancelToken::new();
        assert_eq!(
            new_adapter(&client, &cancel, PROJECT, 7)
                .pull_request()
                .unwrap_err(),
            ReviewError::Malformed,
            "{merge_request}"
        );
    }
    // A target project identifier that is not a number, and a body that is not
    // an object.
    for body in [
        json!({"iid": 7, "target_project_id": "ten", "diff_refs": null}),
        json!([]),
    ] {
        let host = TestHost::start(routes(vec![(mr_target(), Answer::json(&body))]));
        let client = host.client(ReviewHostKind::GitLab);
        let cancel = CancelToken::new();
        assert_eq!(
            new_adapter(&client, &cancel, PROJECT, 7)
                .pull_request()
                .unwrap_err(),
            ReviewError::Malformed
        );
    }
}

#[test]
fn a_fork_with_a_hostile_project_answer_is_refused() {
    let cancel = CancelToken::new();
    for answer in [
        json!({"id": 22, "path_with_namespace": "../../../x"}),
        // Another project than the one asked for is no answer to the request.
        json!({"id": 23, "path_with_namespace": "a/b"}),
        json!({"id": 22}),
    ] {
        let host = TestHost::start(routes(vec![
            (
                mr_target(),
                Answer::json(&mr_json(json!(22), json!("grp/sub/proj!7"))),
            ),
            ("/projects/22".to_owned(), Answer::json(&answer)),
        ]));
        let client = host.client(ReviewHostKind::GitLab);
        assert_eq!(
            new_adapter(&client, &cancel, PROJECT, 7)
                .pull_request()
                .unwrap_err(),
            ReviewError::Malformed,
            "{answer}"
        );
    }
}

#[test]
fn the_changes_count_is_read_as_documented() {
    assert_eq!(count_of(Some(&json!("12"))), (Some(12), false));
    assert_eq!(count_of(Some(&json!(" 7 "))), (Some(7), false));
    // Over the cap: a lower bound, not a count.
    assert_eq!(count_of(Some(&json!("1000+"))), (None, true));
    // Empty while GitLab has not computed it, or not a count.
    assert_eq!(count_of(Some(&json!(""))), (None, false));
    assert_eq!(count_of(Some(&json!("many"))), (None, false));
    assert_eq!(count_of(Some(&json!("+"))), (None, false));
    assert_eq!(count_of(Some(&Value::Null)), (None, false));
    assert_eq!(count_of(None), (None, false));
    assert_eq!(count_of(Some(&json!(5))), (Some(5), false));
    assert_eq!(count_of(Some(&json!(-5))), (None, false));
}

// ---------------------------------------------------------------------------
// The changed files
// ---------------------------------------------------------------------------

#[test]
fn changed_files_map_their_statuses_keep_the_reported_pair_and_page_until_the_limit() {
    let mut first_page = vec![
        entry("added.rs", "added.rs", "added"),
        entry("gone.rs", "gone.rs", "deleted"),
        entry("same.rs", "same.rs", "modified"),
        entry("old_name.rs", "new_name.rs", "renamed"),
        entry("run.sh", "run.sh", "mode"),
    ];
    while first_page.len() < 20 {
        let name = format!("f{}.txt", first_page.len());
        first_page.push(entry(&name, &name, "modified"));
    }
    let second_page = vec![entry("last.rs", "last.rs", "modified")];
    let host = TestHost::start(routes(vec![
        (
            diffs_target(1),
            Answer::json(&Value::Array(first_page)).with_header(
                "Link",
                &link_header(Some("https://gitlab.example.com/x?page=2")),
            ),
        ),
        (
            diffs_target(2),
            Answer::json(&Value::Array(second_page)).with_header("Link", &link_header(None)),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let list = adapter.changed_files(&info(), 1_000).expect("files");
    assert_eq!(list.files.len(), 21);
    assert!(!list.more);
    assert_eq!(host.targets(), [diffs_target(1), diffs_target(2)]);

    let paths = |index: usize| {
        let file = &list.files[index];
        (
            file.status,
            file.old_path.as_deref(),
            file.new_path.as_deref(),
        )
    };
    assert_eq!(paths(0), (FileStatus::Added, None, Some("added.rs")));
    assert_eq!(paths(1), (FileStatus::Removed, Some("gone.rs"), None));
    assert_eq!(
        paths(2),
        (FileStatus::Modified, Some("same.rs"), Some("same.rs"))
    );
    assert_eq!(
        paths(3),
        (
            FileStatus::Renamed,
            Some("old_name.rs"),
            Some("new_name.rs")
        )
    );
    assert_eq!(
        paths(4),
        (FileStatus::ModeChanged, Some("run.sh"), Some("run.sh"))
    );
    // The pair is kept as sent for every file, added and deleted ones too.
    let pair = |old: &str, new: &str| {
        Some(ReportedPaths {
            old_path: Some(old.to_owned()),
            new_path: Some(new.to_owned()),
        })
    };
    assert_eq!(list.files[0].reported, pair("added.rs", "added.rs"));
    assert_eq!(list.files[1].reported, pair("gone.rs", "gone.rs"));
    assert_eq!(list.files[2].reported, pair("same.rs", "same.rs"));
    assert_eq!(list.files[3].reported, pair("old_name.rs", "new_name.rs"));
    assert!(list.files.iter().all(|file| file.reported.is_some()));

    // A limit stops the list in a page and says more exist.
    let list = new_adapter(&client, &cancel, PROJECT, 7)
        .changed_files(&info(), 3)
        .expect("files");
    assert_eq!((list.files.len(), list.more), (3, true));
    // A limit that equals the length of the list does not.
    let list = new_adapter(&client, &cancel, PROJECT, 7)
        .changed_files(&info(), 21)
        .expect("files");
    assert_eq!((list.files.len(), list.more), (21, false));
}

#[test]
fn a_collapsed_or_too_large_file_with_new_modes_is_modified_not_mode_only() {
    let mut collapsed = entry("big.rs", "big.rs", "mode");
    collapsed["collapsed"] = json!(true);
    let mut large = entry("huge.rs", "huge.rs", "mode");
    large["too_large"] = json!(true);
    let mut absent_diff = entry("nodiff.rs", "nodiff.rs", "mode");
    absent_diff.as_object_mut().expect("object").remove("diff");
    let host = TestHost::start(routes(vec![(
        diffs_target(1),
        Answer::json(&json!([
            collapsed,
            large,
            absent_diff,
            entry("m.sh", "m.sh", "mode")
        ])),
    )]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let list = new_adapter(&client, &cancel, PROJECT, 7)
        .changed_files(&info(), 10)
        .expect("files");
    let statuses: Vec<FileStatus> = list.files.iter().map(|file| file.status).collect();
    assert_eq!(
        statuses,
        [
            FileStatus::Modified,
            FileStatus::Modified,
            FileStatus::Modified,
            FileStatus::ModeChanged
        ]
    );
}

#[test]
fn the_page_after_a_full_page_is_read_unless_the_header_says_there_is_none() {
    let cancel = CancelToken::new();
    // No `Link` header: a full page is followed by another, and an empty one
    // ends the list.
    let host = TestHost::start(routes(vec![
        (diffs_target(1), Answer::json(&Value::Array(full_page()))),
        (diffs_target(2), Answer::json(&json!([]))),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let mut plain = new_adapter(&client, &cancel, PROJECT, 7);
    let list = plain.changed_files(&info(), 1_000).expect("files");
    assert_eq!((list.files.len(), list.more), (20, false));
    assert_eq!(plain.requests_sent(), 2);

    // A header without `next` on a full page is the end: one request.
    let host = TestHost::start(routes(vec![(
        diffs_target(1),
        Answer::json(&Value::Array(full_page())).with_header("Link", &link_header(None)),
    )]));
    let client = host.client(ReviewHostKind::GitLab);
    let mut last = new_adapter(&client, &cancel, PROJECT, 7);
    let list = last.changed_files(&info(), 1_000).expect("files");
    assert_eq!((list.files.len(), list.more), (20, false));
    assert_eq!(last.requests_sent(), 1);

    // A header with `next` on a short page is followed, and an empty page ends
    // it whatever its header says.
    let host = TestHost::start(routes(vec![
        (
            diffs_target(1),
            Answer::json(&json!([entry("a", "a", "modified")])).with_header(
                "Link",
                &link_header(Some("https://gitlab.example.com/x?page=2")),
            ),
        ),
        (
            diffs_target(2),
            Answer::json(&json!([])).with_header("Link", &link_header(Some("https://x.example/y"))),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let mut short = new_adapter(&client, &cancel, PROJECT, 7);
    let list = short.changed_files(&info(), 1_000).expect("files");
    assert_eq!((list.files.len(), list.more), (1, false));
    assert_eq!(short.requests_sent(), 2);
}

#[test]
fn a_host_that_always_names_a_next_page_is_read_for_a_bounded_number_of_pages() {
    let host = TestHost::start(|_| {
        Answer::json(&json!([entry("a", "a", "modified")])).with_header(
            "Link",
            &link_header(Some("https://gitlab.example.com/x?page=2")),
        )
    });
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let list = adapter.changed_files(&info(), 1_000).expect("files");
    assert_eq!(list.files.len(), 60);
    assert!(list.more);
    assert_eq!(adapter.requests_sent(), 60);
}

#[test]
fn a_capped_changes_count_makes_the_list_partial() {
    let host = TestHost::start(routes(vec![
        (
            mr_target(),
            Answer::json(&{
                let mut capped = mr_json(json!(10), json!("grp/sub/proj!7"));
                capped["changes_count"] = json!("1000+");
                capped
            }),
        ),
        (
            diffs_target(1),
            Answer::json(&json!([entry("a", "a", "modified")])),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let found = adapter.pull_request().expect("merge request");
    assert_eq!(found.total_files, None);
    let list = adapter.changed_files(&found, 1_000).expect("files");
    assert_eq!((list.files.len(), list.more), (1, true));
}

#[test]
fn a_pagination_link_to_another_origin_is_never_requested() {
    let hostile = "http://evil.example.invalid/steal?page=2&token=1";
    let host = TestHost::start(routes(vec![
        (
            diffs_target(1),
            Answer::json(&Value::Array(full_page()))
                .with_header("Link", &link_header(Some(hostile))),
        ),
        (diffs_target(2), Answer::json(&json!([]))),
        (
            tree_target(&sha(2), ""),
            Answer::json(&json!([item("blob", "a.rs", "100644", 5)]))
                .with_header("Link", &format!("<{hostile}>; rel=\"next\"")),
        ),
        (
            tree_target(&sha(2), "&page=2"),
            Answer::json(&json!([item("blob", "b.rs", "100644", 6)])),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let list = adapter.changed_files(&info(), 1_000).expect("files");
    assert_eq!(list.files.len(), 20);
    // Only the adapter's own requests: the page number, never the link.
    assert_eq!(host.targets(), [diffs_target(1), diffs_target(2)]);

    let listing = adapter.head_tree(&same_project(1, 2), 100).expect("tree");
    // The number `page=2` was read out of the link; its host, path, and other
    // parameters were not.
    assert_eq!(listing.paths, ["a.rs", "b.rs"]);
    assert_eq!(
        host.targets()[2..],
        [tree_target(&sha(2), ""), tree_target(&sha(2), "&page=2")]
    );
    assert_eq!(adapter.requests_sent(), 4);
    assert!(host.heads().iter().all(|head| !head.contains("evil")));
}

#[test]
fn a_changed_file_list_in_the_wrong_shape_is_a_malformed_response() {
    let mut no_flag = entry("a", "a", "modified");
    no_flag.as_object_mut().expect("object").remove("new_file");
    let mut added_without_path = entry("a", "a", "added");
    added_without_path["new_path"] = Value::Null;
    let mut deleted_without_path = entry("a", "a", "deleted");
    deleted_without_path["old_path"] = Value::Null;
    let mut modified_without_old = entry("a", "a", "modified");
    modified_without_old["old_path"] = Value::Null;
    let mut renamed_without_new = entry("a", "b", "renamed");
    renamed_without_new["new_path"] = Value::Null;
    let mut added_and_deleted = entry("a", "a", "added");
    added_and_deleted["deleted_file"] = json!(true);
    let mut added_and_renamed = entry("a", "b", "added");
    added_and_renamed["renamed_file"] = json!(true);
    let cases = [
        json!({"files": []}),
        json!([5]),
        json!([no_flag]),
        json!([added_without_path]),
        json!([deleted_without_path]),
        json!([modified_without_old]),
        json!([renamed_without_new]),
        json!([added_and_deleted]),
        json!([added_and_renamed]),
        json!([{"old_path": 1, "new_path": 2, "new_file": false, "renamed_file": false, "deleted_file": false}]),
    ];
    for body in cases {
        let host = TestHost::start(routes(vec![(diffs_target(1), Answer::json(&body))]));
        let client = host.client(ReviewHostKind::GitLab);
        let cancel = CancelToken::new();
        assert_eq!(
            new_adapter(&client, &cancel, PROJECT, 7)
                .changed_files(&info(), 10)
                .unwrap_err(),
            ReviewError::Malformed,
            "{body}"
        );
    }
}

// ---------------------------------------------------------------------------
// The head tree
// ---------------------------------------------------------------------------

#[test]
fn the_head_tree_lists_files_links_and_submodules_over_keyset_pages() {
    let host = TestHost::start(routes(vec![
        (
            tree_target(&sha(2), ""),
            Answer::json(&json!([
                item("tree", "src", "040000", 1),
                item("blob", "src/a.rs", "100644", 2),
                item("blob", "link", "120000", 3),
                item("commit", "vendor/sub", "160000", 4),
            ]))
            .with_header(
                "Link",
                "<https://gitlab.example.com/api/v4/projects/10/repository/tree?pagination=keyset&page_token=abc123_-Z>; rel=\"next\"",
            ),
        ),
        (
            tree_target(&sha(2), "&page_token=abc123_-Z"),
            Answer::json(&json!([item("blob", "z.rs", "100755", 5)])),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let at = same_project(1, 2);
    let listing = adapter.head_tree(&at, 100).expect("tree");
    assert_eq!(
        listing.paths,
        ["src/a.rs", "link", "vendor/sub", "z.rs"],
        "files, links, and submodules, not directories"
    );
    assert!(listing.complete);
    assert_eq!(
        host.targets(),
        [
            tree_target(&sha(2), ""),
            tree_target(&sha(2), "&page_token=abc123_-Z")
        ]
    );
    // What the tree showed decides what a version is: a submodule's commit is
    // the entry's object name, and costs no request.
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "vendor/sub")
            .unwrap(),
        Fetched::Submodule(sha(4))
    );
    assert_eq!(host.targets().len(), 2);
}

#[test]
fn the_tree_is_read_from_the_source_project() {
    let fork = "fork-owner%2Fproj";
    let host = TestHost::start(routes(vec![(
        format!(
            "/projects/{fork}/repository/tree?recursive=true&ref={}&per_page=100&pagination=keyset",
            sha(2)
        ),
        Answer::json(&json!([item("blob", "a.rs", "100644", 5)])),
    )]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let listing = new_adapter(&client, &cancel, PROJECT, 7)
        .head_tree(&commits(1, 2), 100)
        .expect("tree");
    assert_eq!(listing.paths, ["a.rs"]);
}

#[test]
fn a_link_in_the_tree_is_read_through_the_raw_endpoint_and_kept_as_a_link() {
    let host = TestHost::start(routes(vec![
        (
            tree_target(&sha(2), ""),
            Answer::json(&json!([
                item("blob", "link", "120000", 3),
                item("blob", "big_link", "120000", 4),
                item("blob", "plain", "100644", 5),
            ])),
        ),
        (
            raw_target(ENCODED, "link", &sha(2)),
            Answer::bytes(b"src/a.rs"),
        ),
        (
            raw_target(ENCODED, "big_link", &sha(2)),
            Answer::bytes(&vec![b'a'; 5000]),
        ),
        (
            raw_target(ENCODED, "plain", &sha(2)),
            Answer::bytes(b"text\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let at = same_project(1, 2);
    adapter.head_tree(&at, 100).expect("tree");
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "link").unwrap(),
        Fetched::Link("src/a.rs".to_owned())
    );
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "big_link").unwrap(),
        Fetched::TooLarge
    );
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "plain").unwrap(),
        Fetched::Bytes(b"text\n".to_vec())
    );
}

#[test]
fn a_tree_cut_by_the_limit_or_without_a_way_to_continue_is_incomplete() {
    let cancel = CancelToken::new();
    let at = same_project(1, 2);
    let page = json!([
        item("blob", "a", "100644", 5),
        item("blob", "b", "100644", 6),
        item("blob", "c", "100644", 7)
    ]);
    let host = TestHost::start(routes(vec![(
        tree_target(&sha(2), ""),
        Answer::json(&page),
    )]));
    let client = host.client(ReviewHostKind::GitLab);
    // A limit below the entries cuts the listing.
    let cut = new_adapter(&client, &cancel, PROJECT, 7)
        .head_tree(&at, 2)
        .expect("tree");
    assert_eq!((cut.paths.len(), cut.complete), (2, false));
    // A limit that equals the entries does not.
    let exact = new_adapter(&client, &cancel, PROJECT, 7)
        .head_tree(&at, 3)
        .expect("tree");
    assert_eq!((exact.paths.len(), exact.complete), (3, true));
    // A short page without a header is the end.
    let short = new_adapter(&client, &cancel, PROJECT, 7)
        .head_tree(&at, 100)
        .expect("tree");
    assert!(short.complete);

    // A full page without a header may have lost it to the client's limit on
    // header size: there is nothing to continue with.
    let full: Vec<Value> = (0..100)
        .map(|n| item("blob", &format!("f{n}"), "100644", 5))
        .collect();
    let host = TestHost::start(routes(vec![(
        tree_target(&sha(2), ""),
        Answer::json(&Value::Array(full)),
    )]));
    let client = host.client(ReviewHostKind::GitLab);
    let mut stuck = new_adapter(&client, &cancel, PROJECT, 7);
    let listing = stuck.head_tree(&at, 1_000).expect("tree");
    assert_eq!((listing.paths.len(), listing.complete), (100, false));
    assert_eq!(stuck.requests_sent(), 1);

    // A link whose token is not plain ends the listing and is not requested.
    for next in [
        "https://gitlab.example.com/x?page_token=a%2Fb",
        "https://gitlab.example.com/x?page_token=../x",
        "https://gitlab.example.com/x?page_token=",
        "https://gitlab.example.com/x?other=1",
        "https://gitlab.example.com/x?page=0",
        "https://gitlab.example.com/x",
    ] {
        let host = TestHost::start(routes(vec![(
            tree_target(&sha(2), ""),
            Answer::json(&json!([item("blob", "a", "100644", 5)]))
                .with_header("Link", &format!("<{next}>; rel=\"next\"")),
        )]));
        let client = host.client(ReviewHostKind::GitLab);
        let listing = new_adapter(&client, &cancel, PROJECT, 7)
            .head_tree(&at, 100)
            .expect("tree");
        assert_eq!(
            (listing.paths.len(), listing.complete),
            (1, false),
            "{next}"
        );
        assert_eq!(host.targets().len(), 1, "{next}");
    }
}

#[test]
fn a_tree_that_repeats_its_cursor_or_never_ends_is_read_a_bounded_number_of_times() {
    let cancel = CancelToken::new();
    let at = same_project(1, 2);
    let host = TestHost::start(|_| {
        Answer::json(&json!([item("blob", "a", "100644", 5)])).with_header(
            "Link",
            "<https://gitlab.example.com/x?page_token=same>; rel=\"next\"",
        )
    });
    let client = host.client(ReviewHostKind::GitLab);
    let mut repeating = new_adapter(&client, &cancel, PROJECT, 7);
    let listing = repeating.head_tree(&at, 100).expect("tree");
    assert!(!listing.complete);
    assert_eq!(repeating.requests_sent(), 2, "the same token twice");

    let host = TestHost::start(|target| {
        let number = target
            .split("page_token=t")
            .nth(1)
            .and_then(|rest| rest.parse::<u32>().ok())
            .unwrap_or(0);
        Answer::json(&json!([item("blob", &format!("f{number}"), "100644", 5)])).with_header(
            "Link",
            &format!(
                "<https://gitlab.example.com/x?page_token=t{}>; rel=\"next\"",
                number + 1
            ),
        )
    });
    let client = host.client(ReviewHostKind::GitLab);
    let mut endless = new_adapter(&client, &cancel, PROJECT, 7);
    let listing = endless.head_tree(&at, 100_000).expect("tree");
    assert_eq!((listing.paths.len(), listing.complete), (250, false));
    assert_eq!(endless.requests_sent(), 250);
}

#[test]
fn a_host_without_keyset_pages_is_followed_by_page_number() {
    let host = TestHost::start(routes(vec![
        (
            tree_target(&sha(2), ""),
            Answer::json(&json!([item("blob", "a", "100644", 5)])).with_header(
                "Link",
                "<https://gitlab.example.com/api/v4/x?id=10&page=2&per_page=100&recursive=true>; rel=\"next\"",
            ),
        ),
        (
            tree_target(&sha(2), "&page=2"),
            Answer::json(&json!([item("blob", "b", "100644", 6)])).with_header(
                "Link",
                "<https://gitlab.example.com/api/v4/x?page=1>; rel=\"prev\", <https://gitlab.example.com/api/v4/x?page=1>; rel=\"first\"",
            ),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let listing = new_adapter(&client, &cancel, PROJECT, 7)
        .head_tree(&same_project(1, 2), 100)
        .expect("tree");
    assert_eq!(listing.paths, ["a", "b"]);
    assert!(listing.complete);
}

#[test]
fn a_tree_in_the_wrong_shape_is_a_malformed_response() {
    let mut no_path = item("blob", "a", "100644", 5);
    no_path.as_object_mut().expect("object").remove("path");
    let cases = [
        json!({"tree": []}),
        json!([no_path]),
        // A submodule entry whose object name is not a commit.
        json!([{"id": "../x", "name": "s", "type": "commit", "path": "s", "mode": "160000"}]),
    ];
    for body in cases {
        let host = TestHost::start(routes(vec![(
            tree_target(&sha(2), ""),
            Answer::json(&body),
        )]));
        let client = host.client(ReviewHostKind::GitLab);
        let cancel = CancelToken::new();
        assert_eq!(
            new_adapter(&client, &cancel, PROJECT, 7)
                .head_tree(&same_project(1, 2), 100)
                .unwrap_err(),
            ReviewError::Malformed,
            "{body}"
        );
    }
}

// ---------------------------------------------------------------------------
// One version of one file
// ---------------------------------------------------------------------------

#[test]
fn a_version_is_read_from_the_side_s_project_and_commit_with_the_path_as_one_segment() {
    let host = TestHost::start(routes(vec![
        (
            raw_target(ENCODED, "src%2Flib.rs", &sha(1)),
            Answer::bytes(b"base\n"),
        ),
        (
            raw_target("fork-owner%2Fproj", "src%2Flib.rs", &sha(2)),
            Answer::bytes(b"head\n"),
        ),
        (
            raw_target(ENCODED, "dir%2Fa%20b%23c%25d%3F.txt", &sha(1)),
            Answer::bytes(b"odd\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let at = commits(1, 2);
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Base, "src/lib.rs")
            .unwrap(),
        Fetched::Bytes(b"base\n".to_vec())
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "src/lib.rs")
            .unwrap(),
        Fetched::Bytes(b"head\n".to_vec())
    );
    // A name the host could read as a query or a fragment is escaped.
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Base, "dir/a b#c%d?.txt")
            .unwrap(),
        Fetched::Bytes(b"odd\n".to_vec())
    );
    assert_eq!(
        adapter.fetch_version(&at, Side::Base, "a.rs").unwrap_err(),
        ReviewError::Status(404)
    );
    let targets = host.targets();
    assert_eq!(targets.len(), 4);
    // `projects`, the project, `repository`, `files`, the file, `raw`.
    assert!(
        targets
            .iter()
            .all(|target| target.matches('/').count() == 6),
        "{targets:?}"
    );
}

#[test]
fn a_missing_file_is_a_404_and_a_large_file_is_too_large() {
    let one_mib = 1024 * 1024;
    let host = TestHost::start(routes(vec![
        (
            raw_target(ENCODED, "exact", &sha(2)),
            Answer::bytes(&vec![b'a'; one_mib]),
        ),
        (
            raw_target(ENCODED, "over", &sha(2)),
            Answer::bytes(&vec![b'a'; one_mib + 1]),
        ),
        (raw_target(ENCODED, "empty", &sha(2)), Answer::bytes(b"")),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let at = same_project(1, 2);
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "missing")
            .unwrap_err(),
        ReviewError::Status(404)
    );
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "over").unwrap(),
        Fetched::TooLarge
    );
    match adapter.fetch_version(&at, Side::Head, "exact").unwrap() {
        Fetched::Bytes(bytes) => assert_eq!(bytes.len(), one_mib),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "empty").unwrap(),
        Fetched::Bytes(Vec::new())
    );
}

#[test]
fn a_commit_or_project_the_adapter_would_not_send_is_refused_before_a_request() {
    let host = TestHost::start(|_| Answer::bytes(b"x"));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    let bad_commit = Commits {
        head_commit: "../../x".to_owned(),
        ..commits(1, 2)
    };
    let bad_project = Commits {
        source_repository: "../x".to_owned(),
        ..commits(1, 2)
    };
    for at in [&bad_commit, &bad_project] {
        assert_eq!(
            adapter.fetch_version(at, Side::Head, "a").unwrap_err(),
            ReviewError::Malformed
        );
        assert_eq!(
            adapter.head_tree(at, 10).unwrap_err(),
            ReviewError::Malformed
        );
    }
    assert!(host.targets().is_empty());
    // A dot segment is no path and is refused by the request builder.
    assert!(matches!(
        adapter
            .fetch_version(&commits(1, 2), Side::Base, "..")
            .unwrap_err(),
        ReviewError::Host(_)
    ));
    assert!(host.targets().is_empty());
}

#[test]
fn links_and_submodules_the_diffs_name_are_kept_apart_from_files() {
    let mut sub = entry("vendor/sub", "vendor/sub", "modified");
    sub["a_mode"] = json!("160000");
    sub["b_mode"] = json!("160000");
    sub["diff"] = json!(format!(
        "@@ -1 +1 @@\n-Subproject commit {}\n+Subproject commit {}\n",
        sha(7),
        sha(8)
    ));
    let mut collapsed_sub = entry("vendor/other", "vendor/other", "modified");
    collapsed_sub["a_mode"] = json!("160000");
    collapsed_sub["b_mode"] = json!("160000");
    collapsed_sub["diff"] = json!("");
    collapsed_sub["collapsed"] = json!(true);
    let mut link = entry("ln", "ln", "modified");
    link["b_mode"] = json!("120000");
    let host = TestHost::start(routes(vec![
        (
            diffs_target(1),
            Answer::json(&json!([sub, collapsed_sub, link])),
        ),
        (raw_target(ENCODED, "ln", &sha(2)), Answer::bytes(b"target")),
        (
            raw_target(ENCODED, "ln", &sha(1)),
            Answer::bytes(b"plain text\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let mut adapter = new_adapter(&client, &cancel, PROJECT, 7);
    adapter.changed_files(&info(), 10).expect("files");
    let at = same_project(1, 2);
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Base, "vendor/sub")
            .unwrap(),
        Fetched::Submodule(sha(7))
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "vendor/sub")
            .unwrap(),
        Fetched::Submodule(sha(8))
    );
    // The host gave no commit: the entry is still a submodule.
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "vendor/other")
            .unwrap(),
        Fetched::Submodule(String::new())
    );
    assert_eq!(host.targets().len(), 1, "only the diffs were requested");
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "ln").unwrap(),
        Fetched::Link("target".to_owned())
    );
    // The same path at the base commit was a file.
    assert_eq!(
        adapter.fetch_version(&at, Side::Base, "ln").unwrap(),
        Fetched::Bytes(b"plain text\n".to_vec())
    );
}

#[test]
fn a_version_that_was_not_listed_is_read_as_bytes_without_a_kind_lookup() {
    // An on-demand fetch has no diff or tree in hand and cannot tell a link
    // from a file: it reads the bytes the raw endpoint gives.
    let host = TestHost::start(routes(vec![(
        raw_target(ENCODED, "ln", &sha(2)),
        Answer::bytes(b"target"),
    )]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    assert_eq!(
        new_adapter(&client, &cancel, PROJECT, 7)
            .fetch_version(&same_project(1, 2), Side::Head, "ln")
            .unwrap(),
        Fetched::Bytes(b"target".to_vec())
    );
    assert_eq!(host.targets().len(), 1);
}

// ---------------------------------------------------------------------------
// Pacing
// ---------------------------------------------------------------------------

#[test]
fn a_rate_limit_is_retried_after_the_wait_the_host_asked_for_and_other_statuses_are_not() {
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&seen);
    let host = TestHost::start(move |_| {
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            Answer::status(429)
                .with_header("Retry-After", "0")
                .with_header("RateLimit-Remaining", "0")
                .with_header("RateLimit-Reset", "1")
        } else {
            Answer::bytes(b"ok\n")
        }
    });
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let http = HostHttp::new(&client, &cancel, 10)
        .with_waits(Duration::from_millis(1), Duration::from_millis(500));
    let mut adapter = GitLabAdapter::new(http, PROJECT, 7);
    assert_eq!(
        adapter
            .fetch_version(&same_project(1, 2), Side::Head, "a")
            .unwrap(),
        Fetched::Bytes(b"ok\n".to_vec())
    );
    assert_eq!(adapter.requests_sent(), 2, "a retry counts as a request");

    // 408 and 409, which GitLab documents for a merge request, are failures.
    for (status, code) in [
        (408, "review_host_status"),
        (409, "review_host_status"),
        (401, "review_host_unauthorized"),
        (404, "review_host_not_found"),
    ] {
        let host = TestHost::start(move |_| Answer::status(status));
        let client = host.client(ReviewHostKind::GitLab);
        let mut once = GitLabAdapter::new(HostHttp::new(&client, &cancel, 10), PROJECT, 7);
        assert_eq!(once.pull_request().unwrap_err().code(), code);
        assert_eq!(host.targets().len(), 1);
    }
}

// ---------------------------------------------------------------------------
// The helpers
// ---------------------------------------------------------------------------

#[test]
fn a_project_path_has_two_to_twenty_plain_segments() {
    assert!(valid_project_path("a/b"));
    assert!(valid_project_path("group/sub.group/my-proj_1.x"));
    assert!(valid_project_path(&["a"; 20].join("/")));
    assert!(!valid_project_path(&["a"; 21].join("/")));
    for bad in [
        "", "a", "/a", "a/", "a//b", "a/./b", "a/../b", "a/b c", "a/b%2Fc", "a\\b", "a/b\n", "a/é",
        "a/b?x",
    ] {
        assert!(!valid_project_path(bad), "{bad:?}");
    }
    assert!(!valid_project_path(&format!("a/{}", "b".repeat(256))));
    assert!(valid_project_path(&format!("a/{}", "b".repeat(255))));
}

#[test]
fn a_link_header_is_read_for_its_next_entry_only() {
    assert_eq!(
        next_link("<https://h/a?page=3>; rel=\"next\", <https://h/a?page=1>; rel=\"first\""),
        Some("https://h/a?page=3")
    );
    assert_eq!(
        next_link("<https://h/a?page=1>; rel=\"prev\", <https://h/a?page=9>; rel=\"NEXT\""),
        Some("https://h/a?page=9")
    );
    assert_eq!(
        next_link("<https://h/a?page=2>; rel=next"),
        Some("https://h/a?page=2")
    );
    assert_eq!(
        next_link("<https://h/a?page=2>; title=\"x\"; rel=\"last next\""),
        Some("https://h/a?page=2")
    );
    assert_eq!(
        next_link("<https://h/a?page=1>; rel=\"prev\", <https://h/a?page=1>; rel=\"first\""),
        None
    );
    // A `next` inside another entry's URL is no relation.
    assert_eq!(
        next_link("<https://h/a?x=rel=\"next\">; rel=\"last\""),
        None
    );
    for odd in [
        "",
        "no links",
        "<unterminated; rel=\"next\"",
        ">; rel=\"next\"",
    ] {
        assert_eq!(next_link(odd), None, "{odd:?}");
    }
}

#[test]
fn a_cursor_is_a_plain_token_or_a_page_number() {
    assert_eq!(
        cursor_of("https://h/a?x=1&page_token=abc-_9Z&page=4#frag"),
        Some(Cursor::Token("abc-_9Z".to_owned()))
    );
    assert_eq!(
        cursor_of("https://h/a?per_page=100&page=12"),
        Some(Cursor::Page(12))
    );
    assert_eq!(
        cursor_of("https://h/a?page=2#page_token=zz"),
        Some(Cursor::Page(2))
    );
    assert!(cursor_of(&format!("https://h/a?page_token={}", "a".repeat(128))).is_some());
    for bad in [
        "https://h/a",
        "https://h/a?page_token=",
        "https://h/a?page_token=a.b",
        "https://h/a?page_token=a%2Fb",
        "https://h/a?page_token=a b",
        // A token that is not plain is no cursor, though the number is.
        "https://h/a?page_token=a.b&page=3",
        "https://h/a?page=0",
        "https://h/a?page=1234567",
        "https://h/a?page=-1",
        "https://h/a?page=x",
    ] {
        assert_eq!(cursor_of(bad), None, "{bad}");
    }
    assert_eq!(
        cursor_of(&format!("https://h/a?page_token={}", "a".repeat(129))),
        None
    );
}

#[test]
fn a_submodule_commit_comes_from_the_matching_line_and_must_be_a_commit() {
    let diff = format!(
        "@@ -1 +1 @@\n-Subproject commit {}\n+Subproject commit {}\n",
        sha(1),
        sha(2)
    );
    assert_eq!(subproject_commit(&diff, '-'), Some(sha(1)));
    assert_eq!(subproject_commit(&diff, '+'), Some(sha(2)));
    assert_eq!(
        subproject_commit("+Subproject commit not-a-commit\n", '+'),
        None
    );
    assert_eq!(subproject_commit("", '+'), None);
    assert_eq!(
        subproject_commit(&format!(" Subproject commit {}", sha(1)), '+'),
        None
    );
}

// ---------------------------------------------------------------------------
// The wiring
// ---------------------------------------------------------------------------

#[test]
fn the_gitlab_kinds_have_an_adapter_for_a_gitlab_address_only() {
    let address = PullRequestRef::GitLab {
        project_path: PROJECT.to_owned(),
        iid: 7,
    };
    let github = PullRequestRef::GitHub {
        owner: "o".to_owned(),
        repo: "r".to_owned(),
        number: 7,
    };
    for kind in [ReviewHostKind::GitLab, ReviewHostKind::GitLabSelfManaged] {
        assert!(supports(kind, &address).is_ok());
        assert_eq!(
            supports(kind, &github).unwrap_err().code(),
            "review_host_kind_unsupported"
        );
    }
    assert!(supports(ReviewHostKind::GitHub, &address).is_err());

    let host = TestHost::start(routes(vec![(
        mr_target(),
        Answer::json(&mr_json(json!(10), json!("grp/sub/proj!7"))),
    )]));
    let cancel = CancelToken::new();
    for kind in [ReviewHostKind::GitLab, ReviewHostKind::GitLabSelfManaged] {
        let client = host.client(kind);
        let mut adapter = adapter_for(
            kind,
            HostHttp::new(&client, &cancel, 10),
            &address,
            Lookup::Contents,
        )
        .expect("adapter");
        assert_eq!(
            adapter.pull_request().expect("merge request").head_commit,
            sha(2)
        );
    }
    let client = host.client(ReviewHostKind::GitLab);
    assert!(
        adapter_for(
            ReviewHostKind::GitLab,
            HostHttp::new(&client, &cancel, 10),
            &github,
            Lookup::Tree,
        )
        .is_err()
    );
}

#[test]
fn the_repository_a_manifest_records_gives_the_address_back() {
    for kind in [ReviewHostKind::GitLab, ReviewHostKind::GitLabSelfManaged] {
        assert_eq!(
            pull_request_of(kind, PROJECT, 7).expect("address"),
            PullRequestRef::GitLab {
                project_path: PROJECT.to_owned(),
                iid: 7
            }
        );
        assert_eq!(
            pull_request_of(kind, "single", 7).unwrap_err(),
            ReviewError::Malformed
        );
        assert_eq!(
            pull_request_of(kind, "a/../b", 7).unwrap_err(),
            ReviewError::Malformed
        );
    }
}

// ---------------------------------------------------------------------------
// A whole fetch
// ---------------------------------------------------------------------------

#[test]
fn a_fetch_through_the_gitlab_adapter_records_the_diff_refs_and_the_reported_paths() {
    let project = PROJECT;
    let encoded = "grp%2Fsub%2Fproj";
    let mut merge_request = mr_json(json!(10), json!("grp/sub/proj!7"));
    merge_request["changes_count"] = json!("5");
    let host = TestHost::start(routes(vec![
        (
            format!("/projects/{encoded}/merge_requests/7"),
            Answer::json(&merge_request),
        ),
        (
            format!("/projects/{encoded}/merge_requests/7/diffs?per_page=20&page=1"),
            Answer::json(&json!([
                entry("src/lib.rs", "src/lib.rs", "modified"),
                entry("new.txt", "new.txt", "added"),
                entry("old.txt", "old.txt", "deleted"),
                entry("orig.rs", "moved.rs", "renamed"),
                entry("run.sh", "run.sh", "mode"),
            ])),
        ),
        (
            format!(
                "/projects/{encoded}/repository/tree?recursive=true&ref={}&per_page=100&pagination=keyset",
                sha(2)
            ),
            Answer::json(&json!([
                item("tree", "src", "040000", 1),
                item("blob", "src/lib.rs", "100644", 0x12),
                item("blob", "new.txt", "100644", 0x13),
                item("blob", "moved.rs", "100644", 0x15),
                item("blob", "run.sh", "100755", 0x16),
            ])),
        ),
        (
            raw_target(encoded, "src%2Flib.rs", &sha(1)),
            Answer::bytes(b"a\nb\n"),
        ),
        (
            raw_target(encoded, "src%2Flib.rs", &sha(2)),
            Answer::bytes(b"a\nc\n"),
        ),
        (
            raw_target(encoded, "new.txt", &sha(2)),
            Answer::bytes(b"new\n"),
        ),
        (
            raw_target(encoded, "old.txt", &sha(1)),
            Answer::bytes(b"old\n"),
        ),
        (
            raw_target(encoded, "orig.rs", &sha(1)),
            Answer::bytes(b"x\n"),
        ),
        (
            raw_target(encoded, "moved.rs", &sha(2)),
            Answer::bytes(b"x\n"),
        ),
        (
            raw_target(encoded, "run.sh", &sha(1)),
            Answer::bytes(b"echo\n"),
        ),
        (
            raw_target(encoded, "run.sh", &sha(2)),
            Answer::bytes(b"echo\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitLab);
    let cancel = CancelToken::new();
    let data = tempfile::tempdir().expect("data");
    let id = Uuid::new_v4();
    let (mut folder, path) =
        ReviewFolder::create(&data.path().join("reviews-v1"), id).expect("folder");
    let mut adapter = adapter_for(
        ReviewHostKind::GitLab,
        HostHttp::new(&client, &cancel, 6_000),
        &PullRequestRef::GitLab {
            project_path: project.to_owned(),
            iid: 7,
        },
        Lookup::Tree,
    )
    .expect("adapter");
    let progress = FetchProgress::default();
    let output = fetch_review(
        adapter.as_mut(),
        &mut folder,
        host_ref(
            Uuid::new_v4(),
            "work",
            ReviewHostKind::GitLab,
            "https://gitlab.com/api/v4",
        ),
        id,
        7,
        &progress,
        &cancel,
    )
    .expect("fetch");
    let manifest = &output.manifest;
    assert_eq!(manifest.target_repository, project);
    assert_eq!(manifest.source_repository, project);
    assert_eq!(manifest.base_commit, sha(1));
    assert_eq!(manifest.head_commit, sha(2));
    assert_eq!(manifest.total_files, Some(5));
    assert!(!manifest.partial);
    assert_eq!(
        manifest.diff_refs,
        Some(DiffRefs {
            base_sha: sha(1),
            start_sha: sha(3),
            head_sha: sha(2)
        })
    );
    assert!(manifest.tree.complete);
    assert_eq!(manifest.tree.entries, 4);

    let pair = |old: &str, new: &str| {
        Some(ReportedPaths {
            old_path: Some(old.to_owned()),
            new_path: Some(new.to_owned()),
        })
    };
    let statuses: Vec<FileStatus> = manifest.files.iter().map(|file| file.status).collect();
    assert_eq!(
        statuses,
        [
            FileStatus::Modified,
            FileStatus::Added,
            FileStatus::Removed,
            FileStatus::Renamed,
            FileStatus::ModeChanged
        ]
    );
    // The added file has no old path and the deleted file no new path, and the
    // pair GitLab sent is kept for each.
    assert_eq!(manifest.files[1].old_path, None);
    assert_eq!(manifest.files[1].reported, pair("new.txt", "new.txt"));
    assert_eq!(manifest.files[2].new_path, None);
    assert_eq!(manifest.files[2].reported, pair("old.txt", "old.txt"));
    assert_eq!(manifest.files[3].reported, pair("orig.rs", "moved.rs"));
    assert_eq!(manifest.files[0].reported, pair("src/lib.rs", "src/lib.rs"));
    for file in &manifest.files {
        assert_eq!(file.incomplete_outcome(), None, "{file:?}");
    }
    assert_eq!(
        manifest.files[0].diff.as_ref().map(|diff| diff.outcome),
        Some(Outcome::Stored)
    );
    assert_eq!(
        std::fs::read_to_string(path.join("pr/head/src/lib.rs")).expect("head"),
        "a\nc\n"
    );
    assert_eq!(
        std::fs::read_to_string(path.join("pr/base/orig.rs")).expect("base"),
        "x\n"
    );

    // The manifest on disk carries both.
    let bytes = std::fs::read(path.join("review.json")).expect("manifest");
    assert_eq!(Manifest::from_bytes(&bytes).expect("read"), *manifest);
    let text = String::from_utf8(bytes).expect("utf8");
    assert!(text.contains("\"diff_refs\"") && text.contains("\"reported\""));
    assert!(!text.contains(TOKEN));
    // Every request was a GET to the project's encoded path.
    assert!(
        host.heads()
            .iter()
            .all(|head| head.starts_with("GET /projects/grp%2Fsub%2Fproj/"))
    );
}
