//! Model Git reads that settings changes stop and wait for (ADR-0133).
//!
//! A Git read runs in a confined worker after the turn releases the settings
//! lock. Before it releases the lock, the read takes a lease: a locked file in
//! the run journal folder whose name records the settings revision that
//! admitted it. While the worker runs, a watcher stops it as soon as the saved
//! revision is no longer that one, so any configuration change, a narrowed
//! `read` or a disable followed by a restore included, stops the read. A
//! settings command that can withdraw access waits, through
//! [`super::stop_withdrawn_runs`], for every lease admitted before its change
//! to be released, and reports a read still live at its deadline as
//! unconfirmed, as it does a run.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Instant;

use uuid::Uuid;

use super::{CONTROL_POLL, RunError, WATCH_POLL, stamp};
use crate::control::{ControlError, ControlStore};
use crate::storage::{self, LockedFile, StorageError};

/// The folder below the run journal root that holds the leases.
const LEASE_DIRECTORY: &str = "git-reads";
/// The most entries the lease folder may keep after ended leases are removed.
/// Each live read holds one and a turn runs its calls one at a time, so far
/// fewer exist.
const MAX_LEASES: usize = 4096;
/// The most entries one scan examines, removed ones included, so a backlog
/// of stale leases is cleared over several settings commands rather than
/// holding one of them up.
const MAX_SCANNED: usize = 2 * MAX_LEASES;

/// How many entries a scan may examine and keep.
#[derive(Clone, Copy)]
struct ScanBounds {
    scanned: usize,
    remaining: usize,
}

const SCAN_BOUNDS: ScanBounds = ScanBounds {
    scanned: MAX_SCANNED,
    remaining: MAX_LEASES,
};

/// What a probe found at a lease.
#[derive(Debug, Eq, PartialEq)]
enum Probe {
    /// Its lock is still held.
    Live,
    /// The read ended and no file is left.
    Gone,
    /// The read ended, but its file could not be removed.
    Left,
    /// The file could not be opened before the deadline because of a sharing
    /// violation, so whether the read ended is unknown. It is reported as
    /// not observed to stop.
    Unchecked,
}

impl Probe {
    /// Whether the read must still be treated as running.
    fn held(&self) -> bool {
        matches!(self, Self::Live | Self::Unchecked)
    }
}

/// Lease handles kept open until the process exits, for workers whose
/// cleanup was unconfirmed.
static KEPT: Mutex<Vec<LockedFile>> = Mutex::new(Vec::new());

/// The lease a model Git read holds from before it releases the settings lock
/// until its worker has ended. Dropping it releases the lock and removes the
/// file.
pub(crate) struct GitReadLease {
    file: Option<LockedFile>,
    path: PathBuf,
}

impl GitReadLease {
    /// Take a lease for a read admitted under the settings in `control`. Call
    /// it while that lock is held, so no settings change can be recorded
    /// between the admission and the lease.
    ///
    /// # Errors
    ///
    /// Fails if the run journal folder or the lease file cannot be made.
    pub(crate) fn acquire(control: &ControlStore) -> Result<Self, RunError> {
        let (journal_root, _) = control.file_audit_context()?;
        let folder = journal_root.join(LEASE_DIRECTORY);
        storage::create_private_directories(&folder)?;
        let path = folder.join(lease_name(control.revision(), Uuid::new_v4()));
        let file = storage::open_locked_file(&path, true)?;
        Ok(Self {
            file: Some(file),
            path,
        })
    }

    /// Keep the lock held until this process exits, for a worker whose
    /// processes were not confirmed stopped. Settings commands then report
    /// the read as not observed to stop instead of treating it as ended.
    pub(crate) fn keep_until_exit(mut self) {
        if let Some(file) = self.file.take() {
            // Closing the handle would release the lock while the worker's
            // processes may still run, so it is held for the process's life.
            // Such workers are rare: each one already failed its cleanup.
            KEPT.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(file);
        }
    }
}

impl Drop for GitReadLease {
    fn drop(&mut self) {
        // Closing the handle releases the lock. A file left behind is
        // unlocked, so it never marks a read as live; removal is best effort.
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// `<revision>-<id>.lock`.
fn lease_name(revision: u64, id: Uuid) -> String {
    format!("{revision}-{}.lock", id.simple())
}

/// The revision and id a lease file's name records, or `None` for a name
/// this module did not write.
fn parse_lease_name(name: &str) -> Option<(u64, Uuid)> {
    let (revision, rest) = name.strip_suffix(".lock")?.split_once('-')?;
    Some((revision.parse().ok()?, Uuid::try_parse(rest).ok()?))
}

/// Run `read` and stop it when `caller` is set or when the saved settings
/// revision is no longer `admitted`. `read` receives the flag the worker
/// watches. Returns its result and whether a settings change stopped it.
///
/// The first check reads the revision itself, because the settings lock was
/// released before this starts; later checks reread the settings only when
/// the control journal changed. Settings that cannot be read stop the read;
/// another command's lock is retried on the next poll.
pub(crate) fn watch_git_read<T>(
    data_root: &Path,
    admitted: u64,
    caller: &AtomicBool,
    read: impl FnOnce(&AtomicBool) -> T,
) -> (T, bool) {
    watch(data_root, admitted, caller, &AtomicBool::new(false), read)
}

/// [`watch_git_read`], setting `checked` once the watcher has read the
/// admitted revision itself, so a test can change the settings after that.
fn watch<T>(
    data_root: &Path,
    admitted: u64,
    caller: &AtomicBool,
    checked: &AtomicBool,
    read: impl FnOnce(&AtomicBool) -> T,
) -> (T, bool) {
    let control_path = ControlStore::journal_path(data_root);
    // A caller that has already cancelled stops the run before it starts:
    // the watcher thread may not copy the flag before `read` checks `stop`.
    let stop = AtomicBool::new(caller.load(Ordering::Acquire));
    let done = AtomicBool::new(false);
    let revoked = AtomicBool::new(false);
    let output = thread::scope(|scope| {
        scope.spawn(|| {
            let mut seen = None;
            while !done.load(Ordering::SeqCst) {
                if caller.load(Ordering::Acquire) {
                    stop.store(true, Ordering::SeqCst);
                }
                match stamp(&control_path) {
                    Ok(current) if seen == Some(current) => {}
                    Ok(current) => match ControlStore::open_existing(data_root) {
                        Ok(Some(control)) if control.revision() == admitted => {
                            seen = Some(current);
                            checked.store(true, Ordering::SeqCst);
                        }
                        Err(ControlError::Busy) => {}
                        Ok(_) | Err(_) => {
                            revoked.store(true, Ordering::SeqCst);
                            stop.store(true, Ordering::SeqCst);
                            return;
                        }
                    },
                    Err(_) => {
                        revoked.store(true, Ordering::SeqCst);
                        stop.store(true, Ordering::SeqCst);
                        return;
                    }
                }
                thread::sleep(WATCH_POLL);
            }
        });
        let output = read(&stop);
        done.store(true, Ordering::SeqCst);
        output
    });
    (output, revoked.load(Ordering::SeqCst))
}

/// Wait until `until` for every lease admitted before `revision` to be
/// released. Returns the ids of the reads still live at the deadline.
pub(super) fn wait_for_git_reads(
    journal_root: &Path,
    revision: u64,
    until: Instant,
) -> Result<Vec<Uuid>, RunError> {
    wait(journal_root, revision, until, SCAN_BOUNDS, || {})
}

/// [`wait_for_git_reads`], calling `on_live` each time it finds a lease
/// still held and is about to wait, so a test can release it after that.
///
/// The scan probes each lease admitted before `revision` as it passes it, and
/// an ended one is removed then, so files left by a crash or a failed removal
/// do not accumulate. Entries that remain, a file whose removal failed
/// included, count toward `bounds.remaining`; a scan that would examine more
/// than `bounds.scanned` entries is refused rather than examined in part, and
/// the removals it made stand. Once `until` has passed, a lease is no longer
/// probed during the scan; it is kept and checked once below.
fn wait(
    journal_root: &Path,
    revision: u64,
    until: Instant,
    bounds: ScanBounds,
    mut on_live: impl FnMut(),
) -> Result<Vec<Uuid>, RunError> {
    const TOO_MANY: &str = "too many Git read leases to check";
    let folder = journal_root.join(LEASE_DIRECTORY);
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(StorageError::Io(error).into()),
    };
    let mut scanned = 0_usize;
    let mut remaining = 0_usize;
    let mut leases = Vec::new();
    for entry in entries {
        scanned += 1;
        if scanned > bounds.scanned {
            return Err(RunError::Refused(TOO_MANY));
        }
        let entry = entry.map_err(StorageError::Io)?;
        let name = entry.file_name();
        let earlier = name
            .to_str()
            .and_then(parse_lease_name)
            .filter(|(admitted, _)| *admitted < revision);
        if let Some((_, id)) = earlier {
            let path = entry.path();
            if Instant::now() >= until {
                leases.push((id, path));
            } else {
                match probe(&path, until)? {
                    Probe::Live | Probe::Unchecked => leases.push((id, path)),
                    Probe::Gone => continue,
                    Probe::Left => {}
                }
            }
        }
        remaining += 1;
        if remaining > bounds.remaining {
            return Err(RunError::Refused(TOO_MANY));
        }
    }
    let mut live = Vec::new();
    for (id, path) in leases {
        while probe(&path, until)?.held() && Instant::now() < until {
            on_live();
            thread::sleep(CONTROL_POLL);
        }
        if probe(&path, until)?.held() {
            live.push(id);
        }
    }
    Ok(live)
}

/// Probe a lease's lock. A missing file or a lock taken here means the read
/// ended; a file whose lock is taken here is then removed, since on Windows
/// the holder's own removal fails while a probe has it open. A file whose
/// removal fails is reported as left, never as live. A removal in progress
/// makes the open fail with a sharing violation, which is retried only until
/// the caller's `until`; past it the open is tried once, and a sharing
/// violation then is [`Probe::Unchecked`].
fn probe(path: &Path, until: Instant) -> Result<Probe, RunError> {
    loop {
        match storage::open_locked_file(path, false) {
            Ok(file) => {
                drop(file);
                return Ok(match fs::remove_file(path) {
                    Ok(()) => Probe::Gone,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Probe::Gone,
                    Err(_) => Probe::Left,
                });
            }
            Err(StorageError::Busy) => return Ok(Probe::Live),
            Err(StorageError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Probe::Gone);
            }
            Err(StorageError::Io(error)) if storage::is_sharing_violation(&error) => {
                if Instant::now() >= until {
                    return Ok(Probe::Unchecked);
                }
                thread::sleep(CONTROL_POLL);
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::policy::{Access, PermissionSet, WorkspaceId};

    /// A store with one registered workspace whose model may read.
    fn store(directory: &Path) -> (PathBuf, WorkspaceId) {
        let data = directory.join("data");
        let root = directory.join("dev");
        let workspace = root.join("work");
        fs::create_dir_all(&workspace).expect("workspace");
        let mut control = ControlStore::open(&data).expect("control store");
        control.set_development_root(&root, 0).expect("root");
        let id = control
            .register_workspace(&workspace, control.revision())
            .expect("register")
            .id();
        (data, id)
    }

    fn narrow_read(data: &Path, id: WorkspaceId) {
        let mut control = ControlStore::open_existing_waiting(data)
            .expect("control store")
            .expect("existing control store");
        let permissions = PermissionSet {
            read: Access::Deny,
            ..PermissionSet::default()
        };
        control
            .set_permissions(id, permissions, control.revision())
            .expect("narrow");
    }

    /// Wait, bounded, until `flag` is set by another thread.
    fn await_flag(flag: &AtomicBool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !flag.load(Ordering::SeqCst) {
            assert!(Instant::now() < until, "the flag was never set");
            thread::yield_now();
        }
    }

    #[test]
    fn lease_names_round_trip_and_foreign_names_are_ignored() {
        let id = Uuid::new_v4();
        assert_eq!(parse_lease_name(&lease_name(7, id)), Some((7, id)));
        for name in ["7.lock", "x-y.lock", "7-notauuid.lock", "7-00.txt", ""] {
            assert_eq!(parse_lease_name(name), None, "{name}");
        }
    }

    /// The watcher stops a running read when the settings change, and the
    /// settings side then sees its lease released.
    #[test]
    fn a_settings_change_stops_a_running_read_and_its_lease_is_released() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, id) = store(directory.path());
        let control = ControlStore::open(&data).expect("control store");
        let lease = GitReadLease::acquire(&control).expect("lease");
        let admitted = control.revision();
        let (journal_root, _) = control.file_audit_context().expect("context");
        drop(control);

        let started = Instant::now();
        let checked = AtomicBool::new(false);
        let (stopped, revoked) = thread::scope(|scope| {
            scope.spawn(|| {
                // Change the settings only once the watcher has confirmed
                // the admitted revision, so the stop is a later change.
                await_flag(&checked);
                narrow_read(&data, id);
            });
            watch(&data, admitted, &AtomicBool::new(false), &checked, |stop| {
                // A worker that runs until it is told to stop, bounded so a
                // broken watcher fails the test instead of hanging it.
                let until = Instant::now() + Duration::from_secs(20);
                while !stop.load(Ordering::SeqCst) && Instant::now() < until {
                    thread::sleep(Duration::from_millis(10));
                }
                stop.load(Ordering::SeqCst)
            })
        });
        assert!(stopped, "the read was not stopped");
        assert!(revoked, "the stop was not attributed to the settings");
        assert!(started.elapsed() < Duration::from_secs(10));

        let revision = ControlStore::open(&data).expect("control").revision();
        drop(lease);
        let live = wait_for_git_reads(&journal_root, revision, Instant::now()).expect("wait");
        assert!(live.is_empty(), "{live:?}");
    }

    /// A cancelled turn stops the read without counting as a settings change.
    #[test]
    fn a_caller_cancellation_stops_the_read_without_a_revocation() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, _) = store(directory.path());
        let admitted = ControlStore::open(&data).expect("control").revision();
        let cancelled = AtomicBool::new(true);
        let (stopped, revoked) = watch_git_read(&data, admitted, &cancelled, |stop| {
            let until = Instant::now() + Duration::from_secs(20);
            while !stop.load(Ordering::SeqCst) && Instant::now() < until {
                thread::sleep(Duration::from_millis(10));
            }
            stop.load(Ordering::SeqCst)
        });
        assert!(stopped);
        assert!(!revoked);
    }

    /// A caller that cancelled before the watch began is seen by the read's
    /// first check, without waiting for the watcher thread, so a worker that
    /// checks `stop` before it starts never starts.
    #[test]
    fn an_earlier_cancellation_is_set_before_the_read_begins() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, _) = store(directory.path());
        let admitted = ControlStore::open(&data).expect("control").revision();
        let cancelled = AtomicBool::new(true);
        let (seen, revoked) = watch_git_read(&data, admitted, &cancelled, |stop| {
            stop.load(Ordering::SeqCst)
        });
        assert!(seen, "the read began without the caller's cancellation");
        assert!(!revoked);
    }

    /// A read that ends on its own under unchanged settings is not revoked.
    #[test]
    fn an_unchanged_revision_lets_the_read_finish() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, _) = store(directory.path());
        let admitted = ControlStore::open(&data).expect("control").revision();
        let (value, revoked) = watch_git_read(&data, admitted, &AtomicBool::new(false), |_| {
            thread::sleep(Duration::from_millis(150));
            42
        });
        assert_eq!(value, 42);
        assert!(!revoked);
    }

    /// The settings side waits only for reads admitted before its change, and
    /// reports a read still live at the deadline.
    #[test]
    fn only_reads_admitted_before_the_change_are_waited_for() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, id) = store(directory.path());
        let control = ControlStore::open(&data).expect("control store");
        let (journal_root, _) = control.file_audit_context().expect("context");
        let before = GitReadLease::acquire(&control).expect("lease");
        drop(control);
        narrow_read(&data, id);
        let control = ControlStore::open(&data).expect("control store");
        let revision = control.revision();
        let _after = GitReadLease::acquire(&control).expect("lease after");
        drop(control);

        let live = wait_for_git_reads(
            &journal_root,
            revision,
            Instant::now() + Duration::from_millis(100),
        )
        .expect("wait");
        assert_eq!(live.len(), 1, "only the earlier read is waited for");

        // Released once the settings side is waiting on it: no read is left
        // live.
        let (waiting, waited) = std::sync::mpsc::channel();
        let waiter = thread::spawn({
            let journal_root = journal_root.clone();
            move || {
                wait(
                    &journal_root,
                    revision,
                    Instant::now() + Duration::from_secs(20),
                    SCAN_BOUNDS,
                    move || {
                        let _ = waiting.send(());
                    },
                )
            }
        });
        waited
            .recv_timeout(Duration::from_secs(20))
            .expect("the settings side never waited");
        drop(before);
        let live = waiter.join().expect("waiter").expect("wait");
        assert!(live.is_empty(), "{live:?}");
    }

    /// A settings command reports a read still live at its deadline even when
    /// no run was ever recorded.
    #[test]
    fn stop_withdrawn_runs_reports_a_live_read_as_unconfirmed() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, id) = store(directory.path());
        let control = ControlStore::open(&data).expect("control store");
        let lease = GitReadLease::acquire(&control).expect("lease");
        drop(control);
        narrow_read(&data, id);
        let withdrawn = super::super::stop_withdrawn_runs(&data, Duration::from_millis(50), &[])
            .expect("stop withdrawn runs");
        assert!(withdrawn.stopped.is_empty());
        assert!(withdrawn.unconfirmed.is_empty(), "no run was recorded");
        assert_eq!(withdrawn.unconfirmed_git_reads.len(), 1);
        drop(lease);
        let withdrawn = super::super::stop_withdrawn_runs(&data, Duration::from_millis(50), &[])
            .expect("stop withdrawn runs");
        assert!(withdrawn.unconfirmed_git_reads.is_empty(), "{withdrawn:?}");
    }

    /// Small bounds, so the tests need few files.
    const SMALL: ScanBounds = ScanBounds {
        scanned: 8,
        remaining: 3,
    };

    /// Write an unlocked lease file, as a crash or a failed removal leaves.
    fn stale(folder: &Path, revision: u64) -> PathBuf {
        let path = folder.join(lease_name(revision, Uuid::new_v4()));
        fs::write(&path, b"").expect("stale lease");
        path
    }

    fn lease_folder(directory: &Path) -> PathBuf {
        let folder = directory.join(LEASE_DIRECTORY);
        fs::create_dir_all(&folder).expect("lease folder");
        folder
    }

    fn entries(folder: &Path) -> Vec<PathBuf> {
        fs::read_dir(folder)
            .expect("lease folder")
            .map(|entry| entry.expect("entry").path())
            .collect()
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(20)
    }

    /// Unlocked lease files left by a crash or a failed removal are removed
    /// by the scan and do not count toward the bound; other entries do.
    #[test]
    fn stale_leases_are_removed_and_only_remaining_entries_are_bounded() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let folder = lease_folder(directory.path());
        for _ in 0..5 {
            stale(&folder, 1);
        }
        let newer = stale(&folder, 9);
        let live = wait(directory.path(), 5, later(), SMALL, || {}).expect("wait");
        assert!(live.is_empty(), "{live:?}");
        assert_eq!(entries(&folder), vec![newer], "only the later lease stays");

        for index in 0..SMALL.remaining {
            fs::write(folder.join(format!("other-{index}")), b"").expect("other entry");
        }
        assert!(matches!(
            wait(directory.path(), 5, later(), SMALL, || {}),
            Err(RunError::Refused(_))
        ));
    }

    /// A scan examines a bounded number of entries; the removals it made
    /// stand, so later scans clear the rest of a backlog.
    #[test]
    fn a_backlog_is_cleared_over_several_bounded_scans() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let folder = lease_folder(directory.path());
        for _ in 0..(SMALL.scanned + 4) {
            stale(&folder, 1);
        }
        assert!(matches!(
            wait(directory.path(), 5, later(), SMALL, || {}),
            Err(RunError::Refused(_))
        ));
        assert_eq!(
            entries(&folder).len(),
            4,
            "the first scan removed what it examined"
        );
        let live = wait(directory.path(), 5, later(), SMALL, || {}).expect("second scan");
        assert!(live.is_empty());
        assert!(entries(&folder).is_empty());
    }

    /// A stale lease that cannot be removed counts toward the bound, and is
    /// never reported as a live read.
    #[test]
    fn a_lease_that_cannot_be_removed_counts_toward_the_bound() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let folder = lease_folder(directory.path());
        let paths: Vec<_> = (0..=SMALL.remaining).map(|_| stale(&folder, 1)).collect();
        let Some(blocked) = block_removal(&folder, &paths) else {
            return;
        };
        assert!(matches!(
            wait(directory.path(), 5, later(), SMALL, || {}),
            Err(RunError::Refused(_))
        ));
        let bounds = ScanBounds {
            remaining: paths.len(),
            ..SMALL
        };
        let live = wait(directory.path(), 5, later(), bounds, || {}).expect("wait");
        assert!(live.is_empty(), "a left file is not a live read: {live:?}");
        assert_eq!(entries(&folder).len(), paths.len(), "no file was removed");
        drop(blocked);
    }

    /// A lease that cannot be opened because of a sharing violation is not
    /// retried past the deadline: the wait returns at once and reports it as
    /// not observed to stop.
    #[cfg(windows)]
    #[test]
    fn a_sharing_violation_past_the_deadline_is_reported_without_waiting() {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = tempfile::tempdir().expect("temporary directory");
        let folder = lease_folder(directory.path());
        let path = stale(&folder, 1);
        // A handle that shares nothing makes every other open fail with a
        // sharing violation.
        let _holder = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .expect("holder");
        let started = Instant::now();
        let live = wait(directory.path(), 5, Instant::now(), SMALL, || {}).expect("wait");
        assert_eq!(live.len(), 1, "an unchecked lease is reported");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the probe waited past the deadline: {:?}",
            started.elapsed()
        );
        let with_time = Instant::now() + Duration::from_millis(200);
        let live = wait(directory.path(), 5, with_time, SMALL, || {}).expect("wait");
        assert_eq!(live.len(), 1);
        assert!(Instant::now() < with_time + Duration::from_secs(2));
    }

    /// Make removal fail: on Windows, handles that do not share deletion; on
    /// Unix, a folder without write permission. `None` when the process can
    /// remove regardless, as root can.
    #[cfg(windows)]
    fn block_removal(_folder: &Path, paths: &[PathBuf]) -> Option<Vec<fs::File>> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ_AND_WRITE: u32 = 0x0000_0003;
        Some(
            paths
                .iter()
                .map(|path| {
                    fs::OpenOptions::new()
                        .read(true)
                        .share_mode(FILE_SHARE_READ_AND_WRITE)
                        .open(path)
                        .expect("holder")
                })
                .collect(),
        )
    }

    #[cfg(unix)]
    fn block_removal(folder: &Path, _paths: &[PathBuf]) -> Option<ReadOnly> {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o555)).expect("read-only");
        let blocked = ReadOnly(folder.to_path_buf());
        // A process that can still create an entry, such as root, can also
        // remove one, so the test cannot block removal for it.
        let probe = folder.join("write-probe");
        if fs::write(&probe, b"").is_ok() {
            let _ = fs::remove_file(&probe);
            return None;
        }
        Some(blocked)
    }

    /// Restores a folder's write permission so the temporary folder can be
    /// removed.
    #[cfg(unix)]
    struct ReadOnly(PathBuf);

    #[cfg(unix)]
    impl Drop for ReadOnly {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    /// A lease kept for an unconfirmed cleanup stays live.
    #[test]
    fn a_kept_lease_stays_live() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let (data, id) = store(directory.path());
        let control = ControlStore::open(&data).expect("control store");
        let (journal_root, _) = control.file_audit_context().expect("context");
        let lease = GitReadLease::acquire(&control).expect("lease");
        drop(control);
        lease.keep_until_exit();
        narrow_read(&data, id);
        let revision = ControlStore::open(&data).expect("control").revision();
        let live = wait_for_git_reads(
            &journal_root,
            revision,
            Instant::now() + Duration::from_millis(50),
        )
        .expect("wait");
        assert_eq!(live.len(), 1);
    }
}
