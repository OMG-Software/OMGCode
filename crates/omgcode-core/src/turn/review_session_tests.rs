//! A review session's turn runtime: the two tools it adds, the fixed rules of
//! its workspace, and the close. Run against a started review (loopback
//! GitHub, the real settings journal, and the real native credential store).

use std::cell::Cell;

use serde_json::{Value, json};

use super::*;
use crate::control::ReviewCloseReason;
use crate::review::start_tests::{ADDRESS, Fixture, github_fixture, journals, start};

struct Open {
    fixture: Fixture,
    review: WorkspaceId,
    session: Uuid,
    journal: SessionJournal,
}

fn open_review() -> Open {
    let fixture = github_fixture();
    let started = start(&fixture, ADDRESS, &CancelToken::new(), |_| Ok(())).expect("started");
    let path = journals(&fixture.data.join("sessions"))
        .pop()
        .expect("session journal");
    let journal = SessionJournal::open(&path).expect("journal");
    Open {
        fixture,
        review: WorkspaceId::from_uuid(started.review_id).expect("id"),
        session: started.session_id,
        journal,
    }
}

fn call(name: &str, arguments: &Value) -> ToolCall {
    ToolCall::parse(&json!({
        "id": "call-1",
        "type": "function",
        "function": {"name": name, "arguments": arguments.to_string()}
    }))
    .expect("tool call")
}

impl Open {
    fn dispatch(&mut self, call: &ToolCall) -> ToolExecution {
        WorkspaceToolDispatcher {
            data_directory: &self.fixture.data,
            session_id: self.session,
            workspace_id: self.review,
            cancel: CancelToken::default(),
            approval_wait: None,
            file_text_guard: None,
            tool_text_filter: None,
            skills: &[],
            fetcher: &HttpsFetcher::new(),
            git_worker: None,
            web_content: &Cell::new(false),
            journal: Some(&mut self.journal),
        }
        .dispatch(call, 64 * 1024)
    }

    fn close(&self, reason: ReviewCloseReason) {
        let mut control = ControlStore::open_existing(&self.fixture.data)
            .expect("open")
            .expect("store");
        control
            .close_review_workspace(self.review, reason)
            .expect("close");
    }
}

fn names(tools: &[ToolDefinition]) -> Vec<&'static str> {
    tools.iter().map(|tool| tool.name).collect()
}

#[test]
fn a_review_session_advertises_ten_tools_and_no_command_web_or_git_tool() {
    let review = advertised_tools(Some(ToolSettings {
        permissions: PermissionSet::review_workspace(),
        profiles: Vec::new(),
        folders: Vec::new(),
        git_offerable: false,
        review: true,
        memory_proposals: false,
    }));
    let names = names(&review);
    assert_eq!(names.len(), 10, "{names:?}");
    for wanted in [
        "workspace_read_file",
        "workspace_list_directory",
        "workspace_create_file",
        "review_fetch_file",
        "review_draft_comment",
    ] {
        assert!(names.contains(&wanted), "{wanted}");
    }
    for refused in ["workspace_run_command", "web_fetch", "workspace_git_read"] {
        assert!(!names.contains(&refused), "{refused}");
    }
    // The same preferences without the review flag add neither tool.
    let plain = advertised_tools(Some(ToolSettings {
        permissions: PermissionSet::review_workspace(),
        profiles: Vec::new(),
        folders: Vec::new(),
        git_offerable: false,
        review: false,
        memory_proposals: false,
    }));
    assert_eq!(plain.len(), 8);
    // The memory proposal tool joins only when its switch is on (ADR-0167).
    let with_memory = advertised_tools(Some(ToolSettings {
        permissions: PermissionSet::review_workspace(),
        profiles: Vec::new(),
        folders: Vec::new(),
        git_offerable: false,
        review: false,
        memory_proposals: true,
    }));
    assert_eq!(
        with_memory.last().map(|definition| definition.name),
        Some("memory_propose")
    );
}

#[test]
fn a_read_in_an_open_review_returns_the_stored_description() {
    let mut open = open_review();
    let result = open.dispatch(&call(
        "workspace_read_file",
        &json!({"path": "pr/description.md"}),
    ));
    assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
}

#[test]
fn execute_web_fetch_and_git_calls_are_denied() {
    let mut open = open_review();
    let before = open.fixture.host.targets().len();
    for (refused, code) in [
        (
            call(
                "workspace_run_command",
                &json!({"profile": "any", "program": "echo"}),
            ),
            "command_disabled",
        ),
        (
            call("web_fetch", &json!({"url": "https://example.com/"})),
            "web_fetch_disabled",
        ),
        (
            call("workspace_git_read", &json!({"operation": "status"})),
            "git_read_disabled",
        ),
    ] {
        let result = open.dispatch(&refused);
        assert_ne!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
        assert_eq!(result.code, Some(code), "{}", result.text);
    }
    assert_eq!(
        open.fixture.host.targets().len(),
        before,
        "no request was sent"
    );
}

#[test]
fn a_write_succeeds_only_inside_scratch() {
    let mut open = open_review();
    let outside = open.dispatch(&call(
        "workspace_create_file",
        &json!({"path": "pr/head/injected.txt", "content": "x"}),
    ));
    assert_ne!(outside.outcome, ToolOutcome::Succeeded, "{}", outside.text);
    let outside = open.dispatch(&call(
        "workspace_create_file",
        &json!({"path": "notes.txt", "content": "x"}),
    ));
    assert_ne!(outside.outcome, ToolOutcome::Succeeded, "{}", outside.text);
    let inside = open.dispatch(&call(
        "workspace_create_file",
        &json!({"path": "scratch/notes.txt", "content": "x"}),
    ));
    assert_eq!(inside.outcome, ToolOutcome::Succeeded, "{}", inside.text);
}

#[test]
fn a_file_cannot_be_moved_or_deleted_out_of_the_read_only_trees() {
    // The fetched files are the evidence: a rename that starts in `pr/` and
    // ends in `scratch/`, and a delete of a fetched file, change them.
    let mut open = open_review();
    let stored = open
        .fixture
        .data
        .join("reviews-v1")
        .join(open.review.to_string());
    let source = stored.join("pr").join("description.md");
    let before = std::fs::read(&source).expect("the stored description");
    for refused in [
        call(
            "workspace_rename_file",
            &json!({"from": "pr/description.md", "to": "scratch/description.md"}),
        ),
        call(
            "workspace_delete_file",
            &json!({"path": "pr/description.md"}),
        ),
        call(
            "workspace_edit_file",
            &json!({"path": "pr/description.md", "old_text": "a", "new_text": "b"}),
        ),
    ] {
        let result = open.dispatch(&refused);
        // The control store refuses the path; it is not an approval that is
        // missing, which would also leave the file alone.
        assert_eq!(result.outcome, ToolOutcome::Failed, "{}", result.text);
        assert_eq!(result.code, Some("control"), "{}", result.text);
    }
    assert_eq!(std::fs::read(&source).expect("still there"), before);
    assert!(!stored.join("scratch").join("description.md").exists());
}

#[test]
fn no_call_is_dispatched_after_the_review_closes() {
    let mut open = open_review();
    open.close(ReviewCloseReason::Removed);
    for closed in [
        call("workspace_read_file", &json!({"path": "pr/description.md"})),
        call("workspace_list_directory", &json!({"path": ""})),
        call(
            "workspace_create_file",
            &json!({"path": "scratch/late.txt", "content": "x"}),
        ),
        call("review_fetch_file", &json!({"path": "src/lib.rs"})),
        call(
            "review_draft_comment",
            &json!({"operation": "add", "kind": "summary", "body": "late"}),
        ),
    ] {
        let result = open.dispatch(&closed);
        assert_eq!(result.outcome, ToolOutcome::Denied);
        assert_eq!(result.code, Some("review_closed"));
        assert!(matches!(
            result.terminal,
            Some(TerminalToolError::ReviewClosed)
        ));
    }
    assert!(
        open.journal
            .review()
            .is_some_and(|state| state.drafts.is_empty())
    );
}

#[test]
fn a_turn_of_a_closed_review_is_refused_and_another_session_is_not() {
    let open = open_review();
    let check =
        |open: &Open| review_session::ensure_open(&open.journal, &open.fixture.data, open.review);
    assert!(check(&open).is_ok());
    open.close(ReviewCloseReason::Removed);
    assert!(matches!(check(&open), Err(TurnError::ReviewClosed)));
    assert_eq!(TurnError::ReviewClosed.to_string(), "the review is closed");

    // A session without review state is not a review session, whatever its
    // workspace identifier names.
    let directory = tempfile::tempdir().expect("directory");
    let plain = SessionJournal::create(&open.fixture.data, directory.path(), "plain")
        .expect("plain session");
    assert!(review_session::ensure_open(&plain, &open.fixture.data, open.review).is_ok());
}

#[test]
fn a_draft_is_recorded_in_the_session_journal_and_an_unknown_line_is_refused() {
    let mut open = open_review();
    let summary = call(
        "review_draft_comment",
        &json!({"operation": "add", "kind": "summary", "body": "Looks fine overall."}),
    );
    let result = open.dispatch(&summary);
    assert_eq!(result.outcome, ToolOutcome::Succeeded, "{}", result.text);
    let drafts = &open.journal.review().expect("review").drafts;
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].body, "Looks fine overall.");

    let stray = call(
        "review_draft_comment",
        &json!({
            "operation": "add",
            "kind": "inline",
            "path": "src/lib.rs",
            "side": "head",
            "line": 999,
            "body": "No such line."
        }),
    );
    let refused = open.dispatch(&stray);
    assert_ne!(refused.outcome, ToolOutcome::Succeeded);
    assert!(
        refused.text.contains("line_not_in_diff"),
        "{}",
        refused.text
    );
    assert_eq!(open.journal.review().expect("review").drafts.len(), 1);
}

#[test]
fn a_fetch_of_a_path_the_tree_does_not_list_is_refused_without_a_request() {
    let mut open = open_review();
    let before = open.fixture.host.targets().len();
    let result = open.dispatch(&call(
        "review_fetch_file",
        &json!({"path": "not/listed.rs"}),
    ));
    assert_ne!(result.outcome, ToolOutcome::Succeeded);
    assert!(result.text.contains("path_not_in_tree"), "{}", result.text);
    assert_eq!(open.fixture.host.targets().len(), before);
}
