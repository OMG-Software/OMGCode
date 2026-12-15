//! A session worktree created, used, and removed through the real confined
//! Git worker (ADR-0163).
//!
//! As in `git_worker.rs`, Linux needs a delegated cgroup v2 for the worker's
//! tree limits, so each case re-runs itself under
//! `systemd-run --user --scope -p Delegate=yes`. Windows has not run these
//! cases.
#![cfg(target_os = "linux")]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use omgcode_core::control::ControlStore;
use omgcode_core::git_read::{GitReadOperation, GitReadRequest};
use omgcode_core::git_worker::{self, GitWorkerError, GitWorkerScope};
use omgcode_core::git_write::{BranchOutcome, GitIdentity, GitWriteError, GitWriteRequest};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::session_worktree::{
    SessionWorktreeError, WorktreeCreateRequest, create_session_worktree, remove_session_worktree,
};

use support::run_scene::Scene;
use support::{assert_success, run_cli, run_with_deadline, spawn_gate};

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";
const SUBPROCESS_DEADLINE: std::time::Duration = std::time::Duration::from_secs(180);
const DELEGATED_ENV: &str = "OMGCODE_DELEGATED_TEST";

/// A repository at `directory` with one commit on `main`.
fn repository(directory: &Path) -> gix::ObjectId {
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
        "first",
        tree,
        Vec::<gix::ObjectId>::new(),
    )
    .expect("commit")
    .detach()
}

fn in_scope(test: &str, body: impl FnOnce()) {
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
        match run_with_deadline(command, SUBPROCESS_DEADLINE) {
            Ok(result) => {
                let stdout = String::from_utf8_lossy(&result.output.stdout);
                let stderr = String::from_utf8_lossy(&result.output.stderr);
                assert!(!result.timed_out, "{test} timed out\n{stdout}\n{stderr}");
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
    body();
}

fn program() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_omgcode"))
}

fn scope(scene: &Scene, id: WorkspaceId) -> GitWorkerScope {
    spawn_gate::without_child_spawns(|| {
        let control = ControlStore::open_existing(&scene.data)
            .expect("open settings")
            .expect("settings exist");
        GitWorkerScope::capture(&control, id, &program()).expect("scope")
    })
}

fn set_identity(scene: &Scene) {
    let revision = scene.revision().to_string();
    assert_success(&run_cli(
        &scene.data,
        &[
            "git-identity",
            "set",
            "--name",
            "Test Author",
            "--email",
            "author@example.invalid",
            "--revision",
            &revision,
        ],
    ));
}

fn identity() -> GitIdentity {
    GitIdentity::new("Test Author", "author@example.invalid").expect("identity")
}

fn create(
    scene: &Scene,
    parent: WorkspaceId,
    title: &str,
) -> omgcode_core::session_worktree::CreatedWorktree {
    let program = program();
    spawn_gate::without_child_spawns(|| {
        create_session_worktree(
            &scene.data,
            &WorktreeCreateRequest {
                parent,
                title,
                program: &program,
                fetch: false,
            },
            &AtomicBool::new(false),
        )
    })
    .expect("created")
}

fn remove(
    scene: &Scene,
    workspace: WorkspaceId,
) -> Result<omgcode_core::session_worktree::RemovedWorktree, SessionWorktreeError> {
    let program = program();
    spawn_gate::without_child_spawns(|| {
        remove_session_worktree(
            &scene.data,
            workspace,
            &program,
            true,
            &AtomicBool::new(false),
        )
    })
}

#[test]
fn a_session_worktree_is_created_used_and_removed_in_the_confined_worker() {
    in_scope(
        "a_session_worktree_is_created_used_and_removed_in_the_confined_worker",
        body_of_a_session_worktree_is_created_used_and_removed,
    );
}

fn body_of_a_session_worktree_is_created_used_and_removed() {
    let scene = Scene::build(false, false);
    let commit = repository(&scene.workspace);
    set_identity(&scene);
    let parent: WorkspaceId = scene.id.parse().expect("workspace id");

    let created = create(&scene, parent, "Fix the login bug");
    assert_eq!(created.base, "refs/heads/main");
    assert_eq!(created.commit, commit.to_string());
    assert!(created.branch.starts_with("omgcode/fix-the-login-bug-"));
    let root = scene.workspace.parent().expect("root").join(".worktrees");
    assert_eq!(
        created.path.parent(),
        Some(fs::canonicalize(&root).expect("root").as_path())
    );
    let folder = created
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("name");
    assert!(
        folder.starts_with("work-space-fix-the-login-bug-"),
        "{folder}"
    );
    assert_eq!(
        fs::read(created.path.join("a.txt")).expect("checked out"),
        b"one\n"
    );

    // The worktree workspace follows the parent and reads and writes its
    // repository through the parent's `.git`.
    let child = scope(&scene, created.workspace_id);
    assert!(child.is_worktree());
    let status = git_worker::read_in_worker(
        &child,
        &GitReadRequest::new(GitReadOperation::Status),
        4096,
        &AtomicBool::new(false),
    )
    .expect("status");
    assert!(status.text.contains(&created.branch), "{}", status.text);
    // The side panel's branch, status, and diff read the worktree through
    // the parent's `.git` (ADR-0163).
    fs::write(created.path.join("a.txt"), b"one\nchanged\n").expect("file");
    side_panel_reads(&scene, created.workspace_id, &created.branch);
    fs::write(created.path.join("a.txt"), b"one\n").expect("file");
    fs::write(created.path.join("b.txt"), b"two\n").expect("file");
    for request in [
        GitWriteRequest::Stage {
            paths: vec!["b.txt".to_owned()],
        },
        GitWriteRequest::Commit {
            message: "work in the worktree".to_owned(),
        },
    ] {
        let prepared = git_worker::prepare_in_worker(&child, &request, &AtomicBool::new(false))
            .expect("prepare");
        git_worker::apply_in_worker(
            &child,
            &request,
            &prepared.expectations,
            Some(&identity()),
            &AtomicBool::new(false),
        )
        .expect("apply");
    }

    // An untracked file keeps the worktree.
    fs::write(created.path.join("scratch.txt"), b"x").expect("file");
    match remove(&scene, created.workspace_id) {
        Err(SessionWorktreeError::Worker(GitWorkerError::Write(GitWriteError::WorktreeDirty))) => {}
        other => panic!("expected a dirty refusal: {other:?}"),
    }
    assert!(created.path.join("scratch.txt").exists());
    fs::remove_file(created.path.join("scratch.txt")).expect("remove");

    // A clean worktree is removed; its unmerged branch is kept.
    let removed = remove(&scene, created.workspace_id).expect("removed");
    assert_eq!(removed.branch, BranchOutcome::KeptNotMerged);
    assert!(!created.path.exists());
    let control = ControlStore::open_existing(&scene.data)
        .expect("open")
        .expect("settings");
    assert!(control.worktree(created.workspace_id).is_none());
    assert!(control.workspace(created.workspace_id).is_none());
    drop(control);

    // A second worktree with no commits of its own is merged, so its branch
    // goes with it.
    let second = create(&scene, parent, "Second");
    let removed = remove(&scene, second.workspace_id).expect("removed");
    assert_eq!(removed.branch, BranchOutcome::Deleted);
    assert!(!second.path.exists());
    scene.close();
}

/// The branch, the Git status, and a diff of `a.txt` of a worktree
/// workspace, read as the desktop's side panel reads them.
fn side_panel_reads(scene: &Scene, workspace: WorkspaceId, branch: &str) {
    use omgcode_core::git_head::{WorkspaceHead, workspace_head};
    use omgcode_core::git_status::{WorkspaceStatus, status_scope, workspace_status};
    use omgcode_core::workspace_diff::{DiffContent, diff_with_head};
    use omgcode_core::workspace_entries::entries_scope;

    let (head, status, file) = spawn_gate::without_child_spawns(|| {
        let control = ControlStore::open_existing(&scene.data)
            .expect("open settings")
            .expect("settings exist");
        (
            workspace_head(&control, workspace).expect("head"),
            status_scope(&control, workspace).expect("status scope"),
            entries_scope(&control, workspace, &["a.txt".to_owned()]).expect("file scope"),
        )
    });
    assert_eq!(head, WorkspaceHead::Branch(branch.to_owned()));
    match workspace_status(&status) {
        WorkspaceStatus::Changes { paths, .. } => {
            assert!(paths.iter().any(|path| path.path == "a.txt"), "{paths:?}");
        }
        other => panic!("expected changes: {other:?}"),
    }
    match diff_with_head(&status, &file).expect("diff") {
        DiffContent::Text(diff) => {
            assert!(diff.in_head);
            assert_eq!(diff.old, "one\n");
            assert_eq!(diff.new, "one\nchanged\n");
        }
        other => panic!("expected a text diff: {other:?}"),
    }
}
