//! Token bindings of workspace `gh` profiles against the real control journal.
//! Review hosts are recorded as raw events with an unused credential
//! identifier, so no native credential store is needed.

use super::*;
use std::fs;
use std::path::PathBuf;

use crate::control::{
    CredentialBackend, CredentialBinding, CredentialId, ProfileDeclaration, ReviewHostRecord,
};

struct Scene {
    store: ControlStore,
    data: PathBuf,
    root: PathBuf,
    tools: PathBuf,
    _directory: tempfile::TempDir,
}

fn scene() -> Scene {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    let root = directory.path().join("projects");
    let tools = directory.path().join("tools");
    fs::create_dir_all(&root).expect("development root");
    fs::create_dir_all(&tools).expect("toolchain folder");
    let mut store = ControlStore::open(&data).expect("store");
    store.set_development_root(&root, 0).expect("root");
    Scene {
        store,
        data,
        root,
        tools,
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

    /// A profile named `name`, assigned to `workspace`.
    fn assigned_profile(&mut self, workspace: WorkspaceId, name: &str) -> Uuid {
        let root = self.tools.join(name);
        fs::create_dir_all(&root).expect("profile root");
        let revision = self.store.revision();
        let id = self
            .store
            .add_profile(
                &ProfileDeclaration {
                    name: name.into(),
                    read_only_roots: vec![root],
                    ..ProfileDeclaration::default()
                },
                revision,
            )
            .expect("profile")
            .id();
        let revision = self.store.revision();
        self.store
            .assign_profile(workspace, name, revision)
            .expect("assign");
        id
    }

    /// Record a review host of `kind` with an unused credential identifier.
    fn host(&mut self, name: &str, kind: ReviewHostKind, base_url: Option<&str>) -> Uuid {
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
                    binding: binding(),
                },
                revision,
            )
            .expect("host");
        id
    }

    fn bind(
        &mut self,
        workspace: WorkspaceId,
        profile: &str,
        host: &str,
    ) -> Result<GhTokenBinding, ControlError> {
        let revision = self.store.revision();
        self.store.bind_gh_token(workspace, profile, host, revision)
    }

    /// Drop the store and replay the journal.
    fn reopened(self) -> Self {
        let Self {
            store,
            data,
            root,
            tools,
            _directory,
        } = self;
        drop(store);
        Self {
            store: ControlStore::open(&data).expect("replay"),
            data,
            root,
            tools,
            _directory,
        }
    }
}

fn binding() -> CredentialBinding {
    let id = CredentialId::parse(&Uuid::new_v4().simple().to_string()).expect("id");
    CredentialBinding::new(id, CredentialBackend::WindowsDpapi)
}

/// A binding is recorded, advances the revision, names the host, replaces an
/// earlier binding of the same profile, survives replay, and is removed.
#[test]
fn a_binding_is_recorded_replaced_replayed_and_removed() {
    let mut scene = scene();
    let app = scene.register("app");
    let other = scene.register("other");
    let gh = scene.assigned_profile(app, "gh");
    let work = scene.host("work", ReviewHostKind::GitHub, None);
    let revision = scene.store.revision();

    let binding = scene.bind(app, "gh", "work").expect("bind");
    assert_eq!(binding.workspace_id(), app);
    assert_eq!(binding.profile_id(), gh);
    assert_eq!(binding.host_id(), work);
    assert_eq!(scene.store.revision(), revision + 1);
    assert_eq!(
        scene.store.gh_token_host(app, gh).map(ReviewHostStatus::id),
        Some(work)
    );
    assert!(scene.store.gh_token_host(other, gh).is_none());

    let encoded = serde_json::to_value(scene.store.snapshot()).expect("snapshot JSON");
    assert_eq!(encoded["gh_token_bindings"][0]["host_id"], json(work));

    // Binding again replaces, so the profile has one binding. Only one
    // `github` host can be recorded, since its endpoint is fixed.
    scene.bind(app, "gh", "work").expect("bind again");
    assert_eq!(scene.store.gh_token_bindings().len(), 1);

    scene = scene.reopened();
    assert_eq!(
        scene.store.gh_token_host(app, gh).map(ReviewHostStatus::id),
        Some(work)
    );
    let revision = scene.store.revision();
    scene
        .store
        .unbind_gh_token(app, "gh", revision)
        .expect("unbind");
    assert_eq!(scene.store.revision(), revision + 1);
    assert!(scene.store.gh_token_host(app, gh).is_none());
    scene = scene.reopened();
    assert!(scene.store.gh_token_bindings().is_empty());
}

fn json(id: Uuid) -> serde_json::Value {
    serde_json::to_value(id).expect("id JSON")
}

/// Only a `github` host, a known workspace, profile, and host, a profile
/// assigned to the workspace, and the current revision are accepted. A
/// refusal records nothing.
#[test]
fn refused_bindings_change_nothing() {
    let mut scene = scene();
    let app = scene.register("app");
    let other = scene.register("other");
    scene.assigned_profile(app, "gh");
    scene.assigned_profile(other, "gh-2");
    scene.host("work", ReviewHostKind::GitHub, None);
    scene.host(
        "corp",
        ReviewHostKind::GitHubEnterprise,
        Some("https://github.corp.example"),
    );
    scene.host("lab", ReviewHostKind::GitLab, None);
    let revision = scene.store.revision();

    for host in ["corp", "lab"] {
        assert!(
            matches!(
                scene.bind(app, "gh", host),
                Err(ControlError::ReviewHostRefused(reason)) if reason == NOT_GITHUB
            ),
            "{host}"
        );
    }
    assert!(matches!(
        scene.bind(app, "gh-2", "work"),
        Err(ControlError::ProfileRefused(reason)) if reason == NOT_ASSIGNED
    ));
    assert!(matches!(
        scene.bind(app, "none", "work"),
        Err(ControlError::UnknownProfile)
    ));
    assert!(matches!(
        scene.bind(app, "gh", "none"),
        Err(ControlError::UnknownReviewHost)
    ));
    let unknown = WorkspaceId::from_uuid(Uuid::new_v4()).expect("workspace id");
    assert!(matches!(
        scene.bind(unknown, "gh", "work"),
        Err(ControlError::UnknownWorkspace)
    ));
    assert!(matches!(
        scene.store.bind_gh_token(app, "gh", "work", revision + 1),
        Err(ControlError::Conflict { .. })
    ));
    assert!(matches!(
        scene.store.unbind_gh_token(app, "gh", revision),
        Err(ControlError::ProfileRefused(reason)) if reason == NOT_BOUND
    ));
    assert_eq!(scene.store.revision(), revision);
    assert!(scene.store.gh_token_bindings().is_empty());
}

/// Unassigning the profile, removing it, removing the host, or unregistering
/// the workspace ends the binding, live and after replay.
#[test]
fn a_binding_ends_with_its_assignment_profile_host_or_workspace() {
    let mut scene = scene();
    let app = scene.register("app");
    let gh = scene.assigned_profile(app, "gh");
    scene.host("work", ReviewHostKind::GitHub, None);

    scene.bind(app, "gh", "work").expect("bind");
    let revision = scene.store.revision();
    scene
        .store
        .unassign_profile(app, "gh", revision)
        .expect("unassign");
    assert!(scene.store.gh_token_host(app, gh).is_none());
    scene = scene.reopened();
    assert!(scene.store.gh_token_bindings().is_empty());

    let revision = scene.store.revision();
    scene
        .store
        .assign_profile(app, "gh", revision)
        .expect("assign again");
    scene.bind(app, "gh", "work").expect("bind again");
    let revision = scene.store.revision();
    scene
        .store
        .remove_profile("gh", revision)
        .expect("remove profile");
    assert!(scene.store.gh_token_bindings().is_empty());

    let gh = scene.assigned_profile(app, "gh");
    let host = scene
        .store
        .review_host("work")
        .map(|status| (status.id(), status.binding().id().clone()))
        .expect("host");
    scene.bind(app, "gh", "work").expect("bind third");
    let revision = scene.store.next_revision().expect("revision");
    scene
        .store
        .append(
            Action::ReviewHostRemoved {
                host_id: host.0,
                credential_id: host.1,
                closed_reviews: Vec::new(),
            },
            revision,
        )
        .expect("remove host");
    assert!(scene.store.gh_token_host(app, gh).is_none());
    scene = scene.reopened();
    assert!(scene.store.gh_token_bindings().is_empty());

    scene.host("work", ReviewHostKind::GitHub, None);
    scene.bind(app, "gh", "work").expect("bind fourth");
    let revision = scene.store.revision();
    scene
        .store
        .unregister_workspace(app, revision)
        .expect("unregister");
    assert!(scene.store.gh_token_bindings().is_empty());
    scene = scene.reopened();
    assert!(scene.store.gh_token_bindings().is_empty());
}

/// Replay refuses a binding event that names a host of another kind or a
/// profile the workspace does not run, so a hand-edited journal cannot add
/// one.
#[test]
fn replay_refuses_an_invalid_binding() {
    let mut scene = scene();
    let app = scene.register("app");
    let other = scene.register("other");
    let gh = scene.assigned_profile(app, "gh");
    let lab = scene.host("lab", ReviewHostKind::GitLab, None);
    let work = scene.host("work", ReviewHostKind::GitHub, None);
    for binding in [
        GhTokenBinding {
            workspace_id: app,
            profile_id: gh,
            host_id: lab,
        },
        GhTokenBinding {
            workspace_id: other,
            profile_id: gh,
            host_id: work,
        },
    ] {
        let revision = scene.store.next_revision().expect("revision");
        assert!(
            scene
                .store
                .append(Action::GhTokenBound { binding }, revision)
                .is_err()
        );
    }
    assert!(scene.store.gh_token_bindings().is_empty());
}
