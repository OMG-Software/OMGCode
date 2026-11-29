//! The file broker reaches a folder granted to a workspace (ADR-0118): each
//! operation needs the grant's tick and the workspace's own preference, and a
//! checkpointed edit keeps its `.OMGCode` folder inside the granted folder.

use std::fs;
use std::path::PathBuf;

use omgcode_core::control::{ControlStore, FolderAccess, GrantedFolder};
use omgcode_core::files::{FileBroker, FileError, FileTarget};
use omgcode_core::policy::{Access, DecisionReason, PermissionSet, SessionBinding, WorkspaceId};
#[cfg(target_os = "linux")]
use omgcode_core::replacement::RecordedArtifact;
#[cfg(target_os = "linux")]
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use uuid::Uuid;

const READ: FolderAccess = FolderAccess::new(true, false, false);
const WRITE: FolderAccess = FolderAccess::new(false, true, false);
const READ_WRITE: FolderAccess = FolderAccess::new(true, true, false);

struct Fixture {
    // The store holds a journal open, so it drops before the directory.
    control: ControlStore,
    workspace: PathBuf,
    outside: PathBuf,
    workspace_id: WorkspaceId,
    session_id: Uuid,
    _temporary: TempDir,
}

fn fixture() -> Fixture {
    let temporary = tempfile::tempdir().expect("private temporary directory");
    let data = temporary.path().join("application-data");
    let root = temporary.path().join("development-root");
    let workspace = root.join("workspace");
    let outside = temporary.path().join("reference");
    fs::create_dir_all(&workspace).expect("workspace");
    fs::create_dir_all(outside.join("docs")).expect("outside folder");
    fs::write(outside.join("note.txt"), b"reference text").expect("note");
    fs::write(outside.join("docs").join("a.md"), b"# a").expect("doc");
    fs::write(workspace.join("own.txt"), b"workspace text").expect("own file");
    let mut control = ControlStore::open(&data).expect("control store");
    let revision = control.revision();
    control
        .set_development_root(&root, revision)
        .expect("development root");
    let revision = control.revision();
    let workspace_id = control
        .register_workspace(&workspace, revision)
        .expect("workspace")
        .id();
    Fixture {
        control,
        workspace,
        outside,
        workspace_id,
        session_id: Uuid::new_v4(),
        _temporary: temporary,
    }
}

impl Fixture {
    fn grant(&mut self, access: FolderAccess) -> GrantedFolder {
        let revision = self.control.revision();
        self.control
            .add_granted_folder(self.workspace_id, &self.outside, None, access, revision)
            .expect("grant")
    }

    /// A binding made after the last settings change, which makes it current.
    fn binding(&self) -> SessionBinding {
        self.control
            .bind_session(self.session_id, self.workspace_id)
            .expect("binding")
    }

    fn target(&self, scope: WorkspaceId, path: &str) -> FileTarget {
        FileTarget {
            session_id: self.session_id,
            workspace_id: scope,
            path: PathBuf::from(path),
        }
    }
}

fn denied(result: Result<impl std::fmt::Debug, FileError>) -> DecisionReason {
    match result {
        Err(FileError::Denied(reason)) => reason,
        other => panic!("expected a denial, got {other:?}"),
    }
}

#[cfg(target_os = "linux")]
fn artifact(bytes: &[u8]) -> RecordedArtifact {
    RecordedArtifact {
        bytes: u64::try_from(bytes.len()).expect("length"),
        sha256: Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    }
}

/// A granted folder is read and listed through its own scope, and the audit
/// names that scope, not the workspace.
#[test]
fn a_folder_with_the_read_tick_is_read_and_listed() {
    let mut fixture = fixture();
    let grant = fixture.grant(READ);
    let binding = fixture.binding();
    let note = fixture.target(grant.id(), "note.txt");
    let root = fixture.target(grant.id(), "");

    let mut broker = FileBroker::new(&mut fixture.control);
    let read = broker.read(&binding, &note, 64).expect("read");
    let listing = broker.list(&binding, &root, 16).expect("list");

    assert_eq!(read.bytes, b"reference text");
    assert_eq!(read.workspace_id, grant.id());
    assert!(listing.entries.len() >= 2, "the note and the docs folder");
}

/// A tick the grant lacks is refused even though the workspace's own
/// preference allows the operation.
#[test]
fn an_operation_the_folder_does_not_allow_is_denied() {
    let mut fixture = fixture();
    let grant = fixture.grant(WRITE);
    let binding = fixture.binding();
    let note = fixture.target(grant.id(), "note.txt");
    let root = fixture.target(grant.id(), "");
    let mut broker = FileBroker::new(&mut fixture.control);

    assert_eq!(
        denied(broker.read(&binding, &note, 64)),
        DecisionReason::PermissionDisabled
    );
    assert_eq!(
        denied(broker.list(&binding, &root, 16)),
        DecisionReason::PermissionDisabled
    );
}

/// Creating a file needs the write tick, writes into the granted folder, and
/// leaves the workspace folder alone.
#[test]
fn creation_needs_the_write_tick_and_happens_in_the_folder() {
    let mut fixture = fixture();
    let read_only = fixture.grant(READ);
    let binding = fixture.binding();
    let created = fixture.target(read_only.id(), "new.txt");
    assert_eq!(
        denied(FileBroker::new(&mut fixture.control).create_file(&binding, &created, b"x")),
        DecisionReason::PermissionDisabled
    );

    let revision = fixture.control.revision();
    fixture
        .control
        .set_granted_folder_access(read_only.id(), READ_WRITE, revision)
        .expect("widen");
    let binding = fixture.binding();
    FileBroker::new(&mut fixture.control)
        .create_file(&binding, &created, b"made here")
        .expect("create in the granted folder");

    assert_eq!(
        fs::read(fixture.outside.join("new.txt")).expect("created file"),
        b"made here"
    );
    assert!(!fixture.workspace.join("new.txt").exists());
}

/// The workspace's own preference still gates the folder.
#[test]
fn the_workspace_preference_still_applies_to_a_granted_folder() {
    let mut fixture = fixture();
    let grant = fixture.grant(READ);
    let current = fixture
        .control
        .workspace(fixture.workspace_id)
        .expect("workspace")
        .permissions();
    let revision = fixture.control.revision();
    fixture
        .control
        .set_permissions(
            fixture.workspace_id,
            PermissionSet {
                read: Access::Deny,
                ..current
            },
            revision,
        )
        .expect("deny read");
    let binding = fixture.binding();
    let note = fixture.target(grant.id(), "note.txt");

    assert_eq!(
        denied(FileBroker::new(&mut fixture.control).read(&binding, &note, 64)),
        DecisionReason::PermissionDisabled
    );
}

/// A relative path cannot leave the granted folder, and a removed grant no
/// longer resolves.
#[test]
fn paths_stay_inside_the_folder_and_a_removed_grant_resolves_nothing() {
    let mut fixture = fixture();
    let grant = fixture.grant(READ);
    let binding = fixture.binding();
    let outside = fixture.target(grant.id(), "../workspace/own.txt");
    assert!(matches!(
        FileBroker::new(&mut fixture.control).read(&binding, &outside, 64),
        Err(FileError::InvalidPath(_))
    ));

    let revision = fixture.control.revision();
    fixture
        .control
        .remove_granted_folder(grant.id(), revision)
        .expect("remove");
    let binding = fixture.binding();
    let note = fixture.target(grant.id(), "note.txt");
    let result = FileBroker::new(&mut fixture.control).read(&binding, &note, 64);

    assert!(result.is_err(), "a removed grant must not read: {result:?}");
}

/// A checkpointed edit keeps its protected `.OMGCode` folder inside the
/// granted folder, as ADR-0070 does for a workspace, and none in the workspace.
/// Linux only, like the repository's other native apply tests: on Windows the
/// broker refuses a folder whose permissions name an untrusted principal, and
/// a temporary folder's inherited permissions often do.
#[cfg(target_os = "linux")]
#[test]
fn a_checkpointed_edit_keeps_its_checkpoint_folder_in_the_granted_folder() {
    let mut fixture = fixture();
    let grant = fixture.grant(READ_WRITE);
    let binding = fixture.binding();
    let note = fixture.target(grant.id(), "note.txt");

    let receipt = FileBroker::new(&mut fixture.control).apply_replacement(
        &binding,
        &note,
        &artifact(b"reference text"),
        b"edited text",
    );

    receipt.expect("checkpointed apply in the granted folder");
    assert_eq!(
        fs::read(fixture.outside.join("note.txt")).expect("edited"),
        b"edited text"
    );
    assert!(
        fixture.outside.join(".OMGCode").is_dir(),
        "the checkpoint folder lives in the granted folder"
    );
    assert!(
        !fixture.workspace.join(".OMGCode").exists(),
        "and not in the workspace"
    );
}
