//! The operator's terminal (ADR-0124) against real shells: PowerShell through
//! ConPTY on Windows, `$SHELL`, `bash` or `sh` through a pseudoterminal on
//! Linux. Each test starts a real shell in a registered workspace folder.
//!
//! The Unix commands these tests type are Bourne syntax, so they need `$SHELL`
//! to name a Bourne-compatible shell, as it does on the CI runners.
//!
//! A Windows pseudoconsole created the way `portable-pty` creates it asks its
//! host for the cursor position at startup and waits for the answer, so the
//! host here answers that query as the webview's emulator does. Timeouts are
//! long on purpose: a loaded host starts a shell slowly, and a slow start is
//! not a failure.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use omgcode_app::create_session;
use omgcode_app::desktop::{
    Confirmation, DesktopService, FolderPurpose, MAX_TERMINALS, SettingsPrompt, TERMINAL_MAX_COLS,
    TERMINAL_MAX_INPUT_BYTES, TERMINAL_MAX_OUTSTANDING_BYTES, TERMINAL_MAX_ROWS,
    TerminalAckRequest, TerminalCloseRequest, TerminalEvent, TerminalInputRequest,
    TerminalOpenRequest, TerminalOpened, TerminalResizeRequest,
};
use serde_json::json;
use uuid::Uuid;

mod common;
use common::{Fixture, text_only, wire};

const NO_ENDPOINT: &str = "http://127.0.0.1:1/v1";
/// How long to wait for a shell to start, print, or end.
const LIMIT: Duration = Duration::from_secs(90);
/// The cursor-position query a pseudoconsole sends its host at startup.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// A native dialog that answers every confirmation the same way and keeps what
/// it was asked.
struct Prompt {
    confirm: bool,
    asked: Mutex<Vec<String>>,
    /// Runs while the dialog is open, before it answers: what happens to the
    /// machine while the operator decides.
    during: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Prompt {
    fn new(confirm: bool) -> Self {
        Self {
            confirm,
            asked: Mutex::new(Vec::new()),
            during: None,
        }
    }

    /// A dialog that the operator confirms, after `during` has happened.
    fn confirming_after(during: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            during: Some(Box::new(during)),
            ..Self::new(true)
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("asked").clone()
    }
}

impl SettingsPrompt for Prompt {
    fn pick_folder(
        &self,
        _purpose: FolderPurpose,
        _start: Option<&std::path::Path>,
    ) -> Option<std::path::PathBuf> {
        None
    }

    fn confirm(&self, confirmation: &Confirmation) -> bool {
        self.asked
            .lock()
            .expect("asked")
            .push(confirmation.message.clone());
        if let Some(during) = &self.during {
            during();
        }
        self.confirm
    }
}

/// One open terminal as a test sees it: its events and what it has printed.
struct Open {
    opened: TerminalOpened,
    events: Receiver<TerminalEvent>,
    seen: Vec<u8>,
    answered_cursor: bool,
    /// Whether to acknowledge each output event, as the screen does once it has
    /// parsed it. A test turns it off to see what the terminal does without one.
    ack: bool,
    exit: Option<Option<u32>>,
}

impl Open {
    /// Handle one event: collect output, answer the cursor query once, note the exit.
    fn take(&mut self, service: &DesktopService, event: TerminalEvent) {
        match event {
            TerminalEvent::Output { data, .. } => {
                let bytes = STANDARD.decode(data).expect("the output is base64");
                if self.ack {
                    self.acknowledge(service, bytes.len());
                }
                self.seen.extend(bytes);
                if !self.answered_cursor
                    && self
                        .seen
                        .windows(CURSOR_QUERY.len())
                        .any(|window| window == CURSOR_QUERY)
                {
                    self.answered_cursor = true;
                    // A terminal closed meanwhile needs no answer, so a refusal
                    // is the expected result there and is not a failure.
                    let _ = service.terminal_input(TerminalInputRequest {
                        terminal_id: self.opened.terminal_id,
                        data: "\x1b[1;1R".to_owned(),
                    });
                }
            }
            TerminalEvent::Exited { code, .. } => self.exit = Some(code),
        }
    }

    fn acknowledge(&self, service: &DesktopService, bytes: usize) {
        // A terminal that ended or closed needs no acknowledgement, and a
        // refusal there is not a failure.
        let _ = service.terminal_ack(TerminalAckRequest {
            terminal_id: self.opened.terminal_id,
            bytes: u32::try_from(bytes).expect("a count that fits"),
        });
    }

    fn type_text(&self, service: &DesktopService, data: &str) {
        service
            .terminal_input(TerminalInputRequest {
                terminal_id: self.opened.terminal_id,
                data: data.to_owned(),
            })
            .expect("input is accepted");
    }

    /// Read events until the output holds `needle`. `false` on the deadline or
    /// when the shell ended first.
    fn wait_for_text(&mut self, service: &DesktopService, needle: &str) -> bool {
        let deadline = Instant::now() + LIMIT;
        while Instant::now() < deadline {
            if String::from_utf8_lossy(&self.seen).contains(needle) {
                return true;
            }
            if self.exit.is_some() {
                return false;
            }
            if let Ok(event) = self.events.recv_timeout(Duration::from_millis(200)) {
                self.take(service, event);
            }
        }
        String::from_utf8_lossy(&self.seen).contains(needle)
    }

    /// Read events until the shell's exit arrives. `None` on the deadline.
    fn wait_for_exit(&mut self, service: &DesktopService) -> Option<Option<u32>> {
        let deadline = Instant::now() + LIMIT;
        while Instant::now() < deadline {
            if self.exit.is_some() {
                return self.exit;
            }
            if let Ok(event) = self.events.recv_timeout(Duration::from_millis(200)) {
                self.take(service, event);
            }
        }
        self.exit
    }

    fn transcript(&self) -> String {
        String::from_utf8_lossy(&self.seen).into_owned()
    }
}

/// A service with one registered workspace and a session in it.
struct Setup {
    _fixture: Fixture,
    service: DesktopService,
    session: Uuid,
    folder_name: String,
    /// The registered workspace folder, where the shell starts.
    folder: PathBuf,
}

/// Starting a shell forks. Until the child executes its program it holds a copy
/// of every descriptor the process has open, and a copy keeps a file lock held
/// after its owner closed the file. A test building its fixture then found the
/// settings store it had just closed still locked: `control store: Busy`, seen
/// on a CI runner when another test started its shell at that moment. So no
/// test builds a fixture while another starts a shell.
static FORK_GATE: Mutex<()> = Mutex::new(());

fn fork_gate() -> std::sync::MutexGuard<'static, ()> {
    FORK_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn setup() -> Setup {
    let _no_shell_starts = fork_gate();
    let fixture = Fixture::new();
    let workspace = fixture.workspace("terminal-ws", text_only());
    let journal = create_session(&fixture.data, &workspace.path, "terminal").expect("session");
    let session = journal.snapshot().session_id;
    drop(journal);
    let service = fixture.service(NO_ENDPOINT);
    Setup {
        folder_name: workspace
            .path
            .file_name()
            .expect("workspace folder name")
            .to_string_lossy()
            .into_owned(),
        folder: workspace.path,
        _fixture: fixture,
        service,
        session,
    }
}

fn open(setup: &Setup, prompt: &Prompt) -> Result<Open, omgcode_app::desktop::DesktopError> {
    let (sender, events) = mpsc::channel();
    // The gate is held through the confirmation as well: the start is one call.
    let no_fixture_builds = fork_gate();
    let opened = setup.service.terminal_open(
        TerminalOpenRequest {
            session_id: setup.session,
            cols: 120,
            rows: 30,
        },
        prompt,
        Box::new(move |event| sender.send(event.clone()).is_ok()),
    );
    drop(no_fixture_builds);
    let opened = opened?;
    Ok(Open {
        opened,
        events,
        seen: Vec::new(),
        answered_cursor: false,
        ack: true,
        exit: None,
    })
}

/// The shell command that prints `LEAF=<folder name>=END` only when evaluated:
/// its echo holds the command text, which does not contain that string.
fn print_folder_name() -> String {
    if cfg!(windows) {
        "Write-Output (\"LEAF=\" + (Split-Path -Leaf (Get-Location)) + \"=END\")\r".to_owned()
    } else {
        "printf 'LEAF=%s=END\\n' \"$(basename \"$PWD\")\"\n".to_owned()
    }
}

fn exit_with_seven() -> &'static str {
    if cfg!(windows) {
        "exit 7\r"
    } else {
        "exit 7\n"
    }
}

#[test]
fn the_shell_starts_in_the_workspace_folder_after_a_confirmation_that_names_it() {
    let setup = setup();
    let prompt = Prompt::new(true);
    let mut terminal = open(&setup, &prompt).expect("a terminal");

    let asked = prompt.asked();
    assert_eq!(asked.len(), 1, "one confirmation per terminal");
    assert!(
        asked[0].contains(&terminal.opened.shell) && asked[0].contains(&terminal.opened.folder),
        "{}",
        asked[0]
    );
    assert!(asked[0].contains("outside the sandbox"), "{}", asked[0]);
    assert!(terminal.opened.folder.contains(&setup.folder_name));
    if cfg!(windows) {
        assert!(
            terminal
                .opened
                .shell
                .to_lowercase()
                .ends_with("powershell.exe"),
            "{}",
            terminal.opened.shell
        );
        assert!(!terminal.opened.folder.starts_with(r"\\?\"));
    }

    // A first byte of output means the shell is up; then ask it where it is.
    let started = Instant::now();
    while terminal.seen.is_empty() {
        assert!(started.elapsed() < LIMIT, "the shell printed nothing");
        let event = terminal
            .events
            .recv_timeout(LIMIT)
            .expect("the shell prints something");
        terminal.take(&setup.service, event);
    }
    terminal.type_text(&setup.service, &print_folder_name());
    let expected = format!("LEAF={}=END", setup.folder_name);
    assert!(
        terminal.wait_for_text(&setup.service, &expected),
        "the shell evaluated the command in the workspace folder; it printed:\n{}",
        terminal.transcript()
    );

    // The shell's own exit status comes back as the terminal's last event.
    terminal.type_text(&setup.service, exit_with_seven());
    assert_eq!(terminal.wait_for_exit(&setup.service), Some(Some(7)));
    setup
        .service
        .terminal_close(TerminalCloseRequest {
            terminal_id: terminal.opened.terminal_id,
        })
        .expect("close");
}

#[test]
fn closing_ends_a_running_shell_and_is_safe_twice() {
    let setup = setup();
    let prompt = Prompt::new(true);
    let mut terminal = open(&setup, &prompt).expect("a terminal");
    let id = terminal.opened.terminal_id;

    setup
        .service
        .terminal_close(TerminalCloseRequest { terminal_id: id })
        .expect("close");
    // The close hung the terminal up: its last event arrives, and it takes no more input.
    assert!(
        terminal.wait_for_exit(&setup.service).is_some(),
        "the closed terminal reports its end; it printed:\n{}",
        terminal.transcript()
    );
    let refused = setup
        .service
        .terminal_input(TerminalInputRequest {
            terminal_id: id,
            data: "echo late\r".to_owned(),
        })
        .expect_err("a closed terminal takes no input");
    assert_eq!(refused.code(), "not_found");
    setup
        .service
        .terminal_close(TerminalCloseRequest { terminal_id: id })
        .expect("closing a closed terminal is not an error");
}

#[test]
fn a_declined_confirmation_starts_nothing() {
    let setup = setup();
    let prompt = Prompt::new(false);
    let error = open(&setup, &prompt).err().expect("the operator said no");
    assert_eq!(error.code(), "cancelled");
    assert_eq!(prompt.asked().len(), 1, "the operator was asked once");
}

#[test]
fn an_unknown_session_is_refused_before_anything_is_asked() {
    let setup = setup();
    let prompt = Prompt::new(true);
    let (sender, _events) = mpsc::channel::<TerminalEvent>();
    let error = setup
        .service
        .terminal_open(
            TerminalOpenRequest {
                session_id: Uuid::new_v4(),
                cols: 80,
                rows: 24,
            },
            &prompt,
            Box::new(move |event| sender.send(event.clone()).is_ok()),
        )
        .expect_err("no such session");
    assert!(
        ["not_found", "unknown_workspace"].contains(&error.code()),
        "{}",
        error.code()
    );
    assert!(prompt.asked().is_empty(), "nothing was asked");
}

#[test]
fn sizes_and_input_are_bounded_before_any_shell_is_involved() {
    let setup = setup();
    let prompt = Prompt::new(true);
    for (cols, rows) in [
        (0, 24),
        (80, 0),
        (TERMINAL_MAX_COLS + 1, 24),
        (80, TERMINAL_MAX_ROWS + 1),
    ] {
        let (sender, _events) = mpsc::channel::<TerminalEvent>();
        let error = setup
            .service
            .terminal_open(
                TerminalOpenRequest {
                    session_id: setup.session,
                    cols,
                    rows,
                },
                &prompt,
                Box::new(move |event| sender.send(event.clone()).is_ok()),
            )
            .expect_err("a size out of range");
        assert_eq!(error.code(), "invalid_request", "{cols}x{rows}");
    }
    assert!(prompt.asked().is_empty(), "no size reached the dialog");

    let unknown = Uuid::new_v4();
    let too_much = setup
        .service
        .terminal_input(TerminalInputRequest {
            terminal_id: unknown,
            data: "x".repeat(TERMINAL_MAX_INPUT_BYTES + 1),
        })
        .expect_err("too much input");
    assert_eq!(too_much.code(), "invalid_request");
    let nobody = setup
        .service
        .terminal_input(TerminalInputRequest {
            terminal_id: unknown,
            data: "x".to_owned(),
        })
        .expect_err("no such terminal");
    assert_eq!(nobody.code(), "not_found");
    let resize = setup
        .service
        .terminal_resize(TerminalResizeRequest {
            terminal_id: unknown,
            cols: 80,
            rows: 24,
        })
        .expect_err("no such terminal");
    assert_eq!(resize.code(), "not_found");
    let bad_resize = setup
        .service
        .terminal_resize(TerminalResizeRequest {
            terminal_id: unknown,
            cols: 0,
            rows: 24,
        })
        .expect_err("a size out of range");
    assert_eq!(bad_resize.code(), "invalid_request");
}

#[test]
fn a_fifth_terminal_is_refused_and_shutdown_closes_the_others() {
    let setup = setup();
    let prompt = Prompt::new(true);
    let mut terminals: Vec<Open> = (0..MAX_TERMINALS)
        .map(|_| open(&setup, &prompt).expect("a terminal within the limit"))
        .collect();
    let error = open(&setup, &prompt).err().expect("one terminal too many");
    assert_eq!(error.code(), "invalid_request");
    assert!(error.message().contains("Close one"), "{}", error.message());

    // Shutdown hangs every terminal up, so each reports its end.
    let asked = prompt.asked().len();
    let report = setup.service.shutdown(Duration::from_secs(5));
    assert_eq!(report.still_running, 0);
    for terminal in &mut terminals {
        assert!(
            terminal.wait_for_exit(&setup.service).is_some(),
            "a terminal ended by shutdown reports it"
        );
    }
    // And a closed service starts nothing more, and does not even ask.
    let after = open(&setup, &prompt)
        .err()
        .expect("no terminal after shutdown");
    assert_eq!(after.code(), "invalid_request");
    assert!(after.message().contains("closing"), "{}", after.message());
    assert_eq!(prompt.asked().len(), asked, "nothing was asked");
}

/// The requests are strict about their keys, as every command is.
#[test]
fn requests_refuse_unknown_fields() {
    let bad = wire_error::<TerminalOpenRequest>(json!({
        "session_id": Uuid::nil(), "cols": 80, "rows": 24, "program": "cmd.exe"
    }));
    assert!(bad, "a program cannot be named");
    assert!(wire_error::<TerminalInputRequest>(json!({
        "terminal_id": Uuid::nil(), "data": "x", "echo": true
    })));
    assert!(wire_error::<TerminalCloseRequest>(json!({
        "terminal_id": Uuid::nil(), "force": true
    })));
    // And the accepted shapes parse.
    let _: TerminalOpenRequest = wire(json!({"session_id": Uuid::nil(), "cols": 80, "rows": 24}));
}

fn wire_error<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> bool {
    serde_json::from_value::<T>(value).is_err()
}

/// A command that prints about 2.5 MB, far above what a terminal may leave
/// unacknowledged, and then a marker its own echo does not contain.
fn flood_command() -> String {
    if cfg!(windows) {
        "Write-Output (('x' * 100) * 25000); Write-Output ('FLOOD_DONE_' + (1+1))\r".to_owned()
    } else {
        "head -c 2500000 /dev/zero | tr '\\0' x; echo; echo \"FLOOD_DONE_$((1+1))\"\n".to_owned()
    }
}

#[test]
fn output_the_screen_has_not_acknowledged_is_bounded_and_resumes_when_it_is() {
    let setup = setup();
    let prompt = Prompt::new(true);
    let mut terminal = open(&setup, &prompt).expect("a terminal");
    terminal.ack = false;

    let started = Instant::now();
    while terminal.seen.is_empty() {
        assert!(started.elapsed() < LIMIT, "the shell printed nothing");
        if let Ok(event) = terminal.events.recv_timeout(Duration::from_millis(200)) {
            terminal.take(&setup.service, event);
        }
    }
    terminal.type_text(&setup.service, &flood_command());

    // The flood is under way once half the bound has arrived. That is data, so
    // a shell that is slow to start printing delays this and fails nothing.
    while terminal.seen.len() < TERMINAL_MAX_OUTSTANDING_BYTES / 2 {
        assert!(
            started.elapsed() < LIMIT,
            "the flood never got half way to the bound: {} bytes",
            terminal.seen.len()
        );
        if let Ok(event) = terminal.events.recv_timeout(Duration::from_millis(200)) {
            terminal.take(&setup.service, event);
        }
    }
    // Without an acknowledgement the terminal stops sending at its bound, and so
    // stops reading the shell, whose pipe then fills. Read until it goes quiet.
    // The quiet is looked for only from here, so it can show that the output
    // stopped, and the size below says where.
    let mut quiet_since = Instant::now();
    while quiet_since.elapsed() < Duration::from_secs(2) {
        assert!(started.elapsed() < LIMIT, "the output never went quiet");
        if let Ok(event) = terminal.events.recv_timeout(Duration::from_millis(200)) {
            terminal.take(&setup.service, event);
            quiet_since = Instant::now();
        }
    }
    let unacknowledged = terminal.seen.len();
    assert!(
        unacknowledged <= TERMINAL_MAX_OUTSTANDING_BYTES,
        "{unacknowledged} bytes arrived with none acknowledged"
    );
    assert!(
        !terminal.transcript().contains("FLOOD_DONE_2"),
        "the whole flood arrived without a single acknowledgement"
    );

    // The screen catches up: acknowledge what it parsed, and the rest comes.
    terminal.ack = true;
    terminal.acknowledge(&setup.service, unacknowledged);
    assert!(
        terminal.wait_for_text(&setup.service, "FLOOD_DONE_2"),
        "the shell resumed after the acknowledgement"
    );
    setup.service.shutdown(Duration::from_secs(5));
}

/// What the shell prints, in the command below, when its subscriber is to go.
const GONE_MARKER: &str = "GONE_MARKER_2";

/// A command that writes the shell's own process identifier to `shell.pid` in its
/// folder, then appends to `heartbeat.txt` every tenth of a second, and prints
/// [`GONE_MARKER`] on its fifth round, which its own echo does not contain. The
/// loop runs in the shell itself, so it goes on until the shell is ended.
fn heartbeat_command() -> String {
    if cfg!(windows) {
        "Set-Content -Path shell.pid -Value $PID; $i = 0; while ($true) { Add-Content -Path heartbeat.txt -Value x; $i++; if ($i -eq 5) { Write-Output ('GONE_MARKER_' + (1+1)) }; Start-Sleep -Milliseconds 100 }\r".to_owned()
    } else {
        "echo $$ > shell.pid; i=0; while :; do echo x >> heartbeat.txt; i=$((i+1)); if [ \"$i\" -eq 5 ]; then echo \"GONE_MARKER_$((1+1))\"; fi; sleep 0.1; done\n".to_owned()
    }
}

/// Whether a process with this identifier exists, asked of the system and not of
/// the terminal. On Unix a process that has ended but is not yet reaped still
/// counts, and the terminal reaps its shell. Only the system saying there is no
/// such process counts as its absence: a probe that fails for another reason
/// fails the test, since it would otherwise pass while the shell still runs.
fn process_exists(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .expect("a process identifier");
        match rustix::process::test_kill_process(pid) {
            Ok(()) => true,
            Err(rustix::io::Errno::SRCH) => false,
            // `EPERM` is a process that exists and is not ours to signal.
            Err(rustix::io::Errno::PERM) => true,
            Err(other) => panic!("could not tell whether process {pid:?} exists: {other}"),
        }
    }
    #[cfg(windows)]
    {
        // `tasklist` prints a row with the identifier for a process that exists
        // and a sentence without one for a process that does not.
        let listing = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .expect("tasklist runs");
        assert!(
            listing.status.success(),
            "tasklist failed, so it cannot say whether process {pid} exists: {:?}",
            listing.status
        );
        let wanted = pid.to_string();
        String::from_utf8_lossy(&listing.stdout)
            .split_whitespace()
            .any(|word| word == wanted)
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn a_subscriber_that_goes_away_ends_its_shell_and_frees_its_place() {
    let setup = setup();
    let prompt = Prompt::new(true);
    // The first terminal's webview is there at first, answers the shell's startup
    // query, and goes away when the shell prints the marker: from then on its
    // subscriber takes nothing. The marker is something only the command prints,
    // so nothing else can make the webview go, and nothing is typed after it.
    let heard = Arc::new(Mutex::new(Vec::<u8>::new()));
    let (sender, events) = mpsc::channel();
    let sink_heard = Arc::clone(&heard);
    let no_fixture_builds = fork_gate();
    let opened = setup
        .service
        .terminal_open(
            TerminalOpenRequest {
                session_id: setup.session,
                cols: 80,
                rows: 24,
            },
            &prompt,
            Box::new(move |event| {
                if let TerminalEvent::Output { data, .. } = event {
                    let mut all = sink_heard.lock().expect("heard");
                    all.extend(STANDARD.decode(data).expect("the output is base64"));
                    if contains(&all, GONE_MARKER.as_bytes()) {
                        return false;
                    }
                }
                sender.send(event.clone()).is_ok()
            }),
        )
        .expect("a terminal");
    drop(no_fixture_builds);
    let mut first = Open {
        opened,
        events,
        seen: Vec::new(),
        answered_cursor: false,
        ack: true,
        exit: None,
    };
    let reached_a_prompt = |seen: &[u8]| {
        let text = String::from_utf8_lossy(seen);
        text.contains("PS ") || text.contains('$') || text.contains('#')
    };
    let started = Instant::now();
    while !reached_a_prompt(&first.seen) {
        assert!(
            started.elapsed() < LIMIT,
            "the shell never reached a prompt"
        );
        if let Ok(event) = first.events.recv_timeout(Duration::from_millis(200)) {
            first.take(&setup.service, event);
        }
    }
    first.type_text(&setup.service, &heartbeat_command());
    // Read until the shell has printed the marker. The subscriber refuses that
    // output, which is the webview going away.
    let started = Instant::now();
    while !contains(&heard.lock().expect("heard"), GONE_MARKER.as_bytes()) {
        assert!(
            started.elapsed() < LIMIT,
            "the shell never printed its marker"
        );
        if let Ok(event) = first.events.recv_timeout(Duration::from_millis(200)) {
            first.take(&setup.service, event);
        }
    }
    // Three more fill the other places. A fifth is refused only while the first
    // still holds its place, so its being served shows that the first gave it up.
    let _others: Vec<Open> = (0..MAX_TERMINALS - 1)
        .map(|_| open(&setup, &prompt).expect("a terminal within the limit"))
        .collect();
    let started = Instant::now();
    loop {
        match open(&setup, &prompt) {
            Ok(_) => break,
            Err(error) => {
                assert_eq!(error.code(), "invalid_request", "{}", error.message());
                assert!(
                    started.elapsed() < LIMIT,
                    "the first terminal never gave up its place"
                );
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    // A place can be given up while its shell still lives, so the shell itself is
    // looked for: the process identifier it wrote down first must name nothing.
    // That asks the system, and does not depend on the slot, on the subscriber,
    // or on how long a file has been still.
    let heartbeat = setup.folder.join("heartbeat.txt");
    assert!(
        std::fs::metadata(&heartbeat).is_ok_and(|meta| meta.len() > 0),
        "the loop ran before the subscriber went away"
    );
    let pid: u32 = std::fs::read_to_string(setup.folder.join("shell.pid"))
        .expect("the shell wrote its identifier down")
        .trim()
        .parse()
        .expect("an identifier");
    let started = Instant::now();
    while process_exists(pid) {
        assert!(
            started.elapsed() < LIMIT,
            "the shell {pid} outlived its subscriber"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    setup.service.shutdown(Duration::from_secs(5));
}

/// The folder is read before the dialog and the operator may take as long as they
/// like to answer, so a folder that is gone by then must not start a shell that
/// would quietly land in the home folder.
#[test]
fn a_folder_that_goes_away_during_the_dialog_starts_nothing() {
    let setup = setup();
    let folder = setup.folder.clone();
    let prompt = Prompt::confirming_after(move || {
        std::fs::remove_dir_all(&folder).expect("the folder goes while the dialog is open");
    });
    let error = open(&setup, &prompt)
        .err()
        .expect("no shell starts in a folder that is gone");
    assert_ne!(error.code(), "cancelled", "the operator did confirm");
    assert_eq!(prompt.asked().len(), 1, "the operator was asked once");
}

#[test]
fn the_acknowledgement_request_is_strict_and_an_unknown_terminal_is_not_an_error() {
    let setup = setup();
    assert!(wire_error::<TerminalAckRequest>(json!({
        "terminal_id": Uuid::nil(), "bytes": 1, "extra": true
    })));
    assert!(wire_error::<TerminalAckRequest>(json!({
        "terminal_id": Uuid::nil(), "bytes": -1
    })));
    setup
        .service
        .terminal_ack(TerminalAckRequest {
            terminal_id: Uuid::new_v4(),
            bytes: 10,
        })
        .expect("an unknown terminal is not an error");
}

/// A `conpty.dll` that someone placed where Windows looks by default must not
/// run when a terminal starts (ADR-0180, DASA-1.5.2).
///
/// Each case starts a copy of this test program in its own process, because
/// the library is looked for once per process and the search limit cannot be
/// undone.
#[cfg(windows)]
mod planted_library {
    use std::ffi::OsString;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::{DesktopService, LIMIT, Prompt, open, print_folder_name, setup};

    /// Which way the child process opens a pseudoconsole.
    const MODE: &str = "OMGCODE_TEST_PLANTED_MODE";
    /// The folder where the planted library names each process that loads it.
    const MARKERS: &str = "OMGCODE_TEST_PLANTED_MARKERS";

    /// A library that leaves a file named for the process that loads it. It
    /// exports no pseudoconsole function: loading it is already the attack.
    const PLANT: &str = r#"
        #[unsafe(no_mangle)]
        pub extern "system" fn DllMain(_: *mut u8, reason: u32, _: *mut u8) -> i32 {
            const PROCESS_ATTACH: u32 = 1;
            if reason == PROCESS_ATTACH {
                if let Some(folder) = std::env::var_os("OMGCODE_TEST_PLANTED_MARKERS") {
                    let name = std::process::id().to_string();
                    let _ = std::fs::write(std::path::Path::new(&folder).join(name), b"");
                }
            }
            1
        }
    "#;

    fn build_plant(folder: &Path) -> std::path::PathBuf {
        let source = folder.join("plant.rs");
        let library = folder.join("plant.dll");
        std::fs::write(&source, PLANT).expect("write the library's source");
        let built = Command::new("rustc")
            .args(["--edition", "2024", "--crate-type", "cdylib", "-o"])
            .arg(&library)
            .arg(&source)
            .output()
            .expect("run rustc");
        assert!(
            built.status.success(),
            "rustc: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        library
    }

    /// Run this program's `child` test in `mode` with the library in `place`,
    /// and report whether that process loaded it.
    fn child_loads_plant(plant: &Path, place: &str, mode: &str) -> bool {
        let root = tempfile::tempdir().expect("a temporary folder");
        let folder = |name: &str| {
            let path = root.path().join(name);
            std::fs::create_dir(&path).expect("create a folder");
            path
        };
        let (program, current, listed, markers) = (
            folder("program"),
            folder("current"),
            folder("path"),
            folder("markers"),
        );
        let executable = program.join("terminal-test.exe");
        std::fs::copy(std::env::current_exe().expect("this program"), &executable)
            .expect("copy this program");
        let target = root.path().join(place).join("conpty.dll");
        std::fs::copy(plant, target).expect("plant the library");

        let mut search = OsString::from(&listed);
        if let Some(path) = std::env::var_os("PATH") {
            search.push(";");
            search.push(path);
        }
        let mut child = Command::new(&executable)
            .args([
                "--exact",
                "planted_library::child",
                "--ignored",
                "--nocapture",
            ])
            .current_dir(&current)
            .env("PATH", search)
            .env(MODE, mode)
            .env(MARKERS, &markers)
            .stdin(Stdio::null())
            .spawn()
            .expect("start the child");
        let marker = markers.join(child.id().to_string());
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().expect("ask for the child") {
                break status;
            }
            if started.elapsed() > LIMIT * 2 {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the child did not end: {place}, {mode}");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(status.success(), "the child failed: {place}, {mode}");
        marker.exists()
    }

    /// Ends every shell when dropped, a failed assertion included, so that none
    /// outlives the child or holds its workspace folder.
    struct EndTerminals<'a>(&'a DesktopService);

    impl Drop for EndTerminals<'_> {
        fn drop(&mut self) {
            self.0.shutdown(Duration::from_secs(5));
        }
    }

    /// The child process of the test below. It does nothing on its own.
    #[test]
    #[ignore = "started by a_planted_conpty_library_is_not_loaded"]
    fn child() {
        match std::env::var(MODE).as_deref() {
            Ok("terminal") => {
                let setup = setup();
                let _ended = EndTerminals(&setup.service);
                let mut terminal = open(&setup, &Prompt::new(true)).expect("a terminal");
                terminal.type_text(&setup.service, &print_folder_name());
                let printed = format!("LEAF={}=END", setup.folder_name);
                assert!(
                    terminal.wait_for_text(&setup.service, &printed),
                    "the shell works; it printed:\n{}",
                    terminal.transcript()
                );
            }
            Ok("unprotected") => {
                let pair = portable_pty::native_pty_system()
                    .openpty(portable_pty::PtySize::default())
                    .expect("a pseudoconsole");
                // Closing a pseudoconsole that nobody reads can block.
                std::mem::forget(pair);
            }
            _ => {}
        }
    }

    #[test]
    fn a_planted_conpty_library_is_not_loaded() {
        let build = tempfile::tempdir().expect("a temporary folder");
        let plant = build_plant(build.path());
        for place in ["program", "current", "path"] {
            assert!(
                child_loads_plant(&plant, place, "unprotected"),
                "without the limit the library in `{place}` loads, or this test shows nothing"
            );
            assert!(
                !child_loads_plant(&plant, place, "terminal"),
                "a terminal loaded the library planted in `{place}`"
            );
        }
    }
}
