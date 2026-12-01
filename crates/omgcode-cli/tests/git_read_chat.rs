//! A real CLI chat turn in which the model reads Git history (ADR-0133).
//!
//! The fake model server stands in for the provider and nothing else: the
//! trusted CLI, its settings store, the turn runtime, the approval gate, the
//! action journal, and the confined `git-worker` process are real. The CLI
//! offers the tool with its own executable as the worker program, so on
//! Windows the scene runs a copy of `omgcode` from a top-level folder that the
//! workspace's AppContainer is granted read-execute, and later revokes it. On
//! Linux the worker needs a delegated cgroup v2, so the chat starts the CLI
//! alone in a scope of its own under `systemd-run --user --scope -p
//! Delegate=yes` (`cli_command`), as the `run` tests do.
#![cfg(any(target_os = "linux", windows))]

mod support;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use omgcode_core::control::ControlStore;
use omgcode_core::git_read::{GitReadOperation, GitReadRequest};
use omgcode_core::git_worker::{self, GitWorkerScope};
use omgcode_core::policy::WorkspaceId;
use serde_json::{Value, json};

use support::mock_close::{await_client_close, refuse_until_stopped};
use support::run_scene::Scene;
use support::{assert_success, json_output, path_arg, run_cli, run_with_deadline, spawn_gate};

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";
const TOOL: &str = "workspace_git_read";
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

/// The worker's own answer to the same log read, and an unconfined read in
/// this process, for a failure message: a tool result carries only a code,
/// never the worker's text. On Linux this process is outside a delegated
/// cgroup, so the worker is unavailable here.
fn direct_log(scene: &Scene, program: &Path) -> String {
    let request = GitReadRequest::new(GitReadOperation::Log);
    let here = omgcode_core::git_read::read_repository(
        &scene.workspace,
        &scene.workspace,
        &request,
        DIRECT_BYTES,
        &AtomicBool::new(false),
    )
    .map(|_| "a successful read");
    format!(
        "{} (unconfined in this process: {here:?})",
        confined_log(scene, program, &request)
    )
}

/// The byte limit of a direct read, inside the worker protocol's range.
const DIRECT_BYTES: usize = 15 * 1024;

fn confined_log(scene: &Scene, program: &Path, request: &GitReadRequest) -> String {
    // Opening the store takes a lock a spawned child must not inherit.
    let scope = spawn_gate::without_child_spawns(|| {
        let control = match ControlStore::open_existing(&scene.data) {
            Ok(Some(control)) => control,
            Ok(None) => return Err("no settings".to_owned()),
            Err(error) => return Err(format!("settings: {error}")),
        };
        let id: WorkspaceId = scene
            .id
            .parse()
            .map_err(|_| "an invalid workspace id".to_owned())?;
        GitWorkerScope::capture(&control, id, program).map_err(|error| format!("{error:?}"))
    });
    match scope {
        Ok(scope) => {
            match git_worker::read_in_worker(&scope, request, DIRECT_BYTES, &AtomicBool::new(false))
            {
                Ok(_) => "a successful read".to_owned(),
                Err(error) => format!("{error:?}"),
            }
        }
        Err(error) => error,
    }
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

fn chat(program: &Path, scene: &Scene, endpoint: &str, message: &str) -> Output {
    let session = run_cli(
        &scene.data,
        &["session", "new", "--workspace", path_arg(&scene.workspace)],
    );
    assert_success(&session);
    let journal = json_output(&session)["journal"]
        .as_str()
        .expect("journal")
        .to_owned();
    run(
        program,
        &scene.data,
        &[
            "chat",
            "--journal",
            &journal,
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

#[test]
fn the_model_reads_the_log_through_the_confined_worker_and_the_journal_records_it() {
    if scope_available(
        "the_model_reads_the_log_through_the_confined_worker_and_the_journal_records_it",
    ) {
        body_of_the_model_reads_the_log();
    }
}

fn body_of_the_model_reads_the_log() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    let commit = repository(&scene.workspace, "the commit the model reads");

    // Without the container grants on Windows, or on Linux, the registered
    // defaults are the starting state: model tools on, read allowed.
    let server = SequenceServer::start(vec![
        tool_call("git-1", &json!({"operation": "log", "limit": 5})),
        text("I read the history."),
    ]);
    let output = chat(&program, &scene, &server.endpoint, "what changed?");
    let requests = server.finish();

    assert_success(&output);
    let result = json_output(&output);
    assert_eq!(result["reply"]["content"], "I read the history.");
    assert_eq!(result["model_tools"]["mode"], "enabled");
    assert_eq!(result["model_tools"]["tool_calls"], 1);

    // The first request offered the tool, and the second carried its result.
    assert!(
        offered(&requests[0]).iter().any(|name| name == TOOL),
        "{:?}",
        offered(&requests[0])
    );
    let answer = contents(&requests[1])
        .into_iter()
        .find(|content| content.contains("Git log (repository content; untrusted):"))
        .unwrap_or_else(|| {
            panic!(
                "no Git result in {:?}; a direct read gives {}",
                contents(&requests[1]),
                direct_log(&scene, &program)
            )
        });
    assert!(answer.contains("source git_read"), "{answer}");
    assert!(answer.contains("the commit the model reads"), "{answer}");
    assert!(answer.contains(&commit.to_string()), "{answer}");
    assert!(
        !answer.contains("[output truncated]"),
        "one commit is not cut: {answer}"
    );

    // The action journal names the operation and records a success.
    let listed = run_cli(&scene.data, &["actions", "list"]);
    assert_success(&listed);
    let listed = json_output(&listed);
    let records = listed["actions"]
        .as_array()
        .unwrap_or_else(|| panic!("actions in {listed}"));
    let git: Vec<&Value> = records
        .iter()
        .filter(|record| record["tool"] == "git_read")
        .collect();
    assert_eq!(git.len(), 1, "{listed}");
    assert_eq!(git[0]["targets"][0]["payload"], "log", "{listed}");
    assert_eq!(git[0]["after_web_content"], false);
    assert_eq!(
        git[0]["disposition"]["executed"]["finish"]["outcome"], "succeeded",
        "{listed}"
    );

    scene.close();
}

#[test]
fn a_workspace_that_denies_read_does_not_offer_the_tool() {
    if scope_available("a_workspace_that_denies_read_does_not_offer_the_tool") {
        body_of_a_workspace_that_denies_read();
    }
}

fn body_of_a_workspace_that_denies_read() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    repository(&scene.workspace, "never shown");
    scene.set_permission("--read", "deny");

    let server = SequenceServer::start(vec![text("nothing to read")]);
    let output = chat(&program, &scene, &server.endpoint, "what changed?");
    let requests = server.finish();

    assert_success(&output);
    assert!(
        !offered(&requests[0]).iter().any(|name| name == TOOL),
        "{:?}",
        offered(&requests[0])
    );
    scene.close();
}
