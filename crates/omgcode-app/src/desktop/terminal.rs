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
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard};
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
/// The most output bytes sent to the webview and not yet acknowledged by it.
/// Tauri holds a large channel payload until the webview fetches it and counts
/// nothing, so a send that was accepted is not a send that was consumed. At this
/// bound the terminal stops sending and so stops reading the shell until
/// `terminal_ack` says the screen has caught up (ADR-0124).
pub const MAX_OUTSTANDING_BYTES: usize = 1024 * 1024;
/// How often a sender waiting for an acknowledgement looks again for a close.
const CREDIT_POLL: Duration = Duration::from_millis(50);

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
/// How long the sender keeps waiting for more output after the shell has ended.
/// The output normally ends at once, because the master side is dropped; a
/// pseudoconsole host that is stuck does not close its pipe, and without this
/// bound the terminal would never report that its shell ended.
const EXIT_DRAIN: Duration = Duration::from_secs(1);
/// How often the sender looks at whether the shell has ended while it waits.
const EXIT_POLL: Duration = Duration::from_millis(100);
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

/// `terminal_ack`: output the screen has parsed, so the terminal may send more.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerminalAckRequest {
    /// The terminal `terminal_open` returned. An unknown or ended terminal is
    /// not an error.
    pub terminal_id: Uuid,
    /// Raw output bytes (before base64) that the screen has parsed since its
    /// last acknowledgement. More than were outstanding only restores the
    /// terminal's own allowance, and the webview is the one to starve.
    pub bytes: u32,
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

/// Output bytes sent to the webview and not yet acknowledged, bounded by
/// [`MAX_OUTSTANDING_BYTES`]. The sender reserves before it sends and waits when
/// the bound is reached; the webview's `terminal_ack` releases.
struct Credit {
    outstanding: Mutex<usize>,
    changed: Condvar,
}

impl Credit {
    fn new() -> Self {
        Self {
            outstanding: Mutex::new(0),
            changed: Condvar::new(),
        }
    }

    /// Count `len` more outstanding bytes, waiting while they would pass
    /// `limit`. Returns `false`, counting nothing, as soon as `stop` is true.
    /// `len` must not exceed `limit`, or the wait would never end.
    fn reserve(&self, len: usize, limit: usize, stop: &dyn Fn() -> bool) -> bool {
        let mut outstanding = lock(&self.outstanding);
        loop {
            if stop() {
                return false;
            }
            if outstanding.saturating_add(len) <= limit {
                *outstanding = outstanding.saturating_add(len);
                return true;
            }
            // An acknowledgement wakes this; the interval is for a close.
            outstanding = self
                .changed
                .wait_timeout(outstanding, CREDIT_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Release `bytes`, never below zero.
    fn acknowledge(&self, bytes: usize) {
        let mut outstanding = lock(&self.outstanding);
        *outstanding = outstanding.saturating_sub(bytes);
        drop(outstanding);
        self.changed.notify_all();
    }

    /// Wake a sender that waits, so it can look at its stop condition.
    fn wake(&self) {
        self.changed.notify_all();
    }
}

/// Signal the process group whose leader is `process_id`, when there is one.
/// The group already being gone is the goal, so a refusal carries nothing to
/// act on.
#[cfg(unix)]
fn signal_process_group(process_id: Option<u32>, signal: rustix::process::Signal) {
    if let Some(group) = process_id
        .and_then(|id| i32::try_from(id).ok())
        .and_then(rustix::process::Pid::from_raw)
    {
        // The result is `Copy`, which `drop` would not consume, so it is
        // discarded by name.
        let _ = rustix::process::kill_process_group(group, signal);
    }
}

/// State the terminal's threads and its owner share.
struct Shared {
    /// The master side. `None` after the hang-up, which ends the reader.
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    /// The queue of operator input for the writer thread. The writer waits on
    /// it, so it ends only when this sender is dropped (see
    /// [`Self::close_input`]) or a write fails.
    input: Mutex<Option<SyncSender<Vec<u8>>>>,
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
    /// A close or an abandon has begun: the sender stops sending output.
    closing: AtomicBool,
    /// Output sent and not yet acknowledged.
    credit: Credit,
}

impl Shared {
    /// Drop our copy of the master side. On Windows that closes the
    /// pseudoconsole. On Unix it does not by itself hang the shell up, because
    /// `portable-pty`'s reader and writer each keep a duplicate of the master
    /// descriptor; [`Self::hang_up_group`] does that. Idempotent.
    fn hang_up(&self) {
        drop(lock(&self.master).take());
    }

    /// Stop taking input and let the writer thread end, which releases its
    /// duplicate of the master side. A writer waiting on an empty queue would
    /// otherwise wait for as long as the hub keeps the terminal, which is until
    /// a later start, a close, or shutdown. Idempotent.
    fn close_input(&self) {
        drop(lock(&self.input).take());
    }

    /// Signal the shell's process group, when the shell is still there. The
    /// shell is its group's leader, and a group that is already gone is the
    /// goal, so a refusal carries nothing to act on.
    #[cfg(unix)]
    fn signal_group(&self, signal: rustix::process::Signal) {
        if self.exited.load(Ordering::Acquire) {
            // Reaped: its identifier may be another group's by now.
            return;
        }
        signal_process_group(self.process_id, signal);
    }

    /// Send the hang-up a closed terminal window sends: SIGHUP to the shell's
    /// process group on Unix. Windows has no such signal, and closing the
    /// pseudoconsole is its hang-up.
    fn hang_up_group(&self) {
        #[cfg(unix)]
        self.signal_group(rustix::process::Signal::HUP);
    }

    /// End a shell that outlived the hang-up. On Unix its whole process group
    /// first, since the shell is its group's leader.
    fn kill(&self) {
        #[cfg(unix)]
        self.signal_group(rustix::process::Signal::KILL);
        // A shell that already ended is the goal.
        drop(lock(&self.killer).kill());
    }

    /// The webview is gone, so nothing is left to show: stop sending output and
    /// end the shell now. The sender keeps draining what the shell still prints
    /// until its output ends.
    ///
    /// This runs on the sender thread, which is the one that drains the output,
    /// so it must not drop the master side: closing a Windows pseudoconsole can
    /// wait for its output to be read and for its client to end, and the sender
    /// would be waiting on itself. The waiter thread drops the master once the
    /// shell has ended, which is what ends the reader. The input queue is
    /// closed here, since its writer waits on it and nothing else would end it.
    fn abandon(&self) {
        self.closing.store(true, Ordering::Release);
        self.credit.wake();
        self.close_input();
        self.hang_up_group();
        self.kill();
    }
}

/// One running terminal.
struct Terminal {
    shared: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Terminal {
    /// Stop accepting input and hang up. The first half of a close; the
    /// threads then wind down on their own. The sender stops sending output
    /// at once, so a webview that never acknowledges cannot hold a close, and
    /// keeps draining the shell's last output so the shell is never blocked on a
    /// full pipe while it ends.
    fn begin_close(&self) {
        self.shared.closing.store(true, Ordering::Release);
        self.shared.credit.wake();
        self.shared.close_input();
        self.shared.hang_up();
        self.shared.hang_up_group();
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
        let guard = lock(&self.shared.input);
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

/// What the hub keeps under one lock, so a close and an admission cannot pass
/// each other.
#[derive(Default)]
struct HubState {
    live: HashMap<Uuid, Arc<Terminal>>,
    /// Set by [`TerminalHub::close_all`], before it drains: nothing more is
    /// admitted or inserted.
    closed: bool,
    /// Starts admitted and not yet inserted or rejected: a shell may be
    /// starting that `live` does not hold.
    starting: usize,
}

impl HubState {
    /// Terminals that count against [`MAX_TERMINALS`]: those still open, and the
    /// starts in progress.
    fn occupied(&self) -> usize {
        self.live
            .values()
            .filter(|terminal| !terminal.shared.finished.load(Ordering::Acquire))
            .count()
            .saturating_add(self.starting)
    }
}

/// The terminals of one service.
///
/// # The shutdown gate
///
/// A start holds `gate` for reading from its admission until its terminal is in
/// `state.live` (or has been closed), and [`Self::close_all`] takes it for
/// writing while it marks the hub closed and drains `live`. So shutdown waits
/// for every start under way, with no deadline that could expire first, and
/// after it no start can create a shell: one admitted later finds the hub
/// closed, and one admitted earlier has its terminal in `live` to be closed. The
/// cost is that a start that wedges inside the operating system's pty or spawn
/// call would hold shutdown with it; those calls return in milliseconds, and the
/// operator's confirmation, which can take as long as they like, is outside the
/// gate. Lock order is always the gate, then `state`.
#[derive(Default)]
pub(super) struct TerminalHub {
    state: Mutex<HubState>,
    gate: RwLock<()>,
}

/// A place reserved for a terminal that is starting. It counts against
/// [`MAX_TERMINALS`] and holds the shutdown gate until it is dropped, which the
/// caller does only after its terminal is in the hub or has been closed.
struct Admission<'hub> {
    hub: &'hub TerminalHub,
    _gate: RwLockReadGuard<'hub, ()>,
}

impl Admission<'_> {
    /// Remember `terminal`. The hub cannot close while this admission holds the
    /// gate, so a refusal is not expected; if one comes, the caller ends the
    /// terminal while the admission still holds the gate, so shutdown cannot
    /// return before it has.
    fn insert(&self, id: Uuid, terminal: Arc<Terminal>) -> Result<(), Arc<Terminal>> {
        let mut state = lock(&self.hub.state);
        if state.closed {
            return Err(terminal);
        }
        state.live.insert(id, terminal);
        Ok(())
    }
}

impl Drop for Admission<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.hub.state);
        state.starting = state.starting.saturating_sub(1);
        // The gate is released after this, as a field is dropped after its
        // owner's `drop`: the place is given back before shutdown can proceed.
    }
}

impl TerminalHub {
    /// Reserve a place for a terminal that is about to start, once the operator
    /// has confirmed it. Terminals that have finished are forgotten first, so
    /// they never count.
    ///
    /// # Errors
    ///
    /// `invalid_request` when the hub has closed or all places are taken.
    fn admit(&self) -> Result<Admission<'_>, DesktopError> {
        let gate = self.gate.read().unwrap_or_else(PoisonError::into_inner);
        let mut state = lock(&self.state);
        if state.closed {
            return Err(closing());
        }
        state
            .live
            .retain(|_, terminal| !terminal.shared.finished.load(Ordering::Acquire));
        if state.occupied() >= MAX_TERMINALS {
            return Err(too_many_terminals());
        }
        state.starting = state.starting.saturating_add(1);
        Ok(Admission {
            hub: self,
            _gate: gate,
        })
    }

    /// Whether the hub has closed, so a request can be refused before it asks
    /// the operator anything.
    fn is_closed(&self) -> bool {
        lock(&self.state).closed
    }

    /// How many terminals are open now, counting starts in progress.
    fn open_count(&self) -> usize {
        lock(&self.state).occupied()
    }

    fn get(&self, id: Uuid) -> Option<Arc<Terminal>> {
        lock(&self.state).live.get(&id).cloned()
    }

    fn take(&self, id: Uuid) -> Option<Arc<Terminal>> {
        lock(&self.state).live.remove(&id)
    }

    /// Refuse anything more and close every terminal together, so the bound is
    /// one grace period and not one per terminal. It first waits, through the
    /// gate, for every start under way, so each of their terminals is among
    /// those it closes (see the type's documentation).
    pub(super) fn close_all(&self) {
        let terminals: Vec<Arc<Terminal>> = {
            let _no_start_in_progress = self.gate.write().unwrap_or_else(PoisonError::into_inner);
            let mut state = lock(&self.state);
            state.closed = true;
            state.live.drain().map(|(_, one)| one).collect()
        };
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
        // Refuse before the dialog what would be refused after it.
        if self.inner.terminals.is_closed() {
            return Err(closing());
        }
        if self.inner.terminals.open_count() >= MAX_TERMINALS {
            return Err(too_many_terminals());
        }
        if !prompt.confirm(&confirmation(&shell.program, &folder)) {
            return Err(DesktopError::cancelled());
        }
        // The dialog can take as long as the operator likes, so the place is
        // taken only now. A close that has begun since refuses it here.
        let admission = self.inner.terminals.admit()?;
        let id = Uuid::new_v4();
        let terminal = start(id, &shell, &folder, size, sink)?;
        if let Err(terminal) = admission.insert(id, terminal) {
            // Not expected while the admission holds the shutdown gate. If it
            // happens, end the shell here, before the admission is dropped, so
            // no shell outlives a shutdown that has returned.
            terminal.begin_close();
            terminal.finish_close(Instant::now() + CLOSE_GRACE);
            return Err(closing());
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

    /// `main` only. Tell a terminal that the screen has parsed `bytes` of its
    /// output, so it may send that much more. The terminal never has more than
    /// [`MAX_OUTSTANDING_BYTES`] sent and unacknowledged: at the bound it stops
    /// reading the shell until this arrives. An unknown or ended terminal is not
    /// an error, because acknowledgements follow output that can outlive it.
    ///
    /// # Errors
    ///
    /// None at present; the signature leaves room for one.
    pub fn terminal_ack(&self, request: TerminalAckRequest) -> Result<(), DesktopError> {
        if let Some(terminal) = self.inner.terminals.get(request.terminal_id) {
            let bytes = usize::try_from(request.bytes).unwrap_or(usize::MAX);
            terminal.shared.credit.acknowledge(bytes);
        }
        Ok(())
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

/// The refusal for a terminal asked for while the application is closing.
fn closing() -> DesktopError {
    DesktopError::invalid_request("The application is closing, so no terminal can be started.")
}

fn too_many_terminals() -> DesktopError {
    DesktopError::invalid_request(format!(
        "{MAX_TERMINALS} terminals are open. Close one to start another."
    ))
}

/// What a terminal's reader and writer are, once the master side gives them.
type Streams = (Box<dyn Read + Send>, Box<dyn Write + Send>);

/// End a shell that started but never got its threads, and wait until it is
/// gone, so the start that owns it is not over, and its admission not released,
/// while the shell lives. On Unix the shell's whole process group goes first,
/// since the shell is its group's leader, and `portable-pty` asks a process to
/// hang up before it kills it and does not wait for it to end.
///
/// The wait is bounded by [`CLOSE_GRACE`], because a start must not hold
/// shutdown for as long as a process that cannot be killed lives. A shell still
/// there after it is handed to a thread that reaps it, so none is left a
/// zombie. Returns whether the shell was confirmed gone.
fn end_unstarted(mut child: Box<dyn Child + Send + Sync>) -> bool {
    #[cfg(unix)]
    signal_process_group(child.process_id(), rustix::process::Signal::KILL);
    // A shell that already ended is the goal.
    drop(child.kill());
    let deadline = Instant::now() + CLOSE_GRACE;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            // Whether it ended cannot be told; the thread below settles it.
            Err(_) => break,
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(POLL);
    }
    // If no thread can be had, the child is dropped, which does not wait for it.
    let _ = std::thread::Builder::new()
        .name("omgcode-terminal-reap".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
    false
}

/// Start `shell` in `folder` on a new pseudoterminal and its four threads.
fn start(
    id: Uuid,
    shell: &ShellSpec,
    folder: &Path,
    size: PtySize,
    sink: TerminalEventSink,
) -> Result<Arc<Terminal>, DesktopError> {
    start_with(id, shell, folder, size, sink, |master, _process_id| {
        master
            .try_clone_reader()
            .ok()
            .and_then(|reader| master.take_writer().ok().map(|writer| (reader, writer)))
    })
}

/// [`start`] with the opening of the reader and writer given, so a test can
/// make it fail after the shell has started. `open_streams` is told the shell's
/// process identifier too, and returns `None` when it fails.
fn start_with(
    id: Uuid,
    shell: &ShellSpec,
    folder: &Path,
    size: PtySize,
    sink: TerminalEventSink,
    open_streams: impl FnOnce(&dyn MasterPty, Option<u32>) -> Option<Streams>,
) -> Result<Arc<Terminal>, DesktopError> {
    let pair = native_pty_system()
        .openpty(size)
        .map_err(|_| start_failed())?;
    let mut command = CommandBuilder::new(&shell.program);
    command.args(&shell.args);
    command.cwd(folder);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    let child = pair
        .slave
        .spawn_command(command)
        .map_err(|_| start_failed())?;
    // The slave side belongs to the shell now. Keeping it open here would stop
    // the reader from ever seeing the end of the output on Unix.
    drop(pair.slave);
    let master = pair.master;
    let Some((reader, writer)) = open_streams(master.as_ref(), child.process_id()) else {
        // Setup failed after the shell started. End it, and wait until it is
        // gone before reporting the failure: the caller's admission, and with
        // it the shutdown gate, is held until this returns, so shutdown cannot
        // finish while the shell lives.
        end_unstarted(child);
        return Err(start_failed());
    };
    let (input_in, input_out) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE);
    let shared = Arc::new(Shared {
        master: Mutex::new(Some(master)),
        input: Mutex::new(Some(input_in)),
        killer: Mutex::new(child.clone_killer()),
        #[cfg(unix)]
        process_id: child.process_id(),
        exited: AtomicBool::new(false),
        finished: AtomicBool::new(false),
        closing: AtomicBool::new(false),
        credit: Credit::new(),
    });
    let (output_in, output_out) = mpsc::sync_channel::<Vec<u8>>(OUTPUT_QUEUE);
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
    // Whether the subscriber still takes events, for the last one.
    let mut subscribed = true;
    // Whether output is still sent. A close that began, or a subscriber that
    // left, ends it; what the shell still prints is read and dropped so the
    // program is never left blocked on a full pipe while it ends.
    let mut delivering = true;
    let mut window = Instant::now();
    let mut window_bytes = 0_usize;
    // How long the queue has been empty, counted in polls, so a stall in this
    // thread (waiting for an acknowledgement, say) is never mistaken for quiet.
    let mut idle = Duration::ZERO;
    loop {
        let first = match output.recv_timeout(EXIT_POLL) {
            Ok(chunk) => {
                idle = Duration::ZERO;
                chunk
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                // The output normally ends with the master side, which the
                // waiter drops once the shell has ended. A pseudoconsole host
                // that is stuck keeps its pipe open, so after the shell has
                // ended the output is taken as complete once it stays quiet.
                idle += EXIT_POLL;
                if shared.exited.load(Ordering::Acquire) && idle >= EXIT_DRAIN {
                    break;
                }
                continue;
            }
        };
        let mut batch = first;
        while batch.len() < MAX_BATCH_BYTES {
            match output.try_recv() {
                Ok(more) => batch.extend_from_slice(&more),
                Err(_) => break,
            }
        }
        if !delivering {
            continue;
        }
        for piece in batch.chunks(MAX_EVENT_BYTES) {
            // A send that was accepted is not a send that was consumed, so
            // wait for room under the bound before sending. This is what stops
            // the shell when the screen stops keeping up.
            let closing = || shared.closing.load(Ordering::Acquire);
            if !shared
                .credit
                .reserve(piece.len(), MAX_OUTSTANDING_BYTES, &closing)
            {
                delivering = false;
                break;
            }
            let event = TerminalEvent::Output {
                terminal_id: id,
                data: STANDARD.encode(piece),
            };
            if !sink(&event) {
                // The webview is gone: end the shell now instead of leaving it
                // and its threads and its place behind.
                subscribed = false;
                delivering = false;
                shared.abandon();
                break;
            }
        }
        if !delivering {
            continue;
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
    // A shell that ended by itself leaves nothing to type into: let the writer
    // go now instead of when the hub forgets the terminal.
    shared.close_input();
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
    fn credit_lets_output_through_up_to_its_bound_and_no_further() {
        let credit = Credit::new();
        let never = || false;
        assert!(credit.reserve(60, 100, &never));
        assert!(credit.reserve(40, 100, &never));
        // At the bound a reservation waits, and gives up when told to stop.
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| credit.reserve(1, 100, &|| stop.load(Ordering::Acquire)));
            std::thread::sleep(Duration::from_millis(150));
            assert!(!waiter.is_finished(), "it waits at the bound");
            stop.store(true, Ordering::Release);
            credit.wake();
            assert!(
                !waiter.join().expect("the waiter ends"),
                "it counted nothing"
            );
        });
        assert_eq!(*lock(&credit.outstanding), 100);
    }

    #[test]
    fn an_acknowledgement_releases_a_waiting_reservation() {
        let credit = Credit::new();
        let never = || false;
        assert!(credit.reserve(100, 100, &never));
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| credit.reserve(30, 100, &|| false));
            std::thread::sleep(Duration::from_millis(100));
            assert!(!waiter.is_finished());
            credit.acknowledge(50);
            assert!(waiter.join().expect("the waiter ends"));
        });
        assert_eq!(*lock(&credit.outstanding), 80);
    }

    #[test]
    fn acknowledging_more_than_was_sent_never_goes_below_zero() {
        let credit = Credit::new();
        assert!(credit.reserve(10, 100, &|| false));
        credit.acknowledge(usize::MAX);
        assert_eq!(*lock(&credit.outstanding), 0);
        credit.acknowledge(5);
        assert_eq!(*lock(&credit.outstanding), 0);
    }

    #[test]
    fn a_closed_hub_admits_nothing_and_counts_starts_in_progress() {
        let hub = TerminalHub::default();
        let first = hub.admit().expect("a place");
        assert_eq!(hub.open_count(), 1, "a start in progress holds its place");
        let mut places = vec![first];
        while places.len() < MAX_TERMINALS {
            places.push(hub.admit().expect("a place within the limit"));
        }
        assert_eq!(
            hub.admit().err().expect("one too many").code(),
            "invalid_request"
        );
        drop(places);
        assert_eq!(hub.open_count(), 0, "a dropped admission frees its place");

        let held = hub.admit().expect("a place");
        let (began, closer_began) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let closer = scope.spawn(|| {
                began.send(()).expect("the test is listening");
                hub.close_all();
            });
            closer_began.recv().expect("shutdown began");
            // The ordering comes from the lock, not from waiting: while the
            // admission is held the gate cannot be taken for writing, so
            // shutdown cannot have closed the hub, whenever it ran.
            assert!(
                hub.gate.try_write().is_err(),
                "a start in progress holds the gate"
            );
            assert!(!hub.is_closed());
            drop(held);
            closer.join().expect("shutdown returns once it ended");
        });
        // Closed: no new admission.
        assert!(hub.is_closed());
        let refused = hub.admit().err().expect("closed");
        assert!(
            refused.message().contains("closing"),
            "{}",
            refused.message()
        );
    }

    /// The ordering the gate exists for: a shell has started and its start is
    /// still between the shell and the hub when shutdown begins. Shutdown must
    /// wait for it, find the terminal in the hub, and close it, so no shell is
    /// left behind. This starts a real shell.
    #[test]
    fn a_start_admitted_before_the_close_is_closed_by_it() {
        let hub = TerminalHub::default();
        let shell = default_shell().expect("a shell");
        let admission = hub.admit().expect("a place");
        let id = Uuid::new_v4();
        let terminal = start(
            id,
            &shell,
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(|_| true),
        )
        .expect("a shell starts");
        let shared = Arc::clone(&terminal.shared);
        let (began, closer_began) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let closer = scope.spawn(|| {
                began.send(()).expect("the test is listening");
                hub.close_all();
            });
            closer_began.recv().expect("shutdown began");
            assert!(
                hub.gate.try_write().is_err(),
                "the start between its shell and the hub holds the gate"
            );
            assert!(
                admission.insert(id, terminal).is_ok(),
                "the hub has not closed while the admission holds the gate"
            );
            drop(admission);
            closer
                .join()
                .expect("shutdown returns once it has closed it");
        });
        assert!(
            shared.exited.load(Ordering::Acquire),
            "the shell had ended when shutdown returned"
        );
    }

    /// A shell that started but whose reader or writer could not be opened must
    /// be gone before the start reports its failure, because the admission, and
    /// with it the shutdown gate, is held until then. The failure is injected
    /// after the shell has started, and the start is not over until the shell is.
    /// This starts a real shell.
    #[test]
    fn a_start_that_fails_after_the_shell_started_leaves_no_shell() {
        // On Unix the shell ignores the hang-up, so `portable-pty` falls through
        // to a kill that does not wait for the process to end, which is the case
        // the start must still wait out. The signal stays ignored through `exec`.
        // The shell makes a file once the hang-up is ignored, so the failure is
        // injected only after that: a shell asked to end sooner would die on the
        // first signal and the test would show nothing.
        let ready = std::env::temp_dir().join(format!("omgcode-ready-{}", Uuid::new_v4()));
        #[cfg(unix)]
        let shell = ShellSpec {
            program: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".into(),
                "trap '' HUP; : > \"$1\"; exec sleep 60".into(),
                "sh".into(),
                ready.clone().into_os_string(),
            ],
        };
        #[cfg(not(unix))]
        let shell = default_shell().expect("a shell");
        let process = Arc::new(Mutex::new(None));
        let seen = Arc::clone(&process);
        let waiting_for = ready.clone();
        let error = start_with(
            Uuid::new_v4(),
            &shell,
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(|_| true),
            move |_master, process_id| {
                *lock(&seen) = process_id;
                #[cfg(unix)]
                {
                    let deadline = Instant::now() + Duration::from_secs(20);
                    while !waiting_for.exists() && Instant::now() < deadline {
                        std::thread::sleep(POLL);
                    }
                    assert!(waiting_for.exists(), "the shell ignored the hang-up");
                }
                #[cfg(not(unix))]
                let _ = &waiting_for;
                None
            },
        )
        .err()
        .expect("the injected failure fails the start");
        drop(std::fs::remove_file(&ready));
        assert_eq!(error.code(), "invalid_request");
        let process_id = lock(&process).expect("the shell had a process identifier");
        // On Unix the identifier of a process that was ended and reaped names
        // nothing. Windows has no equivalent that needs no `unsafe`, so there
        // the test below, which asks the child itself, is what holds.
        #[cfg(unix)]
        {
            let pid = i32::try_from(process_id)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
                .expect("a valid identifier");
            assert!(
                rustix::process::test_kill_process(pid).is_err(),
                "the shell was gone when the start returned"
            );
        }
        #[cfg(not(unix))]
        let _ = process_id;
    }

    /// [`end_unstarted`] returns true only when the child's own `try_wait`
    /// reported that it had ended, so the result is the confirmation. This starts
    /// a real shell and ends it the way a failed start does.
    #[test]
    fn ending_an_unstarted_shell_waits_until_it_is_gone() {
        let shell = default_shell().expect("a shell");
        let pair = native_pty_system()
            .openpty(pty_size(24, 80).expect("a size"))
            .expect("a pseudoterminal");
        let mut command = CommandBuilder::new(&shell.program);
        command.args(&shell.args);
        command.cwd(std::env::temp_dir());
        let child = pair.slave.spawn_command(command).expect("a shell starts");
        drop(pair.slave);
        assert!(end_unstarted(child), "the shell was confirmed gone");
    }

    /// The writer thread waits on the input queue, which its terminal owns, so
    /// ending a shell because its subscriber went away has to close that queue
    /// too. Otherwise the writer, and its duplicate of the master side, stay
    /// until the hub next forgets the terminal. This starts a real shell and
    /// watches the writer thread itself end, with the terminal still in hand.
    #[test]
    fn a_subscriber_that_goes_away_lets_the_writer_end() {
        let seen = Arc::new(AtomicBool::new(false));
        let gone = Arc::new(AtomicBool::new(false));
        let sink_seen = Arc::clone(&seen);
        let sink_gone = Arc::clone(&gone);
        let shell = default_shell().expect("a shell");
        let terminal = start(
            Uuid::new_v4(),
            &shell,
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(move |_| {
                sink_seen.store(true, Ordering::Release);
                !sink_gone.load(Ordering::Acquire)
            }),
        )
        .expect("a shell starts");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !seen.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        assert!(seen.load(Ordering::Acquire), "the shell printed something");
        // A Windows pseudoconsole waits for its host to answer a cursor-position
        // query before it goes on; this stands in for the webview's answer.
        #[cfg(windows)]
        {
            terminal
                .send_input(b"\x1b[1;1R".to_vec())
                .expect("the answer is taken");
            // Let what the answer sets going settle, so the only thing left to
            // write is the line below.
            std::thread::sleep(Duration::from_millis(500));
        }
        // The subscriber goes away, then the shell prints something it would
        // have been sent: the typed text is echoed. The writer has taken that
        // line and is waiting for more when the shell is ended, so it can end
        // only because its queue was closed, not because a write failed.
        gone.store(true, Ordering::Release);
        terminal
            .send_input(b"echo x\r".to_vec())
            .expect("the input is taken");
        let writer_ended = || {
            lock(&terminal.threads).iter().any(|thread| {
                thread.thread().name() == Some("omgcode-terminal-write") && thread.is_finished()
            })
        };
        while !writer_ended() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        let ended = writer_ended();
        // End the shell whatever the result, so a failure leaves nothing behind.
        terminal.begin_close();
        terminal.finish_close(Instant::now() + CLOSE_GRACE);
        assert!(
            ended,
            "the writer thread ended once the subscriber went away"
        );
    }

    #[test]
    fn a_terminal_whose_input_is_closed_takes_no_more_input() {
        let terminal = start(
            Uuid::new_v4(),
            &default_shell().expect("a shell"),
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(|_| true),
        )
        .expect("a shell starts");
        terminal.shared.close_input();
        let refused = terminal
            .send_input(b"echo late\r".to_vec())
            .expect_err("a terminal whose input is closed takes none");
        assert_eq!(refused.code(), "not_found");
        terminal.begin_close();
        terminal.finish_close(Instant::now() + CLOSE_GRACE);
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
