//! Real CLI chat turns in which the model changes a Git repository
//! (ADR-0134).
//!
//! The fake model server stands in for the provider and nothing else: the
//! trusted CLI, its settings store, the turn runtime, the approval gate, the
//! action journal, and the confined `git-worker` process are real, and the
//! repository is changed by the worker's `gix` code. The CLI offers the tool
//! with its own executable as the worker program, so on Windows the scene runs
//! a copy of `omgcode` from a top-level folder that the workspace's
//! AppContainer is granted read-execute, and later revokes it. On Linux the
//! worker needs a delegated cgroup v2, so the chat starts the CLI alone in a
//! scope of its own under `systemd-run --user --scope -p Delegate=yes`
//! (`cli_command`), as the `run` tests do.
//!
//! The approval review runs the confined worker from the test process, which
//! on Linux sits outside a delegated cgroup, so the review assertions run on
//! Windows only. The trusted CLI has no review command; the desktop
//! approvals window is the reviewer.
#![cfg(any(target_os = "linux", windows))]

mod support;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use omgcode_core::control::ApprovalState;
use serde_json::{Value, json};

use support::mock_close::{await_client_close, refuse_until_stopped};
use support::run_scene::Scene;
use support::{assert_success, json_output, path_arg, run_cli, run_with_deadline};

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";
const TOOL: &str = "workspace_git_write";
const MOCK_TIMEOUT: Duration = Duration::from_secs(20);
const CHAT_DEADLINE: Duration = Duration::from_secs(120);
const MAX_HTTP_BYTES: usize = 1024 * 1024;

/// The cases share one process; each holds this for its whole body.
static SERIAL: Mutex<()> = Mutex::new(());

/// Whether this host can start the CLI in a delegated cgroup scope (see
/// [`cli_command`]). Elsewhere than Linux nothing is needed. On Linux a
/// missing `systemd-run` fails the test on CI and skips it with a printed
/// reason elsewhere.
fn scope_available(test: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut probe = Command::new("systemd-run");
        probe.arg("--version");
        // A probe that does not finish is a failure, never a skip.
        match run_with_deadline(probe, Duration::from_secs(10)) {
            Ok(result) if result.timed_out => {
                panic!("{test}: `systemd-run --version` did not finish in 10 seconds")
            }
            Ok(result) if result.output.status.success() => {}
            Ok(result) if std::env::var_os("CI").is_none() => {
                eprintln!(
                    "skipped {test}: systemd-run failed ({})",
                    result.output.status
                );
                return false;
            }
            Err(error) if std::env::var_os("CI").is_none() => {
                eprintln!("skipped {test}: systemd-run is unavailable ({error})");
                return false;
            }
            Ok(result) => panic!(
                "{test} needs systemd-run: it failed ({})",
                result.output.status
            ),
            Err(error) => panic!("{test} needs systemd-run for a delegated cgroup: {error}"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = test;
    true
}

/// `program` as a CLI command. On Linux the worker's tree limits need a
/// delegated cgroup v2, so the CLI starts as the only process of a scope of
/// its own, as the `run` tests start it (`support::run_scene::run_command`).
/// The test process must stay outside that scope: cgroup v2 lets no process
/// sit in a cgroup whose controllers are delegated to child groups, so a CLI
/// that shares the scope with the test cannot create its run groups. In scope
/// mode `systemd-run` replaces itself with the CLI, so the streams and the
/// exit status are the CLI's own.
fn cli_command(program: &Path) -> Command {
    #[cfg(target_os = "linux")]
    {
        let mut command = Command::new("systemd-run");
        command
            .args([
                "--user",
                "--scope",
                "--quiet",
                "--expand-environment=no",
                "-p",
                "Delegate=yes",
                "--",
            ])
            .arg(program);
        command
    }
    #[cfg(not(target_os = "linux"))]
    Command::new(program)
}

/// A repository at `directory` with one commit.
fn repository(directory: &Path, message: &str) -> gix::ObjectId {
    let repo = gix::ThreadSafeRepository::init_opts(
        directory,
        gix::create::Kind::WithWorktree,
        gix::create::Options::default(),
        gix::open::Options::isolated(),
    )
    .expect("init")
    .to_thread_local();
    fs::write(directory.join("a.txt"), b"one\n").expect("file");
    let blob = repo.write_blob(b"one\n").expect("blob").detach();
    let mut editor = repo.empty_tree().edit().expect("editor");
    editor
        .upsert("a.txt", gix::object::tree::EntryKind::Blob, blob)
        .expect("upsert");
    let tree = editor.write().expect("tree").detach();
    let signature = gix::actor::SignatureRef::from_bytes(SIGNATURE.as_bytes()).expect("signature");
    repo.commit_as(
        signature,
        signature,
        "HEAD",
        message,
        tree,
        Vec::<gix::ObjectId>::new(),
    )
    .expect("commit")
    .detach()
}

/// The folder that holds the CLI that serves as the worker. On Windows it is a
/// top-level folder every application package can traverse, because the build
/// folder is beneath the user's profile. Declare it before the scene, so it
/// outlives the scene's grant revocations, also when a case fails.
fn program_folder() -> Option<tempfile::TempDir> {
    cfg!(windows).then(|| tempfile::TempDir::new_in("C:\\").expect("top-level folder"))
}

/// The CLI to run: this build's `omgcode`, or on Windows a copy in `folder`,
/// which the workspace container is granted read-execute.
fn program(scene: &mut Scene, folder: Option<&tempfile::TempDir>) -> PathBuf {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_omgcode"));
    let Some(folder) = folder else {
        return built;
    };
    let path = folder.path().join("omgcode.exe");
    fs::copy(&built, &path).expect("copy the executable");
    scene.grant(folder.path(), "read-execute");
    path
}

/// Run `program` as the CLI, with the same isolation as the shared helper.
fn run(program: &Path, data: &Path, args: &[&str]) -> Output {
    let mut command = cli_command(program);
    command
        .env_remove("OMGCODE_LM_TOKEN")
        .arg("--data-dir")
        .arg(data)
        .args(args);
    let result = run_with_deadline(command, CHAT_DEADLINE).expect("run OMGCode CLI");
    assert!(
        !result.timed_out,
        "CLI exceeded its deadline: stdout={} stderr={}",
        String::from_utf8_lossy(&result.output.stdout),
        String::from_utf8_lossy(&result.output.stderr)
    );
    result.output
}

/// Serve a fixed sequence of responses, one per connection, and keep each
/// request.
struct SequenceServer {
    endpoint: String,
    requests: Receiver<Value>,
    stop: Sender<()>,
    worker: JoinHandle<Result<usize, String>>,
}

impl SequenceServer {
    fn start(responses: Vec<Value>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind private mock server");
        listener.set_nonblocking(true).expect("bounded accept mode");
        let address = listener.local_addr().expect("mock server address");
        let (sender, requests) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let worker = thread::spawn(move || {
            let result = (|| {
                let mut served = 0;
                for response in responses {
                    let mut stream = accept(&listener)?;
                    let body = read_body(&mut stream)?;
                    let request: Value = serde_json::from_slice(&body)
                        .map_err(|error| format!("request JSON: {error}"))?;
                    sender.send(request).map_err(|error| error.to_string())?;
                    let bytes = serde_json::to_vec(&response).map_err(|error| error.to_string())?;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    stream
                        .write_all(head.as_bytes())
                        .and_then(|()| stream.write_all(&bytes))
                        .map_err(|error| error.to_string())?;
                    if !await_client_close(&mut stream) {
                        return Err(format!(
                            "the client did not close connection {served} first"
                        ));
                    }
                    served += 1;
                }
                Ok(served)
            })();
            refuse_until_stopped(&listener, &stopped);
            result
        });
        Self {
            endpoint: format!("http://{address}/v1"),
            requests,
            stop,
            worker,
        }
    }

    /// Return every captured request after the server thread has finished.
    fn finish(self) -> Vec<Value> {
        drop(self.stop);
        let served = self
            .worker
            .join()
            .expect("mock server thread")
            .expect("mock server exchange");
        let requests: Vec<Value> = self.requests.try_iter().collect();
        assert_eq!(requests.len(), served);
        requests
    }
}

fn accept(listener: &TcpListener) -> Result<TcpStream, String> {
    let deadline = Instant::now() + MOCK_TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream
                    .set_nonblocking(false)
                    .map_err(|error| error.to_string())?;
                stream
                    .set_read_timeout(Some(MOCK_TIMEOUT))
                    .map_err(|error| error.to_string())?;
                return Ok(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err("no further request".to_owned());
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn read_body(stream: &mut TcpStream) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .ok_or("missing content length")?
                .trim()
                .parse()
                .map_err(|_| "invalid content length")?;
            if length > MAX_HTTP_BYTES {
                return Err("request too large".to_owned());
            }
            while bytes.len() < end + 4 + length {
                let read = stream
                    .read(&mut buffer)
                    .map_err(|error| error.to_string())?;
                if read == 0 {
                    return Err("truncated body".to_owned());
                }
                bytes.extend_from_slice(&buffer[..read]);
            }
            return Ok(bytes[end + 4..end + 4 + length].to_vec());
        }
        if bytes.len() > MAX_HTTP_BYTES {
            return Err("headers too large".to_owned());
        }
        let read = stream
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("connection closed before headers".to_owned());
        }
        bytes.extend_from_slice(&buffer[..read]);
    }
}

fn text(content: &str) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": content},
            "finish_reason": "stop"
        }]
    })
}

fn tool_call(id: &str, arguments: &Value) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": id,
                    "type": "function",
                    "function": {"name": TOOL, "arguments": arguments.to_string()}
                }]
            },
            "finish_reason": "tool_calls"
        }]
    })
}

/// Every message of a request, as text.
fn contents(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|message| message["content"].as_str().map(str::to_owned))
        .collect()
}

fn offered(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
        .collect()
}

/// A new session for the scene's workspace, as its journal path.
fn new_session(scene: &Scene) -> String {
    let session = run_cli(
        &scene.data,
        &["session", "new", "--workspace", path_arg(&scene.workspace)],
    );
    assert_success(&session);
    json_output(&session)["journal"]
        .as_str()
        .expect("journal")
        .to_owned()
}

/// One chat turn in the session whose journal is `journal`. Approvals bind
/// the session, so a retry that may consume one must use the same journal.
fn chat_in(program: &Path, scene: &Scene, journal: &str, endpoint: &str, message: &str) -> Output {
    run(
        program,
        &scene.data,
        &[
            "chat",
            "--journal",
            journal,
            "--endpoint",
            endpoint,
            "--model",
            "fixture",
            "--context-tokens",
            "131072",
            "--max-output-tokens",
            "64",
            message,
        ],
    )
}

/// Record the commit identity the worker signs with.
fn set_identity(scene: &Scene) {
    let revision = scene.revision().to_string();
    assert_success(&run_cli(
        &scene.data,
        &[
            "git-identity",
            "set",
            "--name",
            "Test Author",
            "--email",
            "author@example.invalid",
            "--revision",
            &revision,
        ],
    ));
}

/// The tool message of a request that answers `call_id`.
fn result_for(request: &Value, call_id: &str) -> String {
    let prefix = format!("[call {call_id};");
    contents(request)
        .into_iter()
        .find(|content| content.contains(&prefix))
        .unwrap_or_else(|| panic!("no tool message answers {call_id}: {:?}", contents(request)))
}

/// The id that follows `label` in a result text, hex only.
fn id_after(text: &str, label: &str) -> String {
    let start = text
        .find(label)
        .unwrap_or_else(|| panic!("no `{label}` in {text}"))
        + label.len();
    text[start..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect()
}

fn open(directory: &Path) -> gix::Repository {
    gix::open_opts(directory, gix::open::Options::isolated()).expect("open the repository")
}

/// The commit `HEAD` names and its raw object text.
fn head_commit(directory: &Path) -> (gix::ObjectId, String) {
    let repo = open(directory);
    let id = repo.head_id().expect("HEAD names a commit").detach();
    let object = repo.find_object(id).expect("the commit object");
    (id, String::from_utf8_lossy(&object.data).into_owned())
}

/// Whether the index has an entry for `name`.
fn index_has(directory: &Path, name: &str) -> bool {
    let index = open(directory).index_or_empty().expect("the index");
    index.entry_by_path(gix::bstr::BStr::new(name)).is_some()
}

/// Every git_write record of the action journal, oldest first.
fn git_write_actions(scene: &Scene) -> Vec<Value> {
    let listed = run_cli(&scene.data, &["actions", "list"]);
    assert_success(&listed);
    let listed = json_output(&listed);
    let mut records: Vec<Value> = listed["actions"]
        .as_array()
        .unwrap_or_else(|| panic!("actions in {listed}"))
        .iter()
        .filter(|record| record["tool"] == "git_write")
        .cloned()
        .collect();
    records.sort_by_key(|record| record["sequence"].as_u64().unwrap_or_default());
    records
}

/// The approvals of the scene, oldest first.
fn approvals(scene: &Scene) -> Vec<omgcode_core::control::ApprovalStatus> {
    let control = omgcode_core::control::ControlStore::open_existing(&scene.data)
        .expect("open control")
        .expect("control store");
    let mut statuses = control
        .approval_statuses(omgcode_core::control::now_unix())
        .expect("approval journal");
    statuses.sort_by_key(|status| status.created_unix);
    statuses
}

/// What approval review shows for `arguments` against `approval`, run with
/// the scene's own worker program. Windows only: the test process must be
/// able to start the confined worker.
#[cfg(windows)]
fn review(
    scene: &Scene,
    program: &Path,
    approval: &omgcode_core::control::ApprovalStatus,
    arguments: &Value,
) -> omgcode_core::turn::ApprovalReview {
    let recorded = arguments.to_string();
    omgcode_core::turn::review_approval(
        &scene.data,
        approval,
        &[omgcode_core::turn::ReviewCandidate {
            tool: TOOL,
            arguments: &recorded,
        }],
        Some(program),
    )
    .expect("review completes")
}

#[test]
fn under_allow_the_model_stages_a_file_and_commits_it_with_the_configured_identity() {
    if scope_available(
        "under_allow_the_model_stages_a_file_and_commits_it_with_the_configured_identity",
    ) {
        body_of_allow_stage_and_commit();
    }
}

fn body_of_allow_stage_and_commit() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    let initial = repository(&scene.workspace, "initial");
    fs::write(scene.workspace.join("b.txt"), b"two\n").expect("a new file");
    scene.set_permission("--git", "allow");
    set_identity(&scene);

    let server = SequenceServer::start(vec![
        tool_call("gw-1", &json!({"operation": "stage", "paths": ["b.txt"]})),
        tool_call(
            "gw-2",
            &json!({"operation": "commit", "message": "add b\n\nthe second file"}),
        ),
        text("I committed it."),
    ]);
    let journal = new_session(&scene);
    let output = chat_in(&program, &scene, &journal, &server.endpoint, "commit b");
    let requests = server.finish();

    assert_success(&output);
    let result = json_output(&output);
    assert_eq!(result["reply"]["content"], "I committed it.");
    assert_eq!(result["model_tools"]["tool_calls"], 2);
    assert!(
        offered(&requests[0]).iter().any(|name| name == TOOL),
        "{:?}",
        offered(&requests[0])
    );

    let staged = result_for(&requests[1], "gw-1");
    assert!(staged.contains("source git_write"), "{staged}");
    assert!(staged.contains("Git stage applied."), "{staged}");
    assert!(index_has(&scene.workspace, "b.txt"));

    let committed = result_for(&requests[2], "gw-2");
    assert!(committed.contains("Git commit applied."), "{committed}");
    let commit = id_after(&committed, "commit: ");
    assert!(commit.len() >= 40, "{committed}");

    // The repository has the commit, signed with the application identity,
    // on top of the earlier one.
    let (head, raw) = head_commit(&scene.workspace);
    assert_eq!(head.to_string(), commit);
    assert!(raw.contains(&format!("parent {initial}\n")), "{raw}");
    assert!(
        raw.contains("author Test Author <author@example.invalid> "),
        "{raw}"
    );
    assert!(
        raw.contains("committer Test Author <author@example.invalid> "),
        "{raw}"
    );
    assert!(raw.contains("add b\n\nthe second file"), "{raw}");
    let repo = open(&scene.workspace);
    let tree = repo
        .head_commit()
        .expect("head commit")
        .tree()
        .expect("tree");
    assert!(
        tree.lookup_entry_by_path("b.txt")
            .expect("lookup")
            .is_some(),
        "the commit holds the staged file"
    );
    assert_eq!(
        fs::read(scene.workspace.join("b.txt")).expect("worktree file"),
        b"two\n",
        "the worktree is untouched"
    );

    // The journal records both calls by operation, with no path or message.
    let records = git_write_actions(&scene);
    assert_eq!(records.len(), 2, "{records:?}");
    assert_eq!(records[0]["targets"][0]["payload"], "stage");
    assert_eq!(records[1]["targets"][0]["payload"], "commit");
    for record in &records {
        assert_eq!(
            record["disposition"]["executed"]["finish"]["outcome"], "succeeded",
            "{record}"
        );
    }
    assert!(approvals(&scene).is_empty(), "allow records no approval");

    scene.close();
}

#[test]
fn under_prompt_an_approved_stage_is_reviewed_then_consumed_by_the_identical_retry() {
    if scope_available(
        "under_prompt_an_approved_stage_is_reviewed_then_consumed_by_the_identical_retry",
    ) {
        body_of_prompt_review_approve_retry();
    }
}

fn body_of_prompt_review_approve_retry() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    repository(&scene.workspace, "initial");
    fs::write(scene.workspace.join("b.txt"), b"two\n").expect("a new file");
    scene.set_permission("--git", "prompt");
    set_identity(&scene);
    let journal = new_session(&scene);
    let arguments = json!({"operation": "stage", "paths": ["b.txt"]});

    // The first call prepares in the worker and records a pending approval.
    let server = SequenceServer::start(vec![tool_call("gw-1", &arguments), text("I am waiting.")]);
    let output = chat_in(&program, &scene, &journal, &server.endpoint, "stage b");
    let requests = server.finish();
    assert_success(&output);
    let waiting = result_for(&requests[1], "gw-1");
    assert!(
        waiting.contains("The operator must approve this Git change"),
        "{waiting}"
    );
    assert!(!index_has(&scene.workspace, "b.txt"), "nothing was staged");
    let pending = approvals(&scene);
    assert_eq!(pending.len(), 1);
    let pending = &pending[0];
    assert_eq!(pending.operation.as_str(), "git_write");
    assert_eq!(pending.state, ApprovalState::Pending);
    assert_eq!(pending.summary, "git stage 1 path(s), first b.txt");
    assert!(!pending.writers_stopped);

    // The review reproduces the digest and shows the staged path, exactly.
    #[cfg(windows)]
    {
        let omgcode_core::turn::ApprovalReview::Exact(reviewed) =
            review(&scene, &program, pending, &arguments)
        else {
            panic!("the recorded call reproduces the digest");
        };
        assert_eq!(reviewed.tool, TOOL);
        let fields: Vec<(&str, &str, bool)> = reviewed
            .fields
            .iter()
            .map(|field| (field.label, field.value.as_str(), field.multiline))
            .collect();
        assert_eq!(
            fields,
            [
                ("Operation", "stage", false),
                ("Paths", "b.txt (added, 4 bytes)", true),
            ]
        );
    }

    // Approving needs no writers-stopped acknowledgement.
    assert_success(&run_cli(
        &scene.data,
        &["approvals", "approve", &pending.id.to_string()],
    ));

    // The identical call, in the same session, consumes the approval.
    let server = SequenceServer::start(vec![tool_call("gw-2", &arguments), text("It is staged.")]);
    let output = chat_in(
        &program,
        &scene,
        &journal,
        &server.endpoint,
        "stage b again",
    );
    let requests = server.finish();
    assert_success(&output);
    let applied = result_for(&requests[1], "gw-2");
    assert!(applied.contains("Git stage applied."), "{applied}");
    assert!(index_has(&scene.workspace, "b.txt"));
    let after = approvals(&scene);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].state, ApprovalState::Consumed);

    let records = git_write_actions(&scene);
    let started: Vec<&Value> = records
        .iter()
        .filter(|record| record["disposition"].get("executed").is_some())
        .collect();
    assert_eq!(started.len(), 1, "{records:?}");
    assert_eq!(started[0]["targets"][0]["payload"], "stage");
    assert_eq!(
        started[0]["disposition"]["executed"]["finish"]["outcome"],
        "succeeded"
    );

    scene.close();
}

#[test]
fn a_change_to_the_staged_file_after_approval_makes_the_review_stale_and_spends_nothing() {
    if scope_available(
        "a_change_to_the_staged_file_after_approval_makes_the_review_stale_and_spends_nothing",
    ) {
        body_of_changed_file_after_approval();
    }
}

fn body_of_changed_file_after_approval() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    repository(&scene.workspace, "initial");
    fs::write(scene.workspace.join("b.txt"), b"two\n").expect("a new file");
    scene.set_permission("--git", "prompt");
    set_identity(&scene);
    let journal = new_session(&scene);
    let arguments = json!({"operation": "stage", "paths": ["b.txt"]});

    let server = SequenceServer::start(vec![tool_call("gw-1", &arguments), text("I am waiting.")]);
    assert_success(&chat_in(
        &program,
        &scene,
        &journal,
        &server.endpoint,
        "stage b",
    ));
    server.finish();
    let first = approvals(&scene).remove(0);
    assert_success(&run_cli(
        &scene.data,
        &["approvals", "approve", &first.id.to_string()],
    ));

    // The model, or anything else, changes the file after the approval.
    fs::write(scene.workspace.join("b.txt"), b"changed after approval\n").expect("a change");

    #[cfg(windows)]
    assert_eq!(
        review(&scene, &program, &first, &arguments),
        omgcode_core::turn::ApprovalReview::Stale(
            omgcode_core::turn::StaleReason::NoMatchingRequest
        ),
        "the reviewed state is gone"
    );

    // The identical retry finds another digest: the approved record is not
    // consumed and a new request waits for the operator.
    let server = SequenceServer::start(vec![
        tool_call("gw-2", &arguments),
        text("It needs a new approval."),
    ]);
    let output = chat_in(
        &program,
        &scene,
        &journal,
        &server.endpoint,
        "stage b again",
    );
    let requests = server.finish();
    assert_success(&output);
    let answer = result_for(&requests[1], "gw-2");
    assert!(
        answer.contains("The operator must approve this Git change"),
        "{answer}"
    );
    assert!(!index_has(&scene.workspace, "b.txt"), "nothing was staged");
    let all = approvals(&scene);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(all[0].id, first.id);
    assert_eq!(
        all[0].state,
        ApprovalState::Approved,
        "the old record is unspent"
    );
    assert_eq!(all[1].state, ApprovalState::Pending);
    assert_ne!(all[0].request_sha256, all[1].request_sha256);

    #[cfg(windows)]
    {
        let omgcode_core::turn::ApprovalReview::Exact(reviewed) =
            review(&scene, &program, &all[1], &arguments)
        else {
            panic!("the new request reproduces its own digest");
        };
        assert!(
            reviewed
                .fields
                .iter()
                .any(|field| field.value == "b.txt (added, 23 bytes)"),
            "{:?}",
            reviewed.fields
        );
    }

    scene.close();
}

#[test]
fn a_workspace_that_denies_git_does_not_offer_the_tool() {
    if scope_available("a_workspace_that_denies_git_does_not_offer_the_tool") {
        body_of_a_workspace_that_denies_git();
    }
}

fn body_of_a_workspace_that_denies_git() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    repository(&scene.workspace, "initial");
    scene.set_permission("--git", "deny");

    let server = SequenceServer::start(vec![text("nothing to change")]);
    let journal = new_session(&scene);
    let output = chat_in(&program, &scene, &journal, &server.endpoint, "commit");
    let requests = server.finish();

    assert_success(&output);
    assert!(
        !offered(&requests[0]).iter().any(|name| name == TOOL),
        "{:?}",
        offered(&requests[0])
    );
    assert!(
        offered(&requests[0])
            .iter()
            .any(|name| name == "workspace_read_file"),
        "the other tools are still offered"
    );
    scene.close();
}
