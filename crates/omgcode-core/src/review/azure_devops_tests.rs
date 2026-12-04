//! The Azure DevOps adapter against a loopback host that answers in the shapes
//! Microsoft documents. No real host was contacted.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};
use uuid::Uuid;

use super::adapter::{
    ChangedList, Commits, Fetched, HostHttp, PullRequestInfo, ReviewAdapter, Side, TreeListing,
};
use super::adapters::{UNSUPPORTED_CODE, adapter_for, pull_request_of, supports};
use super::azure_devops::{AzureDevOpsAdapter, valid_repository};
use super::error::ReviewError;
use super::fetch::{FetchProgress, fetch_review};
use super::folder::ReviewFolder;
use super::github::Lookup;
use super::model::{FileStatus, Outcome, host_ref};
use super::test_host::{Answer, TOKEN, TestHost};
use super::url::PullRequestRef;
use crate::review_host::{ReviewHostClient, ReviewHostKind};
use crate::turn::CancelToken;

const API: &str = "api-version=7.1";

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

/// `/<project>/_apis/git/repositories/<repository>`, both already encoded.
fn repository_path(project: &str, repository: &str) -> String {
    format!("/{project}/_apis/git/repositories/{repository}")
}

fn pull_target() -> String {
    format!("{}/pullrequests/7?{API}", repository_path("Proj", "repo"))
}

fn iterations_target() -> String {
    format!(
        "{}/pullRequests/7/iterations?{API}",
        repository_path("Proj", "repo")
    )
}

fn changes_target(iteration: u32, skip: u64) -> String {
    format!(
        "{}/pullRequests/7/iterations/{iteration}/changes?%24top=500&%24skip={skip}&%24compareTo=0&{API}",
        repository_path("Proj", "repo")
    )
}

fn tree_target(repository: &str, commit: &str) -> String {
    format!(
        "{repository}/items?scopePath=%2F&recursionLevel=Full&versionDescriptor.version={commit}&versionDescriptor.versionType=commit&{API}"
    )
}

/// The file request for `encoded_path`, which is already form encoded.
fn file_target(repository: &str, encoded_path: &str, commit: &str) -> String {
    format!(
        "{repository}/items?path=%2F{encoded_path}&versionDescriptor.version={commit}&versionDescriptor.versionType=commit&download=true&{API}"
    )
}

fn pull_json(status: &str, fork: &Value) -> Value {
    json!({
        "pullRequestId": 7, "status": status,
        "title": "Fix the thing", "description": "Details.",
        "createdBy": {"displayName": "Jamal Hartnett", "uniqueName": "jamal@example.com"},
        "repository": {
            "id": "r-id", "name": "repo",
            "project": {"id": "p-id", "name": "Proj"},
            "remoteUrl": "https://evil.example/Proj/_git/repo"
        },
        "forkSource": fork,
        "lastMergeSourceCommit": {"commitId": sha(0x77)},
        "url": "https://evil.example/pr", "_links": {"self": {"href": "https://evil.example/self"}}
    })
}

fn iteration(id: u32, source: u8, common: u8) -> Value {
    json!({
        "id": id,
        "sourceRefCommit": {"commitId": sha(source)},
        "targetRefCommit": {"commitId": sha(0x55)},
        "commonRefCommit": {"commitId": sha(common)},
        "hasMoreCommits": false
    })
}

fn iterations_json(list: &[Value]) -> Value {
    json!({"count": list.len(), "value": list})
}

fn change(kind: &str, path: &str) -> Value {
    json!({
        "changeTrackingId": 1, "changeId": 1,
        "item": {"objectId": sha(1), "path": path, "url": "https://evil.example/item"},
        "changeType": kind
    })
}

fn rename(kind: &str, path: &str, original: &str) -> Value {
    let mut value = change(kind, path);
    value["originalPath"] = json!(original);
    value
}

fn directory(path: &str) -> Value {
    json!({"changeType": "edit", "item": {"path": path, "isFolder": true}})
}

fn page(entries: &[Value], next_skip: u64) -> Value {
    json!({"changeEntries": entries, "nextSkip": next_skip, "nextTop": 0})
}

fn listed(path: &str, kind: &str, object: u8) -> Value {
    let mut value = json!({
        "objectId": sha(object), "gitObjectType": kind, "commitId": sha(2),
        "path": path, "url": "https://evil.example/listed"
    });
    if kind == "tree" {
        value["isFolder"] = json!(true);
    }
    value
}

fn items_json(entries: &[Value]) -> Value {
    json!({"count": entries.len(), "value": entries})
}

fn info(base: u8, head: u8) -> PullRequestInfo {
    PullRequestInfo {
        title: String::new(),
        description: String::new(),
        author: String::new(),
        state: "open".to_owned(),
        target_repository: "Proj/repo".to_owned(),
        source_repository: "Proj/repo".to_owned(),
        base_commit: sha(base),
        head_commit: sha(head),
        total_files: None,
        diff_refs: None,
    }
}

fn commits(base: u8, head: u8) -> Commits {
    Commits {
        target_repository: "Proj/repo".to_owned(),
        source_repository: "Proj/repo".to_owned(),
        base_commit: sha(base),
        head_commit: sha(head),
    }
}

fn adapter_on<'a>(client: &'a ReviewHostClient, cancel: &'a CancelToken) -> AzureDevOpsAdapter<'a> {
    AzureDevOpsAdapter::new(HostHttp::new(client, cancel, 100), "Proj", "repo", 7)
}

/// The routes of a pull request whose latest iteration is 1, with `changes`
/// as the answer to its first change page.
fn pull_routes(changes: &Value) -> Vec<(String, Answer)> {
    vec![
        (
            pull_target(),
            Answer::json(&pull_json("active", &Value::Null)),
        ),
        (
            iterations_target(),
            Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
        ),
        (changes_target(1, 0), Answer::json(changes)),
    ]
}

/// Read the pull request and its first `limit` changed files from a host that
/// answers `changes` as the first page.
fn changed_from(changes: &Value, limit: usize) -> Result<ChangedList, ReviewError> {
    let host = TestHost::start(routes(pull_routes(changes)));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let info = adapter.pull_request()?;
    adapter.changed_files(&info, limit)
}

fn tree_from(entries: &[Value], limit: usize) -> Result<TreeListing, ReviewError> {
    let host = TestHost::start(routes(vec![(
        tree_target(&repository_path("Proj", "repo"), &sha(2)),
        Answer::json(&items_json(entries)),
    )]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    adapter_on(&client, &cancel).head_tree(&commits(1, 2), limit)
}

#[test]
fn the_pull_request_is_read_with_its_latest_iteration() {
    let host = TestHost::start(routes(vec![
        (
            pull_target(),
            Answer::json(&pull_json("active", &Value::Null)),
        ),
        (
            iterations_target(),
            // The newest iteration is neither first nor last in the list.
            Answer::json(&iterations_json(&[
                iteration(1, 0x11, 0x12),
                iteration(3, 2, 9),
                iteration(2, 0x13, 0x14),
            ])),
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let info = adapter.pull_request().expect("pull request");
    assert_eq!(info.title, "Fix the thing");
    assert_eq!(info.description, "Details.");
    assert_eq!(info.author, "Jamal Hartnett");
    assert_eq!(info.state, "open");
    assert_eq!(info.target_repository, "Proj/repo");
    assert_eq!(info.source_repository, "Proj/repo");
    assert_eq!(info.base_commit, sha(9), "the iteration's common commit");
    assert_eq!(info.head_commit, sha(2), "the iteration's source commit");
    assert_eq!(info.total_files, None, "the host reports no count");
    assert!(info.diff_refs.is_none());
    assert_eq!(adapter.requests_sent(), 2);
    assert_eq!(host.targets(), [pull_target(), iterations_target()]);
}

#[test]
fn the_author_falls_back_to_the_unique_name_and_a_missing_one_is_empty() {
    for (created_by, expected) in [
        (
            json!({"uniqueName": "jamal@example.com"}),
            "jamal@example.com",
        ),
        (
            json!({"displayName": "", "uniqueName": "jamal@example.com"}),
            "jamal@example.com",
        ),
        (json!({}), ""),
        (Value::Null, ""),
    ] {
        let mut pull = pull_json("active", &Value::Null);
        pull["createdBy"] = created_by;
        let host = TestHost::start(routes(vec![
            (pull_target(), Answer::json(&pull)),
            (
                iterations_target(),
                Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
            ),
        ]));
        let client = host.client(ReviewHostKind::AzureDevOps);
        let cancel = CancelToken::new();
        let info = adapter_on(&client, &cancel).pull_request().expect("pull");
        assert_eq!(info.author, expected);
    }
}

#[test]
fn the_states_map_to_the_shared_words_and_an_unknown_one_is_refused() {
    for (status, state) in [
        ("active", "open"),
        ("abandoned", "closed"),
        ("completed", "merged"),
    ] {
        let host = TestHost::start(routes(vec![
            (
                pull_target(),
                Answer::json(&pull_json(status, &Value::Null)),
            ),
            (
                iterations_target(),
                Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
            ),
        ]));
        let client = host.client(ReviewHostKind::AzureDevOps);
        let cancel = CancelToken::new();
        let info = adapter_on(&client, &cancel).pull_request().expect("pull");
        assert_eq!(info.state, state);
    }
    let host = TestHost::start(routes(vec![(
        pull_target(),
        Answer::json(&pull_json("teleported", &Value::Null)),
    )]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    assert_eq!(
        adapter_on(&client, &cancel).pull_request().unwrap_err(),
        ReviewError::Malformed
    );
}

#[test]
fn a_fork_is_read_from_its_own_repository_and_a_deleted_fork_from_the_target() {
    let fork = json!({
        "name": "refs/heads/feature",
        "repository": {"id": "f-id", "name": "my fork", "project": {"name": "Other Project"}}
    });
    let cases = [
        (fork, Ok("Other Project/my fork")),
        // The host no longer names the fork's repository.
        (
            json!({"name": "refs/heads/feature", "repository": null}),
            Ok("Proj/repo"),
        ),
        (json!({"name": "refs/heads/feature"}), Ok("Proj/repo")),
        // A fork that is named but not by project is not guessed at.
        (
            json!({"repository": {"name": "my fork"}}),
            Err(ReviewError::Malformed),
        ),
        (
            json!({"repository": {"name": "a/b", "project": {"name": "p"}}}),
            Err(ReviewError::Malformed),
        ),
    ];
    for (fork, expected) in cases {
        let host = TestHost::start(routes(vec![
            (pull_target(), Answer::json(&pull_json("active", &fork))),
            (
                iterations_target(),
                Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
            ),
        ]));
        let client = host.client(ReviewHostKind::AzureDevOps);
        let cancel = CancelToken::new();
        let result = adapter_on(&client, &cancel)
            .pull_request()
            .map(|info| info.source_repository);
        assert_eq!(result, expected.map(str::to_owned));
    }
}

#[test]
fn a_host_that_answers_another_repository_or_pull_request_is_refused() {
    let mutate = |change: &dyn Fn(&mut Value)| {
        let mut pull = pull_json("active", &Value::Null);
        change(&mut pull);
        let host = TestHost::start(routes(vec![
            (pull_target(), Answer::json(&pull)),
            (
                iterations_target(),
                Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
            ),
        ]));
        let client = host.client(ReviewHostKind::AzureDevOps);
        let cancel = CancelToken::new();
        adapter_on(&client, &cancel)
            .pull_request()
            .map(|info| info.target_repository)
    };
    assert_eq!(
        mutate(&|pull| pull["repository"]["name"] = json!("other")),
        Err(ReviewError::Malformed)
    );
    assert_eq!(
        mutate(&|pull| pull["repository"]["project"]["name"] = json!("Other")),
        Err(ReviewError::Malformed)
    );
    assert_eq!(
        mutate(&|pull| pull["repository"]["project"] = Value::Null),
        Err(ReviewError::Malformed)
    );
    assert_eq!(
        mutate(&|pull| pull["pullRequestId"] = json!(8)),
        Err(ReviewError::Malformed)
    );
    // Azure DevOps ignores case in names, so the address may differ in it.
    assert_eq!(
        mutate(&|pull| {
            pull["repository"]["name"] = json!("REPO");
            pull["repository"]["project"]["name"] = json!("PROJ");
        }),
        Ok("Proj/repo".to_owned()),
        "the target keeps the address's spelling"
    );
}

#[test]
fn a_bad_iteration_is_a_malformed_response() {
    let bad: Vec<Value> = vec![
        json!({"count": 0, "value": []}),
        // A bare array is not the documented envelope.
        json!([iteration(1, 2, 9)]),
        json!({"value": [{"id": 1, "sourceRefCommit": {"commitId": sha(2)}}]}),
        json!({"value": [{"id": 1, "commonRefCommit": {"commitId": sha(9)}}]}),
        json!({"value": [iteration(0, 2, 9)]}),
        json!({"value": [{
            "id": 1, "sourceRefCommit": {"commitId": "../../x"},
            "commonRefCommit": {"commitId": sha(9)}
        }]}),
        json!({"value": [{
            "id": 1, "sourceRefCommit": {"commitId": sha(0xab).to_uppercase()},
            "commonRefCommit": {"commitId": sha(9)}
        }]}),
        json!({"value": [{
            "id": 1, "sourceRefCommit": {"commitId": "abc123"},
            "commonRefCommit": {"commitId": sha(9)}
        }]}),
    ];
    for iterations in bad {
        let host = TestHost::start(routes(vec![
            (
                pull_target(),
                Answer::json(&pull_json("active", &Value::Null)),
            ),
            (iterations_target(), Answer::json(&iterations)),
        ]));
        let client = host.client(ReviewHostKind::AzureDevOps);
        let cancel = CancelToken::new();
        assert_eq!(
            adapter_on(&client, &cancel).pull_request().unwrap_err(),
            ReviewError::Malformed,
            "{iterations}"
        );
    }
}

#[test]
fn a_wrong_shape_is_a_malformed_response_for_every_resource() {
    let wrong = || json!(["not", "an", "object"]);
    // The pull request.
    let host = TestHost::start(routes(vec![(pull_target(), Answer::json(&wrong()))]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    assert_eq!(
        adapter_on(&client, &cancel).pull_request().unwrap_err(),
        ReviewError::Malformed
    );
    // The change page and the tree.
    assert_eq!(
        changed_from(&json!({"nextSkip": 0}), 10).unwrap_err(),
        ReviewError::Malformed
    );
    assert_eq!(
        changed_from(&wrong(), 10).unwrap_err(),
        ReviewError::Malformed
    );
    let host = TestHost::start(routes(vec![(
        tree_target(&repository_path("Proj", "repo"), &sha(2)),
        Answer::json(&json!({"count": 0})),
    )]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    assert_eq!(
        adapter_on(&client, &cancel)
            .head_tree(&commits(1, 2), 10)
            .unwrap_err(),
        ReviewError::Malformed
    );
    // Not JSON at all.
    let host = TestHost::start(routes(vec![(
        pull_target(),
        Answer::bytes(b"<html>sign in</html>"),
    )]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    assert_eq!(
        adapter_on(&client, &cancel).pull_request().unwrap_err(),
        ReviewError::Malformed
    );
}

#[test]
fn a_byte_order_mark_before_the_json_is_ignored() {
    let mut body = b"\xEF\xBB\xBF".to_vec();
    body.extend_from_slice(
        &serde_json::to_vec(&iterations_json(&[iteration(1, 2, 9)])).expect("json"),
    );
    let host = TestHost::start(routes(vec![
        (
            pull_target(),
            Answer::json(&pull_json("active", &Value::Null)),
        ),
        (
            iterations_target(),
            Answer {
                status: 200,
                headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
                body,
            },
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let info = adapter_on(&client, &cancel).pull_request().expect("pull");
    assert_eq!(info.head_commit, sha(2));
}

#[test]
fn change_types_map_to_statuses_and_paths_lose_only_their_leading_slash() {
    let mut commit_change = change("edit", "/vendor/sub");
    commit_change["item"]["gitObjectType"] = json!("commit");
    let mut tree_change = change("add", "/a-folder");
    tree_change["item"]["gitObjectType"] = json!("tree");
    let entries = [
        change("add", "/added.rs"),
        change("add, edit, encoding", "/new dir/a b.rs"),
        change("edit", "/src/lib.rs"),
        change("Edit, Encoding", "/src/other.rs"),
        change("delete", "/gone.rs"),
        rename("rename", "/new_name.rs", "/old_name.rs"),
        rename("edit, rename", "/dir/moved.rs", "/dir2/moved.rs"),
        rename("targetRename", "/target.rs", "/source.rs"),
        change("undelete", "/back.rs"),
        // The old path of a rename has no entry of its own in the list.
        change("delete, sourceRename", "/old_name.rs"),
        directory("/src"),
        tree_change,
        // `originalPath` that names the same path is no rename.
        rename("rename", "/same.rs", "/same.rs"),
        commit_change,
        change("add", "//double.rs"),
    ];
    let list = changed_from(&page(&entries, 0), 100).expect("files");
    assert!(!list.more);
    let rows: Vec<(FileStatus, Option<&str>, Option<&str>)> = list
        .files
        .iter()
        .map(|file| {
            (
                file.status,
                file.old_path.as_deref(),
                file.new_path.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (FileStatus::Added, None, Some("added.rs")),
            (FileStatus::Added, None, Some("new dir/a b.rs")),
            (FileStatus::Modified, Some("src/lib.rs"), Some("src/lib.rs")),
            (
                FileStatus::Modified,
                Some("src/other.rs"),
                Some("src/other.rs")
            ),
            (FileStatus::Removed, Some("gone.rs"), None),
            (
                FileStatus::Renamed,
                Some("old_name.rs"),
                Some("new_name.rs")
            ),
            (
                FileStatus::Renamed,
                Some("dir2/moved.rs"),
                Some("dir/moved.rs")
            ),
            (FileStatus::Renamed, Some("source.rs"), Some("target.rs")),
            (FileStatus::Added, None, Some("back.rs")),
            (FileStatus::Modified, Some("same.rs"), Some("same.rs")),
            (FileStatus::Modified, Some("vendor/sub"), Some("vendor/sub")),
            // The host's own text after the one slash, for core to judge.
            (FileStatus::Added, None, Some("/double.rs")),
        ]
    );
    assert!(list.files.iter().all(|file| file.reported.is_none()));
}

#[test]
fn a_change_the_documentation_does_not_explain_is_a_malformed_response() {
    let mut no_item = change("edit", "/a");
    no_item.as_object_mut().expect("object").remove("item");
    let cases = [
        change("teleport", "/a"),
        change("edit, teleport", "/a"),
        change("none", "/a"),
        change("branch", "/a"),
        change("encoding", "/a"),
        change("", "/a"),
        change(&"edit, ".repeat(100), "/a"),
        // A rename needs the path it came from.
        change("rename", "/a"),
        rename("rename", "/a", "no-slash"),
        // Combinations that contradict themselves.
        rename("rename, delete", "/a", "/b"),
        rename("add, rename", "/a", "/b"),
        change("delete, add", "/a"),
        change("delete, undelete", "/a"),
        // Paths that are not rooted, or are the root.
        change("edit", "no-slash.rs"),
        change("edit", "/"),
        change("edit", ""),
        no_item,
    ];
    for entry in cases {
        assert_eq!(
            changed_from(&page(std::slice::from_ref(&entry), 0), 10).unwrap_err(),
            ReviewError::Malformed,
            "{entry}"
        );
    }
}

#[test]
fn changed_files_page_by_the_hosts_next_position_and_stop_at_the_limit() {
    let first = [
        change("edit", "/a.rs"),
        change("edit", "/b.rs"),
        directory("/d"),
    ];
    let second = [change("add", "/c.rs"), directory("/e")];
    let third = [directory("/f")];
    let host = TestHost::start(routes(vec![
        (
            pull_target(),
            Answer::json(&pull_json("active", &Value::Null)),
        ),
        (
            iterations_target(),
            Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
        ),
        // The skip counts entries, folders included, as the host numbers them.
        (changes_target(1, 0), Answer::json(&page(&first, 3))),
        (changes_target(1, 3), Answer::json(&page(&second, 5))),
        (changes_target(1, 5), Answer::json(&page(&third, 0))),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let info = adapter.pull_request().expect("pull");
    let list = adapter.changed_files(&info, 100).expect("files");
    let names: Vec<&str> = list
        .files
        .iter()
        .filter_map(|file| file.new_path.as_deref())
        .collect();
    assert_eq!(names, ["a.rs", "b.rs", "c.rs"]);
    assert!(!list.more);
    assert_eq!(
        host.targets(),
        [
            pull_target(),
            iterations_target(),
            changes_target(1, 0),
            changes_target(1, 3),
            changes_target(1, 5),
        ],
        "iteration 1, compared with the merge base"
    );

    // A limit that cuts the list says more exist, and reads no further page.
    let before = adapter.requests_sent();
    let list = adapter.changed_files(&info, 1).expect("files");
    assert_eq!((list.files.len(), list.more), (1, true));
    assert_eq!(adapter.requests_sent() - before, 1);

    // Exactly the limit, followed only by folders: nothing more exists.
    let list = adapter.changed_files(&info, 3).expect("files");
    assert_eq!((list.files.len(), list.more), (3, false));

    // A limit of two stops inside the second page at the third file.
    let list = adapter.changed_files(&info, 2).expect("files");
    assert_eq!((list.files.len(), list.more), (2, true));
}

#[test]
fn an_empty_page_ends_the_list_and_a_next_position_that_does_not_advance_is_refused() {
    let routes_for = |repeat: u64| {
        routes(vec![
            (
                pull_target(),
                Answer::json(&pull_json("active", &Value::Null)),
            ),
            (
                iterations_target(),
                Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
            ),
            (
                changes_target(1, 0),
                Answer::json(&page(&[change("edit", "/a.rs")], 3)),
            ),
            // `repeat` 7 names a further page with no entries; 3 names the
            // position just read.
            (changes_target(1, 3), Answer::json(&page(&[], repeat))),
        ])
    };
    let cancel = CancelToken::new();

    // The host names another page but has no entries to give.
    let host = TestHost::start(routes_for(7));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let mut adapter = adapter_on(&client, &cancel);
    let info = adapter.pull_request().expect("pull");
    let list = adapter.changed_files(&info, 10).expect("files");
    assert_eq!((list.files.len(), list.more), (1, false));
    assert_eq!(adapter.requests_sent(), 4);

    // A position that repeats the one just read would loop for ever, even on
    // a page that has entries.
    let host = TestHost::start(routes(vec![
        (
            pull_target(),
            Answer::json(&pull_json("active", &Value::Null)),
        ),
        (
            iterations_target(),
            Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
        ),
        (
            changes_target(1, 0),
            Answer::json(&page(&[change("edit", "/a.rs")], 3)),
        ),
        (
            changes_target(1, 3),
            Answer::json(&page(&[change("edit", "/b.rs")], 3)),
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let mut repeating = adapter_on(&client, &cancel);
    let info = repeating.pull_request().expect("pull");
    assert_eq!(
        repeating.changed_files(&info, 10).unwrap_err(),
        ReviewError::Malformed
    );
}

#[test]
fn a_host_that_always_names_another_page_is_read_for_ten_pages_and_marked_partial() {
    let host = TestHost::start(move |target| {
        if target == pull_target() {
            return Answer::json(&pull_json("active", &Value::Null));
        }
        if target == iterations_target() {
            return Answer::json(&iterations_json(&[iteration(1, 2, 9)]));
        }
        let skip: u64 = target
            .split("%24skip=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .and_then(|text| text.parse().ok())
            .unwrap_or(0);
        Answer::json(&page(&[change("edit", &format!("/f{skip}.txt"))], skip + 1))
    });
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let info = adapter.pull_request().expect("pull");
    let list = adapter.changed_files(&info, 1_000).expect("files");
    assert_eq!(list.files.len(), 10);
    assert!(list.more);
    assert_eq!(
        adapter.requests_sent(),
        12,
        "2 for the pull request, 10 pages"
    );
}

#[test]
fn a_list_read_for_another_head_than_the_information_is_refused() {
    let host = TestHost::start(routes(pull_routes(&page(&[change("edit", "/a.rs")], 0))));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    adapter.pull_request().expect("pull");
    assert_eq!(
        adapter.changed_files(&info(9, 3), 10).unwrap_err(),
        ReviewError::Malformed
    );
    assert_eq!(
        adapter.changed_files(&info(8, 2), 10).unwrap_err(),
        ReviewError::Malformed
    );
}

#[test]
fn the_head_tree_lists_files_links_and_submodules_without_folders() {
    let mut link = listed("/link", "blob", 4);
    link["isSymLink"] = json!(true);
    let entries = [
        listed("/", "tree", 1),
        listed("/src", "tree", 2),
        listed("/src/a.rs", "blob", 3),
        link,
        listed("/vendor/sub", "commit", 5),
        // A file with no object type is a file when it is no folder.
        json!({"path": "/plain.txt"}),
        // Nothing else is a file-like entry.
        listed("/odd", "tag", 6),
    ];
    let listing = tree_from(&entries, 100).expect("tree");
    assert_eq!(
        listing.paths,
        ["src/a.rs", "link", "vendor/sub", "plain.txt"]
    );
    assert!(listing.complete);
}

#[test]
fn a_tree_over_the_limit_is_incomplete_and_a_hostile_entry_is_refused() {
    let entries = [
        listed("/a", "blob", 1),
        listed("/b", "blob", 2),
        listed("/c", "blob", 3),
    ];
    let listing = tree_from(&entries, 2).expect("tree");
    assert_eq!(listing.paths, ["a", "b"]);
    assert!(!listing.complete);
    let listing = tree_from(&entries, 3).expect("tree");
    assert_eq!((listing.paths.len(), listing.complete), (3, true));

    let mut submodule = listed("/sub", "commit", 4);
    submodule["objectId"] = json!("../../../x");
    for entry in [
        submodule,
        listed("no-slash", "blob", 1),
        listed("/", "blob", 1),
    ] {
        assert_eq!(tree_from(&[entry], 10).unwrap_err(), ReviewError::Malformed);
    }
}

#[test]
fn a_tree_too_large_to_read_gives_an_empty_incomplete_listing() {
    let host = TestHost::start(routes(vec![(
        tree_target(&repository_path("Proj", "repo"), &sha(2)),
        Answer {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: vec![b' '; 9 * 1024 * 1024],
        },
    )]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let listing = adapter_on(&client, &cancel)
        .head_tree(&commits(1, 2), 100)
        .expect("tree");
    assert!(listing.paths.is_empty());
    assert!(!listing.complete);
}

#[test]
fn the_head_tree_is_read_from_the_source_repository_and_the_base_from_the_target() {
    let source = repository_path("Other%20Project", "my%20fork");
    let target = repository_path("Proj", "repo");
    let host = TestHost::start(routes(vec![
        (
            tree_target(&source, &sha(2)),
            Answer::json(&items_json(&[listed("/f.rs", "blob", 3)])),
        ),
        (
            file_target(&source, "f.rs", &sha(2)),
            Answer::bytes(b"head\n"),
        ),
        (
            file_target(&target, "f.rs", &sha(9)),
            Answer::bytes(b"base\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let at = Commits {
        target_repository: "Proj/repo".to_owned(),
        source_repository: "Other Project/my fork".to_owned(),
        base_commit: sha(9),
        head_commit: sha(2),
    };
    assert_eq!(adapter.head_tree(&at, 10).expect("tree").paths, ["f.rs"]);
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "f.rs")
            .expect("head"),
        Fetched::Bytes(b"head\n".to_vec())
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Base, "f.rs")
            .expect("base"),
        Fetched::Bytes(b"base\n".to_vec())
    );
    assert_eq!(host.targets().len(), 3);
}

#[test]
fn a_file_is_requested_by_commit_with_the_octet_stream_media_type() {
    let repository = repository_path("My%20Project", "r%20x");
    // A name with spaces, a plus, and a non-ASCII letter is form encoded, and
    // the slash the host wants before the path is put back.
    let encoded = "dir%2Fmy+file%2B%C3%A9.txt";
    let host = TestHost::start(routes(vec![(
        file_target(&repository, encoded, &sha(2)),
        Answer::bytes(b"text\n"),
    )]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter =
        AzureDevOpsAdapter::new(HostHttp::new(&client, &cancel, 100), "My Project", "r x", 7);
    let at = Commits {
        target_repository: "My Project/r x".to_owned(),
        source_repository: "My Project/r x".to_owned(),
        base_commit: sha(1),
        head_commit: sha(2),
    };
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "dir/my file+\u{e9}.txt")
            .expect("bytes"),
        Fetched::Bytes(b"text\n".to_vec())
    );
    let heads = host.heads();
    assert_eq!(heads.len(), 1);
    assert!(heads[0].starts_with("GET /"), "{}", heads[0]);
    assert!(
        heads[0]
            .to_lowercase()
            .contains("accept: application/octet-stream"),
        "{}",
        heads[0]
    );
}

#[test]
fn unusual_names_stay_inside_their_path_segments() {
    let host = TestHost::start(|_| Answer::status(404));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = AzureDevOpsAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "A&B #1 \u{e9}",
        "r%x?y+z",
        7,
    );
    assert_eq!(
        adapter.pull_request().unwrap_err(),
        ReviewError::Status(404)
    );
    // The host sees one request whose path holds both names whole: no raw
    // space, `#`, `?`, or `%` of a name is left to end or split a segment.
    assert_eq!(
        host.targets(),
        [format!(
            "/A&B%20%231%20%C3%A9/_apis/git/repositories/r%25x%3Fy+z/pullrequests/7?{API}"
        )]
    );
}

#[test]
fn a_file_over_one_mib_is_too_large_and_a_missing_one_is_a_404() {
    let repository = repository_path("Proj", "repo");
    let host = TestHost::start(routes(vec![
        (
            file_target(&repository, "exact.bin", &sha(2)),
            Answer::bytes(&vec![b'x'; 1024 * 1024]),
        ),
        (
            file_target(&repository, "big.bin", &sha(2)),
            Answer::bytes(&vec![b'x'; 1024 * 1024 + 1]),
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let at = commits(1, 2);
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "exact.bin")
            .expect("exact"),
        Fetched::Bytes(vec![b'x'; 1024 * 1024])
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "big.bin")
            .expect("big"),
        Fetched::TooLarge
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "absent.rs")
            .unwrap_err(),
        ReviewError::Status(404)
    );
}

#[test]
fn an_answer_that_is_not_the_file_is_never_taken_for_it() {
    let repository = repository_path("Proj", "repo");
    let metadata = json!({
        "objectId": sha(3), "gitObjectType": "blob", "commitId": sha(2),
        "path": "/meta.rs", "url": "https://evil.example/meta"
    });
    let zip = Answer {
        status: 200,
        headers: vec![("Content-Type".to_owned(), "application/zip".to_owned())],
        body: b"PK\x03\x04".to_vec(),
    };
    let host = TestHost::start(routes(vec![
        (
            file_target(&repository, "meta.rs", &sha(2)),
            Answer::json(&metadata),
        ),
        (
            file_target(&repository, "list.rs", &sha(2)),
            Answer::json(&items_json(std::slice::from_ref(&metadata))),
        ),
        (file_target(&repository, "dir", &sha(2)), zip),
        // A file that is JSON and says so is still a file.
        (
            file_target(&repository, "data.json", &sha(2)),
            Answer::json(&json!({"name": "pkg", "path": "/x"})),
        ),
        // The sign-in page Azure DevOps Services is reported to answer.
        (
            file_target(&repository, "signin.rs", &sha(2)),
            Answer {
                status: 203,
                headers: vec![("Content-Type".to_owned(), "text/html".to_owned())],
                body: b"<html>sign in</html>".to_vec(),
            },
        ),
        (
            file_target(&repository, "created.rs", &sha(2)),
            Answer {
                status: 201,
                headers: Vec::new(),
                body: b"x".to_vec(),
            },
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let at = commits(1, 2);
    for path in ["meta.rs", "list.rs", "dir", "created.rs"] {
        assert_eq!(
            adapter.fetch_version(&at, Side::Head, path).unwrap_err(),
            ReviewError::Malformed,
            "{path}"
        );
    }
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "signin.rs")
            .unwrap_err()
            .code(),
        "review_host_unauthorized"
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "data.json")
            .expect("json file"),
        Fetched::Bytes(serde_json::to_vec(&json!({"name": "pkg", "path": "/x"})).expect("json"))
    );
}

#[test]
fn a_path_that_is_not_repository_relative_is_refused_before_a_request() {
    let host = TestHost::start(routes(Vec::new()));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let at = commits(1, 2);
    for path in ["", "/rooted.rs"] {
        assert_eq!(
            adapter.fetch_version(&at, Side::Head, path).unwrap_err(),
            ReviewError::Malformed
        );
    }
    let mut bad_commit = commits(1, 2);
    bad_commit.head_commit = "main".to_owned();
    assert_eq!(
        adapter
            .fetch_version(&bad_commit, Side::Head, "a.rs")
            .unwrap_err(),
        ReviewError::Malformed
    );
    let mut bad_repository = commits(1, 2);
    bad_repository.source_repository = "no-slash".to_owned();
    assert_eq!(
        adapter
            .fetch_version(&bad_repository, Side::Head, "a.rs")
            .unwrap_err(),
        ReviewError::Malformed
    );
    assert!(host.targets().is_empty());
}

#[test]
fn a_submodule_and_a_link_of_the_head_tree_are_told_apart_from_files() {
    let repository = repository_path("Proj", "repo");
    let mut link = listed("/l", "blob", 4);
    link["isSymLink"] = json!(true);
    let mut long_link = listed("/long", "blob", 5);
    long_link["isSymLink"] = json!(true);
    let host = TestHost::start(routes(vec![
        (
            tree_target(&repository, &sha(2)),
            Answer::json(&items_json(&[
                listed("/a.rs", "blob", 3),
                link,
                long_link,
                listed("/vendor/sub", "commit", 8),
            ])),
        ),
        (
            file_target(&repository, "l", &sha(2)),
            Answer::bytes(b"a.rs"),
        ),
        (
            file_target(&repository, "long", &sha(2)),
            Answer::bytes(&vec![b'x'; 4097]),
        ),
        (
            file_target(&repository, "a.rs", &sha(2)),
            Answer::bytes(b"a\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let at = commits(1, 2);
    adapter.head_tree(&at, 100).expect("tree");
    let after_tree = adapter.requests_sent();
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "vendor/sub")
            .expect("submodule"),
        Fetched::Submodule(sha(8)),
        "the tree entry's object name, with no request"
    );
    assert_eq!(adapter.requests_sent(), after_tree);
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "l").expect("link"),
        Fetched::Link("a.rs".to_owned())
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "long")
            .expect("long link"),
        Fetched::TooLarge
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "a.rs")
            .expect("file"),
        Fetched::Bytes(b"a\n".to_vec())
    );
    // The base side was never listed, so the same path is only a file there.
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Base, "vendor/sub")
            .unwrap_err(),
        ReviewError::Status(404)
    );
}

#[test]
fn an_on_demand_adapter_reads_one_path_and_never_a_tree() {
    let repository = repository_path("Proj", "repo");
    let host = TestHost::start(routes(vec![(
        file_target(&repository, "src%2Fa.rs", &sha(2)),
        Answer::bytes(b"hello\n"),
    )]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    assert_eq!(
        adapter
            .fetch_version(&commits(1, 2), Side::Head, "src/a.rs")
            .expect("bytes"),
        Fetched::Bytes(b"hello\n".to_vec())
    );
    assert_eq!(host.targets().len(), 1);
    assert!(host.targets()[0].contains("/items?path="));
}

#[test]
fn no_address_an_answer_carries_is_ever_requested() {
    let repository = repository_path("Proj", "repo");
    let mut links = pull_json("active", &Value::Null);
    links["repository"]["url"] = json!("https://evil.example/repo");
    links["repository"]["webUrl"] = json!("http://127.0.0.1:1/steal");
    let mut entry = change("edit", "/a.rs");
    entry["url"] = json!("https://evil.example/change");
    entry["item"]["url"] = json!("http://127.0.0.1:1/steal");
    let host = TestHost::start(routes(vec![
        (pull_target(), Answer::json(&links)),
        (
            iterations_target(),
            Answer::json(&json!({"value": [{
                "id": 1, "url": "https://evil.example/iteration",
                "_links": {"changes": {"href": "https://evil.example/changes"}},
                "sourceRefCommit": {"commitId": sha(2), "url": "https://evil.example/c"},
                "commonRefCommit": {"commitId": sha(9), "url": "https://evil.example/c"}
            }]})),
        ),
        (
            changes_target(1, 0),
            Answer::json(&json!({
                "changeEntries": [entry],
                "nextSkip": 0, "nextTop": 0,
                "_links": {"next": {"href": "https://evil.example/next"}}
            })),
        ),
        (
            tree_target(&repository, &sha(2)),
            Answer::json(&items_json(&[listed("/a.rs", "blob", 3)])),
        ),
        (
            file_target(&repository, "a.rs", &sha(2)),
            Answer::bytes(b"x\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let info = adapter.pull_request().expect("pull");
    adapter.changed_files(&info, 10).expect("files");
    adapter.head_tree(&Commits::from(&info), 10).expect("tree");
    adapter
        .fetch_version(&Commits::from(&info), Side::Head, "a.rs")
        .expect("file");
    let targets = host.targets();
    assert_eq!(targets.len(), 5, "{targets:?}");
    assert!(
        targets
            .iter()
            .all(|target| target.starts_with("/Proj/_apis/git/repositories/repo/")),
        "{targets:?}"
    );
    assert!(host.heads().iter().all(|head| !head.contains("evil")));
}

#[test]
fn only_documented_headers_are_sent_and_the_token_is_basic_with_an_empty_user() {
    let repository = repository_path("Proj", "repo");
    let host = TestHost::start(routes(vec![
        (
            pull_target(),
            Answer::json(&pull_json("active", &Value::Null)),
        ),
        (
            iterations_target(),
            Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
        ),
        (
            file_target(&repository, "a.rs", &sha(2)),
            Answer::bytes(b"x"),
        ),
    ]));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let mut adapter = adapter_on(&client, &cancel);
    let info = adapter.pull_request().expect("pull");
    adapter
        .fetch_version(&Commits::from(&info), Side::Head, "a.rs")
        .expect("file");
    let expected = format!(
        "authorization: basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!(":{TOKEN}"))
    )
    .to_lowercase();
    let heads = host.heads();
    assert_eq!(heads.len(), 3);
    for head in &heads {
        let lines: Vec<String> = head.lines().map(str::to_lowercase).collect();
        assert!(lines[0].starts_with("get /proj/_apis/git/repositories/repo/"));
        assert!(lines[0].contains("api-version=7.1"), "{}", lines[0]);
        assert!(lines.contains(&expected), "{head}");
        for line in lines.iter().skip(1).filter(|line| !line.is_empty()) {
            let name = line.split(':').next().unwrap_or_default();
            assert!(
                [
                    "host",
                    "user-agent",
                    "accept",
                    "accept-encoding",
                    "authorization"
                ]
                .contains(&name),
                "unexpected header {name}"
            );
        }
        // Nothing is sent in a body, and nothing asks for compression.
        assert!(lines.contains(&"accept-encoding: identity".to_owned()));
    }
    assert!(heads[0].to_lowercase().contains("accept: application/json"));
}

#[test]
fn a_rate_limit_is_retried_after_the_wait_the_host_asked_for() {
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&seen);
    let host = TestHost::start(move |target| {
        if target == pull_target() && counter.fetch_add(1, Ordering::SeqCst) == 0 {
            return Answer::status(429).with_header("Retry-After", "0");
        }
        if target == pull_target() {
            return Answer::json(&pull_json("active", &Value::Null));
        }
        Answer::json(&iterations_json(&[iteration(1, 2, 9)]))
    });
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let http = HostHttp::new(&client, &cancel, 10)
        .with_waits(Duration::from_millis(1), Duration::from_millis(500));
    let mut adapter = AzureDevOpsAdapter::new(http, "Proj", "repo", 7);
    adapter.pull_request().expect("retried");
    assert_eq!(
        adapter.requests_sent(),
        3,
        "a retry counts against the budget"
    );
}

#[test]
fn repository_names_round_trip_and_unsafe_ones_are_refused() {
    for good in [
        "Proj/repo",
        "My Project/My Repo",
        "p\u{e9}/r\u{fc}",
        "a.b/c.d",
    ] {
        assert!(valid_repository(good), "{good}");
        let PullRequestRef::AzureDevOps {
            project,
            repository,
            id,
        } = pull_request_of(ReviewHostKind::AzureDevOps, good, 7).expect("ref")
        else {
            panic!("not an Azure DevOps address");
        };
        assert_eq!(format!("{project}/{repository}"), good);
        assert_eq!(id, 7);
    }
    let long = "x".repeat(256);
    for bad in [
        "",
        "noslash",
        "/repo",
        "proj/",
        "a/b/c",
        ".//r",
        "./r",
        "p/..",
        "p/r\nx",
        "p\\q/r",
        "p/r\u{202e}x",
        "p/r\u{2028}x",
        &format!("{long}/r"),
        &format!("p/{long}"),
    ] {
        assert!(!valid_repository(bad), "{bad:?}");
        for kind in [
            ReviewHostKind::AzureDevOps,
            ReviewHostKind::AzureDevOpsServer,
        ] {
            assert_eq!(
                pull_request_of(kind, bad, 7).unwrap_err(),
                ReviewError::Malformed,
                "{bad:?}"
            );
        }
    }
}

#[test]
fn both_azure_kinds_have_an_adapter_for_an_azure_address_only() {
    let azure = PullRequestRef::AzureDevOps {
        project: "Proj".to_owned(),
        repository: "repo".to_owned(),
        id: 7,
    };
    let github = PullRequestRef::GitHub {
        owner: "o".to_owned(),
        repo: "r".to_owned(),
        number: 7,
    };
    let host = TestHost::start(routes(Vec::new()));
    let cancel = CancelToken::new();
    for kind in [
        ReviewHostKind::AzureDevOps,
        ReviewHostKind::AzureDevOpsServer,
    ] {
        supports(kind, &azure).expect("supported");
        assert_eq!(
            supports(kind, &github).unwrap_err().code(),
            UNSUPPORTED_CODE
        );
        let client = host.client(kind);
        let http = HostHttp::new(&client, &cancel, 10);
        assert!(adapter_for(kind, http, &azure, Lookup::Tree).is_ok());
        let http = HostHttp::new(&client, &cancel, 10);
        assert_eq!(
            adapter_for(kind, http, &github, Lookup::Tree)
                .err()
                .map(ReviewError::code),
            Some(UNSUPPORTED_CODE)
        );
    }
    assert_eq!(
        supports(ReviewHostKind::GitHub, &azure).unwrap_err().code(),
        UNSUPPORTED_CODE
    );
}

// ---------------------------------------------------------------------------
// One review, end to end
// ---------------------------------------------------------------------------

#[test]
fn a_whole_review_is_fetched_through_the_adapter_for_the_kind() {
    let repository = repository_path("proj", "repo");
    let pull = {
        let mut value = pull_json("active", &Value::Null);
        value["repository"]["project"]["name"] = json!("proj");
        value
    };
    let entries = [
        change("edit", "/src/lib.rs"),
        change("add", "/new.txt"),
        change("delete", "/old.txt"),
        rename("edit, rename", "/moved.rs", "/orig.rs"),
        directory("/src"),
        change("edit", "/image.png"),
        change("edit", "/vendor/sub"),
    ];
    let mut table = vec![
        (
            format!("{repository}/pullrequests/7?{API}"),
            Answer::json(&pull),
        ),
        (
            format!("{repository}/pullRequests/7/iterations?{API}"),
            Answer::json(&iterations_json(&[iteration(1, 2, 9)])),
        ),
        (
            format!(
                "{repository}/pullRequests/7/iterations/1/changes?%24top=500&%24skip=0&%24compareTo=0&{API}"
            ),
            Answer::json(&page(&entries, 0)),
        ),
        (
            tree_target(&repository, &sha(2)),
            Answer::json(&items_json(&[
                listed("/", "tree", 1),
                listed("/src", "tree", 1),
                listed("/src/lib.rs", "blob", 3),
                listed("/new.txt", "blob", 4),
                listed("/moved.rs", "blob", 5),
                listed("/image.png", "blob", 6),
                listed("/vendor/sub", "commit", 7),
            ])),
        ),
    ];
    for (commit, path, bytes) in [
        (9_u8, "src%2Flib.rs", &b"a\nb\n"[..]),
        (2, "src%2Flib.rs", b"a\nc\n"),
        (2, "new.txt", b"new\n"),
        (9, "old.txt", b"old\n"),
        (9, "orig.rs", b"x\n"),
        (2, "moved.rs", b"x\ny\n"),
        (9, "image.png", b"old image\n"),
        (2, "image.png", b"\0\0bin"),
    ] {
        table.push((
            file_target(&repository, path, &sha(commit)),
            Answer::bytes(bytes),
        ));
    }
    let host = TestHost::start(routes(table));
    let client = host.client(ReviewHostKind::AzureDevOps);
    let cancel = CancelToken::new();
    let address = PullRequestRef::AzureDevOps {
        project: "proj".to_owned(),
        repository: "repo".to_owned(),
        id: 7,
    };
    let mut adapter = adapter_for(
        ReviewHostKind::AzureDevOps,
        HostHttp::new(&client, &cancel, 6_000),
        &address,
        Lookup::Contents,
    )
    .expect("adapter");

    let data = tempfile::tempdir().expect("data");
    let root = data.path().join("reviews-v1");
    let id = Uuid::new_v4();
    let (mut folder, path) = ReviewFolder::create(&root, id).expect("folder");
    let progress = FetchProgress::default();
    let output = fetch_review(
        &mut *adapter,
        &mut folder,
        host_ref(
            Uuid::new_v4(),
            "work",
            ReviewHostKind::AzureDevOps,
            "https://dev.azure.com/org",
        ),
        id,
        7,
        &progress,
        &cancel,
    )
    .expect("fetched");
    let manifest = &output.manifest;
    assert_eq!(manifest.target_repository, "proj/repo");
    assert_eq!(manifest.source_repository, "proj/repo");
    assert_eq!(manifest.base_commit, sha(9));
    assert_eq!(manifest.head_commit, sha(2));
    assert_eq!(manifest.state, "open");
    assert_eq!(manifest.total_files, None);
    assert!(!manifest.partial);
    assert!(manifest.tree.complete);
    assert_eq!(manifest.tree.entries, 5);

    let files = &manifest.files;
    assert_eq!(files.len(), 6, "the folder entry is no file");
    let status = |number: usize| files[number - 1].status;
    assert_eq!(
        [1, 2, 3, 4, 5, 6].map(status),
        [
            FileStatus::Modified,
            FileStatus::Added,
            FileStatus::Removed,
            FileStatus::Renamed,
            FileStatus::Modified,
            FileStatus::Modified
        ]
    );
    assert_eq!(files[3].old_path.as_deref(), Some("orig.rs"));
    assert_eq!(files[3].new_path.as_deref(), Some("moved.rs"));
    assert!(files.iter().all(|file| file.reported.is_none()));
    let outcome = |number: usize| {
        let file = &files[number - 1];
        (
            file.base.as_ref().map(|record| record.outcome),
            file.head.as_ref().map(|record| record.outcome),
            file.diff.as_ref().map(|record| record.outcome),
        )
    };
    let stored = Some(Outcome::Stored);
    assert_eq!(outcome(1), (stored, stored, stored));
    assert_eq!(outcome(2), (None, stored, stored));
    assert_eq!(outcome(3), (stored, None, stored));
    assert_eq!(outcome(4), (stored, stored, stored));
    assert_eq!(outcome(5), (stored, Some(Outcome::Binary), None));
    // The submodule is a head entry of the tree; its base side was never
    // listed, so it is asked for as a file and the host has none.
    assert_eq!(outcome(6).1, Some(Outcome::Submodule));
    assert_eq!(outcome(6).0, Some(Outcome::FetchFailed));
    let read = |relative: &str| std::fs::read_to_string(path.join(relative)).expect("stored");
    assert_eq!(read("pr/head/src/lib.rs"), "a\nc\n");
    assert_eq!(read("pr/base/old.txt"), "old\n");
    assert_eq!(read("pr/head/moved.rs"), "x\ny\n");
    assert_eq!(read("pr/tree.txt").lines().count(), 5);
    assert!(read("pr/diff/0001.diff").contains("+c"));
    // Only the documented requests were sent, and each carried the token.
    assert!(
        host.targets()
            .iter()
            .all(|target| target.starts_with("/proj/_apis/git/repositories/repo/"))
    );
    assert!(
        host.heads()
            .iter()
            .all(|head| head.contains("uthorization"))
    );
}
