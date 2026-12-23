//! A session worktree created, used, and removed through the real confined
//! Git worker (ADR-0164).
//!
//! As in `git_worker.rs`, Linux needs a delegated cgroup v2 for the worker's
//! tree limits, so each case re-runs itself under
//! `systemd-run --user --scope -p Delegate=yes`. Windows runs the worker in
//! the parent's AppContainer, so the scene grants the worker program's folder
//! read-execute; only the add-and-remove case runs there.
#![cfg(any(target_os = "linux", windows))]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use omgcode_core::control::ControlStore;
use omgcode_core::git_read::{GitReadOperation, GitReadRequest};
#[cfg(target_os = "linux")]
use omgcode_core::git_worker::GitWorkerError;
use omgcode_core::git_worker::{self, GitWorkerScope};
use omgcode_core::git_write::BranchOutcome;
#[cfg(target_os = "linux")]
use omgcode_core::git_write::{GitIdentity, GitWriteError, GitWriteRequest};
use omgcode_core::policy::WorkspaceId;
use omgcode_core::session_worktree::{
    SessionWorktreeError, WorktreeCreateRequest, create_session_worktree, remove_session_worktree,
};

use support::run_scene::Scene;
#[cfg(target_os = "linux")]
use support::run_with_deadline;
use support::{assert_success, run_cli, spawn_gate};

const SIGNATURE: &str = "Test <test@example.invalid> 1700000000 +0000";
#[cfg(target_os = "linux")]
const SUBPROCESS_DEADLINE: std::time::Duration = std::time::Duration::from_secs(180);
#[cfg(target_os = "linux")]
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
    let _ = test;
    body();
}

/// The worker program: this build's `omgcode`, or on Windows a copy in a
/// top-level folder every application package can traverse, because the
/// build folder is beneath the user's profile. The folder is kept for the
/// process; each scene grants it with [`grant_program`].
fn program() -> PathBuf {
    let built = PathBuf::from(env!("CARGO_BIN_EXE_omgcode"));
    if cfg!(windows) {
        static COPY: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        COPY.get_or_init(|| {
            let folder = tempfile::TempDir::new_in("C:\\").expect("top-level folder");
            let path = folder.path().join("omgcode.exe");
            fs::copy(&built, &path).expect("copy the executable");
            // Kept for the whole process, which several cases share.
            std::mem::forget(folder);
            path
        })
        .clone()
    } else {
        built
    }
}

/// On Windows, grant the scene's container read-execute on the worker
/// program's folder; the scene revokes it when it ends.
fn grant_program(scene: &mut Scene) {
    if cfg!(windows) {
        let program = program();
        scene.grant(program.parent().expect("program folder"), "read-execute");
    }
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

#[cfg(target_os = "linux")]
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

/// The worker adds a worktree and removes it again, with its branch, on
/// every platform: on Windows inside the parent's AppContainer, where `gix`
/// resolves the destination and the removal roots.
#[test]
fn a_session_worktree_is_added_and_removed_in_the_confined_worker() {
    in_scope(
        "a_session_worktree_is_added_and_removed_in_the_confined_worker",
        body_of_a_session_worktree_is_added_and_removed,
    );
}

fn body_of_a_session_worktree_is_added_and_removed() {
    let mut scene = Scene::build(false, true);
    grant_program(&mut scene);
    let commit = repository(&scene.workspace);
    set_identity(&scene);
    let parent: WorkspaceId = scene.id.parse().expect("workspace id");

    let created = create(&scene, parent, "Confined add");
    assert_eq!(created.commit, commit.to_string());
    assert_eq!(
        fs::read(created.path.join("a.txt")).expect("checked out"),
        b"one\n"
    );
    assert!(git_lists(&scene.workspace, &created.path));
    let status = git_worker::read_in_worker(
        &scope(&scene, created.workspace_id),
        &GitReadRequest::new(GitReadOperation::Status),
        4096,
        &AtomicBool::new(false),
    )
    .expect("status");
    assert!(status.text.contains(&created.branch), "{}", status.text);

    let removed = remove(&scene, created.workspace_id).expect("removed");
    assert_eq!(removed.branch, BranchOutcome::Deleted);
    assert!(!created.path.exists());
    assert!(!git_lists(&scene.workspace, &created.path));
    assert_eq!(branch_tip(&scene.workspace, &created.branch), None);
    assert!(registered(&scene, created.workspace_id).is_none());
    scene.close();
}

#[cfg(target_os = "linux")]
#[test]
fn a_session_worktree_is_created_used_and_removed_in_the_confined_worker() {
    in_scope(
        "a_session_worktree_is_created_used_and_removed_in_the_confined_worker",
        body_of_a_session_worktree_is_created_used_and_removed,
    );
}

#[cfg(target_os = "linux")]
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
    // the parent's `.git` (ADR-0164).
    fs::write(created.path.join("a.txt"), b"one\nchanged\n").expect("file");
    side_panel_reads(&scene, created.workspace_id, &created.branch);
    status_bar_names_both_folders(&scene, parent, &created);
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

    // A clean worktree is removed; its unmerged branch is kept, still at the
    // commit made in the worktree.
    let session_commit = branch_tip(&scene.workspace, &created.branch).expect("branch");
    assert_ne!(session_commit, commit);
    let removed = remove(&scene, created.workspace_id).expect("removed");
    assert_eq!(removed.branch, BranchOutcome::KeptNotMerged);
    assert!(!created.path.exists());
    assert_eq!(
        branch_tip(&scene.workspace, &created.branch),
        Some(session_commit)
    );
    assert!(!git_lists(&scene.workspace, &created.path));
    let control = ControlStore::open_existing(&scene.data)
        .expect("open")
        .expect("settings");
    assert!(control.worktree(created.workspace_id).is_none());
    assert!(control.workspace(created.workspace_id).is_none());
    drop(control);

    // A second worktree with no commits of its own is merged, so its branch
    // goes with it.
    let second = create(&scene, parent, "Second");
    assert!(branch_tip(&scene.workspace, &second.branch).is_some());
    let removed = remove(&scene, second.workspace_id).expect("removed");
    assert_eq!(removed.branch, BranchOutcome::Deleted);
    assert!(!second.path.exists());
    assert_eq!(branch_tip(&scene.workspace, &second.branch), None);
    assert!(!git_lists(&scene.workspace, &second.path));

    // A removal that deleted the files and the `.git` link but not Git's
    // entry is finished by the next one.
    let third = create(&scene, parent, "Third");
    assert!(git_lists(&scene.workspace, &third.path));
    for entry in fs::read_dir(&third.path).expect("folder") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            fs::remove_dir_all(&path).expect("remove");
        } else {
            fs::remove_file(&path).expect("remove");
        }
    }
    let removed = remove(&scene, third.workspace_id).expect("finished");
    assert_eq!(removed.branch, BranchOutcome::Deleted);
    assert!(!third.path.exists());
    assert!(!git_lists(&scene.workspace, &third.path));
    assert!(registered(&scene, third.workspace_id).is_none());

    // A folder deleted while Git still lists the worktree is not taken as a
    // finished removal: the registration stays until Git's entry is pruned.
    let fourth = create(&scene, parent, "Fourth");
    fs::remove_dir_all(&fourth.path).expect("remove");
    match remove(&scene, fourth.workspace_id) {
        Err(SessionWorktreeError::Incomplete(_)) => {}
        other => panic!("expected an incomplete removal: {other:?}"),
    }
    assert!(registered(&scene, fourth.workspace_id).is_some());
    assert!(git_lists(&scene.workspace, &fourth.path));
    let entries = scene.workspace.join(".git").join("worktrees");
    for entry in fs::read_dir(&entries).expect("entries") {
        let entry = entry.expect("entry").path();
        if fs::read_to_string(entry.join("gitdir")).is_ok_and(|link| {
            link.trim_end()
                .ends_with(&format!("{}/.git", fourth.path.display()))
        }) {
            fs::remove_dir_all(entry).expect("prune");
        }
    }
    assert!(!git_lists(&scene.workspace, &fourth.path));
    let removed = remove(&scene, fourth.workspace_id).expect("finished");
    assert_eq!(removed.branch, BranchOutcome::Kept);
    assert!(registered(&scene, fourth.workspace_id).is_none());
    assert!(branch_tip(&scene.workspace, &fourth.branch).is_some());
    scene.close();
}

/// The commit `branch` points to in the repository at `repository`, if it
/// exists.
fn branch_tip(repository: &Path, branch: &str) -> Option<gix::ObjectId> {
    let repo = gix::open_opts(repository, gix::open::Options::isolated()).expect("open");
    repo.try_find_reference(format!("refs/heads/{branch}").as_str())
        .expect("reference")
        .map(|mut reference| reference.peel_to_id().expect("id").detach())
}

/// Whether the repository at `repository` lists a linked worktree at `folder`.
fn git_lists(repository: &Path, folder: &Path) -> bool {
    let repo = gix::open_opts(repository, gix::open::Options::isolated()).expect("open");
    let wanted = folder.file_name().expect("name");
    repo.worktrees().expect("worktrees").iter().any(|proxy| {
        proxy
            .base()
            .is_ok_and(|base| base.file_name() == Some(wanted))
    })
}

/// The workspace `id` if it is still registered.
fn registered(scene: &Scene, id: WorkspaceId) -> Option<WorkspaceId> {
    let control = ControlStore::open_existing(&scene.data)
        .expect("open")
        .expect("settings");
    control.workspace(id).map(|workspace| workspace.id())
}

/// The branch, the Git status, and a diff of `a.txt` of a worktree
/// workspace, read as the desktop's side panel reads them.
#[cfg(target_os = "linux")]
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

/// The status bar names the parent workspace's folder and the worktree's own
/// for a session in the worktree, and no worktree for one in the parent.
#[cfg(target_os = "linux")]
fn status_bar_names_both_folders(
    scene: &Scene,
    parent: WorkspaceId,
    created: &omgcode_core::session_worktree::CreatedWorktree,
) {
    use omgcode_app::desktop::{
        ClaudeCodeHost, DesktopConfig, DesktopService, SessionRequest, SessionWorktreeView,
    };
    use omgcode_core::session::SessionJournal;

    let session = |folder: &Path, workspace| {
        let journal =
            SessionJournal::create_with_workspace_id(&scene.data, folder, "Status bar", workspace)
                .expect("session");
        SessionRequest {
            session_id: journal.snapshot().session_id,
        }
    };
    let in_worktree = session(&created.path, created.workspace_id);
    let in_parent = session(&scene.workspace, parent);
    let service = DesktopService::open(DesktopConfig {
        data_root: scene.data.clone(),
        endpoint: "http://127.0.0.1:9/v1".to_owned(),
        token_source: omgcode_app::TokenSource::Environment,
        stream: false,
        claude_code: ClaudeCodeHost::default(),
    })
    .expect("service");

    let context = service.session_context(in_worktree).expect("context");
    let workspace = fs::canonicalize(&scene.workspace).expect("workspace");
    assert_eq!(
        context.worktree,
        Some(SessionWorktreeView {
            workspace_folder: workspace.display().to_string(),
            folder: created.path.display().to_string(),
        })
    );
    assert_eq!(context.branch.name.as_deref(), Some(&*created.branch));
    let context = service.session_context(in_parent).expect("context");
    assert_eq!(context.worktree, None);
}
