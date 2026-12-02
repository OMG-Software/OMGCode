//! The `workspace_git_read` tool's request binding and results (ADR-0133).
//!
//! The functions here build the approval digest, the operator-facing summary,
//! the journal target, and the recoverable or labelled results of one Git
//! read. They run no worker and read no repository: the dispatcher does that
//! in a confined process, and nothing here grants authority.

use uuid::Uuid;

use super::{
    GIT_READ_DIGEST_DOMAIN, MAX_EDIT_SUMMARY_BYTES, MAX_MESSAGE_BYTES, MAX_READ_BYTES,
    MIN_GIT_READ_BODY_BYTES, TerminalToolError, ToolCall, ToolExecution, ToolName, WorkspaceId,
    push_field, sanitize_label, sha256_hex, shorten_label,
};
use crate::git_read::{GitReadOperation, GitReadOutput, GitReadRequest};
use crate::git_worker::{GitWorkerError, GitWorkerErrorKind};

/// The marker that ends a result whose text was cut short.
const TRUNCATED_LINE: &str = "[output truncated]";

/// The operation's fixed wire spelling.
pub(super) const fn operation_name(operation: GitReadOperation) -> &'static str {
    match operation {
        GitReadOperation::Status => "status",
        GitReadOperation::Diff => "diff",
        GitReadOperation::Log => "log",
        GitReadOperation::Show => "show",
        GitReadOperation::Branches => "branches",
    }
}

/// The journal target of a call: the operation name, and `:` and the path
/// filter when one is given. The action journal checks the shape again.
pub(super) fn target(request: &GitReadRequest) -> String {
    match &request.path {
        Some(path) => format!("{}:{path}", operation_name(request.operation)),
        None => operation_name(request.operation).to_owned(),
    }
}

/// Bind one Git read to the session, workspace, tool, and every argument,
/// under its own domain tag. Approval review recomputes the same digest from a
/// recorded call. The digest binds no repository state: a read changes
/// nothing, and the operator approves reading what the arguments name.
pub(super) fn digest(
    session_id: Uuid,
    workspace_id: WorkspaceId,
    request: &GitReadRequest,
) -> String {
    let mut bytes = Vec::new();
    push_field(&mut bytes, GIT_READ_DIGEST_DOMAIN);
    push_field(&mut bytes, session_id.as_bytes());
    push_field(&mut bytes, workspace_id.as_uuid().as_bytes());
    push_field(&mut bytes, ToolName::GitRead.as_str().as_bytes());
    push_field(&mut bytes, operation_name(request.operation).as_bytes());
    push_optional(&mut bytes, request.revision.as_deref());
    push_optional(&mut bytes, request.path.as_deref());
    push_field(&mut bytes, &[u8::from(request.staged)]);
    push_field(
        &mut bytes,
        &request.limit.map_or([0; 5], |limit| {
            let mut field = [1; 5];
            field[1..].copy_from_slice(&limit.to_le_bytes());
            field
        }),
    );
    sha256_hex(&bytes)
}

/// A field that may be absent: one marker byte, then the value.
fn push_optional(bytes: &mut Vec<u8>, value: Option<&str>) {
    match value {
        Some(value) => {
            let mut field = Vec::with_capacity(value.len().saturating_add(1));
            field.push(1);
            field.extend_from_slice(value.as_bytes());
            push_field(bytes, &field);
        }
        None => push_field(bytes, &[0]),
    }
}

/// A bounded operator-facing label that names the operation and its
/// arguments and never repository text.
pub(super) fn summary(request: &GitReadRequest) -> String {
    let mut text = format!("git {}", operation_name(request.operation));
    if let Some(revision) = &request.revision {
        text.push(' ');
        text.push_str(revision);
    }
    if request.staged {
        text.push_str(" --staged");
    }
    if let Some(path) = &request.path {
        text.push_str(" -- ");
        text.push_str(path);
    }
    if let Some(limit) = request.limit {
        text.push_str(" (limit ");
        text.push_str(&limit.to_string());
        text.push(')');
    }
    shorten_label(sanitize_label(&text), MAX_EDIT_SUMMARY_BYTES)
}

/// The label that starts every successful result message. Its source is not
/// `core_observed`, so repository text is never read as the folder provenance
/// of a granted folder.
fn label(call: &ToolCall) -> String {
    format!(
        "Tool result [call {}; source git_read; untrusted repository content]:\n",
        call.call_id
    )
}

/// The first line of a successful result's body.
fn header(operation: GitReadOperation) -> String {
    format!(
        "Git {} (repository content; untrusted):\n",
        operation_name(operation)
    )
}

/// How many bytes of repository text a result may carry so that the whole
/// message fits `max_result_bytes`, or `None` when fewer than
/// [`MIN_GIT_READ_BODY_BYTES`] fit. The limit is fixed before any approval is
/// asked of the operator.
pub(super) fn text_budget(
    call: &ToolCall,
    operation: GitReadOperation,
    max_result_bytes: usize,
) -> Option<usize> {
    let overhead = label(call)
        .len()
        .saturating_add(header(operation).len())
        .saturating_add(TRUNCATED_LINE.len())
        .saturating_add(2);
    let room = max_result_bytes
        .min(MAX_MESSAGE_BYTES)
        .saturating_sub(overhead)
        .min(MAX_READ_BYTES);
    (room >= MIN_GIT_READ_BODY_BYTES).then_some(room)
}

/// The result of a read that finished. The text is repository content and
/// untrusted, and the worker bounded it by the budget.
pub(super) fn success(
    call: &ToolCall,
    operation: GitReadOperation,
    output: GitReadOutput,
) -> ToolExecution {
    let mut text = format!("{}{}{}", label(call), header(operation), output.text);
    if output.truncated {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(TRUNCATED_LINE);
    }
    ToolExecution::success(text)
}

/// The recoverable result of a read that failed. It names a stable code only:
/// no worker message, standard error, or path reaches the model. A read
/// stopped by the turn's own cancellation ends the turn as cancelled.
pub(super) fn failure(
    call: &ToolCall,
    error: &GitWorkerError,
    token_cancelled: bool,
) -> ToolExecution {
    let error = error.reason();
    let code = match error {
        GitWorkerError::NotStarted(_) => "git_worker_unavailable",
        GitWorkerError::NoProgram
        | GitWorkerError::NotGranted
        | GitWorkerError::Unavailable(_)
        | GitWorkerError::Failed(_)
        | GitWorkerError::CleanupUnconfirmed => "git_worker_unavailable",
        GitWorkerError::TimedOut => "git_worker_timed_out",
        GitWorkerError::Cancelled => "cancelled",
        GitWorkerError::Write(error) => error.code(),
        GitWorkerError::Read { kind, .. } => match kind {
            GitWorkerErrorKind::NotRepository => "git_not_repository",
            GitWorkerErrorKind::Refused => "git_refused",
            GitWorkerErrorKind::InvalidArgument => "git_invalid_argument",
            GitWorkerErrorKind::UnknownRevision => "git_unknown_revision",
            GitWorkerErrorKind::Unreadable => "git_unreadable",
            GitWorkerErrorKind::Interrupted => "git_worker_unavailable",
        },
    };
    let mut execution = ToolExecution::recoverable(code, call);
    if matches!(error, GitWorkerError::Cancelled) && token_cancelled {
        execution.terminal = Some(TerminalToolError::Cancelled);
    }
    execution
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::session::ToolOutcome;

    fn call() -> ToolCall {
        ToolCall::parse(&json!({
            "id": "git-1",
            "type": "function",
            "function": {"name": "workspace_git_read", "arguments": "{\"operation\":\"log\"}"}
        }))
        .expect("a Git read call")
    }

    fn request(operation: GitReadOperation) -> GitReadRequest {
        GitReadRequest::new(operation)
    }

    fn workspace() -> WorkspaceId {
        WorkspaceId::from_uuid(Uuid::new_v4()).expect("a version 4 identifier")
    }

    #[test]
    fn the_digest_binds_the_session_the_workspace_and_every_argument() {
        let session = Uuid::new_v4();
        let scope = workspace();
        let base = request(GitReadOperation::Log);
        let digest_of = |request: &GitReadRequest| digest(session, scope, request);
        let baseline = digest_of(&base);
        assert_eq!(baseline, digest_of(&base.clone()), "it is deterministic");
        assert_eq!(baseline.len(), 64);

        let variants = [
            GitReadRequest {
                operation: GitReadOperation::Show,
                ..base.clone()
            },
            GitReadRequest {
                revision: Some("main".to_owned()),
                ..base.clone()
            },
            GitReadRequest {
                path: Some("main".to_owned()),
                ..base.clone()
            },
            GitReadRequest {
                staged: true,
                ..base.clone()
            },
            GitReadRequest {
                limit: Some(1),
                ..base.clone()
            },
            GitReadRequest {
                limit: Some(0),
                ..base.clone()
            },
        ];
        let mut seen = vec![baseline.clone()];
        for variant in &variants {
            let digest = digest_of(variant);
            assert!(!seen.contains(&digest), "{variant:?} repeats a digest");
            seen.push(digest);
        }
        assert_ne!(baseline, digest(Uuid::new_v4(), scope, &base));
        assert_ne!(baseline, digest(session, workspace(), &base));
    }

    #[test]
    fn a_git_digest_is_not_a_file_read_digest() {
        // Each tool has its own domain tag, so one approval never covers the
        // other even when they share an approval operation.
        let session = Uuid::new_v4();
        let scope = workspace();
        let git = digest(session, scope, &request(GitReadOperation::Status));
        let mut bytes = Vec::new();
        push_field(&mut bytes, b"omgcode-file-read-v2");
        push_field(&mut bytes, session.as_bytes());
        push_field(&mut bytes, scope.as_uuid().as_bytes());
        assert_ne!(git, sha256_hex(&bytes));
    }

    #[test]
    fn the_target_names_the_operation_and_the_path_filter() {
        assert_eq!(target(&request(GitReadOperation::Status)), "status");
        assert_eq!(
            target(&GitReadRequest {
                path: Some("src/a.rs".to_owned()),
                ..request(GitReadOperation::Diff)
            }),
            "diff:src/a.rs"
        );
        assert_eq!(
            target(&GitReadRequest {
                revision: Some("secret-branch".to_owned()),
                ..request(GitReadOperation::Log)
            }),
            "log",
            "a revision is not recorded in the target"
        );
    }

    #[test]
    fn the_summary_names_the_arguments_and_stays_bounded_and_clean() {
        let log = GitReadRequest {
            revision: Some("main".to_owned()),
            limit: Some(5),
            ..request(GitReadOperation::Log)
        };
        assert_eq!(summary(&log), "git log main (limit 5)");
        let diff = GitReadRequest {
            staged: true,
            path: Some("a/b".to_owned()),
            ..request(GitReadOperation::Diff)
        };
        assert_eq!(summary(&diff), "git diff --staged -- a/b");

        let hostile = GitReadRequest {
            revision: Some(format!("x{}\u{202e}{}", "y".repeat(400), "z".repeat(400))),
            path: Some(format!("a\n{}", "p".repeat(1000))),
            ..request(GitReadOperation::Show)
        };
        let text = summary(&hostile);
        assert!(text.len() <= MAX_EDIT_SUMMARY_BYTES, "{}", text.len());
        assert!(!text.chars().any(char::is_control));
        assert!(!text.contains('\u{202e}'));
    }

    #[test]
    fn the_text_budget_leaves_room_for_the_label_and_refuses_a_tiny_limit() {
        let call = call();
        let largest = text_budget(&call, GitReadOperation::Log, MAX_MESSAGE_BYTES)
            .expect("the default limit has room");
        assert_eq!(largest, MAX_READ_BYTES);
        let output = GitReadOutput {
            text: "x".repeat(largest),
            truncated: true,
        };
        let execution = success(&call, GitReadOperation::Log, output);
        assert!(
            execution.text.len() <= MAX_MESSAGE_BYTES,
            "{}",
            execution.text.len()
        );

        let limit = 2_000;
        let room = text_budget(&call, GitReadOperation::Log, limit).expect("room at 2000");
        let output = GitReadOutput {
            text: "x".repeat(room),
            truncated: true,
        };
        assert!(success(&call, GitReadOperation::Log, output).text.len() <= limit);

        assert_eq!(text_budget(&call, GitReadOperation::Log, 1_024), None);
    }

    #[test]
    fn a_result_starts_with_its_header_and_ends_with_the_truncation_line() {
        let call = call();
        let whole = success(
            &call,
            GitReadOperation::Status,
            GitReadOutput {
                text: "On branch main\n".to_owned(),
                truncated: false,
            },
        );
        assert_eq!(whole.outcome, ToolOutcome::Succeeded);
        assert_eq!(
            whole.text,
            "Tool result [call git-1; source git_read; untrusted repository content]:\n\
             Git status (repository content; untrusted):\n\
             On branch main\n"
        );
        let cut = success(
            &call,
            GitReadOperation::Log,
            GitReadOutput {
                text: "commit abc".to_owned(),
                truncated: true,
            },
        );
        assert!(
            cut.text.ends_with(
                "Git log (repository content; untrusted):\ncommit abc\n[output truncated]"
            )
        );
    }

    #[test]
    fn every_failure_is_a_recoverable_stable_code_without_worker_text() {
        let call = call();
        let read = |kind| GitWorkerError::Read {
            kind,
            message: "C:\\secret\\path".to_owned(),
        };
        let cases = [
            (GitWorkerError::NoProgram, "git_worker_unavailable"),
            (GitWorkerError::NotGranted, "git_worker_unavailable"),
            (
                GitWorkerError::Unavailable("no cgroup"),
                "git_worker_unavailable",
            ),
            (
                GitWorkerError::Failed("bad reply"),
                "git_worker_unavailable",
            ),
            (GitWorkerError::CleanupUnconfirmed, "git_worker_unavailable"),
            (GitWorkerError::TimedOut, "git_worker_timed_out"),
            (
                read(GitWorkerErrorKind::NotRepository),
                "git_not_repository",
            ),
            (read(GitWorkerErrorKind::Refused), "git_refused"),
            (
                read(GitWorkerErrorKind::InvalidArgument),
                "git_invalid_argument",
            ),
            (
                read(GitWorkerErrorKind::UnknownRevision),
                "git_unknown_revision",
            ),
            (read(GitWorkerErrorKind::Unreadable), "git_unreadable"),
            (
                read(GitWorkerErrorKind::Interrupted),
                "git_worker_unavailable",
            ),
        ];
        for (error, code) in cases {
            let execution = failure(&call, &error, false);
            assert_eq!(execution.code, Some(code), "{error:?}");
            assert_eq!(execution.outcome, ToolOutcome::Failed);
            assert!(execution.terminal.is_none(), "{error:?} is recoverable");
            assert!(execution.text.contains(code));
            assert!(!execution.text.contains("secret"), "{}", execution.text);
            assert!(!execution.text.contains("no cgroup"), "{}", execution.text);
        }
    }

    #[test]
    fn a_cancelled_read_ends_the_turn_only_when_the_turn_was_cancelled() {
        let call = call();
        let stopped = failure(&call, &GitWorkerError::Cancelled, true);
        assert_eq!(stopped.code, Some("cancelled"));
        assert!(matches!(
            stopped.terminal,
            Some(TerminalToolError::Cancelled)
        ));
        let stray = failure(&call, &GitWorkerError::Cancelled, false);
        assert!(stray.terminal.is_none());
    }
}
