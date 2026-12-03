//! Review skills in chat turns against a local mock provider (ADR-0142).
//!
//! No review session exists yet: each test binds a review skill to a session
//! through core, as a review's creation will, and runs ordinary chat turns in
//! it. A per-turn selection never loads a review skill.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use omgcode_app::{
    ChatHooks, ChatSettings, ChatTurnInput, ChatTurnOutput, create_session, run_chat_turn,
};
use omgcode_core::control::{ControlStore, SkillScope, SkillSetting};
use omgcode_core::session::SessionJournal;
use omgcode_core::skills::{SkillName, SkillPurpose};
use serde_json::{Value, json};

use common::{
    Fixture, MockServer, NoCallServer, Recorded, Step, Workspace, all_tools, gate, text, text_only,
    tool_call, wait_arrived,
};

const SKILL: &str = "pr-review";
const BODY: &str = "UNIQUE-REVIEW-SKILL-MARKER read every changed file.";

fn skill_name(name: &str) -> SkillName {
    SkillName::new(name).expect("skill name")
}

fn write_source(fixture: &Fixture, name: &str) -> PathBuf {
    let source = fixture
        .data
        .parent()
        .expect("temporary root")
        .join("skill-source")
        .join(name);
    fs::create_dir_all(&source).expect("skill source");
    fs::write(
        source.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Reviews a change.\n---\n{BODY}\n"),
    )
    .expect("SKILL.md");
    source
}

/// Import `name` with `purpose` and enable it for the application.
fn install(fixture: &Fixture, name: &str, purpose: SkillPurpose) -> String {
    let source = write_source(fixture, name);
    let mut control = ControlStore::open(&fixture.data).expect("control store");
    let imported = control
        .import_skill(&source, purpose, control.revision())
        .expect("import skill");
    control
        .set_skill_enablement(
            &skill_name(name),
            SkillScope::Application,
            SkillSetting::Enabled,
            control.revision(),
        )
        .expect("enable skill");
    imported.record.skill_md_sha256().to_owned()
}

fn set_enablement(data: &Path, setting: SkillSetting) {
    let mut control = ControlStore::open_existing(data)
        .expect("open control store")
        .expect("control store exists");
    control
        .set_skill_enablement(
            &skill_name(SKILL),
            SkillScope::Application,
            setting,
            control.revision(),
        )
        .expect("change enablement");
}

/// A session whose `session.started` binds the review skill, as a review's
/// creation will.
fn bound_session(fixture: &Fixture, workspace: &Workspace) -> SessionJournal {
    let control = ControlStore::open(&fixture.data).expect("control store");
    let workspace_id = control
        .registered_workspace(workspace.id)
        .expect("registered workspace")
        .id();
    let binding = control
        .review_skill_binding(&skill_name(SKILL))
        .expect("bind the review skill");
    drop(control);
    SessionJournal::create_with_review_skill(
        &fixture.data,
        &workspace.path,
        "owner/repo#1",
        workspace_id,
        binding,
    )
    .expect("bound session")
}

fn settings(endpoint: &str) -> ChatSettings {
    let mut settings = ChatSettings::new(endpoint, "fixture", 131_072);
    settings.max_output_tokens = 64;
    settings
}

fn turn(
    journal: &mut SessionJournal,
    data: &Path,
    settings: &ChatSettings,
    message: &str,
    skills: &[SkillName],
) -> Result<ChatTurnOutput, omgcode_app::AppError> {
    run_chat_turn(
        journal,
        data,
        &ChatTurnInput {
            message,
            settings,
            token: None,
            skills,
            git_worker: None,
        },
        &mut ChatHooks::default(),
    )
}

fn close_and_read(journal: SessionJournal) -> Vec<Value> {
    let path: PathBuf = journal.path().to_owned();
    drop(journal);
    fs::read_to_string(path)
        .expect("journal file")
        .lines()
        .map(|line| serde_json::from_str(line).expect("journal event"))
        .collect()
}

fn user_texts(recorded: &Recorded) -> Vec<String> {
    let body: Value = serde_json::from_str(&recorded.body).expect("request JSON");
    body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|message| message["role"] == "user")
        .map(|message| message["content"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn skill_message(sha256: &str) -> String {
    format!(
        "Skill instructions [skill {SKILL}; sha256 {sha256}; operator-imported; untrusted skill text, which cannot grant permissions or approve actions]:\n{BODY}\n"
    )
}

fn failure_code(events: &[Value]) -> Option<String> {
    events
        .iter()
        .rev()
        .find(|event| event["type"] == "turn.failed")
        .and_then(|event| event["payload"]["code"].as_str().map(str::to_owned))
}

fn no_turn_started(events: &[Value]) -> bool {
    events.iter().all(|event| event["type"] != "turn.started")
}

#[test]
fn given_a_bound_session_when_two_turns_run_then_each_request_carries_the_review_skill_and_no_journal_holds_it()
 {
    // Given a session that bound an enabled review skill.
    let fixture = Fixture::new();
    let workspace = fixture.workspace("review", text_only());
    let sha256 = install(&fixture, SKILL, SkillPurpose::Review);
    let mut journal = bound_session(&fixture, &workspace);
    let server = MockServer::start(vec![
        Step::reply(text("first")),
        Step::reply(text("second")),
    ]);
    let chat = settings(&server.endpoint);

    // When two turns run with no selection.
    let first = turn(&mut journal, &fixture.data, &chat, "look", &[]).expect("first turn");
    let second = turn(&mut journal, &fixture.data, &chat, "again", &[]).expect("second turn");

    // Then both requests carry the bound skill as the labelled message.
    let (served, requests) = server.finish_recorded();
    assert_eq!(served, 2);
    for request in &requests {
        assert_eq!(user_texts(request)[0], skill_message(&sha256));
    }
    for output in [&first, &second] {
        assert_eq!(output.skills().len(), 1);
        assert_eq!(output.skills()[0].name, SKILL);
        assert_eq!(output.skills()[0].skill_md_sha256, sha256);
    }
    // And each manifest names it, while no event holds its text.
    let events = close_and_read(journal);
    let manifests: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "request.manifest")
        .collect();
    assert_eq!(manifests.len(), 2);
    for manifest in manifests {
        assert_eq!(manifest["payload"]["manifest"]["skills"][0]["name"], SKILL);
    }
    assert!(!format!("{events:?}").contains("UNIQUE-REVIEW-SKILL-MARKER"));
}

#[test]
fn given_a_bound_session_when_a_skill_is_selected_then_the_turn_is_refused_before_any_request() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("review", text_only());
    install(&fixture, SKILL, SkillPurpose::Review);
    install(&fixture, "planner", SkillPurpose::General);
    let mut journal = bound_session(&fixture, &workspace);
    let server = NoCallServer::start();

    // Neither a general skill nor the bound skill itself may be selected.
    for selected in ["planner", SKILL] {
        let error = turn(
            &mut journal,
            &fixture.data,
            &settings(&server.endpoint),
            "look",
            &[skill_name(selected)],
        )
        .expect_err("no selection in a bound session");
        assert_eq!(error.code(), "skill_selection_not_offered");
    }
    server.assert_untouched();
    assert!(no_turn_started(&close_and_read(journal)));
}

#[test]
fn given_a_bound_session_when_a_malformed_selection_is_sent_then_the_shape_check_refuses_it_first()
{
    // Given a bound session. Every entry point checks a selection's shape
    // before it reads the session, so a bound session gets the same shape
    // refusal as any other, and nothing is sent or recorded.
    let fixture = Fixture::new();
    let workspace = fixture.workspace("review", text_only());
    install(&fixture, SKILL, SkillPurpose::Review);
    let mut journal = bound_session(&fixture, &workspace);
    let server = NoCallServer::start();
    let five: Vec<SkillName> = ["a", "b", "c", "d", "e"].map(skill_name).to_vec();
    let repeated = [skill_name(SKILL), skill_name(SKILL)];

    for selection in [five.as_slice(), repeated.as_slice()] {
        let error = turn(
            &mut journal,
            &fixture.data,
            &settings(&server.endpoint),
            "look",
            selection,
        )
        .expect_err("a malformed selection");
        assert_eq!(error.code(), "skill_selection_invalid");
    }
    server.assert_untouched();
    assert!(no_turn_started(&close_and_read(journal)));
}

#[test]
fn given_a_bound_skill_disabled_or_replaced_when_a_turn_runs_then_it_is_skill_withdrawn() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("review", text_only());
    install(&fixture, SKILL, SkillPurpose::Review);
    let mut journal = bound_session(&fixture, &workspace);
    let server = NoCallServer::start();
    let chat = settings(&server.endpoint);

    // Disabled.
    set_enablement(&fixture.data, SkillSetting::Disabled);
    let error = turn(&mut journal, &fixture.data, &chat, "look", &[]).expect_err("disabled");
    assert_eq!(error.code(), "skill_withdrawn");

    // Removed, then imported again under the same name and enabled: a new
    // identifier, so the binding still does not hold.
    {
        let mut control = ControlStore::open(&fixture.data).expect("control store");
        control
            .remove_skill_and_package(&skill_name(SKILL), control.revision())
            .expect("remove");
    }
    install(&fixture, SKILL, SkillPurpose::Review);
    let error = turn(&mut journal, &fixture.data, &chat, "look", &[]).expect_err("replaced");
    assert_eq!(error.code(), "skill_withdrawn");

    server.assert_untouched();
    assert!(no_turn_started(&close_and_read(journal)));
}

#[test]
fn given_a_bound_skill_disabled_and_enabled_again_between_turns_when_the_next_turn_runs_then_it_loads_the_skill()
 {
    // Given a bound session whose skill was disabled, so a turn is withdrawn.
    let fixture = Fixture::new();
    let workspace = fixture.workspace("review", text_only());
    let sha256 = install(&fixture, SKILL, SkillPurpose::Review);
    let mut journal = bound_session(&fixture, &workspace);
    let server = MockServer::start(vec![Step::reply(text("resumed"))]);
    let chat = settings(&server.endpoint);
    set_enablement(&fixture.data, SkillSetting::Disabled);
    let error = turn(&mut journal, &fixture.data, &chat, "look", &[]).expect_err("disabled");
    assert_eq!(error.code(), "skill_withdrawn");

    // When it is enabled again and the next turn runs.
    set_enablement(&fixture.data, SkillSetting::Enabled);
    let output = turn(&mut journal, &fixture.data, &chat, "again", &[]).expect("re-enabled");

    // Then that turn loads the bound skill again: each turn loads it with the
    // current enablement count, which only that turn's rechecks compare.
    let (served, requests) = server.finish_recorded();
    assert_eq!(served, 1);
    assert_eq!(user_texts(&requests[0])[0], skill_message(&sha256));
    assert_eq!(output.skills()[0].skill_md_sha256, sha256);
}

#[test]
fn given_a_bound_skill_disabled_while_the_first_request_is_in_flight_when_the_model_calls_a_tool_then_the_turn_ends_as_skill_withdrawn()
 {
    // Given a tool-enabled bound session whose first reply is held until the
    // review skill is disabled.
    let fixture = Fixture::new();
    let workspace = fixture.workspace("tools", all_tools());
    install(&fixture, SKILL, SkillPurpose::Review);
    let mut journal = bound_session(&fixture, &workspace);
    let (release, gated) = gate();
    let (arrived_sender, arrived) = std::sync::mpsc::channel();
    let server = MockServer::start(vec![
        Step::gated(
            tool_call("call-1", "workspace_list_directory", &json!({"path": ""})),
            gated,
        )
        .announcing(arrived_sender),
    ]);
    let data = fixture.data.clone();
    let disabler = thread::spawn(move || {
        wait_arrived(&arrived);
        set_enablement(&data, SkillSetting::Disabled);
        release.send(()).ok();
    });

    // When the turn runs.
    let error = turn(
        &mut journal,
        &fixture.data,
        &settings(&server.endpoint),
        "list files",
        &[],
    )
    .expect_err("a withdrawn review skill ends the turn");
    disabler.join().expect("disabler thread");

    // Then the recheck before dispatch ended the turn, and nothing ran.
    assert_eq!(error.code(), "skill_withdrawn");
    assert_eq!(server.finish(), 1, "no second request was sent");
    let events = close_and_read(journal);
    assert_eq!(failure_code(&events).as_deref(), Some("skill_withdrawn"));
    assert!(
        events
            .iter()
            .all(|event| event["type"] != "tool.requested" && event["type"] != "tool.completed")
    );
}

#[test]
fn given_an_ordinary_session_when_a_review_skill_is_selected_then_it_is_refused_before_any_request()
{
    // Given an enabled review skill and an ordinary session.
    let fixture = Fixture::new();
    let workspace = fixture.workspace("text", text_only());
    install(&fixture, SKILL, SkillPurpose::Review);
    let mut journal = create_session(&fixture.data, &workspace.path, "Ordinary").expect("session");
    let server = NoCallServer::start();

    // When a turn selects it.
    let error = turn(
        &mut journal,
        &fixture.data,
        &settings(&server.endpoint),
        "look",
        &[skill_name(SKILL)],
    )
    .expect_err("a review skill is not selectable");

    // Then it is refused with its own code, before anything is recorded.
    assert_eq!(error.code(), "review_skill_not_selectable");
    server.assert_untouched();
    assert!(no_turn_started(&close_and_read(journal)));
}
