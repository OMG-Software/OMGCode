//! A review skill bound in `session.started` (ADR-0142): recorded with the
//! session, kept on reopen, and refused when a journal carries a bad one.

use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use omgcode_core::policy::WorkspaceId;
use omgcode_core::session::{ReviewSkillBinding, SessionError, SessionJournal};
use omgcode_core::skills::SkillName;
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// One change to a journal's first event before it is opened again.
type EventEdit = Box<dyn FnOnce(&mut Value)>;

fn setup() -> (TempDir, PathBuf, PathBuf) {
    let temporary = TempDir::new().expect("temporary directory");
    let root = temporary.path().join("app-data");
    let workspace = temporary.path().join("review-folder");
    fs::create_dir_all(&workspace).expect("workspace directory");
    (temporary, root, workspace)
}

fn workspace_id() -> WorkspaceId {
    WorkspaceId::from_str(&Uuid::new_v4().to_string()).expect("workspace identifier")
}

fn binding() -> ReviewSkillBinding {
    ReviewSkillBinding::new(
        Uuid::new_v4(),
        SkillName::new("pull-request-review").expect("name"),
        DIGEST.to_owned(),
    )
    .expect("binding")
}

fn first_event(path: &Path) -> Value {
    let text = fs::read_to_string(path).expect("journal text");
    serde_json::from_str(text.lines().next().expect("first line")).expect("first event")
}

/// Rewrite the journal's only event and try to open it.
fn reopen_with(path: &Path, edit: impl FnOnce(&mut Value)) -> Result<SessionJournal, SessionError> {
    let mut event = first_event(path);
    edit(&mut event);
    let mut bytes = serde_json::to_vec(&event).expect("event");
    bytes.push(b'\n');
    fs::write(path, bytes).expect("rewrite");
    SessionJournal::open(path)
}

#[test]
fn given_a_binding_when_the_session_is_created_then_session_started_records_it_and_reopen_keeps_it()
{
    let (_temporary, root, workspace) = setup();
    let bound = binding();
    let journal = SessionJournal::create_with_review_skill(
        &root,
        &workspace,
        "owner/repo#1",
        workspace_id(),
        bound.clone(),
    )
    .expect("create a bound session");
    assert_eq!(journal.snapshot().review_skill.as_ref(), Some(&bound));
    let path = journal.path().to_path_buf();
    drop(journal);

    let event = first_event(&path);
    assert_eq!(event["type"], "session.started");
    assert_eq!(event["schema_version"], 3);
    assert_eq!(
        event["payload"]["review_skill"],
        json!({
            "skill_id": bound.skill_id(),
            "name": "pull-request-review",
            "skill_md_sha256": DIGEST,
        })
    );
    let reopened = SessionJournal::open(&path).expect("reopen");
    assert_eq!(reopened.snapshot().review_skill.as_ref(), Some(&bound));
}

#[test]
fn given_a_session_without_a_binding_when_created_then_session_started_has_no_field() {
    let (_temporary, root, workspace) = setup();
    let journal = SessionJournal::create(&root, &workspace, "Plain").expect("create");
    assert!(journal.snapshot().review_skill.is_none());
    let path = journal.path().to_path_buf();
    drop(journal);
    assert!(first_event(&path)["payload"].get("review_skill").is_none());
    let snapshot = serde_json::to_value(SessionJournal::open(&path).expect("reopen").snapshot())
        .expect("snapshot JSON");
    assert!(snapshot.get("review_skill").is_none());
}

#[test]
fn given_a_tampered_binding_when_the_journal_is_opened_then_it_is_refused() {
    let edits: Vec<EventEdit> = vec![
        Box::new(|event| {
            event["payload"]["review_skill"]["skill_md_sha256"] = json!(DIGEST.to_uppercase());
        }),
        Box::new(|event| {
            event["payload"]["review_skill"]["skill_md_sha256"] = json!("abc");
        }),
        Box::new(|event| event["payload"]["review_skill"]["skill_id"] = json!(Uuid::nil())),
        Box::new(|event| event["payload"]["review_skill"]["name"] = json!("Bad Name")),
        Box::new(|event| event["payload"]["review_skill"]["purpose"] = json!("review")),
        Box::new(|event| event["payload"]["review_skill"] = json!("pull-request-review")),
        // A binding never appears in an older journal.
        Box::new(|event| event["schema_version"] = json!(2)),
    ];
    for (index, edit) in edits.into_iter().enumerate() {
        let (_temporary, root, workspace) = setup();
        let journal = SessionJournal::create_with_review_skill(
            &root,
            &workspace,
            "owner/repo#1",
            workspace_id(),
            binding(),
        )
        .expect("create");
        let path = journal.path().to_path_buf();
        drop(journal);
        let result = reopen_with(&path, edit);
        assert!(
            matches!(result, Err(SessionError::InvalidJournal(_))),
            "edit {index}: {:?}",
            result.err()
        );
    }
}

#[test]
fn given_an_unbound_version_2_journal_when_opened_then_it_still_opens() {
    let (_temporary, root, workspace) = setup();
    let journal = SessionJournal::create(&root, &workspace, "Plain").expect("create");
    let path = journal.path().to_path_buf();
    drop(journal);
    let reopened = reopen_with(&path, |event| event["schema_version"] = json!(2))
        .expect("an older journal without a binding opens");
    assert!(reopened.snapshot().review_skill.is_none());
}
