//! Workspace selections of source control accounts against the real control
//! journal (ADR-0149). Accounts are recorded as raw events with an unused
//! credential identifier, so no native credential store is needed.

use super::*;
use std::fs;
use std::path::PathBuf;

use super::super::{AuditEntry, MAX_BYTES};
use crate::control::{
    CredentialBackend, CredentialBinding, CredentialId, CredentialManagerLogin, ReviewHostRecord,
};
use crate::review_host::ReviewHostKind;

struct Scene {
    store: ControlStore,
    data: PathBuf,
    root: PathBuf,
    _directory: tempfile::TempDir,
}

fn scene() -> Scene {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    let root = directory.path().join("projects");
    fs::create_dir_all(&root).expect("development root");
    let mut store = ControlStore::open(&data).expect("store");
    store.set_development_root(&root, 0).expect("root");
    Scene {
        store,
        data,
        root,
        _directory: directory,
    }
}

impl Scene {
    fn register(&mut self, name: &str) -> WorkspaceId {
        let path = self.root.join(name);
        fs::create_dir(&path).expect("workspace directory");
        let revision = self.store.revision();
        self.store
            .register_workspace(&path, revision)
            .expect("workspace")
            .id()
    }

    /// Record a token account of `kind` with an unused credential identifier.
    fn account(&mut self, name: &str, kind: ReviewHostKind, base_url: Option<&str>) -> Uuid {
        let id = Uuid::new_v4();
        let revision = self.store.next_revision().expect("revision");
        self.store
            .append(
                Action::ReviewHostAdded {
                    host: ReviewHostRecord {
                        id,
                        name: name.to_owned(),
                        kind,
                        base_url: base_url.map(str::to_owned),
                        organization: None,
                    },
                    binding: Some(binding()),
                    sign_in: None,
                    credential_manager: None,
                    username: None,
                },
                revision,
            )
            .expect("account");
        id
    }

    /// Record a Git Credential Manager login of `kind` for `username`.
    fn login(&mut self, name: &str, kind: ReviewHostKind, username: &str) -> Uuid {
        let id = Uuid::new_v4();
        let revision = self.store.next_revision().expect("revision");
        self.store
            .append(
                Action::ReviewHostAdded {
                    host: ReviewHostRecord {
                        id,
                        name: name.to_owned(),
                        kind,
                        base_url: None,
                        organization: None,
                    },
                    binding: None,
                    sign_in: None,
                    credential_manager: Some(CredentialManagerLogin::new(username).expect("login")),
                    username: None,
                },
                revision,
            )
            .expect("login");
        id
    }

    fn select(&mut self, workspace: WorkspaceId, account: &str) -> SourceControlSelected {
        let revision = self.store.revision();
        self.store
            .select_source_control_account(workspace, account, revision)
            .expect("select")
    }

    fn selected(&self, workspace: WorkspaceId) -> Vec<Uuid> {
        self.store
            .selected_accounts(workspace)
            .into_iter()
            .map(ReviewHostStatus::id)
            .collect()
    }

    /// Drop the store and replay the journal.
    fn reopened(self) -> Self {
        let Self {
            store,
            data,
            root,
            _directory,
        } = self;
        drop(store);
        Self {
            store: ControlStore::open(&data).expect("replay"),
            data,
            root,
            _directory,
        }
    }
}

fn binding() -> CredentialBinding {
    let id = CredentialId::parse(&Uuid::new_v4().simple().to_string()).expect("id");
    CredentialBinding::new(id, CredentialBackend::WindowsDpapi)
}

/// A selection is recorded, advances the revision, keeps accounts of other
/// endpoints, replaces the account of the same endpoint, survives replay,
/// and ends.
#[test]
fn a_selection_is_recorded_replaced_replayed_and_ended() {
    let mut scene = scene();
    let app = scene.register("app");
    let other = scene.register("other");
    let work = scene.account("work", ReviewHostKind::GitHub, None);
    let personal = scene.login("personal", ReviewHostKind::GitHub, "someone");
    let lab = scene.account("lab", ReviewHostKind::GitLab, None);

    let before = scene.store.revision();
    let selected = scene.select(app, "work");
    assert!(scene.store.revision() > before);
    assert_eq!(selected.replaced, None);
    let _selected = scene.select(app, "lab");
    assert_eq!(scene.selected(app), vec![work, lab]);
    assert!(scene.selected(other).is_empty());

    // The same endpoint holds one account per workspace.
    let replaced = scene.select(app, "personal");
    assert_eq!(replaced.replaced, Some(work));
    assert_eq!(scene.selected(app), vec![lab, personal]);

    // Selecting the selected account again records nothing.
    let revision = scene.store.revision();
    assert_eq!(scene.select(app, "personal").replaced, None);
    assert_eq!(scene.store.revision(), revision);

    scene = scene.reopened();
    assert_eq!(scene.selected(app), vec![lab, personal]);

    let revision = scene.store.revision();
    scene
        .store
        .deselect_source_control_account(app, "lab", revision)
        .expect("deselect");
    assert_eq!(scene.selected(app), vec![personal]);
    scene = scene.reopened();
    assert_eq!(scene.selected(app), vec![personal]);
}

/// Two GitHub Enterprise accounts on different servers are different
/// endpoints, so a workspace may select both.
#[test]
fn accounts_of_different_servers_are_kept_together() {
    let mut scene = scene();
    let app = scene.register("app");
    let one = scene.account(
        "one",
        ReviewHostKind::GitHubEnterprise,
        Some("https://git.one.example"),
    );
    let two = scene.account(
        "two",
        ReviewHostKind::GitHubEnterprise,
        Some("https://git.two.example"),
    );
    let _selected = scene.select(app, "one");
    assert_eq!(scene.select(app, "two").replaced, None);
    assert_eq!(scene.selected(app), vec![one, two]);
}

/// An unknown workspace or account, a stale revision, and ending a
/// selection that does not exist are refused and record nothing.
#[test]
fn refused_selections_change_nothing() {
    let mut scene = scene();
    let app = scene.register("app");
    scene.account("work", ReviewHostKind::GitHub, None);
    let unknown = WorkspaceId::from_uuid(Uuid::new_v4()).expect("workspace");
    let revision = scene.store.revision();
    assert!(matches!(
        scene
            .store
            .select_source_control_account(unknown, "work", revision),
        Err(ControlError::UnknownWorkspace)
    ));
    assert!(matches!(
        scene
            .store
            .select_source_control_account(app, "missing", revision),
        Err(ControlError::UnknownReviewHost)
    ));
    assert!(
        scene
            .store
            .select_source_control_account(app, "work", revision + 1)
            .is_err()
    );
    assert!(matches!(
        scene
            .store
            .deselect_source_control_account(app, "work", revision),
        Err(ControlError::ReviewHostRefused(_))
    ));
    assert_eq!(scene.store.revision(), revision);
    assert!(scene.store.source_control_selections().is_empty());
}

/// Removing the account or unregistering the workspace ends the selection,
/// live and after replay.
#[test]
fn a_selection_ends_with_its_account_or_workspace() {
    let mut scene = scene();
    let app = scene.register("app");
    let work = scene.account("work", ReviewHostKind::GitHub, None);
    let _selected = scene.select(app, "work");
    let credential = scene
        .store
        .review_host("work")
        .and_then(|status| status.binding().map(|binding| binding.id().clone()))
        .expect("credential");
    let revision = scene.store.next_revision().expect("revision");
    scene
        .store
        .append(
            Action::ReviewHostRemoved {
                host_id: work,
                credential_id: Some(credential),
                closed_reviews: Vec::new(),
            },
            revision,
        )
        .expect("remove account");
    assert!(scene.store.source_control_selections().is_empty());
    scene = scene.reopened();
    assert!(scene.store.source_control_selections().is_empty());

    scene.login("work", ReviewHostKind::GitHub, "someone");
    let _selected = scene.select(app, "work");
    let revision = scene.store.revision();
    scene
        .store
        .unregister_workspace(app, revision)
        .expect("unregister");
    assert!(scene.store.source_control_selections().is_empty());
    scene = scene.reopened();
    assert!(scene.store.source_control_selections().is_empty());
}

/// The largest deselect event fits the reserve each selection keeps free.
#[test]
fn the_largest_deselect_event_fits_its_reserve() {
    let entry = AuditEntry {
        schema_version: u32::MAX,
        store_id: Uuid::new_v4(),
        event_id: Uuid::new_v4(),
        sequence: u64::MAX,
        timestamp: "2026-11-18T19:15:40.641064900+14:00".into(),
        revision: u64::MAX,
        action: Action::SourceControlAccountDeselected {
            workspace_id: WorkspaceId::from_uuid(Uuid::new_v4()).expect("workspace id"),
            host_id: Uuid::new_v4(),
        },
    };
    let encoded = serde_json::to_vec(&entry).expect("event JSON");
    assert!(
        encoded.len() < DESELECT_RESERVE_BYTES,
        "{} bytes",
        encoded.len()
    );
}

/// A journal filled to the reserve still ends a selection.
#[test]
fn a_full_journal_still_ends_a_selection() {
    let mut scene = scene();
    let app = scene.register("app");
    scene.account("work", ReviewHostKind::GitHub, None);
    let _selected = scene.select(app, "work");
    let (_, reserved) = super::super::review_host::removal_reserve(&scene.store.snapshot());
    scene.store.bytes = MAX_BYTES - DESELECT_RESERVE_BYTES - reserved + 64;
    let revision = scene.store.revision();
    scene
        .store
        .deselect_source_control_account(app, "work", revision)
        .expect("deselect");
    assert!(scene.store.source_control_selections().is_empty());
}

/// A journal written with ADR-0147 `gh` bindings still opens, and the
/// bindings select nothing.
#[test]
fn an_older_gh_binding_replays_and_selects_nothing() {
    let mut scene = scene();
    let app = scene.register("app");
    let work = scene.account("work", ReviewHostKind::GitHub, None);
    let revision = scene.store.next_revision().expect("revision");
    scene
        .store
        .append(
            Action::GhTokenBound {
                binding: LegacyGhTokenBinding {
                    workspace_id: app,
                    profile_id: Uuid::new_v4(),
                    host_id: work,
                },
            },
            revision,
        )
        .expect("legacy binding");
    scene = scene.reopened();
    assert!(scene.store.source_control_selections().is_empty());
}

/// A turn refreshes a selected account's sign-in only while the workspace
/// can run a credentialed command, so a workspace with `execute` or
/// `task_network` disabled does not contact the host for it (ADR-0148).
#[test]
fn a_selected_account_is_refreshed_only_while_the_workspace_can_use_it() {
    use crate::control::review_host::workspace_can_load;
    use crate::policy::Access;

    let mut scene = scene();
    let app = scene.register("app");
    scene.account("work", ReviewHostKind::GitHub, None);
    let _selected = scene.select(app, "work");
    let mut permissions = scene.store.workspace(app).expect("workspace").permissions();
    permissions.execute = Access::Allow;
    permissions.read = Access::Allow;
    permissions.write = Access::Allow;
    permissions.task_network = Access::Prompt;
    let revision = scene.store.revision();
    scene
        .store
        .set_permissions(app, permissions, revision)
        .expect("enable");
    let loads = |scene: &Scene| {
        let host = scene.store.review_host("work").expect("host");
        workspace_can_load(&scene.store, app, host)
    };
    assert!(loads(&scene));

    for disable in [
        |permissions: &mut crate::policy::PermissionSet| permissions.execute = Access::Deny,
        |permissions: &mut crate::policy::PermissionSet| permissions.task_network = Access::Deny,
    ] {
        let mut narrowed = permissions;
        disable(&mut narrowed);
        let revision = scene.store.revision();
        scene
            .store
            .set_permissions(app, narrowed, revision)
            .expect("narrow");
        assert!(!loads(&scene));
        let revision = scene.store.revision();
        scene
            .store
            .set_permissions(app, permissions, revision)
            .expect("restore");
        assert!(loads(&scene));
    }
}
