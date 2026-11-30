//! The operator's terminal (ADR-0124) against real shells: PowerShell through
//! ConPTY on Windows, `$SHELL`, `bash` or `sh` through a pseudoterminal on
//! Linux. Each test starts a real shell in a registered workspace folder.
//!
//! A Windows pseudoconsole created the way `portable-pty` creates it asks its
//! host for the cursor position at startup and waits for the answer, so the
//! host here answers that query as the webview's emulator does. Timeouts are
//! long on purpose: a loaded host starts a shell slowly, and a slow start is
//! not a failure.

use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use omgcode_app::create_session;
use omgcode_app::desktop::{
    Confirmation, DesktopService, FolderPurpose, MAX_TERMINALS, SettingsPrompt, TERMINAL_MAX_COLS,
    TERMINAL_MAX_INPUT_BYTES, TERMINAL_MAX_ROWS, TerminalCloseRequest, TerminalEvent,
    TerminalInputRequest, TerminalOpenRequest, TerminalOpened, TerminalResizeRequest,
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
}

impl Prompt {
    fn new(confirm: bool) -> Self {
        Self {
            confirm,
            asked: Mutex::new(Vec::new()),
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
        self.confirm
    }
}

/// One open terminal as a test sees it: its events and what it has printed.
struct Open {
    opened: TerminalOpened,
    events: Receiver<TerminalEvent>,
    seen: Vec<u8>,
    answered_cursor: bool,
    exit: Option<Option<u32>>,
}

impl Open {
    /// Handle one event: collect output, answer the cursor query once, note the exit.
    fn take(&mut self, service: &DesktopService, event: TerminalEvent) {
        match event {
            TerminalEvent::Output { data, .. } => {
                self.seen
                    .extend(STANDARD.decode(data).expect("the output is base64"));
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
}

fn setup() -> Setup {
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
        _fixture: fixture,
        service,
        session,
    }
}

fn open(setup: &Setup, prompt: &Prompt) -> Result<Open, omgcode_app::desktop::DesktopError> {
    let (sender, events) = mpsc::channel();
    let opened = setup.service.terminal_open(
        TerminalOpenRequest {
            session_id: setup.session,
            cols: 120,
            rows: 30,
        },
        prompt,
        Box::new(move |event| sender.send(event.clone()).is_ok()),
    )?;
    Ok(Open {
        opened,
        events,
        seen: Vec::new(),
        answered_cursor: false,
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
    let report = setup.service.shutdown(Duration::from_secs(5));
    assert_eq!(report.still_running, 0);
    for terminal in &mut terminals {
        assert!(
            terminal.wait_for_exit(&setup.service).is_some(),
            "a terminal ended by shutdown reports it"
        );
    }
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
