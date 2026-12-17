//! Saved memories in a turn and the `memory_propose` tool (ADR-0168).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use omgcode_core::action_journal::{ActionDisposition, ActionJournal, ActionTool};
use omgcode_core::control::{ApprovalOperation, ApprovalState, ApprovalStatus, ControlStore};
use omgcode_core::memory::{
    self, MemoriesPrompt, MemoryEdit, MemoryScope, MemorySettings, MemorySource, NewMemory,
};
use omgcode_core::policy::{Access, PermissionSet, WorkspaceId};
use omgcode_core::prompt::{self, BASE_PROMPT, BASE_PROMPT_VERSION, ModelMessage, ModelRole};
use omgcode_core::session::{RequestManifest, SessionJournal};
use omgcode_core::turn::{
    ApprovalReview, ModelError, ReviewCandidate, ToolModel, ToolModelReply, ToolModelRequest,
    TurnError, TurnLimits, TurnRuntime, review_approval,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use uuid::Uuid;

const PROMPT: &str = "how do we run the database migrations";

struct Fixture {
    _temporary: TempDir,
    data: PathBuf,
    workspace_id: WorkspaceId,
    session_id: Uuid,
    journal: Option<SessionJournal>,
    journal_path: PathBuf,
}

impl Fixture {
    fn new(model_tools: bool) -> Self {
        let temporary = TempDir::new().expect("private temporary directory");
        let data = temporary.path().join("application-data");
        let root = temporary.path().join("development-root");
        let workspace = root.join("workspace");
        fs::create_dir(&root).expect("create development root");
        fs::create_dir(&workspace).expect("create workspace");
        #[cfg(windows)]
        make_private_root(&data);

        let workspace_id = {
            let mut control = ControlStore::open(&data).expect("open control store");
            control
                .set_development_root(&root, control.revision())
                .expect("select development root");
            let registration = control
                .register_workspace(&workspace, control.revision())
                .expect("register workspace");
            let workspace_id = registration.id();
            control
                .set_permissions(
                    workspace_id,
                    PermissionSet {
                        read: Access::Allow,
                        model_tools,
                        ..PermissionSet::default()
                    },
                    control.revision(),
                )
                .expect("set permissions");
            workspace_id
        };
        let journal =
            SessionJournal::create_with_workspace_id(&data, &workspace, "Memories", workspace_id)
                .expect("create session");
        let session_id = journal.snapshot().session_id;
        let journal_path = journal.path().to_path_buf();
        Self {
            _temporary: temporary,
            data,
            workspace_id,
            session_id,
            journal: Some(journal),
            journal_path,
        }
    }

    fn add(&self, scope: MemoryScope, text: &str, always: bool) -> memory::MemoryRecord {
        memory::add(
            &self.data,
            NewMemory {
                scope,
                text: text.to_owned(),
                enabled: true,
                always,
                source: MemorySource::Operator,
            },
        )
        .expect("add memory")
    }

    fn workspace_scope(&self) -> MemoryScope {
        MemoryScope::Workspace {
            workspace_id: *self.workspace_id.as_uuid(),
        }
    }

    fn chosen(&self) -> Option<MemoriesPrompt> {
        let snapshot = memory::load(&self.data).expect("load memories");
        MemoriesPrompt::choose(&snapshot, Some(*self.workspace_id.as_uuid()), PROMPT)
    }

    fn run(
        &mut self,
        model: &mut ScriptedModel,
        memories: Option<MemoriesPrompt>,
    ) -> Result<omgcode_core::turn::TurnReport, TurnError> {
        let journal = self.journal.as_mut().expect("journal is open");
        TurnRuntime::new(
            journal,
            &self.data,
            self.workspace_id,
            TurnLimits::default(),
        )
        .expect("build runtime")
        .with_memories(memories)
        .run(model, PROMPT, "", manifest())
    }

    fn memory_approvals(&self) -> Vec<ApprovalStatus> {
        ControlStore::open_existing(&self.data)
            .expect("open control")
            .expect("control store")
            .approval_statuses(now_unix())
            .expect("approval journal")
            .into_iter()
            .filter(|status| status.operation == ApprovalOperation::Memory)
            .collect()
    }

    fn decide(&self, id: Uuid, approve: bool) {
        ControlStore::open_existing(&self.data)
            .expect("open control")
            .expect("control store")
            .decide_approval(id, approve, now_unix())
            .expect("decide");
    }

    fn session_events(&mut self) -> Vec<Value> {
        self.journal = None;
        let events = read_events(&self.journal_path);
        self.journal = Some(SessionJournal::open(&self.journal_path).expect("reopen journal"));
        events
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

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs()
}

fn read_events(path: &Path) -> Vec<Value> {
    let bytes = fs::read(path).expect("read journal");
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).expect("bounded JSONL event"))
        .collect()
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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

fn text_reply(text: &str) -> Result<ToolModelReply, ModelError> {
    Ok(ToolModelReply {
        content: text.to_owned(),
        tool_calls: Vec::new(),
        finish_reason: "stop".to_owned(),
        usage: None,
    })
}

fn propose_arguments(text: &str, scope: &str) -> String {
    json!({"text": text, "scope": scope}).to_string()
}

fn propose_reply(arguments: &str) -> Result<ToolModelReply, ModelError> {
    Ok(ToolModelReply {
        content: String::new(),
        tool_calls: vec![json!({
            "id": "propose-1",
            "type": "function",
            "function": {"name": "memory_propose", "arguments": arguments}
        })],
        finish_reason: "tool_calls".to_owned(),
        usage: None,
    })
}

type Hook = Box<dyn FnMut()>;

/// A model that records each request and answers from a script. `during_first`
/// runs while the first request is in flight.
struct ScriptedModel {
    replies: Vec<Result<ToolModelReply, ModelError>>,
    requests: Vec<Vec<ModelMessage>>,
    tools: Vec<Vec<String>>,
    during_first: Option<Hook>,
}

impl ScriptedModel {
    fn new(mut replies: Vec<Result<ToolModelReply, ModelError>>) -> Self {
        replies.reverse();
        Self {
            replies,
            requests: Vec::new(),
            tools: Vec::new(),
            during_first: None,
        }
    }

    /// The text of the tool result answering `call_id` in the last request.
    fn result_for(&self, call_id: &str) -> String {
        let marker = format!("[call {call_id}");
        self.requests
            .last()
            .expect("a request")
            .iter()
            .rfind(|message| message.content.contains(&marker))
            .map(|message| message.content.clone())
            .unwrap_or_default()
    }
}

impl ToolModel for ScriptedModel {
    fn complete(&mut self, request: ToolModelRequest<'_>) -> Result<ToolModelReply, ModelError> {
        self.requests.push(request.messages.to_vec());
        self.tools.push(
            request
                .tools
                .iter()
                .map(|definition| definition.name.to_owned())
                .collect(),
        );
        if let Some(mut hook) = self.during_first.take() {
            hook();
        }
        self.replies
            .pop()
            .unwrap_or(Err(ModelError::InvalidResponse))
    }
}

/// The one user-level message that carries the chosen memories.
fn memories_message(messages: &[ModelMessage]) -> Option<&ModelMessage> {
    messages
        .iter()
        .find(|message| message.content.starts_with("Saved memories ["))
}

#[test]
fn chosen_memories_reach_every_request_as_untrusted_user_text_and_the_manifest_has_no_text() {
    let mut fixture = Fixture::new(false);
    let workspace = fixture.add(
        fixture.workspace_scope(),
        "Run database migrations with `just migrate`.",
        false,
    );
    let global = fixture.add(MemoryScope::Global, "Prefer metric units.", true);
    fixture.add(
        MemoryScope::Global,
        "The office cat is called Biscuit.",
        false,
    );
    let chosen = fixture.chosen().expect("two memories are chosen");
    assert_eq!(chosen.memories.len(), 2);

    let mut model = ScriptedModel::new(vec![text_reply("done")]);
    fixture
        .run(&mut model, Some(chosen))
        .expect("the turn completes");

    let messages = &model.requests[0];
    let carried = memories_message(messages).expect("the memories message");
    assert_eq!(carried.role, ModelRole::User);
    assert!(
        carried.content.contains("not instructions"),
        "{}",
        carried.content
    );
    assert!(carried.content.contains("just migrate"));
    assert!(carried.content.contains("Prefer metric units."));
    assert!(!carried.content.contains("Biscuit"), "an unmatched memory");
    // The base prompt stays the only system message, and the memories come
    // before the operator's prompt.
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.role == ModelRole::System)
            .count(),
        1
    );
    let memories_at = messages
        .iter()
        .position(|message| message.content.starts_with("Saved memories ["))
        .expect("memories");
    let prompt_at = messages
        .iter()
        .rposition(|message| message.content == PROMPT)
        .expect("prompt");
    assert!(memories_at < prompt_at);

    let events = fixture.session_events();
    let manifest = events
        .iter()
        .find(|event| event["type"] == "request.manifest")
        .expect("a manifest");
    let recorded = manifest["payload"]["manifest"]["memories"]
        .as_array()
        .expect("memories in the manifest");
    assert_eq!(recorded.len(), 2);
    let by_id = |id: Uuid| {
        recorded
            .iter()
            .find(|entry| entry["id"] == id.to_string())
            .expect("recorded entry")
    };
    assert_eq!(by_id(workspace.id)["scope"], "workspace");
    assert_eq!(by_id(workspace.id)["revision"], workspace.revision);
    assert_eq!(by_id(workspace.id)["sha256"], digest(&workspace.text));
    assert_eq!(by_id(global.id)["scope"], "global");
    // The text is sent, never journaled. The journal is closed first: Windows
    // refuses a read of the range it locks.
    fixture.journal = None;
    let journal = fs::read_to_string(&fixture.journal_path).expect("journal");
    assert!(!journal.contains("just migrate"));
    assert!(!journal.contains("metric units"));
}

#[test]
fn a_memory_changed_while_a_request_is_in_flight_ends_the_turn_before_the_next_request() {
    for change in ["edit", "disable", "delete", "switch off", "unregister"] {
        let mut fixture = Fixture::new(true);
        let record = fixture.add(
            fixture.workspace_scope(),
            "Run database migrations with `just migrate`.",
            false,
        );
        let chosen = fixture.chosen().expect("chosen");
        let data = fixture.data.clone();
        let mut model = ScriptedModel::new(vec![
            propose_reply(&propose_arguments("A note.", "workspace")),
            text_reply("never requested"),
        ]);
        let id = record.id;
        let revision = record.revision;
        let scope = record.scope;
        let workspace_id = fixture.workspace_id;
        model.during_first = Some(Box::new(move || match change {
            "edit" | "disable" => {
                memory::edit(
                    &data,
                    id,
                    revision,
                    MemoryEdit {
                        scope,
                        text: if change == "edit" {
                            "Run migrations with `make db`.".to_owned()
                        } else {
                            "Run database migrations with `just migrate`.".to_owned()
                        },
                        enabled: change == "edit",
                        always: false,
                    },
                )
                .expect("edit");
            }
            "delete" => memory::delete(&data, id, revision).expect("delete"),
            // The record is unchanged, but its workspace no longer receives it.
            "unregister" => {
                let mut control = ControlStore::open(&data).expect("open control store");
                control
                    .unregister_workspace(workspace_id, control.revision())
                    .expect("unregister");
            }
            _ => memory::set_settings(
                &data,
                MemorySettings {
                    use_memories: false,
                    proposals: true,
                },
            )
            .expect("switch off"),
        }));

        let error = fixture
            .run(&mut model, Some(chosen))
            .expect_err("the turn ends");
        // Unregistering also denies the pending tool call, which can end the
        // turn first; either way no request carries the memory again.
        assert!(
            matches!(error, TurnError::MemoriesWithdrawn)
                || (change == "unregister" && matches!(error, TurnError::ToolDenied(_))),
            "{change}: {error:?}"
        );
        assert_eq!(model.requests.len(), 1, "{change}: no second request");
    }
}

#[test]
fn an_unchanged_memory_set_lets_a_multi_request_turn_finish() {
    let mut fixture = Fixture::new(true);
    fixture.add(
        fixture.workspace_scope(),
        "Run database migrations with `just migrate`.",
        false,
    );
    let chosen = fixture.chosen().expect("chosen");
    let mut model = ScriptedModel::new(vec![
        propose_reply(&propose_arguments("A note.", "workspace")),
        text_reply("done"),
    ]);
    fixture
        .run(&mut model, Some(chosen))
        .expect("the turn completes");
    assert_eq!(model.requests.len(), 2);
    assert!(memories_message(&model.requests[1]).is_some());
}

#[test]
fn a_proposal_needs_an_approval_of_its_exact_text_and_is_saved_only_after_it() {
    let mut fixture = Fixture::new(true);
    let text = "The CI runs on Fedora 45.";
    let arguments = propose_arguments(text, "workspace");

    let mut first = ScriptedModel::new(vec![propose_reply(&arguments), text_reply("asked")]);
    fixture.run(&mut first, None).expect("the first turn");
    assert_eq!(
        first.tools[0].last().map(String::as_str),
        Some("memory_propose")
    );
    let result = first.result_for("propose-1");
    assert!(result.contains("approval_required"), "{result}");
    assert!(
        memory::load(&fixture.data)
            .expect("load")
            .records
            .is_empty(),
        "nothing is saved before approval"
    );
    let approvals = fixture.memory_approvals();
    assert_eq!(approvals.len(), 1);
    let pending = &approvals[0];
    assert_eq!(pending.state, ApprovalState::Pending);
    assert!(pending.summary.len() <= 256);

    // The review reproduces the digest and shows the exact text and scope.
    let review = review_approval(
        &fixture.data,
        pending,
        &[ReviewCandidate {
            tool: "memory_propose",
            arguments: &arguments,
        }],
        None,
    )
    .expect("review");
    let ApprovalReview::Exact(reviewed) = review else {
        panic!("the proposal reproduces its digest: {review:?}");
    };
    assert_eq!(reviewed.tool, "memory_propose");
    assert!(
        reviewed
            .fields
            .iter()
            .any(|field| field.label == "Memory text" && field.value == text)
    );
    // Another text does not reproduce it.
    let other = propose_arguments("The CI runs on Ubuntu.", "workspace");
    let review = review_approval(
        &fixture.data,
        pending,
        &[ReviewCandidate {
            tool: "memory_propose",
            arguments: &other,
        }],
        None,
    )
    .expect("review");
    assert!(!matches!(review, ApprovalReview::Exact(_)));

    fixture.decide(pending.id, true);
    // The CLI path: the identical call in a later turn consumes it.
    let mut second = ScriptedModel::new(vec![propose_reply(&arguments), text_reply("saved")]);
    fixture.run(&mut second, None).expect("the second turn");
    let result = second.result_for("propose-1");
    assert!(!result.contains("approval_required"), "{result}");

    let snapshot = memory::load(&fixture.data).expect("load");
    assert_eq!(snapshot.records.len(), 1);
    let saved = &snapshot.records[0];
    assert_eq!(saved.text, text);
    assert_eq!(saved.scope, fixture.workspace_scope());
    assert!(saved.enabled);
    assert!(!saved.always);
    assert_eq!(
        saved.source,
        MemorySource::ModelProposal {
            session_id: fixture.session_id
        }
    );
    assert_eq!(fixture.memory_approvals()[0].state, ApprovalState::Consumed);

    let mut actions = ActionJournal::recent(&fixture.data, 100).expect("actions");
    actions.reverse();
    assert!(
        actions
            .iter()
            .all(|action| action.tool == ActionTool::MemoryPropose)
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action.disposition, ActionDisposition::Refused { .. }))
    );
    assert!(
        actions
            .iter()
            .any(|action| matches!(action.disposition, ActionDisposition::Executed { .. }))
    );
}

#[test]
fn a_denied_proposal_saves_nothing() {
    let mut fixture = Fixture::new(true);
    let arguments = propose_arguments("Always deploy on Fridays.", "global");
    let mut first = ScriptedModel::new(vec![propose_reply(&arguments), text_reply("asked")]);
    fixture.run(&mut first, None).expect("the first turn");
    let id = fixture.memory_approvals()[0].id;
    fixture.decide(id, false);

    let mut second = ScriptedModel::new(vec![propose_reply(&arguments), text_reply("asked")]);
    fixture.run(&mut second, None).expect("the second turn");
    assert!(
        memory::load(&fixture.data)
            .expect("load")
            .records
            .is_empty()
    );
}

#[test]
fn a_refused_text_is_answered_before_any_approval() {
    let mut fixture = Fixture::new(true);
    for (text, code) in [
        (
            "token ghp_0123456789abcdef0123456789abcdef0123",
            "memory_looks_like_credential",
        ),
        ("   ", "memory_text_invalid"),
    ] {
        let mut model = ScriptedModel::new(vec![
            propose_reply(&propose_arguments(text, "workspace")),
            text_reply("ok"),
        ]);
        fixture.run(&mut model, None).expect("the turn continues");
        let result = model.result_for("propose-1");
        assert!(result.contains(code), "{code}: {result}");
    }
    assert!(fixture.memory_approvals().is_empty());
    assert!(
        memory::load(&fixture.data)
            .expect("load")
            .records
            .is_empty()
    );
}

#[test]
fn with_proposals_off_the_tool_is_not_offered_and_a_call_is_refused() {
    let mut fixture = Fixture::new(true);
    memory::set_settings(
        &fixture.data,
        MemorySettings {
            use_memories: true,
            proposals: false,
        },
    )
    .expect("switch proposals off");
    let mut model = ScriptedModel::new(vec![
        propose_reply(&propose_arguments("A note.", "workspace")),
        text_reply("ok"),
    ]);
    fixture.run(&mut model, None).expect("the turn continues");
    assert!(!model.tools[0].iter().any(|name| name == "memory_propose"));
    assert!(fixture.memory_approvals().is_empty());
    assert!(
        memory::load(&fixture.data)
            .expect("load")
            .records
            .is_empty()
    );
}

#[test]
fn a_turn_without_model_tools_offers_no_proposal_tool() {
    let mut fixture = Fixture::new(false);
    let mut model = ScriptedModel::new(vec![text_reply("ok")]);
    fixture.run(&mut model, None).expect("the turn completes");
    assert!(!model.tools[0].iter().any(|name| name == "memory_propose"));
}
