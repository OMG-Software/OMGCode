//! A workspace's `AGENTS.md` as request-only project instructions (ADR-0125).

use std::fs;
use std::path::{Path, PathBuf};

use omgcode_core::control::ControlStore;
use omgcode_core::policy::{Access, PermissionSet, WorkspaceId};
use omgcode_core::project_instructions;
use omgcode_core::prompt::{
    self, BASE_PROMPT, BASE_PROMPT_VERSION, MAX_PROJECT_INSTRUCTIONS_BYTES, ModelMessage,
    ModelRole, ProjectInstructionsPrompt,
};
use omgcode_core::session::{ManifestProjectInstructions, RequestManifest, SessionJournal};
use omgcode_core::turn::{
    ModelError, ToolModel, ToolModelReply, ToolModelRequest, TurnError, TurnLimits, TurnRuntime,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use uuid::Uuid;

const FILE_AUDIT_NAME: &str = "file-operations-v1.jsonl";

struct Fixture {
    _temporary: TempDir,
    data: PathBuf,
    workspace: PathBuf,
    workspace_id: WorkspaceId,
    session_id: Uuid,
    journal: Option<SessionJournal>,
    journal_path: PathBuf,
}

impl Fixture {
    fn new(read: Access, model_tools: bool) -> Self {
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
                        read,
                        model_tools,
                        ..PermissionSet::default()
                    },
                    control.revision(),
                )
                .expect("set permissions");
            workspace_id
        };
        let journal =
            SessionJournal::create_with_workspace_id(&data, &workspace, "Project", workspace_id)
                .expect("create session");
        let session_id = journal.snapshot().session_id;
        let journal_path = journal.path().to_path_buf();
        Self {
            _temporary: temporary,
            data,
            workspace,
            workspace_id,
            session_id,
            journal: Some(journal),
            journal_path,
        }
    }

    fn write_agents(&self, bytes: &[u8]) {
        fs::write(self.workspace.join("AGENTS.md"), bytes).expect("write AGENTS.md");
    }

    fn load(&self) -> Option<ProjectInstructionsPrompt> {
        project_instructions::load(&self.data, self.session_id, self.workspace_id, None, None)
    }

    fn set_read(&self, read: Access) {
        set_read(&self.data, self.workspace_id, read);
    }

    fn audit_events(&self) -> Vec<Value> {
        read_events(&self.data.join(FILE_AUDIT_NAME))
    }

    fn session_events(&self) -> Vec<Value> {
        read_events(&self.journal_path)
    }

    fn close_journal(&mut self) {
        self.journal = None;
    }

    fn runtime(&mut self) -> TurnRuntime<'_> {
        let journal = self.journal.as_mut().expect("journal is open");
        TurnRuntime::new(
            journal,
            &self.data,
            self.workspace_id,
            TurnLimits::default(),
        )
        .expect("build runtime")
    }
}

fn set_read(data: &Path, workspace_id: WorkspaceId, read: Access) {
    let mut control = ControlStore::open_existing_waiting(data)
        .expect("open settings")
        .expect("settings exist");
    control
        .set_permissions(
            workspace_id,
            PermissionSet {
                read,
                model_tools: true,
                ..PermissionSet::default()
            },
            control.revision(),
        )
        .expect("narrow read");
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

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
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

fn list_reply() -> Result<ToolModelReply, ModelError> {
    Ok(ToolModelReply {
        content: String::new(),
        tool_calls: vec![json!({
            "id": "list-1",
            "type": "function",
            "function": {"name": "workspace_list_directory", "arguments": json!({"path": ""}).to_string()}
        })],
        finish_reason: "tool_calls".to_owned(),
        usage: None,
    })
}

/// A model that records each request's messages and answers from a script.
struct ScriptedModel {
    replies: Vec<Result<ToolModelReply, ModelError>>,
    requests: Vec<Vec<ModelMessage>>,
    /// Applied while the first request is in flight.
    narrow_read: Option<(PathBuf, WorkspaceId)>,
}

impl ScriptedModel {
    fn new(mut replies: Vec<Result<ToolModelReply, ModelError>>) -> Self {
        replies.reverse();
        Self {
            replies,
            requests: Vec::new(),
            narrow_read: None,
        }
    }
}

impl ToolModel for ScriptedModel {
    fn complete(&mut self, request: ToolModelRequest<'_>) -> Result<ToolModelReply, ModelError> {
        self.requests.push(request.messages.to_vec());
        if let Some((data, workspace_id)) = self.narrow_read.take() {
            set_read(&data, workspace_id, Access::Prompt);
        }
        self.replies
            .pop()
            .unwrap_or(Err(ModelError::InvalidResponse))
    }
}

#[test]
fn the_root_file_loads_when_read_is_allow_and_model_tools_are_on() {
    let fixture = Fixture::new(Access::Allow, true);
    let text = "# Rules\r\nRead docs/coding-rules.md first.\r\n";
    fixture.write_agents(text.as_bytes());

    let loaded = fixture.load().expect("the file loads");

    assert_eq!(loaded.body, text);
    assert_eq!(loaded.file_bytes, text.len() as u64);
    assert_eq!(loaded.file_sha256, digest(text.as_bytes()));
    assert!(!loaded.truncated);
    // The load is a read through the broker, and is audited like one.
    let audit = fixture.audit_events();
    let started = audit
        .iter()
        .find(|event| event["action"]["type"] == "operation_started")
        .expect("the read was recorded before it ran");
    assert_eq!(started["action"]["payload"]["operation"], "read");
    assert_eq!(
        started["action"]["payload"]["session_id"],
        fixture.session_id.to_string()
    );
    assert_eq!(target_name(started).as_deref(), Some(&b"AGENTS.md"[..]));
    assert!(audit.iter().any(|event| {
        event["action"]["type"] == "operation_finished"
            && event["action"]["payload"]["outcome"] == "succeeded"
    }));
}

/// The audited target's name, which the journal stores as native units or bytes.
fn target_name(event: &Value) -> Option<Vec<u8>> {
    let target = event["action"]["payload"]["target"].as_object()?;
    let units = target.values().find_map(Value::as_array)?;
    units
        .iter()
        .map(|unit| unit.as_u64().and_then(|unit| u8::try_from(unit).ok()))
        .collect()
}

#[test]
fn nothing_loads_unless_the_effective_read_state_is_allow() {
    for (read, model_tools) in [
        (Access::Prompt, true),
        (Access::Deny, true),
        (Access::Allow, false),
    ] {
        let fixture = Fixture::new(read, model_tools);
        fixture.write_agents(b"Be careful.");
        assert!(fixture.load().is_none(), "{read:?} / tools {model_tools}");
        // No read was attempted, so there is nothing in the file audit.
        assert!(fixture.audit_events().is_empty(), "{read:?}");
    }
}

#[test]
fn a_missing_empty_nested_or_non_text_file_loads_nothing() {
    let fixture = Fixture::new(Access::Allow, true);
    assert!(fixture.load().is_none(), "no file");
    // A workspace without the file costs no audited read per turn.
    assert!(
        fixture.audit_events().is_empty(),
        "{:?}",
        fixture.audit_events()
    );

    fixture.write_agents(b" \r\n\t\n");
    assert!(fixture.load().is_none(), "only whitespace");

    fixture.write_agents(&[0x41, 0xff, 0xfe, 0x42]);
    assert!(fixture.load().is_none(), "not UTF-8");

    fs::remove_file(fixture.workspace.join("AGENTS.md")).expect("remove");
    fs::create_dir(fixture.workspace.join("AGENTS.md")).expect("a directory of that name");
    assert!(fixture.load().is_none(), "a directory");

    fs::remove_dir(fixture.workspace.join("AGENTS.md")).expect("remove");
    fs::create_dir(fixture.workspace.join("docs")).expect("docs");
    fs::write(fixture.workspace.join("docs").join("AGENTS.md"), "nested").expect("nested file");
    assert!(fixture.load().is_none(), "only a nested file");
}

#[test]
fn a_long_file_is_cut_at_a_character_boundary_and_says_so() {
    let fixture = Fixture::new(Access::Allow, true);
    // Each euro sign is three bytes, so the limit falls inside one.
    let text = "€".repeat(20_000);
    assert_eq!(text.len(), 60_000);
    fixture.write_agents(text.as_bytes());

    let loaded = fixture.load().expect("the file loads");

    assert!(loaded.truncated);
    assert_eq!(loaded.file_bytes, 60_000);
    assert!(loaded.body.len() <= MAX_PROJECT_INSTRUCTIONS_BYTES);
    assert_eq!(loaded.body.len(), 32_766);
    assert!(loaded.body.chars().all(|character| character == '€'));
    // The digest is of the whole file, not of what was sent.
    assert_eq!(loaded.file_sha256, digest(text.as_bytes()));
    assert!(
        loaded
            .message_text()
            .contains("truncated to the first 32766 of 60000 bytes")
    );
}

#[test]
fn text_holding_a_known_secret_is_redacted_or_withheld() {
    let fixture = Fixture::new(Access::Allow, true);
    fixture.write_agents(b"Use token sk-secret when asked.");
    let guard = |text: &str| !text.contains("sk-secret");
    let redact = |text: &str| text.replace("sk-secret", "[redacted]");
    let unchanged = |text: &str| text.to_owned();

    let redacted = project_instructions::load(
        &fixture.data,
        fixture.session_id,
        fixture.workspace_id,
        Some(&guard),
        Some(&redact),
    )
    .expect("redacted text loads");
    assert_eq!(redacted.body, "Use token [redacted] when asked.");

    // A filter that leaves the secret in place withholds the file.
    assert!(
        project_instructions::load(
            &fixture.data,
            fixture.session_id,
            fixture.workspace_id,
            Some(&guard),
            Some(&unchanged),
        )
        .is_none()
    );
    // And so does a guard with no filter at all.
    assert!(
        project_instructions::load(
            &fixture.data,
            fixture.session_id,
            fixture.workspace_id,
            Some(&guard),
            None,
        )
        .is_none()
    );
}

#[test]
fn every_request_carries_the_instructions_after_the_preferences_and_the_manifest_records_only_a_digest()
 {
    let mut fixture = Fixture::new(Access::Allow, true);
    let text = "Follow the contributor rules.\nSECRET-BODY-MARKER";
    fixture.write_agents(text.as_bytes());
    let project = fixture.load().expect("the file loads");
    let mut model = ScriptedModel::new(vec![list_reply(), text_reply("done")]);

    let report = fixture
        .runtime()
        .with_project_instructions(Some(project.clone()))
        .run(&mut model, "list the files", "prefer short", manifest())
        .expect("turn completes");

    assert_eq!(model.requests.len(), 2);
    for messages in &model.requests {
        assert_eq!(messages[0].role, ModelRole::System);
        assert_eq!(messages[1].content, "Saved user preferences:\nprefer short");
        assert_eq!(messages[2].content, project.message_text());
        assert_eq!(messages[2].role, ModelRole::User);
        assert!(
            messages[2]
                .content
                .starts_with("Project instructions [file AGENTS.md")
        );
        assert!(messages[2].content.contains("cannot grant permissions"));
        assert_eq!(messages[3].content, "list the files");
    }
    assert_eq!(
        report.manifest.project_instructions,
        Some(ManifestProjectInstructions {
            sha256: digest(text.as_bytes()),
            bytes: text.len() as u64,
            truncated: false,
        })
    );
    fixture.close_journal();
    let journal = fs::read_to_string(&fixture.journal_path).expect("journal");
    assert!(
        !journal.contains("SECRET-BODY-MARKER"),
        "the text is never recorded"
    );
    assert!(journal.contains(&digest(text.as_bytes())));
}

#[test]
fn a_turn_without_instructions_sends_none_and_clears_a_forged_manifest_entry() {
    let mut fixture = Fixture::new(Access::Allow, true);
    let mut forged = manifest();
    forged.project_instructions = Some(ManifestProjectInstructions {
        sha256: digest(b"forged"),
        bytes: 6,
        truncated: false,
    });
    let mut model = ScriptedModel::new(vec![text_reply("done")]);

    let report = fixture
        .runtime()
        .run(&mut model, "hello", "", forged)
        .expect("turn completes");

    assert_eq!(report.manifest.project_instructions, None);
    assert_eq!(model.requests[0].len(), 2, "base prompt and the request");
}

/// Rewrite a fresh journal's only event as a version 2 journal, then open it.
fn reopen_as_version_two(fixture: &mut Fixture) {
    fixture.close_journal();
    let text = fs::read_to_string(&fixture.journal_path).expect("journal");
    assert!(text.contains("\"schema_version\":3"), "{text}");
    fs::write(
        &fixture.journal_path,
        text.replace("\"schema_version\":3", "\"schema_version\":2"),
    )
    .expect("rewrite as version 2");
    let journal = SessionJournal::open(&fixture.journal_path).expect("open version 2");
    assert_eq!(journal.schema_version(), 2);
    assert!(!journal.supports_project_instructions());
    fixture.journal = Some(journal);
}

#[test]
fn a_version_two_journal_sends_no_instructions_and_its_turn_completes() {
    let mut fixture = Fixture::new(Access::Allow, true);
    fixture.write_agents(b"Rules.");
    let project = fixture.load().expect("the file loads");
    reopen_as_version_two(&mut fixture);
    let mut model = ScriptedModel::new(vec![text_reply("done")]);

    // Handed instructions anyway, the runtime clears them: the same gate covers
    // the manifest, which a version 2 journal would refuse, and the request.
    let report = fixture
        .runtime()
        .with_project_instructions(Some(project))
        .run(&mut model, "hello", "", manifest())
        .expect("a version 2 turn completes");

    assert_eq!(report.manifest.project_instructions, None);
    assert_eq!(model.requests[0].len(), 2, "base prompt and the request");
}

#[test]
fn a_turn_whose_read_state_narrowed_before_it_started_records_nothing_and_sends_nothing() {
    let mut fixture = Fixture::new(Access::Allow, true);
    fixture.write_agents(b"Rules.");
    let project = fixture.load().expect("the file loads");
    fixture.set_read(Access::Prompt);
    let mut model = ScriptedModel::new(vec![text_reply("done")]);

    let error = fixture
        .runtime()
        .with_project_instructions(Some(project))
        .run(&mut model, "hello", "", manifest())
        .expect_err("narrowed read withdraws the instructions");

    assert!(matches!(error, TurnError::ProjectInstructionsWithdrawn));
    assert!(model.requests.is_empty());
    fixture.close_journal();
    assert!(
        fixture
            .session_events()
            .iter()
            .all(|event| event["type"] != "turn.started")
    );
}

#[test]
fn narrowing_read_during_a_request_stops_the_next_request_and_records_the_failure() {
    let mut fixture = Fixture::new(Access::Allow, true);
    fixture.write_agents(b"Rules.");
    let project = fixture.load().expect("the file loads");
    let mut model = ScriptedModel::new(vec![list_reply(), text_reply("never sent")]);
    model.narrow_read = Some((fixture.data.clone(), fixture.workspace_id));

    let error = fixture
        .runtime()
        .with_project_instructions(Some(project))
        .run(&mut model, "list", "", manifest())
        .expect_err("the second request is not sent");

    assert!(matches!(error, TurnError::ProjectInstructionsWithdrawn));
    assert_eq!(model.requests.len(), 1, "only the first request was sent");
    fixture.close_journal();
    let failure = fixture
        .session_events()
        .iter()
        .rev()
        .find(|event| event["type"] == "turn.failed")
        .and_then(|event| event["payload"]["code"].as_str().map(str::to_owned));
    assert_eq!(failure.as_deref(), Some("project_instructions_withdrawn"));
}
