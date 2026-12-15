//! A command that ran is reported as having run, and a cancelled turn keeps
//! its approval.

use std::fs;
use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::run::CapturedText;
use crate::test_support::private_data_root;

fn command_call() -> ToolCall {
    ToolCall::parse(&json!({
        "id": "cmd-1",
        "type": "function",
        "function": {
            "name": "workspace_run_command",
            "arguments": json!({"profile": "system", "program": "echo", "arguments": ["hi"]})
                .to_string(),
        }
    }))
    .expect("a command call")
}

fn captured(text: String) -> CapturedText {
    CapturedText {
        total_bytes: text.len() as u64,
        text,
        utf8: true,
        truncated: false,
    }
}

fn render(stdout: String, stderr: String, limit: usize) -> Option<String> {
    command_result_message(
        &command_call(),
        json!("exited"),
        json!(7),
        captured(stdout),
        captured(stderr),
        json!([]),
        limit,
    )
}

/// The body of a rendered result.
fn body(message: &str) -> Value {
    let (_, json) = message.split_once('\n').expect("a labelled result");
    serde_json::from_str(json).expect("a JSON body")
}

#[test]
fn small_output_is_unchanged() {
    let message = render("out".into(), "err".into(), MAX_MESSAGE_BYTES).expect("fits");
    let body = body(&message);
    assert_eq!(body["stdout"], "out");
    assert_eq!(body["stderr"], "err");
    assert_eq!(body["stdout_truncated"], false);
    assert_eq!(body["stderr_truncated"], false);
}

/// 4 KiB of NUL escapes to 24 KiB. The command ran, so the result is a
/// shortened one that says so and not `output_too_large`.
#[test]
fn escaped_control_output_is_shortened_not_refused() {
    let nul = "\0".repeat(COMMAND_OUTPUT_BYTES);
    let message = render(nul.clone(), nul, MAX_MESSAGE_BYTES).expect("a result that fits");
    assert!(message.len() <= MAX_MESSAGE_BYTES, "{}", message.len());
    let body = body(&message);
    assert_eq!(body["status"], "executed");
    assert_eq!(body["result"], "exited");
    assert_eq!(body["elapsed_ms"], 7);
    assert_eq!(body["stdout_truncated"], true);
    assert_eq!(body["stderr_truncated"], true);
    assert!(
        !body["stdout"].as_str().expect("stdout").is_empty(),
        "some output is kept"
    );
}

#[test]
fn a_cut_lands_on_a_character_boundary() {
    let wide = "\u{20AC}\0".repeat(COMMAND_OUTPUT_BYTES / 4);
    let message = render(wide, String::new(), 1024).expect("a result that fits");
    assert!(message.len() <= 1024);
    assert_eq!(body(&message)["stdout_truncated"], true);
}

#[test]
fn a_limit_below_the_fixed_fields_is_still_too_large() {
    assert!(render("out".into(), String::new(), 16).is_none());
}

struct Scene {
    _directory: tempfile::TempDir,
    data: PathBuf,
    workspace_id: WorkspaceId,
}

fn scene() -> Scene {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    let root = directory.path().join("projects");
    let work = root.join("work");
    fs::create_dir_all(&work).expect("workspace");
    let tools = directory.path().join("tools");
    fs::create_dir(&tools).expect("toolchain root");
    let mut control = ControlStore::open(&data).expect("store");
    control
        .set_development_root(&root, control.revision())
        .expect("root");
    let workspace_id = control
        .register_workspace(&work, control.revision())
        .expect("workspace")
        .id();
    control
        .set_permissions(
            workspace_id,
            PermissionSet {
                model_tools: true,
                execute: Access::Prompt,
                read: Access::Allow,
                write: Access::Prompt,
                ..PermissionSet::default()
            },
            control.revision(),
        )
        .expect("permissions");
    control
        .add_profile(
            &crate::control::ProfileDeclaration {
                name: "system".into(),
                read_only_roots: vec![tools],
                path_entries: Vec::new(),
                environment: Vec::new(),
            },
            control.revision(),
        )
        .expect("profile");
    control
        .assign_profile(workspace_id, "system", control.revision())
        .expect("assign");
    Scene {
        _directory: directory,
        data,
        workspace_id,
    }
}

fn dispatch(scene: &Scene, session_id: Uuid, cancel: CancelToken) -> ToolExecution {
    WorkspaceToolDispatcher {
        data_directory: &scene.data,
        session_id,
        workspace_id: scene.workspace_id,
        cancel,
        approval_wait: None,
        file_text_guard: None,
        tool_text_filter: None,
        skills: &[],
        fetcher: &HttpsFetcher::new(),
        git_worker: None,
        web_content: &Cell::new(false),
        journal: None,
    }
    .dispatch(&command_call(), 64 * 1024)
}

/// A turn cancelled before the approved command is dispatched ends as
/// cancelled and leaves the approval for a later turn. Nothing ran.
#[test]
fn a_cancelled_turn_does_not_spend_a_command_approval() {
    let scene = scene();
    let session_id = Uuid::new_v4();
    let requested = dispatch(&scene, session_id, CancelToken::default());
    assert_eq!(requested.code, Some("approval_required"));
    let pending = ControlStore::open_existing(&scene.data)
        .expect("open")
        .expect("store")
        .approval_statuses(now_unix())
        .expect("statuses")
        .into_iter()
        .find(|status| status.state == ApprovalState::Pending)
        .expect("a pending approval");
    ControlStore::open_existing(&scene.data)
        .expect("open")
        .expect("store")
        .decide_approval(pending.id, true, now_unix())
        .expect("approve");

    let cancel = CancelToken::default();
    cancel.cancel();
    let cancelled = dispatch(&scene, session_id, cancel);

    assert_eq!(cancelled.code, Some("cancelled"));
    assert!(matches!(
        cancelled.terminal,
        Some(TerminalToolError::Cancelled)
    ));
    assert_eq!(cancelled.operation_id, None);
    let status = ControlStore::open_existing(&scene.data)
        .expect("open")
        .expect("store")
        .approval_status(pending.id, now_unix())
        .expect("status")
        .expect("a record");
    assert_eq!(status.state, ApprovalState::Approved);
}
