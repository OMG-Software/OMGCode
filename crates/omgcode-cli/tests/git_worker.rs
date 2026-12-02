//! The confined Git worker through the real `omgcode` executable (ADR-0133).
//!
//! Windows runs the worker in the workspace AppContainer, so the scene grants
//! the worker program's folder read-execute and later revokes it. Linux runs
//! it under Landlock, a seccomp socket filter, and tree limits that need a
//! delegated cgroup v2, so each confined case re-runs itself under
//! `systemd-run --user --scope -p Delegate=yes` (`in_scope`).
#![cfg(any(target_os = "linux", windows))]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, PoisonError};

use omgcode_core::control::ControlStore;
use omgcode_core::git_read::{GitReadOperation, GitReadRequest};
use omgcode_core::git_worker::{self, GitWorkerError, GitWorkerScope};
use omgcode_core::git_write::{Applied, GitIdentity, GitWriteError, GitWriteRequest, Review};
use omgcode_core::policy::WorkspaceId;

use support::run_scene::Scene;
use support::{run_with_deadline, spawn_gate};

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";
/// The longest a helper process or a delegated inner run may take. The
/// worker's own deadline is 30 seconds, so this leaves room for a scope to
/// start and the case to set up.
const SUBPROCESS_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);
const MAX_BYTES: usize = 15 * 1024;

/// The cases share one process, so each holds this for its whole body: a
/// worker started while another case holds the control store would inherit
/// its lock on Linux.
static SERIAL: Mutex<()> = Mutex::new(());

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

/// A directory link: a symbolic link on Linux, a junction on Windows.
fn link_directory(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).expect("symbolic link");
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("cmd");
        command
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(target);
        let result = run_with_deadline(command, SUBPROCESS_DEADLINE).expect("mklink");
        assert!(!result.timed_out, "mklink /J did not finish");
        assert!(result.output.status.success(), "mklink /J failed");
    }
}

/// The folder that holds the worker program. On Windows it is a top-level
/// folder every application package can traverse, because the build folder is
/// beneath the user's profile. Declare it before the scene, so it outlives the
/// scene's grant revocations, also when a case fails.
fn program_folder() -> Option<tempfile::TempDir> {
    cfg!(windows).then(|| tempfile::TempDir::new_in("C:\\").expect("top-level folder"))
}

/// The worker program: this build's `omgcode`, or on Windows a copy in
/// `folder`, which the workspace container is granted read-execute.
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

fn scope(scene: &Scene, program: &Path) -> Result<GitWorkerScope, GitWorkerError> {
    // Opening the store takes a lock a spawned child must not inherit.
    spawn_gate::without_child_spawns(|| {
        let control = ControlStore::open_existing(&scene.data)
            .expect("open settings")
            .expect("settings exist");
        let id: WorkspaceId = scene.id.parse().expect("workspace id");
        GitWorkerScope::capture(&control, id, program)
    })
}

fn read(
    scope: &GitWorkerScope,
    operation: GitReadOperation,
) -> Result<omgcode_core::git_read::GitReadOutput, GitWorkerError> {
    git_worker::read_in_worker(
        scope,
        &GitReadRequest::new(operation),
        MAX_BYTES,
        &AtomicBool::new(false),
    )
}

/// Marks a test process that already runs in its own delegated cgroup scope.
#[cfg(target_os = "linux")]
const DELEGATED_ENV: &str = "OMGCODE_DELEGATED_TEST";

/// Run `body` where the worker's tree limits can apply. On Linux they need a
/// delegated cgroup, so unless this process already runs in one the test
/// re-runs itself under `systemd-run --user --scope -p Delegate=yes` and
/// asserts that the inner run passed. A missing `systemd-run` fails the test
/// on CI (the `CI` variable) and skips it, with a printed reason, elsewhere.
/// Inside the scope an `Unavailable` worker is a failure, never a skip.
fn in_scope(test: &str, body: impl FnOnce()) {
    #[cfg(target_os = "linux")]
    if std::env::var_os(DELEGATED_ENV).is_none() {
        let mut command = std::process::Command::new("systemd-run");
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
            .arg(std::env::current_exe().expect("test executable"))
            .args(["--exact", test, "--nocapture", "--test-threads=1", "-q"])
            .env(DELEGATED_ENV, "1");
        // The inner run is bounded as a whole: a stalled scope start or a
        // case that stalls before the worker's own deadline applies is
        // terminated and fails the test.
        match run_with_deadline(command, SUBPROCESS_DEADLINE) {
            Ok(result) => {
                let stdout = String::from_utf8_lossy(&result.output.stdout);
                let stderr = String::from_utf8_lossy(&result.output.stderr);
                assert!(
                    !result.timed_out,
                    "{test} did not finish in its delegated scope\n{stdout}\n{stderr}"
                );
                assert!(
                    result.output.status.success(),
                    "{test} failed in its delegated scope\n{stdout}\n{stderr}"
                );
            }
            Err(error) if std::env::var_os("CI").is_none() => {
                eprintln!("skipped {test}: systemd-run is unavailable ({error})");
            }
            Err(error) => panic!("{test} needs systemd-run for a delegated cgroup: {error}"),
        }
        return;
    }
    let _ = test;
    body();
}

#[test]
fn a_confined_worker_reads_the_log_of_the_workspace_repository() {
    in_scope(
        "a_confined_worker_reads_the_log_of_the_workspace_repository",
        body_of_a_confined_worker_reads_the_log_of_the_workspace_repository,
    );
}

fn body_of_a_confined_worker_reads_the_log_of_the_workspace_repository() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    let commit = repository(&scene.workspace, "confined worker commit");
    let scope = scope(&scene, &program).expect("scope");

    let output = read(&scope, GitReadOperation::Log).expect("the confined log");
    assert!(output.text.contains(&commit.to_string()), "{}", output.text);
    assert!(output.text.contains("confined worker commit"));
    assert!(!output.truncated);
    // A read that fails in the worker comes back as a typed error.
    let mut bad = GitReadRequest::new(GitReadOperation::Show);
    bad.revision = Some("no-such-revision".to_owned());
    match git_worker::read_in_worker(&scope, &bad, MAX_BYTES, &AtomicBool::new(false)) {
        Err(GitWorkerError::Read { .. }) => {}
        other => panic!("expected a typed read error: {other:?}"),
    }
    // A flag that is already set stops the read before any process starts.
    assert!(matches!(
        git_worker::read_in_worker(
            &scope,
            &GitReadRequest::new(GitReadOperation::Log),
            MAX_BYTES,
            &AtomicBool::new(true),
        ),
        Err(GitWorkerError::NotStarted(reason)) if *reason == GitWorkerError::Cancelled
    ));
    scene.close();
}

/// Whether `text` or the error shows the outside repository's content.
fn leaks(
    result: &Result<omgcode_core::git_read::GitReadOutput, GitWorkerError>,
    marks: &[&str],
) -> bool {
    let shown = match result {
        Ok(output) => output.text.clone(),
        Err(error) => error.to_string(),
    };
    marks.iter().any(|mark| shown.contains(mark))
}

#[test]
fn a_planted_link_to_another_repository_does_not_leak_its_content() {
    in_scope(
        "a_planted_link_to_another_repository_does_not_leak_its_content",
        body_of_a_planted_link_to_another_repository_does_not_leak_its_content,
    );
}

fn body_of_a_planted_link_to_another_repository_does_not_leak_its_content() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    let commit = repository(&scene.workspace, "inside");
    let git = scene.workspace.join(".git");

    // A second repository outside the workspace. Its commit's object folder
    // must not exist in the workspace repository, so a link can take its place.
    let (outside, outside_commit, fan_out) = (0..64)
        .find_map(|attempt| {
            let outside = scene.path(&format!("outside{attempt}"));
            fs::create_dir_all(&outside).expect("outside");
            let id = repository(&outside, &format!("outside secret {attempt}"));
            let fan_out = id.to_string()[..2].to_owned();
            (!git.join("objects").join(&fan_out).exists()).then_some((outside, id, fan_out))
        })
        .expect("an outside commit whose object folder is free");
    let secret_branch = "zz-outside-secret-branch";
    fs::write(
        outside
            .join(".git")
            .join("refs")
            .join("heads")
            .join(secret_branch),
        format!(
            "{outside_commit}
"
        ),
    )
    .expect("outside branch");
    fs::write(
        git.join("refs").join("heads").join("inside"),
        format!(
            "{commit}
"
        ),
    )
    .expect("inside branch");

    // Two planted links, both of which a read by this process could follow:
    // a branch folder, and the object folder that holds the outside commit.
    link_directory(
        &git.join("refs").join("heads").join("linked"),
        &outside.join(".git").join("refs").join("heads"),
    );
    link_directory(
        &git.join("objects").join(&fan_out),
        &outside.join(".git").join("objects").join(&fan_out),
    );

    let mut show = GitReadRequest::new(GitReadOperation::Show);
    show.revision = Some(outside_commit.to_string());
    let branches = GitReadRequest::new(GitReadOperation::Branches);
    let run_here = |request: &GitReadRequest| {
        omgcode_core::git_read::read_repository(
            &scene.workspace,
            &scene.workspace,
            request,
            MAX_BYTES,
            &AtomicBool::new(false),
        )
    };

    // Control: a read in this process follows the object link and returns the
    // outside commit. Without this the case could pass for the wrong reason.
    let followed = run_here(&show);
    eprintln!("unconfined show: {followed:?}");
    assert!(
        followed
            .as_ref()
            .is_ok_and(|output| output.text.contains("outside secret")),
        "the planted object link does not reach the outside repository: {followed:?}"
    );
    eprintln!("unconfined branches: {:?}", run_here(&branches));

    let scope = scope(&scene, &program).expect("scope");
    for (request, marks) in [
        (&show, ["outside secret"].as_slice()),
        (&branches, [secret_branch, "linked/"].as_slice()),
    ] {
        let result =
            git_worker::read_in_worker(&scope, request, MAX_BYTES, &AtomicBool::new(false));
        eprintln!("confined {:?}: {result:?}", request.operation);
        assert!(
            !leaks(&result, marks),
            "the worker returned content of a repository outside the workspace: {result:?}"
        );
    }
    scene.close();
}

/// The names directly inside `folder`, except the Git folder.
fn listing(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .expect("read folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name != ".git")
        .collect();
    names.sort();
    names
}

#[test]
fn a_confined_worker_stages_commits_and_creates_a_branch() {
    in_scope(
        "a_confined_worker_stages_commits_and_creates_a_branch",
        body_of_a_confined_worker_stages_commits_and_creates_a_branch,
    );
}

fn body_of_a_confined_worker_stages_commits_and_creates_a_branch() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = program_folder();
    let mut scene = Scene::build(false, true);
    let program = program(&mut scene, folder.as_ref());
    let first = repository(&scene.workspace, "first");
    fs::write(scene.workspace.join("b.txt"), b"bee\n").expect("new file");
    let before = listing(&scene.workspace);
    let scope = scope(&scene, &program).expect("scope");
    let cancel = AtomicBool::new(false);
    let identity =
        GitIdentity::new("Confined Author", "confined@example.invalid").expect("identity");

    // Stage: prepare writes nothing, apply writes the blob and the index.
    let stage = GitWriteRequest::Stage {
        paths: vec!["b.txt".to_owned()],
    };
    let prepared = git_worker::prepare_in_worker(&scope, &stage, &cancel).expect("prepare stage");
    assert!(matches!(&prepared.review, Review::Stage { paths } if paths.len() == 1));
    let repo = gix::open_opts(&scene.workspace, gix::open::Options::isolated()).expect("open");
    assert!(
        repo.open_index().ok().is_none_or(|index| index
            .entry_by_path_and_stage("b.txt".into(), gix::index::entry::Stage::Unconflicted)
            .is_none()),
        "prepare wrote the index"
    );
    let applied =
        git_worker::apply_in_worker(&scope, &stage, &prepared.expectations, None, &cancel)
            .expect("apply stage");
    assert!(
        matches!(
            applied,
            Applied::Index {
                index_tree: Some(_)
            }
        ),
        "{applied:?}"
    );

    // A prepared commit is applied once the worker has an identity to sign it.
    let ready = git_worker::prepare_in_worker(
        &scope,
        &GitWriteRequest::Commit {
            message: "unused".to_owned(),
        },
        &cancel,
    )
    .expect("prepare commit");
    // Commit needs an identity.
    let commit = GitWriteRequest::Commit {
        message: "confined commit".to_owned(),
    };
    assert_eq!(
        git_worker::apply_in_worker(&scope, &commit, &ready.expectations, None, &cancel),
        Err(GitWorkerError::Write(GitWriteError::IdentityMissing))
    );
    let applied = git_worker::apply_in_worker(
        &scope,
        &commit,
        &ready.expectations,
        Some(&identity),
        &cancel,
    )
    .expect("apply commit");
    let Applied::Commit { commit: commit_id } = applied else {
        panic!("not a commit: {applied:?}");
    };
    let repo = gix::open_opts(&scene.workspace, gix::open::Options::isolated()).expect("open");
    let head = repo.head_commit().expect("head");
    assert_eq!(head.id.to_string(), commit_id);
    assert_eq!(head.parent_ids().next().map(gix::Id::detach), Some(first));
    let decoded = head.decode().expect("decode");
    assert_eq!(
        decoded.author().expect("author").name.to_string(),
        "Confined Author"
    );
    assert_eq!(decoded.message.to_string(), "confined commit\n");
    let entry = head
        .tree()
        .expect("tree")
        .lookup_entry_by_path("b.txt")
        .expect("lookup")
        .expect("b.txt is committed");
    assert_eq!(repo.find_object(entry.oid()).expect("blob").data, b"bee\n");

    // The same approval cannot be used twice: `HEAD` has moved, which apply
    // finds before it looks at the now-committed index.
    assert_eq!(
        git_worker::apply_in_worker(
            &scope,
            &commit,
            &ready.expectations,
            Some(&identity),
            &cancel
        ),
        Err(GitWorkerError::Write(GitWriteError::Changed))
    );

    // A branch is created and deleted through the same two-step path.
    let create = GitWriteRequest::BranchCreate {
        branch: "topic".to_owned(),
        revision: None,
    };
    let prepared = git_worker::prepare_in_worker(&scope, &create, &cancel).expect("prepare branch");
    let applied = git_worker::apply_in_worker(
        &scope,
        &create,
        &prepared.expectations,
        Some(&identity),
        &cancel,
    )
    .expect("create branch");
    assert_eq!(
        applied,
        Applied::Branch {
            reference: "refs/heads/topic".to_owned(),
            id: commit_id.clone()
        }
    );
    let delete = GitWriteRequest::BranchDelete {
        branch: "topic".to_owned(),
    };
    let prepared = git_worker::prepare_in_worker(&scope, &delete, &cancel).expect("prepare delete");
    git_worker::apply_in_worker(
        &scope,
        &delete,
        &prepared.expectations,
        Some(&identity),
        &cancel,
    )
    .expect("delete branch");

    // A refusal by the engine is a typed code, and an invalid request never
    // starts a worker.
    let refused = GitWriteRequest::Stage {
        paths: vec![".git/config".to_owned()],
    };
    assert_eq!(
        git_worker::prepare_in_worker(&scope, &refused, &cancel),
        Err(GitWorkerError::Write(GitWriteError::PathRefused))
    );
    // A flag that is already set stops the write before any process starts.
    assert_eq!(
        git_worker::prepare_in_worker(&scope, &stage, &AtomicBool::new(true)),
        Err(GitWorkerError::NotStarted(Box::new(
            GitWorkerError::Cancelled
        )))
    );

    // The worker never changed the worktree: only the Git folder was writable.
    assert_eq!(listing(&scene.workspace), before);
    assert_eq!(
        fs::read(scene.workspace.join("b.txt")).expect("file"),
        b"bee\n"
    );
    scene.close();
}

#[test]
fn a_program_that_is_not_granted_is_not_offered() {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let scene = Scene::build(false, true);
    let built = PathBuf::from(env!("CARGO_BIN_EXE_omgcode"));
    let id: WorkspaceId = scene.id.parse().expect("workspace id");
    let (offered, missing, captured) = spawn_gate::without_child_spawns(|| {
        let control = ControlStore::open_existing(&scene.data)
            .expect("open settings")
            .expect("settings exist");
        (
            git_worker::worker_offerable(&control, id, Some(&built)),
            git_worker::worker_offerable(&control, id, None),
            GitWorkerScope::capture(&control, id, &built).is_ok(),
        )
    });
    assert!(!missing);
    // The build folder sits beneath the user's profile: Linux needs no grant,
    // Windows has none for it.
    assert_eq!(offered, cfg!(not(windows)));
    assert_eq!(captured, cfg!(not(windows)));
    scene.close();
}
