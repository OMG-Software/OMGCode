//! Start a confined Git worker, give it one request, and bound everything it
//! does (ADR-0133, decisions 2 and 4).
//!
//! The worker is the `omgcode` executable's `git-worker` subcommand. It runs
//! through `spawn_confined_streaming`, so it has the workspace's own sandbox:
//! Landlock and a seccomp socket filter on Linux, the workspace's AppContainer
//! on Windows. All three standard streams are pipes. Nothing falls back to an
//! unconfined start: a platform that cannot confine or limit the tree returns
//! [`GitWorkerError::Unavailable`] before any process exists.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use omgcode_platform::process::{
    CheckedFolder, Confinement, NetworkAccess, ProcessError, ProcessLimits, ProcessSpec,
    StreamingChild, Termination, TreeLimits, UnixSocketAccess, check_tree_limits,
    spawn_confined_streaming,
};

use super::GitWorkerError;
use super::wire::{WireReply, WireRequest, reply_cap};

/// Wall-clock limit for one read.
pub(super) const WALL_DEADLINE: Duration = Duration::from_secs(30);
/// Time the host itself allows beyond the supervisor's deadline before it
/// stops waiting and ends the tree.
const HOST_SLACK: Duration = Duration::from_secs(2);
/// Tree memory limit.
const MEMORY_BYTES: u64 = 512 * 1024 * 1024;
/// Tree process limit. Linux counts threads as well.
const PROCESSES: u32 = 16;
/// Tree CPU-time limit.
const CPU_TIME: Duration = Duration::from_secs(20);
/// Wall-clock deadline of a run that adds or removes a session worktree,
/// which checks out or deletes a whole tree (ADR-0163).
const WORKTREE_DEADLINE: Duration = Duration::from_secs(600);
/// Tree memory limit of a worktree run.
const WORKTREE_MEMORY_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Process and thread limit of a worktree run. The checkout is asked for one
/// worker; the rest is headroom for `gix`'s own threads.
const WORKTREE_PROCESSES: u32 = 64;
/// CPU-time limit of a worktree run.
const WORKTREE_CPU_TIME: Duration = Duration::from_secs(540);
/// Net disk growth a worktree run may cause in its writable folders: a
/// checkout writes a whole tree, which its input does not bound.
const WORKTREE_DISK_BYTES: u64 = 16 * 1024 * 1024 * 1024;

/// The time and memory one run may use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Budget {
    deadline: Duration,
    memory: u64,
    cpu: Duration,
    processes: u32,
    disk: Option<u64>,
}

impl Budget {
    /// A model tool's read or write: 30 seconds, 512 MiB.
    pub(super) const TOOL: Self = Self {
        deadline: WALL_DEADLINE,
        memory: MEMORY_BYTES,
        cpu: CPU_TIME,
        processes: PROCESSES,
        disk: None,
    };
    /// Adding or removing a session worktree: 10 minutes, 2 GiB of memory,
    /// and 16 GiB of disk growth.
    pub(super) const WORKTREE: Self = Self {
        deadline: WORKTREE_DEADLINE,
        memory: WORKTREE_MEMORY_BYTES,
        cpu: WORKTREE_CPU_TIME,
        processes: WORKTREE_PROCESSES,
        disk: Some(WORKTREE_DISK_BYTES),
    };
}
/// Standard error kept for the supervisor's record. It is never returned.
const STDERR_BYTES: usize = 4096;
/// Time to observe an empty tree after it was told to stop.
const CLEANUP: Duration = Duration::from_secs(5);
/// Time a worker that already replied has to exit by itself.
const EXIT_GRACE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(20);

/// Where and how to start one worker.
pub(super) struct Setup<'a> {
    /// The canonical worker program.
    pub(super) program: &'a Path,
    /// The workspace folder: the worker's folder and its only data root.
    pub(super) workspace: &'a Path,
    /// The folders a write run may change: the repository's Git folder and
    /// common folder, both inside the workspace. A read run has none.
    pub(super) writable: &'a [std::path::PathBuf],
    /// Folders a run reads beyond the workspace: a worktree workspace's
    /// recorded common folder on a read run (ADR-0163).
    pub(super) readable: &'a [std::path::PathBuf],
    /// The run's time and memory.
    pub(super) budget: Budget,
    /// The workspace and each writable folder with the identity that was
    /// checked, on Linux. Windows lists none (ADR-0135).
    pub(super) checked: &'a [CheckedFolder],
    /// The workspace container, on Windows.
    #[cfg(windows)]
    pub(super) container: omgcode_platform::container::ContainerName,
}

/// Run one request and return the worker's reply.
///
/// # Errors
///
/// [`GitWorkerError`] for a start that was refused, a deadline, a
/// cancellation, a resource limit, or a reply that is malformed or too large.
/// On every error return the tree was observed empty, except
/// [`GitWorkerError::Failed`] with the unconfirmed-stop reason. A failure
/// before the worker process exists is [`GitWorkerError::NotStarted`].
pub(super) fn run(
    setup: &Setup<'_>,
    request: &WireRequest,
    cancel: &AtomicBool,
) -> Result<WireReply, GitWorkerError> {
    let (body, cap, spec, confinement, limits) =
        plan(setup, request, cancel).map_err(GitWorkerError::not_started)?;
    let child = spawn_confined_streaming(&spec, &confinement, &limits).map_err(start_error)?;
    supervise(
        child,
        body,
        cap,
        request.max_bytes,
        setup.budget.deadline,
        cancel,
    )
}

/// The request body, reply cap, process, confinement, and limits for one run,
/// all prepared before anything starts.
fn plan(
    setup: &Setup<'_>,
    request: &WireRequest,
    cancel: &AtomicBool,
) -> Result<(Vec<u8>, usize, ProcessSpec, Confinement, ProcessLimits), GitWorkerError> {
    let max_bytes = request.max_bytes;
    let body = request.encode()?;
    let cap = reply_cap(max_bytes).ok_or(GitWorkerError::Failed("the reply limit is invalid"))?;
    if cancel.load(Ordering::Acquire) {
        return Err(GitWorkerError::Cancelled);
    }
    // Linux needs a delegated cgroup for the limits; without one nothing
    // starts, and there is no unlimited fallback.
    check_tree_limits().map_err(|_| GitWorkerError::Unavailable("tree limits are unavailable"))?;
    let spec = ProcessSpec {
        program: setup.program.to_path_buf(),
        arguments: vec![OsString::from("git-worker")],
        working_directory: setup.workspace.to_path_buf(),
        environment: environment(setup)?,
    };
    let confinement = confinement(setup)?;
    let limits = ProcessLimits {
        deadline: setup.budget.deadline,
        max_stdout_bytes: cap,
        max_stderr_bytes: STDERR_BYTES,
        cleanup_timeout: CLEANUP,
        // A tool run has no disk limit. A read run has no writable folder,
        // and the disk monitor measures writable roots. A write run's growth
        // is bounded by its input (64 paths, 128 MiB of file content). A
        // worktree run's checkout is not, so it has one.
        tree: Some(TreeLimits {
            max_memory_bytes: setup.budget.memory,
            max_processes: setup.budget.processes,
            max_cpu_time: setup.budget.cpu,
            max_disk_bytes: setup.budget.disk,
        }),
    };
    Ok((body, cap, spec, confinement, limits))
}

/// Feed `body` to a started worker, read its reply, and wait for its tree to
/// end.
fn supervise(
    mut child: StreamingChild,
    body: Vec<u8>,
    cap: usize,
    max_bytes: usize,
    deadline: Duration,
    cancel: &AtomicBool,
) -> Result<WireReply, GitWorkerError> {
    let (Some(mut stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        return Err(abandon(
            child,
            GitWorkerError::Failed("the worker's pipes are missing"),
        ));
    };

    let writer = thread::Builder::new()
        .name("git-worker-input".into())
        .spawn(move || {
            // A worker that exits early makes this fail; its status is read below.
            let _ = stdin.write_all(&body).and_then(|()| stdin.flush());
            drop(stdin);
        });
    let (sender, receiver) = mpsc::channel();
    let reader = thread::Builder::new()
        .name("git-worker-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let limit = u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1);
            let result = stdout.take(limit).read_to_end(&mut bytes).map(|_| bytes);
            let _ = sender.send(result);
        });
    let (Ok(writer), Ok(reader)) = (writer, reader) else {
        // The pipes drop with the threads that did not start, and a thread
        // that did start ends when the tree's pipes close.
        return Err(abandon(
            child,
            GitWorkerError::Failed("a worker thread could not start"),
        ));
    };

    let started = Instant::now();
    let mut stop: Option<GitWorkerError> = None;
    let mut bytes: Option<Vec<u8>> = None;
    loop {
        match receiver.recv_timeout(POLL) {
            Ok(Ok(read)) => {
                if read.len() > cap {
                    stop = Some(GitWorkerError::Failed("the worker's reply is too large"));
                } else {
                    bytes = Some(read);
                }
                break;
            }
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => {
                stop = Some(GitWorkerError::Failed("the worker's reply cannot be read"));
                break;
            }
            Err(RecvTimeoutError::Timeout) => {
                if cancel.load(Ordering::Acquire) {
                    stop = Some(GitWorkerError::Cancelled);
                    break;
                }
                if started.elapsed() > deadline.saturating_add(HOST_SLACK) {
                    stop = Some(GitWorkerError::TimedOut);
                    break;
                }
            }
        }
    }
    if stop.is_some() {
        child.cancel_signal().cancel();
    }
    let grace = if stop.is_some() {
        Duration::ZERO
    } else {
        EXIT_GRACE
    };
    let outcome = child.finish(grace).map_err(|_| {
        // Threads are left detached: their pipes close when the tree ends.
        GitWorkerError::CleanupUnconfirmed
    })?;
    // The tree is empty, so both pipes are closed and the threads end.
    let _ = writer.join();
    let _ = reader.join();
    if let Some(error) = stop {
        return Err(error);
    }

    match outcome.termination {
        Termination::Exited { code: 0 } => {}
        Termination::DeadlineExceeded => return Err(GitWorkerError::TimedOut),
        Termination::Cancelled => {
            return Err(if cancel.load(Ordering::Acquire) {
                GitWorkerError::Cancelled
            } else {
                GitWorkerError::Failed("the worker did not exit")
            });
        }
        Termination::LimitExceeded { .. } => {
            return Err(GitWorkerError::Failed(
                "the worker reached a resource limit",
            ));
        }
        Termination::Exited { .. } | Termination::Signalled { .. } => {
            // A worker that refused the request says so in an error reply.
            if let Some(bytes) = &bytes
                && let Ok(reply @ WireReply::Error(_)) = WireReply::decode(bytes, max_bytes)
            {
                return Ok(reply);
            }
            return Err(GitWorkerError::Failed("the worker failed"));
        }
    }
    let bytes = bytes.ok_or(GitWorkerError::Failed("the worker sent no reply"))?;
    WireReply::decode(&bytes, max_bytes)
}

/// Stop a worker that cannot be used and wait for its tree to end, as the
/// stop path does. Returns `error`, or [`GitWorkerError::CleanupUnconfirmed`]
/// when the tree was not confirmed empty, so the caller keeps its lease.
///
/// No test reaches this: a spawned child always has both pipes, and a thread
/// that cannot start needs the process to run out of threads, so neither
/// failure can be produced without injection in the platform process layer.
fn abandon(child: StreamingChild, error: GitWorkerError) -> GitWorkerError {
    child.cancel_signal().cancel();
    match child.finish(Duration::ZERO) {
        Ok(_) => error,
        Err(_) => GitWorkerError::CleanupUnconfirmed,
    }
}

/// Why a worker did not start when a sandbox folder was replaced after it
/// was checked.
const FOLDER_REPLACED: &str = "a sandbox folder is no longer the folder that was checked";

/// What a start that the runner refused means here. The runner promises that
/// nothing was started for every error except a supervision failure after
/// the start and an unconfirmed cleanup, so the rest are
/// [`GitWorkerError::NotStarted`].
fn start_error(error: ProcessError) -> GitWorkerError {
    match error {
        ProcessError::Ungranted(_) => GitWorkerError::NotGranted,
        // The only `InvalidData` the confinement setup returns: a listed
        // folder is no longer the folder that was checked (ADR-0135). Its
        // remedy is the folder, not the runner, so it is named.
        ProcessError::Confinement(cause) if cause.kind() == std::io::ErrorKind::InvalidData => {
            GitWorkerError::Unavailable(FOLDER_REPLACED).not_started()
        }
        ProcessError::Unsupported(_)
        | ProcessError::InvalidLimits(_)
        | ProcessError::Confinement(_)
        | ProcessError::DiskMeasurement(_) => {
            GitWorkerError::Unavailable("the confined runner cannot start the worker").not_started()
        }
        ProcessError::CleanupUnconfirmed(_) => GitWorkerError::CleanupUnconfirmed,
        ProcessError::InvalidSpec(_) | ProcessError::Spawn(_) => {
            GitWorkerError::Failed("the worker could not be started").not_started()
        }
        ProcessError::Supervision(_) => GitWorkerError::Failed("the worker could not be started"),
    }
}

/// The filesystem and network rules. The worker reads the workspace and its
/// own program and system libraries, writes nothing, and reaches no network.
fn confinement(setup: &Setup<'_>) -> Result<Confinement, GitWorkerError> {
    let program_folder = setup
        .program
        .parent()
        .ok_or(GitWorkerError::NoProgram)?
        .to_path_buf();
    let mut read_only = vec![setup.workspace.to_path_buf(), program_folder];
    for path in setup.readable {
        if !read_only.contains(path) {
            read_only.push(path.clone());
        }
    }
    for path in system_folders() {
        if !read_only.contains(&path) {
            read_only.push(path);
        }
    }
    Ok(Confinement {
        read_only,
        read_write: setup.writable.to_vec(),
        checked: setup.checked.to_vec(),
        unix_sockets: UnixSocketAccess::PairsOnly,
        network: NetworkAccess::Denied,
        #[cfg(windows)]
        container: Some(setup.container.clone()),
        #[cfg(not(windows))]
        container: None,
    })
}

/// The library and program folders of a Linux system, as canonical paths so no
/// rule names a link. A folder that does not exist is left out. Windows lists
/// none: the container's grants decide what it reads.
#[cfg(target_os = "linux")]
fn system_folders() -> Vec<std::path::PathBuf> {
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    for listed in ["/usr", "/lib", "/lib64", "/bin"] {
        if let Ok(path) = std::fs::canonicalize(listed)
            && !paths.contains(&path)
        {
            paths.push(path);
        }
    }
    paths
}

/// The environment, built from nothing. Windows needs the system root, the
/// per-user folder variable the container replaces, and the container's own
/// profile folder as home, as a contained run has (run.rs); Linux needs none.
fn environment(setup: &Setup<'_>) -> Result<Vec<(OsString, OsString)>, GitWorkerError> {
    #[cfg(windows)]
    {
        let mut environment = Vec::new();
        let home = super::native_form(
            omgcode_platform::container::profile_folder(&setup.container).map_err(|_| {
                GitWorkerError::Unavailable("the workspace container has no profile")
            })?,
        )?;
        let local = std::env::var_os("LOCALAPPDATA").ok_or(GitWorkerError::Unavailable(
            "LOCALAPPDATA must be set to start a container process",
        ))?;
        environment.push((OsString::from("LOCALAPPDATA"), local));
        for name in ["SystemRoot", "windir"] {
            if let Some(value) = std::env::var_os(name) {
                environment.push((OsString::from(name), value));
            }
        }
        environment.push((OsString::from("HOME"), home.clone().into_os_string()));
        environment.push((OsString::from("USERPROFILE"), home.into_os_string()));
        Ok(environment)
    }
    #[cfg(not(windows))]
    {
        let _ = setup;
        Ok(Vec::new())
    }
}

#[cfg(not(target_os = "linux"))]
fn system_folders() -> Vec<std::path::PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// A replaced sandbox folder is named; every other confinement failure
    /// still reads as a runner that cannot start the worker. Both happen
    /// before any process exists, so a write they stop changed nothing.
    #[test]
    fn a_replaced_sandbox_folder_is_named_in_the_start_error() {
        let replaced = start_error(ProcessError::Confinement(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "a confinement folder is not the folder that was checked",
        )));
        assert_eq!(
            replaced,
            GitWorkerError::NotStarted(Box::new(GitWorkerError::Unavailable(FOLDER_REPLACED)))
        );
        let missing = start_error(ProcessError::Confinement(std::io::Error::from(
            std::io::ErrorKind::NotFound,
        )));
        assert_eq!(
            missing,
            GitWorkerError::NotStarted(Box::new(GitWorkerError::Unavailable(
                "the confined runner cannot start the worker"
            )))
        );
        // A failure after the start may have let the worker write.
        let supervised = start_error(ProcessError::Supervision(std::io::Error::other("x")));
        assert!(!matches!(supervised, GitWorkerError::NotStarted(_)));
    }

    fn setup<'a>(program: &'a Path, workspace: &'a Path, writable: &'a [PathBuf]) -> Setup<'a> {
        Setup {
            program,
            workspace,
            writable,
            readable: &[],
            budget: Budget::TOOL,
            checked: &[],
            #[cfg(windows)]
            container: crate::control::container_name(
                crate::policy::WorkspaceId::from_uuid(uuid::Uuid::new_v4()).expect("id"),
            )
            .expect("name"),
        }
    }

    #[test]
    fn a_read_run_has_no_writable_folder_and_a_write_run_only_the_git_folders() {
        let temp = tempfile::tempdir().expect("temp");
        let program = temp.path().join("omgcode");
        std::fs::write(&program, b"x").expect("program");
        let workspace = temp.path().join("work");
        let git_dir = workspace.join(".git");
        let read = setup(&program, &workspace, &[]);
        let confinement_read = confinement(&read).expect("read confinement");
        assert!(confinement_read.read_write.is_empty());
        assert!(confinement_read.read_only.contains(&workspace));

        let folders = [git_dir.clone()];
        let write = setup(&program, &workspace, &folders);
        let confinement_write = confinement(&write).expect("write confinement");
        assert_eq!(confinement_write.read_write, vec![git_dir]);
        // The worktree itself stays read-only.
        assert!(confinement_write.read_only.contains(&workspace));
        assert!(!confinement_write.read_write.contains(&workspace));
    }

    /// A program under the write run's confinement can change the Git folder
    /// and nothing else of the workspace (Landlock rules are additive, so a
    /// writable folder below a read-only one is writable and its parent is
    /// not). Tree limits are left out, so no delegated cgroup is needed.
    #[cfg(target_os = "linux")]
    #[test]
    fn under_a_write_runs_confinement_only_the_git_folder_is_writable() {
        let temp = tempfile::tempdir().expect("temp");
        let workspace = temp.path().join("work");
        let git_dir = workspace.join(".git");
        std::fs::create_dir_all(&git_dir).expect("git folder");
        let shell = std::fs::canonicalize("/bin/sh").expect("shell");
        let folders = [git_dir.clone()];
        // Both folders are bound to their identities, as `dispatch` does.
        let checked_folder = |path: &Path| {
            let folder = std::fs::File::open(path).expect("folder");
            CheckedFolder {
                path: path.to_path_buf(),
                identity: omgcode_platform::directory_identity(&folder).expect("identity"),
                created: folder
                    .metadata()
                    .expect("metadata")
                    .created()
                    .expect("created"),
            }
        };
        let checked = [checked_folder(&workspace), checked_folder(&git_dir)];
        let write = Setup {
            program: &shell,
            workspace: &workspace,
            writable: &folders,
            readable: &[],
            budget: Budget::TOOL,
            checked: &checked,
        };
        let confinement = confinement(&write).expect("confinement");
        let script = "if echo x > \"$0/worktree-file\" 2>/dev/null; then exit 3; fi; \
                      if echo x > \"$0/.git-file\" 2>/dev/null; then exit 4; fi; \
                      echo y > \"$1/inside\" || exit 5; exit 0";
        let spec = ProcessSpec {
            program: shell.clone(),
            arguments: vec![
                OsString::from("-c"),
                OsString::from(script),
                workspace.clone().into_os_string(),
                git_dir.clone().into_os_string(),
            ],
            working_directory: workspace.clone(),
            environment: Vec::new(),
        };
        let limits = ProcessLimits {
            deadline: Duration::from_secs(20),
            max_stdout_bytes: 4096,
            max_stderr_bytes: 4096,
            cleanup_timeout: CLEANUP,
            tree: None,
        };
        let child = spawn_confined_streaming(&spec, &confinement, &limits).expect("start");
        let outcome = child.finish(EXIT_GRACE).expect("finish");
        assert!(
            matches!(outcome.termination, Termination::Exited { code: 0 }),
            "{:?}",
            outcome.termination
        );
        assert!(git_dir.join("inside").exists());
        assert!(!workspace.join("worktree-file").exists());
        assert!(!workspace.join(".git-file").exists());
    }
}
