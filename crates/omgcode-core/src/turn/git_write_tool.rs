//! The `workspace_git_write` tool's request binding, results, and dispatch
//! (ADR-0134).
//!
//! The binding functions build the approval digest, the operator-facing
//! summary, the journal target, and the model-facing results of one Git
//! write. They run no worker and read no repository. [`dispatch`] runs the
//! two confined worker steps (prepare, then apply) around the shared approval
//! gate, and holds no settings lock while a worker runs. Nothing here grants
//! authority: the approval, or a standing `allow`, does.
//!
//! [`dispatch`]: WorkspaceToolDispatcher::dispatch_git_write

use uuid::Uuid;

use super::{
    Access, ActionOutcome, ApprovalOperation, DecisionReason, FileError, GIT_WRITE_DIGEST_DOMAIN,
    GitWorkerError, GitWorkerScope, PermissionSet, TerminalToolError, ToolArguments, ToolCall,
    ToolExecution, ToolName, WorkspaceId, WorkspaceToolDispatcher, WriteGate, WriteRequest,
    git_tool, open_control, push_field, sanitize_label, sha256_hex, shorten_label,
};
use crate::control::ControlStore;
use crate::git_worker::{apply_in_worker, prepare_in_worker};
use crate::git_write::{Applied, Expectations, GitWriteError, GitWriteRequest, MAX_BRANCH_BYTES};
use crate::run::{GitReadLease, watch_git_read};

/// The longest operator-facing summary the approval store accepts.
const MAX_GIT_WRITE_SUMMARY_BYTES: usize = 256;
/// The longest reference a result prints: `refs/heads/` and a branch name.
const MAX_REFERENCE_BYTES: usize = 11 + MAX_BRANCH_BYTES;
/// The longest object id a result prints, in hex characters.
const MAX_ID_CHARS: usize = 64;
/// The text that tells the model what to do after a result that does not say
/// whether the change happened.
const UNCERTAIN_MESSAGE: &str = "The change may or may not have been applied. Read the \
repository with workspace_git_read before any retry, and do not repeat this call until you \
have.";
/// The text of a `git_changed` refusal.
const CHANGED_MESSAGE: &str = "The repository changed after this call was prepared. Nothing \
was changed. Read the repository again with workspace_git_read, then decide what to do.";

/// The text of a `git_locked` refusal. A write stopped while it held a lock
/// cannot remove it, so the lock may outlive every Git process.
const LOCKED_MESSAGE: &str = "A Git lock file is present: the index's index.lock, or a .lock file beside a branch reference. Another Git process may hold it, or a stopped write may have left it behind. Nothing was changed. Do not retry until the operator has checked that no Git process is running and removed a lock that was left behind.";

/// The operation's fixed wire spelling.
pub(super) const fn operation_name(request: &GitWriteRequest) -> &'static str {
    match request {
        GitWriteRequest::Stage { .. } => "stage",
        GitWriteRequest::Unstage { .. } => "unstage",
        GitWriteRequest::Commit { .. } => "commit",
        GitWriteRequest::BranchCreate { .. } => "branch_create",
        GitWriteRequest::BranchDelete { .. } => "branch_delete",
    }
}

/// The journal target of a call: the operation name, and for a branch change
/// `:` and the branch name. Paths and messages are never recorded here. The
/// action journal checks the shape again.
pub(super) fn target(request: &GitWriteRequest) -> String {
    match request {
        GitWriteRequest::BranchCreate { branch, .. } | GitWriteRequest::BranchDelete { branch } => {
            format!("{}:{branch}", operation_name(request))
        }
        _ => operation_name(request).to_owned(),
    }
}

/// Bind one Git write to the session, workspace, tool, every argument, and
/// the state the write depends on, under its own domain tag. Approval review
/// recomputes the same digest from a recorded call and a fresh prepare, so an
/// approval never covers content that changed after it was reviewed.
pub(super) fn digest(
    session_id: Uuid,
    workspace_id: WorkspaceId,
    request: &GitWriteRequest,
    expectations: &Expectations,
) -> String {
    let mut bytes = Vec::new();
    push_field(&mut bytes, GIT_WRITE_DIGEST_DOMAIN);
    push_field(&mut bytes, session_id.as_bytes());
    push_field(&mut bytes, workspace_id.as_uuid().as_bytes());
    push_field(&mut bytes, ToolName::GitWrite.as_str().as_bytes());
    push_field(&mut bytes, operation_name(request).as_bytes());
    match request {
        GitWriteRequest::Stage { paths } | GitWriteRequest::Unstage { paths } => {
            push_field(
                &mut bytes,
                &u64::try_from(paths.len()).unwrap_or(u64::MAX).to_le_bytes(),
            );
            for path in paths {
                push_field(&mut bytes, path.as_bytes());
            }
        }
        GitWriteRequest::Commit { message } => push_field(&mut bytes, message.as_bytes()),
        GitWriteRequest::BranchCreate { branch, revision } => {
            push_field(&mut bytes, branch.as_bytes());
            match revision {
                Some(revision) => {
                    let mut field = vec![1];
                    field.extend_from_slice(revision.as_bytes());
                    push_field(&mut bytes, &field);
                }
                None => push_field(&mut bytes, &[0]),
            }
        }
        GitWriteRequest::BranchDelete { branch } => push_field(&mut bytes, branch.as_bytes()),
    }
    // Plain structs and enums, no maps: the encoding is the same every time.
    let expected = serde_json::to_vec(expectations).unwrap_or_default();
    push_field(&mut bytes, &expected);
    sha256_hex(&bytes)
}

/// A bounded operator-facing label: the operation, and a count and the first
/// path, the first line of the message, or the branch. It never holds
/// repository text beyond what the model itself wrote.
pub(super) fn summary(request: &GitWriteRequest) -> String {
    let text = match request {
        GitWriteRequest::Stage { paths } | GitWriteRequest::Unstage { paths } => {
            format!(
                "git {} {} path(s), first {}",
                operation_name(request),
                paths.len(),
                paths.first().map_or("", String::as_str)
            )
        }
        GitWriteRequest::Commit { message } => {
            format!("git commit: {}", message.lines().next().unwrap_or(""))
        }
        GitWriteRequest::BranchCreate { branch, .. } => format!("git create branch {branch}"),
        GitWriteRequest::BranchDelete { branch } => format!("git delete branch {branch}"),
    };
    shorten_label(sanitize_label(&text), MAX_GIT_WRITE_SUMMARY_BYTES)
}

/// The hex digits of `id`, at most [`MAX_ID_CHARS`]. The worker's reply is
/// bounded again here, so no other text reaches the model through an id.
fn hex(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_hexdigit)
        .take(MAX_ID_CHARS)
        .collect()
}

/// The text of a successful call: the label, the operation, and the ids.
fn success_text(call: &ToolCall, request: &GitWriteRequest, applied: &Applied) -> String {
    let mut text = format!(
        "Tool result [call {}; source git_write]:\nGit {} applied.\n",
        call.call_id,
        operation_name(request)
    );
    match applied {
        Applied::Index { index_tree } => {
            text.push_str("index tree: ");
            match index_tree {
                Some(tree) => text.push_str(&hex(tree)),
                None => text.push_str("none (the index has an unmerged path)"),
            }
            text.push('\n');
        }
        Applied::Commit { commit } => {
            text.push_str("commit: ");
            text.push_str(&hex(commit));
            text.push('\n');
        }
        Applied::Branch { reference, id } => {
            text.push_str("reference: ");
            text.push_str(&shorten_label(
                sanitize_label(reference),
                MAX_REFERENCE_BYTES,
            ));
            text.push_str("\ncommit: ");
            text.push_str(&hex(id));
            text.push('\n');
        }
    }
    text
}

/// The widest success text this call can produce, so the gate can check that
/// it fits before an approval is spent.
pub(super) fn widest_success(call: &ToolCall, request: &GitWriteRequest) -> String {
    let id = "0".repeat(MAX_ID_CHARS);
    [
        Applied::Index {
            index_tree: Some(id.clone()),
        },
        Applied::Commit { commit: id.clone() },
        Applied::Branch {
            reference: "r".repeat(MAX_REFERENCE_BYTES),
            id,
        },
    ]
    .iter()
    .map(|applied| success_text(call, request, applied))
    .max_by_key(String::len)
    .unwrap_or_default()
}

/// The result of an apply that finished: success, and the outcome the action
/// journal records for it.
fn applied_result(
    call: &ToolCall,
    request: &GitWriteRequest,
    applied: &Applied,
) -> (ToolExecution, ActionOutcome) {
    (
        ToolExecution::success(success_text(call, request, applied)),
        ActionOutcome::Succeeded,
    )
}

/// Whether an apply that failed with `error` certainly changed nothing: the
/// worker never started, or the engine refused. A timeout, a cancellation, a
/// protocol failure, an unconfirmed stop, and an I/O failure inside the
/// engine can all leave the change applied once the worker has started.
const fn definitely_not_applied(error: &GitWorkerError) -> bool {
    match error {
        GitWorkerError::NotStarted(_) | GitWorkerError::NoProgram | GitWorkerError::NotGranted => {
            true
        }
        GitWorkerError::Write(write) => !matches!(write, GitWriteError::Unreadable),
        GitWorkerError::Read { kind, .. } => !matches!(
            kind,
            crate::git_worker::GitWorkerErrorKind::Interrupted
                | crate::git_worker::GitWorkerErrorKind::Unreadable
        ),
        GitWorkerError::Unavailable(_)
        | GitWorkerError::TimedOut
        | GitWorkerError::Cancelled
        | GitWorkerError::Failed(_)
        | GitWorkerError::CleanupUnconfirmed => false,
    }
}

/// A recoverable result with the fixed `message` and no terminal error.
fn with_message(call: &ToolCall, code: &'static str, message: &str) -> ToolExecution {
    ToolExecution::recoverable_detail(code, call, message)
}

/// The result of an apply that failed, and the outcome to record. A failure
/// that may have left the change applied says so, and is recorded as
/// uncertain; a refusal says nothing changed. Codes only: no worker text,
/// path, or revision reaches the model.
fn apply_failure(
    call: &ToolCall,
    error: &GitWorkerError,
    revoked: bool,
    token_cancelled: bool,
) -> (ToolExecution, ActionOutcome) {
    if definitely_not_applied(error) {
        if matches!(
            error.reason(),
            GitWorkerError::Write(GitWriteError::Changed)
        ) {
            return (
                with_message(call, "git_changed", CHANGED_MESSAGE),
                ActionOutcome::Failed,
            );
        }
        if matches!(error.reason(), GitWorkerError::Write(GitWriteError::Locked)) {
            return (
                with_message(call, "git_locked", LOCKED_MESSAGE),
                ActionOutcome::Failed,
            );
        }
        return (
            git_tool::failure(call, error, token_cancelled),
            ActionOutcome::Failed,
        );
    }
    let mut stopped = git_tool::failure(call, error, token_cancelled);
    // A change that may have been applied ends the turn, as every other
    // tool's uncertain outcome does, so no later call in the same response
    // runs before the model reconciles. A cancellation keeps its own error.
    let terminal = stopped.terminal.take().or_else(|| {
        Some(TerminalToolError::Failed(FileError::Native(
            std::io::Error::other("git change outcome is uncertain"),
        )))
    });
    let code = if revoked {
        "settings_changed"
    } else {
        stopped.code.unwrap_or("git_worker_unavailable")
    };
    let mut execution = with_message(call, code, UNCERTAIN_MESSAGE);
    execution.terminal = terminal;
    (execution, ActionOutcome::Uncertain)
}

/// Why a call is denied under `permissions`, if it is: `git_disabled` when
/// the `git` state does not permit the tool, `permission_denied` when `read`
/// or the base `write` state does not (ADR-0134). The access that gates the
/// call is the `git` state.
pub(super) fn denial(permissions: PermissionSet) -> Result<Access, &'static str> {
    let access = permissions.model_git();
    if !access.permits() {
        return Err("git_disabled");
    }
    if !permissions.model_read().permits() || !permissions.write.permits() {
        return Err("permission_denied");
    }
    Ok(access)
}

/// Whether the tool is offered under `permissions`, given that the worker
/// can be started.
pub(super) fn offerable(permissions: PermissionSet, worker_offerable: bool) -> bool {
    worker_offerable && denial(permissions).is_ok()
}

impl WorkspaceToolDispatcher<'_> {
    /// Request or perform one Git write in a confined worker (ADR-0134).
    ///
    /// Each call runs the worker twice. A prepare run reads the state the
    /// operation depends on; its expectations are bound into the approval
    /// digest; an apply run refuses with `git_changed` when any of them
    /// differs. Lock order and scope:
    ///
    /// 1. Under the lock that admitted the call, a missing commit identity is
    ///    refused, and the worker scope and a lease are taken.
    /// 2. The lock is released and prepare runs under the revocation watcher.
    /// 3. The store is opened again; the settings revision must be the one
    ///    that admitted the call, and the denials and identity are checked
    ///    again.
    /// 4. The gate decides (`allow` runs, `prompt` consumes an approval), the
    ///    action journal records the start, the scope and lease are taken
    ///    again, the lock is released, and apply runs under the watcher.
    ///
    /// No settings lock is held while a worker runs. An apply that finished
    /// is reported as success even if the settings changed afterwards: the
    /// write happened.
    pub(super) fn dispatch_git_write(
        &self,
        control: ControlStore,
        call: &ToolCall,
        max_result_bytes: usize,
    ) -> ToolExecution {
        let ToolArguments::GitWrite { request } = &call.arguments else {
            return ToolExecution::recoverable("invalid_request", call);
        };
        // Refuse a commit or branch change with no identity before any
        // worker runs or any approval is asked for.
        if request.needs_identity() && control.git_identity().is_none() {
            return ToolExecution::recoverable("git_identity_missing", call);
        }
        let admitted = control.revision();
        let leased = self.capture_git_scope(&control);
        drop(control);
        let (scope, lease) = match leased {
            Ok(leased) => leased,
            Err(error) => return git_tool::failure(call, &error, self.cancel.is_cancelled()),
        };

        // Prepare with no settings lock held. A settings change while the
        // worker runs stops it.
        let (prepared, revoked) = watch_git_read(
            self.data_directory,
            admitted,
            &self.cancel.cancelled,
            |stop| prepare_in_worker(&scope, request, stop),
        );
        if matches!(prepared, Err(GitWorkerError::CleanupUnconfirmed)) {
            // The worker may still run, so settings commands keep reporting
            // this call as not stopped.
            lease.keep_until_exit();
        } else {
            drop(lease);
        }
        drop(scope);
        let prepared = match prepared {
            _ if revoked => return ToolExecution::recoverable("settings_changed", call),
            Ok(prepared) => prepared,
            Err(error) => return git_tool::failure(call, &error, self.cancel.is_cancelled()),
        };

        // Take the lock again. The settings must be those that admitted the
        // prepare, so the live preferences below are the ones it ran under.
        let mut control = match open_control(self.data_directory) {
            Ok(Some(control)) if control.revision() == admitted => control,
            _ => return ToolExecution::recoverable("settings_changed", call),
        };
        let Some(permissions) = control
            .workspace(self.workspace_id)
            .map(|workspace| workspace.permissions())
        else {
            return ToolExecution::recoverable("settings_changed", call);
        };
        if !permissions.model_tools {
            return ToolExecution::denied(
                "model_tools_disabled",
                call,
                FileError::Denied(DecisionReason::PermissionDisabled),
            );
        }
        let access = match denial(permissions) {
            Ok(access) => access,
            Err(code) => {
                return ToolExecution::denied(
                    code,
                    call,
                    FileError::Denied(DecisionReason::PermissionDisabled),
                );
            }
        };
        if request.needs_identity() && control.git_identity().is_none() {
            return ToolExecution::recoverable("git_identity_missing", call);
        }

        // The digest binds the prepared state, so an approval covers exactly
        // what the operator reviewed (ADR-0134).
        let digest = digest(
            self.session_id,
            self.workspace_id,
            request,
            &prepared.expectations,
        );
        let gate_request = WriteRequest {
            digest: digest.clone(),
            summary: summary(request),
            widest_success: widest_success(call, request),
            noun: "Git change",
            operation: ApprovalOperation::GitWrite,
        };
        let authorization =
            match self.write_gate(&mut control, call, gate_request, access, max_result_bytes) {
                WriteGate::Approved(authorization) => authorization,
                WriteGate::Respond(execution) => return execution,
            };
        let target = target(request);
        let targets = [target.as_str()];
        let action = match self.audit_start_for(call, &targets, Some(&digest), authorization) {
            Ok(action) => action,
            Err(refused) => return *refused,
        };

        // Apply with no lock held. The worker refuses with `git_changed`
        // when the repository no longer matches the expectations.
        let identity = control.git_identity();
        let leased = self.capture_git_scope(&control);
        drop(control);
        let (scope, lease) = match leased {
            Ok(leased) => leased,
            Err(error) => {
                // Nothing ran.
                let execution = git_tool::failure(call, &error, self.cancel.is_cancelled());
                return self.record_finish(action, ActionOutcome::Failed, execution);
            }
        };
        let (applied, revoked) = watch_git_read(
            self.data_directory,
            admitted,
            &self.cancel.cancelled,
            |stop| {
                apply_in_worker(
                    &scope,
                    request,
                    &prepared.expectations,
                    identity.as_ref(),
                    stop,
                )
            },
        );
        if matches!(applied, Err(GitWorkerError::CleanupUnconfirmed)) {
            lease.keep_until_exit();
        } else {
            drop(lease);
        }
        drop(scope);
        let (execution, outcome) = match &applied {
            // The write happened, whatever the settings did afterwards.
            Ok(applied) => applied_result(call, request, applied),
            Err(error) => apply_failure(call, error, revoked, self.cancel.is_cancelled()),
        };
        self.record_finish(action, outcome, execution)
    }

    /// The worker scope and a lease for one run, taken under the lock the
    /// caller holds. The program is the turn's own; none is
    /// [`GitWorkerError::NoProgram`].
    fn capture_git_scope(
        &self,
        control: &ControlStore,
    ) -> Result<(GitWorkerScope, GitReadLease), GitWorkerError> {
        let program = self.git_worker.ok_or(GitWorkerError::NoProgram)?;
        let scope = GitWorkerScope::capture(control, self.workspace_id, program)?;
        let lease = GitReadLease::acquire(control)
            .map_err(|_| GitWorkerError::Unavailable("the call cannot be registered"))?;
        Ok((scope, lease))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::git_write::{EntryState, StageExpectation};
    use crate::session::MAX_MESSAGE_BYTES;
    use crate::session::ToolOutcome;

    fn call() -> ToolCall {
        ToolCall::parse(&json!({
            "id": "gw-1",
            "type": "function",
            "function": {
                "name": "workspace_git_write",
                "arguments": "{\"operation\":\"commit\",\"message\":\"m\"}"
            }
        }))
        .expect("a Git write call")
    }

    fn workspace() -> WorkspaceId {
        WorkspaceId::from_uuid(Uuid::new_v4()).expect("a version 4 identifier")
    }

    fn commit(message: &str) -> GitWriteRequest {
        GitWriteRequest::Commit {
            message: message.to_owned(),
        }
    }

    fn expectations(head: &str) -> Expectations {
        Expectations::Commit {
            head: Some(head.to_owned()),
            branch: "refs/heads/main".to_owned(),
            index_tree: "ab".repeat(20),
        }
    }

    #[test]
    fn the_digest_binds_the_session_the_workspace_the_arguments_and_the_state() {
        let session = Uuid::new_v4();
        let scope = workspace();
        let base = commit("one");
        let state = expectations(&"01".repeat(20));
        let baseline = digest(session, scope, &base, &state);
        assert_eq!(baseline, digest(session, scope, &base.clone(), &state));
        assert_eq!(baseline.len(), 64);

        let stage = |paths: &[&str]| GitWriteRequest::Stage {
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
        };
        let staged_state = Expectations::Stage {
            paths: vec![StageExpectation {
                path: "a".to_owned(),
                new: Some(EntryState {
                    id: "cd".repeat(20),
                    mode: 0o100_644,
                }),
                index: None,
            }],
        };
        let variants = [
            digest(session, scope, &commit("two"), &state),
            digest(session, scope, &base, &expectations(&"02".repeat(20))),
            digest(Uuid::new_v4(), scope, &base, &state),
            digest(session, workspace(), &base, &state),
            digest(session, scope, &stage(&["a"]), &staged_state),
            digest(session, scope, &stage(&["a", "b"]), &staged_state),
            digest(session, scope, &stage(&["ab"]), &staged_state),
            digest(
                session,
                scope,
                &GitWriteRequest::Unstage {
                    paths: vec!["a".to_owned()],
                },
                &staged_state,
            ),
        ];
        let mut seen = vec![baseline];
        for variant in variants {
            assert!(!seen.contains(&variant), "a digest repeats");
            seen.push(variant);
        }
        let with = |revision: Option<&str>| GitWriteRequest::BranchCreate {
            branch: "b".to_owned(),
            revision: revision.map(str::to_owned),
        };
        let target_state = Expectations::BranchCreate {
            target: "ef".repeat(20),
        };
        assert_ne!(
            digest(session, scope, &with(None), &target_state),
            digest(session, scope, &with(Some("")), &target_state),
            "an absent revision is not an empty one"
        );
    }

    #[test]
    fn the_target_names_the_operation_and_only_a_branch() {
        let paths = vec!["src/a.rs".to_owned()];
        assert_eq!(
            target(&GitWriteRequest::Stage {
                paths: paths.clone()
            }),
            "stage"
        );
        assert_eq!(target(&GitWriteRequest::Unstage { paths }), "unstage");
        assert_eq!(target(&commit("secret message")), "commit");
        assert_eq!(
            target(&GitWriteRequest::BranchCreate {
                branch: "feature/x".to_owned(),
                revision: Some("secret".to_owned()),
            }),
            "branch_create:feature/x"
        );
        assert_eq!(
            target(&GitWriteRequest::BranchDelete {
                branch: "old".to_owned()
            }),
            "branch_delete:old"
        );
    }

    #[test]
    fn the_summary_is_bounded_clean_and_names_the_operation() {
        assert_eq!(
            summary(&GitWriteRequest::Stage {
                paths: vec!["a.txt".to_owned(), "b.txt".to_owned()]
            }),
            "git stage 2 path(s), first a.txt"
        );
        assert_eq!(summary(&commit("first\nsecond")), "git commit: first");
        let hostile = GitWriteRequest::Stage {
            paths: vec![format!("a\n\u{202e}{}", "p".repeat(2000))],
        };
        let text = summary(&hostile);
        assert!(text.len() <= MAX_GIT_WRITE_SUMMARY_BYTES, "{}", text.len());
        assert!(!text.chars().any(char::is_control));
        assert!(!text.contains('\u{202e}'));
    }

    #[test]
    fn a_success_names_the_operation_and_the_ids_and_fits_the_widest_text() {
        let call = call();
        let request = commit("m");
        let text = success_text(
            &call,
            &request,
            &Applied::Commit {
                commit: "AB12\nzz".to_owned(),
            },
        );
        assert_eq!(
            text,
            "Tool result [call gw-1; source git_write]:\nGit commit applied.\ncommit: AB12\n"
        );
        let branch = success_text(
            &call,
            &request,
            &Applied::Branch {
                reference: "refs/heads/x\u{202e}".to_owned(),
                id: "0f".to_owned(),
            },
        );
        assert!(
            branch.contains("reference: refs/heads/x?\ncommit: 0f\n"),
            "{branch}"
        );
        let widest = widest_success(&call, &request);
        assert!(widest.len() < MAX_MESSAGE_BYTES);
        for applied in [
            Applied::Index {
                index_tree: Some("f".repeat(100)),
            },
            Applied::Index { index_tree: None },
            Applied::Branch {
                reference: "r".repeat(1000),
                id: "f".repeat(100),
            },
        ] {
            assert!(success_text(&call, &request, &applied).len() <= widest.len());
        }
    }

    #[test]
    fn a_refusal_says_nothing_changed_and_an_unsure_failure_says_so() {
        let call = call();
        let (changed, outcome) = apply_failure(
            &call,
            &GitWorkerError::Write(GitWriteError::Changed),
            false,
            false,
        );
        assert_eq!(changed.code, Some("git_changed"));
        assert_eq!(outcome, ActionOutcome::Failed);
        assert!(
            changed.text.contains("Nothing was changed"),
            "{}",
            changed.text
        );
        assert!(changed.text.contains("workspace_git_read"));

        let (locked, outcome) = apply_failure(
            &call,
            &GitWorkerError::Write(GitWriteError::Locked),
            false,
            false,
        );
        assert_eq!(locked.code, Some("git_locked"));
        assert_eq!(outcome, ActionOutcome::Failed);
        assert!(locked.text.contains("left it behind"), "{}", locked.text);

        for error in [
            GitWorkerError::TimedOut,
            GitWorkerError::Cancelled,
            GitWorkerError::CleanupUnconfirmed,
            GitWorkerError::Failed("protocol"),
            GitWorkerError::Unavailable("no cgroup"),
            GitWorkerError::Write(GitWriteError::Unreadable),
        ] {
            let (execution, outcome) = apply_failure(&call, &error, false, false);
            assert_eq!(outcome, ActionOutcome::Uncertain, "{error:?}");
            assert_eq!(execution.outcome, ToolOutcome::Failed);
            assert!(
                matches!(execution.terminal, Some(TerminalToolError::Failed(_))),
                "an uncertain apply ends the turn: {error:?}"
            );
            assert!(execution.text.contains("may or may not"), "{error:?}");
            assert!(!execution.text.contains("protocol"));
            assert!(!execution.text.contains("no cgroup"));
        }
        let (revoked, outcome) = apply_failure(&call, &GitWorkerError::Cancelled, true, false);
        assert_eq!(revoked.code, Some("settings_changed"));
        assert_eq!(outcome, ActionOutcome::Uncertain);
        assert!(matches!(
            revoked.terminal,
            Some(TerminalToolError::Failed(_))
        ));
        assert!(changed.terminal.is_none() && locked.terminal.is_none());

        let (stopped, outcome) = apply_failure(&call, &GitWorkerError::Cancelled, false, true);
        assert_eq!(outcome, ActionOutcome::Uncertain);
        assert!(matches!(
            stopped.terminal,
            Some(TerminalToolError::Cancelled)
        ));

        // The same failures before any worker started changed nothing: the
        // turn goes on and the call is recorded as failed, under its own code.
        for (reason, code) in [
            (
                GitWorkerError::Unavailable("no cgroup"),
                "git_worker_unavailable",
            ),
            (GitWorkerError::Failed("protocol"), "git_worker_unavailable"),
            (
                GitWorkerError::Write(GitWriteError::Unreadable),
                "git_unreadable",
            ),
            (GitWorkerError::Cancelled, "cancelled"),
        ] {
            let error = GitWorkerError::NotStarted(Box::new(reason));
            let (execution, outcome) = apply_failure(&call, &error, false, false);
            assert_eq!(outcome, ActionOutcome::Failed, "{error:?}");
            assert_eq!(execution.code, Some(code), "{error:?}");
            assert!(execution.terminal.is_none(), "{error:?}");
            assert!(!execution.text.contains("may or may not"), "{error:?}");
        }
        // A turn cancelled before its worker started ends as cancelled, with
        // the call recorded as failed, not uncertain.
        let early = GitWorkerError::NotStarted(Box::new(GitWorkerError::Cancelled));
        let (stopped, outcome) = apply_failure(&call, &early, false, true);
        assert_eq!(outcome, ActionOutcome::Failed);
        assert!(matches!(
            stopped.terminal,
            Some(TerminalToolError::Cancelled)
        ));
    }

    #[test]
    fn the_denial_names_the_state_that_refuses() {
        let base = PermissionSet {
            model_tools: true,
            read: Access::Allow,
            write: Access::Allow,
            git: Access::Prompt,
            ..PermissionSet::default()
        };
        assert_eq!(denial(base), Ok(Access::Prompt));
        let allow = PermissionSet {
            git: Access::Allow,
            ..base
        };
        assert_eq!(denial(allow), Ok(Access::Allow));
        let git_off = PermissionSet {
            git: Access::Deny,
            ..base
        };
        assert_eq!(denial(git_off), Err("git_disabled"));
        let tools_off = PermissionSet {
            model_tools: false,
            ..base
        };
        assert_eq!(denial(tools_off), Err("git_disabled"));
        let no_read = PermissionSet {
            read: Access::Deny,
            ..base
        };
        assert_eq!(denial(no_read), Err("permission_denied"));
        let no_write = PermissionSet {
            write: Access::Deny,
            ..base
        };
        assert_eq!(denial(no_write), Err("permission_denied"));
        assert!(offerable(base, true));
        assert!(!offerable(base, false));
        assert!(!offerable(no_write, true));
    }

    /// A turn cancelled between prepare and the gate must not spend a
    /// matching approved record.
    #[test]
    fn a_cancelled_turn_leaves_a_matching_approval_unspent() {
        use crate::turn::{ApprovalState, CancelToken, HttpsFetcher, now_unix};

        let directory = tempfile::tempdir().expect("temporary directory");
        let data = directory.path().join("data");
        crate::test_support::private_data_root(&data);
        let root = directory.path().join("projects");
        let work = root.join("work");
        std::fs::create_dir_all(&work).expect("workspace");
        let mut control = ControlStore::open(&data).expect("store");
        control
            .set_development_root(&root, control.revision())
            .expect("root");
        let workspace_id = control
            .register_workspace(&work, control.revision())
            .expect("workspace")
            .id();
        let session_id = Uuid::new_v4();
        let call = call();
        let request = || WriteRequest {
            digest: "d".repeat(64),
            summary: "commit".to_owned(),
            widest_success: String::new(),
            noun: "Git change",
            operation: ApprovalOperation::GitWrite,
        };
        let cancel = CancelToken::default();
        let web_content = std::cell::Cell::new(false);
        let fetcher = HttpsFetcher::new();
        let dispatcher = WorkspaceToolDispatcher {
            data_directory: &data,
            session_id,
            workspace_id,
            cancel: cancel.clone(),
            approval_wait: None,
            file_text_guard: None,
            tool_text_filter: None,
            skills: &[],
            fetcher: &fetcher,
            git_worker: None,
            web_content: &web_content,
            journal: None,
        };

        // The first pass records a pending request.
        let WriteGate::Respond(pending) =
            dispatcher.write_gate(&mut control, &call, request(), Access::Prompt, 64 * 1024)
        else {
            panic!("a prompt state records a request");
        };
        assert_eq!(pending.code, Some("approval_required"));
        let id = control
            .approval_statuses(now_unix())
            .expect("approval journal")[0]
            .id;
        control
            .decide_approval(id, true, now_unix())
            .expect("approve");

        cancel.cancel();
        let WriteGate::Respond(cancelled) =
            dispatcher.write_gate(&mut control, &call, request(), Access::Prompt, 64 * 1024)
        else {
            panic!("a cancelled turn spends nothing");
        };
        assert_eq!(cancelled.code, Some("cancelled"));
        assert!(matches!(
            cancelled.terminal,
            Some(TerminalToolError::Cancelled)
        ));
        let state = control
            .approval_status(id, now_unix())
            .expect("approval journal")
            .expect("status");
        assert_eq!(state.state, ApprovalState::Approved, "left unspent");
    }
}
