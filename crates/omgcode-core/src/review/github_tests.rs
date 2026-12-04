//! The GitHub adapter and the request sender, against a loopback host that
//! answers in the shapes GitHub documents. No real host was contacted.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};

use super::adapter::{Commits, Fetched, HostHttp, ReviewAdapter, Side};
use super::error::ReviewError;
use super::github::{GitHubAdapter, Lookup};
use super::model::FileStatus;
use super::test_host::{Answer, TOKEN, TestHost};
use crate::review_host::ReviewHostKind;
use crate::turn::CancelToken;

pub(super) fn sha(number: u8) -> String {
    format!("{number:040x}")
}

pub(super) fn pull_json(base: u8, head: u8, head_repo: Value, changed: u32) -> Value {
    json!({
        "number": 7, "state": "open", "merged": false,
        "title": "Fix the thing", "body": "Details.",
        "user": {"login": "octo"},
        "base": {"sha": sha(base), "repo": {"full_name": "o/r"}},
        "head": {"sha": sha(head), "repo": head_repo},
        "changed_files": changed
    })
}

pub(super) fn tree_json(items: &[(&str, &str, &str, u8, Option<u64>)], truncated: bool) -> Value {
    let tree: Vec<Value> = items
        .iter()
        .map(|(path, mode, kind, object, size)| {
            let mut item = json!({
                "path": path, "mode": mode, "type": kind, "sha": sha(*object)
            });
            if let Some(size) = size {
                item["size"] = json!(size);
            }
            item
        })
        .collect();
    json!({"sha": sha(0xee), "tree": tree, "truncated": truncated})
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

fn commits(base: u8, head: u8) -> Commits {
    Commits {
        target_repository: "o/r".to_owned(),
        source_repository: "o/r".to_owned(),
        base_commit: sha(base),
        head_commit: sha(head),
    }
}

#[test]
fn the_pull_request_is_read_with_its_merge_base_and_fork() {
    let compare = format!("/repos/o/r/compare/{}...{}?per_page=1", sha(1), sha(2));
    let host = TestHost::start(routes(vec![
        (
            "/repos/o/r/pulls/7".to_owned(),
            Answer::json(&pull_json(1, 2, json!({"full_name": "fork/r"}), 3)),
        ),
        (
            compare,
            Answer::json(&json!({"merge_base_commit": {"sha": sha(9)}, "files": []})),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    let info = adapter.pull_request().expect("pull request");
    assert_eq!(info.title, "Fix the thing");
    assert_eq!(info.author, "octo");
    assert_eq!(info.state, "open");
    assert_eq!(info.target_repository, "o/r");
    assert_eq!(info.source_repository, "fork/r");
    assert_eq!(
        info.base_commit,
        sha(9),
        "the merge base, not the target tip"
    );
    assert_eq!(info.head_commit, sha(2));
    assert_eq!(info.total_files, Some(3));
    assert_eq!(adapter.requests_sent(), 2);
    // The token reached the host, once per request, and only there.
    for head in host.heads() {
        assert!(head.contains(&format!("Bearer {TOKEN}")), "{head}");
    }
}

#[test]
fn a_deleted_fork_reads_from_the_target_and_a_wrong_repository_is_refused() {
    let compare = format!("/repos/o/r/compare/{}...{}?per_page=1", sha(1), sha(2));
    let host = TestHost::start(routes(vec![
        (
            "/repos/o/r/pulls/7".to_owned(),
            Answer::json(&pull_json(1, 2, Value::Null, 1)),
        ),
        (
            "/repos/o/r/pulls/8".to_owned(),
            Answer::json(&{
                let mut other = pull_json(1, 2, Value::Null, 1);
                other["base"]["repo"]["full_name"] = json!("evil/r");
                other
            }),
        ),
        (
            compare,
            Answer::json(&json!({"merge_base_commit": {"sha": sha(9)}})),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    assert_eq!(
        adapter
            .pull_request()
            .expect("pull request")
            .source_repository,
        "o/r"
    );
    let mut other = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        8,
        Lookup::Tree,
    );
    assert_eq!(other.pull_request().unwrap_err(), ReviewError::Malformed);
}

#[test]
fn changed_files_map_their_statuses_and_paths_and_page_until_the_limit() {
    let entry = |name: &str, status: &str, previous: Option<&str>| {
        let mut value = json!({"filename": name, "status": status});
        if let Some(previous) = previous {
            value["previous_filename"] = json!(previous);
        }
        value
    };
    let mut page_one: Vec<Value> = vec![
        entry("added.rs", "added", None),
        entry("gone.rs", "removed", None),
        entry("same.rs", "modified", None),
        entry("new_name.rs", "renamed", Some("old_name.rs")),
        entry("copy.rs", "copied", Some("orig.rs")),
        entry("mode.sh", "changed", None),
    ];
    while page_one.len() < 100 {
        page_one.push(entry(&format!("f{}.txt", page_one.len()), "modified", None));
    }
    let page_two = vec![entry("last.rs", "modified", None)];
    let host = TestHost::start(routes(vec![
        (
            "/repos/o/r/pulls/7/files?per_page=100&page=1".to_owned(),
            Answer::json(&Value::Array(page_one)),
        ),
        (
            "/repos/o/r/pulls/7/files?per_page=100&page=2".to_owned(),
            Answer::json(&Value::Array(page_two)),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    let info = info_with(Some(101));
    let list = adapter.changed_files(&info, 1000).expect("files");
    assert_eq!(list.files.len(), 101);
    assert!(!list.more);
    let first = &list.files[0];
    assert_eq!(
        (
            first.status,
            first.old_path.as_deref(),
            first.new_path.as_deref()
        ),
        (FileStatus::Added, None, Some("added.rs"))
    );
    let removed = &list.files[1];
    assert_eq!(
        (
            removed.status,
            removed.old_path.as_deref(),
            removed.new_path.as_deref()
        ),
        (FileStatus::Removed, Some("gone.rs"), None)
    );
    let renamed = &list.files[3];
    assert_eq!(
        (
            renamed.status,
            renamed.old_path.as_deref(),
            renamed.new_path.as_deref()
        ),
        (
            FileStatus::Renamed,
            Some("old_name.rs"),
            Some("new_name.rs")
        )
    );
    assert_eq!(list.files[4].old_path.as_deref(), Some("orig.rs"));
    assert_eq!(list.files[5].status, FileStatus::ModeChanged);
    // A limit stops the list and says more exist.
    let mut limited = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    let list = limited.changed_files(&info, 100).expect("files");
    assert_eq!((list.files.len(), list.more), (100, true));
}

fn info_with(total: Option<u32>) -> super::adapter::PullRequestInfo {
    super::adapter::PullRequestInfo {
        title: String::new(),
        description: String::new(),
        author: String::new(),
        state: "open".to_owned(),
        target_repository: "o/r".to_owned(),
        source_repository: "o/r".to_owned(),
        base_commit: sha(1),
        head_commit: sha(2),
        total_files: total,
        diff_refs: None,
    }
}

#[test]
fn an_unknown_file_status_is_a_malformed_response() {
    let host = TestHost::start(routes(vec![(
        "/repos/o/r/pulls/7/files?per_page=100&page=1".to_owned(),
        Answer::json(&json!([{"filename": "a", "status": "teleported"}])),
    )]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    assert_eq!(
        adapter.changed_files(&info_with(None), 10).unwrap_err(),
        ReviewError::Malformed
    );
}

#[test]
fn the_head_tree_lists_files_links_and_submodules_and_reports_truncation() {
    let items = [
        ("src", "040000", "tree", 1, None),
        ("src/a.rs", "100644", "blob", 2, Some(10)),
        ("link", "120000", "blob", 3, Some(5)),
        ("vendor/sub", "160000", "commit", 4, None),
    ];
    let host = TestHost::start(routes(vec![(
        format!("/repos/o/r/git/trees/{}?recursive=1", sha(2)),
        Answer::json(&tree_json(&items, true)),
    )]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    let listing = adapter.head_tree(&commits(1, 2), 100).expect("tree");
    assert_eq!(listing.paths, ["src/a.rs", "link", "vendor/sub"]);
    assert!(!listing.complete, "the host said truncated");
    let limited = adapter.head_tree(&commits(1, 2), 2).expect("tree");
    assert_eq!(limited.paths.len(), 2);
}

#[test]
fn a_tree_too_large_to_read_gives_an_empty_incomplete_listing() {
    let big = vec![b' '; 9 * 1024 * 1024];
    let host = TestHost::start(routes(vec![(
        format!("/repos/o/r/git/trees/{}?recursive=1", sha(2)),
        Answer::json(&json!({})).with_body(big),
    )]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    let listing = adapter.head_tree(&commits(1, 2), 100).expect("tree");
    assert!(listing.paths.is_empty());
    assert!(!listing.complete);
}

impl Answer {
    fn with_body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }
}

#[test]
fn versions_come_from_blobs_found_in_the_tree_and_a_missing_path_is_a_404() {
    let items = [
        ("a.rs", "100644", "blob", 5, Some(6)),
        ("big.bin", "100644", "blob", 6, Some(2 * 1024 * 1024)),
        ("l", "120000", "blob", 7, Some(6)),
        ("sub", "160000", "commit", 8, None),
    ];
    let host = TestHost::start(routes(vec![
        (
            format!("/repos/o/r/git/trees/{}?recursive=1", sha(2)),
            Answer::json(&tree_json(&items, false)),
        ),
        (
            format!("/repos/o/r/git/blobs/{}", sha(5)),
            Answer::bytes(b"hello\n"),
        ),
        (
            format!("/repos/o/r/git/blobs/{}", sha(7)),
            Answer::bytes(b"a.rs\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    let at = commits(2, 2);
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "a.rs").unwrap(),
        Fetched::Bytes(b"hello\n".to_vec())
    );
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "big.bin").unwrap(),
        Fetched::TooLarge
    );
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "l").unwrap(),
        Fetched::Link("a.rs\n".to_owned())
    );
    assert_eq!(
        adapter.fetch_version(&at, Side::Head, "sub").unwrap(),
        Fetched::Submodule(sha(8))
    );
    assert_eq!(
        adapter
            .fetch_version(&at, Side::Head, "absent.rs")
            .unwrap_err(),
        ReviewError::Status(404)
    );
    // One tree, two blobs; the oversize file and the missing path cost no blob
    // request, and a complete tree never falls back to the contents API.
    let targets = host.targets();
    assert_eq!(targets.len(), 3, "{targets:?}");
    assert!(targets.iter().all(|target| !target.contains("/contents/")));
    // The blob request asks for the raw media type.
    assert!(host.heads().iter().any(|head| {
        head.contains("/git/blobs/")
            && head
                .to_lowercase()
                .contains("application/vnd.github.raw+json")
    }));
}

#[test]
fn a_truncated_tree_falls_back_to_the_contents_api_for_a_path_it_lacks() {
    let items = [("a.rs", "100644", "blob", 5, Some(6))];
    let host = TestHost::start(routes(vec![
        (
            format!("/repos/o/r/git/trees/{}?recursive=1", sha(2)),
            Answer::json(&tree_json(&items, true)),
        ),
        (
            format!("/repos/o/r/contents/deep/b.rs?ref={}", sha(2)),
            Answer::json(&json!({"type": "file", "sha": sha(6), "size": 3})),
        ),
        (
            format!("/repos/o/r/contents/deep?ref={}", sha(2)),
            Answer::json(&json!([{"type": "file"}])),
        ),
        (
            format!("/repos/o/r/git/blobs/{}", sha(6)),
            Answer::bytes(b"b\n\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    assert_eq!(
        adapter
            .fetch_version(&commits(2, 2), Side::Head, "deep/b.rs")
            .unwrap(),
        Fetched::Bytes(b"b\n\n".to_vec())
    );
    // A directory answers with an array, which is no file.
    assert_eq!(
        adapter
            .fetch_version(&commits(2, 2), Side::Head, "deep")
            .unwrap_err(),
        ReviewError::Status(404)
    );
}

#[test]
fn on_demand_lookup_uses_the_contents_api_and_never_reads_a_whole_tree() {
    let host = TestHost::start(routes(vec![
        (
            format!("/repos/o/r/contents/src/a.rs?ref={}", sha(2)),
            Answer::json(&json!({"type": "file", "sha": sha(5), "size": 6})),
        ),
        (
            format!("/repos/o/r/git/blobs/{}", sha(5)),
            Answer::bytes(b"hello\n"),
        ),
    ]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Contents,
    );
    assert_eq!(
        adapter
            .fetch_version(&commits(2, 2), Side::Head, "src/a.rs")
            .unwrap(),
        Fetched::Bytes(b"hello\n".to_vec())
    );
    assert!(
        host.targets()
            .iter()
            .all(|target| !target.contains("/trees/"))
    );
}

#[test]
fn a_hostile_object_name_in_an_answer_is_refused_before_it_is_requested() {
    let mut items = tree_json(&[("a.rs", "100644", "blob", 5, Some(6))], false);
    items["tree"][0]["sha"] = json!("../../../../x");
    let host = TestHost::start(routes(vec![(
        format!("/repos/o/r/git/trees/{}?recursive=1", sha(2)),
        Answer::json(&items),
    )]));
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut adapter = GitHubAdapter::new(
        HostHttp::new(&client, &cancel, 100),
        "o",
        "r",
        7,
        Lookup::Tree,
    );
    assert_eq!(
        adapter
            .fetch_version(&commits(2, 2), Side::Head, "a.rs")
            .unwrap_err(),
        ReviewError::Malformed
    );
    assert_eq!(host.targets().len(), 1);
}

// ---------------------------------------------------------------------------
// The request sender
// ---------------------------------------------------------------------------

fn counting(answers: Vec<Answer>) -> (TestHost, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let seen = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = std::sync::Arc::clone(&seen);
    let host = TestHost::start(move |_| {
        let index = counter.fetch_add(1, Ordering::SeqCst);
        answers
            .get(index)
            .or_else(|| answers.last())
            .cloned()
            .expect("an answer")
    });
    (host, seen)
}

fn short_waits(http: HostHttp<'_>) -> HostHttp<'_> {
    http.with_waits(Duration::from_millis(1), Duration::from_millis(500))
}

fn probe() -> crate::review_host::ReviewRequest {
    crate::review_host::ReviewRequest::get(&["probe"], crate::review_host::BodyLimit::Json)
        .expect("request")
}

#[test]
fn a_rate_limit_is_retried_after_the_wait_the_host_asked_for() {
    for first in [
        Answer::status(429).with_header("Retry-After", "0"),
        Answer::status(403)
            .with_header("X-RateLimit-Remaining", "0")
            .with_header("Retry-After", "0"),
        Answer::status(503),
    ] {
        let (host, seen) = counting(vec![first, Answer::json(&json!({"ok": true}))]);
        let client = host.client(ReviewHostKind::GitHub);
        let cancel = CancelToken::new();
        let mut http = short_waits(HostHttp::new(&client, &cancel, 10));
        let value: Value = http.get_json(&probe()).expect("retried");
        assert_eq!(value["ok"], true);
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(http.sent(), 2, "a retry counts against the budget");
    }
}

#[test]
fn a_host_that_keeps_limiting_stops_the_step_and_a_long_wait_is_not_slept() {
    let (host, seen) = counting(vec![Answer::status(429).with_header("Retry-After", "0")]);
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut http = short_waits(HostHttp::new(&client, &cancel, 100));
    assert_eq!(http.get(&probe()).unwrap_err(), ReviewError::RateLimited);
    assert_eq!(
        seen.load(std::sync::atomic::Ordering::SeqCst),
        6,
        "1 + 5 retries"
    );

    let (host, seen) = counting(vec![Answer::status(429).with_header("Retry-After", "3600")]);
    let client = host.client(ReviewHostKind::GitHub);
    let mut http = short_waits(HostHttp::new(&client, &cancel, 100));
    let started = std::time::Instant::now();
    assert_eq!(http.get(&probe()).unwrap_err(), ReviewError::RateLimited);
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_reset_time_from_the_host_cannot_overflow_or_make_the_step_sleep_for_long() {
    // A primary limit names the epoch second when it resets. The largest value
    // is far past the wait limit: the step stops at once, with no overflow.
    for reset in ["18446744073709551615", "9999999999999"] {
        let (host, seen) = counting(vec![
            Answer::status(403)
                .with_header("X-RateLimit-Remaining", "0")
                .with_header("X-RateLimit-Reset", reset),
        ]);
        let client = host.client(ReviewHostKind::GitHub);
        let cancel = CancelToken::new();
        let mut http = short_waits(HostHttp::new(&client, &cancel, 100));
        let started = std::time::Instant::now();
        assert_eq!(http.get(&probe()).unwrap_err(), ReviewError::RateLimited);
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1, "{reset}");
        assert!(started.elapsed() < Duration::from_secs(10), "{reset}");
    }
    // A reset time that has passed waits the one second that is always added,
    // which the short limit of this test refuses.
    let (host, seen) = counting(vec![
        Answer::status(403)
            .with_header("X-RateLimit-Remaining", "0")
            .with_header("X-RateLimit-Reset", "0"),
    ]);
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut http = short_waits(HostHttp::new(&client, &cancel, 100));
    assert_eq!(http.get(&probe()).unwrap_err(), ReviewError::RateLimited);
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn other_statuses_are_not_retried_and_the_budget_and_cancel_stop_requests() {
    for (status, code) in [
        (401, "review_host_unauthorized"),
        (403, "review_host_forbidden"),
        (404, "review_host_not_found"),
        (500, "review_host_server_error"),
        (418, "review_host_status"),
    ] {
        let (host, seen) = counting(vec![Answer::status(status)]);
        let client = host.client(ReviewHostKind::GitHub);
        let cancel = CancelToken::new();
        let mut http = short_waits(HostHttp::new(&client, &cancel, 100));
        let error = http.get(&probe()).unwrap_err();
        assert_eq!(error.code(), code);
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
    let (host, seen) = counting(vec![Answer::json(&json!({}))]);
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut http = HostHttp::new(&client, &cancel, 2);
    http.get(&probe()).expect("first");
    http.get(&probe()).expect("second");
    assert!(!http.has_budget());
    assert_eq!(http.get(&probe()).unwrap_err(), ReviewError::RequestBudget);
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
    cancel.cancel();
    let mut cancelled = HostHttp::new(&client, &cancel, 10);
    assert_eq!(cancelled.get(&probe()).unwrap_err(), ReviewError::Cancelled);
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[test]
fn an_error_never_carries_the_token_or_the_hosts_text() {
    let (host, _) = counting(vec![Answer {
        status: 500,
        headers: Vec::new(),
        body: format!("secret {TOKEN} in a body").into_bytes(),
    }]);
    let client = host.client(ReviewHostKind::GitHub);
    let cancel = CancelToken::new();
    let mut http = HostHttp::new(&client, &cancel, 10);
    let error = http.get(&probe()).unwrap_err();
    let shown = format!("{error} {error:?} {}", error.code());
    assert!(
        !shown.contains(TOKEN) && !shown.contains("secret"),
        "{shown}"
    );
}
