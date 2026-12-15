//! Open an `https` address in the operator's default browser (ADR-0094).
//!
//! Windows hands the address to the shell's URL association with
//! `ShellExecuteExW` and the handler's default verb, the documented way to
//! open a URL.
//! Linux and other Unix systems run `/usr/bin/xdg-open` with the address as
//! one argument. Neither route starts a command shell, and neither parses the
//! address as a command line. A started browser is not supervised: it belongs
//! to the operator's desktop session, not to OMGCode.

use std::time::Duration;

/// Longest address handed to a browser, in bytes.
pub const MAX_ADDRESS_LEN: usize = 8 * 1024;

/// Longest time [`open_https_address`] waits for the Windows shell to finish
/// the hand-off. A URL handler that hangs must not hold the caller, which may
/// own a sign-in slot and must still observe its own cancellation and deadline.
pub const HAND_OFF_WAIT: Duration = Duration::from_secs(5);

/// How often the hand-off wait checks the caller's stop condition.
#[cfg(any(windows, test))]
const STOP_POLL: Duration = Duration::from_millis(50);

/// How far the hand-off got before [`open_https_address`] returned.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handoff {
    /// The Windows shell accepted the address, or `xdg-open` was started.
    Done,
    /// The Windows shell had not finished within [`HAND_OFF_WAIT`], or the
    /// caller's stop condition held first. The call continues on its own
    /// thread and its outcome is not reported, so the browser may or may not
    /// open.
    Pending,
}

/// Why an address was not handed to a browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserError {
    /// The address is not an `https` URL of at most [`MAX_ADDRESS_LEN`] bytes
    /// drawn from RFC 3986 URI characters.
    InvalidAddress,
    /// No browser could be started for the address.
    LaunchFailed,
    /// An earlier Windows hand-off is still inside the shell call, so a URL
    /// handler appears to be hung. Only one hand-off thread runs at a time.
    /// Elsewhere, four launchers that no thread could reap are still running.
    Busy,
}

/// Set while a Windows hand-off thread is inside the shell call, so a hung
/// URL handler holds one thread for the process, not one per retry.
#[cfg(any(windows, test))]
static HAND_OFF_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The one hand-off thread's claim on [`HAND_OFF_RUNNING`]. Dropping it,
/// including when the thread unwinds or is never started, releases it.
#[cfg(any(windows, test))]
struct HandOffSlot;

#[cfg(any(windows, test))]
impl HandOffSlot {
    fn claim() -> Option<Self> {
        use std::sync::atomic::Ordering;
        HAND_OFF_RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

#[cfg(any(windows, test))]
impl Drop for HandOffSlot {
    fn drop(&mut self) {
        HAND_OFF_RUNNING.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Open `address` in the default browser.
///
/// Only an `https://` address made of RFC 3986 URI characters is accepted,
/// so a caller's already-encoded URL cannot be mistaken for a file path, a
/// second argument, or a different scheme. The caller remains responsible
/// for checking that the address points where it should.
///
/// On Windows the shell call runs on a dedicated thread that initializes COM
/// for it, and this function waits at most [`HAND_OFF_WAIT`] for its result,
/// checking `stop` every 50 ms so a caller's cancellation ends the wait
/// promptly. After either it returns [`Handoff::Pending`] and leaves the
/// thread to finish on its own: the thread holds only its copy of the address,
/// and no OMGCode lock, so a hung URL handler keeps that one thread alive and
/// nothing else. While that thread is still in the shell call, a new Windows
/// hand-off is refused as [`BrowserError::Busy`] instead of starting another.
/// `stop` is not consulted on Unix, where `xdg-open` is started without
/// waiting.
///
/// # Errors
///
/// [`BrowserError::InvalidAddress`] for a refused address,
/// [`BrowserError::Busy`] while an earlier Windows hand-off is still running,
/// and [`BrowserError::LaunchFailed`] when the shell or `xdg-open` could not
/// be started or reported failure.
pub fn open_https_address(address: &str, stop: &dyn Fn() -> bool) -> Result<Handoff, BrowserError> {
    if !is_plain_https(address) {
        return Err(BrowserError::InvalidAddress);
    }
    launch(address, stop)
}

fn is_plain_https(address: &str) -> bool {
    address.len() <= MAX_ADDRESS_LEN
        && address
            .strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty())
        && address.bytes().all(is_uri_byte)
}

/// RFC 3986 unreserved and reserved characters and `%`. Quotes, spaces,
/// backslashes, and control or non-ASCII bytes must arrive percent-encoded.
fn is_uri_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&byte)
}

#[cfg(windows)]
fn launch(address: &str, stop: &dyn Fn() -> bool) -> Result<Handoff, BrowserError> {
    let slot = HandOffSlot::claim().ok_or(BrowserError::Busy)?;
    let file: Vec<u16> = address.encode_utf16().chain(std::iter::once(0)).collect();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    // A new thread owns its COM apartment, so the caller's apartment (the
    // desktop shell's UI thread, a runtime worker, or the CLI's main thread)
    // is never changed. Its join handle is dropped on purpose: the result
    // arrives through the channel, and a thread still in the shell call after
    // HAND_OFF_WAIT is left to finish (see `open_https_address`).
    std::thread::Builder::new()
        .name("omgcode-browser".to_owned())
        .spawn(move || {
            // The slot is released when this closure ends, or is dropped
            // unrun if the thread cannot be started.
            let _slot = slot;
            // After a Pending return nobody receives; that outcome is
            // documented as unreported, so a failed send is ignored.
            let _ = sender.send(shell_open(&file));
        })
        .map_err(|_| BrowserError::LaunchFailed)?;
    await_handoff(&receiver, HAND_OFF_WAIT, stop)
}

/// Wait at most `wait` for a hand-off result, ending early once `stop`
/// holds. A sender dropped without a result means the shell thread panicked.
#[cfg(any(windows, test))]
fn await_handoff(
    receiver: &std::sync::mpsc::Receiver<Result<(), BrowserError>>,
    wait: Duration,
    stop: &dyn Fn() -> bool,
) -> Result<Handoff, BrowserError> {
    use std::sync::mpsc::RecvTimeoutError;
    let deadline = std::time::Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() || stop() {
            return Ok(Handoff::Pending);
        }
        match receiver.recv_timeout(left.min(STOP_POLL)) {
            Ok(result) => return result.map(|()| Handoff::Done),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(BrowserError::LaunchFailed),
        }
    }
}

/// Open the NUL-terminated UTF-16 `file` with the URL handler's default
/// verb. Must run on a thread that has not initialized COM.
#[cfg(windows)]
#[allow(unsafe_code)]
fn shell_open(file: &[u16]) -> Result<(), BrowserError> {
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    if file.last() != Some(&0) {
        return Err(BrowserError::InvalidAddress);
    }
    let size =
        u32::try_from(size_of::<SHELLEXECUTEINFOW>()).map_err(|_| BrowserError::LaunchFailed)?;
    let mode = u32::try_from(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
        .map_err(|_| BrowserError::LaunchFailed)?;
    // Microsoft documents that ShellExecuteEx may activate shell extensions
    // through COM, so the thread initializes a single-threaded apartment
    // with OLE1 DDE disabled first.
    // SAFETY: the reserved argument must be null, and this thread is new, so
    // no earlier initialization in another mode can conflict.
    let initialized = unsafe { CoInitializeEx(std::ptr::null(), mode) };
    if initialized < 0 {
        return Err(BrowserError::LaunchFailed);
    }
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size,
        // NOASYNC waits for the hand-off to finish before this thread ends;
        // FLAG_NO_UI reports failure instead of showing a dialog.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        // A null verb uses the handler's default verb, then `open`, so a
        // handler without an `open` verb still works.
        lpVerb: std::ptr::null(),
        lpFile: file.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: `info` is a fully initialized SHELLEXECUTEINFOW whose cbSize is
    // its own size. `lpFile` points to NUL-terminated UTF-16 that outlives
    // the call, and the verb and the other pointers and handles are null. Without
    // SEE_MASK_NOCLOSEPROCESS no process handle is returned, so nothing needs
    // closing afterwards.
    let opened = unsafe { ShellExecuteExW(&mut info) };
    // SAFETY: balances the successful CoInitializeEx above (S_OK or S_FALSE)
    // on the same thread, after the last COM use.
    unsafe { CoUninitialize() };
    if opened == 0 {
        Err(BrowserError::LaunchFailed)
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn launcher_command(program: &str, address: &str) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(program);
    command
        .arg(address)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        // A group of its own, so a Ctrl-C at the terminal's foreground group
        // does not reach the launcher or the browser it starts.
        .process_group(0);
    command
}

#[cfg(not(windows))]
fn launch(address: &str, _stop: &dyn Fn() -> bool) -> Result<Handoff, BrowserError> {
    let reservation = admit_launch()?;
    let child = launcher_command("/usr/bin/xdg-open", address)
        .spawn()
        .map_err(|_| BrowserError::LaunchFailed)?;
    reap(
        child,
        |reaper| {
            std::thread::Builder::new()
                .name("omgcode-browser".to_owned())
                .spawn(reaper)
                .map(|_| ())
        },
        LAUNCHER_GRACE,
        reservation,
    );
    Ok(Handoff::Done)
}

/// How long the launch waits for `xdg-open` itself when no reaper thread can
/// be started. It normally hands the address on and exits well within this.
#[cfg(not(windows))]
const LAUNCHER_GRACE: Duration = Duration::from_secs(2);

/// Launchers that no reaper thread holds, and the launches admitted that
/// may still add one. Together at most [`MAX_HELD`].
#[cfg(not(windows))]
struct Held {
    /// Those that had not exited within the grace period of a launch that
    /// could start no thread.
    children: Vec<std::process::Child>,
    /// Launches admitted whose launcher is not yet reaped or held.
    reserved: usize,
}

#[cfg(not(windows))]
static HELD: std::sync::Mutex<Held> = std::sync::Mutex::new(Held {
    children: Vec::new(),
    reserved: 0,
});

/// How many unreaped launchers, held or reserved, a launch may leave.
#[cfg(not(windows))]
const MAX_HELD: usize = 4;

#[cfg(not(windows))]
fn held() -> std::sync::MutexGuard<'static, Held> {
    HELD.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Reap every held launcher that has exited, without waiting. One still
/// running, or whose state cannot be read now, stays held for the next sweep.
#[cfg(not(windows))]
fn reap_held() {
    held()
        .children
        .retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
}

/// One admitted launch's slot in [`HELD`]. Dropping it releases the slot; a
/// launcher that must be held takes the slot over through [`Self::hold`].
#[cfg(not(windows))]
#[must_use]
struct Reservation {
    active: bool,
}

#[cfg(not(windows))]
impl Reservation {
    /// Hold `child` in this slot, in one step under the lock.
    fn hold(mut self, child: std::process::Child) {
        let mut list = held();
        list.children.push(child);
        list.reserved = list.reserved.saturating_sub(1);
        self.active = false;
    }
}

#[cfg(not(windows))]
impl Drop for Reservation {
    fn drop(&mut self) {
        if self.active {
            let mut list = held();
            list.reserved = list.reserved.saturating_sub(1);
        }
    }
}

/// Admit a launch by reserving its slot, or refuse it with `Busy` while
/// [`MAX_HELD`] launchers are held or reserved. The check and the
/// reservation happen under one lock, so concurrent launches cannot together
/// hold more than [`MAX_HELD`].
#[cfg(not(windows))]
fn admit_launch() -> Result<Reservation, BrowserError> {
    let mut list = held();
    list.children
        .retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
    if list.children.len().saturating_add(list.reserved) >= MAX_HELD {
        return Err(BrowserError::Busy);
    }
    list.reserved = list.reserved.saturating_add(1);
    Ok(Reservation { active: true })
}

/// Reap the launcher so it does not linger as a zombie. Its exit status is
/// not reported: xdg-open returns once it has handed the address on, and the
/// browser's own outcome is not observable here. `start` runs the reaper on a
/// thread of its own. When no thread can be started the child is still held
/// here, since a `Child` is not reaped when it is dropped, and is polled for
/// at most `grace`, so the launch never waits without bound. A launcher that
/// has not exited by then, or whose state cannot be read, is left running
/// rather than killed (where `xdg-open` executes the browser in its own
/// process, killing it would close the browser) and is kept in [`HELD`] in
/// the slot `reservation` holds; otherwise the slot is released.
/// Each later launch reaps the held launchers that have exited, and the next
/// reaper thread that starts takes the rest and waits for them too. When no
/// thread can start and no launch follows, nothing in OMGCode can wait for a
/// held launcher, so one that exits stays a zombie until OMGCode exits: an
/// accepted cost, bounded by [`MAX_HELD`], of neither blocking the launch nor
/// killing what may be the browser.
#[cfg(not(windows))]
fn reap(
    child: std::process::Child,
    start: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    grace: Duration,
    reservation: Reservation,
) {
    use std::sync::{Arc, Mutex, PoisonError};
    reap_held();
    let slot = Arc::new(Mutex::new(Some(child)));
    let own = Arc::clone(&slot);
    let reaper: Box<dyn FnOnce() + Send> = Box::new(move || {
        let taken = own.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(mut child) = taken {
            let _status = child.wait();
        }
        // Adopt the launchers no earlier thread could wait for. They are
        // taken out first, so the lock is not held while waiting.
        let adopted = std::mem::take(&mut held().children);
        for mut child in adopted {
            let _status = child.wait();
        }
    });
    if start(reaper).is_err() {
        let taken = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(mut child) = taken {
            let end = std::time::Instant::now() + grace;
            loop {
                match child.try_wait() {
                    Ok(Some(_status)) => return,
                    Ok(None) if std::time::Instant::now() < end => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            reservation.hold(child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes the tests that use the process-wide [`HELD`] list.
    #[cfg(not(windows))]
    static HELD_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(not(windows))]
    fn held_tests() -> std::sync::MutexGuard<'static, ()> {
        HELD_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(not(windows))]
    #[test]
    #[allow(unsafe_code)]
    fn the_launcher_runs_in_its_own_process_group() {
        let mut child = launcher_command("/bin/sleep", "5")
            .spawn()
            .expect("spawn a harmless program");
        let pid = child.id() as libc::pid_t;
        // SAFETY: `getpgid` only reads the process table for a child this
        // test has not yet reaped.
        let (group, own) = unsafe { (libc::getpgid(pid), libc::getpgid(0)) };
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(group, pid);
        assert_ne!(group, own);
    }

    /// A launcher whose reaper thread cannot start is still reaped: a zombie
    /// still answers signal 0, a reaped process does not.
    #[cfg(not(windows))]
    #[test]
    #[allow(unsafe_code)]
    fn the_launcher_is_reaped_when_no_reaper_thread_can_start() {
        let _serial = held_tests();
        let child = launcher_command("/bin/true", "unused")
            .spawn()
            .expect("spawn a harmless program");
        let pid = child.id() as libc::pid_t;
        reap(
            child,
            |_reaper| Err(std::io::Error::other("no thread")),
            Duration::from_secs(5),
            admit_launch().expect("admitted"),
        );
        // SAFETY: signal 0 only checks whether the process exists.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        assert!(!alive, "the launcher was left unreaped");
    }

    /// When no reaper thread can start, a launcher that keeps running does
    /// not hold the launch past the grace period, and is not killed.
    #[cfg(not(windows))]
    #[test]
    #[allow(unsafe_code)]
    fn a_launcher_that_keeps_running_does_not_hold_the_launch() {
        let _serial = held_tests();
        let mut command = launcher_command("/bin/sleep", "30");
        let child = command.spawn().expect("spawn a long-running program");
        let pid = child.id() as libc::pid_t;
        let started = std::time::Instant::now();
        reap(
            child,
            |_reaper| Err(std::io::Error::other("no thread")),
            Duration::from_millis(200),
            admit_launch().expect("admitted"),
        );
        let waited = started.elapsed();
        // SAFETY: signal 0 only checks whether the process exists.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        // SAFETY: this ends the test's own child, which `reap` left running.
        let _killed = unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(
            waited < Duration::from_secs(5),
            "the launch waited {waited:?}"
        );
        assert!(alive, "the running launcher was killed");
        assert!(held_reaped_within(pid, Duration::from_secs(5)));
    }

    /// Whether the held launcher `pid` is reaped by sweeps within `limit`:
    /// it has left [`HELD`] and no longer exists, not even as a zombie.
    #[cfg(not(windows))]
    #[allow(unsafe_code)]
    fn held_reaped_within(pid: libc::pid_t, limit: Duration) -> bool {
        let end = std::time::Instant::now() + limit;
        while std::time::Instant::now() < end {
            reap_held();
            let still_held = held()
                .children
                .iter()
                .any(|child| child.id() as libc::pid_t == pid);
            // SAFETY: signal 0 only checks whether the process exists; a
            // zombie still does.
            if !still_held && unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// A launcher that outlived the grace period is held, not abandoned, and
    /// a later sweep reaps it once it exits, so it leaves no zombie.
    #[cfg(not(windows))]
    #[test]
    #[allow(unsafe_code)]
    fn a_launcher_left_running_is_reaped_by_a_later_sweep() {
        let _serial = held_tests();
        // The child blocks reading its stdin, so it runs until the test
        // closes the pipe: no timer can let it exit before `reap` polls it,
        // and a failed assertion drops the pipe, which ends it as well.
        let mut child = {
            use std::os::unix::process::CommandExt;
            std::process::Command::new("/bin/sh")
                .args(["-c", "read line"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .process_group(0)
                .spawn()
                .expect("spawn a program that waits for its release")
        };
        let pid = child.id() as libc::pid_t;
        let release = Release {
            pipe: child.stdin.take(),
            pid,
        };
        reap(
            child,
            |_reaper| Err(std::io::Error::other("no thread")),
            Duration::from_millis(20),
            admit_launch().expect("admitted"),
        );
        assert!(
            held()
                .children
                .iter()
                .any(|child| child.id() as libc::pid_t == pid),
            "the running launcher was not held"
        );

        drop(release);
        assert!(
            held_reaped_within(pid, Duration::from_secs(5)),
            "the launcher was not reaped once it exited"
        );
    }

    /// The release of a held test child that waits on its stdin. Dropping it,
    /// also when an assertion fails, closes the pipe so the child exits, then
    /// sweeps [`HELD`] for at most five seconds until the child is reaped.
    #[cfg(not(windows))]
    struct Release {
        pipe: Option<std::process::ChildStdin>,
        pid: libc::pid_t,
    }

    #[cfg(not(windows))]
    impl Drop for Release {
        fn drop(&mut self) {
            drop(self.pipe.take());
            let end = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < end {
                reap_held();
                let still_held = held()
                    .children
                    .iter()
                    .any(|child| child.id() as libc::pid_t == self.pid);
                if !still_held {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// Hold a running `sleep 30` as a launcher no thread could reap.
    #[cfg(not(windows))]
    fn hold_a_running_launcher() -> libc::pid_t {
        let child = launcher_command("/bin/sleep", "30")
            .spawn()
            .expect("spawn a long-running program");
        let pid = child.id() as libc::pid_t;
        reap(
            child,
            |_reaper| Err(std::io::Error::other("no thread")),
            Duration::ZERO,
            admit_launch().expect("admitted"),
        );
        pid
    }

    /// Whether `pid` no longer exists, not even as a zombie, within `limit`,
    /// without sweeping [`HELD`] itself.
    #[cfg(not(windows))]
    #[allow(unsafe_code)]
    fn gone_within(pid: libc::pid_t, limit: Duration) -> bool {
        let end = std::time::Instant::now() + limit;
        while std::time::Instant::now() < end {
            // SAFETY: signal 0 only checks whether the process exists.
            if unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    /// Once `MAX_HELD` launchers are held, a launch is refused before it
    /// starts anything, and is admitted again when they have been reaped.
    #[cfg(not(windows))]
    #[test]
    #[allow(unsafe_code)]
    fn a_full_held_list_refuses_the_launch() {
        let _serial = held_tests();
        let pids: Vec<_> = (0..MAX_HELD).map(|_| hold_a_running_launcher()).collect();

        assert!(matches!(admit_launch(), Err(BrowserError::Busy)));

        for pid in &pids {
            // SAFETY: this ends the test's own children, which `reap` held.
            let _killed = unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
        for pid in pids {
            assert!(held_reaped_within(pid, Duration::from_secs(5)));
        }
        assert!(admit_launch().is_ok());
    }

    /// Admission reserves its slot under the lock: reservations alone fill
    /// the list, so no further launch is admitted however they interleave,
    /// and a slot released by a normal reap admits one again.
    #[cfg(not(windows))]
    #[test]
    fn admission_reserves_its_slot_atomically() {
        let _serial = held_tests();
        let reservations: Vec<_> = (0..MAX_HELD)
            .map(|_| admit_launch().expect("admitted"))
            .collect();
        assert!(matches!(admit_launch(), Err(BrowserError::Busy)));
        drop(reservations);
        let again = admit_launch().expect("admitted once the slots are free");

        // A launcher reaped within its grace period releases its slot.
        let child = launcher_command("/bin/true", "unused")
            .spawn()
            .expect("spawn a harmless program");
        reap(
            child,
            |_reaper| Err(std::io::Error::other("no thread")),
            Duration::from_secs(5),
            again,
        );
        assert_eq!(held().reserved, 0);
    }

    /// A reaper thread that starts later takes the held launchers and waits
    /// for them, so one that exits is reaped with no further launch.
    #[cfg(not(windows))]
    #[test]
    #[allow(unsafe_code)]
    fn a_later_reaper_thread_adopts_the_held_launchers() {
        let _serial = held_tests();
        let pid = hold_a_running_launcher();
        let launcher = launcher_command("/bin/true", "unused")
            .spawn()
            .expect("spawn a harmless program");
        reap(
            launcher,
            |reaper| std::thread::Builder::new().spawn(reaper).map(|_| ()),
            LAUNCHER_GRACE,
            admit_launch().expect("admitted"),
        );
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while !held().children.is_empty() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            held().children.is_empty(),
            "the reaper thread did not adopt it"
        );

        // SAFETY: this ends the test's own child, which the thread now waits for.
        let _killed = unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(
            gone_within(pid, Duration::from_secs(5)),
            "the adopted launcher was not reaped"
        );
    }

    #[test]
    fn refuses_anything_but_a_plain_https_address() {
        let long = format!("https://example.test/?q={}", "a".repeat(MAX_ADDRESS_LEN));
        for address in [
            "",
            "https://",
            "http://example.test/",
            "HTTPS://example.test/",
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\explorer.exe",
            "https://example.test/ second-argument",
            "https://example.test/\tx",
            "https://example.test/\"x",
            "https://example.test/\\x",
            "https://example.test/<x>",
            "https://example.test/\u{e9}",
            "https://example.test/\0x",
            long.as_str(),
        ] {
            assert_eq!(
                open_https_address(address, &|| false),
                Err(BrowserError::InvalidAddress),
                "{address:?} must be refused before any launch"
            );
        }
    }

    #[test]
    fn accepts_a_long_encoded_sign_in_address() {
        // The ChatGPT authorize address is several hundred bytes of
        // percent-encoded query; a length that broke the old explorer.exe
        // route must pass validation.
        let address = format!(
            "https://auth.openai.com/api/accounts/authorize?response_type=code&state={}&redirect_uri=http%3A%2F%2F127.0.0.1%3A1455%2Fauth%2Fcallback",
            "s".repeat(600)
        );
        assert!(is_plain_https(&address));
    }

    #[test]
    fn a_hand_off_that_does_not_finish_in_time_is_pending_not_a_block() {
        // The sender stays alive and never sends, as a hung URL handler would.
        let (_sender, receiver) = std::sync::mpsc::sync_channel(1);
        let started = std::time::Instant::now();
        assert_eq!(
            await_handoff(&receiver, Duration::from_millis(50), &|| false),
            Ok(Handoff::Pending)
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the wait must end at its bound"
        );
    }

    #[test]
    fn a_finished_hand_off_reports_its_result() {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        sender.send(Ok(())).expect("the receiver is alive");
        assert_eq!(
            await_handoff(&receiver, Duration::from_secs(5), &|| false),
            Ok(Handoff::Done)
        );
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        sender
            .send(Err(BrowserError::LaunchFailed))
            .expect("the receiver is alive");
        assert_eq!(
            await_handoff(&receiver, Duration::from_secs(5), &|| false),
            Err(BrowserError::LaunchFailed)
        );
    }

    #[test]
    fn a_shell_thread_that_ends_without_a_result_is_a_failure() {
        let (sender, receiver) = std::sync::mpsc::sync_channel::<Result<(), BrowserError>>(1);
        drop(sender);
        assert_eq!(
            await_handoff(&receiver, Duration::from_secs(5), &|| false),
            Err(BrowserError::LaunchFailed)
        );
    }

    #[test]
    fn only_one_hand_off_thread_holds_the_slot_at_a_time() {
        // No other test reaches a launch, so this test alone uses the slot.
        let first = HandOffSlot::claim().expect("the slot starts free");
        assert!(
            HandOffSlot::claim().is_none(),
            "a second hand-off must not start while one is running"
        );
        drop(first);
        let again = HandOffSlot::claim().expect("dropping the claim frees the slot");
        drop(again);
    }

    #[test]
    fn a_stop_request_ends_a_stalled_hand_off_before_its_bound() {
        let (_sender, receiver) = std::sync::mpsc::sync_channel(1);
        let started = std::time::Instant::now();
        let stop_after = started + Duration::from_millis(100);
        assert_eq!(
            await_handoff(&receiver, Duration::from_secs(30), &|| {
                std::time::Instant::now() >= stop_after
            }),
            Ok(Handoff::Pending)
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a stop must end the wait well before its 30-second bound"
        );
    }
}
