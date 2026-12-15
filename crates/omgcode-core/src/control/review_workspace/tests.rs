//! Review workspace records against the real control journal. They need no
//! native credential store: a host is recorded by appending its record.

use super::*;
use std::fs;
use std::path::{Path, PathBuf};

use crate::control::{
    CredentialBackend, CredentialBinding, CredentialId, FILE_NAME, MAX_EVENTS, ReviewHostRecord,
};
use crate::policy::{Access, DecisionReason, Operation, PolicyRequest};
use crate::review_host::ReviewHostKind;
use crate::test_support::private_data_root;

struct Fixture {
    data: PathBuf,
    _directory: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    private_data_root(&data);
    drop(ControlStore::open(&data).expect("control store"));
    Fixture {
        data,
        _directory: directory,
    }
}

impl Fixture {
    fn store(&self) -> ControlStore {
        ControlStore::open(&self.data).expect("control store")
    }
}

fn credential() -> CredentialId {
    CredentialId::parse(&Uuid::new_v4().simple().to_string()).expect("credential id")
}

/// Record a GitHub host the way the add command does, without a native item.
fn add_host(store: &mut ControlStore, name: &str) -> Uuid {
    add_host_of(store, name, ReviewHostKind::GitHub, None)
}

/// Record a host of another endpoint; two hosts cannot share one.
fn add_host_of(
    store: &mut ControlStore,
    name: &str,
    kind: ReviewHostKind,
    base_url: Option<&str>,
) -> Uuid {
    let host = ReviewHostRecord {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        kind,
        base_url: base_url.map(str::to_owned),
        organization: None,
    };
    let id = host.id;
    let revision = store.next_revision().expect("revision");
    store
        .append(
            Action::ReviewHostAdded {
                host,
                binding: Some(CredentialBinding::new(
                    credential(),
                    CredentialBackend::WindowsDpapi,
                )),
                sign_in: None,
                credential_manager: None,
                username: None,
            },
            revision,
        )
        .expect("host recorded");
    id
}

/// Create the folder a fetch would have made and record its workspace.
fn open_review(store: &mut ControlStore, host_id: Uuid) -> WorkspaceId {
    let id = WorkspaceId::fresh();
    let folder = store.review_folder_path(id).expect("folder path");
    fs::create_dir_all(folder.join(SCRATCH_DIRECTORY)).expect("review folder");
    store
        .create_review_workspace(id, host_id)
        .expect("review workspace");
    id
}

fn session_id() -> Uuid {
    Uuid::new_v4()
}

fn host_removed(store: &ControlStore, host_id: Uuid, named: Vec<Uuid>) -> Action {
    let status = store
        .review_hosts()
        .iter()
        .find(|status| status.id() == host_id)
        .expect("host");
    Action::ReviewHostRemoved {
        host_id,
        credential_id: Some(status.binding().expect("binding").id().clone()),
        closed_reviews: named,
    }
}

fn invalid(result: Result<(), ControlError>) -> &'static str {
    match result {
        Err(ControlError::Invalid(reason)) => reason,
        other => panic!("expected an invalid record, got {other:?}"),
    }
}

/// A review is recorded without a new settings revision, survives a replay,
/// and its closing record is replayed too.
#[test]
fn a_review_is_recorded_replayed_and_closed_without_a_new_revision() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let before = store.revision();
    let id = open_review(&mut store, host_id);
    assert_eq!(store.revision(), before, "creation changes no setting");
    assert!(store.review_workspace(id).expect("recorded").is_active());
    assert_eq!(store.reviews_bound_to_review_host(host_id), [*id.as_uuid()]);
    drop(store);

    let mut store = fixture.store();
    assert!(store.require_active_review(id).is_ok(), "replayed as open");
    store
        .close_review_workspace(id, ReviewCloseReason::Removed)
        .expect("closed");
    assert_eq!(store.revision(), before, "closing changes no setting");
    drop(store);

    let store = fixture.store();
    let review = store.review_workspace(id).expect("kept after closing");
    assert_eq!(review.closed(), Some(ReviewCloseReason::Removed));
    assert!(matches!(
        store.require_active_review(id),
        Err(ControlError::ReviewClosed)
    ));
    assert!(store.reviews_bound_to_review_host(host_id).is_empty());
}

/// The scope's rules are the fixed ones, owned by the review itself, and a
/// closed review is denied everywhere the file layer asks.
#[test]
fn an_open_review_has_the_fixed_scope_and_a_closed_one_has_none() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    let session = session_id();

    let (owner, permissions) = store.scope_permissions(id).expect("open scope");
    assert_eq!(owner, id);
    assert_eq!(permissions, PermissionSet::review_workspace());
    assert!(permissions.model_tools);
    assert_eq!(permissions.read, Access::Allow);
    assert_eq!(permissions.execute, Access::Deny);
    assert_eq!(permissions.git, Access::Deny);
    assert_eq!(permissions.web_fetch, Access::Deny);
    assert_eq!(permissions.host_services, Access::Deny);
    assert_eq!(permissions.task_network, Access::Deny);

    let binding = store.bind_session(session, id).expect("binding");
    let allowed = |store: &ControlStore, operation| {
        store
            .check_file_policy(
                &binding,
                &PolicyRequest {
                    session_id: session,
                    workspace_id: id,
                    operation,
                },
            )
            .expect("policy")
            .configured_allowed()
    };
    assert!(allowed(&store, Operation::Read));
    assert!(allowed(&store, Operation::Write));
    assert!(!allowed(&store, Operation::Execute));
    let scope = store.file_scope(id).expect("file scope");
    assert_eq!(
        scope.root.live_path().expect("root"),
        store.review_folder_root().expect("root path")
    );
    assert_eq!(
        scope.workspace,
        store.review_workspace(id).unwrap().directory
    );

    store
        .close_review_workspace(id, ReviewCloseReason::Removed)
        .expect("closed");
    assert!(store.scope_permissions(id).is_none());
    assert!(matches!(
        store.bind_session(session, id),
        Err(ControlError::ReviewClosed)
    ));
    assert!(matches!(
        store.file_scope(id),
        Err(ControlError::ReviewClosed)
    ));
    // An old binding no longer admits anything.
    let decision = store
        .check_file_policy(
            &binding,
            &PolicyRequest {
                session_id: session,
                workspace_id: id,
                operation: Operation::Read,
            },
        )
        .expect("policy answers");
    assert!(!decision.configured_allowed());
    assert_ne!(decision.reason(), DecisionReason::Enabled);
}

/// A settings command that names a review finds no registration, so every one
/// refuses it as an unknown workspace.
#[test]
fn a_review_is_not_a_registered_workspace() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    assert!(store.workspace(id).is_none());
    assert!(store.registered_workspace(*id.as_uuid()).is_none());
    assert!(store.granted_folder(id).is_none());
    let revision = store.revision();
    assert!(matches!(
        store.set_permissions(id, PermissionSet::new_workspace(), revision),
        Err(ControlError::UnknownWorkspace)
    ));
    assert!(matches!(
        store.unregister_workspace(id, revision),
        Err(ControlError::UnknownWorkspace)
    ));
}

/// Writes reach `scratch/` only, for any other scope the rule is silent.
#[test]
fn writes_reach_only_scratch_and_only_in_a_review() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    let other = WorkspaceId::fresh();
    for allowed in ["scratch/notes.md", "scratch/a/b/c.txt", "scratch\\notes.md"] {
        let verdict = store.check_review_write_path(id, Path::new(allowed));
        if cfg!(windows) || !allowed.contains('\\') {
            assert!(verdict.is_ok(), "{allowed} should be allowed: {verdict:?}");
        }
    }
    for refused in [
        "",
        "scratch",
        "pr/head/a.rs",
        "pr/diff/0001.diff",
        "review.json",
        "fetched/a.rs",
        ".OMGCode/ledger",
        "Scratch/a",
        "SCRATCH/a",
        "scratchy/a",
        "scratch/../pr/head/a.rs",
        "./scratch/a",
        "../scratch/a",
        "/scratch/a",
        "other/scratch/a",
    ] {
        assert!(
            matches!(
                store.check_review_write_path(id, Path::new(refused)),
                Err(ControlError::ReviewRefused(_))
            ),
            "{refused:?} must be refused"
        );
    }
    // A scope that is not a review is not subject to the rule.
    assert!(
        store
            .check_review_write_path(other, Path::new("pr/head/a.rs"))
            .is_ok()
    );
}

/// The folder's identity is checked again at every binding.
#[test]
fn a_replaced_review_folder_is_refused() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    let folder = store.review_folder_path(id).expect("path");
    fs::remove_dir_all(&folder).expect("remove");
    assert!(matches!(
        store.bind_session(session_id(), id),
        Err(ControlError::DirectoryChanged)
    ));
    fs::create_dir_all(&folder).expect("recreate");
    assert!(
        matches!(
            store.bind_session(session_id(), id),
            Err(ControlError::DirectoryChanged)
        ),
        "a new folder at the same path has another identity"
    );
}

/// Neither a registration nor a grant may contain a review folder or lie
/// inside one.
#[test]
fn review_folders_are_refused_as_workspaces_and_grants() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    let folder = store.review_folder_path(id).expect("path");
    let root = store.review_folder_root().expect("root");
    for path in [&folder, &folder.join(SCRATCH_DIRECTORY), &root] {
        let directory = DirectoryRecord::capture(path).expect("capture");
        assert!(
            matches!(
                store.check_not_review_folder(&directory),
                Err(ControlError::ReviewRefused(_))
            ),
            "{} must be refused",
            path.display()
        );
    }
    let data = DirectoryRecord::capture(&fixture.data).expect("data");
    assert!(
        matches!(
            store.check_not_review_folder(&data),
            Err(ControlError::ReviewRefused(_))
        ),
        "a folder that contains the review folders is refused too"
    );
    let outside = tempfile::tempdir().expect("outside");
    let outside = DirectoryRecord::capture(outside.path()).expect("capture");
    assert!(store.check_not_review_folder(&outside).is_ok());
}

/// A security check that cannot find the review folder root refuses; it never passes.
#[test]
fn a_review_folder_root_that_cannot_be_found_refuses_the_directory() {
    let outside = tempfile::tempdir().expect("outside");
    let outside = DirectoryRecord::capture(outside.path()).expect("capture");
    assert!(matches!(
        refuse_review_folder_overlap(Err(ControlError::DirectoryChanged), &outside),
        Err(ControlError::DirectoryChanged)
    ));
    assert!(matches!(
        refuse_review_folder_overlap(Err(ControlError::ReviewClosed), &outside),
        Err(ControlError::ReviewClosed)
    ));
    // A root whose holder is gone too cannot be checked, so it refuses as well.
    let gone = outside_path_that_does_not_exist();
    assert!(refuse_review_folder_overlap(Ok(gone), &outside).is_err());
}

/// The first review creates the root, so it is not there before it. A directory
/// that contains the folder it will be created in would contain it too.
#[test]
fn a_root_that_does_not_exist_yet_is_refused_to_a_directory_that_will_contain_it() {
    let data = tempfile::tempdir().expect("data");
    let root = data.path().join(REVIEWS_DIRECTORY);
    assert!(!root.exists());
    let holder = data.path().parent().expect("a parent").to_path_buf();
    for contains in [data.path().to_path_buf(), holder] {
        let directory = DirectoryRecord::capture(&contains).expect("capture");
        assert!(
            matches!(
                refuse_review_folder_overlap(Ok(root.clone()), &directory),
                Err(ControlError::ReviewRefused(_))
            ),
            "{} must be refused",
            contains.display()
        );
    }
    let sibling = data.path().join("other");
    fs::create_dir(&sibling).expect("sibling");
    let outside = tempfile::tempdir().expect("outside");
    for apart in [sibling, outside.path().to_path_buf()] {
        let directory = DirectoryRecord::capture(&apart).expect("capture");
        assert!(
            refuse_review_folder_overlap(Ok(root.clone()), &directory).is_ok(),
            "{} may be registered",
            apart.display()
        );
    }
}

fn outside_path_that_does_not_exist() -> std::path::PathBuf {
    let base = tempfile::tempdir().expect("base");
    let missing = base.path().join("reviews-v1");
    // The temporary folder is deleted when `base` drops; the path then names nothing.
    drop(base);
    missing
}

/// A review's checkpoint folder record goes with its closing.
#[test]
fn closing_drops_the_checkpoint_folder_record() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    let folder = store.review_folder_path(id).expect("path");
    let checkpoints = folder.join(omgcode_platform::broker::RESERVED_STORE_NAME);
    fs::create_dir(&checkpoints).expect("checkpoint folder");
    let record = DirectoryRecord::capture(&checkpoints).expect("capture");
    store.bind_workspace_store(id, record).expect("bound");
    assert!(store.workspace_store(id).is_some());
    store
        .close_review_workspace(id, ReviewCloseReason::Removed)
        .expect("closed");
    assert!(store.workspace_store(id).is_none());
    drop(store);
    assert!(fixture.store().workspace_store(id).is_none());
}

/// A host's removal record closes exactly its open reviews, and replay refuses
/// a record that names others.
#[test]
fn a_host_removal_closes_exactly_the_hosts_open_reviews() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host = add_host(&mut store, "acme");
    let other_host = add_host_of(
        &mut store,
        "other",
        ReviewHostKind::GitHubEnterprise,
        Some("https://git.example.com"),
    );
    let first = open_review(&mut store, host);
    let second = open_review(&mut store, host);
    let elsewhere = open_review(&mut store, other_host);
    let closed_already = open_review(&mut store, host);
    store
        .close_review_workspace(closed_already, ReviewCloseReason::Removed)
        .expect("closed");

    let mut bound = store.reviews_bound_to_review_host(host);
    bound.sort_unstable();
    let mut expected = vec![*first.as_uuid(), *second.as_uuid()];
    expected.sort_unstable();
    assert_eq!(bound, expected);

    // Every wrong list is refused, with the state untouched.
    let wrong_lists = [
        Vec::new(),
        vec![*first.as_uuid()],
        vec![*first.as_uuid(), *second.as_uuid(), *elsewhere.as_uuid()],
        vec![
            *first.as_uuid(),
            *second.as_uuid(),
            *closed_already.as_uuid(),
        ],
        vec![*first.as_uuid(), *first.as_uuid()],
    ];
    for list in wrong_lists {
        let action = host_removed(&store, host, list);
        let revision = store.next_revision().expect("revision");
        assert!(
            store.append(action, revision).is_err(),
            "a removal that does not name the open reviews is refused"
        );
        assert!(store.require_active_review(first).is_ok());
    }

    let unbinding_action = host_removed(&store, host, expected.clone());
    let revision = store.next_revision().expect("revision");
    store.append(unbinding_action, revision).expect("removed");
    for id in [first, second] {
        assert_eq!(
            store.review_workspace(id).unwrap().closed(),
            Some(ReviewCloseReason::HostRemoved)
        );
        assert!(matches!(
            store.require_active_review(id),
            Err(ControlError::ReviewClosed)
        ));
    }
    assert!(store.require_active_review(elsewhere).is_ok());
    assert_eq!(
        store.review_workspace(closed_already).unwrap().closed(),
        Some(ReviewCloseReason::Removed),
        "an earlier closing keeps its reason"
    );
    drop(store);
    let store = fixture.store();
    assert!(store.require_active_review(elsewhere).is_ok());
    assert!(store.require_active_review(first).is_err());
}

/// Replay refuses each malformed review record with a reason.
#[test]
fn replay_refuses_malformed_review_records() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    let review = store.review_workspace(id).unwrap().clone();
    let snapshot = store.snapshot.clone();

    let attempt = |action: Action| {
        let mut state = snapshot.clone();
        apply(&mut state, &action)
    };
    // Duplicate identifier.
    assert!(
        invalid(attempt(Action::ReviewWorkspaceCreated {
            review: review.clone()
        }))
        .contains("review workspace")
    );
    // Unknown host.
    let mut unbound = review.clone();
    unbound.id = WorkspaceId::fresh();
    unbound.host_id = Uuid::new_v4();
    invalid(attempt(Action::ReviewWorkspaceCreated { review: unbound }));
    // Created already closed.
    let mut closed = review.clone();
    closed.id = WorkspaceId::fresh();
    closed.closed = Some(ReviewCloseReason::Removed);
    invalid(attempt(Action::ReviewWorkspaceCreated { review: closed }));
    // Unknown, then host_removed through the single-review record.
    invalid(attempt(Action::ReviewWorkspaceClosed {
        review_id: WorkspaceId::fresh(),
        reason: ReviewCloseReason::Removed,
    }));
    invalid(attempt(Action::ReviewWorkspaceClosed {
        review_id: id,
        reason: ReviewCloseReason::HostRemoved,
    }));
    // Closing twice.
    let mut state = snapshot.clone();
    apply(
        &mut state,
        &Action::ReviewWorkspaceClosed {
            review_id: id,
            reason: ReviewCloseReason::HostChanged,
        },
    )
    .expect("closed once");
    invalid(apply(
        &mut state,
        &Action::ReviewWorkspaceClosed {
            review_id: id,
            reason: ReviewCloseReason::Removed,
        },
    ));
    // The store's own API refuses the same cases before anything is written.
    assert!(matches!(
        store.close_review_workspace(id, ReviewCloseReason::HostRemoved),
        Err(ControlError::Invalid(_))
    ));
    assert!(matches!(
        store.close_review_workspace(WorkspaceId::fresh(), ReviewCloseReason::Removed),
        Err(ControlError::UnknownWorkspace)
    ));
}

/// A review needs a recorded host, and no more than the cap may be open.
#[test]
fn a_review_needs_a_host_and_the_open_cap_holds() {
    let fixture = fixture();
    let mut store = fixture.store();
    assert!(matches!(
        store.check_review_may_start(Uuid::new_v4()),
        Err(ControlError::UnknownReviewHost)
    ));
    let host_id = add_host(&mut store, "acme");
    for _ in 0..MAX_ACTIVE_REVIEWS {
        open_review(&mut store, host_id);
    }
    assert!(matches!(
        store.check_review_may_start(host_id),
        Err(ControlError::ReviewRefused(_))
    ));
    let id = WorkspaceId::fresh();
    let folder = store.review_folder_path(id).expect("path");
    fs::create_dir_all(&folder).expect("folder");
    assert!(store.create_review_workspace(id, host_id).is_err());
}

/// A closed review keeps its record, so the record cap must be tested before a
/// start fetches anything, not only when the record is written afterwards.
#[test]
fn a_start_is_refused_up_front_once_the_record_cap_is_reached() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    store
        .close_review_workspace(id, ReviewCloseReason::Removed)
        .expect("closed");
    let template = store.review_workspace(id).unwrap().clone();
    store.check_review_may_start(host_id).expect("room is left");
    while store.snapshot.review_workspaces.len() < MAX_REVIEW_RECORDS {
        let mut copy = template.clone();
        copy.id = WorkspaceId::fresh();
        store.snapshot.review_workspaces.push(copy);
    }
    assert_eq!(store.snapshot.active_review_count(), 0);
    assert!(matches!(
        store.check_review_may_start(host_id),
        Err(ControlError::LimitReached)
    ));
}

/// A review's creation and closing keep room, so a full journal still lets the
/// operator close what it opened.
#[test]
fn an_open_review_keeps_a_closing_slot_in_a_full_journal() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    // Fill the journal with harmless policy audits up to the reserve.
    let session = session_id();
    let binding = store.bind_session(session, id).expect("binding");
    let request = PolicyRequest {
        session_id: session,
        workspace_id: id,
        operation: Operation::Read,
    };
    let decision = store
        .evaluate(&binding, &request)
        .expect("an open review is audited");
    assert_eq!(decision.reason(), DecisionReason::Enabled);
    let mut guard = 0;
    let stopped = loop {
        guard += 1;
        assert!(guard <= MAX_EVENTS, "the journal must fill");
        if let Err(error) = store.evaluate(&binding, &request) {
            break error;
        }
    };
    assert!(
        matches!(stopped, ControlError::LimitReached),
        "the audits stop at the reserve, not on another refusal: {stopped:?}"
    );
    assert!(
        store.entries.len() > 100 && store.entries.len() < MAX_EVENTS,
        "appends stop before the reserved slots: {}",
        store.entries.len()
    );
    store
        .close_review_workspace(id, ReviewCloseReason::Removed)
        .expect("a full journal still closes an open review");
}

/// An audit of an open review's scope records the review as the target, so
/// the decision returns and the event replays.
#[test]
fn evaluating_a_review_scope_returns_the_decision_and_replays() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    let session = session_id();
    let binding = store.bind_session(session, id).expect("binding");

    let decision = store
        .evaluate(
            &binding,
            &PolicyRequest {
                session_id: session,
                workspace_id: id,
                operation: Operation::Read,
            },
        )
        .expect("the review is audited");

    assert_eq!(decision.reason(), DecisionReason::Enabled);
    let revision = store.revision();
    drop(store);
    let reopened = ControlStore::open(&fixture.data).expect("the audit replays");
    assert_eq!(reopened.revision(), revision);
}

/// The closing event stays inside its reserve.
#[test]
fn the_closing_record_fits_its_reserve() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host_id = add_host(&mut store, "acme");
    let id = open_review(&mut store, host_id);
    let before = fs::metadata(fixture.data.join(FILE_NAME))
        .expect("meta")
        .len();
    store
        .close_review_workspace(id, ReviewCloseReason::HostChanged)
        .expect("closed");
    let after = fs::metadata(fixture.data.join(FILE_NAME))
        .expect("meta")
        .len();
    let size = usize::try_from(after - before).expect("size");
    assert!(
        size < REVIEW_CLOSE_RESERVE_BYTES,
        "the closing event takes {size} bytes"
    );
}
