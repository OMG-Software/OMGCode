//! Folders granted to a workspace (ADR-0118): what a grant records, what it
//! refuses, what narrowing it counts, and that replay restores it.

use std::fs;
use std::path::{Path, PathBuf};

use super::folders::{BroadFolder, broad_folder_against};
use super::{ClaudeCodeDeclaration, ControlError, ControlStore};
use super::{FolderAccess, MAX_GRANTED_FOLDERS};
use crate::policy::WorkspaceId;

/// The one root-and-home check every folder grant outside a workspace makes
/// (ADR-0139). Without a home folder it refuses rather than allows, and the
/// `\\?\` and drive-letter forms of one path agree.
#[test]
fn the_broad_folder_check_refuses_without_a_home_and_compares_both_path_forms() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let folder = fs::canonicalize(directory.path()).expect("canonical folder");
    let home = folder.join("home");
    let release = folder.join("release");

    assert_eq!(broad_folder_against(&release, Some(home.clone())), None);
    assert_eq!(
        broad_folder_against(&folder, Some(home.clone())),
        Some(BroadFolder::Home)
    );
    assert_eq!(
        broad_folder_against(&home, Some(home.clone())),
        Some(BroadFolder::Home)
    );
    assert_eq!(
        broad_folder_against(&release, None),
        Some(BroadFolder::HomeUnknown)
    );
    let root = folder.ancestors().last().expect("root");
    assert_eq!(broad_folder_against(root, None), Some(BroadFolder::Root));

    let plain = crate::run::native_form(folder.clone()).expect("drive-letter form");
    let plain_home = crate::run::native_form(home.clone()).expect("drive-letter form");
    assert_eq!(
        broad_folder_against(&plain, Some(home)),
        Some(BroadFolder::Home)
    );
    assert_eq!(
        broad_folder_against(&folder, Some(plain_home)),
        Some(BroadFolder::Home)
    );
}

const READ: FolderAccess = FolderAccess::new(true, false, false);
const READ_WRITE: FolderAccess = FolderAccess::new(true, true, false);
const RUN: FolderAccess = FolderAccess::new(false, false, true);
const ALL: FolderAccess = FolderAccess::new(true, true, true);

/// Fields drop in declaration order: the store holds the journal open, so it
/// must drop before the directory that contains the journal.
struct Scene {
    store: ControlStore,
    data: PathBuf,
    workspace: PathBuf,
    workspace_id: WorkspaceId,
    base: PathBuf,
    _directory: tempfile::TempDir,
}

fn scene() -> Scene {
    let directory = tempfile::tempdir().expect("temporary directory");
    let base = directory.path().to_path_buf();
    let data = base.join("data");
    let root = base.join("projects");
    fs::create_dir(&root).expect("root");
    let mut store = ControlStore::open(&data).expect("store");
    store.set_development_root(&root, 0).expect("root");
    let workspace = root.join("app");
    fs::create_dir(&workspace).expect("workspace directory");
    let revision = store.revision();
    let workspace_id = store
        .register_workspace(&workspace, revision)
        .expect("workspace")
        .id();
    Scene {
        store,
        data,
        workspace,
        workspace_id,
        base,
        _directory: directory,
    }
}

impl Scene {
    /// A new directory beside the development root, outside every workspace.
    fn outside(&self, name: &str) -> PathBuf {
        let path = self.base.join(name);
        fs::create_dir_all(&path).expect("outside directory");
        path
    }

    fn grant(
        &mut self,
        path: &Path,
        name: Option<&str>,
        access: FolderAccess,
    ) -> Result<super::GrantedFolder, ControlError> {
        let revision = self.store.revision();
        self.store
            .add_granted_folder(self.workspace_id, path, name, access, revision)
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, ControlError>) -> &'static str {
    match result {
        Err(ControlError::GrantRefused(reason)) => reason,
        other => panic!("expected a refused grant, got {other:?}"),
    }
}

/// A grant records the folder, the access, and a name from the folder's own
/// name; it advances the revision once; and the workspace lists it.
#[test]
fn a_grant_records_the_folder_with_a_derived_name() {
    let mut scene = scene();
    let folder = scene.outside("Other Project");
    let before = scene.store.revision();

    let granted = scene.grant(&folder, None, READ_WRITE).expect("grant");

    assert_eq!(granted.name(), "Other-Project");
    assert_eq!(granted.access(), READ_WRITE);
    assert_eq!(granted.workspace_id(), scene.workspace_id);
    assert_eq!(scene.store.revision(), before + 1);
    let listed: Vec<_> = scene.store.granted_folders(scene.workspace_id).collect();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id(), granted.id());
    assert!(
        scene
            .store
            .granted_folder_named(scene.workspace_id, "other-project")
            .is_some(),
        "names compare without regard to case"
    );
}

/// An audit of a granted folder's scope records the owning workspace, so the
/// decision returns and the event replays.
#[test]
fn evaluating_a_granted_folder_returns_the_decision_and_replays() {
    use crate::policy::{DecisionReason, Operation, PolicyRequest};
    let mut scene = scene();
    let folder = scene.outside("tools");
    let granted = scene.grant(&folder, None, READ).expect("grant");
    let session = uuid::Uuid::new_v4();
    let binding = scene
        .store
        .bind_session(session, scene.workspace_id)
        .expect("binding");

    let decision = scene
        .store
        .evaluate(
            &binding,
            &PolicyRequest {
                session_id: session,
                workspace_id: granted.id(),
                operation: Operation::Read,
            },
        )
        .expect("the folder is audited");

    assert_eq!(decision.reason(), DecisionReason::Enabled);
    let Scene {
        store,
        data,
        _directory,
        ..
    } = scene;
    let revision = store.revision();
    drop(store);
    let reopened = ControlStore::open(&data).expect("the audit replays");
    assert_eq!(reopened.revision(), revision);
}

/// The journal replays a grant, a change, and a removal in order.
#[test]
fn replay_restores_grants_changes_and_removals() {
    let mut scene = scene();
    let kept = scene.outside("kept");
    let dropped = scene.outside("dropped");
    let kept_grant = scene.grant(&kept, None, READ).expect("kept");
    let dropped_grant = scene.grant(&dropped, None, READ).expect("dropped");
    let revision = scene.store.revision();
    scene
        .store
        .set_granted_folder_access(kept_grant.id(), READ_WRITE, revision)
        .expect("widen");
    let revision = scene.store.revision();
    scene
        .store
        .remove_granted_folder(dropped_grant.id(), revision)
        .expect("remove");
    let (data, workspace_id, final_revision) = (
        scene.data.clone(),
        scene.workspace_id,
        scene.store.revision(),
    );
    let Scene {
        store, _directory, ..
    } = scene;
    drop(store);

    let reopened = ControlStore::open(&data).expect("reopen");

    assert_eq!(reopened.revision(), final_revision);
    let listed: Vec<_> = reopened.granted_folders(workspace_id).collect();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id(), kept_grant.id());
    assert_eq!(listed[0].access(), READ_WRITE);
}

/// A grant that names nothing, a stale revision, and an unknown workspace
/// change nothing.
#[test]
fn an_empty_access_a_stale_revision_and_an_unknown_workspace_are_refused() {
    let mut scene = scene();
    let folder = scene.outside("docs");
    let revision = scene.store.revision();

    let reason = refused(scene.grant(&folder, None, FolderAccess::default()));
    assert!(reason.contains("read, write, or execute"));
    assert!(matches!(
        scene.store.add_granted_folder(
            scene.workspace_id,
            &folder,
            None,
            READ,
            revision.wrapping_sub(1)
        ),
        Err(ControlError::Conflict { .. })
    ));
    assert!(matches!(
        scene
            .store
            .add_granted_folder(WorkspaceId::fresh(), &folder, None, READ, revision),
        Err(ControlError::UnknownWorkspace)
    ));
    assert_eq!(scene.store.revision(), revision);
    assert_eq!(scene.store.granted_folders(scene.workspace_id).count(), 0);
}

/// A folder must exist and be a directory.
#[test]
fn a_missing_folder_and_a_file_are_refused() {
    let mut scene = scene();
    let missing = scene.base.join("missing");
    let file = scene.base.join("file.txt");
    fs::write(&file, b"text").expect("file");

    assert!(scene.grant(&missing, None, READ).is_err());
    assert!(scene.grant(&file, None, READ).is_err());
    assert_eq!(scene.store.granted_folders(scene.workspace_id).count(), 0);
}

/// A drive or filesystem root hands over everything and is refused.
#[test]
fn a_filesystem_root_is_refused() {
    let mut scene = scene();
    let root = scene
        .base
        .ancestors()
        .last()
        .expect("a root ancestor")
        .to_path_buf();

    let reason = refused(scene.grant(&root, None, READ));

    assert!(reason.contains("root"), "{reason}");
}

/// Application storage cannot be granted, so a model never reads the journal.
#[test]
fn application_storage_is_refused() {
    let mut scene = scene();
    let data = scene.data.clone();

    assert!(matches!(
        scene.grant(&data, None, READ),
        Err(ControlError::StorageOverlap)
    ));
}

/// The workspace itself, a folder containing it, and a folder inside it are
/// refused: the first two add nothing and widen access beyond what was asked
/// for, and the last is already reachable.
#[test]
fn the_workspace_and_its_ancestors_and_descendants_are_refused() {
    let mut scene = scene();
    let workspace = scene.workspace.clone();
    let parent = workspace.parent().expect("parent").to_path_buf();
    let inside = workspace.join("src");
    fs::create_dir(&inside).expect("inside");

    for path in [&workspace, &parent, &inside] {
        let reason = refused(scene.grant(path, None, READ));
        assert!(reason.contains("workspace"), "{reason}");
    }
}

/// Folders of one workspace cannot overlap, so one path has one answer; the
/// same folder may serve another workspace.
#[test]
fn overlapping_folders_are_refused_within_a_workspace_only() {
    let mut scene = scene();
    let outer = scene.outside("shared");
    let inner = outer.join("lib");
    fs::create_dir(&inner).expect("inner");
    scene.grant(&outer, None, READ).expect("outer");

    assert!(refused(scene.grant(&inner, None, READ)).contains("overlap"));
    assert!(refused(scene.grant(&outer, Some("again"), READ)).contains("overlap"));

    let second = scene.workspace.parent().expect("root").join("second");
    fs::create_dir(&second).expect("second workspace");
    let revision = scene.store.revision();
    let second_id = scene
        .store
        .register_workspace(&second, revision)
        .expect("second")
        .id();
    let revision = scene.store.revision();
    scene
        .store
        .add_granted_folder(second_id, &outer, None, READ, revision)
        .expect("another workspace may hold the same folder");
}

/// Names are reduced to the allowed characters, made unique, and an explicit
/// name must already be valid and free.
#[test]
fn names_are_sanitized_made_unique_and_validated() {
    let mut scene = scene();
    let first = scene.outside("a/docs");
    let second = scene.outside("b/docs");
    let odd = scene.outside("__weird name!");

    let one = scene.grant(&first, None, READ).expect("first");
    let two = scene.grant(&second, None, READ).expect("second");
    let three = scene.grant(&odd, None, READ).expect("odd");

    assert_eq!(one.name(), "docs");
    assert_eq!(two.name(), "docs-2");
    assert_eq!(three.name(), "weird-name-");

    let named = scene.outside("c/named");
    for bad in ["", "-x", ".x", "has space", "ünï", &"x".repeat(33)] {
        let reason = refused(scene.grant(&named, Some(bad), READ));
        assert!(reason.contains("folder name"), "{bad:?}: {reason}");
    }
    let reason = refused(scene.grant(&named, Some("DOCS"), READ));
    assert!(reason.contains("already has"), "{reason}");
    assert_eq!(
        scene
            .grant(&named, Some("mine"), READ)
            .expect("explicit")
            .name(),
        "mine"
    );
}

/// A workspace holds at most 16 folders.
#[test]
fn a_workspace_holds_at_most_sixteen_folders() {
    let mut scene = scene();
    for index in 0..MAX_GRANTED_FOLDERS {
        let folder = scene.outside(&format!("folder-{index}"));
        scene.grant(&folder, None, READ).expect("within the limit");
    }
    let extra = scene.outside("one-too-many");

    assert!(refused(scene.grant(&extra, None, READ)).contains("at most 16"));
}

/// Changing access records one event, an unchanged set records none, and an
/// empty set is refused in favour of removal.
#[test]
fn access_changes_advance_the_revision_only_when_they_change_something() {
    let mut scene = scene();
    let folder = scene.outside("docs");
    let granted = scene.grant(&folder, None, READ).expect("grant");

    let revision = scene.store.revision();
    scene
        .store
        .set_granted_folder_access(granted.id(), READ, revision)
        .expect("unchanged");
    assert_eq!(scene.store.revision(), revision);

    let changed = scene
        .store
        .set_granted_folder_access(granted.id(), READ_WRITE, revision)
        .expect("widen");
    assert_eq!(changed.access(), READ_WRITE);
    assert_eq!(scene.store.revision(), revision + 1);

    let revision = scene.store.revision();
    assert!(
        refused(scene.store.set_granted_folder_access(
            granted.id(),
            FolderAccess::default(),
            revision
        ))
        .contains("remove it instead")
    );
    assert!(
        scene
            .store
            .set_granted_folder_access(WorkspaceId::fresh(), READ, revision)
            .is_err()
    );
}

/// A running command watches a count that rises only when a change takes
/// away access that a command could hold. Not on Windows, where `execute`
/// records real container grants; its own tests cover them.
#[cfg(not(windows))]
#[test]
fn only_losing_command_access_counts_as_a_revocation() {
    let mut scene = scene();
    let folder = scene.outside("tools");
    let granted = scene.grant(&folder, None, ALL).expect("grant");
    let id = granted.id();
    let workspace_id = scene.workspace_id;
    let count = |scene: &Scene| scene.store.grant_revocations(workspace_id);
    assert_eq!(count(&scene), 0);

    let set = |scene: &mut Scene, access| {
        let revision = scene.store.revision();
        scene
            .store
            .set_granted_folder_access(id, access, revision)
            .expect("change");
    };

    // Losing read changes nothing a command holds: execute keeps it readable.
    set(&mut scene, FolderAccess::new(false, true, true));
    assert_eq!(count(&scene), 0);
    // Losing write while execute stays takes away what a command could write.
    set(&mut scene, RUN);
    assert_eq!(count(&scene), 1);
    // Widening never counts.
    set(&mut scene, ALL);
    assert_eq!(count(&scene), 1);
    // Losing execute takes the folder out of the sandbox.
    set(&mut scene, READ_WRITE);
    assert_eq!(count(&scene), 2);
    // A file-tool-only grant is not in any sandbox, so removing it counts nothing.
    let revision = scene.store.revision();
    scene
        .store
        .remove_granted_folder(id, revision)
        .expect("remove");
    assert_eq!(count(&scene), 2);
}

/// Removing a folder a command could use counts, and leaves the folder alone.
/// Not on Windows, where `execute` records a real container grant.
#[cfg(not(windows))]
#[test]
fn removing_a_runnable_folder_counts_and_keeps_the_folder() {
    let mut scene = scene();
    let folder = scene.outside("tools");
    fs::write(folder.join("keep.txt"), b"data").expect("file");
    let granted = scene.grant(&folder, None, RUN).expect("grant");
    let revision = scene.store.revision();

    scene
        .store
        .remove_granted_folder(granted.id(), revision)
        .expect("remove");

    assert_eq!(scene.store.grant_revocations(scene.workspace_id), 1);
    assert!(folder.join("keep.txt").is_file());
    assert_eq!(scene.store.granted_folders(scene.workspace_id).count(), 0);
}

/// Unregistering a workspace drops its grants with it, and replay agrees.
#[test]
fn unregistering_a_workspace_drops_its_folders() {
    let mut scene = scene();
    let folder = scene.outside("docs");
    scene.grant(&folder, None, READ).expect("grant");
    let revision = scene.store.revision();
    scene
        .store
        .unregister_workspace(scene.workspace_id, revision)
        .expect("unregister");
    assert_eq!(scene.store.granted_folders(scene.workspace_id).count(), 0);

    let data = scene.data.clone();
    let Scene {
        store, _directory, ..
    } = scene;
    drop(store);
    let reopened = ControlStore::open(&data).expect("reopen");
    assert_eq!(reopened.workspaces().count(), 0);
}

/// The access set compares and prints in a fixed order.
#[test]
fn access_sets_compare_and_print_in_a_fixed_order() {
    assert!(READ.is_within(READ_WRITE));
    assert!(!READ_WRITE.is_within(READ));
    assert!(FolderAccess::default().is_within(READ));
    assert_eq!(ALL.to_string(), "read, write, execute");
    assert_eq!(RUN.to_string(), "execute");
    assert_eq!(FolderAccess::default().to_string(), "none");
}

/// A Claude Code connection's sign-in folder holds its credentials, so a
/// granted folder must not be that folder, contain it, or lie inside it.
#[test]
fn a_folder_that_overlaps_a_claude_code_sign_in_folder_is_refused() {
    let mut scene = scene();
    let tools = scene.outside("claude-tools");
    let program = tools.join(if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    });
    fs::write(&program, b"not a real program").expect("program");
    let holder = scene.outside("holder");
    let sign_in = holder.join("claude-sign-in");
    fs::create_dir(&sign_in).expect("sign-in folder");
    let inside = sign_in.join("sessions");
    fs::create_dir(&inside).expect("a folder inside it");
    let revision = scene.store.revision();
    scene
        .store
        .add_claude_code_profile(
            &ClaudeCodeDeclaration {
                name: "claude".to_owned(),
                program,
                config_folder: sign_in.clone(),
            },
            revision,
        )
        .expect("connection");

    for path in [&sign_in, &holder, &inside] {
        let reason = refused(scene.grant(path, None, READ));
        assert!(reason.contains("Claude Code sign-in"), "{path:?}: {reason}");
    }
    assert_eq!(scene.store.granted_folders(scene.workspace_id).count(), 0);
}

/// The reverse of the sign-in refusal: a connection's sign-in folder must not
/// lie in a granted folder or hold one, or the model could read its credentials.
#[test]
fn a_claude_code_sign_in_folder_that_overlaps_a_granted_folder_is_refused() {
    let mut scene = scene();
    let tools = scene.outside("claude-tools");
    let program = tools.join(if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    });
    fs::write(&program, b"not a real program").expect("program");
    let outer = scene.outside("outer");
    let holder = scene.outside("outer/holder");
    let inner = scene.outside("outer/holder/inner");
    let apart = scene.outside("apart");
    scene.grant(&holder, None, READ).expect("granted first");
    let declaration = |folder: &Path| ClaudeCodeDeclaration {
        name: "claude".to_owned(),
        program: program.clone(),
        config_folder: folder.to_path_buf(),
    };

    for folder in [&inner, &holder, &outer] {
        let revision = scene.store.revision();
        let error = scene
            .store
            .add_claude_code_profile(&declaration(folder), revision)
            .expect_err("a sign-in folder in reach of the model");
        assert!(
            matches!(&error, ControlError::ProviderRefused(reason) if reason.contains("granted to a workspace")),
            "{folder:?}: {error:?}"
        );
    }
    // A folder that overlaps no granted folder is accepted.
    let revision = scene.store.revision();
    scene
        .store
        .add_claude_code_profile(&declaration(&apart), revision)
        .expect("a separate sign-in folder");
}

/// A command's sandbox holds only folders granted `execute`: read-only
/// without `write`, read-write with it, and never one granted for the file
/// tools alone (ADR-0118). Windows records container grants for these, which
/// its own test covers with real access-control entries.
#[cfg(not(windows))]
#[test]
fn only_runnable_folders_join_the_sandbox_and_write_decides_the_list() {
    let mut scene = scene();
    let tools = scene.outside("tools");
    let build = scene.outside("build");
    let docs = scene.outside("docs");
    scene
        .grant(&tools, None, FolderAccess::new(true, false, true))
        .expect("tools");
    scene
        .grant(&build, None, FolderAccess::new(false, true, true))
        .expect("build");
    scene.grant(&docs, None, READ_WRITE).expect("docs");

    let roots = crate::run::granted_folder_roots(&scene.store, scene.workspace_id).expect("roots");

    let names: Vec<_> = roots.listed.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["tools", "build"]);
    assert_eq!(roots.read_only.len(), 1);
    assert!(roots.read_only[0].ends_with("tools"));
    assert_eq!(roots.read_write.len(), 1);
    assert!(roots.read_write[0].ends_with("build"));
}

/// Each runnable folder is bound to its record's identity and creation time,
/// so a folder moved or recreated into its place is refused (ADR-0135). The
/// expected entries come from the file system, not from the records.
#[cfg(not(windows))]
#[test]
fn every_runnable_folder_is_bound_to_its_record() {
    let mut scene = scene();
    let tools = scene.outside("tools");
    let build = scene.outside("build");
    let docs = scene.outside("docs");
    scene
        .grant(&tools, None, FolderAccess::new(true, false, true))
        .expect("tools");
    scene
        .grant(&build, None, FolderAccess::new(false, true, true))
        .expect("build");
    scene.grant(&docs, None, READ_WRITE).expect("docs");

    let roots = crate::run::granted_folder_roots(&scene.store, scene.workspace_id).expect("roots");

    let expected: Vec<_> = roots
        .listed
        .iter()
        .map(|(_, path)| {
            let folder = fs::File::open(path).expect("folder");
            omgcode_platform::process::CheckedFolder {
                path: path.clone(),
                identity: omgcode_platform::directory_identity(&folder).expect("identity"),
                created: folder
                    .metadata()
                    .expect("metadata")
                    .created()
                    .expect("creation time"),
            }
        })
        .collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(roots.checked, expected);
}

/// A runnable folder that was moved refuses the run instead of dropping.
#[cfg(not(windows))]
#[test]
fn a_moved_runnable_folder_refuses_the_run() {
    let mut scene = scene();
    let tools = scene.outside("tools");
    scene.grant(&tools, None, RUN).expect("tools");
    fs::rename(&tools, scene.base.join("tools-moved")).expect("move the folder");
    fs::create_dir(&tools).expect("a different folder at the same path");

    let result = crate::run::granted_folder_roots(&scene.store, scene.workspace_id);

    assert!(result.is_err(), "a replaced folder must refuse the run");
}

/// On Windows a command reaches a runnable folder only through a container
/// grant, applied after the folder is recorded and revoked before it changes
/// or goes. These tests change real access-control entries on temporary
/// folders and delete the container profile they create.
#[cfg(windows)]
mod windows {
    use super::*;
    use crate::control::container_name;
    use omgcode_platform::container::{ContainerAccess, granted_access};

    fn access(scene: &Scene, folder: &Path) -> Option<ContainerAccess> {
        granted_access(folder, &container_name(scene.workspace_id).expect("name")).expect("access")
    }

    #[test]
    fn a_runnable_folder_is_granted_changed_and_revoked_with_its_container_grant() {
        let mut scene = scene();
        let folder = scene.outside("tools");

        // Read alone is for the file tools: no container grant.
        let granted = scene.grant(&folder, None, READ).expect("read only");
        assert_eq!(access(&scene, &folder), None);
        assert!(scene.store.container_grants().is_empty());

        // Adding execute grants read-execute, and the roots list the folder.
        let revision = scene.store.revision();
        scene
            .store
            .set_granted_folder_access(granted.id(), FolderAccess::new(true, false, true), revision)
            .expect("add execute");
        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadExecute));
        let roots =
            crate::run::granted_folder_roots(&scene.store, scene.workspace_id).expect("roots");
        assert_eq!(roots.read_only.len(), 1);

        // Write with execute is read-write, in the read-write list.
        let revision = scene.store.revision();
        scene
            .store
            .set_granted_folder_access(granted.id(), ALL, revision)
            .expect("add write");
        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadWrite));
        let roots =
            crate::run::granted_folder_roots(&scene.store, scene.workspace_id).expect("roots");
        assert_eq!((roots.read_only.len(), roots.read_write.len()), (0, 1));
        assert_eq!(scene.store.container_grants().len(), 1);

        // Losing execute revokes it, and the count a running command watches rises.
        let before = scene.store.grant_revocations(scene.workspace_id);
        let revision = scene.store.revision();
        scene
            .store
            .set_granted_folder_access(granted.id(), READ_WRITE, revision)
            .expect("drop execute");
        assert_eq!(access(&scene, &folder), None);
        assert!(scene.store.container_grants().is_empty());
        assert!(scene.store.grant_revocations(scene.workspace_id) > before);
    }

    /// A change that stopped halfway is finished by asking again: when the
    /// recorded access already matches but the container grant is gone, the
    /// same request grants it again instead of returning early.
    #[test]
    fn asking_again_restores_a_container_grant_that_is_missing() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        let granted = scene.grant(&folder, None, ALL).expect("read-write");
        let grant_id = scene
            .store
            .container_grant_on(scene.workspace_id, granted.directory())
            .expect("the container grant")
            .grant()
            .id();
        scene
            .store
            .revoke_container_grant(grant_id)
            .expect("lose the grant behind the folder's back");
        assert_eq!(access(&scene, &folder), None);

        let revision = scene.store.revision();
        scene
            .store
            .set_granted_folder_access(granted.id(), ALL, revision)
            .expect("the same request repairs it");

        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadWrite));
        let revision = scene.store.revision();
        scene
            .store
            .remove_granted_folder(granted.id(), revision)
            .expect("remove");
    }

    /// A container grant the operator already made for the directory is not
    /// ours to reuse or undo: the add is refused before anything is recorded,
    /// and the existing grant stays.
    #[test]
    fn a_directory_with_a_container_grant_already_is_refused_and_the_grant_stays() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        let revision = scene.store.revision();
        let existing = scene
            .store
            .grant_container_access(
                scene.workspace_id,
                &folder,
                crate::control::ContainerGrantAccess::ReadExecute,
                revision,
            )
            .expect("an ordinary grant outside the development root");
        let events = scene.store.revision();

        for flags in [READ, RUN] {
            let reason = refused(scene.grant(&folder, None, flags));
            assert!(reason.contains("already has a container grant"), "{reason}");
        }
        assert_eq!(scene.store.revision(), events, "nothing was recorded");
        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadExecute));
        scene
            .store
            .revoke_container_grant(existing.id())
            .expect("clean up");
    }

    /// A native grant that fails after its intent is recorded leaves a
    /// `pending` container grant, which would refuse every command of the
    /// workspace. The failed add revokes it and removes the folder, and the
    /// same add then works.
    #[test]
    fn a_failed_native_grant_leaves_no_folder_and_no_pending_grant() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        scene.store.fail_next_grant = true;

        let error = scene
            .grant(&folder, None, RUN)
            .expect_err("the native grant fails");

        assert!(matches!(error, ControlError::Container(_)), "{error:?}");
        assert!(
            scene
                .store
                .granted_folders(scene.workspace_id)
                .next()
                .is_none()
        );
        assert!(
            scene.store.container_grants().is_empty(),
            "the pending grant was revoked"
        );
        assert_eq!(access(&scene, &folder), None);

        let granted = scene.grant(&folder, None, RUN).expect("a retry works");
        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadExecute));
        let revision = scene.store.revision();
        scene
            .store
            .remove_granted_folder(granted.id(), revision)
            .expect("remove");
    }

    /// When the cleanup cannot revoke either, the folder stays listed with
    /// its grant `revoking`, and removing the folder runs the revocation
    /// again and finishes.
    #[test]
    fn a_failed_cleanup_keeps_the_folder_listed_and_removal_finishes_it() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        scene.store.fail_next_grant = true;
        scene.store.fail_next_revocation = true;

        let error = scene
            .grant(&folder, None, RUN)
            .expect_err("the grant and its cleanup fail");

        assert!(matches!(error, ControlError::Container(_)), "{error:?}");
        let listed: Vec<_> = scene.store.granted_folders(scene.workspace_id).collect();
        assert_eq!(listed.len(), 1, "the folder stays listed for recovery");
        let id = listed[0].id();
        assert_eq!(scene.store.container_grants().len(), 1);
        assert_eq!(
            scene.store.container_grants()[0].state(),
            crate::control::ContainerGrantState::Revoking,
            "the cleanup's revocation was requested and not confirmed"
        );

        let revision = scene.store.revision();
        scene
            .store
            .remove_granted_folder(id, revision)
            .expect("removal runs the revocation again");

        assert!(
            scene
                .store
                .granted_folders(scene.workspace_id)
                .next()
                .is_none()
        );
        assert!(scene.store.container_grants().is_empty());
    }

    /// The record never claims less than the native grant gives. Widening
    /// records first: when the native step then fails, the record is wider and
    /// the grant is still the old one, so a command is refused, never given
    /// more than was recorded. Asking again finishes the change.
    #[test]
    fn widening_records_first_and_a_failed_native_step_is_finished_by_asking_again() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        let granted = scene.grant(&folder, None, RUN).expect("read-execute");
        let revision = scene.store.revision();
        scene.store.fail_next_revocation = true;

        let failed = scene
            .store
            .set_granted_folder_access(granted.id(), ALL, revision);

        assert!(failed.is_err(), "the native step fails");
        let recorded = scene.store.granted_folder(granted.id()).expect("folder");
        assert_eq!(recorded.access(), ALL, "the widening was recorded first");
        let held: Vec<_> = scene.store.container_grants().iter().collect();
        assert_eq!(held.len(), 1);
        assert_eq!(
            held[0].grant().access(),
            crate::control::ContainerGrantAccess::ReadExecute,
            "the native grant was not widened"
        );

        let revision = scene.store.revision();
        scene
            .store
            .set_granted_folder_access(granted.id(), ALL, revision)
            .expect("asking again finishes it");
        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadWrite));
        let revision = scene.store.revision();
        scene
            .store
            .remove_granted_folder(granted.id(), revision)
            .expect("remove");
    }

    /// A native grant that fails after its intent is recorded leaves a
    /// `pending` one, which gives no known access. Asking again revokes it and
    /// grants the wanted level, instead of treating it as done.
    #[test]
    fn a_pending_grant_is_recovered_by_asking_again() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        let granted = scene.grant(&folder, None, RUN).expect("read-execute");
        let revision = scene.store.revision();
        scene.store.fail_next_grant = true;

        let failed = scene
            .store
            .set_granted_folder_access(granted.id(), ALL, revision);

        assert!(
            failed.is_err(),
            "the native grant fails after the revocation"
        );
        let held = scene.store.container_grants();
        assert_eq!(held.len(), 1);
        assert_eq!(
            held[0].state(),
            crate::control::ContainerGrantState::Pending,
            "the intent is recorded and the grant is not confirmed"
        );

        let revision = scene.store.revision();
        scene
            .store
            .set_granted_folder_access(granted.id(), ALL, revision)
            .expect("asking again recovers it");
        let held = scene.store.container_grants();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].state(), crate::control::ContainerGrantState::Active);
        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadWrite));
        let revision = scene.store.revision();
        scene
            .store
            .remove_granted_folder(granted.id(), revision)
            .expect("remove");
    }

    /// Narrowing changes the native grant first: when that fails, the record
    /// keeps the wider access, which the grant still gives, and asking again
    /// finishes the change.
    #[test]
    fn narrowing_changes_the_native_grant_first_and_a_failure_keeps_the_record() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        let granted = scene.grant(&folder, None, ALL).expect("read-write");
        let revision = scene.store.revision();
        scene.store.fail_next_revocation = true;

        let failed = scene
            .store
            .set_granted_folder_access(granted.id(), READ, revision);

        assert!(failed.is_err(), "the revocation fails");
        let recorded = scene.store.granted_folder(granted.id()).expect("folder");
        assert_eq!(
            recorded.access(),
            ALL,
            "the record still says what the grant gives"
        );

        let revision = scene.store.revision();
        scene
            .store
            .set_granted_folder_access(granted.id(), READ, revision)
            .expect("asking again finishes it");
        assert_eq!(access(&scene, &folder), None);
        assert!(scene.store.container_grants().is_empty());
        assert_eq!(
            scene
                .store
                .granted_folder(granted.id())
                .expect("folder")
                .access(),
            READ
        );
    }

    #[test]
    fn a_read_only_folder_prevents_an_ordinary_grant_on_the_same_directory() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        scene
            .grant(&folder, None, READ)
            .expect("a read-only folder");
        let revision = scene.store.revision();
        let access_level = crate::control::ContainerGrantAccess::ReadExecute;
        let (index, preview_error) = scene
            .store
            .check_container_grants(
                scene.workspace_id,
                std::slice::from_ref(&folder),
                access_level,
            )
            .expect_err("the preview must also refuse the duplicate");
        assert_eq!(index, 0);
        let reason = refused(scene.store.grant_container_access(
            scene.workspace_id,
            &folder,
            access_level,
            revision,
        ));
        assert!(reason.contains("already a granted folder"), "{reason}");
        assert!(matches!(preview_error, ControlError::GrantRefused(message) if message == reason));
        assert_eq!(scene.store.revision(), revision);
        assert_eq!(access(&scene, &folder), None);
    }

    #[test]
    fn a_legacy_read_only_folder_leaves_an_ordinary_grant_in_place() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        let granted = scene
            .grant(&folder, None, READ)
            .expect("a read-only folder");
        let ordinary = scene.store.test_record_grant(
            scene.workspace_id,
            &folder,
            crate::control::ContainerGrantAccess::ReadExecute,
        );

        let revision = scene.store.revision();
        let refused = scene
            .store
            .set_granted_folder_access(granted.id(), RUN, revision);
        assert!(
            matches!(&refused, Err(ControlError::GrantRefused(reason)) if reason.contains("already has a container grant")),
            "{refused:?}"
        );
        assert_eq!(
            scene
                .store
                .granted_folder(granted.id())
                .expect("folder")
                .access(),
            READ,
            "nothing was recorded"
        );

        let revision = scene.store.revision();
        scene
            .store
            .remove_granted_folder(granted.id(), revision)
            .expect("remove the read-only folder");

        assert_eq!(
            scene.store.container_grants().len(),
            1,
            "the ordinary grant stays"
        );
        assert_eq!(scene.store.container_grants()[0].grant().id(), ordinary);
    }

    #[test]
    fn a_legacy_executable_folder_requires_explicit_revocation_of_an_unowned_entry() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        let granted = scene.grant(&folder, None, RUN).expect("a runnable folder");
        let prior = scene.store.container_grants()[0].grant().id();
        scene
            .store
            .revoke_container_grant(prior)
            .expect("clear owned entry");
        let legacy = scene.store.test_record_grant(
            scene.workspace_id,
            &folder,
            crate::control::ContainerGrantAccess::ReadExecute,
        );
        let Scene {
            store,
            data,
            _directory,
            ..
        } = scene;
        drop(store);
        let mut store = ControlStore::open(&data).expect("legacy journal is readable");
        let revision = store.revision();
        let reason = refused(store.set_granted_folder_access(granted.id(), READ, revision));
        assert!(reason.contains("revoke it first"), "{reason}");
        assert_eq!(
            refused(store.remove_granted_folder(granted.id(), revision)),
            reason
        );
        assert_eq!(store.revision(), revision);
        assert_eq!(store.container_grants()[0].grant().id(), legacy);
        store
            .revoke_container_grant(legacy)
            .expect("explicit revocation");
        let revision = store.revision();
        store
            .remove_granted_folder(granted.id(), revision)
            .expect("remove after revocation");
    }

    #[test]
    fn removing_a_runnable_folder_revokes_its_grant_and_keeps_the_folder() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        fs::write(folder.join("keep.txt"), b"data").expect("file");
        let granted = scene.grant(&folder, None, RUN).expect("runnable");
        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadExecute));

        let revision = scene.store.revision();
        scene
            .store
            .remove_granted_folder(granted.id(), revision)
            .expect("remove");

        assert_eq!(access(&scene, &folder), None);
        assert!(scene.store.container_grants().is_empty());
        assert!(
            scene
                .store
                .granted_folders(scene.workspace_id)
                .next()
                .is_none()
        );
        assert!(folder.join("keep.txt").is_file());
    }

    /// A read-write grant on a granted folder replays: the journal holds the
    /// folder before the container grant, and replay accepts it.
    #[test]
    fn a_read_write_folder_grant_survives_replay() {
        let mut scene = scene();
        let folder = scene.outside("tools");
        let granted = scene.grant(&folder, None, ALL).expect("read-write");
        assert_eq!(access(&scene, &folder), Some(ContainerAccess::ReadWrite));
        let (data, workspace_id) = (scene.data.clone(), scene.workspace_id);
        let Scene {
            store, _directory, ..
        } = scene;
        drop(store);

        let mut reopened = ControlStore::open(&data).expect("replay accepts the grant");

        assert_eq!(reopened.container_grants().len(), 1);
        let revision = reopened.revision();
        reopened
            .remove_granted_folder(granted.id(), revision)
            .expect("remove through the reopened store");
        assert!(reopened.container_grants().is_empty());
        assert!(reopened.granted_folders(workspace_id).next().is_none());
        assert_eq!(
            granted_access(&folder, &container_name(workspace_id).expect("name")).expect("access"),
            None
        );
    }
}
