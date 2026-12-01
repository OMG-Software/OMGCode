//! A chat turn sends the workspace's `AGENTS.md` as request-only project
//! instructions (ADR-0125), against a local mock provider.

mod common;

use std::fs;
use std::path::Path;

use omgcode_app::{
    ChatHooks, ChatSettings, ChatTurnInput, ChatTurnOutput, create_session, run_chat_turn,
};
use omgcode_core::context::MESSAGE_OVERHEAD;
use omgcode_core::policy::{Access, PermissionSet};
use omgcode_core::prompt::ProjectInstructionsPrompt;
use omgcode_core::session::SessionJournal;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use common::{Fixture, MockServer, Recorded, Step, read_tools, text, text_only, tool_call};

const BODY: &str = "UNIQUE-AGENTS-BODY-MARKER read docs/coding-rules.md first.";

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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
) -> Result<ChatTurnOutput, omgcode_app::AppError> {
    run_chat_turn(
        journal,
        data,
        &ChatTurnInput {
            message,
            settings,
            token: None,
            skills: &[],
            git_worker: None,
        },
        &mut ChatHooks::default(),
    )
}

fn messages(recorded: &Recorded) -> Vec<(String, String)> {
    let body: Value = serde_json::from_str(&recorded.body).expect("request JSON");
    body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|message| {
            (
                message["role"].as_str().expect("role").to_owned(),
                message["content"].as_str().expect("content").to_owned(),
            )
        })
        .collect()
}

fn close_and_read(journal: SessionJournal) -> Vec<Value> {
    let path = journal.path().to_owned();
    drop(journal);
    fs::read_to_string(path)
        .expect("journal file")
        .lines()
        .map(|line| serde_json::from_str(line).expect("journal event"))
        .collect()
}

fn manifest_project(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .filter(|event| event["type"] == "request.manifest")
        .map(|event| event["payload"]["manifest"]["project_instructions"].clone())
        .collect()
}

fn estimate(output: &ChatTurnOutput) -> u64 {
    serde_json::to_value(output).expect("serialize")["context"]["estimated_input_tokens"]
        .as_u64()
        .expect("the estimate")
}

fn text_only_with(read: Access) -> PermissionSet {
    PermissionSet {
        read,
        model_tools: false,
        ..PermissionSet::default()
    }
}

#[test]
fn a_tool_enabled_turn_sends_agents_md_in_every_round_and_the_manifest_records_only_a_digest() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("tools", read_tools());
    fs::write(workspace.path.join("AGENTS.md"), BODY).expect("AGENTS.md");
    let mut journal = create_session(&fixture.data, &workspace.path, "Project").expect("session");
    let server = MockServer::start(vec![
        Step::reply(tool_call(
            "call-1",
            "workspace_list_directory",
            &json!({"path": ""}),
        )),
        Step::reply(text("done")),
    ]);
    let mut chat = settings(&server.endpoint);
    chat.instructions = "prefer short answers".to_owned();

    let output = turn(&mut journal, &fixture.data, &chat, "do the task").expect("turn");

    assert_eq!(output.reply(), "done");
    let (served, requests) = server.finish_recorded();
    assert_eq!(served, 2);
    let expected = ProjectInstructionsPrompt {
        file_sha256: digest(BODY.as_bytes()),
        file_bytes: BODY.len() as u64,
        body: BODY.to_owned(),
        truncated: false,
    }
    .message_text();
    for recorded in &requests {
        let sent = messages(recorded);
        assert_eq!(sent[0].0, "system");
        assert_eq!(sent[1].1, "Saved user preferences:\nprefer short answers");
        assert_eq!(sent[2], ("user".to_owned(), expected.clone()));
        assert_eq!(sent[3], ("user".to_owned(), "do the task".to_owned()));
    }
    let events = close_and_read(journal);
    let recorded = manifest_project(&events);
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["sha256"], digest(BODY.as_bytes()));
    assert_eq!(recorded[0]["bytes"], BODY.len());
    assert_eq!(recorded[0]["truncated"], false);
    assert!(
        !format!("{events:?}").contains("UNIQUE-AGENTS-BODY-MARKER"),
        "the text is never recorded"
    );
}

#[test]
fn the_context_estimate_counts_the_instructions_message() {
    // Two workspaces that differ only in having an AGENTS.md.
    let fixture = Fixture::new();
    let with = fixture.workspace("with", read_tools());
    let without = fixture.workspace("without", read_tools());
    fs::write(with.path.join("AGENTS.md"), BODY).expect("AGENTS.md");
    let estimates: Vec<u64> = [&with, &without]
        .into_iter()
        .map(|workspace| {
            let mut journal =
                create_session(&fixture.data, &workspace.path, "Estimate").expect("session");
            let server = MockServer::start(vec![Step::reply(text("ok"))]);
            let output = turn(
                &mut journal,
                &fixture.data,
                &settings(&server.endpoint),
                "hi",
            )
            .expect("turn");
            assert_eq!(server.finish(), 1);
            estimate(&output)
        })
        .collect();

    let message = ProjectInstructionsPrompt {
        file_sha256: digest(BODY.as_bytes()),
        file_bytes: BODY.len() as u64,
        body: BODY.to_owned(),
        truncated: false,
    }
    .message_text();
    assert_eq!(
        estimates[0] - estimates[1],
        (message.len() + MESSAGE_OVERHEAD) as u64
    );
}

#[test]
fn a_workspace_without_tools_or_without_an_allowed_read_sends_nothing() {
    let fixture = Fixture::new();
    for (name, permissions) in [
        ("text", text_only()),
        ("tools-off", text_only_with(Access::Allow)),
        (
            "prompted",
            PermissionSet {
                read: Access::Prompt,
                model_tools: true,
                ..PermissionSet::default()
            },
        ),
    ] {
        let workspace = fixture.workspace(name, permissions);
        fs::write(workspace.path.join("AGENTS.md"), BODY).expect("AGENTS.md");
        let mut journal = create_session(&fixture.data, &workspace.path, name).expect("session");
        let server = MockServer::start(vec![Step::reply(text("answer"))]);

        turn(
            &mut journal,
            &fixture.data,
            &settings(&server.endpoint),
            "hi",
        )
        .expect(name);

        let (_, requests) = server.finish_recorded();
        let sent = messages(&requests[0]);
        assert!(
            sent.iter()
                .all(|(_, content)| !content.contains("UNIQUE-AGENTS-BODY-MARKER")),
            "{name}: {sent:?}"
        );
        assert_eq!(sent.len(), 2, "{name}: base prompt and the request");
        let events = close_and_read(journal);
        assert!(
            manifest_project(&events).iter().all(Value::is_null),
            "{name}"
        );
    }
}

#[test]
fn a_version_two_session_sends_no_instructions_and_its_turn_completes() {
    // A version 2 journal refuses the manifest field, so its turn must neither
    // load the file nor count it, and must still complete.
    let fixture = Fixture::new();
    let workspace = fixture.workspace("tools", read_tools());
    fs::write(workspace.path.join("AGENTS.md"), BODY).expect("AGENTS.md");
    let journal = create_session(&fixture.data, &workspace.path, "Old").expect("session");
    let path = journal.path().to_owned();
    drop(journal);
    let raw = fs::read_to_string(&path).expect("journal");
    fs::write(
        &path,
        raw.replace("\"schema_version\":3", "\"schema_version\":2"),
    )
    .expect("rewrite as version 2");
    let mut journal = SessionJournal::open(&path).expect("open version 2");
    assert!(!journal.supports_project_instructions());
    let server = MockServer::start(vec![Step::reply(text("answer"))]);

    let output = turn(
        &mut journal,
        &fixture.data,
        &settings(&server.endpoint),
        "hi",
    )
    .expect("a version 2 turn completes");

    assert_eq!(output.reply(), "answer");
    let (_, requests) = server.finish_recorded();
    let sent = messages(&requests[0]);
    assert_eq!(sent.len(), 2, "base prompt and the request: {sent:?}");
    assert!(
        sent.iter()
            .all(|(_, content)| !content.contains("UNIQUE-AGENTS-BODY-MARKER"))
    );
    let events = close_and_read(journal);
    assert!(manifest_project(&events).iter().all(Value::is_null));
}

#[test]
fn a_known_server_token_in_the_file_never_reaches_the_request() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace("tools", read_tools());
    fs::write(
        workspace.path.join("AGENTS.md"),
        "Call with key sk-live-123 always.",
    )
    .expect("AGENTS.md");
    let mut journal = create_session(&fixture.data, &workspace.path, "Token").expect("session");
    let server = MockServer::start(vec![Step::reply(text("done"))]);
    let chat = settings(&server.endpoint);

    run_chat_turn(
        &mut journal,
        &fixture.data,
        &ChatTurnInput {
            message: "hi",
            settings: &chat,
            token: Some("sk-live-123"),
            skills: &[],
            git_worker: None,
        },
        &mut ChatHooks::default(),
    )
    .expect("turn");

    let (_, requests) = server.finish_recorded();
    assert!(
        !requests[0].body.contains("sk-live-123"),
        "the token was sent: {}",
        requests[0].body
    );
    let sent = messages(&requests[0]);
    assert!(
        sent[1]
            .1
            .starts_with("Project instructions [file AGENTS.md"),
        "{sent:?}"
    );
}
