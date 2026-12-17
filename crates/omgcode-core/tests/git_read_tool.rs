//! The `workspace_git_read` model tool through the turn runtime (ADR-0133).
//!
//! These tests drive real turns with a scripted model, the real control store,
//! the real approval flow, and the real model action journal. No worker is
//! started: a call that passes the gate with no worker program ends in the
//! recoverable `git_worker_unavailable` result, which is how these tests see
//! that the gate admitted it. The confined worker itself is exercised by the
//! trusted CLI's end-to-end test.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use omgcode_core::action_journal::{
    ActionDisposition, ActionJournal, ActionOutcome, ActionRecord, ActionTool, Authorization,
    RefusalReason, StoredTarget,
};
use omgcode_core::control::{
    ApprovalOperation, ApprovalState, ApprovalStatus, ControlStore, now_unix,
};
use omgcode_core::policy::{Access, PermissionSet, WorkspaceId};
use omgcode_core::prompt::{self, BASE_PROMPT, BASE_PROMPT_VERSION, ModelMessage, ModelRole};
use omgcode_core::session::{RequestManifest, SessionJournal};
use omgcode_core::turn::{
    ApprovalReview, ModelError, ReviewCandidate, StaleReason, ToolArguments, ToolCall,
    ToolCallError, ToolModel, ToolModelReply, ToolModelRequest, TurnError, TurnReport, TurnRuntime,
    git_read_tool_definition, review_approval,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const TOOL: &str = "workspace_git_read";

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
        .run(model, "look at the history", "", manifest())
    }

    fn approvals(&self) -> Vec<ApprovalStatus> {
        ControlStore::open_existing(&self.data)
            .expect("open control")
            .expect("control store")
            .approval_statuses(now_unix())
            .expect("approval journal")
            .into_iter()
            .filter(|status| status.operation == ApprovalOperation::FileRead)
            .collect()
    }

    fn decide(&self, id: Uuid, approve: bool) {
        let mut control = ControlStore::open_existing(&self.data)
            .expect("open control")
            .expect("control store");
        control
            .decide_approval(id, approve, now_unix())
            .expect("decide");
    }

    /// Every model action record, oldest first.
    fn actions(&self) -> Vec<ActionRecord> {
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

/// Preferences with model tools on and `read` in the given state.
fn reading(state: Access) -> PermissionSet {
    PermissionSet {
        model_tools: true,
        read: state,
        ..PermissionSet::default()
    }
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

/// A model that makes one Git read call and then answers.
fn reading_model(arguments: &Value) -> ScriptedModel {
    ScriptedModel::new(vec![
        tool_reply(vec![git_call("git-1", arguments)]),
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
    let definition = git_read_tool_definition();
    assert_eq!(definition.name, TOOL);
    assert!(definition.description.contains("untrusted"));
    let parameters = &definition.parameters;
    assert_eq!(parameters["required"], json!(["operation"]));
    assert_eq!(parameters["additionalProperties"], json!(false));
    assert_eq!(
        parameters["properties"]["operation"]["enum"],
        json!(["status", "diff", "log", "show", "branches"])
    );
    assert_eq!(parameters["properties"]["revision"]["maxLength"], 256);
    assert_eq!(parameters["properties"]["path"]["maxLength"], 1024);
    assert_eq!(parameters["properties"]["staged"]["type"], "boolean");
    assert_eq!(parameters["properties"]["limit"]["minimum"], 1);
    assert_eq!(parameters["properties"]["limit"]["maximum"], 100);
    assert!(
        parameters["properties"].get("folder").is_none(),
        "the tool names no granted folder"
    );
}

#[test]
fn well_formed_arguments_parse_into_the_reader_request() {
    let accepted = [
        r#"{"operation":"status"}"#,
        r#"{"operation":"branches"}"#,
        r#"{"operation":"log","revision":"main~2","limit":100}"#,
        r#"{"operation":"diff","path":"src/lib.rs","staged":true}"#,
        r#"{"operation":"show","revision":"HEAD","path":"src"}"#,
    ];
    for arguments in accepted {
        let call = parse(arguments).unwrap_or_else(|error| panic!("{arguments}: {error}"));
        assert!(
            matches!(call.arguments, ToolArguments::GitRead { .. }),
            "{arguments}"
        );
        assert_eq!(call.path(), "", "a Git read has no workspace path");
        assert_eq!(call.folder, None);
    }
}

#[test]
fn malformed_arguments_are_refused_with_invalid_arguments() {
    let refused = [
        "{}",
        r#"{"operation":"stash"}"#,
        r#"{"operation":5}"#,
        r#"{"operation":"log","revision":"-n1"}"#,
        r#"{"operation":"log","revision":""}"#,
        r#"{"operation":"diff","path":"../outside"}"#,
        r#"{"operation":"diff","path":"/etc/passwd"}"#,
        r#"{"operation":"diff","path":"a\\b"}"#,
        r#"{"operation":"status","revision":"HEAD"}"#,
        r#"{"operation":"status","path":"a"}"#,
        r#"{"operation":"log","staged":true}"#,
        r#"{"operation":"log","limit":0}"#,
        r#"{"operation":"log","limit":101}"#,
        r#"{"operation":"status","limit":5}"#,
        r#"{"operation":"log","limit":-1}"#,
        r#"{"operation":"log","limit":1.5}"#,
        r#"{"operation":"diff","staged":"yes"}"#,
        r#"{"operation":"status","folder":"docs"}"#,
        r#"{"operation":"status","extra":1}"#,
        r#"{"operation":"status","operation":"log"}"#,
        "[]",
    ];
    for arguments in refused {
        assert_eq!(
            parse(arguments).err(),
            Some(ToolCallError::InvalidArguments),
            "{arguments}"
        );
    }
    let long = format!(r#"{{"operation":"log","revision":"{}"}}"#, "a".repeat(4096));
    assert_eq!(parse(&long).err(), Some(ToolCallError::ArgumentsTooLarge));
    let revision = format!(r#"{{"operation":"log","revision":"{}"}}"#, "a".repeat(257));
    assert_eq!(
        parse(&revision).err(),
        Some(ToolCallError::InvalidArguments)
    );
}

// ------------------------------------------------------------------ the offer

#[test]
fn the_tool_is_not_offered_without_a_worker_program() {
    for state in [Access::Allow, Access::Prompt] {
        let mut fixture = Fixture::new(reading(state));
        let mut model = ScriptedModel::new(vec![text_reply("ok")]);
        let report = fixture.run(None, &mut model).expect("turn completes");
        assert!(
            !model.offered().iter().any(|name| name == TOOL),
            "{state:?}: {:?}",
            model.offered()
        );
        assert!(
            !report
                .manifest
                .tools
                .as_ref()
                .is_some_and(|tools| tools.iter().any(|name| name == TOOL))
        );
        assert_eq!(
            report.manifest.tool_schema_version.as_deref(),
            Some("0.13.0")
        );
    }
}

#[test]
fn the_tool_is_not_offered_for_a_program_that_is_not_a_file() {
    let mut fixture = Fixture::new(reading(Access::Allow));
    // A path inside the fixture's own folder, so no host file can stand in
    // for the missing program.
    let missing = fixture
        ._temporary
        .path()
        .join("omgcode-no-such-git-worker-program");
    assert!(!missing.exists());
    let mut model = ScriptedModel::new(vec![text_reply("ok")]);
    fixture
        .run(Some(&missing), &mut model)
        .expect("turn completes");
    assert!(!model.offered().iter().any(|name| name == TOOL));
    let mut relative = ScriptedModel::new(vec![text_reply("ok")]);
    let mut fixture = Fixture::new(reading(Access::Allow));
    fixture
        .run(Some(Path::new("omgcode")), &mut relative)
        .expect("turn completes");
    assert!(!relative.offered().iter().any(|name| name == TOOL));
}

/// Windows needs recorded container grants for the offer, which the trusted
/// CLI's end-to-end test sets up; Linux needs none, so the whole gate can be
/// driven from here.
#[test]
#[cfg(target_os = "linux")]
fn the_tool_is_offered_exactly_when_every_condition_holds() {
    let program = std::env::current_exe().expect("this test executable");
    let cases = [
        (reading(Access::Allow), Some(program.as_path()), true),
        (reading(Access::Prompt), Some(program.as_path()), true),
        (reading(Access::Deny), Some(program.as_path()), false),
        (reading(Access::Allow), None, false),
        (
            PermissionSet {
                model_tools: false,
                read: Access::Allow,
                ..PermissionSet::default()
            },
            Some(program.as_path()),
            false,
        ),
    ];
    for (permissions, program, offered) in cases {
        let mut fixture = Fixture::new(permissions);
        let mut model = ScriptedModel::new(vec![text_reply("ok")]);
        let report = fixture.run(program, &mut model).expect("turn completes");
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
    }
}

// ----------------------------------------------------------------- dispatch

#[test]
fn invalid_calls_are_recoverable_results_recorded_as_refused_and_the_turn_continues() {
    let mut fixture = Fixture::new(reading(Access::Allow));
    let mut model = ScriptedModel::new(vec![
        tool_reply(vec![
            git_call("bad-operation", &json!({"operation": "stash"})),
            git_call(
                "dash-revision",
                &json!({"operation": "log", "revision": "-n1"}),
            ),
            git_call("parent-path", &json!({"operation": "diff", "path": "../x"})),
        ]),
        text_reply("recovered"),
    ]);
    let report = fixture
        .run(None, &mut model)
        .expect("a refused call does not end the turn");
    assert_eq!(report.reply, "recovered");
    for id in ["bad-operation", "dash-revision", "parent-path"] {
        let result = model.result_for(id);
        assert!(
            result.contains("\"error\":\"invalid_arguments\""),
            "{result}"
        );
        assert!(result.contains("Nothing ran"), "{result}");
    }
    drop(report);
    fixture.journal = None;
    let actions = fixture.actions();
    assert_eq!(actions.len(), 3);
    for record in &actions {
        assert_eq!(record.tool, ActionTool::GitRead);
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
fn an_allowed_call_without_a_program_is_recorded_and_answered_with_the_worker_code() {
    let mut fixture = Fixture::new(reading(Access::Allow));
    let mut model = reading_model(&json!({
        "operation": "diff",
        "path": "src/lib.rs",
        "staged": true,
    }));
    fixture.run(None, &mut model).expect("turn completes");
    let result = model.result_for("git-1");
    assert!(
        result.contains("\"error\":\"git_worker_unavailable\""),
        "{result}"
    );
    assert!(!result.contains("src/lib.rs"), "no argument is echoed");

    fixture.journal = None;
    let actions = fixture.actions();
    assert_eq!(actions.len(), 1);
    let record = &actions[0];
    assert_eq!(record.tool, ActionTool::GitRead);
    assert_eq!(target_text(record), Some("diff:src/lib.rs"));
    assert!(record.request_sha256.is_some());
    let ActionDisposition::Executed {
        authorization,
        finish,
        ..
    } = &record.disposition
    else {
        panic!("the standing allow starts the action: {record:?}");
    };
    assert!(matches!(authorization, Authorization::StandingAllow { .. }));
    let finish = finish.as_ref().expect("a finish record");
    assert_eq!(finish.outcome, ActionOutcome::Failed);
    assert_eq!(finish.code.as_deref(), Some("git_worker_unavailable"));
}

#[test]
fn the_journal_target_names_only_the_operation_without_a_path() {
    let mut fixture = Fixture::new(reading(Access::Allow));
    let mut model = reading_model(&json!({"operation": "log", "revision": "main", "limit": 3}));
    fixture.run(None, &mut model).expect("turn completes");
    fixture.journal = None;
    let actions = fixture.actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(target_text(&actions[0]), Some("log"));
}

#[test]
fn a_denied_read_preference_refuses_a_call_the_model_was_never_offered() {
    let mut fixture = Fixture::new(reading(Access::Deny));
    let mut model = reading_model(&json!({"operation": "status"}));
    let error = fixture
        .run(None, &mut model)
        .expect_err("the denied read ends the turn like the file read tool");
    assert!(matches!(error, TurnError::ToolDenied(_)), "{error:?}");
    fixture.journal = None;
    let actions = fixture.actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].tool, ActionTool::GitRead);
    assert_eq!(
        actions[0].disposition,
        ActionDisposition::Refused {
            reason: RefusalReason::AccessDenied
        }
    );
}

#[test]
fn model_tools_off_refuses_the_call() {
    let mut fixture = Fixture::new(PermissionSet {
        model_tools: false,
        read: Access::Allow,
        ..PermissionSet::default()
    });
    let mut model = reading_model(&json!({"operation": "status"}));
    let error = fixture.run(None, &mut model).expect_err("denied");
    assert!(matches!(error, TurnError::ToolDenied(_)), "{error:?}");
}

// ----------------------------------------------------------------- approvals

#[test]
fn a_prompted_call_records_an_approval_that_review_reproduces_with_only_its_fields() {
    let mut fixture = Fixture::new(reading(Access::Prompt));
    let arguments = json!({"operation": "log", "revision": "main", "limit": 5});
    let mut model = reading_model(&arguments);
    fixture
        .run(None, &mut model)
        .expect("a pending approval does not fail the turn");

    assert!(
        model
            .result_for("git-1")
            .contains("The operator must approve this Git read"),
        "{}",
        model.result_for("git-1")
    );
    let approvals = fixture.approvals();
    assert_eq!(approvals.len(), 1);
    let pending = &approvals[0];
    assert_eq!(pending.state, ApprovalState::Pending);
    assert_eq!(pending.operation, ApprovalOperation::FileRead);
    assert_eq!(pending.summary, "git log main (limit 5)");
    assert!(!pending.writers_stopped);

    let recorded = arguments.to_string();
    let candidate = ReviewCandidate {
        tool: TOOL,
        arguments: &recorded,
    };
    let review = review_approval(&fixture.data, pending, &[candidate], None).expect("review");
    let ApprovalReview::Exact(request) = review else {
        panic!("the recorded call reproduces the digest: {review:?}");
    };
    assert_eq!(request.tool, TOOL);
    let fields: Vec<(&str, &str)> = request
        .fields
        .iter()
        .map(|field| (field.label, field.value.as_str()))
        .collect();
    assert_eq!(
        fields,
        [("Operation", "log"), ("Revision", "main"), ("Limit", "5")]
    );

    // Another limit, another revision, or another operation is another digest.
    for other in [
        json!({"operation": "log", "revision": "main", "limit": 6}),
        json!({"operation": "log", "revision": "dev", "limit": 5}),
        json!({"operation": "log", "limit": 5}),
        json!({"operation": "branches"}),
    ] {
        let text = other.to_string();
        let candidate = ReviewCandidate {
            tool: TOOL,
            arguments: &text,
        };
        assert_eq!(
            review_approval(&fixture.data, pending, &[candidate], None).expect("review"),
            ApprovalReview::Stale(StaleReason::NoMatchingRequest),
            "{text}"
        );
    }

    fixture.journal = None;
    let actions = fixture.actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(target_text(&actions[0]), Some("log"));
    assert_eq!(
        actions[0].disposition,
        ActionDisposition::Refused {
            reason: RefusalReason::ApprovalRequired {
                approval_id: pending.id
            }
        }
    );
}

#[test]
fn review_shows_a_staged_diff_path_and_every_present_field() {
    let mut fixture = Fixture::new(reading(Access::Prompt));
    let arguments = json!({"operation": "diff", "path": "src/a.rs", "staged": true});
    let mut model = reading_model(&arguments);
    fixture.run(None, &mut model).expect("turn completes");
    let pending = fixture.approvals().remove(0);
    let recorded = arguments.to_string();
    let review = review_approval(
        &fixture.data,
        &pending,
        &[ReviewCandidate {
            tool: TOOL,
            arguments: &recorded,
        }],
        None,
    )
    .expect("review");
    let ApprovalReview::Exact(request) = review else {
        panic!("{review:?}");
    };
    let fields: Vec<(&str, &str)> = request
        .fields
        .iter()
        .map(|field| (field.label, field.value.as_str()))
        .collect();
    assert_eq!(
        fields,
        [
            ("Operation", "diff"),
            ("Path", "src/a.rs"),
            ("Staged", "yes")
        ]
    );
}

#[test]
fn an_approved_call_passes_the_gate_on_the_later_identical_call_and_spends_the_approval() {
    let mut fixture = Fixture::new(reading(Access::Prompt));
    let arguments = json!({"operation": "show", "revision": "HEAD", "path": "src"});
    let mut first = reading_model(&arguments);
    fixture.run(None, &mut first).expect("first turn");
    let id = fixture.approvals()[0].id;
    fixture.decide(id, true);

    // The CLI path: the model repeats the identical call in a later turn.
    let mut second = reading_model(&arguments);
    fixture.run(None, &mut second).expect("second turn");
    let result = second.result_for("git-1");
    assert!(
        result.contains("\"error\":\"git_worker_unavailable\""),
        "the call ran past its gate and found no worker program: {result}"
    );
    assert_eq!(fixture.approvals()[0].state, ApprovalState::Consumed);

    fixture.journal = None;
    let actions = fixture.actions();
    let started = actions
        .iter()
        .find(|record| matches!(record.disposition, ActionDisposition::Executed { .. }))
        .expect("a start record");
    assert_eq!(started.tool, ActionTool::GitRead);
    assert_eq!(target_text(started), Some("show:src"));
    let ActionDisposition::Executed { authorization, .. } = &started.disposition else {
        unreachable!("matched above");
    };
    assert!(matches!(
        authorization,
        Authorization::Approval { approval_id, .. } if *approval_id == id
    ));
}

#[test]
fn an_approval_does_not_cover_another_request() {
    let mut fixture = Fixture::new(reading(Access::Prompt));
    let mut first = reading_model(&json!({"operation": "log", "limit": 5}));
    fixture.run(None, &mut first).expect("first turn");
    let id = fixture.approvals()[0].id;
    fixture.decide(id, true);

    let mut other = reading_model(&json!({"operation": "log", "limit": 6}));
    fixture.run(None, &mut other).expect("second turn");
    assert!(
        other
            .result_for("git-1")
            .contains("The operator must approve this Git read")
    );
    let approvals = fixture.approvals();
    assert_eq!(approvals.len(), 2);
    assert_eq!(approvals[0].state, ApprovalState::Approved, "unspent");
}

#[test]
fn a_file_read_approval_does_not_cover_a_git_read() {
    // The file read tool and the Git read share an approval operation but not
    // a digest domain, so one never consumes the other.
    let mut fixture = Fixture::new(reading(Access::Prompt));
    let mut file = ScriptedModel::new(vec![
        tool_reply(vec![json!({
            "id": "file-1",
            "type": "function",
            "function": {
                "name": "workspace_read_file",
                "arguments": json!({"path": "status"}).to_string()
            }
        })]),
        text_reply("done"),
    ]);
    fixture.run(None, &mut file).expect("file read turn");
    let id = fixture.approvals()[0].id;
    fixture.decide(id, true);

    let mut git = reading_model(&json!({"operation": "status"}));
    fixture.run(None, &mut git).expect("git turn");
    assert!(
        git.result_for("git-1")
            .contains("The operator must approve this Git read")
    );
    assert_eq!(fixture.approvals()[0].state, ApprovalState::Approved);
}

#[test]
fn a_denied_approval_refuses_the_same_call_again() {
    let mut fixture = Fixture::new(reading(Access::Prompt));
    let arguments = json!({"operation": "branches"});
    let mut first = reading_model(&arguments);
    fixture.run(None, &mut first).expect("first turn");
    let id = fixture.approvals()[0].id;
    fixture.decide(id, false);

    let mut second = reading_model(&arguments);
    fixture.run(None, &mut second).expect("second turn");
    let result = second.result_for("git-1");
    assert!(result.contains("approval_denied"), "{result}");
    assert!(result.contains("Do not retry it"), "{result}");
}
