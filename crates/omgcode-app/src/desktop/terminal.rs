//! The operator's terminal for the `main` window (ADR-0124).
//!
//! A terminal is the operator's own shell in a pseudoterminal, started in the
//! open session's registered workspace folder: PowerShell on Windows, and the
//! operator's `$SHELL` (else `bash`, else `sh`) on Linux. It is not a model
//! feature and not a sandbox.
//!
//! # Authority
//!
//! - The shell runs **as the operator**, with the operator's environment and
//!   account, and none of the confinement that model commands get. Starting
//!   one therefore needs a native confirmation that names the program and the
//!   folder, shown by Rust outside every webview. The webview supplies a
//!   session identifier and a size, never a program, a folder, an argument,
//!   or an environment variable.
//! - Only the `main` window may call these commands. After the operator has
//!   confirmed one terminal, the `main` webview types into it: script running
//!   in that webview could do the same, which is the trade every embedded
//!   terminal makes. The confirmation guards starting a shell, not typing.
//! - No model tool reaches a terminal, and its output is never written to a
//!   journal, put in a model's context, or logged. It is untrusted display
//!   text, rendered by the webview as inert text.
//!
//! # Process and cleanup
//!
//! Each terminal has four threads, all owned by it and joined (within a bound)
//! when it closes: one reads the pseudoterminal into a **bounded** queue, one
//! sends that output to the subscriber at no more than [`SEND_BUDGET_BYTES`]
//! per [`SEND_WINDOW`], one writes the operator's input, and one waits for the
//! shell to exit. A full output queue stops the reader, the pseudoterminal
//! fills, and the program blocks: a program that prints without end cannot
//! exhaust memory here or flood the webview.
//!
//! Closing hangs up first, as closing a terminal window does: the master side
//! is dropped, which sends SIGHUP to the foreground group on Unix and closes
//! the pseudoconsole on Windows. A shell still alive after [`CLOSE_GRACE`] is
//! killed, and on Unix its whole process group with it. A program that
//! detaches from the terminal or ignores the hang-up may keep running; that is
//! the behaviour of every terminal, and unlike a confined `run` it is not
//! supervised to the end of its descendants. Application shutdown closes every
//! terminal the same way.
//!
//! Output is delivered as base64, so a UTF-8 sequence split between reads
//! survives the interface and the webview's emulator decodes the stream.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use omgcode_core::turn::display_safe_line;
use omgcode_core::workspace_entries::workspace_folder;
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::error::DesktopError;
use super::settings_changes::{Confirmation, SettingsPrompt};
use super::wire::SessionRequest;
use super::{DesktopService, Inner};

/// Most terminals open at once, across every session.
pub const MAX_TERMINALS: usize = 4;
/// Most bytes of input one `terminal_input` call carries.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;
/// Smallest and largest terminal width, in columns.
pub const MIN_COLS: u16 = 2;
/// See [`MIN_COLS`].
pub const MAX_COLS: u16 = 500;
/// Smallest and largest terminal height, in rows.
pub const MIN_ROWS: u16 = 1;
/// See [`MIN_ROWS`].
pub const MAX_ROWS: u16 = 200;
/// How long a closing terminal gets to end after the hang-up.
pub const CLOSE_GRACE: Duration = Duration::from_secs(1);
/// The most output sent to the subscriber in one [`SEND_WINDOW`].
pub const SEND_BUDGET_BYTES: usize = 256 * 1024;
/// The window [`SEND_BUDGET_BYTES`] is counted in.
pub const SEND_WINDOW: Duration = Duration::from_millis(100);

/// Bytes read from the pseudoterminal at once.
const READ_CHUNK: usize = 16 * 1024;
/// Chunks the reader may queue before it waits for the sender.
const OUTPUT_QUEUE: usize = 32;
/// Input writes that may be queued before a call is refused.
const INPUT_QUEUE: usize = 64;
/// Output joined into one batch before it is sent.
const MAX_BATCH_BYTES: usize = 64 * 1024;
/// Output bytes in one event, before base64.
const MAX_EVENT_BYTES: usize = 32 * 1024;
/// How long the sender waits for the shell's exit status after the output
/// ends. The waiter sends it as soon as the shell ends, so this is a bound
/// for a lost status, not a delay.
const EXIT_WAIT: Duration = Duration::from_secs(5);
/// How long a closing terminal waits for each of its threads.
const JOIN_WAIT: Duration = Duration::from_secs(3);
/// The poll interval while waiting for a flag.
const POLL: Duration = Duration::from_millis(10);

/// `terminal_open`. The webview names a session and a size; Rust chooses the
/// program and the folder.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerminalOpenRequest {
    /// The open session, whose recorded, registered workspace is the folder.
    pub session_id: Uuid,
    /// Width in columns, from [`MIN_COLS`] to [`MAX_COLS`].
    pub cols: u16,
    /// Height in rows, from [`MIN_ROWS`] to [`MAX_ROWS`].
    pub rows: u16,
}

/// `terminal_input`: the operator's keystrokes or paste, as text.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerminalInputRequest {
    /// The terminal `terminal_open` returned.
    pub terminal_id: Uuid,
    /// At most [`MAX_INPUT_BYTES`] bytes of UTF-8.
    pub data: String,
}

/// `terminal_resize`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerminalResizeRequest {
    /// The terminal `terminal_open` returned.
    pub terminal_id: Uuid,
    /// Width in columns, from [`MIN_COLS`] to [`MAX_COLS`].
    pub cols: u16,
    /// Height in rows, from [`MIN_ROWS`] to [`MAX_ROWS`].
    pub rows: u16,
}

/// `terminal_close`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerminalCloseRequest {
    /// The terminal `terminal_open` returned. An unknown or already closed
    /// terminal is not an error.
    pub terminal_id: Uuid,
}

/// What `terminal_open` returns once the shell has started.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TerminalOpened {
    /// The terminal's identifier, for the other commands and its events.
    pub terminal_id: Uuid,
    /// The program that was started, as display-safe text.
    pub shell: String,
    /// The folder it was started in, as display-safe text.
    pub folder: String,
}

/// What a running terminal pushes to the webview that opened it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerminalEvent {
    /// Output bytes, base64 encoded. They are untrusted display data.
    Output {
        /// The terminal.
        terminal_id: Uuid,
        /// Standard base64 of at most [`MAX_EVENT_BYTES`] raw bytes.
        data: String,
    },
    /// The shell ended and its output is complete. Sent once, last.
    Exited {
        /// The terminal.
        terminal_id: Uuid,
        /// The shell's exit code, when the system reported one.
        code: Option<u32>,
    },
}

/// Delivers one event to the webview that opened the terminal. Returns `false`
/// when it is gone; the terminal then hangs up. It must not block and must not
/// call back into the service.
pub type TerminalEventSink = Box<dyn Fn(&TerminalEvent) -> bool + Send + Sync>;

/// The program a terminal starts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ShellSpec {
    pub(super) program: PathBuf,
    pub(super) args: Vec<OsString>,
}

/// Choose the shell among candidates, given what the file system says.
///
/// Windows: Windows PowerShell under `%SystemRoot%\System32`, by absolute
/// path, never found through `PATH`. Elsewhere: `$SHELL` when it is an
/// absolute program, else `/bin/bash`, else `/bin/sh`.
pub(super) fn choose_shell(
    windows: bool,
    system_root: Option<&Path>,
    shell_variable: Option<&Path>,
    is_program: &dyn Fn(&Path) -> bool,
) -> Option<ShellSpec> {
    if windows {
        let program = system_root
            .filter(|root| root.is_absolute())?
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        return is_program(&program).then(|| ShellSpec {
            program,
            args: vec![OsString::from("-NoLogo")],
        });
    }
    shell_variable
        .filter(|path| path.is_absolute())
        .into_iter()
        .chain([Path::new("/bin/bash"), Path::new("/bin/sh")])
        .find(|path| is_program(path))
        .map(|path| ShellSpec {
            program: path.to_path_buf(),
            args: Vec::new(),
        })
}

/// Whether `path` is a regular file the operator may run.
fn is_program(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// The shell of this computer, from its own environment.
fn default_shell() -> Option<ShellSpec> {
    let system_root = std::env::var_os("SystemRoot").map(PathBuf::from);
    let shell = std::env::var_os("SHELL").map(PathBuf::from);
    choose_shell(
        cfg!(windows),
        system_root.as_deref(),
        shell.as_deref(),
        &is_program,
    )
}

/// `path` without a Windows `\\?\` prefix when a drive path follows it.
///
/// The recorded workspace path can be a verbatim path, which PowerShell shows
/// as a provider path and many programs mishandle as a working directory.
/// `\\?\UNC\` paths and every other form are left alone, as is a path that is
/// not UTF-8.
fn simplified(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    match text.strip_prefix(r"\\?\") {
        Some(rest) if matches!(rest.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic()) => {
            PathBuf::from(rest)
        }
        _ => path,
    }
}

/// Check a size and build the pseudoterminal's.
fn pty_size(rows: u16, cols: u16) -> Result<PtySize, DesktopError> {
    if !(MIN_COLS..=MAX_COLS).contains(&cols) || !(MIN_ROWS..=MAX_ROWS).contains(&rows) {
        return Err(DesktopError::invalid_request(format!(
            "A terminal is {MIN_COLS} to {MAX_COLS} columns and {MIN_ROWS} to {MAX_ROWS} rows."
        )));
    }
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}

/// The native confirmation for starting `shell` in `folder`. Every word is
/// fixed text or a display-safe path.
fn confirmation(shell: &Path, folder: &Path) -> Confirmation {
    Confirmation {
        title: "Start a terminal",
        message: format!(
            "Start {} in {}?\n\nThe terminal runs as you, outside the sandbox that OMGCode applies to model commands. Whatever you type runs with your account's access to your files and network. The model cannot type into it, and nothing it prints is sent to the model.",
            display_safe_line(&shell.to_string_lossy()),
            display_safe_line(&folder.to_string_lossy()),
        ),
    }
}

/// The failure for a shell that could not start. Fixed text: no native error
/// text, no path.
fn start_failed() -> DesktopError {
    DesktopError::invalid_request("The terminal could not be started.")
}

/// Lock `mutex`. A poisoned lock still holds a whole `Option` or boxed handle,
/// whatever a panicking thread was doing, so it is recovered rather than
/// propagated: every use below checks the value it finds.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// State the terminal's threads and its owner share.
struct Shared {
    /// The master side. `None` after the hang-up, which ends the reader.
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    /// A handle that can end the shell while the waiter blocks on it.
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// The shell's process identifier, which is its group's too. Only Unix
    /// signals the group, so only Unix keeps it.
    #[cfg(unix)]
    process_id: Option<u32>,
    /// The shell has ended (set by the waiter).
    exited: AtomicBool,
    /// The sender has delivered everything it will: the terminal is over.
    finished: AtomicBool,
}

impl Shared {
    /// Drop the master side: SIGHUP to the foreground group on Unix, the
    /// pseudoconsole closed on Windows. Idempotent.
    fn hang_up(&self) {
        drop(lock(&self.master).take());
    }

    /// End a shell that outlived the hang-up. On Unix its whole process group
    /// first, since the shell is its group's leader.
    fn kill(&self) {
        #[cfg(unix)]
        {
            if let Some(group) = self
                .process_id
                .and_then(|id| i32::try_from(id).ok())
                .and_then(rustix::process::Pid::from_raw)
            {
                // A group with no member left is the goal, so a refusal carries
                // nothing to act on; the direct kill below still follows. The
                // result is `Copy`, which `drop` would not consume, so it is
                // discarded by name.
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
        }
        // Likewise: a shell that already ended is the goal.
        drop(lock(&self.killer).kill());
    }
}

/// One running terminal.
struct Terminal {
    shared: Arc<Shared>,
    input: Mutex<Option<SyncSender<Vec<u8>>>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Terminal {
    /// Stop accepting input and hang up. The first half of a close; the
    /// threads then wind down on their own.
    fn begin_close(&self) {
        drop(lock(&self.input).take());
        self.shared.hang_up();
    }

    /// The second half: wait for the shell until `deadline`, kill it if it is
    /// still there, and join the threads for a bounded time.
    fn finish_close(&self, deadline: Instant) {
        while !self.shared.exited.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        if !self.shared.exited.load(Ordering::Acquire) {
            self.shared.kill();
        }
        let handles: Vec<JoinHandle<()>> = lock(&self.threads).drain(..).collect();
        join_bounded(handles, JOIN_WAIT);
    }

    /// Queue operator input for the writer thread.
    fn send_input(&self, bytes: Vec<u8>) -> Result<(), DesktopError> {
        let guard = lock(&self.input);
        let Some(queue) = guard.as_ref() else {
            return Err(DesktopError::not_found("terminal"));
        };
        match queue.try_send(bytes) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(DesktopError::invalid_request(
                "The terminal is not taking input yet. Try again.",
            )),
            Err(TrySendError::Disconnected(_)) => Err(DesktopError::not_found("terminal")),
        }
    }

    fn resize(&self, size: PtySize) -> Result<(), DesktopError> {
        let guard = lock(&self.shared.master);
        let Some(master) = guard.as_ref() else {
            return Err(DesktopError::not_found("terminal"));
        };
        master
            .resize(size)
            .map_err(|_| DesktopError::invalid_request("The terminal could not be resized."))
    }
}

/// Wait until each thread ends or `limit` has passed in all, joining those that
/// ended. A thread still running after that is left to end by itself: a join
/// would block the caller, and dropping its handle detaches it. A thread that
/// panicked has no result to report beyond having ended.
fn join_bounded(handles: Vec<JoinHandle<()>>, limit: Duration) {
    let deadline = Instant::now() + limit;
    for handle in handles {
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        if handle.is_finished() {
            drop(handle.join());
        }
    }
}

/// The terminals of one service.
#[derive(Default)]
pub(super) struct TerminalHub {
    live: Mutex<HashMap<Uuid, Arc<Terminal>>>,
}

impl TerminalHub {
    /// Remember `terminal`, refusing a fifth. Terminals that have finished are
    /// forgotten first, so they never count against the limit.
    fn insert(&self, id: Uuid, terminal: Arc<Terminal>) -> Result<(), Arc<Terminal>> {
        let mut live = lock(&self.live);
        live.retain(|_, terminal| !terminal.shared.finished.load(Ordering::Acquire));
        if live.len() >= MAX_TERMINALS {
            return Err(terminal);
        }
        live.insert(id, terminal);
        Ok(())
    }

    /// How many terminals are open now.
    fn open_count(&self) -> usize {
        lock(&self.live)
            .values()
            .filter(|terminal| !terminal.shared.finished.load(Ordering::Acquire))
            .count()
    }

    fn get(&self, id: Uuid) -> Option<Arc<Terminal>> {
        lock(&self.live).get(&id).cloned()
    }

    fn take(&self, id: Uuid) -> Option<Arc<Terminal>> {
        lock(&self.live).remove(&id)
    }

    /// Close every terminal together, so the bound is one grace period and not
    /// one per terminal.
    pub(super) fn close_all(&self) {
        let terminals: Vec<Arc<Terminal>> = lock(&self.live).drain().map(|(_, one)| one).collect();
        for terminal in &terminals {
            terminal.begin_close();
        }
        let deadline = Instant::now() + CLOSE_GRACE;
        for terminal in &terminals {
            terminal.finish_close(deadline);
        }
    }
}

impl DesktopService {
    /// `main` only. Start the operator's shell in the open session's registered
    /// workspace folder, after a native confirmation, and push its output to
    /// `sink` until it ends.
    ///
    /// The folder comes from the session's record, never from the webview.
    /// Nothing is recorded: not the command line, not the output.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a size out of range, when no shell was found, when
    /// four terminals are already open, or when the shell cannot start;
    /// `not_found` for an unknown session; `unknown_workspace` when its
    /// workspace is not registered here; `cancelled` when the operator does not
    /// confirm; `busy`, `control`, or `internal`.
    pub fn terminal_open(
        &self,
        request: TerminalOpenRequest,
        prompt: &dyn SettingsPrompt,
        sink: TerminalEventSink,
    ) -> Result<TerminalOpened, DesktopError> {
        let size = pty_size(request.rows, request.cols)?;
        let Some((store, workspace_id)) = self.session_workspace(SessionRequest {
            session_id: request.session_id,
        })?
        else {
            return Err(DesktopError::unknown_workspace());
        };
        let folder = workspace_folder(&store, workspace_id)
            .map(simplified)
            .map_err(|error| DesktopError::from_entries(&error))?;
        // The open store is the settings lock; the dialog can wait for a long
        // time, so release it first.
        drop(store);
        let shell = default_shell()
            .ok_or_else(|| DesktopError::invalid_request("No shell was found to start."))?;
        if self.inner.terminals.open_count() >= MAX_TERMINALS {
            return Err(too_many_terminals());
        }
        if !prompt.confirm(&confirmation(&shell.program, &folder)) {
            return Err(DesktopError::cancelled());
        }
        let id = Uuid::new_v4();
        let terminal = start(id, &shell, &folder, size, sink)?;
        if let Err(terminal) = self.inner.terminals.insert(id, terminal) {
            // Another terminal took the last place while the dialog was open.
            terminal.begin_close();
            terminal.finish_close(Instant::now() + CLOSE_GRACE);
            return Err(too_many_terminals());
        }
        Ok(TerminalOpened {
            terminal_id: id,
            shell: display_safe_line(&shell.program.to_string_lossy()),
            folder: display_safe_line(&folder.to_string_lossy()),
        })
    }

    /// `main` only. Send the operator's input to a terminal.
    ///
    /// # Errors
    ///
    /// `invalid_request` for more than [`MAX_INPUT_BYTES`] or a terminal that
    /// is not taking input yet; `not_found` for an unknown or ended terminal.
    pub fn terminal_input(&self, request: TerminalInputRequest) -> Result<(), DesktopError> {
        if request.data.len() > MAX_INPUT_BYTES {
            return Err(DesktopError::invalid_request(format!(
                "Terminal input is at most {MAX_INPUT_BYTES} bytes at a time."
            )));
        }
        let terminal = self
            .inner
            .terminals
            .get(request.terminal_id)
            .ok_or_else(|| DesktopError::not_found("terminal"))?;
        terminal.send_input(request.data.into_bytes())
    }

    /// `main` only. Change a terminal's size.
    ///
    /// # Errors
    ///
    /// `invalid_request` for a size out of range; `not_found` for an unknown
    /// or ended terminal.
    pub fn terminal_resize(&self, request: TerminalResizeRequest) -> Result<(), DesktopError> {
        let size = pty_size(request.rows, request.cols)?;
        self.inner
            .terminals
            .get(request.terminal_id)
            .ok_or_else(|| DesktopError::not_found("terminal"))?
            .resize(size)
    }

    /// `main` only. Close a terminal: hang up, then end the shell if it stays.
    /// An unknown or already closed terminal is not an error, so closing twice
    /// is safe.
    ///
    /// # Errors
    ///
    /// None at present; the signature leaves room for one.
    pub fn terminal_close(&self, request: TerminalCloseRequest) -> Result<(), DesktopError> {
        if let Some(terminal) = self.inner.terminals.take(request.terminal_id) {
            terminal.begin_close();
            terminal.finish_close(Instant::now() + CLOSE_GRACE);
        }
        Ok(())
    }
}

impl Inner {
    /// Close every terminal. Called by [`DesktopService::shutdown`].
    pub(super) fn close_terminals(&self) {
        self.terminals.close_all();
    }
}

fn too_many_terminals() -> DesktopError {
    DesktopError::invalid_request(format!(
        "{MAX_TERMINALS} terminals are open. Close one to start another."
    ))
}

/// Start `shell` in `folder` on a new pseudoterminal and its four threads.
fn start(
    id: Uuid,
    shell: &ShellSpec,
    folder: &Path,
    size: PtySize,
    sink: TerminalEventSink,
) -> Result<Arc<Terminal>, DesktopError> {
    let pair = native_pty_system()
        .openpty(size)
        .map_err(|_| start_failed())?;
    let mut command = CommandBuilder::new(&shell.program);
    command.args(&shell.args);
    command.cwd(folder);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(|_| start_failed())?;
    // The slave side belongs to the shell now. Keeping it open here would stop
    // the reader from ever seeing the end of the output on Unix.
    drop(pair.slave);
    let master = pair.master;
    let streams = master
        .try_clone_reader()
        .and_then(|reader| master.take_writer().map(|writer| (reader, writer)));
    let (reader, writer) = match streams {
        Ok(streams) => streams,
        Err(_) => {
            // Setup failed after the shell started: end it, and report the
            // setup failure. A kill that fails too adds nothing to report.
            drop(child.kill());
            return Err(start_failed());
        }
    };
    let shared = Arc::new(Shared {
        master: Mutex::new(Some(master)),
        killer: Mutex::new(child.clone_killer()),
        #[cfg(unix)]
        process_id: child.process_id(),
        exited: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });
    let (output_in, output_out) = mpsc::sync_channel::<Vec<u8>>(OUTPUT_QUEUE);
    let (input_in, input_out) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE);
    let (status_in, status_out) = mpsc::channel::<Option<u32>>();
    let spawn = |name: &str, work: Box<dyn FnOnce() + Send>| {
        std::thread::Builder::new()
            .name(format!("omgcode-terminal-{name}"))
            .spawn(work)
    };
    let waiter_shared = Arc::clone(&shared);
    let sender_shared = Arc::clone(&shared);
    let threads = [
        spawn("read", Box::new(move || read_loop(reader, &output_in))),
        spawn("write", Box::new(move || write_loop(writer, &input_out))),
        spawn(
            "wait",
            Box::new(move || wait_loop(child, &waiter_shared, &status_in)),
        ),
        spawn(
            "send",
            Box::new(move || send_loop(id, &output_out, &status_out, &sink, &sender_shared)),
        ),
    ];
    let mut handles = Vec::with_capacity(threads.len());
    let mut failed = false;
    for thread in threads {
        match thread {
            Ok(handle) => handles.push(handle),
            Err(_) => failed = true,
        }
    }
    let terminal = Arc::new(Terminal {
        shared,
        input: Mutex::new(Some(input_in)),
        threads: Mutex::new(handles),
    });
    if failed {
        // A thread could not start, so the terminal would not work: end it.
        terminal.begin_close();
        terminal.finish_close(Instant::now() + CLOSE_GRACE);
        return Err(start_failed());
    }
    Ok(terminal)
}

/// Read the pseudoterminal until it ends, queueing what it says.
fn read_loop(mut reader: Box<dyn Read + Send>, output: &SyncSender<Vec<u8>>) {
    let mut buffer = vec![0_u8; READ_CHUNK];
    loop {
        match reader.read(&mut buffer) {
            // The end of the output, or the hang-up: `EIO` on Unix and a
            // broken pipe on Windows both mean the terminal is gone.
            Ok(0) => break,
            Ok(read) => {
                let Some(chunk) = buffer.get(..read) else {
                    break;
                };
                // A full queue makes this wait, which stops the program that
                // writes faster than the webview is sent output.
                if output.send(chunk.to_vec()).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

/// Write the operator's input to the pseudoterminal. Ends when the owner drops
/// the queue, or when a write fails because the terminal is gone.
fn write_loop(mut writer: Box<dyn Write + Send>, input: &Receiver<Vec<u8>>) {
    while let Ok(bytes) = input.recv() {
        if writer
            .write_all(&bytes)
            .and_then(|()| writer.flush())
            .is_err()
        {
            break;
        }
    }
}

/// Wait for the shell, then hang up. On Windows the pseudoconsole outlives the
/// shell, so the output only ends once the master side is dropped.
fn wait_loop(
    mut child: Box<dyn Child + Send + Sync>,
    shared: &Shared,
    status: &mpsc::Sender<Option<u32>>,
) {
    let code = child.wait().ok().map(|result| result.exit_code());
    shared.exited.store(true, Ordering::Release);
    shared.hang_up();
    // The receiver is gone only after the terminal ended, when nobody needs
    // the status, so a failed send reports nothing.
    let _ = status.send(code);
}

/// Send the output to the subscriber, throttled, and then the exit.
fn send_loop(
    id: Uuid,
    output: &Receiver<Vec<u8>>,
    status: &Receiver<Option<u32>>,
    sink: &TerminalEventSink,
    shared: &Shared,
) {
    let mut subscribed = true;
    let mut window = Instant::now();
    let mut window_bytes = 0_usize;
    while let Ok(first) = output.recv() {
        let mut batch = first;
        while batch.len() < MAX_BATCH_BYTES {
            match output.try_recv() {
                Ok(more) => batch.extend_from_slice(&more),
                Err(_) => break,
            }
        }
        // Without a subscriber the terminal hangs up, and what is left is
        // read and dropped so the program is never left blocked on a pipe.
        if !subscribed {
            continue;
        }
        for piece in batch.chunks(MAX_EVENT_BYTES) {
            let event = TerminalEvent::Output {
                terminal_id: id,
                data: STANDARD.encode(piece),
            };
            if !sink(&event) {
                subscribed = false;
                shared.hang_up();
                break;
            }
        }
        window_bytes = window_bytes.saturating_add(batch.len());
        if window.elapsed() >= SEND_WINDOW {
            window = Instant::now();
            window_bytes = 0;
        } else if window_bytes >= SEND_BUDGET_BYTES {
            std::thread::sleep(SEND_WINDOW.saturating_sub(window.elapsed()));
            window = Instant::now();
            window_bytes = 0;
        }
    }
    // The output is complete. A missing status means the waiter was lost, which
    // is reported as no code rather than waited for.
    let code = status.recv_timeout(EXIT_WAIT).ok().flatten();
    if subscribed {
        // Whether the subscriber took the last event changes nothing: the
        // terminal is over either way.
        let _ = sink(&TerminalEvent::Exited {
            terminal_id: id,
            code,
        });
    }
    shared.finished.store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn programs<'a>(present: &'a [&'a str]) -> impl Fn(&Path) -> bool + 'a {
        move |path| present.iter().any(|known| Path::new(known) == path)
    }

    // `Path::is_absolute` depends on the host: a `C:\` path is relative on
    // Unix and a `/bin` path is relative on Windows. Each branch of
    // `choose_shell` is therefore tested on the platform it serves; CI runs
    // both.
    #[cfg(windows)]
    #[test]
    fn windows_uses_powershell_under_system_root_by_absolute_path() {
        let root = Path::new("C:\\Windows");
        let program = root
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let present = program.to_string_lossy().into_owned();
        let shell =
            choose_shell(true, Some(root), None, &programs(&[present.as_str()])).expect("a shell");
        assert_eq!(shell.program, program);
        assert_eq!(shell.args, [OsString::from("-NoLogo")]);
        // `$SHELL` is ignored on Windows: it is another program's setting.
        let ignored = choose_shell(
            true,
            Some(root),
            Some(Path::new("/bin/zsh")),
            &programs(&[present.as_str(), "/bin/zsh"]),
        )
        .expect("a shell");
        assert_eq!(ignored.program, program);
    }

    #[cfg(windows)]
    #[test]
    fn windows_has_no_shell_without_an_absolute_system_root_or_the_program() {
        let nothing = programs(&[]);
        assert_eq!(choose_shell(true, None, None, &nothing), None);
        assert_eq!(
            choose_shell(true, Some(Path::new("relative")), None, &|_| true),
            None
        );
        assert_eq!(
            choose_shell(true, Some(Path::new("C:\\Windows")), None, &nothing),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn elsewhere_prefers_an_absolute_shell_variable_then_bash_then_sh() {
        let zsh = Some(Path::new("/usr/bin/zsh"));
        let both = programs(&["/usr/bin/zsh", "/bin/bash", "/bin/sh"]);
        let chosen = |variable, present: &dyn Fn(&Path) -> bool| {
            choose_shell(false, None, variable, present).map(|shell| shell.program)
        };
        assert_eq!(chosen(zsh, &both), Some(PathBuf::from("/usr/bin/zsh")));
        // A relative `$SHELL`, or one that is not a program, is not used.
        assert_eq!(
            chosen(Some(Path::new("zsh")), &both),
            Some(PathBuf::from("/bin/bash"))
        );
        assert_eq!(
            chosen(zsh, &programs(&["/bin/bash"])),
            Some(PathBuf::from("/bin/bash"))
        );
        assert_eq!(
            chosen(None, &programs(&["/bin/sh"])),
            Some(PathBuf::from("/bin/sh"))
        );
        assert_eq!(chosen(None, &programs(&[])), None);
        assert!(
            choose_shell(false, None, zsh, &both)
                .expect("a shell")
                .args
                .is_empty()
        );
    }

    #[test]
    fn a_verbatim_drive_path_loses_its_prefix_and_nothing_else_does() {
        for (before, after) in [
            (r"\\?\C:\Users\operator\work", r"C:\Users\operator\work"),
            (r"\\?\d:\x", r"d:\x"),
            (r"\\?\UNC\server\share", r"\\?\UNC\server\share"),
            (r"\\?\Volume{1}\x", r"\\?\Volume{1}\x"),
            (r"C:\plain", r"C:\plain"),
            ("/home/operator", "/home/operator"),
            (r"\\?\C:", r"\\?\C:"),
        ] {
            assert_eq!(simplified(PathBuf::from(before)), PathBuf::from(after));
        }
    }

    #[test]
    fn sizes_outside_the_bounds_are_refused() {
        assert!(pty_size(24, 80).is_ok());
        assert!(pty_size(MIN_ROWS, MIN_COLS).is_ok());
        assert!(pty_size(MAX_ROWS, MAX_COLS).is_ok());
        for (rows, cols) in [
            (0, 80),
            (24, 0),
            (24, MIN_COLS - 1),
            (MAX_ROWS + 1, 80),
            (24, MAX_COLS + 1),
            (u16::MAX, u16::MAX),
        ] {
            let error = pty_size(rows, cols).expect_err("refused");
            assert_eq!(error.code(), "invalid_request");
        }
    }

    #[test]
    fn the_confirmation_names_the_program_and_folder_and_the_trade() {
        let text = confirmation(Path::new("/bin/bash"), Path::new("/work/project")).message;
        assert!(text.contains("/bin/bash") && text.contains("/work/project"));
        assert!(text.contains("outside the sandbox"));
        assert!(text.contains("model cannot type into it"));
        // A control character in a path cannot start a line of its own.
        let forged = confirmation(Path::new("/bin/sh"), Path::new("/work\nStart evil")).message;
        assert!(!forged.contains("\nStart evil"), "{forged}");
    }

    #[test]
    fn events_serialize_with_a_kind_tag() {
        let id = Uuid::nil();
        let output = serde_json::to_value(TerminalEvent::Output {
            terminal_id: id,
            data: "aGk=".to_owned(),
        })
        .expect("output");
        assert_eq!(output["kind"], "output");
        assert_eq!(output["data"], "aGk=");
        let exited = serde_json::to_value(TerminalEvent::Exited {
            terminal_id: id,
            code: Some(3),
        })
        .expect("exited");
        assert_eq!(exited["kind"], "exited");
        assert_eq!(exited["code"], 3);
    }
}
