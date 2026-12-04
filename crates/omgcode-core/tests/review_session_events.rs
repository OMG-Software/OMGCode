//! The review events of a session journal (ADR-0144): recorded, replayed, and
//! refused when the limits or the order they rely on are broken.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use omgcode_core::control::ReviewCloseReason;
use omgcode_core::policy::WorkspaceId;
use omgcode_core::review_host::ReviewHostKind;
use omgcode_core::session::{
    DraftAuthor, DraftDeleted, DraftKind, DraftSet, DraftSide, MAX_DRAFT_BODY_BYTES, MAX_DRAFTS,
    MessageRole, ReviewEntry, ReviewHostRef, ReviewStarted, SessionError, SessionInspection,
    SessionJournal, TranscriptEntryKind,
};
use serde_json::Value;
use tempfile::TempDir;
use uuid::Uuid;

const COMMIT_A: &str = "0123456789abcdef0123456789abcdef01234567";
const COMMIT_B: &str = "89abcdef0123456789abcdef0123456789abcdef";
const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Review {
    _temporary: TempDir,
    root: PathBuf,
    id: Uuid,
    journal: SessionJournal,
}

fn started(id: Uuid) -> ReviewStarted {
    ReviewStarted {
        review_id: id,
        host: ReviewHostRef {
            id: Uuid::new_v4(),
            name: "acme-github".to_owned(),
            kind: ReviewHostKind::GitHub,
            rest_origin: "https://api.github.com".to_owned(),
        },
        target_repository: "acme/widgets".to_owned(),
        source_repository: "fork/widgets".to_owned(),
        pull_request: 17,
        base_commit: COMMIT_A.to_owned(),
        head_commit: COMMIT_B.to_owned(),
        changed_files: 3,
        total_files: Some(1200),
        partial: true,
        incomplete: BTreeMap::from([("binary".to_owned(), 1)]),
        manifest_sha256: DIGEST.to_owned(),
    }
}

fn review() -> Review {
    let temporary = TempDir::new().expect("temporary directory");
    let root = temporary.path().join("app-data");
    let folder = temporary.path().join("review-folder");
    fs::create_dir_all(&folder).expect("folder");
    let id = Uuid::new_v4();
    let workspace = WorkspaceId::from_str(&id.to_string()).expect("workspace identifier");
    let journal =
        SessionJournal::create_with_workspace_id(&root, &folder, "acme/widgets#17", workspace)
            .expect("session");
    Review {
        _temporary: temporary,
        root,
        id,
        journal,
    }
}

fn inline(draft_id: Uuid, revision: u64, author: DraftAuthor, line: u32) -> DraftSet {
    DraftSet {
        draft_id,
        revision,
        author,
        kind: DraftKind::Inline,
        path: Some("src/lib.rs".to_owned()),
        side: Some(DraftSide::Head),
        line: Some(line),
        start_line: None,
        body: format!("comment on line {line}"),
    }
}

fn summary(draft_id: Uuid) -> DraftSet {
    DraftSet {
        draft_id,
        revision: 1,
        author: DraftAuthor::Model,
        kind: DraftKind::Summary,
        path: None,
        side: None,
        line: None,
        start_line: None,
        body: "Looks reasonable overall.".to_owned(),
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, SessionError>) {
    assert!(
        matches!(result, Err(SessionError::InvalidValue(_))),
        "expected a refusal, got {result:?}"
    );
}

fn started_review() -> Review {
    let mut review = review();
    let record = started(review.id);
    review
        .journal
        .record_review_started(record)
        .expect("started");
    review
}

/// The whole life of a review, replayed from the journal after a reopen.
#[test]
fn a_review_is_recorded_and_replayed() {
    let mut review = started_review();
    review
        .journal
        .record_review_context("[untrusted]\nPR context", true)
        .expect("context");
    let first = Uuid::new_v4();
    assert_eq!(
        review
            .journal
            .record_review_draft(inline(first, 1, DraftAuthor::Model, 7))
            .expect("added"),
        1
    );
    let note = Uuid::new_v4();
    review
        .journal
        .record_review_draft(summary(note))
        .expect("summary");
    let mut edited = inline(first, 2, DraftAuthor::Operator, 7);
    edited.body = "operator wording".to_owned();
    assert_eq!(
        review.journal.record_review_draft(edited).expect("edited"),
        3
    );
    assert_eq!(
        review
            .journal
            .record_review_draft_deleted(DraftDeleted {
                draft_id: note,
                revision: 2,
                author: DraftAuthor::Model,
            })
            .expect("deleted"),
        4
    );
    review
        .journal
        .record_review_closed(ReviewCloseReason::Removed, true)
        .expect("closed");
    let path = review.journal.path().to_path_buf();
    let before = review.journal.snapshot().clone();
    drop(review.journal);

    let reopened = SessionJournal::open(&path).expect("replay");
    assert_eq!(reopened.snapshot(), &before);
    let state = reopened.review().expect("review state");
    assert_eq!(state.started.pull_request, 17);
    assert_eq!(state.drafts.len(), 1);
    assert_eq!(state.drafts[0].body, "operator wording");
    assert_eq!(state.drafts[0].author, DraftAuthor::Operator);
    assert_eq!(state.drafts_revision, 4);
    assert!(state.closed.is_some_and(|closed| closed.folder_deleted));
    assert_eq!(reopened.snapshot().messages.len(), 1);
    assert_eq!(reopened.snapshot().messages[0].role, MessageRole::User);
    // Inspecting takes no lock, but a second writer would be refused.
    drop(reopened);

    let inspection = SessionInspection::inspect(&path).expect("inspect");
    assert_eq!(inspection.workspace_id, review.id);
    let entries = inspection.entries;
    let kinds: Vec<&str> = entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            TranscriptEntryKind::Review { event } => Some(match event {
                ReviewEntry::Started { .. } => "started",
                ReviewEntry::Context { .. } => "context",
                ReviewEntry::DraftSet { .. } => "draft_set",
                ReviewEntry::DraftDeleted { .. } => "draft_deleted",
                ReviewEntry::Closed { .. } => "closed",
            }),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "started",
            "context",
            "draft_set",
            "draft_set",
            "draft_set",
            "draft_deleted",
            "closed"
        ]
    );
}

#[test]
fn review_started_must_be_first_once_and_name_its_own_workspace() {
    let mut review = review();
    let mut other = started(Uuid::new_v4());
    refused(review.journal.record_review_started(other.clone()));
    other.review_id = review.id;
    other.head_commit = "not-a-commit".to_owned();
    refused(review.journal.record_review_started(other.clone()));
    other.head_commit = COMMIT_B.to_owned();
    other.manifest_sha256 = "short".to_owned();
    refused(review.journal.record_review_started(other.clone()));
    other.manifest_sha256 = DIGEST.to_owned();
    other.incomplete = BTreeMap::from([("surprise".to_owned(), 1)]);
    refused(review.journal.record_review_started(other.clone()));
    other.incomplete = BTreeMap::from([("binary".to_owned(), 9)]);
    refused(review.journal.record_review_started(other.clone()));
    other.incomplete = BTreeMap::new();
    other.total_files = Some(2);
    refused(review.journal.record_review_started(other.clone()));
    other.total_files = None;
    other.pull_request = 0;
    refused(review.journal.record_review_started(other.clone()));
    other.pull_request = 17;
    review
        .journal
        .record_review_started(other.clone())
        .expect("started");
    refused(review.journal.record_review_started(other));
    // Nothing was written by a refusal: the journal reopens cleanly.
    let path = review.journal.path().to_path_buf();
    drop(review.journal);
    SessionJournal::open(&path).expect("reopen");
}

#[test]
fn drafts_and_context_need_a_started_review() {
    let mut review = review();
    refused(review.journal.record_review_draft(summary(Uuid::new_v4())));
    refused(review.journal.record_review_context("text", true));
    refused(
        review
            .journal
            .record_review_closed(ReviewCloseReason::Removed, false),
    );
}

#[test]
fn the_context_is_the_first_message_and_only_once() {
    let mut review = started_review();
    refused(review.journal.record_review_context("", true));
    let too_long = "x".repeat(16 * 1024 + 1);
    refused(review.journal.record_review_context(&too_long, true));
    refused(review.journal.record_review_context("bell\u{7}", true));
    review
        .journal
        .record_review_context(&"y".repeat(16 * 1024), false)
        .expect("exactly 16 KiB fits");
    refused(review.journal.record_review_context("again", true));
    let state = review.journal.review().expect("state");
    assert_eq!(
        state.context.as_ref().map(|context| context.complete),
        Some(false)
    );

    let mut late = started_review();
    late.journal
        .record_message(MessageRole::User, "first prompt")
        .expect("message");
    refused(late.journal.record_review_context("too late", true));
}

#[test]
fn draft_bodies_and_lines_are_checked() {
    let mut review = started_review();
    let id = Uuid::new_v4();
    let mut draft = inline(id, 1, DraftAuthor::Model, 5);
    for body in ["", "carriage\rreturn", "bell\u{7}", "nul\0"] {
        draft.body = body.to_owned();
        refused(review.journal.record_review_draft(draft.clone()));
    }
    draft.body = "x".repeat(MAX_DRAFT_BODY_BYTES + 1);
    refused(review.journal.record_review_draft(draft.clone()));
    draft.body = "tab\tand\nnewline are fine".to_owned();
    for line in [0, 6] {
        let mut bad = draft.clone();
        bad.line = Some(5);
        bad.start_line = Some(line);
        refused(review.journal.record_review_draft(bad));
    }
    let mut no_path = draft.clone();
    no_path.path = None;
    refused(review.journal.record_review_draft(no_path));
    let mut no_side = draft.clone();
    no_side.side = None;
    refused(review.journal.record_review_draft(no_side));
    let mut zero = draft.clone();
    zero.line = Some(0);
    refused(review.journal.record_review_draft(zero));
    let mut range = draft.clone();
    range.start_line = Some(3);
    review.journal.record_review_draft(range).expect("a range");
    let mut stray = summary(Uuid::new_v4());
    stray.path = Some("src/lib.rs".to_owned());
    refused(review.journal.record_review_draft(stray));
    let mut full = draft;
    full.draft_id = Uuid::new_v4();
    full.body = "x".repeat(MAX_DRAFT_BODY_BYTES);
    review
        .journal
        .record_review_draft(full)
        .expect("exactly 8 KiB fits");
}

#[test]
fn a_review_holds_one_summary_and_one_hundred_drafts() {
    let mut review = started_review();
    review
        .journal
        .record_review_draft(summary(Uuid::new_v4()))
        .expect("summary");
    refused(review.journal.record_review_draft(summary(Uuid::new_v4())));
    for line in 1..u32::try_from(MAX_DRAFTS).expect("limit") {
        review
            .journal
            .record_review_draft(inline(Uuid::new_v4(), 1, DraftAuthor::Model, line))
            .expect("within the limit");
    }
    assert_eq!(
        review.journal.review().expect("state").drafts.len(),
        MAX_DRAFTS
    );
    refused(
        review
            .journal
            .record_review_draft(inline(Uuid::new_v4(), 1, DraftAuthor::Model, 500)),
    );
    // A deletion makes room again.
    let first = review.journal.review().expect("state").drafts[1].clone();
    review
        .journal
        .record_review_draft_deleted(DraftDeleted {
            draft_id: first.draft_id,
            revision: first.revision + 1,
            author: DraftAuthor::Model,
        })
        .expect("deleted");
    review
        .journal
        .record_review_draft(inline(Uuid::new_v4(), 1, DraftAuthor::Model, 501))
        .expect("room again");
}

#[test]
fn revisions_follow_one_another_and_the_model_leaves_operator_edits_alone() {
    let mut review = started_review();
    let id = Uuid::new_v4();
    review
        .journal
        .record_review_draft(inline(id, 1, DraftAuthor::Model, 4))
        .expect("added");
    // Wrong revisions, a new draft that claims a later revision, a changed kind.
    refused(
        review
            .journal
            .record_review_draft(inline(id, 1, DraftAuthor::Model, 4)),
    );
    refused(
        review
            .journal
            .record_review_draft(inline(id, 3, DraftAuthor::Model, 4)),
    );
    refused(
        review
            .journal
            .record_review_draft(inline(Uuid::new_v4(), 2, DraftAuthor::Model, 4)),
    );
    let mut changed_kind = summary(id);
    changed_kind.revision = 2;
    refused(review.journal.record_review_draft(changed_kind));
    refused(review.journal.record_review_draft_deleted(DraftDeleted {
        draft_id: Uuid::new_v4(),
        revision: 2,
        author: DraftAuthor::Model,
    }));
    // The model may revise its own draft, the operator edits it, and then the
    // model can neither replace nor delete it.
    review
        .journal
        .record_review_draft(inline(id, 2, DraftAuthor::Model, 4))
        .expect("model revision");
    review
        .journal
        .record_review_draft(inline(id, 3, DraftAuthor::Operator, 4))
        .expect("operator edit");
    refused(
        review
            .journal
            .record_review_draft(inline(id, 4, DraftAuthor::Model, 4)),
    );
    refused(review.journal.record_review_draft_deleted(DraftDeleted {
        draft_id: id,
        revision: 4,
        author: DraftAuthor::Model,
    }));
    review
        .journal
        .record_review_draft_deleted(DraftDeleted {
            draft_id: id,
            revision: 4,
            author: DraftAuthor::Operator,
        })
        .expect("the operator may delete it");
}

#[test]
fn a_closed_review_takes_no_turn_message_draft_or_second_closing() {
    let mut review = started_review();
    let id = Uuid::new_v4();
    review
        .journal
        .record_review_draft(inline(id, 1, DraftAuthor::Model, 4))
        .expect("added");
    review.journal.start_turn().expect("turn");
    refused(
        review
            .journal
            .record_review_closed(ReviewCloseReason::Removed, false),
    );
    let request = review.journal.snapshot().active_turn.expect("active");
    review.journal.complete_turn(request).expect("completed");
    review
        .journal
        .record_review_closed(ReviewCloseReason::HostRemoved, false)
        .expect("closed");
    refused(review.journal.start_turn());
    refused(review.journal.record_message(MessageRole::User, "hello"));
    refused(
        review
            .journal
            .record_review_draft(inline(Uuid::new_v4(), 1, DraftAuthor::Model, 9)),
    );
    refused(review.journal.record_review_draft_deleted(DraftDeleted {
        draft_id: id,
        revision: 2,
        author: DraftAuthor::Operator,
    }));
    refused(
        review
            .journal
            .record_review_closed(ReviewCloseReason::Removed, true),
    );
    // The history stays: it can be archived and restored, and it reopens.
    review.journal.archive().expect("archived");
    review.journal.restore().expect("restored");
    let path = review.journal.path().to_path_buf();
    drop(review.journal);
    let reopened = SessionJournal::open(&path).expect("reopen");
    assert!(reopened.review().expect("state").closed.is_some());
}

/// A journal edited by hand is refused: a review event that the writer would
/// have refused cannot be slipped in.
#[test]
fn a_hand_edited_journal_with_a_review_event_out_of_order_is_refused() {
    let mut review = started_review();
    review
        .journal
        .record_review_draft(summary(Uuid::new_v4()))
        .expect("summary");
    let path = review.journal.path().to_path_buf();
    drop(review.journal);
    let text = fs::read_to_string(&path).expect("journal");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);

    // The draft before review.started.
    let reordered = [lines[0], lines[2], lines[1]].join("\n") + "\n";
    fs::write(&path, reordered).expect("rewrite");
    assert!(SessionJournal::open(&path).is_err());

    // The same event twice is refused by the sequence and identifier rules,
    // and a second summary by the draft rules.
    let mut duplicate: Value = serde_json::from_str(lines[2]).expect("event");
    duplicate["seq"] = Value::from(3);
    duplicate["event_id"] = Value::from(Uuid::new_v4().to_string());
    duplicate["payload"]["draft_id"] = Value::from(Uuid::new_v4().to_string());
    let second_summary = format!("{}\n{}\n{}\n{duplicate}\n", lines[0], lines[1], lines[2]);
    fs::write(&path, second_summary).expect("rewrite");
    assert!(SessionJournal::open(&path).is_err());

    // The original still opens.
    fs::write(&path, text).expect("restore");
    SessionJournal::open(&path).expect("original");
}

#[test]
fn review_events_are_refused_in_an_older_schema() {
    let mut review = started_review();
    let path = review.journal.path().to_path_buf();
    review
        .journal
        .record_review_context("context", true)
        .expect("context");
    drop(review.journal);
    let text = fs::read_to_string(&path).expect("journal");
    let downgraded: String = text
        .lines()
        .map(|line| line.replace("\"schema_version\":3", "\"schema_version\":2") + "\n")
        .collect();
    fs::write(&path, downgraded).expect("rewrite");
    assert!(SessionJournal::open(Path::new(&path)).is_err());
    let _ = &review.root;
}
