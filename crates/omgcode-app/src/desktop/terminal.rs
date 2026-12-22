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
//! is dropped, which closes the pseudoconsole on Windows, and on Unix SIGHUP is
//! sent to the shell's process group, because `portable-pty`'s reader and writer
//! keep duplicates of the master descriptor and dropping ours hangs nothing up.
//! A shell still alive after [`CLOSE_GRACE`] is killed, and on Unix its whole
//! process group with it. A program that detaches from the terminal or ignores
//! the hang-up may keep running, and so may a foreground job in a process group
//! of its own; that is the behaviour of every terminal, and unlike a confined
//! `run` it is not supervised to the end of its descendants. Application
//! shutdown closes every terminal the same way.
//!
//! Output is delivered as base64, so a UTF-8 sequence split between reads
//! survives the interface and the webview's emulator decodes the stream.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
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
/// How long the sender goes on waiting for the screen's acknowledgement after
/// the shell has ended. A screen that has stopped acknowledging has stopped
/// drawing, so after this the rest of the output is dropped, the exit is
/// reported, and the terminal gives up its place.
const EXIT_CREDIT_WAIT: Duration = Duration::from_secs(5);
/// How long the sender goes on reading output after the shell has ended,
/// whatever the output does. The output normally ends with the shell, or goes
/// quiet; a descendant that keeps the pseudoterminal open and keeps writing does
/// neither, and without this bound the terminal would never report that its
/// shell ended or give up its place. What is read after the bound is dropped.
const EXIT_DRAIN_MAX: Duration = Duration::from_secs(10);
/// How often the waiter asks whether the shell has ended, on Unix, where it must
/// reap the shell inside the lock that its signallers take.
#[cfg(unix)]
const REAP_POLL: Duration = Duration::from_millis(20);
/// The two bounds on what the sender does after the shell has ended, as a value
/// so that a test can shorten them.
struct ExitBounds {
    /// How long it waits for the screen to acknowledge anything.
    credit: Duration,
    /// How long it goes on reading output at all.
    drain: Duration,
}

/// The bounds in use.
const EXIT_BOUNDS: ExitBounds = ExitBounds {
    credit: EXIT_CREDIT_WAIT,
    drain: EXIT_DRAIN_MAX,
};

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
    /// Reservations waiting for room now. A test reads it to know that a wait
    /// has begun, which no sleep can show.
    waiting: AtomicUsize,
    /// How many acknowledgements that freed something have come, so a wait can
    /// tell a screen that is making progress from one that has stopped.
    acknowledgements: AtomicU64,
}

/// Counts one waiting reservation for as long as it lives.
struct Waiting<'credit>(&'credit AtomicUsize);

impl<'credit> Waiting<'credit> {
    fn begin(counter: &'credit AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(counter)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Credit {
    fn new() -> Self {
        Self {
            outstanding: Mutex::new(0),
            changed: Condvar::new(),
            waiting: AtomicUsize::new(0),
            acknowledgements: AtomicU64::new(0),
        }
    }

    /// Count `len` more outstanding bytes, waiting while they would pass
    /// `limit`. Returns `false`, counting nothing, as soon as `stop` is true.
    /// `len` must not exceed `limit`, or the wait would never end.
    #[cfg(test)]
    fn reserve(&self, len: usize, limit: usize, stop: &dyn Fn() -> bool) -> bool {
        self.reserve_within(len, limit, stop, &|| false)
    }

    /// [`Self::reserve`] with two ways to end it, which are not alike. `closing`
    /// ends it at once, before anything is counted: a closing terminal sends
    /// nothing more. `give_up` ends only a wait for room: it is asked only when
    /// the bytes do not fit, so a piece that can be counted now is never refused
    /// because a wait elsewhere ran out.
    fn reserve_within(
        &self,
        len: usize,
        limit: usize,
        closing: &dyn Fn() -> bool,
        give_up: &dyn Fn() -> bool,
    ) -> bool {
        let mut outstanding = lock(&self.outstanding);
        // Set once the reservation has had to wait, and dropped on return.
        let mut waiting = None;
        loop {
            if closing() {
                return false;
            }
            if outstanding.saturating_add(len) <= limit {
                *outstanding = outstanding.saturating_add(len);
                return true;
            }
            if give_up() {
                return false;
            }
            waiting.get_or_insert_with(|| Waiting::begin(&self.waiting));
            // An acknowledgement wakes this; the interval is for a close.
            outstanding = self
                .changed
                .wait_timeout(outstanding, CREDIT_POLL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// How many reservations are waiting for room.
    #[cfg(test)]
    fn waiting(&self) -> usize {
        self.waiting.load(Ordering::Acquire)
    }

    /// Release `bytes`, never below zero.
    fn acknowledge(&self, bytes: usize) {
        let mut outstanding = lock(&self.outstanding);
        let before = *outstanding;
        *outstanding = before.saturating_sub(bytes);
        // Only an acknowledgement that frees something is the screen making
        // progress. One of nothing, or with nothing outstanding to acknowledge,
        // would otherwise keep a wait alive for ever.
        if *outstanding < before {
            self.acknowledgements.fetch_add(1, Ordering::AcqRel);
        }
        drop(outstanding);
        self.changed.notify_all();
    }

    /// How many acknowledgements that freed something have come. It only grows.
    fn progress(&self) -> u64 {
        self.acknowledgements.load(Ordering::Acquire)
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
    /// A handle that ends the shell where there is no process group to signal.
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// The shell's process identifier, which is its group's too. Only Unix
    /// signals the group, so only Unix keeps it.
    #[cfg(unix)]
    process_id: Option<u32>,
    /// Held by whatever signals the shell, and by the waiter around the moment
    /// it reaps the shell. Reaping frees the identifier for another process, so a
    /// signal sent after it could land on a stranger. With this lock the waiter
    /// reaps and sets `exited` as one step, and a signaller that holds it and
    /// finds `exited` unset knows the identifier still names the shell.
    #[cfg(unix)]
    reap: Mutex<()>,
    /// The shell has ended (set by the waiter).
    exited: AtomicBool,
    /// The shell's end could not be confirmed: asking about it failed. `exited`
    /// is set all the same, so that nothing signals an identifier that may be
    /// another process's by now, and this says that the shell is still not known
    /// to be gone. The two are separate on purpose: one is permission to signal,
    /// the other is what shutdown reports.
    unconfirmed: AtomicBool,
    /// Set by a failed start that could not see this shell end: the count that
    /// the waiter gives the shell back to once it has.
    straggler: Mutex<Option<Arc<AtomicUsize>>>,
    /// The sender has delivered everything it will: the terminal is over.
    finished: AtomicBool,
    /// A close or an abandon has begun: the sender stops sending output.
    closing: AtomicBool,
    /// Output sent and not yet acknowledged.
    credit: Credit,
}

impl Shared {
    /// Record that the shell has ended, which the waiter does, on Unix inside the
    /// `reap` lock. `confirmed` is false when asking about the shell failed: it is
    /// then recorded as ended, so that nothing signals its identifier, but stays
    /// not known to be gone. A failed start that counted this shell stops counting
    /// it once its end is confirmed, and never if it is not.
    fn record_end(&self, confirmed: bool) {
        if !confirmed {
            self.unconfirmed.store(true, Ordering::Release);
        }
        self.exited.store(true, Ordering::Release);
        let counter = lock(&self.straggler).take();
        if let Some(counter) = counter
            && confirmed
        {
            counter.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Whether the shell is not known to be gone: it has not ended, or its end
    /// could not be confirmed.
    fn not_known_gone(&self) -> bool {
        !self.exited.load(Ordering::Acquire) || self.unconfirmed.load(Ordering::Acquire)
    }

    /// Whether the terminal still holds a place, and still has to be found by a
    /// close or by shutdown: its sender has not finished, or its shell is not
    /// known to be gone. The sender can finish while the shell lives, if the
    /// output ends first and the status never comes, so finishing alone does not
    /// release a place or let the hub forget a terminal.
    fn keeps_a_place(&self) -> bool {
        !self.finished.load(Ordering::Acquire) || self.not_known_gone()
    }

    /// For a start that failed after its shell began: if the shell is not known
    /// to be gone, count it in `unreaped`, until the waiter sees it end, or for
    /// good if its end cannot be confirmed.
    fn count_if_not_known_gone(&self, unreaped: &Arc<AtomicUsize>) {
        let mut straggler = lock(&self.straggler);
        if !self.exited.load(Ordering::Acquire) {
            unreaped.fetch_add(1, Ordering::AcqRel);
            *straggler = Some(Arc::clone(unreaped));
        } else if self.unconfirmed.load(Ordering::Acquire) {
            unreaped.fetch_add(1, Ordering::AcqRel);
        }
    }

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
    /// goal, so a refusal carries nothing to act on. Returns whether a signal
    /// was sent, that is, whether the shell had not been reaped.
    #[cfg(unix)]
    fn signal_group(&self, signal: rustix::process::Signal) -> bool {
        let _not_reaped_meanwhile = lock(&self.reap);
        if self.exited.load(Ordering::Acquire) {
            // Reaped: its identifier may be another group's by now.
            return false;
        }
        match self.process_id {
            Some(_) => {
                signal_process_group(self.process_id, signal);
                true
            }
            None => false,
        }
    }

    /// Send the hang-up a closed terminal window sends: SIGHUP to the shell's
    /// process group on Unix. Windows has no such signal, and closing the
    /// pseudoconsole is its hang-up.
    fn hang_up_group(&self) {
        #[cfg(unix)]
        self.signal_group(rustix::process::Signal::HUP);
    }

    /// End a shell that outlived the hang-up. On Unix that is its whole process
    /// group, since the shell is its group's leader, signalled while the shell is
    /// known not to have been reaped. The killer is for a shell with no process
    /// group to signal: it holds a bare identifier on Unix, which is not safe to
    /// use once the shell may have been reaped.
    fn kill(&self) {
        #[cfg(unix)]
        if self.process_id.is_some() {
            self.signal_group(rustix::process::Signal::KILL);
            return;
        }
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

    /// The first half of ending a terminal whose start failed: a close that does
    /// not drop the master side. Dropping it closes a Windows pseudoconsole, which
    /// can wait for its output to be read, and a terminal that failed to start may
    /// have no reader to read it. The waiter drops the master once the shell has
    /// ended, as it does for any shell, and that wait is not the start's.
    fn begin_abort(&self) {
        self.shared.closing.store(true, Ordering::Release);
        self.shared.credit.wake();
        self.shared.close_input();
        self.shared.hang_up_group();
    }

    /// The second half: wait for the shell until `deadline`, kill it if it is
    /// still there and wait for the waiter to record that it has ended, and join
    /// the threads for a bounded time.
    ///
    /// Several closes of one terminal can run at once (the operator's, and
    /// shutdown's), and only one of them gets the thread handles. Each of them
    /// waits for the end of the shell itself, so none returns just after it
    /// sent the kill, before the shell has been seen to end.
    fn finish_close(&self, deadline: Instant) {
        let ended = || self.shared.exited.load(Ordering::Acquire);
        while !ended() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        if !ended() {
            self.shared.kill();
            // A killed shell is reaped within moments; a shell that is not is
            // one the system will not end, and is left to be reported.
            let reaped = Instant::now() + CLOSE_GRACE;
            while !ended() && Instant::now() < reaped {
                std::thread::sleep(POLL);
            }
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
            .filter(|terminal| terminal.shared.keeps_a_place())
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
///
/// A start that fails after its shell began, and cannot confirm the shell gone
/// within a second, hands it to a thread that reaps it and is counted in
/// `unreaped` until that thread has. Shutdown waits for that count within its
/// grace period, and reports what is left, so an unconfirmed cleanup is never
/// reported as a finished one.
#[derive(Default)]
pub(super) struct TerminalHub {
    state: Mutex<HubState>,
    gate: RwLock<()>,
    /// Shells of failed starts that no one has yet confirmed gone. Each still
    /// holds a place, since its shell may be running.
    unreaped: Arc<AtomicUsize>,
    /// Shutdowns waiting for `unreaped` to clear. A test reads it to know that a
    /// shutdown has begun that wait, which no pause can show.
    reaper_waiters: AtomicUsize,
    /// Shutdowns at the gate: waiting for it or about to. A test reads it to
    /// know that a shutdown has reached the gate, which no pause can show.
    closers_at_gate: AtomicUsize,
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
            .retain(|_, terminal| terminal.shared.keeps_a_place());
        if self.places_taken(&state) >= MAX_TERMINALS {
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

    /// How many places are taken: terminals open now, starts in progress, and
    /// shells of failed starts that are not yet confirmed gone. A shell that is
    /// still running holds its place whichever way its start ended, so a fifth
    /// cannot be started beside four while one of them is only presumed dead.
    fn places_taken(&self, state: &HubState) -> usize {
        state
            .occupied()
            .saturating_add(self.unreaped.load(Ordering::Acquire))
    }

    /// How many places are taken now (see [`Self::places_taken`]).
    fn open_count(&self) -> usize {
        self.places_taken(&lock(&self.state))
    }

    fn get(&self, id: Uuid) -> Option<Arc<Terminal>> {
        lock(&self.state).live.get(&id).cloned()
    }

    fn take(&self, id: Uuid) -> Option<Arc<Terminal>> {
        lock(&self.state).live.remove(&id)
    }

    /// Close the terminal `id`, giving its shell `grace` to end after the
    /// hang-up. An unknown or already closed terminal is not an error.
    ///
    /// The terminal stays in the hub until its shell has ended. So it still
    /// counts against [`MAX_TERMINALS`], and no shell beyond the limit runs
    /// while it dies, and [`Self::close_all`] still finds it and waits for it.
    /// A second close of the same terminal waits for the shell too, instead of
    /// returning while it lives.
    fn close(&self, id: Uuid, grace: Duration) {
        let Some(terminal) = self.get(id) else {
            return;
        };
        terminal.begin_close();
        terminal.finish_close(Instant::now() + grace);
        // Forgotten only once its shell has ended: a terminal that is not
        // finished still counts. One the system would not end stays, where
        // shutdown finds it and reports it.
        if !terminal.shared.not_known_gone() {
            self.take(id);
        }
    }

    /// Refuse anything more and close every terminal together, so the bound is
    /// one grace period and not one per terminal. It first waits, through the
    /// gate, for every start under way, so each of their terminals is among
    /// those it closes (see the type's documentation).
    ///
    /// Returns how many shells are not confirmed gone: terminals whose shell
    /// outlived its kill and the grace period, and shells of failed starts that
    /// are still unreaped after it.
    pub(super) fn close_all(&self) -> usize {
        self.close_all_within(CLOSE_GRACE)
    }

    /// [`Self::close_all`] with the grace period given.
    fn close_all_within(&self, grace: Duration) -> usize {
        self.closers_at_gate.fetch_add(1, Ordering::AcqRel);
        // The terminals stay listed while they are closed, so a close, or a
        // second shutdown, that comes meanwhile finds them and waits for their
        // shells too, and none is counted gone while its shell lives.
        let terminals: Vec<(Uuid, Arc<Terminal>)> = {
            let _no_start_in_progress = self.gate.write().unwrap_or_else(PoisonError::into_inner);
            self.closers_at_gate.fetch_sub(1, Ordering::AcqRel);
            let mut state = lock(&self.state);
            state.closed = true;
            state
                .live
                .iter()
                .map(|(id, terminal)| (*id, Arc::clone(terminal)))
                .collect()
        };
        for (_, terminal) in &terminals {
            terminal.begin_close();
        }
        let deadline = Instant::now() + grace;
        for (_, terminal) in &terminals {
            terminal.finish_close(deadline);
        }
        // Forgotten only now, and only those whose shells are known to be gone:
        // one that is not stays listed, for the next close or shutdown to find.
        {
            let mut state = lock(&self.state);
            for (id, terminal) in &terminals {
                if !terminal.shared.not_known_gone() {
                    state.live.remove(id);
                }
            }
        }
        // A failed start's shell that its start could not confirm gone is given
        // the rest of the same grace period to be reaped.
        if self.unreaped.load(Ordering::Acquire) > 0 {
            self.reaper_waiters.fetch_add(1, Ordering::AcqRel);
            while self.unreaped.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
                std::thread::sleep(POLL);
            }
            self.reaper_waiters.fetch_sub(1, Ordering::AcqRel);
        }
        let shells_alive = terminals
            .iter()
            .filter(|(_, terminal)| terminal.shared.not_known_gone())
            .count();
        shells_alive.saturating_add(self.unreaped.load(Ordering::Acquire))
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
    /// workspace is not registered here; `terminal_unavailable` for a review
    /// session, whose folder holds untrusted pull request content (ADR-0144);
    /// `cancelled` when the operator does not confirm; `busy`, `control`, or
    /// `internal`.
    pub fn terminal_open(
        &self,
        request: TerminalOpenRequest,
        prompt: &dyn SettingsPrompt,
        sink: TerminalEventSink,
    ) -> Result<TerminalOpened, DesktopError> {
        let size = pty_size(request.rows, request.cols)?;
        let folder = self.session_folder(request.session_id)?;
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
        // The dialog can stay open as long as the operator likes, and the folder
        // was read before it. `portable-pty` starts a shell in the home folder,
        // without an error, when its working folder is not a directory, so the
        // registration and the folder are read again: the shell starts in the
        // folder the operator confirmed, or not at all. This narrows the window
        // to the spawn; it cannot close it, because the folder is resolved by
        // the spawn itself.
        if self.session_folder(request.session_id)? != folder || !folder.is_dir() {
            return Err(start_failed());
        }
        // The dialog can take as long as the operator likes, so the place is
        // taken only now. A close that has begun since refuses it here.
        let admission = self.inner.terminals.admit()?;
        let id = Uuid::new_v4();
        let terminal = start(
            &self.inner.terminals.unreaped,
            id,
            &shell,
            &folder,
            size,
            sink,
        )?;
        if let Err(terminal) = admission.insert(id, terminal) {
            // Not expected while the admission holds the shutdown gate. If it
            // happens, end the shell here, before the admission is dropped, so
            // no shell outlives a shutdown that has returned.
            abort_started(&terminal, &self.inner.terminals.unreaped);
            return Err(closing());
        }
        Ok(TerminalOpened {
            terminal_id: id,
            shell: display_safe_line(&shell.program.to_string_lossy()),
            folder: display_safe_line(&folder.to_string_lossy()),
        })
    }

    /// The session's registered workspace folder, checked against the identity
    /// the registration recorded. The settings store it opens is the settings
    /// lock, which is released on return: a dialog can wait for a long time.
    fn session_folder(&self, session_id: Uuid) -> Result<PathBuf, DesktopError> {
        let Some((store, workspace_id)) = self.session_workspace(SessionRequest { session_id })?
        else {
            // A review's folder is not a registered workspace, and no terminal
            // starts in it, open or closed.
            if self.inner.is_review_session(session_id)? {
                return Err(DesktopError::terminal_unavailable());
            }
            return Err(DesktopError::unknown_workspace());
        };
        workspace_folder(&store, workspace_id)
            .map(simplified)
            .map_err(|error| DesktopError::from_entries(&error))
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
        self.inner.terminals.close(request.terminal_id, CLOSE_GRACE);
        Ok(())
    }
}

impl Inner {
    /// Close every terminal. Called by [`DesktopService::shutdown`]. Returns how
    /// many shells are not confirmed gone.
    pub(super) fn close_terminals(&self) -> usize {
        self.terminals.close_all()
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

/// End a terminal whose start failed after its shell began, and
/// count the shell in `unreaped` if its end was not seen, so that shutdown
/// reports it.
fn abort_started(terminal: &Terminal, unreaped: &Arc<AtomicUsize>) {
    terminal.begin_abort();
    // The terminal never worked, so there is no grace to give: the shell is
    // killed at once, and its end waited for.
    terminal.finish_close(Instant::now());
    terminal.shared.count_if_not_known_gone(unreaped);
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
/// zombie, and is counted in `unreaped` until that thread has: shutdown waits
/// for that count and reports what is left of it, so the cleanup that could not
/// be confirmed here is not mistaken for one that was. If no thread can be had
/// for the reaping the shell stays counted, since nothing will ever reap it.
/// Returns whether the shell was confirmed gone.
fn end_unstarted(child: Box<dyn Child + Send + Sync>, unreaped: &Arc<AtomicUsize>) -> bool {
    end_unstarted_within(child, CLOSE_GRACE, unreaped, |work| {
        std::thread::Builder::new()
            .name("omgcode-terminal-reap".to_owned())
            .spawn(work)
    })
}

/// [`end_unstarted`] with the grace period and the way to make the reaping
/// thread given, so a test can reach the paths that a real shell does not.
fn end_unstarted_within(
    mut child: Box<dyn Child + Send + Sync>,
    grace: Duration,
    unreaped: &Arc<AtomicUsize>,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
) -> bool {
    #[cfg(unix)]
    signal_process_group(child.process_id(), rustix::process::Signal::KILL);
    // A shell that already ended is the goal.
    drop(child.kill());
    let deadline = Instant::now() + grace;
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
    unreaped.fetch_add(1, Ordering::AcqRel);
    let counted = Arc::clone(unreaped);
    // A `spawn` that fails drops the closure and the child with it, which does
    // not wait for the process; the count then stays, as it should.
    let _ = spawn(Box::new(move || {
        // A wait that fails has not confirmed the end, so the shell stays counted.
        if child.wait().is_ok() {
            counted.fetch_sub(1, Ordering::AcqRel);
        }
    }));
    false
}

/// Start `shell` in `folder` on a new pseudoterminal and its four threads.
fn start(
    unreaped: &Arc<AtomicUsize>,
    id: Uuid,
    shell: &ShellSpec,
    folder: &Path,
    size: PtySize,
    sink: TerminalEventSink,
) -> Result<Arc<Terminal>, DesktopError> {
    start_with(
        unreaped,
        id,
        shell,
        folder,
        size,
        sink,
        |master, _process_id| {
            master
                .try_clone_reader()
                .ok()
                .and_then(|reader| master.take_writer().ok().map(|writer| (reader, writer)))
        },
    )
}

/// [`start`] with the opening of the reader and writer given, so a test can
/// make it fail after the shell has started. `open_streams` is told the shell's
/// process identifier too, and returns `None` when it fails.
fn start_with(
    unreaped: &Arc<AtomicUsize>,
    id: Uuid,
    shell: &ShellSpec,
    folder: &Path,
    size: PtySize,
    sink: TerminalEventSink,
    open_streams: impl FnOnce(&dyn MasterPty, Option<u32>) -> Option<Streams>,
) -> Result<Arc<Terminal>, DesktopError> {
    // On Windows the next call tries to load an optional `conpty.dll` by name.
    // Both programs set this limit when they start; it is set again here so
    // that no caller can start a terminal without it (ADR-0180).
    omgcode_platform::library_search::restrict_to_system_folder().map_err(|_| start_failed())?;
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
        end_unstarted(child, unreaped);
        return Err(start_failed());
    };
    let (input_in, input_out) = mpsc::sync_channel::<Vec<u8>>(INPUT_QUEUE);
    let shared = Arc::new(Shared {
        master: Mutex::new(Some(master)),
        input: Mutex::new(Some(input_in)),
        killer: Mutex::new(child.clone_killer()),
        #[cfg(unix)]
        process_id: child.process_id(),
        #[cfg(unix)]
        reap: Mutex::new(()),
        exited: AtomicBool::new(false),
        unconfirmed: AtomicBool::new(false),
        straggler: Mutex::new(None),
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
    // The waiter first, and with the child kept where this function can get it
    // back: if no thread can be had, nothing else would wait for the shell, and
    // the shell would outlive this failed start and then stay a zombie.
    let waiter_shared = Arc::clone(&shared);
    let waiter = match hand_child_to_thread(
        |work| spawn("wait", work),
        child,
        move |child| wait_loop(child, &waiter_shared, &status_in),
    ) {
        Ok(handle) => handle,
        Err(child) => {
            if let Some(child) = child {
                end_unstarted(child, unreaped);
            }
            return Err(start_failed());
        }
    };
    let sender_shared = Arc::clone(&shared);
    let threads = [
        spawn("read", Box::new(move || read_loop(reader, &output_in))),
        spawn("write", Box::new(move || write_loop(writer, &input_out))),
        spawn(
            "send",
            Box::new(move || {
                send_loop(
                    id,
                    &output_out,
                    &status_out,
                    &sink,
                    &sender_shared,
                    &EXIT_BOUNDS,
                );
            }),
        ),
    ];
    let mut handles = Vec::with_capacity(threads.len() + 1);
    handles.push(waiter);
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
        // A thread could not start, so the terminal would not work: end it, and
        // count its shell if the end could not be seen.
        abort_started(&terminal, unreaped);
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

/// Run `work` on the thread `spawn` makes, handing it `child`; or, when no
/// thread can be made, give the child back, so the caller can still end and
/// reap it. The child waits in a slot that the thread empties first thing, which
/// is how it survives a `spawn` that drops the closure it was given.
fn hand_child_to_thread(
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    child: Box<dyn Child + Send + Sync>,
    work: impl FnOnce(Box<dyn Child + Send + Sync>) + Send + 'static,
) -> Result<JoinHandle<()>, Option<Box<dyn Child + Send + Sync>>> {
    let slot = Arc::new(Mutex::new(Some(child)));
    let thread_slot = Arc::clone(&slot);
    let started = spawn(Box::new(move || {
        // Emptied before the work starts, so the lock is not held through it.
        let child = lock(&thread_slot).take();
        if let Some(child) = child {
            work(child);
        }
    }));
    started.map_err(|_| lock(&slot).take())
}

/// Wait for the shell, then hang up. On Windows the pseudoconsole outlives the
/// shell, so the output only ends once the master side is dropped.
fn wait_loop(
    mut child: Box<dyn Child + Send + Sync>,
    shared: &Shared,
    status: &mpsc::Sender<Option<u32>>,
) {
    let code = reap(child.as_mut(), shared);
    shared.hang_up();
    // The receiver is gone only after the terminal ended, when nobody needs
    // the status, so a failed send reports nothing.
    let _ = status.send(code);
}

/// Wait for the shell to end, reap it, and set `exited`, as one step to anything
/// that signals it (see [`Shared::reap`]). Returns its exit code, when the
/// system reported one.
///
/// Unix: asks without blocking, inside the lock, and sleeps outside it, because
/// a blocking wait would reap before the lock could be taken and leave a window
/// in which the shell's identifier is free but `exited` is not yet set.
#[cfg(unix)]
fn reap(child: &mut (dyn Child + Send + Sync), shared: &Shared) -> Option<u32> {
    loop {
        {
            let _signallers_wait = lock(&shared.reap);
            let status = child.try_wait();
            // `Ok(None)` is a shell that is still running. An error means it
            // cannot be asked about: it is recorded as ended, so that nothing
            // signals an identifier that may be reused, but not as confirmed.
            if !matches!(status, Ok(None)) {
                shared.record_end(status.is_ok());
                return status.ok().flatten().map(|result| result.exit_code());
            }
        }
        std::thread::sleep(REAP_POLL);
    }
}

/// Windows: a process handle that is open is never reused for another process,
/// and nothing signals by bare identifier, so a blocking wait is enough.
#[cfg(not(unix))]
fn reap(child: &mut (dyn Child + Send + Sync), shared: &Shared) -> Option<u32> {
    let waited = child.wait();
    shared.record_end(waited.is_ok());
    waited.ok().map(|result| result.exit_code())
}

/// Whether the sender has read output for long enough after the shell ended.
/// The first look that finds the shell ended starts the count; before that there
/// is no end to it. Output that never goes quiet, from a descendant that keeps
/// the pseudoterminal open, does not stop it.
fn drain_over(
    exited: bool,
    first_seen: &Cell<Option<Instant>>,
    now: Instant,
    bound: Duration,
) -> bool {
    if !exited {
        return false;
    }
    let since = first_seen.get().unwrap_or_else(|| {
        first_seen.set(Some(now));
        now
    });
    now.saturating_duration_since(since) >= bound
}

/// Whether the sender has waited long enough for the screen's acknowledgement
/// now that the shell has ended. The count starts at the first look that finds
/// the shell ended, and starts again whenever the screen has acknowledged
/// something since the last look (`progress` has grown), so a screen that is
/// slow but moving is never cut off and one that has stopped is, `bound` after
/// it did. Before the shell has ended the wait has no end, which is what a
/// screen that is merely slow is owed.
fn credit_wait_over(
    exited: bool,
    progress: u64,
    last_look: &Cell<Option<(u64, Instant)>>,
    now: Instant,
    bound: Duration,
) -> bool {
    if !exited {
        return false;
    }
    let (seen, since) = match last_look.get() {
        Some((seen, since)) if seen == progress => (seen, since),
        // The first look, or the screen has moved since the last one.
        _ => (progress, now),
    };
    last_look.set(Some((seen, since)));
    now.saturating_duration_since(since) >= bound
}

/// Send the output to the subscriber, throttled, and then the exit.
fn send_loop(
    id: Uuid,
    output: &Receiver<Vec<u8>>,
    status: &Receiver<Option<u32>>,
    sink: &TerminalEventSink,
    shared: &Shared,
    bounds: &ExitBounds,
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
    // Where the screen stood when it was last looked at after the shell had
    // ended, for the bound on waiting for it.
    let exit_seen = Cell::new(None);
    // When the shell was first seen to have ended, for the bound on reading
    // output after that.
    let drain_started = Cell::new(None);
    loop {
        // Output that never goes quiet does not keep the terminal open for ever:
        // a descendant can hold the pseudoterminal and keep writing after its
        // shell has gone, and what it writes after the bound is dropped.
        if drain_over(
            shared.exited.load(Ordering::Acquire),
            &drain_started,
            Instant::now(),
            bounds.drain,
        ) {
            break;
        }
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
            // the shell when the screen stops keeping up. A close ends the
            // reservation. A screen that stays silent after the shell has ended
            // is given up on, but only when there is no room: it is not drawing,
            // and the terminal would hold its place for ever, yet a piece that
            // fits is still sent.
            let closing = || shared.closing.load(Ordering::Acquire);
            // The drain deadline ends a wait for room as well: acknowledgements that
            // free too little keep restarting the screen's own wait, and must not
            // keep the terminal open past the time output is read at all.
            let give_up = || {
                let exited = shared.exited.load(Ordering::Acquire);
                credit_wait_over(
                    exited,
                    shared.credit.progress(),
                    &exit_seen,
                    Instant::now(),
                    bounds.credit,
                ) || drain_over(exited, &drain_started, Instant::now(), bounds.drain)
            };
            if !shared
                .credit
                .reserve_within(piece.len(), MAX_OUTSTANDING_BYTES, &closing, &give_up)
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

    /// Wait for `check` to hold, for as long as a loaded machine could need. The
    /// wait is for a state a thread signals, never a stand-in for an order.
    fn wait_until(what: &str, check: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !check() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(POLL);
        }
    }

    /// Stops a waiting reservation when it is dropped, so a test that fails
    /// while the reservation waits still leaves a thread its scope can join.
    struct ReleaseOnDrop<'test> {
        stop: &'test AtomicBool,
        credit: &'test Credit,
    }

    impl Drop for ReleaseOnDrop<'_> {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            self.credit.wake();
        }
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
            let _release = ReleaseOnDrop {
                stop: &stop,
                credit: &credit,
            };
            let waiter = scope.spawn(|| credit.reserve(1, 100, &|| stop.load(Ordering::Acquire)));
            // The credit counts a reservation once it has had to wait, so this
            // is the wait having begun, not a guess that it has.
            wait_until("the reservation to wait", || credit.waiting() == 1);
            assert!(!waiter.is_finished(), "it waits at the bound");
            stop.store(true, Ordering::Release);
            credit.wake();
            assert!(
                !waiter.join().expect("the waiter ends"),
                "it counted nothing"
            );
        });
        assert_eq!(*lock(&credit.outstanding), 100);
        assert_eq!(credit.waiting(), 0, "a finished wait is not counted");
    }

    #[test]
    fn an_acknowledgement_releases_a_waiting_reservation() {
        let credit = Credit::new();
        let never = || false;
        assert!(credit.reserve(100, 100, &never));
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let _release = ReleaseOnDrop {
                stop: &stop,
                credit: &credit,
            };
            let waiter = scope.spawn(|| credit.reserve(30, 100, &|| stop.load(Ordering::Acquire)));
            wait_until("the reservation to wait", || credit.waiting() == 1);
            credit.acknowledge(50);
            // Bounded, and stoppable by the guard above: a release that never
            // came fails here instead of hanging the test binary.
            wait_until("the acknowledgement to release it", || waiter.is_finished());
            assert!(waiter.join().expect("the waiter ends"));
        });
        assert_eq!(*lock(&credit.outstanding), 80);
    }

    #[test]
    fn the_wait_for_credit_has_an_end_only_after_the_shell_has_ended_and_the_screen_stopped() {
        let bound = Duration::from_secs(5);
        let second = Duration::from_secs(1);
        let look = Cell::new(None);
        let start = Instant::now();
        // A shell that is still running is owed the wait however long it takes.
        assert!(!credit_wait_over(false, 0, &look, start, bound));
        assert!(!credit_wait_over(
            false,
            0,
            &look,
            start + bound * 10,
            bound
        ));
        assert_eq!(look.get(), None, "nothing counted while it ran");
        // Once it has ended, the count starts at the first look.
        assert!(!credit_wait_over(true, 0, &look, start, bound));
        assert_eq!(look.get(), Some((0, start)));
        assert!(!credit_wait_over(
            true,
            0,
            &look,
            start + bound - second,
            bound
        ));
        // A screen that acknowledged something has not stopped: the count starts
        // again from the look that saw it.
        let moved = start + bound - second;
        assert!(!credit_wait_over(true, 1, &look, moved, bound));
        assert_eq!(look.get(), Some((1, moved)));
        assert!(
            !credit_wait_over(true, 1, &look, start + bound, bound),
            "the first bound has run out, but the screen moved since"
        );
        assert!(!credit_wait_over(
            true,
            1,
            &look,
            moved + bound - second,
            bound
        ));
        // One that then says nothing for the whole bound is given up on, counted
        // from when it last moved.
        assert!(credit_wait_over(true, 1, &look, moved + bound, bound));
        assert_eq!(
            look.get(),
            Some((1, moved)),
            "the start is not moved by a look"
        );
    }

    /// Only an acknowledgement that frees something counts as the screen making
    /// progress: sending does not, nor does an acknowledgement of nothing, nor one
    /// with nothing outstanding to acknowledge.
    #[test]
    fn only_an_acknowledgement_that_frees_something_counts_as_progress() {
        let credit = Credit::new();
        assert_eq!(credit.progress(), 0);
        assert!(credit.reserve(10, 100, &|| false));
        assert_eq!(credit.progress(), 0, "sending is not the screen's progress");
        credit.acknowledge(10);
        assert_eq!(credit.progress(), 1);
        credit.acknowledge(0);
        assert_eq!(
            credit.progress(),
            1,
            "an acknowledgement of nothing is not progress"
        );
        credit.acknowledge(5);
        assert_eq!(credit.progress(), 1, "nor is one with nothing outstanding");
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
        std::thread::scope(|scope| {
            let closer = scope.spawn(|| hub.close_all());
            // Shutdown is at the gate, or about to take it, while the admission
            // is held. It counts itself before it asks for the gate, so this is
            // the state itself, not a pause that probably let it get there.
            wait_until("shutdown to reach the gate", || {
                hub.closers_at_gate.load(Ordering::Acquire) == 1
            });
            // From here a shutdown that did not wait would close the hub within
            // moments, and a gate that works cannot be taken for writing.
            assert!(
                hub.gate.try_write().is_err(),
                "a start in progress holds the gate"
            );
            assert!(!hub.is_closed(), "shutdown did not wait for the start");
            drop(held);
            assert_eq!(
                closer.join().expect("shutdown returns once it ended"),
                0,
                "no shell was left"
            );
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
            &Arc::default(),
            id,
            &shell,
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(|_| true),
        )
        .expect("a shell starts");
        let shared = Arc::clone(&terminal.shared);
        std::thread::scope(|scope| {
            let closer = scope.spawn(|| hub.close_all());
            // Shutdown has reached the gate while the admission, and the shell
            // that has no place in the hub yet, are still held.
            wait_until("shutdown to reach the gate", || {
                hub.closers_at_gate.load(Ordering::Acquire) == 1
            });
            assert!(
                hub.gate.try_write().is_err(),
                "the start between its shell and the hub holds the gate"
            );
            assert!(
                admission.insert(id, terminal).is_ok(),
                "the hub has not closed while the admission holds the gate"
            );
            drop(admission);
            assert_eq!(
                closer
                    .join()
                    .expect("shutdown returns once it has closed it"),
                0,
                "no shell was left"
            );
        });
        assert!(
            shared.exited.load(Ordering::Acquire),
            "the shell had ended when shutdown returned"
        );
    }

    /// What a [`FakeChild`] says when it is asked whether it has ended.
    #[derive(Clone, Copy, Debug)]
    enum Answer {
        Running,
        Failed,
        Ended,
    }

    /// A child that is not a process, for the paths of the cleanup that a real
    /// shell does not take: one that does not end in time, one that cannot be
    /// asked, and a reaper that cannot start. `try_wait` gives its answers in
    /// order and repeats the last; `wait` says it was called and then blocks
    /// until the test lets it return.
    #[derive(Debug)]
    struct FakeChild {
        answers: Mutex<std::collections::VecDeque<Answer>>,
        waited: Mutex<mpsc::Sender<()>>,
        release: Mutex<mpsc::Receiver<()>>,
        /// Whether `wait` succeeds once it is let go.
        wait_succeeds: bool,
    }

    #[derive(Debug)]
    struct FakeKiller;

    impl ChildKiller for FakeKiller {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(FakeKiller)
        }
    }

    impl ChildKiller for FakeChild {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(FakeKiller)
        }
    }

    impl Child for FakeChild {
        fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
            let mut answers = lock(&self.answers);
            let answer = if answers.len() > 1 {
                answers.pop_front()
            } else {
                answers.front().copied()
            };
            match answer.unwrap_or(Answer::Running) {
                Answer::Running => Ok(None),
                Answer::Failed => Err(std::io::Error::other("it cannot be asked")),
                Answer::Ended => Ok(Some(portable_pty::ExitStatus::with_exit_code(0))),
            }
        }

        fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
            let _ = lock(&self.waited).send(());
            let _ = lock(&self.release).recv();
            if self.wait_succeeds {
                Ok(portable_pty::ExitStatus::with_exit_code(0))
            } else {
                Err(std::io::Error::other("it cannot be waited for"))
            }
        }

        fn process_id(&self) -> Option<u32> {
            None
        }

        #[cfg(windows)]
        fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
            None
        }
    }

    /// A [`FakeChild`], the channel that says its `wait` was called, and the one
    /// that lets that `wait` return.
    fn fake_child(
        answers: &[Answer],
    ) -> (
        Box<dyn Child + Send + Sync>,
        mpsc::Receiver<()>,
        mpsc::Sender<()>,
    ) {
        fake_child_waiting(answers, true)
    }

    /// A [`FakeChild`] whose `wait` succeeds or fails, as given.
    fn fake_child_waiting(
        answers: &[Answer],
        wait_succeeds: bool,
    ) -> (
        Box<dyn Child + Send + Sync>,
        mpsc::Receiver<()>,
        mpsc::Sender<()>,
    ) {
        let (waited, was_waited) = mpsc::channel();
        let (release_it, release) = mpsc::channel();
        let child = FakeChild {
            answers: Mutex::new(answers.iter().copied().collect()),
            waited: Mutex::new(waited),
            release: Mutex::new(release),
            wait_succeeds,
        };
        (Box::new(child), was_waited, release_it)
    }

    fn real_thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>> {
        std::thread::Builder::new().spawn(work)
    }

    /// A shell that is still there when the grace period ends, and one that
    /// cannot be asked about, take the same way out: a thread reaps it, it is
    /// counted until that thread has, and the start reports no confirmation.
    #[test]
    fn a_shell_not_confirmed_gone_is_counted_until_a_thread_has_reaped_it() {
        for answers in [&[Answer::Running][..], &[Answer::Failed][..]] {
            let (child, waited, release) = fake_child(answers);
            let unreaped = Arc::new(AtomicUsize::new(0));
            let confirmed =
                end_unstarted_within(child, Duration::from_millis(30), &unreaped, real_thread);
            assert!(!confirmed, "{answers:?} is not a confirmation");
            // The reaper has the child and is waiting on it, and the count says so.
            waited
                .recv_timeout(Duration::from_secs(20))
                .expect("the reaper waited on the child");
            assert_eq!(unreaped.load(Ordering::Acquire), 1, "{answers:?}");
            release.send(()).expect("the reaper is still there");
            wait_until("the reaper to finish", || {
                unreaped.load(Ordering::Acquire) == 0
            });
        }
    }

    #[test]
    fn a_shell_that_ends_while_it_is_waited_for_is_confirmed_and_not_counted() {
        let (child, waited, _release) =
            fake_child(&[Answer::Running, Answer::Running, Answer::Ended]);
        let unreaped = Arc::new(AtomicUsize::new(0));
        assert!(end_unstarted_within(
            child,
            Duration::from_secs(20),
            &unreaped,
            real_thread
        ));
        assert_eq!(unreaped.load(Ordering::Acquire), 0);
        assert!(
            matches!(
                waited.try_recv(),
                Err(mpsc::TryRecvError::Disconnected | mpsc::TryRecvError::Empty)
            ),
            "no reaper had anything to wait for"
        );
    }

    /// When not even a reaping thread can be had the child is dropped, which
    /// does not wait for it, and nothing will ever confirm it gone: it stays
    /// counted, which is what shutdown then reports.
    #[test]
    fn a_shell_that_cannot_even_be_handed_to_a_reaper_stays_counted() {
        let (child, _waited, _release) = fake_child(&[Answer::Running]);
        let unreaped = Arc::new(AtomicUsize::new(0));
        let confirmed = end_unstarted_within(
            child,
            Duration::from_millis(30),
            &unreaped,
            |work: Box<dyn FnOnce() + Send>| {
                drop(work);
                Err(std::io::Error::other("no thread could be made"))
            },
        );
        assert!(!confirmed);
        assert_eq!(unreaped.load(Ordering::Acquire), 1);
    }

    /// A reaping thread whose wait fails has not confirmed the shell gone, so the
    /// shell stays counted, which is what shutdown then reports.
    #[test]
    fn a_reaper_whose_wait_fails_leaves_the_shell_counted() {
        let (child, waited, release) = fake_child_waiting(&[Answer::Running], false);
        let unreaped = Arc::new(AtomicUsize::new(0));
        let confirmed =
            end_unstarted_within(child, Duration::from_millis(30), &unreaped, real_thread);
        assert!(!confirmed);
        waited
            .recv_timeout(Duration::from_secs(20))
            .expect("the reaper waited on the child");
        release.send(()).expect("the reaper is still there");
        // The wait has failed once the reaper has gone: look until it has.
        wait_until("the reaper to end", || release.send(()).is_err());
        assert_eq!(
            unreaped.load(Ordering::Acquire),
            1,
            "a wait that failed confirmed nothing"
        );
    }

    /// A terminal whose start failed because a thread would not start is ended
    /// the same way as any other, and a shell that its end cannot be seen of is
    /// counted until the waiter sees it, and for good if the waiter cannot
    /// confirm it. A stand-in terminal whose killer does nothing is such a shell.
    #[test]
    fn a_failed_start_counts_a_shell_whose_end_it_could_not_see() {
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        let terminal = Terminal {
            shared: Arc::clone(&shared),
            threads: Mutex::new(Vec::new()),
        };
        let unreaped = Arc::new(AtomicUsize::new(0));
        abort_started(&terminal, &unreaped);
        assert_eq!(unreaped.load(Ordering::Acquire), 1, "its end was not seen");
        // The waiter sees it end, and the shell is given back.
        shared.record_end(true);
        assert_eq!(unreaped.load(Ordering::Acquire), 0);

        // Another whose end the waiter cannot confirm stays counted.
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        let terminal = Terminal {
            shared: Arc::clone(&shared),
            threads: Mutex::new(Vec::new()),
        };
        abort_started(&terminal, &unreaped);
        assert_eq!(unreaped.load(Ordering::Acquire), 1);
        shared.record_end(false);
        assert_eq!(
            unreaped.load(Ordering::Acquire),
            1,
            "an end that could not be confirmed is not given back"
        );

        // And one that had already ended, but unconfirmed, is counted at once.
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        shared.record_end(false);
        let terminal = Terminal {
            shared,
            threads: Mutex::new(Vec::new()),
        };
        abort_started(&terminal, &unreaped);
        assert_eq!(unreaped.load(Ordering::Acquire), 2);
    }

    /// The waiter is the one that records an end, and a shell it cannot ask
    /// about, or wait for, is recorded as ended, so that nothing signals its
    /// identifier, but not as confirmed. Unix asks without blocking and Windows
    /// waits, and each fails here in its own way, with the child let go in
    /// advance so that the wait returns at once.
    #[test]
    fn a_wait_that_fails_records_the_shell_as_ended_but_not_confirmed() {
        let (mut child, _waited, release) = fake_child_waiting(&[Answer::Failed], false);
        release.send(()).expect("the child is there");
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        let code = reap(child.as_mut(), &shared);
        assert_eq!(code, None, "there is no exit code to report");
        assert!(
            shared.exited.load(Ordering::Acquire),
            "nothing may signal it"
        );
        assert!(shared.not_known_gone(), "but it is not known to be gone");
        // A shell whose end was seen is the other case.
        let (mut child, _waited, release) = fake_child_waiting(&[Answer::Ended], true);
        release.send(()).expect("the child is there");
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        assert_eq!(reap(child.as_mut(), &shared), Some(0));
        assert!(shared.exited.load(Ordering::Acquire));
        assert!(!shared.not_known_gone(), "an end that was seen is known");
    }

    /// A shell whose waiter could not ask about it is recorded as ended, so that
    /// nothing signals its identifier, but it is not known to be gone: the hub
    /// keeps the terminal listed, and shutdown reports it.
    #[test]
    fn a_shell_whose_end_could_not_be_confirmed_stays_listed_and_is_reported() {
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        shared.record_end(false);
        assert!(
            shared.exited.load(Ordering::Acquire),
            "no signal may follow"
        );
        assert!(shared.not_known_gone(), "but it is not known to be gone");
        let hub = TerminalHub::default();
        let id = Uuid::new_v4();
        let admission = hub.admit().expect("a place");
        let terminal = Arc::new(Terminal {
            shared,
            threads: Mutex::new(Vec::new()),
        });
        assert!(admission.insert(id, terminal).is_ok(), "the hub is open");
        drop(admission);
        hub.close(id, Duration::from_millis(20));
        assert!(
            hub.get(id).is_some(),
            "a shell not known to be gone is not forgotten"
        );
        assert_eq!(
            hub.close_all_within(Duration::from_millis(20)),
            1,
            "and shutdown reports it"
        );
    }

    /// Output that is never quiet, from a descendant that keeps the
    /// pseudoterminal open and keeps writing after its shell has ended, and a
    /// screen that has stopped acknowledging: the sender must still report the
    /// exit and finish, so that the terminal gives up its place. The sender runs
    /// against the channels a real one has, with its bounds shortened.
    #[test]
    fn output_that_never_goes_quiet_does_not_hold_a_finished_shell_open() {
        let (output_in, output_out) = mpsc::sync_channel::<Vec<u8>>(OUTPUT_QUEUE);
        let (status_in, status_out) = mpsc::channel::<Option<u32>>();
        status_in.send(Some(3)).expect("the status is taken");
        let events = Arc::new(Mutex::new(Vec::<TerminalEvent>::new()));
        let sink_events = Arc::clone(&events);
        let sink: TerminalEventSink = Box::new(move |event| {
            lock(&sink_events).push(event.clone());
            true
        });
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        shared.record_end(true);
        // A screen that has stopped acknowledging: all the credit is used.
        assert!(
            shared
                .credit
                .reserve(MAX_OUTSTANDING_BYTES, MAX_OUTSTANDING_BYTES, &|| false)
        );
        let bounds = ExitBounds {
            credit: Duration::from_millis(30),
            drain: Duration::from_millis(200),
        };
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            // Ends the writing source if a check below fails, so the scope ends.
            let _stop_feeding = StopFeeding(&stop);
            scope.spawn(|| {
                while !stop.load(Ordering::Acquire) {
                    if output_in.send(vec![b'y'; 64]).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
            // The receivers move into the sender, as they do in a real start;
            // the rest is borrowed.
            let (sink, shared, bounds) = (&sink, &shared, &bounds);
            let sender = scope.spawn(move || {
                send_loop(Uuid::nil(), &output_out, &status_out, sink, shared, bounds);
            });
            wait_until(
                "the sender to end although the output never stopped",
                || sender.is_finished(),
            );
            sender.join().expect("the sender ends");
        });
        let seen = lock(&events);
        assert!(
            matches!(
                seen.last(),
                Some(TerminalEvent::Exited { code: Some(3), .. })
            ),
            "the exit is reported, last"
        );
        assert_eq!(
            seen.iter()
                .filter(|event| matches!(event, TerminalEvent::Exited { .. }))
                .count(),
            1,
            "and once"
        );
        assert!(
            shared.finished.load(Ordering::Acquire),
            "the place is given up"
        );
    }

    /// A screen that acknowledges, but never enough: each acknowledgement frees a
    /// byte and the next send takes it back, so credit never has room for the
    /// piece and every acknowledgement restarts the screen's own wait. The drain
    /// deadline must still end the wait, and with it the terminal.
    #[test]
    fn acknowledgements_that_free_too_little_do_not_hold_a_finished_shell_open() {
        let (output_in, output_out) = mpsc::sync_channel::<Vec<u8>>(OUTPUT_QUEUE);
        let (status_in, status_out) = mpsc::channel::<Option<u32>>();
        status_in.send(Some(0)).expect("the status is taken");
        let events = Arc::new(Mutex::new(Vec::<TerminalEvent>::new()));
        let sink_events = Arc::clone(&events);
        let sink: TerminalEventSink = Box::new(move |event| {
            lock(&sink_events).push(event.clone());
            true
        });
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        shared.record_end(true);
        assert!(
            shared
                .credit
                .reserve(MAX_OUTSTANDING_BYTES, MAX_OUTSTANDING_BYTES, &|| false)
        );
        // One piece, which needs room that never comes.
        output_in
            .send(vec![b'y'; MAX_EVENT_BYTES])
            .expect("the output is taken");
        let bounds = ExitBounds {
            credit: Duration::from_millis(100),
            drain: Duration::from_millis(300),
        };
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let _stop_acknowledging = StopFeeding(&stop);
            // Frees a byte and takes it back, over and over, faster than the
            // screen's wait runs out.
            scope.spawn(|| {
                while !stop.load(Ordering::Acquire) {
                    shared.credit.acknowledge(1);
                    let _ = shared.credit.reserve(1, MAX_OUTSTANDING_BYTES, &|| false);
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            let (sink, shared, bounds) = (&sink, &shared, &bounds);
            let sender = scope.spawn(move || {
                send_loop(Uuid::nil(), &output_out, &status_out, sink, shared, bounds);
            });
            wait_until(
                "the sender to end although the screen kept acknowledging",
                || sender.is_finished(),
            );
            sender.join().expect("the sender ends");
        });
        let seen = lock(&events);
        assert!(
            matches!(
                seen.last(),
                Some(TerminalEvent::Exited { code: Some(0), .. })
            ),
            "the exit is reported, last"
        );
        assert!(
            shared.finished.load(Ordering::Acquire),
            "the place is given up"
        );
    }

    /// Stops a writing source when dropped.
    struct StopFeeding<'test>(&'test AtomicBool);

    impl Drop for StopFeeding<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn the_drain_after_a_shell_ends_has_an_end_whatever_the_output_does() {
        let bound = Duration::from_secs(10);
        let first_seen = Cell::new(None);
        let start = Instant::now();
        assert!(!drain_over(false, &first_seen, start + bound * 3, bound));
        assert_eq!(first_seen.get(), None, "nothing counted while it ran");
        assert!(!drain_over(true, &first_seen, start, bound));
        assert!(!drain_over(
            true,
            &first_seen,
            start + bound - Duration::from_millis(1),
            bound
        ));
        assert!(drain_over(true, &first_seen, start + bound, bound));
        assert_eq!(
            first_seen.get(),
            Some(start),
            "a look does not move the start"
        );
    }

    /// The sender can finish while the shell lives, if the output ends first and
    /// the status never comes. Finishing alone then must not release the place or
    /// let a later start forget the terminal, or shutdown would miss the shell.
    #[test]
    fn a_terminal_whose_sender_finished_but_whose_shell_lives_is_not_forgotten() {
        let hub = TerminalHub::default();
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        shared.finished.store(true, Ordering::Release);
        let id = Uuid::new_v4();
        let admission = hub.admit().expect("a place");
        let terminal = Arc::new(Terminal {
            shared: Arc::clone(&shared),
            threads: Mutex::new(Vec::new()),
        });
        assert!(admission.insert(id, terminal).is_ok(), "the hub is open");
        drop(admission);
        assert_eq!(hub.open_count(), 1, "the shell lives, so the place is held");
        drop(hub.admit().expect("a place"));
        assert!(hub.get(id).is_some(), "a later start did not forget it");
        // Once the shell is known gone, the place is given back and it is forgotten.
        shared.record_end(true);
        assert_eq!(hub.open_count(), 0);
        drop(hub.admit().expect("a place"));
        assert!(hub.get(id).is_none());
    }

    #[test]
    fn shutdown_reports_a_terminal_whose_sender_finished_while_its_shell_lives() {
        let hub = TerminalHub::default();
        let (killed, _was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        shared.finished.store(true, Ordering::Release);
        let admission = hub.admit().expect("a place");
        let terminal = Arc::new(Terminal {
            shared,
            threads: Mutex::new(Vec::new()),
        });
        assert!(admission.insert(Uuid::new_v4(), terminal).is_ok());
        drop(admission);
        assert_eq!(
            hub.close_all_within(Duration::from_millis(20)),
            1,
            "the shell was not ended, and shutdown says so"
        );
    }

    /// Ends the shell of a stand-in terminal when dropped, so that a shutdown
    /// that waits for it returns even if a check in the test fails.
    struct EndOnDrop(Arc<Shared>);

    impl Drop for EndOnDrop {
        fn drop(&mut self) {
            self.0.record_end(true);
        }
    }

    /// Shutdown leaves a terminal in the hub while it closes it, so a close, or a
    /// second shutdown, that comes meanwhile finds it, kills the shell, and waits
    /// for the end too, and a terminal whose shell has not been seen to end is
    /// never forgotten. The stand-in's shell does not end until the test says so.
    #[test]
    fn shutdown_keeps_a_terminal_listed_until_its_shell_is_gone() {
        let hub = TerminalHub::default();
        let (killed, was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        let id = Uuid::new_v4();
        let admission = hub.admit().expect("a place");
        let terminal = Arc::new(Terminal {
            shared: Arc::clone(&shared),
            threads: Mutex::new(Vec::new()),
        });
        assert!(admission.insert(id, terminal).is_ok(), "the hub is open");
        drop(admission);
        std::thread::scope(|scope| {
            let _ends_the_shell = EndOnDrop(Arc::clone(&shared));
            // The first shutdown has a long grace period and waits for a shell
            // that does not end by itself.
            let first = scope.spawn(|| hub.close_all_within(Duration::from_secs(120)));
            wait_until("the first shutdown to begin closing", || {
                shared.closing.load(Ordering::Acquire)
            });
            assert_eq!(hub.open_count(), 1, "it still counts while it is closed");
            assert!(hub.get(id).is_some(), "and is still found");
            // A second shutdown finds it, kills the shell, and reports it, since
            // it does not end.
            let second = hub.close_all_within(Duration::from_millis(20));
            assert_eq!(second, 1, "the second shutdown reports the shell");
            assert!(
                was_killed.try_recv().is_ok(),
                "and it was the one that killed it"
            );
            // A close of that terminal finds it too, and does not forget it.
            hub.close(id, Duration::from_millis(20));
            assert!(
                hub.get(id).is_some(),
                "a shell not known to be gone is not forgotten"
            );
            // The shell ends: the first shutdown, which waited for it, returns
            // and reports nothing.
            shared.record_end(true);
            assert_eq!(first.join().expect("the first shutdown ends"), 0);
        });
        assert!(hub.get(id).is_none(), "forgotten once its shell was gone");
    }

    /// A wait that ran out must not refuse what fits: the give-up ends only a wait
    /// for room, and a close ends a reservation at once.
    #[test]
    fn giving_up_a_wait_for_room_never_refuses_a_piece_that_fits() {
        let credit = Credit::new();
        let never = || false;
        let always = || true;
        // Room, and the wait has run out: the piece is still counted.
        assert!(credit.reserve_within(10, 100, &never, &always));
        assert_eq!(*lock(&credit.outstanding), 10);
        // No room, and the wait has run out: refused, and nothing counted.
        assert!(!credit.reserve_within(95, 100, &never, &always));
        assert_eq!(*lock(&credit.outstanding), 10);
        // A close ends it before anything is counted, room or not.
        assert!(!credit.reserve_within(1, 100, &always, &never));
        assert_eq!(*lock(&credit.outstanding), 10);
        // The ordinary case: room, and nothing wrong.
        assert!(credit.reserve_within(90, 100, &never, &never));
        assert_eq!(*lock(&credit.outstanding), 100);
    }

    /// A shell whose failed start could not confirm it gone still holds its
    /// place, so no fifth shell starts beside four while one is only presumed
    /// dead, and the place comes back once it is confirmed.
    #[test]
    fn an_unconfirmed_failed_start_keeps_its_place_until_the_shell_is_gone() {
        let hub = TerminalHub::default();
        hub.unreaped.fetch_add(1, Ordering::AcqRel);
        let held: Vec<_> = (0..MAX_TERMINALS - 1)
            .map(|_| hub.admit().expect("a place within the limit"))
            .collect();
        assert_eq!(hub.open_count(), MAX_TERMINALS);
        assert_eq!(
            hub.admit().err().expect("the fourth is still there").code(),
            "invalid_request"
        );
        // The reaper confirms the shell gone: the place is free again.
        hub.unreaped.fetch_sub(1, Ordering::AcqRel);
        assert!(hub.admit().is_ok());
        drop(held);
    }

    /// A terminal that failed to start may have no reader, and dropping the
    /// master side of a Windows pseudoconsole can wait for its output to be read.
    /// Ending it must therefore leave the master to the waiter, which drops it
    /// once the shell has ended. The stand-in's shell never ends here.
    #[test]
    fn ending_a_failed_start_does_not_drop_the_master_side() {
        let pair = native_pty_system()
            .openpty(pty_size(24, 80).expect("a size"))
            .expect("a pseudoterminal");
        drop(pair.slave);
        let (killed, was_killed) = mpsc::channel();
        let shared = shared_with_master(
            Box::new(RecordingKiller(Mutex::new(killed))),
            Some(pair.master),
        );
        let terminal = Terminal {
            shared: Arc::clone(&shared),
            threads: Mutex::new(Vec::new()),
        };
        let unreaped = Arc::new(AtomicUsize::new(0));
        abort_started(&terminal, &unreaped);
        assert!(
            was_killed.try_recv().is_ok(),
            "the shell is killed at once, with no grace"
        );
        assert!(
            lock(&shared.master).is_some(),
            "the master side was dropped before the shell ended"
        );
        // The shell ends, and the waiter's hang-up is what drops it.
        shared.record_end(true);
        shared.hang_up();
        assert!(lock(&shared.master).is_none());
    }

    /// Shutdown gives an unreaped shell the rest of its grace period, and
    /// reports it only if it is still there after that.
    #[test]
    fn shutdown_waits_for_an_unreaped_shell_and_reports_one_that_stays() {
        let hub = TerminalHub::default();
        hub.unreaped.fetch_add(1, Ordering::AcqRel);
        let reported = std::thread::scope(|scope| {
            let closer = scope.spawn(|| hub.close_all_within(Duration::from_secs(20)));
            // Shutdown has seen the shell and is waiting for it. Only then does
            // the reaper finish, as the thread of a failed start would, so a
            // shutdown that did not wait could not pass this.
            wait_until("shutdown to wait for the reaper", || {
                hub.reaper_waiters.load(Ordering::Acquire) == 1
            });
            hub.unreaped.fetch_sub(1, Ordering::AcqRel);
            closer.join().expect("shutdown returns")
        });
        assert_eq!(reported, 0, "the shell was reaped within the grace period");

        hub.unreaped.fetch_add(1, Ordering::AcqRel);
        let hub_for_the_second = TerminalHub {
            unreaped: Arc::clone(&hub.unreaped),
            ..TerminalHub::default()
        };
        assert_eq!(
            hub_for_the_second.close_all_within(Duration::from_millis(50)),
            1,
            "a shell still unreaped when the grace period ends is reported"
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
        let shell = shell_that_ignores_the_hang_up(&ready);
        #[cfg(not(unix))]
        let shell = default_shell().expect("a shell");
        let process = Arc::new(Mutex::new(None));
        let seen = Arc::clone(&process);
        let waiting_for = ready.clone();
        let error = start_with(
            &Arc::default(),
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
        let (child, _master) = spawn_shell();
        assert!(
            end_unstarted(child, &Arc::default()),
            "the shell was confirmed gone"
        );
    }

    /// A shell started on a pseudoterminal the way [`start_with`] does it: the
    /// child, and the master side, which has to outlive it.
    fn spawn_shell() -> (Box<dyn Child + Send + Sync>, Box<dyn MasterPty + Send>) {
        let shell = default_shell().expect("a shell");
        let pair = native_pty_system()
            .openpty(pty_size(24, 80).expect("a size"))
            .expect("a pseudoterminal");
        let mut command = CommandBuilder::new(&shell.program);
        command.args(&shell.args);
        command.cwd(std::env::temp_dir());
        let child = pair.slave.spawn_command(command).expect("a shell starts");
        drop(pair.slave);
        (child, pair.master)
    }

    /// When no thread can be had for the waiter, the child comes back, to be
    /// ended and reaped by the caller, and is not dropped with the closure that
    /// was to wait for it. This starts a real shell.
    #[test]
    fn a_waiter_that_cannot_start_gives_the_child_back() {
        let (child, _master) = spawn_shell();
        let given_back = hand_child_to_thread(
            |work| {
                drop(work);
                Err(std::io::Error::other("no thread could be made"))
            },
            child,
            |_| {},
        )
        .expect_err("the failed spawn is reported");
        let child = given_back.expect("the child was not lost with the closure");
        assert!(
            end_unstarted(child, &Arc::default()),
            "and it can still be ended and reaped"
        );
    }

    #[test]
    fn a_waiter_that_starts_is_handed_the_child() {
        let (child, _master) = spawn_shell();
        let (reported, outcome) = mpsc::channel();
        let handle = hand_child_to_thread(
            |work| std::thread::Builder::new().spawn(work),
            child,
            move |child| {
                let _ = reported.send(end_unstarted(child, &Arc::default()));
            },
        )
        .expect("a thread starts");
        assert!(
            outcome
                .recv_timeout(Duration::from_secs(20))
                .expect("the work ran with the child"),
            "the child it was handed ended"
        );
        handle.join().expect("the thread ends");
    }

    /// A shell that ignores the hang-up, and makes `ready` once it does. A
    /// signal ignored before `exec` stays ignored through it.
    #[cfg(unix)]
    fn shell_that_ignores_the_hang_up(ready: &Path) -> ShellSpec {
        ShellSpec {
            program: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".into(),
                "trap '' HUP; : > \"$1\"; exec sleep 60".into(),
                "sh".into(),
                ready.as_os_str().to_owned(),
            ],
        }
    }

    #[cfg(unix)]
    fn ready_file() -> PathBuf {
        std::env::temp_dir().join(format!("omgcode-ready-{}", Uuid::new_v4()))
    }

    /// Ends a terminal's shell when dropped, so a test that fails while a close
    /// waits for a shell that ignores the hang-up does not wait out its grace.
    #[cfg(unix)]
    struct KillOnDrop(Arc<Shared>);

    #[cfg(unix)]
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            self.0.kill();
        }
    }

    /// While a terminal is being closed its shell is still alive, so it must
    /// still count against the limit, and shutdown must still find it. A shell
    /// that ignores the hang-up keeps the close waiting for as long as the test
    /// needs to look, which no real shell would.
    #[cfg(unix)]
    #[test]
    fn a_terminal_being_closed_still_counts_and_is_still_where_shutdown_looks() {
        let ready = ready_file();
        let hub = TerminalHub::default();
        let admission = hub.admit().expect("a place");
        let id = Uuid::new_v4();
        let terminal = start(
            &Arc::default(),
            id,
            &shell_that_ignores_the_hang_up(&ready),
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(|_| true),
        )
        .expect("a shell starts");
        let shared = Arc::clone(&terminal.shared);
        assert!(admission.insert(id, terminal).is_ok(), "the hub is open");
        drop(admission);
        wait_until("the shell to ignore the hang-up", || ready.exists());
        std::thread::scope(|scope| {
            let _ends_the_shell = KillOnDrop(Arc::clone(&shared));
            let closer = scope.spawn(|| hub.close(id, Duration::from_secs(120)));
            wait_until("the close to begin", || {
                shared.closing.load(Ordering::Acquire)
            });
            assert_eq!(hub.open_count(), 1, "a terminal being closed still counts");
            assert!(hub.get(id).is_some(), "and shutdown still finds it");
            // The test ends the shell, which is what lets the close finish.
            shared.kill();
            wait_until("the close to return", || closer.is_finished());
            closer.join().expect("the close ends");
        });
        assert!(shared.exited.load(Ordering::Acquire));
        assert_eq!(hub.open_count(), 0, "forgotten once its shell had ended");
        assert!(hub.get(id).is_none());
        drop(std::fs::remove_file(&ready));
    }

    /// A killer that says when it was used, standing in for the shell.
    #[derive(Debug)]
    struct RecordingKiller(Mutex<mpsc::Sender<()>>);

    impl ChildKiller for RecordingKiller {
        fn kill(&mut self) -> std::io::Result<()> {
            let _ = lock(&self.0).send(());
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(FakeKiller)
        }
    }

    /// The shared state of a terminal that has no shell: only what a close looks
    /// at, with the killer given.
    fn shared_with(killer: Box<dyn ChildKiller + Send + Sync>) -> Arc<Shared> {
        shared_with_master(killer, None)
    }

    /// [`shared_with`] holding a master side, to see whether it is dropped.
    fn shared_with_master(
        killer: Box<dyn ChildKiller + Send + Sync>,
        master: Option<Box<dyn MasterPty + Send>>,
    ) -> Arc<Shared> {
        Arc::new(Shared {
            master: Mutex::new(master),
            input: Mutex::new(None),
            killer: Mutex::new(killer),
            #[cfg(unix)]
            process_id: None,
            #[cfg(unix)]
            reap: Mutex::new(()),
            exited: AtomicBool::new(false),
            unconfirmed: AtomicBool::new(false),
            straggler: Mutex::new(None),
            finished: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            credit: Credit::new(),
        })
    }

    /// Several closes of one terminal can run at once, and only one of them gets
    /// the thread handles. One that gets none must still not return while the
    /// shell it has just killed has not been seen to end, or the hub could forget
    /// a shell that is still dying. Here the handles are already gone, as another
    /// close took them, and the killer only says when it was used: the close must
    /// wait for the end that the test then records. A close that returns before
    /// that finds the test saying so, whatever the machine's speed.
    #[test]
    fn a_close_that_finds_no_thread_handles_still_waits_for_the_shell_to_end() {
        let (killed, was_killed) = mpsc::channel();
        let shared = shared_with(Box::new(RecordingKiller(Mutex::new(killed))));
        let terminal = Terminal {
            shared: Arc::clone(&shared),
            threads: Mutex::new(Vec::new()),
        };
        std::thread::scope(|scope| {
            let closer = scope.spawn(|| {
                // The grace period is already over, so the shell is killed at once.
                terminal.finish_close(Instant::now());
                shared.exited.load(Ordering::Acquire)
            });
            was_killed
                .recv_timeout(Duration::from_secs(20))
                .expect("the close killed the shell");
            // Give it every chance to return. A close that waits for the end does
            // not, because the end has not been recorded; one that does not wait
            // returns within moments, which is far inside this bound.
            let bound = Instant::now() + Duration::from_millis(300);
            while !closer.is_finished() && Instant::now() < bound {
                std::thread::sleep(POLL);
            }
            let returned_early = closer.is_finished();
            // The waiter records the end, as it does once the shell is reaped.
            shared.exited.store(true, Ordering::Release);
            let saw_the_end = closer.join().expect("the close returns");
            assert!(
                !returned_early,
                "the close returned before the shell had been seen to end"
            );
            assert!(saw_the_end, "and it returned once the end was recorded");
        });
    }

    /// Two closes of one terminal at once, the operator's and shutdown's, against
    /// a real shell that ignores the hang-up: the first waits, and the second
    /// kills it. Both end, and the hub ends up with nothing in it. This checks the
    /// property end to end; the stand-in test above is what pins the race.
    #[cfg(unix)]
    #[test]
    fn a_second_close_does_not_return_before_the_shell_has_ended() {
        let ready = ready_file();
        let hub = TerminalHub::default();
        let admission = hub.admit().expect("a place");
        let id = Uuid::new_v4();
        let terminal = start(
            &Arc::default(),
            id,
            &shell_that_ignores_the_hang_up(&ready),
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(|_| true),
        )
        .expect("a shell starts");
        let shared = Arc::clone(&terminal.shared);
        assert!(admission.insert(id, terminal).is_ok(), "the hub is open");
        drop(admission);
        wait_until("the shell to ignore the hang-up", || ready.exists());
        std::thread::scope(|scope| {
            let _ends_the_shell = KillOnDrop(Arc::clone(&shared));
            let first = scope.spawn(|| hub.close(id, Duration::from_secs(120)));
            wait_until("the first close to begin", || {
                shared.closing.load(Ordering::Acquire)
            });
            // Shutdown, with a short grace period: it finds the terminal, which
            // is still in the hub, kills the shell, and may return only once the
            // shell has ended, whatever the first close is doing.
            let not_ended = hub.close_all_within(Duration::from_millis(100));
            assert_eq!(not_ended, 0, "shutdown returned with the shell still dying");
            assert!(shared.exited.load(Ordering::Acquire));
            wait_until("the first close to return", || first.is_finished());
            first.join().expect("the first close ends");
        });
        assert_eq!(hub.open_count(), 0);
        drop(std::fs::remove_file(&ready));
    }

    /// The waiter reaps the shell only inside the lock a signaller takes, so
    /// while the lock is held the shell's identifier cannot have been freed for
    /// another process. The shell is ended from outside, the way a close racing
    /// the shell's own exit would see it.
    #[cfg(unix)]
    #[test]
    fn the_shell_is_not_reaped_while_a_signaller_holds_the_lock() {
        let ready = ready_file();
        let terminal = start(
            &Arc::default(),
            Uuid::new_v4(),
            &shell_that_ignores_the_hang_up(&ready),
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(|_| true),
        )
        .expect("a shell starts");
        let shared = Arc::clone(&terminal.shared);
        wait_until("the shell to ignore the hang-up", || ready.exists());
        {
            let _signaller = lock(&shared.reap);
            signal_process_group(shared.process_id, rustix::process::Signal::KILL);
            // The shell is dead but not reaped. However often the waiter looks,
            // it cannot reap while the lock is held; a safety property watched
            // over many looks, not an order inferred from a pause.
            for _ in 0..25 {
                assert!(
                    !shared.exited.load(Ordering::Acquire),
                    "the shell was reaped while a signaller held the lock"
                );
                std::thread::sleep(REAP_POLL);
            }
        }
        wait_until("the shell to be reaped once the lock is free", || {
            shared.exited.load(Ordering::Acquire)
        });
        assert!(
            !shared.signal_group(rustix::process::Signal::KILL),
            "nothing is signalled once the shell has been reaped"
        );
        terminal.begin_close();
        terminal.finish_close(Instant::now() + CLOSE_GRACE);
        drop(std::fs::remove_file(&ready));
    }

    /// The writer thread waits on the input queue, which its terminal owns, so
    /// ending a shell because its subscriber went away has to close that queue
    /// too. Otherwise the writer, and its duplicate of the master side, stay
    /// until the hub next forgets the terminal. This starts a real shell and
    /// watches the writer thread itself end, with the terminal still in hand.
    #[test]
    fn a_subscriber_that_goes_away_lets_the_writer_end() {
        // The subscriber takes output until the command the test types prints
        // its marker, and refuses from then on. The shell's startup output, and
        // the echo of what is typed, never contain the marker, so nothing but
        // that command can make the subscriber go away, and the writer has taken
        // every line it was given and is waiting for more when it does. It can
        // then end only because its queue was closed, not because a write failed.
        let seen = Arc::new(Mutex::new(Vec::<u8>::new()));
        let sink_seen = Arc::clone(&seen);
        // The command is Bourne syntax, so on Unix the shell is `sh` and not what
        // `$SHELL` names, which could be one that does not expand `$((1+1))`.
        #[cfg(unix)]
        let shell = ShellSpec {
            program: PathBuf::from("/bin/sh"),
            args: Vec::new(),
        };
        #[cfg(not(unix))]
        let shell = default_shell().expect("a shell");
        let terminal = start(
            &Arc::default(),
            Uuid::new_v4(),
            &shell,
            &std::env::temp_dir(),
            pty_size(24, 80).expect("a size"),
            Box::new(move |event| {
                let TerminalEvent::Output { data, .. } = event else {
                    return true;
                };
                let mut all = lock(&sink_seen);
                all.extend(STANDARD.decode(data).unwrap_or_default());
                !contains(&all, MARKER.as_bytes())
            }),
        )
        .expect("a shell starts");
        wait_until("the shell to print", || !lock(&seen).is_empty());
        // A Windows pseudoconsole waits for its host to answer a cursor-position
        // query before it goes on; this stands in for the webview's answer.
        #[cfg(windows)]
        terminal
            .send_input(b"\x1b[1;1R".to_vec())
            .expect("the answer is taken");
        terminal
            .send_input(print_marker().into_bytes())
            .expect("the command is taken");
        let writer_ended = || {
            lock(&terminal.threads).iter().any(|thread| {
                thread.thread().name() == Some("omgcode-terminal-write") && thread.is_finished()
            })
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while !writer_ended() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        let ended = writer_ended();
        let marker_seen = contains(&lock(&seen), MARKER.as_bytes());
        // End the shell whatever the result, so a failure leaves nothing behind.
        terminal.begin_close();
        terminal.finish_close(Instant::now() + CLOSE_GRACE);
        assert!(marker_seen, "the command printed its marker");
        assert!(
            ended,
            "the writer thread ended once the subscriber went away"
        );
    }

    /// What the test command prints, which its own echo does not contain.
    const MARKER: &str = "GONE_MARKER_2";

    /// The command line that prints [`MARKER`]: the echo of what is typed shows
    /// the arithmetic, and only running it shows the result.
    fn print_marker() -> String {
        if cfg!(windows) {
            "Write-Output ('GONE_MARKER_' + (1+1))\r".to_owned()
        } else {
            "echo \"GONE_MARKER_$((1+1))\"\n".to_owned()
        }
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[test]
    fn a_terminal_whose_input_is_closed_takes_no_more_input() {
        let terminal = start(
            &Arc::default(),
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
