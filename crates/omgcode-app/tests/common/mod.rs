//! Fixtures shared by the desktop service tests: a private data root, a
//! registered development root and workspaces, a scripted loopback model
//! server, and bounded polling helpers.
//!
//! Each test crate uses a subset of these helpers, so unused-item warnings are
//! allowed for this one shared module.
#![allow(dead_code)]

pub mod credential;
pub mod legacy_journal;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use omgcode_app::desktop::{ChatState, ChatStatus, DesktopConfig, DesktopService, SessionRequest};
use omgcode_app::{AppError, TokenSource};
use omgcode_core::control::{ControlStore, ProfileDeclaration};
use omgcode_core::policy::{Access, PermissionSet};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

/// A made-up token, used only to prove it never leaks.
pub const SECRET: &str = "fixture-token-7f3a91";
/// How long the scripted server waits for a request or a release.
const SERVER_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HTTP_BYTES: usize = 1024 * 1024;
/// How long a test polls for a state before it fails.
pub const POLL_DEADLINE: Duration = Duration::from_secs(30);

/// Write `contents` to a new executable script at `path`, mode 0755, without
/// this test process ever holding the file open.
///
/// A spawn from any thread clones the whole descriptor table, and the clone
/// keeps every description until its `exec` closes the copy. A script written
/// with `std::fs::write` can therefore still be open for writing in a child
/// that another test cloned meanwhile, and Linux refuses to run a file open
/// for writing with `ETXTBSY`. Here a single-threaded `sh` writes the file and
/// has exited before this returns, as `omgcode-core`'s test support does.
/// Retrying the run instead would hide the race.
#[cfg(unix)]
pub fn write_script(path: &std::path::Path, contents: &str) {
    let status = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '%s' "$1" > "$2" && chmod 755 "$2""#,
            "write_script",
        ])
        .arg(contents)
        .arg(path)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::null())
        .status()
        .expect("start sh to write the script");
    assert!(status.success(), "sh wrote the script: {status}");
}

/// No token.
pub fn no_token() -> Result<Option<String>, AppError> {
    Ok(None)
}

/// The fixture token.
pub fn fixed_token() -> Result<Option<String>, AppError> {
    Ok(Some(SECRET.to_owned()))
}

/// Build a request or any wire type from JSON, as the shell would.
pub fn wire<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("wire value deserializes")
}

/// Serialize a response to text, as the shell would.
pub fn text_of<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("response serializes")
}

/// Serialize a response to a JSON value.
pub fn json_of<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("response serializes")
}

/// The request object that names only a session.
pub fn session_request(id: Uuid) -> Value {
    json!({"session_id": id})
}

/// One scripted reply of the loopback model server.
pub struct Step {
    reply: Value,
    /// A raw `text/event-stream` body, sent instead of `reply` when set.
    event_stream: Option<String>,
    /// For a held stream: the gate to wait on, and the rest of the body that
    /// follows it. The `event_stream` text is sent first.
    held: Option<(Receiver<()>, String)>,
    gate: Option<Receiver<()>>,
    arrived: Option<Sender<()>>,
}

impl Step {
    /// Reply as soon as the request has been read.
    pub fn reply(reply: Value) -> Self {
        Self {
            reply,
            event_stream: None,
            held: None,
            gate: None,
            arrived: None,
        }
    }

    /// Answer with a `text/event-stream` body, as a streamed request expects.
    pub fn stream(body: String) -> Self {
        Self {
            reply: Value::Null,
            event_stream: Some(body),
            held: None,
            gate: None,
            arrived: None,
        }
    }

    /// Answer with a `text/event-stream` body in two parts: `first` is sent at
    /// once, and `rest` only after the gate is released (or its sender dropped).
    /// The response length covers both parts, so the client keeps reading.
    pub fn stream_held(first: String, gate: Receiver<()>, rest: String) -> Self {
        Self {
            reply: Value::Null,
            event_stream: Some(first),
            held: Some((gate, rest)),
            gate: None,
            arrived: None,
        }
    }

    /// Wait for the gate to be released (or its sender dropped) before replying.
    pub fn gated(reply: Value, gate: Receiver<()>) -> Self {
        Self {
            reply,
            event_stream: None,
            held: None,
            gate: Some(gate),
            arrived: None,
        }
    }

    /// Announce on `arrived` once the request has been read.
    pub fn announcing(mut self, arrived: Sender<()>) -> Self {
        self.arrived = Some(arrived);
        self
    }
}

/// One request the loopback model server received: its header block (request
/// line and headers, as sent) and its body text.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub head: String,
    pub body: String,
}

impl Recorded {
    /// The value of a header, compared by lowercase name.
    pub fn header(&self, name: &str) -> Option<String> {
        let prefix = format!("{}:", name.to_ascii_lowercase());
        self.head.lines().find_map(|line| {
            line.to_ascii_lowercase()
                .starts_with(&prefix)
                .then(|| line[prefix.len()..].trim().to_owned())
        })
    }
}

/// A loopback model server that answers one scripted reply per connection.
pub struct MockServer {
    pub endpoint: String,
    /// Dropping it lets the worker release the port (see [`refuse_until_stopped`]).
    stop: Sender<()>,
    worker: JoinHandle<Result<(usize, Vec<Recorded>), String>>,
}

impl MockServer {
    pub fn start(steps: Vec<Step>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock server");
        listener.set_nonblocking(true).expect("bounded accept");
        let address = listener.local_addr().expect("mock address");
        let (stop, stopped) = mpsc::channel();
        let worker = thread::spawn(move || {
            let result = serve_steps(&listener, steps);
            // A request past the script is closed here instead of reaching
            // another test's server on a reused port.
            refuse_until_stopped(&listener, &stopped);
            result
        });
        Self {
            endpoint: format!("http://{address}/v1"),
            stop,
            worker,
        }
    }

    /// Wait for the server thread and return how many requests it answered.
    pub fn finish(self) -> usize {
        self.finish_recorded().0
    }

    /// Wait for the server thread and return how many requests it answered and
    /// each request it received, in order.
    pub fn finish_recorded(self) -> (usize, Vec<Recorded>) {
        drop(self.stop);
        self.worker
            .join()
            .expect("mock server thread")
            .expect("mock server exchange")
    }
}

/// Answer each scripted step on its own connection.
fn serve_steps(listener: &TcpListener, steps: Vec<Step>) -> Result<(usize, Vec<Recorded>), String> {
    let mut served = 0;
    let mut recorded = Vec::new();
    for step in steps {
        let Ok(mut stream) = accept(listener) else {
            break;
        };
        let (head, body) = read_request(&mut stream)?;
        recorded.push(Recorded {
            head,
            body: String::from_utf8_lossy(&body).into_owned(),
        });
        if let Some(arrived) = &step.arrived {
            // The test may have stopped listening; that is not an error.
            arrived.send(()).ok();
        }
        if let Some(gate) = &step.gate {
            // A release and a dropped sender both let the reply go.
            gate.recv_timeout(SERVER_TIMEOUT).ok();
        }
        let (content_type, bytes) = match &step.event_stream {
            Some(body) => ("text/event-stream", body.clone().into_bytes()),
            None => (
                "application/json",
                serde_json::to_vec(&step.reply).map_err(|error| error.to_string())?,
            ),
        };
        let rest = step
            .held
            .as_ref()
            .map(|(_, rest)| rest.clone().into_bytes())
            .unwrap_or_default();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len() + rest.len()
        );
        // The client may have given up (a cancelled turn); that is not an error.
        stream.set_nodelay(true).ok();
        stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(&bytes))
            .and_then(|()| stream.flush())
            .ok();
        if let Some((hold, _)) = &step.held {
            // A release and a dropped sender both let the rest go.
            hold.recv_timeout(SERVER_TIMEOUT).ok();
            stream.write_all(&rest).and_then(|()| stream.flush()).ok();
        }
        if !await_client_close(&mut stream) {
            return Err(format!(
                "the client did not close connection {served} first"
            ));
        }
        served += 1;
    }
    Ok((served, recorded))
}

fn accept(listener: &TcpListener) -> Result<TcpStream, String> {
    let deadline = Instant::now() + SERVER_TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream
                    .set_nonblocking(false)
                    .map_err(|error| error.to_string())?;
                stream
                    .set_read_timeout(Some(SERVER_TIMEOUT))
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

/// Wait, within the stream's read timeout, until a client that received a
/// complete `Connection: close` reply closes its side, and only then let the
/// caller drop the stream.
///
/// The client then holds the connection's TIME_WAIT. On Windows the next
/// client can receive the same local port, and a TIME_WAIT that the server
/// holds after a large request delays that connect until it times out
/// (ADR-0078). Call this only after a reply framed by `Content-Length`, never
/// after a reply that the close delimits, and only on a stream with a read
/// timeout. A read error or timeout ends the wait; the caller still closes.
///
/// Returns whether the client's close, orderly or abortive, was observed.
/// Any other read error, including
/// the timeout or `WouldBlock` on a stream left non-blocking, returns `false`:
/// then the fixture, not the client, closes first. A shared fixture asserts
/// the result so a regression of the close order fails loudly.
pub fn await_client_close(stream: &mut impl Read) -> bool {
    let mut sink = [0_u8; 512];
    loop {
        match stream.read(&mut sink) {
            Ok(0) => return true,
            Ok(_) => {}
            // An abortive close, as a cancelled client makes, leaves no
            // TIME_WAIT on either side.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                return true;
            }
            Err(_) => return false,
        }
    }
}

/// Keep a non-blocking `listener` bound until `stop` disconnects, closing
/// every further connection at once.
///
/// A scripted server that dropped its listener after the last reply would
/// free the port while its client may still send a request. A concurrently
/// started test's server can then bind that port and receive the request. The
/// owner drops the sender when its test finishes or unwinds.
pub fn refuse_until_stopped(listener: &TcpListener, stop: &Receiver<()>) {
    while matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        match listener.accept() {
            Ok((stream, _)) => drop(stream),
            Err(_) => thread::sleep(Duration::from_millis(5)),
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Result<(String, Vec<u8>), String> {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let head_text = String::from_utf8_lossy(&bytes[..end]).into_owned();
            let head = head_text.to_ascii_lowercase();
            // A GET (the model list, ADR-0066) carries no body and no length;
            // every other request must state its length.
            let length: usize = match head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
            {
                Some(value) => value.trim().parse().map_err(|_| "invalid content length")?,
                None if head.starts_with("get ") => 0,
                None => return Err("missing content length".to_owned()),
            };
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
            return Ok((head_text, bytes[end + 4..end + 4 + length].to_vec()));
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

/// A plain assistant reply.
pub fn text(content: &str) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": content},
            "finish_reason": "stop"
        }]
    })
}

/// An assistant reply that requests one tool call.
pub fn tool_call(id: &str, name: &str, arguments: &Value) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": id,
                    "type": "function",
                    "function": {"name": name, "arguments": arguments.to_string()}
                }]
            },
            "finish_reason": "tool_calls"
        }]
    })
}

/// One server-sent event holding a JSON payload.
fn event(payload: &Value) -> String {
    format!("data: {payload}\n\n")
}

/// A complete streamed text reply: one event per piece, a finish reason, and `[DONE]`.
pub fn sse_text(pieces: &[&str]) -> String {
    let mut body = sse_text_unfinished(pieces);
    body.push_str(&event(
        &json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
    ));
    body.push_str("data: [DONE]\n\n");
    body
}

/// Streamed text pieces only: a stream that stops before its finish reason.
pub fn sse_text_unfinished(pieces: &[&str]) -> String {
    pieces
        .iter()
        .map(|piece| {
            event(&json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": piece}, "finish_reason": null}]}))
        })
        .collect()
}

/// A complete streamed reply that requests one tool call, split into pieces
/// the way LM Studio documents: the first carries the id, type and name.
pub fn sse_tool_call(id: &str, name: &str, arguments: &Value) -> String {
    let arguments = arguments.to_string();
    let middle = arguments
        .char_indices()
        .nth(arguments.chars().count() / 2)
        .map_or(arguments.len(), |(index, _)| index);
    let (first, second) = arguments.split_at(middle);
    let mut body = event(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [{
        "index": 0, "id": id, "type": "function",
        "function": {"name": name, "arguments": ""}
    }]}, "finish_reason": null}]}));
    for fragment in [first, second] {
        body.push_str(&event(
            &json!({"choices": [{"index": 0, "delta": {"tool_calls": [{
            "index": 0, "function": {"arguments": fragment}
        }]}, "finish_reason": null}]}),
        ));
    }
    body.push_str(&event(
        &json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
    ));
    body.push_str("data: [DONE]\n\n");
    body
}

/// A loopback listener that must never be contacted. A connection attempt
/// waits in the listen backlog, so [`NoCallServer::assert_untouched`] sees it
/// even when it arrived earlier.
pub struct NoCallServer {
    pub endpoint: String,
    listener: TcpListener,
}

impl NoCallServer {
    pub fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind no-call server");
        listener.set_nonblocking(true).expect("nonblocking");
        let address = listener.local_addr().expect("no-call address");
        Self {
            endpoint: format!("http://{address}/v1"),
            listener,
        }
    }

    /// Fail unless nothing connected.
    pub fn assert_untouched(self) {
        match self.listener.accept() {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            other => panic!("the no-call server was contacted: {other:?}"),
        }
    }
}

/// An endpoint that answers no request: every connection is closed at once,
/// so a request to it fails as a transport error.
///
/// The port stays bound until the test binary exits. A port that was bound
/// and released could be bound again by a concurrently started test's server,
/// which would then receive this request and lose its own scripted reply.
pub fn unused_endpoint() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("reserve port");
    let port = listener.local_addr().expect("address").port();
    // The thread blocks in `accept` and ends with the test binary.
    thread::spawn(move || {
        for stream in listener.incoming() {
            drop(stream);
        }
    });
    format!("http://127.0.0.1:{port}/v1")
}

/// A registered workspace.
#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: Uuid,
    pub path: PathBuf,
}

/// The toolchain profile [`Fixture::declare_profile`] records.
const DECLARED_PROFILE: &str = "system";

/// Private application data, a development root, and registered workspaces.
///
/// On Windows, registering a workspace through the `settings` service grants
/// its container its folder (ADR-0107), which adds an access-control entry and
/// creates an AppContainer profile on the host. A test that grants ends with
/// [`Fixture::revoke_grants`], which fails it when a grant cannot be revoked,
/// before the temporary directory and the journal needed to retry are gone.
/// Dropping the fixture revokes every grant still recorded as a fallback for
/// a test that ends early, reporting a failure without panicking.
pub struct Fixture {
    _temporary: TempDir,
    pub data: PathBuf,
    pub development: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(problem) = self.revoke_grants() {
            // Never panic in drop: a second panic would abort the run. A
            // failed write to stderr is ignored, so the report is lost then.
            let _ = writeln!(std::io::stderr(), "fixture cleanup: {problem}");
        }
    }
}

impl Fixture {
    /// Revoke every container grant still recorded, attempting each one.
    ///
    /// # Errors
    ///
    /// The settings store could not be opened, or a grant could not be
    /// revoked; every failure is named.
    pub fn revoke_grants(&self) -> Result<(), String> {
        let mut control = match ControlStore::open_existing(&self.data) {
            Ok(Some(control)) => control,
            Ok(None) => return Ok(()),
            Err(error) => {
                return Err(format!("the settings store could not be opened: {error}"));
            }
        };
        let grants: Vec<Uuid> = control
            .container_grants()
            .iter()
            .map(|status| status.grant().id())
            .collect();
        let failures: Vec<String> = grants
            .into_iter()
            .filter_map(|grant| {
                control
                    .revoke_container_grant(grant)
                    .err()
                    .map(|error| format!("container grant {grant} could not be revoked: {error}"))
            })
            .collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }
    /// Application data only; no settings store exists.
    pub fn bare() -> Self {
        let temporary = tempfile::tempdir().expect("private fixture root");
        let data = temporary.path().join("application-data");
        let development = temporary.path().join("development");
        // The checkpoint store refuses a data root that is not private. On
        // Unix that means mode 0700, which the default create mode is not.
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&data)
                .expect("application data");
        }
        #[cfg(not(unix))]
        fs::create_dir_all(&data).expect("application data");
        fs::create_dir_all(&development).expect("development root");
        #[cfg(windows)]
        restrict_to_current_user(&data);
        Self {
            _temporary: temporary,
            data,
            development,
        }
    }

    /// Application data with a settings store that has a development root.
    pub fn new() -> Self {
        let fixture = Self::bare();
        let mut control = ControlStore::open(&fixture.data).expect("private control store");
        control
            .set_development_root(&fixture.development, control.revision())
            .expect("development root");
        fixture
    }

    /// Register `name` below the development root with `permissions`.
    pub fn workspace(&self, name: &str, permissions: PermissionSet) -> Workspace {
        let path = self.development.join(name);
        fs::create_dir_all(&path).expect("workspace directory");
        let mut control = ControlStore::open(&self.data).expect("control store");
        let id = control
            .register_workspace(&path, control.revision())
            .expect("registered workspace")
            .id();
        control
            .set_permissions(id, permissions, control.revision())
            .expect("workspace permissions");
        // A workspace runs only its assigned profiles (ADR-0107). The
        // primitive records the assignment and grants nothing.
        if control.profile(DECLARED_PROFILE).is_some() {
            control
                .assign_profile(id, DECLARED_PROFILE, control.revision())
                .expect("profile assigned");
        }
        Workspace {
            id: *id.as_uuid(),
            path,
        }
    }

    /// Declare a toolchain profile so the command tool can be offered, and
    /// assign it to every registered workspace; [`Self::workspace`] assigns
    /// it to a workspace registered later. No access is granted.
    pub fn declare_profile(&self) {
        let tools = self.data.parent().expect("temporary root").join("tools");
        fs::create_dir_all(&tools).expect("toolchain root");
        let mut control = ControlStore::open(&self.data).expect("control store");
        control
            .add_profile(
                &ProfileDeclaration {
                    name: DECLARED_PROFILE.into(),
                    read_only_roots: vec![tools],
                    path_entries: Vec::new(),
                    environment: Vec::new(),
                },
                control.revision(),
            )
            .expect("toolchain profile");
        let workspaces: Vec<_> = control
            .workspaces()
            .map(|workspace| workspace.id())
            .collect();
        for id in workspaces {
            control
                .assign_profile(id, DECLARED_PROFILE, control.revision())
                .expect("profile assigned");
        }
    }

    pub fn service(&self, endpoint: &str) -> DesktopService {
        self.service_with(endpoint, no_token)
    }

    /// A service whose turns send non-streaming requests, for a scripted server
    /// that answers with plain JSON.
    pub fn service_with(
        &self,
        endpoint: &str,
        source: fn() -> Result<Option<String>, AppError>,
    ) -> DesktopService {
        self.service_streaming(endpoint, source, false)
    }

    /// A service with `stream` set: when true, turns send streamed requests and
    /// the scripted server must answer with an event stream.
    pub fn service_streaming(
        &self,
        endpoint: &str,
        source: fn() -> Result<Option<String>, AppError>,
        stream: bool,
    ) -> DesktopService {
        DesktopService::open_with_token_source(
            DesktopConfig {
                data_root: self.data.clone(),
                endpoint: endpoint.to_owned(),
                token_source: TokenSource::Environment,
                stream,
                claude_code: omgcode_app::desktop::ClaudeCodeHost::default(),
            },
            source,
        )
        .expect("open desktop service")
    }
}

/// Permissions that offer the read and list tools.
pub fn read_tools() -> PermissionSet {
    PermissionSet {
        read: Access::Allow,
        write: Access::Deny,
        model_tools: true,
        ..PermissionSet::default()
    }
}

/// Permissions that offer every model tool.
pub fn all_tools() -> PermissionSet {
    PermissionSet {
        read: Access::Allow,
        write: Access::Prompt,
        execute: Access::Prompt,
        model_tools: true,
        ..PermissionSet::default()
    }
}

/// Registered but with no model tools: chats are text-only.
pub fn text_only() -> PermissionSet {
    PermissionSet {
        read: Access::Deny,
        write: Access::Deny,
        ..PermissionSet::default()
    }
}

/// Settings the fixture model accepts.
pub fn settings_json(endpoint: &str) -> Value {
    json!({
        "endpoint": endpoint,
        "model": "fixture",
        "context_tokens": 131_072,
        "max_output_tokens": 64,
        "instructions": "",
        "compact_threshold": 200_000,
        "auto_compact": false
    })
}

/// Poll `chat_status` until `done` holds, or fail at the deadline.
pub fn wait_for(
    service: &DesktopService,
    session_id: Uuid,
    done: impl Fn(&ChatStatus) -> bool,
) -> ChatStatus {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let status = service
            .chat_status(wire::<SessionRequest>(session_request(session_id)))
            .expect("chat status");
        if done(&status) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting; last state {:?}",
            status.state
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// Wait until the turn is no longer running.
pub fn wait_finished(service: &DesktopService, session_id: Uuid) -> ChatStatus {
    wait_for(service, session_id, |status| {
        matches!(status.state, ChatState::Completed | ChatState::Failed)
    })
}

/// Wait for a signal from the mock server.
pub fn wait_arrived(arrived: &Receiver<()>) {
    arrived
        .recv_timeout(POLL_DEADLINE)
        .expect("the model request arrived");
}

/// A fresh gate: release by sending or dropping the sender.
pub fn gate() -> (Sender<()>, Receiver<()>) {
    mpsc::channel()
}

/// Give `data` the private ACL the Windows control store requires of its root.
#[cfg(windows)]
fn restrict_to_current_user(data: &std::path::Path) {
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
    let granted = std::process::Command::new("icacls")
        .arg(data)
        .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")])
        .output()
        .expect("icacls");
    assert!(granted.status.success(), "icacls fixture failed");
}

/// Assert that no serialized response names the data root, a journal file, or
/// the server token.
pub fn assert_no_leaks(fixture: &Fixture, responses: &[String]) {
    let data = fixture.data.to_string_lossy().into_owned();
    // The JSON form of the same path, with its backslashes escaped.
    let escaped = serde_json::to_string(&data).expect("escape path");
    let escaped = escaped.trim_matches('"').to_owned();
    for response in responses {
        assert!(!response.contains(&data), "data root in {response}");
        assert!(
            !response.contains(&escaped),
            "escaped data root in {response}"
        );
        assert!(
            !response.contains(".jsonl"),
            "journal file name in {response}"
        );
        assert!(!response.contains(SECRET), "token in {response}");
    }
}
