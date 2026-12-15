use super::*;
use std::fs;

use crate::control::{
    ApprovalBinding, ApprovalDeclaration, ApprovalOperation, ApprovalState, ControlError,
    ControlStore, ProviderProfileDeclaration,
};
use crate::policy::WorkspaceId;
use uuid::Uuid;

fn scene() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    WorkspaceId,
    ControlStore,
) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let data = directory.path().join("data");
    let root = directory.path().join("dev");
    let workspace = root.join("work");
    fs::create_dir_all(&workspace).expect("workspace");
    let mut store = ControlStore::open(&data).expect("store");
    store
        .set_development_root(&root, 0)
        .expect("development root");
    let workspace_id = store
        .register_workspace(&workspace, store.revision())
        .expect("workspace")
        .id();
    (directory, data, workspace_id, store)
}

const NOW: u64 = 1_000_000;
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn declaration(workspace_id: WorkspaceId, session_id: Uuid) -> ApprovalDeclaration {
    ApprovalDeclaration {
        session_id,
        workspace_id,
        operation: ApprovalOperation::Command,
        request_sha256: DIGEST.into(),
        summary: "Run the project build".into(),
        ttl_secs: 900,
    }
}

fn binding(workspace_id: WorkspaceId, session_id: Uuid) -> ApprovalBinding {
    ApprovalBinding {
        session_id,
        workspace_id,
        operation: ApprovalOperation::Command,
        request_sha256: DIGEST.into(),
    }
}

#[test]
fn an_approval_is_requested_decided_consumed_once() {
    let (_directory, _data, workspace_id, mut store) = scene();
    let session_id = Uuid::new_v4();
    let revision = store.revision();
    let approval = store
        .request_approval(&declaration(workspace_id, session_id), NOW)
        .expect("request");
    assert_eq!(approval.state, ApprovalState::Pending);
    assert_eq!(approval.created_unix, NOW);
    assert_eq!(approval.expires_unix, NOW + 900);
    assert_eq!(store.revision(), revision, "a request preserves revision");
    store
        .decide_approval(approval.id, true, NOW + 1)
        .expect("approve");
    assert_eq!(
        store
            .approval_status(approval.id, NOW + 2)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Approved
    );
    store
        .consume_approval(approval.id, &binding(workspace_id, session_id), NOW + 3)
        .expect("consume");
    assert_eq!(
        store
            .approval_status(approval.id, NOW + 4)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Consumed
    );
    assert!(matches!(
        store.consume_approval(approval.id, &binding(workspace_id, session_id), NOW + 5),
        Err(ControlError::ApprovalRefused(_))
    ));
}

#[test]
fn a_denied_or_expired_approval_cannot_be_consumed() {
    let (_directory, _data, workspace_id, mut store) = scene();
    let session_id = Uuid::new_v4();
    let denied = store
        .request_approval(&declaration(workspace_id, session_id), NOW)
        .expect("request");
    store
        .decide_approval(denied.id, false, NOW + 1)
        .expect("deny");
    assert_eq!(
        store
            .approval_status(denied.id, NOW + 2)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Denied
    );
    assert!(matches!(
        store.consume_approval(denied.id, &binding(workspace_id, session_id), NOW + 3),
        Err(ControlError::ApprovalRefused(_))
    ));

    let expired = store
        .request_approval(
            &ApprovalDeclaration {
                ttl_secs: MIN_APPROVAL_TTL_SECS,
                ..declaration(workspace_id, session_id)
            },
            NOW,
        )
        .expect("short request");
    assert_eq!(
        store
            .approval_status(expired.id, NOW + MIN_APPROVAL_TTL_SECS)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Expired
    );
    assert!(matches!(
        store.decide_approval(expired.id, true, NOW + MIN_APPROVAL_TTL_SECS),
        Err(ControlError::ApprovalRefused(_))
    ));
}

#[test]
fn expired_undecided_requests_do_not_fill_the_pending_limit() {
    let (_directory, data, workspace_id, mut store) = scene();
    let session_id = Uuid::new_v4();
    let mut short = declaration(workspace_id, session_id);
    short.ttl_secs = MIN_APPROVAL_TTL_SECS;
    for offset in 0..MAX_PENDING_APPROVALS {
        store
            .request_approval(&short, NOW + offset as u64)
            .expect("short request");
    }
    let later = NOW + MIN_APPROVAL_TTL_SECS + MAX_PENDING_APPROVALS as u64;
    let approval = store
        .request_approval(&declaration(workspace_id, session_id), later)
        .expect("a new request after every pending slot expired");
    assert_eq!(approval.state, ApprovalState::Pending);
    drop(store);
    let store = ControlStore::open(&data).expect("expired approvals replay");
    assert_eq!(
        store
            .approval_status(approval.id, later)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Pending
    );
}

#[test]
fn binding_and_settings_changes_refuse_consumption() {
    let (_directory, _data, workspace_id, mut store) = scene();
    let session_id = Uuid::new_v4();
    let approval = store
        .request_approval(&declaration(workspace_id, session_id), NOW)
        .expect("request");
    store
        .decide_approval(approval.id, true, NOW + 1)
        .expect("approve");

    let mut wrong = binding(workspace_id, session_id);
    wrong.operation = ApprovalOperation::FileWrite;
    assert!(matches!(
        store.consume_approval(approval.id, &wrong, NOW + 2),
        Err(ControlError::ApprovalRefused(_))
    ));
    let mut wrong = binding(workspace_id, session_id);
    wrong.request_sha256 = "b".repeat(64);
    assert!(matches!(
        store.consume_approval(approval.id, &wrong, NOW + 2),
        Err(ControlError::ApprovalRefused(_))
    ));

    // A settings change after approval invalidates the recorded revision.
    store
        .add_provider_profile(
            &ProviderProfileDeclaration {
                name: "work".into(),
                kind: "openai".into(),
                auth: "api_key".into(),
                endpoint: None,
            },
            store.revision(),
        )
        .expect("settings change");
    assert!(matches!(
        store.consume_approval(approval.id, &binding(workspace_id, session_id), NOW + 3),
        Err(ControlError::ApprovalRefused(_))
    ));
}

/// Approving a record requested under earlier settings is refused, as its
/// consumption is; a denial grants nothing and stays possible.
#[test]
fn approving_after_a_settings_change_is_refused() {
    let (_directory, _data, workspace_id, mut store) = scene();
    let session_id = Uuid::new_v4();
    let plain = store
        .request_approval(&declaration(workspace_id, session_id), NOW)
        .expect("request");
    let write = store
        .request_approval(
            &ApprovalDeclaration {
                operation: ApprovalOperation::FileWrite,
                ..declaration(workspace_id, session_id)
            },
            NOW,
        )
        .expect("write request");
    let denied = store
        .request_approval(&declaration(workspace_id, session_id), NOW)
        .expect("request");
    store
        .add_provider_profile(
            &ProviderProfileDeclaration {
                name: "work".into(),
                kind: "openai".into(),
                auth: "api_key".into(),
                endpoint: None,
            },
            store.revision(),
        )
        .expect("settings change");

    assert!(matches!(
        store.decide_approval(plain.id, true, NOW + 1),
        Err(ControlError::ApprovalRefused(reason)) if reason.contains("settings changed")
    ));
    assert!(matches!(
        store.approve_with_writers_stopped(write.id, NOW + 1),
        Err(ControlError::ApprovalRefused(reason)) if reason.contains("settings changed")
    ));
    store
        .decide_approval(denied.id, false, NOW + 1)
        .expect("a stale request can still be denied");
}

#[test]
fn approvals_survive_replay_and_refuse_invalid_requests() {
    let (_directory, data, workspace_id, mut store) = scene();
    let session_id = Uuid::new_v4();
    let approval = store
        .request_approval(&declaration(workspace_id, session_id), NOW)
        .expect("request");
    store
        .decide_approval(approval.id, true, NOW + 1)
        .expect("approve");
    let revision = store.revision();
    drop(store);

    let mut store = ControlStore::open(&data).expect("replay");
    assert_eq!(store.revision(), revision);
    assert_eq!(
        store
            .approval_status(approval.id, NOW + 2)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Approved
    );
    assert_eq!(
        store
            .approval_statuses(NOW + 2)
            .expect("approval journal")
            .len(),
        1
    );

    for declaration in [
        ApprovalDeclaration {
            request_sha256: "not-a-digest".into(),
            ..declaration(workspace_id, session_id)
        },
        ApprovalDeclaration {
            summary: String::new(),
            ..declaration(workspace_id, session_id)
        },
        ApprovalDeclaration {
            ttl_secs: 1,
            ..declaration(workspace_id, session_id)
        },
    ] {
        assert!(matches!(
            store.request_approval(&declaration, NOW),
            Err(ControlError::ApprovalRefused(_))
        ));
    }
    assert!(matches!(
        store.request_approval(&declaration(WorkspaceId::fresh(), session_id), NOW),
        Err(ControlError::UnknownWorkspace)
    ));
    assert!(matches!(
        store.decide_approval(Uuid::new_v4(), true, NOW),
        Err(ControlError::UnknownApproval)
    ));
}

fn file_write(workspace_id: WorkspaceId, session_id: Uuid) -> ApprovalDeclaration {
    ApprovalDeclaration {
        operation: ApprovalOperation::FileWrite,
        summary: "edit notes.txt".into(),
        ..declaration(workspace_id, session_id)
    }
}

fn file_write_binding(workspace_id: WorkspaceId, session_id: Uuid) -> ApprovalBinding {
    ApprovalBinding {
        operation: ApprovalOperation::FileWrite,
        ..binding(workspace_id, session_id)
    }
}

#[test]
fn a_file_write_approval_records_and_requires_the_writers_stopped_acknowledgement() {
    let (_directory, data, workspace_id, mut store) = scene();
    let session_id = Uuid::new_v4();
    let edit = store
        .request_approval(&file_write(workspace_id, session_id), NOW)
        .expect("request");
    assert!(!edit.writers_stopped);
    assert!(matches!(
        store.decide_approval(edit.id, true, NOW + 1),
        Err(ControlError::ApprovalRefused(_))
    ));
    assert_eq!(
        store
            .approval_status(edit.id, NOW + 1)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Pending,
        "a refused approval records nothing"
    );
    let command = store
        .request_approval(&declaration(workspace_id, session_id), NOW)
        .expect("command request");
    assert!(matches!(
        store.approve_with_writers_stopped(command.id, NOW + 1),
        Err(ControlError::ApprovalRefused(_))
    ));

    store
        .approve_with_writers_stopped(edit.id, NOW + 1)
        .expect("approve with the acknowledgement");
    let status = store
        .approval_status(edit.id, NOW + 2)
        .expect("approval journal")
        .expect("status");
    assert_eq!(status.state, ApprovalState::Approved);
    assert!(status.writers_stopped);
    drop(store);

    let mut store = ControlStore::open(&data).expect("replay");
    assert!(
        store
            .approval_status(edit.id, NOW + 2)
            .expect("approval journal")
            .expect("status")
            .writers_stopped
    );
    store
        .consume_approval(
            edit.id,
            &file_write_binding(workspace_id, session_id),
            NOW + 3,
        )
        .expect("consume");
    assert_eq!(
        store
            .approval_status(edit.id, NOW + 4)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Consumed
    );
}

/// A request in the form a settings log written before ADR-0140 holds.
fn legacy_request(
    workspace_id: WorkspaceId,
    operation: ApprovalOperation,
    revision: u64,
) -> ApprovalRequest {
    ApprovalRequest {
        id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        workspace_id,
        operation,
        request_sha256: DIGEST.into(),
        summary: "edit notes.txt".into(),
        settings_revision: revision,
        created_unix: NOW,
        expires_unix: NOW + 900,
    }
}

/// Approval events in a settings log written before ADR-0140 still replay,
/// including an approved `file_write` decision without the acknowledgement.
/// They are history only: not listed, and never decided or consumed.
#[test]
fn approval_events_in_the_settings_log_replay_as_history_only() {
    let (_directory, data, workspace_id, mut store) = scene();
    let pending = legacy_request(workspace_id, ApprovalOperation::Command, store.revision());
    let edit = legacy_request(workspace_id, ApprovalOperation::FileWrite, store.revision());
    for request in [&pending, &edit] {
        store
            .append(
                crate::control::Action::ApprovalRequested {
                    request: request.clone(),
                },
                store.revision(),
            )
            .expect("legacy request");
    }
    store
        .append(
            crate::control::Action::ApprovalDecided {
                approval_id: edit.id,
                decision: ApprovalDecision::Approved,
                writers_stopped: false,
            },
            store.revision(),
        )
        .expect("legacy decision");
    drop(store);
    let settings = fs::read_to_string(data.join("control-v1.jsonl")).expect("settings");
    assert!(
        !settings.contains("writers_stopped"),
        "an absent acknowledgement keeps the earlier record shape"
    );

    let mut store = ControlStore::open(&data).expect("the legacy events replay");
    assert!(
        store
            .approval_statuses(NOW + 1)
            .expect("approval journal")
            .is_empty()
    );
    assert!(
        store
            .approval_status(edit.id, NOW + 1)
            .expect("approval journal")
            .is_none()
    );
    assert!(matches!(
        store.decide_approval(pending.id, false, NOW + 1),
        Err(ControlError::UnknownApproval)
    ));
    assert!(matches!(
        store.consume_approval(
            edit.id,
            &file_write_binding(workspace_id, edit.session_id),
            NOW + 2
        ),
        Err(ControlError::UnknownApproval)
    ));
}

/// Approvals keep working after 256 requests, and they leave the settings log
/// unchanged (ADR-0140). Before, the 257th request was refused for good.
#[test]
fn approvals_keep_working_after_256_requests_without_growing_settings() {
    let (_directory, data, workspace_id, mut store) = scene();
    let settings = data.join("control-v1.jsonl");
    let settings_bytes = fs::metadata(&settings).expect("settings").len();
    let session_id = Uuid::new_v4();
    for index in 0..300_u64 {
        let approval = store
            .request_approval(&declaration(workspace_id, session_id), NOW + index)
            .unwrap_or_else(|error| panic!("request {index} was refused: {error}"));
        store
            .decide_approval(approval.id, false, NOW + index)
            .unwrap_or_else(|error| panic!("decision {index} was refused: {error}"));
    }
    drop(store);
    assert_eq!(
        fs::metadata(&settings).expect("settings").len(),
        settings_bytes,
        "approvals must not use settings capacity"
    );
}

/// Through the settings store, a record survives one rotation of the approval
/// journal and can still be approved and consumed (ADR-0140).
#[test]
fn an_approval_survives_one_journal_rotation() {
    let (_directory, data, workspace_id, mut store) = scene();
    store.set_approval_limits_for_test(Limits {
        max_events: 8,
        ..DEFAULT_LIMITS
    });
    let session_id = Uuid::new_v4();
    let first = store
        .request_approval(&declaration(workspace_id, session_id), NOW)
        .expect("first");
    for _ in 0..2 {
        store
            .request_approval(&declaration(workspace_id, Uuid::new_v4()), NOW)
            .expect("request");
    }
    assert!(
        data.join(format!("approvals-v1.{:020}.jsonl", 1)).exists(),
        "the third request rotated the journal"
    );
    store
        .decide_approval(first.id, true, NOW + 1)
        .expect("approve");
    store
        .consume_approval(first.id, &binding(workspace_id, session_id), NOW + 2)
        .expect("consume");
    assert_eq!(
        store
            .approval_status(first.id, NOW + 3)
            .expect("approval journal")
            .expect("status")
            .state,
        ApprovalState::Consumed
    );
}

/// Settings-log replay still refuses an acknowledgement on a denial or another
/// operation.
#[test]
fn legacy_replay_refuses_a_misplaced_writers_stopped_acknowledgement() {
    for (operation, decision) in [
        (ApprovalOperation::Command, ApprovalDecision::Approved),
        (ApprovalOperation::FileWrite, ApprovalDecision::Denied),
    ] {
        let (_directory, _data, workspace_id, mut store) = scene();
        let request = legacy_request(workspace_id, operation, store.revision());
        let approval_id = request.id;
        store
            .append(
                crate::control::Action::ApprovalRequested { request },
                store.revision(),
            )
            .expect("legacy request");
        assert!(
            store
                .append(
                    crate::control::Action::ApprovalDecided {
                        approval_id,
                        decision,
                        writers_stopped: true,
                    },
                    store.revision(),
                )
                .is_err(),
            "{operation:?} {decision:?} accepted the acknowledgement"
        );
    }
}
