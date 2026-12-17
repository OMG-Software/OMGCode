//! The model's file tools address a folder granted to the workspace (ADR-0118).
//!
//! These tests drive real turns with a scripted model, the real control store,
//! and the real file broker. Checkpointed edits and deletions need a protected
//! `.OMGCode` folder, which the broker refuses on a Windows temporary folder
//! whose permissions name an untrusted principal, so those two tools are tested
//! on Linux only, like the repository's other native apply tests.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use omgcode_core::action_journal::{
    ActionDisposition, ActionJournal, ActionRecord, RefusalReason, StoredTarget,
};
use omgcode_core::control::{
    ApprovalOperation, ApprovalState, ApprovalStatus, ControlStore, FolderAccess, now_unix,
};
use omgcode_core::policy::{Access, PermissionSet, WorkspaceId};
use omgcode_core::prompt::{self, BASE_PROMPT, BASE_PROMPT_VERSION};
use omgcode_core::session::{MessageRole, RequestManifest, SessionJournal};
use omgcode_core::turn::{
    ApprovalReview, ModelError, ReviewCandidate, ToolArguments, ToolCall, ToolCallError,
    ToolDefinition, ToolModel, ToolModelReply, ToolModelRequest, TurnError, TurnLimits,
    TurnRuntime, create_directory_tool_definition, create_tool_definition, delete_tool_definition,
    edit_tool_definition, memory_propose_tool_definition, multi_edit_tool_definition,
    rename_tool_definition, review_approval, tool_definitions,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const READ: FolderAccess = FolderAccess::new(true, false, false);
const WRITE: FolderAccess = FolderAccess::new(false, true, false);
const READ_WRITE: FolderAccess = FolderAccess::new(true, true, false);
const EXECUTE: FolderAccess = FolderAccess::new(false, false, true);

const READ_TOOL: &str = "workspace_read_file";
const LIST_TOOL: &str = "workspace_list_directory";
const CREATE_TOOL: &str = "workspace_create_file";
const MKDIR_TOOL: &str = "workspace_create_directory";
const RENAME_TOOL: &str = "workspace_rename_file";

struct Fixture {
    _temporary: TempDir,
    data: PathBuf,
    workspace: PathBuf,
    workspace_id: WorkspaceId,
    /// Closed while its events are read, because Windows locks an open one.
    journal: Option<SessionJournal>,
    journal_path: PathBuf,
}

impl Fixture {
    /// A workspace with model tools on, under the given `read` and `write`
    /// preferences, holding `own.txt` and no granted folder.
    fn new(read: Access, write: Access) -> Self {
        let temporary = TempDir::new().expect("private temporary directory");
        let data = temporary.path().join("application-data");
        let root = temporary.path().join("development-root");
        let workspace = root.join("workspace");
        fs::create_dir(&root).expect("create development root");
        fs::create_dir(&workspace).expect("create workspace");
        fs::write(workspace.join("own.txt"), "workspace text").expect("workspace file");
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
            .set_permissions(
                workspace_id,
                PermissionSet {
                    model_tools: true,
                    read,
                    write,
                    ..PermissionSet::default()
                },
                control.revision(),
            )
            .expect("enable model tools");
        drop(control);
        let journal =
            SessionJournal::create_with_workspace_id(&data, &workspace, "Folders", workspace_id)
                .expect("create session");
        let journal_path = journal.path().to_path_buf();
        Self {
            _temporary: temporary,
            data,
            workspace,
            workspace_id,
            journal: Some(journal),
            journal_path,
        }
    }

    fn journal(&self) -> &SessionJournal {
        self.journal.as_ref().expect("the journal is open")
    }

    fn control(&self) -> ControlStore {
        ControlStore::open_existing(&self.data)
            .expect("open control")
            .expect("control store")
    }

    /// Grant a new folder named `name`, beside the workspace and holding
    /// `note.txt` and `docs/a.md`. Returns where it is on disk.
    fn grant(&self, name: &str, access: FolderAccess) -> PathBuf {
        let folder = self._temporary.path().join("granted").join(name);
        fs::create_dir_all(folder.join("docs")).expect("granted folder");
        fs::write(folder.join("note.txt"), format!("{name} note")).expect("note");
        fs::write(folder.join("docs").join("a.md"), "# a").expect("doc");
        let mut control = self.control();
        let revision = control.revision();
        control
            .add_granted_folder(self.workspace_id, &folder, Some(name), access, revision)
            .expect("grant the folder");
        folder
    }

    fn turn(&mut self, calls: Vec<Value>) -> Seen {
        self.turn_with(calls, TurnLimits::default())
    }

    /// Run one turn in which the model makes `calls` and then replies, and
    /// return what the model was offered.
    fn turn_with(&mut self, calls: Vec<Value>, limits: TurnLimits) -> Seen {
        self.turn_with_filter(calls, limits, str::to_owned)
    }

    fn turn_with_filter(
        &mut self,
        calls: Vec<Value>,
        limits: TurnLimits,
        filter: impl Fn(&str) -> String,
    ) -> Seen {
        let mut model = ScriptedModel::with_calls(calls);
        let journal = self.journal.as_mut().expect("the journal is open");
        let mut runtime = TurnRuntime::new(journal, &self.data, self.workspace_id, limits)
            .expect("build runtime")
            .with_tool_text_filter(&filter);
        runtime
            .run(&mut model, "go", "", manifest())
            .expect("the turn completes");
        Seen {
            tools: model.offered,
        }
    }

    /// The text of every tool message of the session, in order.
    fn tool_messages(&self) -> Vec<String> {
        self.journal()
            .snapshot()
            .messages
            .iter()
            .filter(|message| message.role == MessageRole::Tool)
            .map(|message| message.text.clone())
            .collect()
    }

    /// The body of the JSON in tool message `index`.
    fn tool_body(&self, index: usize) -> Value {
        let messages = self.tool_messages();
        let message = messages.get(index).expect("a tool message");
        let (_, body) = message.split_once("]:\n").expect("a labelled result");
        serde_json::from_str(body).expect("a JSON body")
    }

    /// The code of every recorded tool result, in order.
    fn codes(&mut self) -> Vec<Option<String>> {
        self.journal = None;
        let codes = read_events(&self.journal_path)
            .iter()
            .filter(|event| event["type"] == "tool.completed")
            .map(|event| event["payload"]["code"].as_str().map(str::to_owned))
            .collect();
        self.journal = Some(SessionJournal::open(&self.journal_path).expect("reopen the session"));
        codes
    }

    fn actions(&self) -> Vec<ActionRecord> {
        ActionJournal::recent(&self.data, 100).expect("action records")
    }

    fn action(&self, call_id: &str) -> ActionRecord {
        self.actions()
            .into_iter()
            .find(|record| record.call_id == call_id)
            .unwrap_or_else(|| panic!("an action record for {call_id}"))
    }

    fn approvals(&self) -> Vec<ApprovalStatus> {
        self.control()
            .approval_statuses(now_unix())
            .expect("approval journal")
    }

    fn pending(&self, operation: ApprovalOperation) -> Vec<ApprovalStatus> {
        self.approvals()
            .into_iter()
            .filter(|status| {
                status.operation == operation && status.state == ApprovalState::Pending
            })
            .collect()
    }

    fn approve(&self, approval: &ApprovalStatus) {
        let mut control = self.control();
        if approval.operation == ApprovalOperation::FileWrite {
            control
                .approve_with_writers_stopped(approval.id, now_unix())
                .expect("approve the write");
        } else {
            control
                .decide_approval(approval.id, true, now_unix())
                .expect("approve the read");
        }
    }

    fn state(&self, id: Uuid) -> ApprovalState {
        self.control()
            .approval_status(id, now_unix())
            .expect("approval journal")
            .expect("approval status")
            .state
    }

    fn review(&self, approval: &ApprovalStatus) -> ApprovalReview {
        let requests = self.journal().tool_requests();
        let candidates: Vec<ReviewCandidate<'_>> = requests
            .iter()
            .map(|request| ReviewCandidate {
                tool: &request.tool,
                arguments: &request.arguments,
            })
            .collect();
        review_approval(&self.data, approval, &candidates, None).expect("review completes")
    }
}

/// What the scripted model was offered, request by request.
struct Seen {
    tools: Vec<Vec<ToolDefinition>>,
}

impl Seen {
    fn definition(&self, name: &str) -> &ToolDefinition {
        self.tools[0]
            .iter()
            .find(|definition| definition.name == name)
            .unwrap_or_else(|| panic!("{name} is offered"))
    }

    /// The names the tool's `folder` property allows, or `None` without one.
    fn folder_names(&self, name: &str) -> Option<Vec<String>> {
        let property = &self.definition(name).parameters["properties"]["folder"];
        if property.is_null() {
            return None;
        }
        Some(
            property["enum"]
                .as_array()
                .expect("an enum")
                .iter()
                .map(|value| value.as_str().expect("a name").to_owned())
                .collect(),
        )
    }
}

struct ScriptedModel {
    replies: VecDeque<Result<ToolModelReply, ModelError>>,
    offered: Vec<Vec<ToolDefinition>>,
}

impl ScriptedModel {
    fn with_calls(calls: Vec<Value>) -> Self {
        Self {
            replies: VecDeque::from([
                Ok(ToolModelReply {
                    content: String::new(),
                    tool_calls: calls,
                    finish_reason: "tool_calls".to_owned(),
                    usage: None,
                }),
                Ok(ToolModelReply {
                    content: "reported".to_owned(),
                    tool_calls: Vec::new(),
                    finish_reason: "stop".to_owned(),
                    usage: None,
                }),
            ]),
            offered: Vec::new(),
        }
    }
}

impl ToolModel for ScriptedModel {
    fn complete(&mut self, request: ToolModelRequest<'_>) -> Result<ToolModelReply, ModelError> {
        self.offered.push(request.tools.to_vec());
        self.replies
            .pop_front()
            .unwrap_or(Err(ModelError::InvalidResponse))
    }
}

/// Gives the data root a protected DACL for the current user only, as the
/// Windows checkpoint store requires of its private root.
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

fn call(id: &str, name: &str, arguments: Value) -> Value {
    json!({
        "id": id,
        "type": "function",
        "function": {"name": name, "arguments": arguments.to_string()}
    })
}

fn read_events(path: &Path) -> Vec<Value> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).expect("bounded JSONL event"))
        .collect()
}

fn path_target(record: &ActionRecord) -> Vec<String> {
    record
        .targets
        .iter()
        .map(|target| match target {
            StoredTarget::Path(path) => path.clone(),
            StoredTarget::Withheld(_) => String::from("(withheld)"),
        })
        .collect()
}

fn refusal(record: &ActionRecord) -> RefusalReason {
    match &record.disposition {
        ActionDisposition::Refused { reason } => *reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The wire text of one tool definition, to compare byte for byte.
fn wire(definition: &ToolDefinition) -> String {
    serde_json::to_string(definition).expect("serialize a definition")
}

// ---------------------------------------------------------------------------
// Parsing

#[test]
fn the_folder_argument_is_a_strictly_validated_name_on_the_eight_file_tools_only() {
    let file_tools = [
        (READ_TOOL, json!({"path": "a.txt"})),
        (LIST_TOOL, json!({"path": ""})),
        (
            "workspace_edit_file",
            json!({"path": "a", "old_text": "x", "new_text": "y"}),
        ),
        (
            "workspace_multi_edit_file",
            json!({"path": "a", "edits": [{"old_text": "x", "new_text": "y"}]}),
        ),
        (CREATE_TOOL, json!({"path": "a", "content": ""})),
        (MKDIR_TOOL, json!({"path": "a"})),
        (RENAME_TOOL, json!({"from": "a", "to": "b"})),
        ("workspace_delete_file", json!({"path": "a"})),
    ];
    for (tool, arguments) in file_tools {
        let parse = |folder: Option<Value>| {
            let mut arguments = arguments.clone();
            if let Some(folder) = folder {
                arguments["folder"] = folder;
            }
            ToolCall::parse(&call("c-1", tool, arguments))
        };
        assert_eq!(parse(None).expect("no folder").folder, None, "{tool}");
        let parsed = parse(Some(json!("docs"))).expect("a folder name");
        assert_eq!(parsed.folder.as_deref(), Some("docs"), "{tool}");
        assert!(parsed.arguments_json().contains("\"folder\":\"docs\""));
        for invalid in [
            json!(""),
            json!(7),
            json!(null),
            json!(["docs"]),
            json!("-docs"),
            json!("do cs"),
            json!("do/cs"),
            json!(".."),
            json!("a".repeat(33)),
            json!("d\u{e9}cs"),
        ] {
            assert_eq!(
                parse(Some(invalid.clone())).expect_err("an invalid folder"),
                ToolCallError::InvalidArguments,
                "{tool} {invalid}"
            );
        }
        assert!(parse(Some(json!("a".repeat(32)))).is_ok());
    }
    // The command and web tools have no such argument.
    for (tool, arguments) in [
        (
            "workspace_run_command",
            json!({"profile": "system", "program": "x", "folder": "docs"}),
        ),
        (
            "web_fetch",
            json!({"url": "https://example.com", "folder": "docs"}),
        ),
    ] {
        assert_eq!(
            ToolCall::parse(&call("c-1", tool, arguments)).expect_err("no folder here"),
            ToolCallError::InvalidArguments,
            "{tool}"
        );
    }
    // The folder never changes the path the call carries.
    let parsed = ToolCall::parse(&call(
        "c-1",
        READ_TOOL,
        json!({"folder": "docs", "path": "a.txt"}),
    ))
    .expect("a folder read");
    assert!(matches!(
        parsed.arguments,
        ToolArguments::ReadFile { ref path, .. } if path == "a.txt"
    ));
}

#[test]
fn an_invalid_folder_value_is_a_recoverable_refusal_and_the_turn_continues() {
    let mut fixture = Fixture::new(Access::Allow, Access::Deny);
    fixture.grant("ref", READ);
    fixture.turn(vec![
        call(
            "c-1",
            READ_TOOL,
            json!({"folder": "bad name", "path": "note.txt"}),
        ),
        call("c-2", READ_TOOL, json!({"folder": 3, "path": "note.txt"})),
        call(
            "c-3",
            READ_TOOL,
            json!({"folder": "ref", "path": "note.txt"}),
        ),
    ]);
    assert_eq!(
        fixture.codes(),
        [Some("invalid_arguments"), Some("invalid_arguments"), None].map(|c| c.map(str::to_owned))
    );
    assert_eq!(
        refusal(&fixture.action("c-1")),
        RefusalReason::InvalidArguments
    );
}

// ---------------------------------------------------------------------------
// Definitions

#[test]
fn with_no_granted_folder_every_definition_is_byte_for_byte_unchanged() {
    let mut fixture = Fixture::new(Access::Allow, Access::Prompt);
    let seen = fixture.turn(vec![]);
    let offered: Vec<String> = seen.tools[0].iter().map(wire).collect();
    let expected: Vec<String> = tool_definitions()
        .iter()
        .chain([
            &edit_tool_definition(),
            &multi_edit_tool_definition(),
            &create_tool_definition(),
            &rename_tool_definition(),
            &delete_tool_definition(),
            &create_directory_tool_definition(),
            &memory_propose_tool_definition(),
        ])
        .map(wire)
        .collect();
    assert_eq!(offered, expected);
    assert!(offered.iter().all(|text| !text.contains("folder")));
}

#[test]
fn a_folder_that_carries_no_needed_tick_is_not_offered_and_an_execute_only_folder_never_is() {
    let mut fixture = Fixture::new(Access::Allow, Access::Prompt);
    fixture.grant("only-exec", EXECUTE);
    let seen = fixture.turn(vec![]);
    for definition in &seen.tools[0] {
        assert!(
            definition.parameters["properties"]["folder"].is_null(),
            "{} names a folder",
            definition.name
        );
    }
}

#[test]
fn the_folder_property_lists_exactly_the_folders_with_the_needed_ticks() {
    let mut fixture = Fixture::new(Access::Allow, Access::Prompt);
    fixture.grant("docs", READ);
    fixture.grant("scratch", READ_WRITE);
    fixture.grant("blind", WRITE);
    fixture.grant("tools", EXECUTE);
    let seen = fixture.turn(vec![]);
    let both = Some(vec!["docs".to_owned(), "scratch".to_owned()]);
    assert_eq!(seen.folder_names(READ_TOOL), both);
    assert_eq!(seen.folder_names(LIST_TOOL), both);
    // A write tool performs a live read first, so it needs both ticks.
    for tool in [
        "workspace_edit_file",
        "workspace_multi_edit_file",
        CREATE_TOOL,
        MKDIR_TOOL,
        RENAME_TOOL,
        "workspace_delete_file",
    ] {
        assert_eq!(
            seen.folder_names(tool),
            Some(vec!["scratch".to_owned()]),
            "{tool}"
        );
    }
    let property = &seen.definition(READ_TOOL).parameters["properties"]["folder"];
    assert_eq!(property["type"], "string");
    assert!(
        property["description"]
            .as_str()
            .is_some_and(|text| !text.is_empty() && text.matches(". ").count() <= 1),
        "one short sentence or two: {property}"
    );
    // Nothing else about the definition changes: `folder` is optional.
    assert!(
        seen.definition(READ_TOOL).parameters["required"]
            .as_array()
            .expect("required")
            .iter()
            .all(|name| name != "folder")
    );
}

#[test]
fn sixteen_folders_of_the_longest_names_add_a_bounded_amount_to_the_definitions() {
    let mut fixture = Fixture::new(Access::Allow, Access::Prompt);
    for index in 0..16 {
        let name = format!("{index:x}{}", "n".repeat(31));
        fixture.grant(&name, READ_WRITE);
    }
    let seen = fixture.turn(vec![]);
    let with: usize = seen.tools[0]
        .iter()
        .map(|definition| wire(definition).len())
        .sum();
    let without: usize = tool_definitions()
        .iter()
        .chain([
            &edit_tool_definition(),
            &multi_edit_tool_definition(),
            &create_tool_definition(),
            &rename_tool_definition(),
            &delete_tool_definition(),
            &create_directory_tool_definition(),
            &memory_propose_tool_definition(),
        ])
        .map(|definition| wire(definition).len())
        .sum();
    println!("eight tools: {without} bytes without folders, {with} with sixteen");
    // Eight tools, each with at most sixteen 32-byte names, a quote and a
    // comma apiece, and one description of under 200 bytes.
    let most = 8 * (16 * 35 + 200);
    assert!(
        with > without && with - without <= most,
        "{}",
        with - without
    );
}

// ---------------------------------------------------------------------------
// Dispatch

#[test]
fn a_granted_folder_is_read_and_listed_and_the_workspace_is_left_alone() {
    let mut fixture = Fixture::new(Access::Allow, Access::Deny);
    fixture.grant("ref", READ);
    let folder_id = fixture
        .control()
        .granted_folder_named(fixture.workspace_id, "ref")
        .expect("the granted folder")
        .id()
        .to_string();
    fixture.turn(vec![
        call(
            "c-1",
            READ_TOOL,
            json!({"folder": "ref", "path": "note.txt"}),
        ),
        call("c-2", LIST_TOOL, json!({"folder": "ref", "path": ""})),
        call("c-3", LIST_TOOL, json!({"folder": "ref", "path": "docs"})),
        call("c-4", READ_TOOL, json!({"path": "own.txt"})),
    ]);
    assert_eq!(
        fixture.codes(),
        [None, None, None, None].map(|c: Option<&str>| c.map(str::to_owned))
    );
    let read = fixture.tool_body(0);
    assert_eq!(read["folder"], "ref");
    assert_eq!(read["folder_id"], folder_id);
    assert_eq!(read["path"], "note.txt");
    assert_eq!(read["text"], "ref note");
    let root = fixture.tool_body(1);
    assert_eq!(root["folder"], "ref");
    assert_eq!(root["folder_id"], folder_id);
    let names: Vec<&str> = root["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    assert!(
        names.contains(&"note.txt") && names.contains(&"docs"),
        "{names:?}"
    );
    assert!(!names.contains(&"own.txt"));
    assert_eq!(fixture.tool_body(2)["entries"][0]["name"], "a.md");
    // The same call without a folder is the workspace, with its old bytes.
    let own = fixture.tool_body(3);
    assert_eq!(own["text"], "workspace text");
    assert!(own.get("folder").is_none(), "{own}");
    assert!(own.get("folder_id").is_none(), "{own}");
    // The action journal names each target with the folder, and the record
    // still carries the owning workspace.
    assert_eq!(path_target(&fixture.action("c-1")), ["@ref/note.txt"]);
    assert_eq!(path_target(&fixture.action("c-2")), ["@ref/"]);
    assert_eq!(path_target(&fixture.action("c-3")), ["@ref/docs"]);
    assert_eq!(path_target(&fixture.action("c-4")), ["own.txt"]);
    for id in ["c-1", "c-2", "c-3", "c-4"] {
        assert_eq!(fixture.action(id).workspace_id, fixture.workspace_id);
    }
}

#[test]
fn a_filtered_result_with_no_folder_binding_is_withheld() {
    let mut fixture = Fixture::new(Access::Allow, Access::Deny);
    fixture.grant("ref", READ);
    fixture.turn_with_filter(
        vec![call(
            "c-1",
            READ_TOOL,
            json!({"folder": "ref", "path": "note.txt"}),
        )],
        TurnLimits::default(),
        |text| text.replace("folder_id", "redacted"),
    );
    let messages = fixture.tool_messages();
    assert_eq!(
        messages,
        ["Tool result withheld because its folder ID could not be preserved."]
    );
}

#[test]
fn a_file_rejected_by_the_text_guard_returns_no_slice() {
    let mut fixture = Fixture::new(Access::Allow, Access::Deny);
    let folder = fixture.grant("ref", READ);
    fs::write(folder.join("guarded.txt"), "sensitive-file-marker").expect("guarded file");
    let mut model = ScriptedModel::with_calls(vec![
        call(
            "c-1",
            READ_TOOL,
            json!({"folder": "ref", "path": "guarded.txt", "max_bytes": 5}),
        ),
        call(
            "c-2",
            READ_TOOL,
            json!({"folder": "ref", "path": "guarded.txt", "offset": 5}),
        ),
        call(
            "c-3",
            READ_TOOL,
            json!({"folder": "ref", "path": "note.txt", "max_bytes": 3}),
        ),
        call(
            "c-4",
            READ_TOOL,
            json!({"folder": "ref", "path": "guarded.txt"}),
        ),
    ]);
    let guard = |text: &str| !text.contains("sensitive-file-marker");
    let redact = |text: &str| text.replace("sensitive-file-marker", "[REDACTED]");
    TurnRuntime::new(
        fixture.journal.as_mut().expect("open journal"),
        &fixture.data,
        fixture.workspace_id,
        TurnLimits::default(),
    )
    .expect("build runtime")
    .with_file_text_guard(&guard)
    .with_tool_text_filter(&redact)
    .run(&mut model, "go", "", manifest())
    .expect("refusals are recoverable");
    for index in [0, 1] {
        let result = fixture.tool_body(index);
        assert_eq!(result["error"], "file_contains_protected_text");
        assert!(result.get("text").is_none());
    }
    assert_eq!(fixture.tool_body(2)["text"], "ref");
    assert_eq!(fixture.tool_body(3)["text"], "[REDACTED]");
}

#[test]
fn a_grant_withdrawn_between_requests_prevents_resending_its_results() {
    for saved in [false, true] {
        let mut fixture = Fixture::new(Access::Allow, Access::Deny);
        fixture.grant("ref", READ);
        let id = fixture
            .control()
            .granted_folder_named(fixture.workspace_id, "ref")
            .expect("folder grant")
            .id();
        let folder_read = call(
            "c-1",
            READ_TOOL,
            json!({"folder": "ref", "path": "note.txt"}),
        );
        let calls = if saved {
            fixture.turn(vec![folder_read]);
            vec![call("c-2", READ_TOOL, json!({"path": "own.txt"}))]
        } else {
            vec![folder_read]
        };
        let mut model = ScriptedModel::with_calls(calls);
        let withdraw = |text: &str| {
            let mut control = ControlStore::open(&fixture.data).expect("control store");
            control
                .remove_granted_folder(id, control.revision())
                .expect("withdraw folder");
            text.to_owned()
        };
        let error = TurnRuntime::new(
            fixture.journal.as_mut().expect("open journal"),
            &fixture.data,
            fixture.workspace_id,
            TurnLimits::default(),
        )
        .expect("build runtime")
        .with_tool_text_filter(&withdraw)
        .run(&mut model, "go", "", manifest())
        .expect_err("withdrawal prevents the second request");
        assert!(
            matches!(error, TurnError::FolderAccessWithdrawn),
            "{error:?}"
        );
        assert_eq!(model.offered.len(), 1);
    }
}

#[test]
fn a_path_cannot_leave_the_granted_folder() {
    let mut fixture = Fixture::new(Access::Allow, Access::Deny);
    let folder = fixture.grant("ref", READ);
    fs::write(
        folder.parent().expect("parent").join("outside.txt"),
        "outside",
    )
    .expect("sibling");
    fixture.turn(vec![
        call(
            "c-1",
            READ_TOOL,
            json!({"folder": "ref", "path": "../outside.txt"}),
        ),
        call(
            "c-2",
            READ_TOOL,
            json!({"folder": "ref", "path": "docs/../../outside.txt"}),
        ),
        call("c-3", LIST_TOOL, json!({"folder": "ref", "path": ".."})),
    ]);
    assert_eq!(
        fixture.codes(),
        [
            Some("invalid_path"),
            Some("invalid_path"),
            Some("invalid_path")
        ]
        .map(|code| code.map(str::to_owned))
    );
    assert!(
        fixture
            .tool_messages()
            .iter()
            .all(|text| !text.contains("outside"))
    );
}

#[test]
fn a_write_tool_changes_the_granted_folder_and_never_the_workspace() {
    let mut fixture = Fixture::new(Access::Allow, Access::Allow);
    let folder = fixture.grant("scratch", READ_WRITE);
    fixture.turn(vec![
        call(
            "c-1",
            MKDIR_TOOL,
            json!({"folder": "scratch", "path": "made"}),
        ),
        call(
            "c-2",
            CREATE_TOOL,
            json!({"folder": "scratch", "path": "made/new.txt", "content": "hello"}),
        ),
        call(
            "c-3",
            RENAME_TOOL,
            json!({"folder": "scratch", "from": "made/new.txt", "to": "moved.txt"}),
        ),
        call(
            "c-4",
            CREATE_TOOL,
            json!({"path": "plain.txt", "content": "workspace"}),
        ),
    ]);
    assert_eq!(
        fs::read_to_string(folder.join("moved.txt")).expect("moved in the folder"),
        "hello"
    );
    assert!(folder.join("made").is_dir());
    assert!(!folder.join("made").join("new.txt").exists());
    assert!(!fixture.workspace.join("made").exists());
    assert!(!fixture.workspace.join("moved.txt").exists());
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("plain.txt")).expect("workspace file"),
        "workspace"
    );
    assert!(!folder.join("plain.txt").exists());
    assert_eq!(fixture.codes(), vec![None; 4]);
    for (index, name) in [(0, "made"), (1, "made/new.txt"), (2, "moved.txt")] {
        let body = fixture.tool_body(index);
        assert_eq!(body["folder"], "scratch", "{body}");
        assert!(body["status"] == "created" || body["status"] == "renamed");
        let _ = name;
    }
    assert!(fixture.tool_body(3).get("folder").is_none());
    assert_eq!(path_target(&fixture.action("c-1")), ["@scratch/made"]);
    assert_eq!(
        path_target(&fixture.action("c-2")),
        ["@scratch/made/new.txt"]
    );
    assert_eq!(
        path_target(&fixture.action("c-3")),
        ["@scratch/made/new.txt", "@scratch/moved.txt"]
    );
    assert_eq!(path_target(&fixture.action("c-4")), ["plain.txt"]);
}

#[test]
fn an_unknown_folder_name_is_refused_and_never_falls_back_to_the_workspace() {
    let mut fixture = Fixture::new(Access::Allow, Access::Allow);
    fixture.grant("ref", READ_WRITE);
    fixture.turn(vec![
        // `own.txt` exists in the workspace, not in any folder.
        call(
            "c-1",
            READ_TOOL,
            json!({"folder": "nope", "path": "own.txt"}),
        ),
        call(
            "c-2",
            CREATE_TOOL,
            json!({"folder": "nope", "path": "x.txt", "content": "x"}),
        ),
        call(
            "c-3",
            READ_TOOL,
            json!({"folder": "ref", "path": "note.txt"}),
        ),
    ]);
    assert_eq!(
        fixture.codes(),
        [Some("folder_not_granted"), Some("folder_not_granted"), None]
            .map(|code| code.map(str::to_owned))
    );
    let refused = fixture.tool_body(0);
    assert_eq!(refused["error"], "folder_not_granted");
    assert_eq!(refused["folder"], "nope");
    assert!(!fixture.tool_messages()[0].contains("workspace text"));
    assert!(!fixture.workspace.join("x.txt").exists());
    // Recorded as refused, with the target as the model named it, and the
    // turn went on to the third call.
    assert_eq!(
        refusal(&fixture.action("c-1")),
        RefusalReason::InvalidRequest
    );
    assert_eq!(path_target(&fixture.action("c-1")), ["@nope/own.txt"]);
    assert_eq!(
        refusal(&fixture.action("c-2")),
        RefusalReason::InvalidRequest
    );
    assert_eq!(fixture.tool_body(2)["text"], "ref note");
}

#[test]
fn a_folder_without_the_needed_tick_is_denied_by_name_and_recorded_as_refused() {
    let mut fixture = Fixture::new(Access::Allow, Access::Allow);
    let read_only = fixture.grant("docs", READ);
    let write_only = fixture.grant("blind", WRITE);
    fixture.turn(vec![
        call(
            "c-1",
            CREATE_TOOL,
            json!({"folder": "docs", "path": "x.txt", "content": "x"}),
        ),
        call(
            "c-2",
            READ_TOOL,
            json!({"folder": "blind", "path": "note.txt"}),
        ),
        call("c-3", LIST_TOOL, json!({"folder": "blind", "path": ""})),
        // A write tool performs a live read first, so write alone is not enough.
        call(
            "c-4",
            CREATE_TOOL,
            json!({"folder": "blind", "path": "x.txt", "content": "x"}),
        ),
        call(
            "c-5",
            RENAME_TOOL,
            json!({"folder": "docs", "from": "note.txt", "to": "n.txt"}),
        ),
        call(
            "c-6",
            READ_TOOL,
            json!({"folder": "docs", "path": "note.txt"}),
        ),
    ]);
    assert_eq!(
        fixture.codes(),
        [
            Some("folder_access_denied"),
            Some("folder_access_denied"),
            Some("folder_access_denied"),
            Some("folder_access_denied"),
            Some("folder_access_denied"),
            None,
        ]
        .map(|code| code.map(str::to_owned))
    );
    let body = fixture.tool_body(0);
    assert_eq!(body["error"], "folder_access_denied");
    assert_eq!(body["folder"], "docs");
    for id in ["c-1", "c-2", "c-3", "c-4", "c-5"] {
        assert_eq!(
            refusal(&fixture.action(id)),
            RefusalReason::AccessDenied,
            "{id}"
        );
    }
    assert!(!read_only.join("x.txt").exists() && !read_only.join("n.txt").exists());
    assert!(!write_only.join("x.txt").exists());
    // The turn went on to the permitted call.
    assert_eq!(fixture.tool_body(5)["text"], "docs note");
}

#[test]
fn the_name_is_resolved_at_dispatch_so_a_grant_removed_after_the_offer_resolves_nothing() {
    let mut fixture = Fixture::new(Access::Allow, Access::Deny);
    fixture.grant("ref", READ);
    let mut model = ScriptedModel {
        replies: VecDeque::new(),
        offered: Vec::new(),
    };
    // The model is offered `ref`, then the operator removes the grant while
    // the model thinks, and the call still names it.
    struct RemovingModel<'a> {
        inner: &'a mut ScriptedModel,
        data: PathBuf,
        workspace_id: WorkspaceId,
        requests: usize,
    }
    impl ToolModel for RemovingModel<'_> {
        fn complete(
            &mut self,
            request: ToolModelRequest<'_>,
        ) -> Result<ToolModelReply, ModelError> {
            self.requests += 1;
            let reply = self.inner.complete(request);
            if self.requests == 1 {
                let mut control = ControlStore::open_existing(&self.data)
                    .expect("open control")
                    .expect("control store");
                let id = control
                    .granted_folders(self.workspace_id)
                    .next()
                    .expect("the grant")
                    .id();
                let revision = control.revision();
                control
                    .remove_granted_folder(id, revision)
                    .expect("remove the grant");
            }
            reply
        }
    }
    model.replies = VecDeque::from([
        Ok(ToolModelReply {
            content: String::new(),
            tool_calls: vec![call(
                "c-1",
                READ_TOOL,
                json!({"folder": "ref", "path": "note.txt"}),
            )],
            finish_reason: "tool_calls".to_owned(),
            usage: None,
        }),
        Ok(ToolModelReply {
            content: "reported".to_owned(),
            tool_calls: Vec::new(),
            finish_reason: "stop".to_owned(),
            usage: None,
        }),
    ]);
    let mut wrapper = RemovingModel {
        inner: &mut model,
        data: fixture.data.clone(),
        workspace_id: fixture.workspace_id,
        requests: 0,
    };
    let journal = fixture.journal.as_mut().expect("the journal is open");
    let mut runtime = TurnRuntime::new(
        journal,
        &fixture.data,
        fixture.workspace_id,
        TurnLimits::default(),
    )
    .expect("build runtime");
    runtime
        .run(&mut wrapper, "go", "", manifest())
        .expect("the turn completes");
    assert_eq!(
        model.offered[0][0].parameters["properties"]["folder"]["enum"],
        json!(["ref"])
    );
    assert_eq!(fixture.codes(), [Some("folder_not_granted".to_owned())]);
}

#[test]
fn a_read_with_a_folder_still_fits_the_selected_message_limit() {
    let mut fixture = Fixture::new(Access::Allow, Access::Deny);
    let folder = fixture.grant("ref", READ);
    fs::write(folder.join("quotes.txt"), "\"".repeat(1_000)).expect("quoted file");
    let limits = TurnLimits {
        max_result_bytes: 1024,
        ..TurnLimits::default()
    };
    fixture.turn_with(
        vec![call(
            "c-1",
            READ_TOOL,
            json!({"folder": "ref", "path": "quotes.txt", "max_bytes": 1024}),
        )],
        limits,
    );
    let message = &fixture.tool_messages()[0];
    assert!(message.len() <= 1024, "{} bytes", message.len());
    let body = fixture.tool_body(0);
    assert_eq!(body["folder"], "ref");
    assert_eq!(body["truncated"], true);
    assert!(
        body["next_offset"]
            .as_u64()
            .is_some_and(|next| next > 0 && next < 1_000)
    );
}

// ---------------------------------------------------------------------------
// Approvals and review

#[test]
fn an_approval_for_a_folder_path_cannot_authorize_the_workspace_path_and_the_reverse() {
    let mut fixture = Fixture::new(Access::Allow, Access::Prompt);
    let folder = fixture.grant("docs", READ_WRITE);
    let in_folder = || {
        call(
            "c-folder",
            CREATE_TOOL,
            json!({"folder": "docs", "path": "a.txt", "content": "same"}),
        )
    };
    let in_workspace = || {
        call(
            "c-work",
            CREATE_TOOL,
            json!({"path": "a.txt", "content": "same"}),
        )
    };

    fixture.turn(vec![in_folder(), in_workspace()]);
    let pending = fixture.pending(ApprovalOperation::FileWrite);
    assert_eq!(pending.len(), 2, "{pending:?}");
    assert_ne!(pending[0].request_sha256, pending[1].request_sha256);
    // Both belong to the owning workspace and the one session.
    assert!(
        pending
            .iter()
            .all(|status| status.workspace_id == fixture.workspace_id)
    );
    let folder_approval = pending
        .iter()
        .find(|status| status.summary.contains("in folder \"docs\""))
        .expect("the summary names the folder");
    let workspace_approval = pending
        .iter()
        .find(|status| !status.summary.contains("folder"))
        .expect("the workspace summary names no folder");
    assert!(
        folder_approval
            .summary
            .starts_with("create a.txt in folder \"docs\": 4 bytes")
    );
    assert!(
        workspace_approval
            .summary
            .starts_with("create a.txt: 4 bytes")
    );

    // Approving the folder's request lets only the folder's call run.
    fixture.approve(folder_approval);
    fixture.turn(vec![call(
        "c-2",
        CREATE_TOOL,
        json!({"path": "a.txt", "content": "same"}),
    )]);
    assert!(
        !fixture.workspace.join("a.txt").exists(),
        "the workspace call was not covered"
    );
    assert_eq!(fixture.state(folder_approval.id), ApprovalState::Approved);
    assert!(!folder.join("a.txt").exists());

    fixture.turn(vec![call(
        "c-3",
        CREATE_TOOL,
        json!({"folder": "docs", "path": "a.txt", "content": "same"}),
    )]);
    assert_eq!(
        fs::read_to_string(folder.join("a.txt")).expect("created"),
        "same"
    );
    assert!(!fixture.workspace.join("a.txt").exists());
    assert_eq!(fixture.state(folder_approval.id), ApprovalState::Consumed);

    // The reverse: an approved workspace request does not cover the folder.
    fixture.approve(workspace_approval);
    fs::remove_file(folder.join("a.txt")).expect("clear the folder file");
    fixture.turn(vec![call(
        "c-4",
        CREATE_TOOL,
        json!({"folder": "docs", "path": "a.txt", "content": "same"}),
    )]);
    assert!(
        !folder.join("a.txt").exists(),
        "the folder call was not covered"
    );
    assert_eq!(
        fixture.state(workspace_approval.id),
        ApprovalState::Approved
    );
    fixture.turn(vec![call(
        "c-5",
        CREATE_TOOL,
        json!({"path": "a.txt", "content": "same"}),
    )]);
    assert_eq!(
        fs::read_to_string(fixture.workspace.join("a.txt")).expect("created"),
        "same"
    );
    assert_eq!(
        fixture.state(workspace_approval.id),
        ApprovalState::Consumed
    );
}

#[test]
fn review_reproduces_a_folder_digest_and_names_the_folder() {
    let mut fixture = Fixture::new(Access::Allow, Access::Prompt);
    fixture.grant("docs", READ_WRITE);
    fixture.turn(vec![
        call(
            "c-1",
            CREATE_TOOL,
            json!({"folder": "docs", "path": "a.txt", "content": "same"}),
        ),
        call("c-2", MKDIR_TOOL, json!({"folder": "docs", "path": "sub"})),
    ]);
    let pending = fixture.pending(ApprovalOperation::FileWrite);
    assert_eq!(pending.len(), 2);
    for approval in &pending {
        let ApprovalReview::Exact(reviewed) = fixture.review(approval) else {
            panic!("a folder request reproduces its digest: {approval:?}");
        };
        assert_eq!(
            reviewed.fields[0].label, "Folder",
            "the folder comes first: {reviewed:?}"
        );
        assert_eq!(reviewed.fields[0].value, "docs");
        assert!(
            reviewed.tool == "workspace_create_file" || reviewed.tool == MKDIR_TOOL,
            "{}",
            reviewed.tool
        );
    }

    // A workspace request is not what a folder approval is bound to, even
    // with the same path and content.
    let workspace_only = [ReviewCandidate {
        tool: CREATE_TOOL,
        arguments: r#"{"path":"a.txt","content":"same"}"#,
    }];
    let created = pending
        .iter()
        .find(|status| status.summary.starts_with("create "))
        .expect("the create approval");
    assert!(matches!(
        review_approval(&fixture.data, created, &workspace_only, None).expect("review"),
        ApprovalReview::Stale(_)
    ));
    let folder_candidate = [ReviewCandidate {
        tool: CREATE_TOOL,
        arguments: r#"{"folder":"docs","path":"a.txt","content":"same"}"#,
    }];
    assert!(matches!(
        review_approval(&fixture.data, created, &folder_candidate, None).expect("review"),
        ApprovalReview::Exact(_)
    ));
    // Another folder's name is another request.
    let other = [ReviewCandidate {
        tool: CREATE_TOOL,
        arguments: r#"{"folder":"other","path":"a.txt","content":"same"}"#,
    }];
    assert!(matches!(
        review_approval(&fixture.data, created, &other, None).expect("review"),
        ApprovalReview::Stale(_)
    ));
}

#[test]
fn a_read_approval_binds_the_folder_and_review_reproduces_it() {
    let mut fixture = Fixture::new(Access::Prompt, Access::Deny);
    fixture.grant("ref", READ);
    fs::write(fixture.workspace.join("note.txt"), "workspace note").expect("same name");
    fixture.turn(vec![
        call(
            "c-1",
            READ_TOOL,
            json!({"folder": "ref", "path": "note.txt"}),
        ),
        call("c-2", READ_TOOL, json!({"path": "note.txt"})),
    ]);
    let pending = fixture.pending(ApprovalOperation::FileRead);
    assert_eq!(pending.len(), 2, "{pending:?}");
    assert_ne!(pending[0].request_sha256, pending[1].request_sha256);
    let folder_approval = pending
        .iter()
        .find(|status| status.summary.contains("in folder \"ref\""))
        .expect("the summary names the folder");
    assert_eq!(
        folder_approval.summary,
        "read note.txt in folder \"ref\": up to 8192 bytes"
    );
    let ApprovalReview::Exact(reviewed) = fixture.review(folder_approval) else {
        panic!("review reproduces the read");
    };
    assert_eq!(reviewed.fields[0].label, "Folder");
    assert_eq!(reviewed.fields[0].value, "ref");

    // Approving the folder read runs only the folder read.
    fixture.approve(folder_approval);
    fixture.turn(vec![
        call("c-3", READ_TOOL, json!({"path": "note.txt"})),
        call(
            "c-4",
            READ_TOOL,
            json!({"folder": "ref", "path": "note.txt"}),
        ),
    ]);
    let messages = fixture.tool_messages();
    assert!(messages[2].contains("approval_required"), "{}", messages[2]);
    assert!(messages[3].contains("ref note"), "{}", messages[3]);
    assert!(!messages[3].contains("workspace note"));
    assert_eq!(fixture.state(folder_approval.id), ApprovalState::Consumed);
}

// ---------------------------------------------------------------------------
// Checkpointed tools: Linux only (see the module description).

#[cfg(target_os = "linux")]
#[test]
fn an_approved_edit_and_delete_keep_their_checkpoint_in_the_granted_folder() {
    let mut fixture = Fixture::new(Access::Allow, Access::Prompt);
    let folder = fixture.grant("scratch", READ_WRITE);
    let edit = || {
        call(
            "c-edit",
            "workspace_edit_file",
            json!({"folder": "scratch", "path": "note.txt", "old_text": "scratch note", "new_text": "edited"}),
        )
    };
    fixture.turn(vec![edit()]);
    let pending = fixture.pending(ApprovalOperation::FileWrite);
    assert_eq!(pending.len(), 1);
    assert!(
        pending[0]
            .summary
            .starts_with("edit note.txt in folder \"scratch\": ")
    );
    let ApprovalReview::Exact(reviewed) = fixture.review(&pending[0]) else {
        panic!("review reproduces the edit");
    };
    assert_eq!(reviewed.fields[0].label, "Folder");
    fixture.approve(&pending[0]);
    fixture.turn(vec![edit()]);
    assert_eq!(
        fs::read_to_string(folder.join("note.txt")).expect("edited"),
        "edited"
    );
    assert!(
        folder.join(".OMGCode").is_dir(),
        "the checkpoint is in the folder"
    );
    assert!(!fixture.workspace.join(".OMGCode").exists());

    let delete = || {
        call(
            "c-delete",
            "workspace_delete_file",
            json!({"folder": "scratch", "path": "docs/a.md"}),
        )
    };
    fixture.turn(vec![delete()]);
    let pending = fixture.pending(ApprovalOperation::FileWrite);
    assert_eq!(pending.len(), 1);
    fixture.approve(&pending[0]);
    fixture.turn(vec![delete()]);
    assert!(!folder.join("docs").join("a.md").exists());
    assert!(fixture.workspace.join("own.txt").exists());
}
