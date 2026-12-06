//! The two review tools' logic: draft anchoring and rules, and on-demand
//! fetches within their budgets.

use std::collections::BTreeMap;

use serde_json::json;
use uuid::Uuid;

use super::diff::render_unified_diff;
use super::folder::ReviewFolder;
use super::github_tests::sha;
use super::model::{
    ChangedFile, DiffRecord, FileStatus, MANIFEST_FORMAT, Manifest, Outcome, TreeRecord,
    VersionRecord, host_ref,
};
use super::test_host::{Answer, TestHost};
use super::tools::{
    DraftCall, DraftOperation, DraftPlan, Ledger, OnDemand, fetch_on_demand, ledger_path,
    ledger_stem, load_manifest, plan_draft, remove_ledger_files,
};
use crate::review_host::ReviewHostKind;
use crate::session::{
    DraftAuthor, DraftKind, DraftSet, DraftSide, MAX_DRAFT_BODY_BYTES, ReviewHostRef,
    ReviewStarted, ReviewState, draft_body_ok,
};
use crate::turn::CancelToken;

const BASE: &str = "a\nb\nc\n";
const HEAD: &str = "a\nB\nc\nd\n";

fn manifest() -> Manifest {
    let diff_ok = |added, removed| {
        Some(DiffRecord {
            outcome: Outcome::Stored,
            added,
            removed,
        })
    };
    Manifest {
        format: MANIFEST_FORMAT,
        review_id: Uuid::new_v4(),
        host: host_ref(
            Uuid::new_v4(),
            "work",
            ReviewHostKind::GitHub,
            "https://api.github.com",
        ),
        target_repository: "o/r".to_owned(),
        source_repository: "o/r".to_owned(),
        pull_request: 7,
        title: "t".to_owned(),
        author: "a".to_owned(),
        state: "open".to_owned(),
        base_commit: sha(1),
        head_commit: sha(2),
        total_files: Some(3),
        partial: false,
        tree: TreeRecord {
            entries: 2,
            listed: 2,
            complete: true,
        },
        diff_refs: None,
        files: vec![
            ChangedFile {
                number: 1,
                status: FileStatus::Modified,
                old_path: Some("src/lib.rs".to_owned()),
                new_path: Some("src/lib.rs".to_owned()),
                reported: None,
                base: Some(VersionRecord::stored(6)),
                head: Some(VersionRecord::stored(8)),
                diff: diff_ok(2, 1),
            },
            ChangedFile {
                number: 2,
                status: FileStatus::Added,
                old_path: None,
                new_path: Some("blob.bin".to_owned()),
                reported: None,
                base: None,
                head: Some(VersionRecord::without(Outcome::Binary)),
                diff: None,
            },
            ChangedFile {
                number: 3,
                status: FileStatus::Removed,
                old_path: Some("gone.txt".to_owned()),
                new_path: None,
                reported: None,
                base: Some(VersionRecord::stored(2)),
                head: None,
                diff: diff_ok(0, 1),
            },
        ],
    }
}

fn diffs(name: &str) -> Option<Vec<u8>> {
    match name {
        "pr/diff/0001.diff" => Some(
            render_unified_diff(
                Some("src/lib.rs"),
                Some("src/lib.rs"),
                Some(BASE.as_bytes()),
                Some(HEAD.as_bytes()),
            )
            .expect("diff")
            .text
            .into_bytes(),
        ),
        "pr/diff/0003.diff" => Some(
            render_unified_diff(Some("gone.txt"), None, Some(b"x\n"), None)
                .expect("diff")
                .text
                .into_bytes(),
        ),
        _ => None,
    }
}

fn state(drafts: Vec<DraftSet>) -> ReviewState {
    ReviewState {
        started: ReviewStarted {
            review_id: Uuid::new_v4(),
            host: ReviewHostRef {
                id: Uuid::new_v4(),
                name: "work".to_owned(),
                kind: ReviewHostKind::GitHub,
                rest_origin: "https://api.github.com".to_owned(),
            },
            target_repository: "o/r".to_owned(),
            source_repository: "o/r".to_owned(),
            pull_request: 7,
            base_commit: sha(1),
            head_commit: sha(2),
            changed_files: 3,
            total_files: Some(3),
            partial: false,
            incomplete: BTreeMap::new(),
            manifest_sha256: "0".repeat(64),
        },
        context: None,
        drafts,
        drafts_revision: 0,
        closed: None,
    }
}

fn inline(path: &str, side: DraftSide, line: u32) -> DraftCall {
    DraftCall {
        operation: DraftOperation::Add,
        draft_id: None,
        kind: Some(DraftKind::Inline),
        path: Some(path.to_owned()),
        side: Some(side),
        line: Some(line),
        start_line: None,
        body: Some("Please check this.".to_owned()),
    }
}

fn plan(call: &DraftCall, state: &ReviewState) -> Result<DraftPlan, &'static str> {
    plan_draft(call, state, &manifest(), &diffs).map_err(|refusal| refusal.code)
}

fn set(plan: Result<DraftPlan, &'static str>) -> DraftSet {
    match plan.expect("a plan") {
        DraftPlan::Set(set) => set,
        DraftPlan::Delete(_) => panic!("a set"),
    }
}

#[test]
fn an_inline_draft_must_name_a_line_the_stored_diff_shows() {
    let empty = state(Vec::new());
    // The head file is a, B, c, d: B and d are added, a and c are context.
    for line in [1, 2, 3, 4] {
        let planned = set(plan(&inline("src/lib.rs", DraftSide::Head, line), &empty));
        assert_eq!((planned.revision, planned.author), (1, DraftAuthor::Model));
        assert_eq!(planned.line, Some(line));
    }
    assert_eq!(
        plan(&inline("src/lib.rs", DraftSide::Head, 5), &empty),
        Err("line_not_in_diff")
    );
    // Only a removed line is shown on the base side: b, not a or c.
    assert!(plan(&inline("src/lib.rs", DraftSide::Base, 2), &empty).is_ok());
    assert_eq!(
        plan(&inline("src/lib.rs", DraftSide::Base, 1), &empty),
        Err("line_not_in_diff")
    );
    // A removed file has base lines only; an unknown path and a file without a
    // stored diff are refused the same way.
    assert!(plan(&inline("gone.txt", DraftSide::Base, 1), &empty).is_ok());
    assert_eq!(
        plan(&inline("gone.txt", DraftSide::Head, 1), &empty),
        Err("line_not_in_diff")
    );
    assert_eq!(
        plan(&inline("blob.bin", DraftSide::Head, 1), &empty),
        Err("line_not_in_diff")
    );
    assert_eq!(
        plan(&inline("nope.rs", DraftSide::Head, 1), &empty),
        Err("line_not_in_diff")
    );
    assert_eq!(
        plan(&inline("../escape", DraftSide::Head, 1), &empty),
        Err("line_not_in_diff")
    );
    // Line numbers start at 1.
    assert_eq!(
        plan(&inline("src/lib.rs", DraftSide::Head, 0), &empty),
        Err("invalid_request")
    );
}

#[test]
fn a_range_must_lie_in_one_hunk_and_never_run_backwards() {
    let empty = state(Vec::new());
    let mut call = inline("src/lib.rs", DraftSide::Head, 4);
    call.start_line = Some(2);
    assert_eq!(set(plan(&call, &empty)).start_line, Some(2));
    call.start_line = Some(5);
    assert_eq!(plan(&call, &empty), Err("invalid_request"));
    call.start_line = Some(99);
    assert_eq!(plan(&call, &empty), Err("invalid_request"));
    let mut backwards = inline("src/lib.rs", DraftSide::Head, 2);
    backwards.start_line = Some(3);
    assert_eq!(plan(&backwards, &empty), Err("invalid_request"));
}

#[test]
fn summaries_take_no_anchor_and_the_review_keeps_one_summary_and_100_drafts() {
    let empty = state(Vec::new());
    let summary = DraftCall {
        operation: DraftOperation::Add,
        draft_id: None,
        kind: Some(DraftKind::Summary),
        path: None,
        side: None,
        line: None,
        start_line: None,
        body: Some("Overall fine.".to_owned()),
    };
    let first = set(plan(&summary, &empty));
    assert_eq!((first.path.as_deref(), first.line), (None, None));
    let mut anchored = summary.clone();
    anchored.path = Some("src/lib.rs".to_owned());
    assert_eq!(plan(&anchored, &empty), Err("invalid_request"));
    assert_eq!(
        plan(&summary, &state(vec![first.clone()])),
        Err("summary_exists")
    );
    let many: Vec<DraftSet> = (0..100)
        .map(|_| DraftSet {
            draft_id: Uuid::new_v4(),
            ..first.clone()
        })
        .collect();
    assert_eq!(
        plan(&inline("src/lib.rs", DraftSide::Head, 2), &state(many)),
        Err("too_many_drafts")
    );
    for body in ["", "bad \u{0007} control", &"x".repeat(8 * 1024 + 1)] {
        let mut call = summary.clone();
        call.body = Some(body.to_owned());
        assert_eq!(plan(&call, &empty), Err("invalid_request"), "{body:?}");
    }
    let mut call = summary.clone();
    call.body = Some("tab\tand\nnewline are fine".to_owned());
    assert!(plan(&call, &empty).is_ok());
}

#[test]
fn a_body_with_a_bidirectional_override_or_isolate_is_refused() {
    let empty = state(Vec::new());
    let summary = |body: String| DraftCall {
        operation: DraftOperation::Add,
        draft_id: None,
        kind: Some(DraftKind::Summary),
        path: None,
        side: None,
        line: None,
        start_line: None,
        body: Some(body),
    };
    // Every embedding, override, and isolate: a body that shows the operator
    // one comment and stores another.
    for code in (0x202A_u32..=0x202E).chain(0x2066..=0x2069) {
        let character = char::from_u32(code).expect("a character");
        let body = format!("Looks fine{character}.");
        assert_eq!(
            plan(&summary(body.clone()), &empty),
            Err("invalid_request"),
            "U+{code:04X}"
        );
        assert!(!draft_body_ok(&body), "U+{code:04X}");
    }
    // Text in a right-to-left script is not refused: only the controls are.
    let mut arabic = summary("مرحبا بالعالم".to_owned());
    assert!(plan(&arabic, &empty).is_ok());
    arabic.body = Some("שלום\nworld".to_owned());
    assert!(plan(&arabic, &empty).is_ok());
}

#[test]
fn a_carriage_return_and_line_feed_pair_is_recorded_as_one_line_feed() {
    let empty = state(Vec::new());
    let mut call = DraftCall {
        operation: DraftOperation::Add,
        draft_id: None,
        kind: Some(DraftKind::Summary),
        path: None,
        side: None,
        line: None,
        start_line: None,
        body: Some("first\r\nsecond\r\n\r\nthird".to_owned()),
    };
    let planned = set(plan(&call, &empty));
    assert_eq!(planned.body, "first\nsecond\n\nthird");
    assert!(draft_body_ok(&planned.body), "the recorded body is valid");
    // A carriage return on its own, and one that follows a line feed, are not
    // a pair: both are refused.
    for body in ["lone\rreturn", "reverse\n\rpair", "trailing\r"] {
        call.body = Some(body.to_owned());
        assert_eq!(plan(&call, &empty), Err("invalid_request"), "{body:?}");
    }
    // The size limit is on the recorded body, so a pair costs one byte.
    let pairs = "a\r\n".repeat(MAX_DRAFT_BODY_BYTES / 2);
    assert!(pairs.len() > MAX_DRAFT_BODY_BYTES);
    call.body = Some(pairs);
    assert_eq!(
        set(plan(&call, &empty)).body.len(),
        MAX_DRAFT_BODY_BYTES / 2 * 2
    );
}

#[test]
fn replace_and_delete_follow_the_drafts_revision_and_owner() {
    let existing = set(plan(
        &inline("src/lib.rs", DraftSide::Head, 2),
        &state(Vec::new()),
    ));
    let state = state(vec![existing.clone()]);
    let mut replace = inline("src/lib.rs", DraftSide::Head, 3);
    replace.operation = DraftOperation::Replace;
    replace.draft_id = Some(existing.draft_id);
    let replaced = set(plan(&replace, &state));
    assert_eq!(
        (replaced.draft_id, replaced.revision),
        (existing.draft_id, 2)
    );
    // A draft keeps its kind.
    let mut other_kind = replace.clone();
    other_kind.kind = Some(DraftKind::Summary);
    other_kind.path = None;
    other_kind.side = None;
    other_kind.line = None;
    assert_eq!(plan(&other_kind, &state), Err("invalid_request"));
    // Delete.
    let delete = DraftCall {
        operation: DraftOperation::Delete,
        draft_id: Some(existing.draft_id),
        kind: None,
        path: None,
        side: None,
        line: None,
        start_line: None,
        body: None,
    };
    match plan(&delete, &state).expect("delete") {
        DraftPlan::Delete(deleted) => assert_eq!(deleted.revision, 2),
        DraftPlan::Set(_) => panic!("a delete"),
    }
    let mut unknown = delete.clone();
    unknown.draft_id = Some(Uuid::new_v4());
    assert_eq!(plan(&unknown, &state), Err("draft_not_found"));
    let mut missing = delete.clone();
    missing.draft_id = None;
    assert_eq!(plan(&missing, &state), Err("invalid_request"));
    // The operator's edit is final for the model.
    let mut edited = existing;
    edited.author = DraftAuthor::Operator;
    edited.revision = 2;
    let owned = super::tools_tests::state(vec![edited.clone()]);
    let mut change = replace;
    change.draft_id = Some(edited.draft_id);
    assert_eq!(plan(&change, &owned), Err("draft_operator_owned"));
    let mut remove = delete;
    remove.draft_id = Some(edited.draft_id);
    assert_eq!(plan(&remove, &owned), Err("draft_operator_owned"));
}

#[test]
fn the_manifest_must_match_the_digest_the_review_started_with() {
    let data = tempfile::tempdir().expect("data");
    let (mut folder, path) =
        ReviewFolder::create(&data.path().join("reviews-v1"), Uuid::new_v4()).expect("folder");
    let bytes = manifest().to_bytes().expect("bytes");
    folder.write("review.json", &bytes).expect("write");
    let digest = crate::session::sha256_hex(&bytes);
    assert!(load_manifest(&folder, &digest).is_ok());
    assert_eq!(
        load_manifest(&folder, &"f".repeat(64)).unwrap_err().code,
        "review_unavailable"
    );
    drop(folder);
    let _ = super::folder::delete_folder(&path);
}

// ---------------------------------------------------------------------------
// On-demand fetches
// ---------------------------------------------------------------------------

struct Fixture {
    host: TestHost,
    root: std::path::PathBuf,
    id: Uuid,
    folder: ReviewFolder,
    _data: tempfile::TempDir,
}

fn fixture(extra: Vec<(String, Answer)>) -> Fixture {
    fixture_with_tree(b"src/a.rs\nbig.bin\nsub/dir/file.rs\n", extra)
}

fn fixture_with_tree(tree: &[u8], extra: Vec<(String, Answer)>) -> Fixture {
    let data = tempfile::tempdir().expect("data");
    let root = data.path().join("reviews-v1");
    let id = Uuid::new_v4();
    let (mut folder, _path) = ReviewFolder::create(&root, id).expect("folder");
    folder.write("pr/tree.txt", tree).expect("tree");
    let mut table: std::collections::HashMap<String, Answer> = extra.into_iter().collect();
    table.insert(
        format!("/repos/o/r/contents/src/a.rs?ref={}", sha(2)),
        Answer::json(&json!({"type": "file", "sha": sha(5), "size": 6})),
    );
    table.insert(
        format!("/repos/o/r/git/blobs/{}", sha(5)),
        Answer::bytes(b"hello\n"),
    );
    let host = TestHost::start(move |target| {
        table
            .get(target)
            .cloned()
            .unwrap_or_else(|| Answer::status(404))
    });
    Fixture {
        host,
        root,
        id,
        folder,
        _data: data,
    }
}

fn fetch(fixture: &mut Fixture, path: &str) -> Result<super::tools::Fetch, &'static str> {
    let client = fixture.host.client(ReviewHostKind::GitHub);
    let manifest = manifest();
    let cancel = CancelToken::new();
    let ledger = ledger_path(&fixture.root, fixture.id);
    fetch_on_demand(
        OnDemand {
            folder: &mut fixture.folder,
            manifest: &manifest,
            client: &client,
            ledger_path: &ledger,
            cancel: &cancel,
        },
        path,
    )
    .map_err(|refusal| refusal.code)
}

#[test]
fn an_on_demand_fetch_needs_a_listed_path_and_stores_it_once() {
    let mut fixture = fixture(Vec::new());
    for path in [
        "src/other.rs",
        "../etc/passwd",
        "src/a.rs\nbig.bin",
        "/abs",
        "",
    ] {
        assert_eq!(
            fetch(&mut fixture, path),
            Err("path_not_in_tree"),
            "{path:?}"
        );
    }
    assert!(
        fixture.host.targets().is_empty(),
        "an unlisted path sends nothing"
    );
    let stored = fetch(&mut fixture, "src/a.rs").expect("fetch");
    assert_eq!(stored.relative, "fetched/src/a.rs");
    assert!(!stored.already);
    assert_eq!(
        fixture.folder.read("fetched/src/a.rs", 100).expect("read"),
        b"hello\n"
    );
    let requests = fixture.host.targets().len();
    let again = fetch(&mut fixture, "src/a.rs").expect("again");
    assert!(again.already);
    assert_eq!(fixture.host.targets().len(), requests, "no second request");
    let ledger = Ledger::load(&ledger_path(&fixture.root, fixture.id)).expect("ledger");
    assert_eq!((ledger.calls, ledger.bytes, ledger.paths.len()), (1, 6, 1));
}

#[test]
fn a_path_over_the_recorded_limit_is_refused_before_the_host_or_the_ledger_is_touched() {
    let mut fixture = fixture(Vec::new());
    let long = format!("{}/a.rs", "d".repeat(253));
    assert!(long.len() > 256);
    // The length is checked before the tree is read, so the path need not be listed.
    assert_eq!(fetch(&mut fixture, &long), Err("unportable_path"));
    assert!(fixture.host.targets().is_empty());
    assert!(!ledger_path(&fixture.root, fixture.id).exists());
    // At the limit a listed path still goes through the normal checks.
    let exact = format!("{}/a.rs", "d".repeat(251));
    assert_eq!(exact.len(), 256);
    assert_eq!(fetch(&mut fixture, &exact), Err("path_not_in_tree"));
}

#[test]
fn a_404_tells_the_model_the_token_may_not_see_the_repository() {
    let mut fixture = fixture(Vec::new());
    let client = fixture.host.client(ReviewHostKind::GitHub);
    let manifest = manifest();
    let cancel = CancelToken::new();
    let ledger = ledger_path(&fixture.root, fixture.id);
    let refusal = fetch_on_demand(
        OnDemand {
            folder: &mut fixture.folder,
            manifest: &manifest,
            client: &client,
            ledger_path: &ledger,
            cancel: &cancel,
        },
        "big.bin",
    )
    .expect_err("the host answers 404");
    assert_eq!(refusal.code, "review_host_not_found");
    assert!(
        refusal.text.contains("token cannot see the repository"),
        "{}",
        refusal.text
    );
}

#[test]
fn the_call_and_byte_budgets_stop_fetches_and_failed_calls_count() {
    let mut fixture = fixture(Vec::new());
    let ledger = ledger_path(&fixture.root, fixture.id);
    // A path the host answers 404 for still counts as a call.
    assert_eq!(fetch(&mut fixture, "big.bin"), Err("review_host_not_found"));
    assert_eq!(Ledger::load(&ledger).expect("ledger").calls, 1);
    Ledger {
        calls: 500,
        bytes: 0,
        paths: Vec::new(),
    }
    .save(&ledger)
    .expect("save");
    assert_eq!(fetch(&mut fixture, "src/a.rs"), Err("review_fetch_limit"));
    Ledger {
        calls: 1,
        bytes: 64 * 1024 * 1024,
        paths: Vec::new(),
    }
    .save(&ledger)
    .expect("save");
    assert_eq!(fetch(&mut fixture, "src/a.rs"), Err("review_fetch_limit"));
    // A damaged ledger refuses instead of resetting the budget.
    std::fs::write(&ledger, b"not json").expect("damage");
    assert_eq!(fetch(&mut fixture, "src/a.rs"), Err("review_unavailable"));
}

#[test]
fn a_file_thirty_components_deep_is_fetched_through_the_contents_request() {
    // `repos/o/r/contents/` and 30 components are 34 segments of one request.
    let deep = (0..29)
        .map(|index| format!("d{index}"))
        .chain(["f.rs".to_owned()])
        .collect::<Vec<_>>()
        .join("/");
    assert_eq!(deep.split('/').count(), 30);
    let mut fixture = fixture_with_tree(
        format!("{deep}\n").as_bytes(),
        vec![(
            format!("/repos/o/r/contents/{deep}?ref={}", sha(2)),
            Answer::json(&json!({"type": "file", "sha": sha(5), "size": 6})),
        )],
    );
    let stored = fetch(&mut fixture, &deep).expect("the deepest path is fetched");
    assert_eq!(stored.relative, format!("fetched/{deep}"));
    assert_eq!(
        fixture.folder.read(&stored.relative, 100).expect("read"),
        b"hello\n"
    );
}

#[test]
fn a_second_distinct_file_replaces_the_ledger_the_first_wrote_and_both_are_counted() {
    // Every fetch saves the ledger twice, so the second file saves over a ledger
    // that exists, as the first file's own second save already does.
    let mut fixture = fixture(vec![
        (
            format!("/repos/o/r/contents/sub/dir/file.rs?ref={}", sha(2)),
            Answer::json(&json!({"type": "file", "sha": sha(6), "size": 3})),
        ),
        (
            format!("/repos/o/r/git/blobs/{}", sha(6)),
            Answer::bytes(b"hi\n"),
        ),
    ]);
    let ledger = ledger_path(&fixture.root, fixture.id);
    fetch(&mut fixture, "src/a.rs").expect("the first file");
    assert!(ledger.exists(), "the first fetch wrote the ledger");
    fetch(&mut fixture, "sub/dir/file.rs").expect("the second file");
    let counted = Ledger::load(&ledger).expect("ledger");
    let mut paths = counted.paths.clone();
    paths.sort();
    assert_eq!(
        (counted.calls, counted.bytes, paths),
        (
            2,
            9,
            vec!["src/a.rs".to_owned(), "sub/dir/file.rs".to_owned()]
        )
    );
    assert_eq!(
        fixture
            .folder
            .read("fetched/sub/dir/file.rs", 100)
            .expect("read"),
        b"hi\n"
    );
}

#[test]
fn a_file_stored_before_a_failed_ledger_save_is_counted_by_the_retry_when_its_bytes_match() {
    let mut fixture = fixture(Vec::new());
    let ledger = ledger_path(&fixture.root, fixture.id);
    // The state a failed second save leaves: the call counted, the file stored,
    // the file and its bytes not in the ledger.
    fixture
        .folder
        .write("fetched/src/a.rs", b"hello\n")
        .expect("stored by the earlier call");
    let stored = fetch(&mut fixture, "src/a.rs").expect("the retry counts the file");
    assert!(!stored.already);
    let counted = Ledger::load(&ledger).expect("ledger");
    assert_eq!(
        (counted.calls, counted.bytes, counted.paths),
        (1, 6, vec!["src/a.rs".to_owned()])
    );
    assert_eq!(
        fixture.folder.read("fetched/src/a.rs", 100).expect("read"),
        b"hello\n"
    );
    assert!(fetch(&mut fixture, "src/a.rs").expect("again").already);
}

#[test]
fn a_different_file_at_the_fetched_path_is_never_adopted_or_replaced() {
    let mut fixture = fixture(Vec::new());
    let ledger = ledger_path(&fixture.root, fixture.id);
    // Something the model wrote there, or an earlier fetch of other bytes.
    fixture
        .folder
        .write("fetched/src/a.rs", b"mine\n")
        .expect("other bytes");
    assert_eq!(fetch(&mut fixture, "src/a.rs"), Err("review_unavailable"));
    assert_eq!(
        fixture.folder.read("fetched/src/a.rs", 100).expect("read"),
        b"mine\n"
    );
    let counted = Ledger::load(&ledger).expect("ledger");
    assert_eq!((counted.bytes, counted.paths.len()), (0, 0));
}

#[test]
fn a_fetch_while_another_holds_the_ledger_is_busy_and_sends_nothing() {
    let mut fixture = fixture(Vec::new());
    let ledger = ledger_path(&fixture.root, fixture.id);
    let held = Ledger::lock(&ledger).expect("the first call takes the lock");
    assert_eq!(
        Ledger::lock(&ledger)
            .map(|_| ())
            .map_err(|refusal| refusal.code),
        Err("review_busy")
    );
    assert_eq!(fetch(&mut fixture, "src/a.rs"), Err("review_busy"));
    assert!(
        fixture.host.targets().is_empty(),
        "a busy call sends nothing"
    );
    assert!(!ledger.exists(), "a busy call changes no ledger");
    drop(held);
    assert!(fetch(&mut fixture, "src/a.rs").is_ok());
    let counted = Ledger::load(&ledger).expect("ledger");
    assert_eq!((counted.calls, counted.bytes), (1, 6));
}

#[test]
fn a_ledger_that_cannot_be_replaced_leaves_no_temporary_file() {
    let data = tempfile::tempdir().expect("data");
    let ledger = data.path().join("review.ledger");
    // A folder where the ledger goes: the write succeeds and the rename fails.
    std::fs::create_dir(&ledger).expect("blocker");
    assert!(Ledger::default().save(&ledger).is_err());
    assert!(!data.path().join("review.ledger.tmp").exists());
}

#[test]
fn every_ledger_file_is_removed_and_one_that_cannot_be_is_reported() {
    let data = tempfile::tempdir().expect("data");
    let id = Uuid::new_v4();
    let ledger = ledger_path(data.path(), id);
    let files = [
        ledger.clone(),
        ledger.with_extension("ledger.tmp"),
        ledger.with_extension("ledger.lock"),
    ];
    for file in &files {
        std::fs::write(file, b"x").expect("file");
    }
    assert!(remove_ledger_files(data.path(), id));
    assert!(files.iter().all(|file| !file.exists()));
    assert!(remove_ledger_files(data.path(), id), "nothing left is fine");
    // A temporary entry that cannot be removed as a file is reported, and the
    // others still go.
    std::fs::create_dir(&files[1]).expect("blocker");
    std::fs::write(&files[0], b"x").expect("ledger");
    assert!(!remove_ledger_files(data.path(), id));
    assert!(!files[0].exists());
}

#[test]
fn only_the_three_ledger_endings_name_a_review() {
    let id = Uuid::new_v4().to_string();
    for ending in [".ledger", ".ledger.tmp", ".ledger.lock"] {
        assert_eq!(ledger_stem(&format!("{id}{ending}")), Some(id.as_str()));
    }
    for name in [id.as_str(), "x.ledger.old", "x.ledgers", ".lock"] {
        assert_eq!(ledger_stem(name), None, "{name}");
    }
}

#[test]
fn a_fetched_file_that_is_not_small_text_is_reported_by_outcome_and_not_stored() {
    let mut fixture = fixture(vec![
        (
            format!("/repos/o/r/contents/big.bin?ref={}", sha(2)),
            Answer::json(&json!({"type": "file", "sha": sha(6), "size": 3})),
        ),
        (
            format!("/repos/o/r/git/blobs/{}", sha(6)),
            Answer::bytes(b"\0\0\0"),
        ),
        (
            format!("/repos/o/r/contents/sub/dir/file.rs?ref={}", sha(2)),
            Answer::json(&json!({"type": "symlink", "sha": sha(7), "target": "x"})),
        ),
    ]);
    assert_eq!(fetch(&mut fixture, "big.bin"), Err("binary"));
    assert_eq!(fetch(&mut fixture, "sub/dir/file.rs"), Err("link"));
    assert!(fixture.folder.read("fetched/big.bin", 10).is_err());
}
