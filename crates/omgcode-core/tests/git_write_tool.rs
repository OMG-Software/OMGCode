//! The `workspace_git_write` model tool through the turn runtime (ADR-0134).
//!
//! These tests drive real turns with a scripted model, the real control store,
//! the real approval flow, and the real model action journal. No worker is
//! started: a call that passes every check before the worker ends in the
//! recoverable `git_worker_unavailable` result, which is how these tests see
//! that the call got that far. The confined worker itself, the two-step
//! prepare and apply, the approval review, and the repository changes are
//! exercised by the trusted CLI's end-to-end test.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use omgcode_core::action_journal::{
    ActionDisposition, ActionJournal, ActionRecord, ActionTool, RefusalReason, StoredTarget,
};
use omgcode_core::control::{ApprovalStatus, ControlStore, now_unix};
use omgcode_core::policy::{Access, PermissionSet, WorkspaceId};
use omgcode_core::prompt::{self, BASE_PROMPT, BASE_PROMPT_VERSION, ModelMessage, ModelRole};
use omgcode_core::session::{RequestManifest, SessionJournal};
use omgcode_core::turn::{
    ModelError, ToolArguments, ToolCall, ToolCallError, ToolModel, ToolModelReply,
    ToolModelRequest, TurnError, TurnReport, TurnRuntime, git_write_tool_definition,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const TOOL: &str = "workspace_git_write";

// ---------------------------------------------------------------- fixtures

struct Fixture {
    _temporary: TempDir,
    data: PathBuf,
    workspace_id: WorkspaceId,
    journal: Option<SessionJournal>,
}

impl Fixture {
    fn new(permissions: PermissionSet) -> Self {
        let temporary = TempDir::new().expect("private temporary directory");
        let data = temporary.path().join("application-data");
        let root = temporary.path().join("development-root");
        let workspace = root.join("workspace");
        fs::create_dir(&root).expect("create development root");
        fs::create_dir(&workspace).expect("create workspace");
        #[cfg(windows)]
        make_private_root(&data);
        let mut control = ControlStore::open(&data).expect("open control store");
        control
            .set_development_root(&root, control.revision())
            .expect("select development root");
        let workspace_id = control
            .register_workspace(&workspace, control.revision())
            .expect("register workspace")
            .id();
        control
            .set_permissions(workspace_id, permissions, control.revision())
            .expect("set preferences");
        drop(control);
        let journal =
            SessionJournal::create_with_workspace_id(&data, &workspace, "Git", workspace_id)
                .expect("create session");
        Self {
            _temporary: temporary,
            data,
            workspace_id,
            journal: Some(journal),
        }
    }

    fn with_identity(self) -> Self {
        let mut control = ControlStore::open_existing(&self.data)
            .expect("open control")
            .expect("control store");
        control
            .set_git_identity("Test", "test@example.invalid", control.revision())
            .expect("record the identity");
        drop(control);
        self
    }

    fn run(
        &mut self,
        program: Option<&Path>,
        model: &mut impl ToolModel,
    ) -> Result<TurnReport, TurnError> {
        let journal = self.journal.as_mut().expect("journal is open");
        TurnRuntime::new(
            journal,
            &self.data,
            self.workspace_id,
            omgcode_core::turn::TurnLimits::default(),
        )
        .expect("build runtime")
        .with_git_worker(program)
        .run(model, "change the repository", "", manifest())
    }

    fn approvals(&self) -> Vec<ApprovalStatus> {
        ControlStore::open_existing(&self.data)
            .expect("open control")
            .expect("control store")
            .approval_statuses(now_unix())
            .expect("approval journal")
    }

    /// Every model action record, oldest first.
    fn actions(&mut self) -> Vec<ActionRecord> {
        self.journal = None;
        let mut records = ActionJournal::recent(&self.data, 1000).expect("recent actions");
        records.reverse();
        records
    }
}

#[cfg(windows)]
fn make_private_root(data: &Path) {
    let whoami = std::process::Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .expect("whoami");
    assert!(whoami.status.success(), "whoami fixture failed");
    let identity = String::from_utf8_lossy(&whoami.stdout).into_owned();
    let sid = identity
        .trim()
        .rsplit(',')
        .next()
        .expect("SID column")
        .trim_matches('"')
        .to_owned();
    fs::create_dir(data).expect("application data");
    let granted = std::process::Command::new("icacls")
        .arg(data)
        .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")])
        .output()
        .expect("icacls");
    assert!(granted.status.success(), "icacls fixture failed");
}

/// Preferences with model tools on and the three states the tool needs.
fn states(read: Access, write: Access, git: Access) -> PermissionSet {
    PermissionSet {
        model_tools: true,
        read,
        write,
        git,
        ..PermissionSet::default()
    }
}

/// The preferences under which the tool is offered and runs.
fn git_with(git: Access) -> PermissionSet {
    states(Access::Allow, Access::Allow, git)
}

struct ScriptedModel {
    replies: VecDeque<Result<ToolModelReply, ModelError>>,
    requests: Vec<(Vec<ModelMessage>, Vec<String>)>,
}

impl ScriptedModel {
    fn new(replies: Vec<Result<ToolModelReply, ModelError>>) -> Self {
        Self {
            replies: replies.into(),
            requests: Vec::new(),
        }
    }

    /// The first tool message the model saw that answers `call_id`.
    fn result_for(&self, call_id: &str) -> String {
        let prefix = format!("[call {call_id};");
        self.requests
            .iter()
            .flat_map(|(messages, _)| messages.iter())
            .find(|message| {
                matches!(message.role, ModelRole::ToolResult(_))
                    && message.content.contains(&prefix)
            })
            .unwrap_or_else(|| panic!("no tool message answered {call_id}"))
            .content
            .clone()
    }

    #[cfg(target_os = "linux")]
    fn offered(&self) -> &[String] {
        &self.requests[0].1
    }
}

impl ToolModel for ScriptedModel {
    fn complete(&mut self, request: ToolModelRequest<'_>) -> Result<ToolModelReply, ModelError> {
        self.requests.push((
            request.messages.to_vec(),
            request
                .tools
                .iter()
                .map(|definition| definition.name.to_owned())
                .collect(),
        ));
        self.replies
            .pop_front()
            .unwrap_or(Err(ModelError::InvalidResponse))
    }
}

fn manifest() -> RequestManifest {
    RequestManifest {
        memories: Vec::new(),
        project_instructions: None,
        base_prompt: BASE_PROMPT.to_owned(),
        prompt_version: BASE_PROMPT_VERSION.to_owned(),
        prompt_sha256: prompt::base_prompt_sha256(),
        custom_instructions: String::new(),
        model: "mock-model".into(),
        base_url: "http://127.0.0.1:1234/v1".into(),
        context_tokens: 32_000,
        max_output_tokens: 1_000,
        tool_schema_version: None,
        tools: None,
        skills: Vec::new(),
        reasoning_effort: None,
    }
}

fn git_call(id: &str, arguments: &Value) -> Value {
    json!({
        "id": id,
        "type": "function",
        "function": {"name": TOOL, "arguments": arguments.to_string()}
    })
}

fn tool_reply(calls: Vec<Value>) -> Result<ToolModelReply, ModelError> {
    Ok(ToolModelReply {
        content: String::new(),
        tool_calls: calls,
        finish_reason: "tool_calls".to_owned(),
        usage: None,
    })
}

fn text_reply(text: &str) -> Result<ToolModelReply, ModelError> {
    Ok(ToolModelReply {
        content: text.to_owned(),
        tool_calls: Vec::new(),
        finish_reason: "stop".to_owned(),
        usage: None,
    })
}

/// A model that makes one Git write call and then answers.
fn writing_model(arguments: &Value) -> ScriptedModel {
    ScriptedModel::new(vec![
        tool_reply(vec![git_call("gw-1", arguments)]),
        text_reply("done"),
    ])
}

fn target_text(record: &ActionRecord) -> Option<&str> {
    match record.targets.as_slice() {
        [StoredTarget::Path(target)] => Some(target),
        _ => None,
    }
}

fn parse(arguments: &str) -> Result<ToolCall, ToolCallError> {
    ToolCall::parse(&json!({
        "id": "g",
        "type": "function",
        "function": {"name": TOOL, "arguments": arguments}
    }))
}

// ---------------------------------------------------- definition and parsing

#[test]
fn the_definition_has_the_documented_strict_schema() {
    let definition = git_write_tool_definition();
    assert_eq!(definition.name, TOOL);
    for word in ["worktree", "current branch", "no switch", "identity"] {
        assert!(
            definition
                .description
                .to_ascii_lowercase()
                .contains(&word.to_ascii_lowercase()),
            "the description names `{word}`: {}",
            definition.description
        );
    }
    let parameters = &definition.parameters;
    assert_eq!(parameters["required"], json!(["operation"]));
    assert_eq!(parameters["additionalProperties"], json!(false));
    assert_eq!(
        parameters["properties"]["operation"]["enum"],
        json!([
            "stage",
            "unstage",
            "commit",
            "branch_create",
            "branch_delete"
        ])
    );
    assert_eq!(parameters["properties"]["paths"]["type"], "array");
    assert_eq!(parameters["properties"]["paths"]["minItems"], 1);
    assert_eq!(parameters["properties"]["paths"]["maxItems"], 64);
    assert_eq!(parameters["properties"]["message"]["maxLength"], 4000);
    assert_eq!(parameters["properties"]["branch"]["maxLength"], 200);
    assert_eq!(parameters["properties"]["revision"]["maxLength"], 256);
    assert!(
        parameters["properties"].get("folder").is_none(),
        "the tool names no granted folder"
    );
    let size = serde_json::to_vec(&definition).expect("serialize").len();
    assert!(size < 1_100, "the definition stays compact: {size} bytes");
}

#[test]
fn well_formed_arguments_parse_into_the_write_request() {
    let accepted = [
        r#"{"operation":"stage","paths":["a.txt"]}"#,
        r#"{"operation":"unstage","paths":["src/a.rs","b"]}"#,
        r#"{"operation":"commit","message":"fix it"}"#,
        r#"{"operation":"branch_create","branch":"feature/x"}"#,
        r#"{"operation":"branch_create","branch":"x","revision":"HEAD~1"}"#,
        r#"{"operation":"branch_delete","branch":"old"}"#,
    ];
    for arguments in accepted {
        let call = parse(arguments).unwrap_or_else(|error| panic!("{arguments}: {error}"));
        assert!(
            matches!(call.arguments, ToolArguments::GitWrite { .. }),
            "{arguments}"
        );
        assert_eq!(call.path(), "", "a Git write has no workspace path");
        assert_eq!(call.folder, None);
    }
    let many: Vec<String> = (0..64).map(|index| format!("f{index}")).collect();
    let sixty_four = json!({"operation": "stage", "paths": many}).to_string();
    assert!(parse(&sixty_four).is_ok());
}

#[test]
fn malformed_arguments_are_refused_with_invalid_arguments() {
    let refused = [
        "{}",
        "[]",
        r#"{"operation":"switch","branch":"main"}"#,
        r#"{"operation":"reset"}"#,
        r#"{"operation":5}"#,
        r#"{"operation":"stage"}"#,
        r#"{"operation":"stage","paths":[]}"#,
        r#"{"operation":"stage","paths":"a.txt"}"#,
        r#"{"operation":"stage","paths":[1]}"#,
        r#"{"operation":"stage","paths":["../outside"]}"#,
        r#"{"operation":"stage","paths":["/etc/passwd"]}"#,
        r#"{"operation":"stage","paths":[".git/config"]}"#,
        r#"{"operation":"stage","paths":[".OMGCode/x"]}"#,
        r#"{"operation":"stage","paths":["a"],"message":"m"}"#,
        r#"{"operation":"unstage","paths":["a"],"branch":"b"}"#,
        r#"{"operation":"commit"}"#,
        r#"{"operation":"commit","message":""}"#,
        r#"{"operation":"commit","message":"m","paths":["a"]}"#,
        r#"{"operation":"commit","message":"a\u0000b"}"#,
        r#"{"operation":"branch_create"}"#,
        r#"{"operation":"branch_create","branch":""}"#,
        r#"{"operation":"branch_create","branch":"-x"}"#,
        r#"{"operation":"branch_create","branch":"a b"}"#,
        r#"{"operation":"branch_create","branch":"a..b"}"#,
        r#"{"operation":"branch_create","branch":"x","revision":"-n1"}"#,
        r#"{"operation":"branch_delete"}"#,
        r#"{"operation":"branch_delete","branch":"x","revision":"HEAD"}"#,
        r#"{"operation":"commit","message":"m","extra":1}"#,
        r#"{"operation":"commit","message":"m","folder":"docs"}"#,
    ];
    for arguments in refused {
        assert_eq!(
            parse(arguments).err(),
            Some(ToolCallError::InvalidArguments),
            "{arguments}"
        );
    }
    let sixty_five: Vec<String> = (0..65).map(|index| format!("f{index}")).collect();
    let too_many = json!({"operation": "stage", "paths": sixty_five}).to_string();
    assert_eq!(
        parse(&too_many).err(),
        Some(ToolCallError::InvalidArguments)
    );
    let long_message = json!({"operation": "commit", "message": "m".repeat(4001)}).to_string();
    assert!(
        matches!(
            parse(&long_message).err(),
            Some(ToolCallError::InvalidArguments | ToolCallError::ArgumentsTooLarge)
        ),
        "a message over 4,000 characters is refused"
    );
}

#[test]
fn the_argument_size_limit_admits_the_largest_valid_commit_and_refuses_more_than_32_kib() {
    // The schema advertises a 4,000-character message. The validator accepts
    // quotes, backslashes, and line breaks, which JSON writes as two bytes,
    // and any non-control character, which a provider may write as a
    // six-byte escape. The worst accepted message is 4,000 characters of the
    // six-byte kind.
    let escaped = format!("{}u20ac", char::from(b'\\')).repeat(4000);
    let worst = format!(r#"{{"operation":"commit","message":"{escaped}"}}"#);
    assert!(
        worst.len() > 4096 && worst.len() <= 32 * 1024,
        "{}",
        worst.len()
    );
    let call = parse(&worst).expect("the largest valid commit parses");
    assert!(matches!(call.arguments, ToolArguments::GitWrite { .. }));
    let quotes = json!({"operation": "commit", "message": "\"".repeat(4000)}).to_string();
    assert!(
        quotes.len() > 8000 && parse(&quotes).is_ok(),
        "{}",
        quotes.len()
    );
    // More than 32 KiB of JSON is refused as too large before its fields are
    // read.
    let large = format!(
        r#"{{"operation":"commit","message":"{}"}}"#,
        "m".repeat(32 * 1024)
    );
    assert_eq!(parse(&large).err(), Some(ToolCallError::ArgumentsTooLarge));
}

#[test]
fn the_description_states_the_argument_limit() {
    assert!(
        git_write_tool_definition()
            .description
            .contains("32 KiB of JSON in all")
    );
}

// ------------------------------------------------------------------ the offer

#[test]
fn the_tool_is_not_offered_without_a_worker_program() {
    for state in [Access::Allow, Access::Prompt] {
        let mut fixture = Fixture::new(git_with(state)).with_identity();
        let mut model = ScriptedModel::new(vec![text_reply("ok")]);
        let report = fixture.run(None, &mut model).expect("turn completes");
        assert!(
            !report
                .manifest
                .tools
                .as_ref()
                .is_some_and(|tools| tools.iter().any(|name| name == TOOL)),
            "{state:?}"
        );
        assert_eq!(
            report.manifest.tool_schema_version.as_deref(),
            Some("0.13.0")
        );
    }
}

/// Windows needs recorded container grants for the offer, which the trusted
/// CLI's end-to-end test sets up; Linux needs none, so the whole gate can be
/// driven from here.
#[test]
#[cfg(target_os = "linux")]
fn the_tool_is_offered_exactly_when_every_condition_holds() {
    let program = std::env::current_exe().expect("this test executable");
    let mut cases = Vec::new();
    for git in Access::ALL {
        for read in Access::ALL {
            for write in Access::ALL {
                let offered = git.permits() && read.permits() && write.permits();
                cases.push((states(read, write, git), offered));
            }
        }
    }
    cases.push((
        PermissionSet {
            model_tools: false,
            ..git_with(Access::Allow)
        },
        false,
    ));
    for (permissions, offered) in cases {
        let mut fixture = Fixture::new(permissions);
        let mut model = ScriptedModel::new(vec![text_reply("ok")]);
        let report = fixture
            .run(Some(program.as_path()), &mut model)
            .expect("turn completes");
        assert_eq!(
            model.offered().iter().any(|name| name == TOOL),
            offered,
            "{permissions:?}: {:?}",
            model.offered()
        );
        assert_eq!(
            report
                .manifest
                .tools
                .as_ref()
                .is_some_and(|tools| tools.iter().any(|name| name == TOOL)),
            offered
        );
        // The offer needs a worker program as well.
        let mut fixture = Fixture::new(permissions);
        let mut model = ScriptedModel::new(vec![text_reply("ok")]);
        fixture.run(None, &mut model).expect("turn completes");
        assert!(!model.offered().iter().any(|name| name == TOOL));
    }
}

// ----------------------------------------------------------------- dispatch

#[test]
fn invalid_calls_are_recoverable_results_recorded_as_refused_and_the_turn_continues() {
    let mut fixture = Fixture::new(git_with(Access::Allow)).with_identity();
    let mut model = ScriptedModel::new(vec![
        tool_reply(vec![
            git_call("bad-operation", &json!({"operation": "switch"})),
            git_call("no-paths", &json!({"operation": "stage", "paths": []})),
            git_call(
                "git-path",
                &json!({"operation": "stage", "paths": [".git/config"]}),
            ),
            git_call(
                "stray-field",
                &json!({"operation": "commit", "message": "m", "branch": "b"}),
            ),
        ]),
        text_reply("recovered"),
    ]);
    let report = fixture
        .run(None, &mut model)
        .expect("a refused call does not end the turn");
    assert_eq!(report.reply, "recovered");
    for id in ["bad-operation", "no-paths", "git-path", "stray-field"] {
        let result = model.result_for(id);
        assert!(
            result.contains("\"error\":\"invalid_arguments\""),
            "{result}"
        );
        assert!(result.contains("Nothing ran"), "{result}");
    }
    drop(report);
    let actions = fixture.actions();
    assert_eq!(actions.len(), 4);
    for record in &actions {
        assert_eq!(record.tool, ActionTool::GitWrite);
        assert!(record.targets.is_empty(), "no model text is kept");
        assert_eq!(
            record.disposition,
            ActionDisposition::Refused {
                reason: RefusalReason::InvalidArguments
            }
        );
    }
}

#[test]
fn a_commit_or_branch_change_without_an_identity_is_refused_before_any_approval() {
    for state in [Access::Allow, Access::Prompt] {
        for (arguments, target) in [
            (json!({"operation": "commit", "message": "m"}), "commit"),
            (
                json!({"operation": "branch_create", "branch": "feature/x"}),
                "branch_create:feature/x",
            ),
            (
                json!({"operation": "branch_delete", "branch": "old"}),
                "branch_delete:old",
            ),
        ] {
            let mut fixture = Fixture::new(git_with(state));
            let mut model = writing_model(&arguments);
            fixture.run(None, &mut model).expect("turn completes");
            let result = model.result_for("gw-1");
            assert!(
                result.contains("\"error\":\"git_identity_missing\""),
                "{state:?} {arguments}: {result}"
            );
            assert!(
                fixture.approvals().is_empty(),
                "{state:?} {arguments}: no approval is requested for a call that cannot run"
            );
            let actions = fixture.actions();
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].tool, ActionTool::GitWrite);
            assert_eq!(target_text(&actions[0]), Some(target));
            assert!(matches!(
                actions[0].disposition,
                ActionDisposition::Refused { .. }
            ));
        }
    }
}

#[test]
fn staging_needs_no_identity_and_a_call_without_a_worker_records_no_approval() {
    for state in [Access::Allow, Access::Prompt] {
        // With an identity, a commit passes the identity check and ends at
        // the worker, which this test does not have.
        let mut fixture = Fixture::new(git_with(state)).with_identity();
        let mut model = writing_model(&json!({"operation": "commit", "message": "m"}));
        fixture.run(None, &mut model).expect("turn completes");
        let result = model.result_for("gw-1");
        assert!(
            result.contains("\"error\":\"git_worker_unavailable\""),
            "{state:?}: {result}"
        );
        assert!(!result.contains("git_identity_missing"));
        assert!(
            fixture.approvals().is_empty(),
            "{state:?}: the digest binds a prepare that did not run"
        );

        // Staging records no identity requirement at all.
        let mut fixture = Fixture::new(git_with(state));
        let mut model = writing_model(&json!({"operation": "stage", "paths": ["a.txt"]}));
        fixture.run(None, &mut model).expect("turn completes");
        let result = model.result_for("gw-1");
        assert!(
            result.contains("\"error\":\"git_worker_unavailable\""),
            "{state:?}: {result}"
        );
        assert!(!result.contains("a.txt"), "no argument is echoed");
        let actions = fixture.actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(target_text(&actions[0]), Some("stage"));
        assert_eq!(actions[0].tool, ActionTool::GitWrite);
    }
}

#[test]
fn a_denied_preference_refuses_a_call_the_model_was_never_offered() {
    let cases = [
        (states(Access::Allow, Access::Allow, Access::Deny), "git"),
        (states(Access::Deny, Access::Allow, Access::Allow), "read"),
        (states(Access::Allow, Access::Deny, Access::Allow), "write"),
        (
            PermissionSet {
                model_tools: false,
                ..git_with(Access::Allow)
            },
            "model tools",
        ),
    ];
    for (permissions, which) in cases {
        let mut fixture = Fixture::new(permissions).with_identity();
        let mut model = writing_model(&json!({"operation": "stage", "paths": ["a"]}));
        let error = fixture
            .run(None, &mut model)
            .expect_err("a denied call ends the turn like the file tools");
        assert!(
            matches!(error, TurnError::ToolDenied(_)),
            "{which}: {error:?}"
        );
        assert!(fixture.approvals().is_empty(), "{which}");
        let actions = fixture.actions();
        assert_eq!(actions.len(), 1, "{which}");
        assert_eq!(actions[0].tool, ActionTool::GitWrite);
        assert_eq!(
            actions[0].disposition,
            ActionDisposition::Refused {
                reason: RefusalReason::AccessDenied
            },
            "{which}"
        );
    }
}
