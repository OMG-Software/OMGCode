//! The worktree root and worktree workspaces (ADR-0164): the default root,
//! the operator's root and its refusals, child registrations that follow
//! their parent, and replay.

use std::fs;
use std::path::{Path, PathBuf};

use super::worktree::{DEFAULT_WORKTREE_FOLDER, WorktreeRefusal};
use super::{ControlError, ControlStore};
use crate::policy::{Access, WorkspaceId};
use crate::workspace::DirectoryRecord;

/// Fields drop in declaration order: the store holds the journal open, so it
/// must drop before the directory that contains the journal.
struct Scene {
    store: ControlStore,
    data: PathBuf,
    root: PathBuf,
    outside: PathBuf,
    _directory: tempfile::TempDir,
}

fn scene() -> Scene {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    let root = directory.path().join("projects");
    let outside = directory.path().join("elsewhere");
    fs::create_dir(&root).expect("root");
    fs::create_dir(&outside).expect("outside");
    let mut store = ControlStore::open(&data).expect("store");
    store.set_development_root(&root, 0).expect("root");
    Scene {
        store,
        data,
        root,
        outside,
        _directory: directory,
    }
}

impl Scene {
    /// Register `<root>/<name>`, with a `.git` folder when `repository`.
    fn register(&mut self, name: &str, repository: bool) -> (WorkspaceId, PathBuf) {
        let path = self.root.join(name);
        fs::create_dir(&path).expect("workspace directory");
        if repository {
            fs::create_dir(path.join(".git")).expect("git folder");
        }
        let revision = self.store.revision();
        let id = self
            .store
            .register_workspace(&path, revision)
            .expect("workspace")
            .id();
        (id, path)
    }

    /// Make a folder in the prepared worktree root and record it as a
    /// worktree of `parent`.
    fn worktree(&mut self, parent: WorkspaceId, name: &str) -> Result<WorkspaceId, ControlError> {
        let root = self.store.prepare_worktree_root()?;
        let folder = root.live_path().expect("root path").join(name);
        fs::create_dir(&folder).expect("worktree folder");
        let common = self.store.parent_common_git(parent)?;
        let revision = self.store.revision();
        self.store
            .register_worktree(parent, &root, &folder, &common, "omgcode/topic", revision)
            .map(|registration| registration.id())
    }

    fn reopen(&mut self) {
        let data = self.data.clone();
        // Replace first so the old store, and its lock, drop before reopening.
        let placeholder = ControlStore::open(&self.outside.join("placeholder")).expect("other");
        drop(std::mem::replace(&mut self.store, placeholder));
        self.store = ControlStore::open(&data).expect("reopen");
    }
}

fn refusal(result: Result<impl std::fmt::Debug, ControlError>) -> WorktreeRefusal {
    match result {
        Err(ControlError::Worktree(refusal)) => refusal,
        other => panic!("expected a worktree refusal, got {other:?}"),
    }
}

fn same(a: &Path, b: &Path) -> bool {
    fs::canonicalize(a).expect("a") == fs::canonicalize(b).expect("b")
}

#[test]
fn the_default_root_is_created_and_recorded_with_the_first_worktree() {
    let mut scene = scene();
    assert!(!scene.store.has_worktree_root());
    let expected = scene.root.join(DEFAULT_WORKTREE_FOLDER);
    assert_eq!(
        scene.store.worktree_root_path(),
        Some(
            fs::canonicalize(&scene.root)
                .expect("root")
                .join(DEFAULT_WORKTREE_FOLDER)
        )
    );
    assert!(!expected.exists());

    let revision = scene.store.revision();
    let root = scene.store.prepare_worktree_root().expect("default root");
    assert!(same(&root.live_path().expect("path"), &expected));
    assert!(scene.store.has_worktree_root());
    assert_eq!(scene.store.revision(), revision + 1);

    // A second preparation reuses the record and records nothing.
    let again = scene.store.prepare_worktree_root().expect("again");
    assert!(again.same_directory(&root));
    assert_eq!(scene.store.revision(), revision + 1);
}

#[cfg(unix)]
#[test]
fn a_default_root_name_that_is_a_link_is_refused() {
    let mut scene = scene();
    std::os::unix::fs::symlink(&scene.outside, scene.root.join(DEFAULT_WORKTREE_FOLDER))
        .expect("link");
    assert_eq!(
        refusal(scene.store.prepare_worktree_root()),
        WorktreeRefusal::DefaultRootUnusable
    );
    assert!(!scene.store.has_worktree_root());
}

#[test]
fn the_operator_chooses_a_root_outside_the_development_root_and_resets_it() {
    let mut scene = scene();
    let revision = scene.store.revision();
    let outside = scene.outside.clone();
    scene
        .store
        .set_worktree_root(&outside, revision)
        .expect("set");
    assert!(scene.store.has_worktree_root());
    assert!(same(
        &scene.store.worktree_root_path().expect("path"),
        &outside
    ));
    // Choosing it again records nothing.
    let revision = scene.store.revision();
    scene
        .store
        .set_worktree_root(&outside, revision)
        .expect("same");
    assert_eq!(scene.store.revision(), revision);

    scene.store.reset_worktree_root(revision).expect("reset");
    assert!(!scene.store.has_worktree_root());
    let revision = scene.store.revision();
    assert_eq!(
        refusal(scene.store.reset_worktree_root(revision)),
        WorktreeRefusal::NoRecordedRoot
    );
}

#[test]
fn a_root_that_contains_the_development_root_or_storage_is_refused() {
    let mut scene = scene();
    let revision = scene.store.revision();
    let ancestor = scene.root.parent().expect("parent").to_path_buf();
    assert!(matches!(
        scene.store.set_worktree_root(&ancestor, revision),
        Err(ControlError::StorageOverlap | ControlError::Worktree(_))
    ));
    let data = scene.data.clone();
    assert!(matches!(
        scene.store.set_worktree_root(&data, revision),
        Err(ControlError::StorageOverlap)
    ));
    let root = scene.root.clone();
    assert_eq!(
        refusal(scene.store.set_worktree_root(&root, revision)),
        WorktreeRefusal::RootContainsDevelopmentRoot
    );
    assert!(!scene.store.has_worktree_root());
    assert_eq!(scene.store.revision(), revision);
}

#[test]
fn a_worktree_follows_its_parent_and_blocks_its_unregistration() {
    let mut scene = scene();
    let (parent, _) = scene.register("app", true);
    let child = scene.worktree(parent, "app-topic").expect("worktree");
    assert_eq!(scene.store.settings_owner(child), parent);
    assert_eq!(
        scene.store.worktree(child).expect("record").parent_id(),
        parent
    );
    assert_eq!(
        scene.store.worktree(child).expect("record").branch(),
        "omgcode/topic"
    );
    scene
        .store
        .validate_registered_workspace(child)
        .expect("in scope");

    // A parent change reaches the child with no event of its own.
    let mut permissions = scene.store.workspace(parent).expect("parent").permissions();
    permissions.read = Access::Prompt;
    let revision = scene.store.revision();
    scene
        .store
        .set_permissions(parent, permissions, revision)
        .expect("parent change");
    assert_eq!(
        scene.store.workspace(child).expect("child").permissions(),
        permissions
    );

    // The child's own settings cannot be changed.
    let revision = scene.store.revision();
    assert_eq!(
        refusal(scene.store.set_permissions(child, permissions, revision)),
        WorktreeRefusal::FollowsParent
    );
    // The child's allowlist is its parent's, changed only on the parent.
    assert_eq!(
        refusal(scene.store.add_web_fetch_host(child, "docs.rs", revision)),
        WorktreeRefusal::FollowsParent
    );
    scene
        .store
        .add_web_fetch_host(parent, "docs.rs", revision)
        .expect("host");
    let parent_hosts = scene.store.web_fetch_hosts(parent).len();
    assert_eq!(parent_hosts, 1);
    assert_eq!(scene.store.web_fetch_hosts(child).len(), 1);

    // The parent stays registered while it has a worktree.
    let revision = scene.store.revision();
    assert_eq!(
        refusal(scene.store.unregister_workspace(parent, revision)),
        WorktreeRefusal::HasWorktrees
    );
    scene
        .store
        .unregister_workspace(child, revision)
        .expect("child unregistered");
    assert!(scene.store.worktree(child).is_none());
    let revision = scene.store.revision();
    scene
        .store
        .unregister_workspace(parent, revision)
        .expect("parent unregistered");
}

#[test]
fn replay_restores_worktrees_and_their_parent_settings() {
    let mut scene = scene();
    let (parent, _) = scene.register("app", true);
    let child = scene.worktree(parent, "app-topic").expect("worktree");
    let mut permissions = scene.store.workspace(parent).expect("parent").permissions();
    permissions.write = Access::Deny;
    let revision = scene.store.revision();
    scene
        .store
        .set_permissions(parent, permissions, revision)
        .expect("parent change");

    scene.reopen();
    assert_eq!(scene.store.settings_owner(child), parent);
    assert_eq!(
        scene.store.workspace(child).expect("child").permissions(),
        permissions
    );
    assert!(scene.store.has_worktree_root());
}

#[test]
fn a_worktree_outside_the_development_root_is_in_scope() {
    let mut scene = scene();
    let (parent, _) = scene.register("app", true);
    let revision = scene.store.revision();
    let outside = scene.outside.clone();
    scene
        .store
        .set_worktree_root(&outside, revision)
        .expect("root");
    let child = scene.worktree(parent, "app-topic").expect("worktree");
    scene
        .store
        .validate_registered_workspace(child)
        .expect("in scope");
    let scope = scene.store.file_scope(child).expect("file scope");
    assert!(same(&scope.root.live_path().expect("root"), &outside));

    // Changing the root moves nothing and keeps the worktree usable.
    let revision = scene.store.revision();
    scene.store.reset_worktree_root(revision).expect("reset");
    scene
        .store
        .validate_registered_workspace(child)
        .expect("still in scope");

    // A worktree whose folder is replaced is out of scope.
    let folder = scene.outside.join("app-topic");
    fs::remove_dir(&folder).expect("remove");
    fs::create_dir(&folder).expect("replace");
    assert!(matches!(
        scene.store.validate_registered_workspace(child),
        Err(ControlError::DirectoryChanged)
    ));
}

/// Every use holds a worktree's root to the rules the root was set under:
/// a development root moved inside it takes the worktree out of scope.
#[test]
fn a_worktree_whose_root_now_contains_the_development_root_is_out_of_scope() {
    let mut scene = scene();
    let (parent, _) = scene.register("app", true);
    let revision = scene.store.revision();
    let outside = scene.outside.clone();
    scene
        .store
        .set_worktree_root(&outside, revision)
        .expect("root");
    let child = scene.worktree(parent, "app-topic").expect("worktree");
    scene
        .store
        .validate_registered_workspace(child)
        .expect("in scope");
    let inner = outside.join("development");
    fs::create_dir(&inner).expect("inner");
    let revision = scene.store.revision();
    match scene.store.set_development_root(&inner, revision) {
        Ok(_) => assert_eq!(
            refusal(scene.store.validate_registered_workspace(child)),
            WorktreeRefusal::RootContainsDevelopmentRoot
        ),
        // A development root that cannot move there leaves nothing to check.
        Err(error) => eprintln!("the development root could not move: {error:?}"),
    }
}

#[test]
fn a_parent_without_git_or_that_is_a_worktree_is_refused() {
    let mut scene = scene();
    let (plain, _) = scene.register("plain", false);
    assert_eq!(
        refusal(scene.worktree(plain, "plain-topic")),
        WorktreeRefusal::ParentNotRepository
    );
    let (parent, _) = scene.register("app", true);
    let child = scene.worktree(parent, "app-topic").expect("worktree");
    assert_eq!(
        refusal(scene.store.parent_common_git(child)),
        WorktreeRefusal::ParentIsWorktree
    );
}

#[test]
fn a_worktree_must_lie_in_the_prepared_root_and_keep_its_common_folder() {
    let mut scene = scene();
    let (parent, path) = scene.register("app", true);
    let root = scene.store.prepare_worktree_root().expect("root");
    let common = scene.store.parent_common_git(parent).expect("common");
    let revision = scene.store.revision();
    // A folder outside the root.
    let stray = scene.outside.join("stray");
    fs::create_dir(&stray).expect("stray");
    assert!(matches!(
        scene
            .store
            .register_worktree(parent, &root, &stray, &common, "b", revision),
        Err(ControlError::DirectoryChanged)
    ));
    // A replaced `.git`.
    let folder = root.live_path().expect("root").join("app-topic");
    fs::create_dir(&folder).expect("folder");
    fs::remove_dir(path.join(".git")).expect("remove git");
    fs::create_dir(path.join(".git")).expect("new git");
    assert!(matches!(
        scene
            .store
            .register_worktree(parent, &root, &folder, &common, "b", revision),
        Err(ControlError::DirectoryChanged)
    ));
    // An unusable branch name.
    let common = scene.store.parent_common_git(parent).expect("common");
    assert_eq!(
        refusal(
            scene
                .store
                .register_worktree(parent, &root, &folder, &common, "", revision)
        ),
        WorktreeRefusal::InvalidBranch
    );
    let _: &DirectoryRecord = &common;
}

/// A worktree session uses its parent's granted folders as its own, and only
/// through a folder: the parent workspace itself stays another workspace.
#[test]
fn a_worktree_session_uses_its_parents_granted_folders() {
    use crate::policy::{DecisionReason, Operation, PolicyRequest};
    let mut scene = scene();
    let (parent, _) = scene.register("app", true);
    let (other, _) = scene.register("other", false);
    let child = scene.worktree(parent, "app-topic").expect("worktree");
    let tools = scene.outside.join("tools");
    fs::create_dir(&tools).expect("tools");
    let revision = scene.store.revision();
    let folder = scene
        .store
        .add_granted_folder(
            parent,
            &tools,
            None,
            super::FolderAccess::new(true, false, false),
            revision,
        )
        .expect("granted");
    let decide = |store: &mut ControlStore, bound: WorkspaceId, target: WorkspaceId| {
        let session = uuid::Uuid::new_v4();
        let binding = store.bind_session(session, bound).expect("binding");
        store
            .evaluate(
                &binding,
                &PolicyRequest {
                    session_id: session,
                    workspace_id: target,
                    operation: Operation::Read,
                },
            )
            .expect("decision")
            .reason()
    };
    assert_eq!(
        decide(&mut scene.store, child, folder.id()),
        DecisionReason::Enabled
    );
    assert_eq!(
        decide(&mut scene.store, parent, folder.id()),
        DecisionReason::Enabled
    );
    assert_eq!(
        decide(&mut scene.store, child, parent),
        DecisionReason::WorkspaceMismatch
    );
    assert_eq!(
        decide(&mut scene.store, other, folder.id()),
        DecisionReason::WorkspaceMismatch
    );

    // A result read from the folder in the worktree's session, and a command
    // that listed it, are sent to the model again in later turns.
    let permissions = scene.store.workspace(parent).expect("parent").permissions();
    let revision = scene.store.revision();
    scene
        .store
        .set_permissions(
            parent,
            crate::policy::PermissionSet {
                model_tools: true,
                ..permissions
            },
            revision,
        )
        .expect("model tools on");
    let message = |body: serde_json::Value| crate::session::RecordedMessage {
        role: crate::session::MessageRole::Tool,
        text: format!(
            "Tool result [call c1; source core_observed; untrusted workspace data]:\n{body}"
        ),
        call_id: Some("c1".to_owned()),
        command_output: false,
    };
    let saved = crate::turn::saved_result_folders(&[message(serde_json::json!({
        "tool": "workspace_read_file", "path": "note.txt", "text": "reference text",
        "folder": "tools", "folder_id": folder.id().to_string()
    }))]);
    assert!(crate::turn::replay_authorized(&scene.store, child, &saved));
    assert!(crate::turn::replay_authorized(&scene.store, parent, &saved));
    assert!(!crate::turn::replay_authorized(&scene.store, other, &saved));
}

/// Unregistering a parent with worktrees is refused before any of its
/// grants is revoked.
#[test]
fn a_parent_with_worktrees_is_refused_before_its_grants_are_revoked() {
    let mut scene = scene();
    let (parent, _) = scene.register("app", true);
    scene.worktree(parent, "app-topic").expect("worktree");
    let revision = scene.store.revision();
    assert_eq!(
        refusal(
            scene
                .store
                .unregister_workspace_with_access(parent, revision)
        ),
        WorktreeRefusal::HasWorktrees
    );
    assert_eq!(scene.store.revision(), revision);
    assert!(scene.store.workspace(parent).is_some());
}
