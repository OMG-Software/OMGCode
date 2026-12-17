//! Read-only view of the request a decided approval was bound to.
//!
//! [`review_approval`](super::review_approval) rebuilds a pending approval's
//! digest from the live workspace, so it cannot describe an approval whose
//! file has since been changed by the very request that approval let run.
//! This module instead follows the link core already wrote: the model action
//! journal records, for every call that asked for, was denied, outlived, or
//! consumed an approval, the approval identifier, the session, the call
//! identifier, and the request digest. The session journal records that
//! call's exact arguments. Nothing live is read, nothing is recomputed, and
//! nothing is granted: the result is for display only, and no review token is
//! issued for it.

use std::collections::HashSet;

use crate::action_journal::{ActionJournal, ActionJournalError};
use crate::control::{ApprovalOperation, ApprovalStatus};
use crate::git_write::GitWriteRequest;
use crate::web_fetch::FetchUrl;

use super::super::{
    ReadRequest, ToolArguments, ToolCall, ToolName, artifact, command_run_request, git_write_tool,
    memory_tool, normalized_path,
};
use super::{
    EDIT_LABELS, FILE_WRITE_TOOLS, ReviewCandidate, ReviewError, ReviewField, ReviewedRequest,
    command_fields, create_directory_fields, create_fields, display_safe, display_safe_line,
    git_read_fields, lines_field, parse_candidate, read_fields, single, with_folder,
};

/// One recorded model tool request offered to [`review_recorded_approval`],
/// usually copied from the approval's session journal.
///
/// Every field is untrusted model data. Offering a candidate grants nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordedCandidate<'a> {
    /// The provider call identifier the journal recorded.
    pub call_id: &'a str,
    /// The requested tool name.
    pub tool: &'a str,
    /// The exact arguments JSON string that was recorded.
    pub arguments: &'a str,
}

/// What core found for a decided approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecordedReview {
    /// The one request the action journal ties to the approval. Its fields
    /// hold only values taken from the recorded arguments.
    Recorded(ReviewedRequest),
    /// The action journal ties the approval to calls whose recorded requests
    /// differ, for example because a model reused a call identifier in
    /// another turn. Nothing is shown rather than a guess.
    Ambiguous,
    /// No retained action record names the approval with its own session,
    /// workspace, and digest, or the session journal holds none of its calls,
    /// or the operation has no reviewable tool. A turn cancelled while it
    /// waited records no call that names the approval, so an approval decided
    /// after that is not found.
    NotFound,
}

/// Describe the request a decided approval was bound to, from the records.
///
/// 1. The operation's tools are those of [`review_approval`](super::review_approval),
///    except that a Git write needs no worker: nothing is prepared. A Git
///    push has none and gives [`RecordedReview::NotFound`].
/// 2. The action journal's calls for `approval.id` are kept only when they
///    name the approval's own session and workspace, and, when the record
///    holds a request digest (a call that consumed the approval does; a
///    refusal does not), the approval's own digest.
/// 3. `candidates` whose call identifier is one of those calls and whose tool
///    belongs to the operation are parsed by the dispatcher's strict parser.
///    One that fails to parse is skipped: the dispatcher would have refused
///    it before asking.
/// 4. One distinct request (by tool, parsed arguments, and granted folder) is
///    [`RecordedReview::Recorded`]; several are [`RecordedReview::Ambiguous`];
///    none is `NotFound`.
///
/// The fields are those the pending review shows, less every value that
/// review read from the live workspace or settings: a file's size and
/// digests, the web host allowlist, a command's network and source control
/// accounts, and what a Git write's preparation found.
///
/// # Not validated
///
/// Whether `approval` is still pending. The caller uses this for decided
/// approvals only, and shows the state separately.
///
/// # Errors
///
/// [`ReviewError::Busy`] when a writer's lock blocks the action journal read,
/// and [`ReviewError::Journal`] when the journal cannot be read or fails
/// validation. Nothing is retried beyond the journal's own single retry.
pub fn review_recorded_approval(
    data_directory: &std::path::Path,
    approval: &ApprovalStatus,
    candidates: &[RecordedCandidate<'_>],
) -> Result<RecordedReview, ReviewError> {
    let tools: &[ToolName] = match approval.operation {
        ApprovalOperation::Command => &[ToolName::Command],
        ApprovalOperation::FileWrite => &FILE_WRITE_TOOLS,
        ApprovalOperation::FileRead => &[
            ToolName::ReadFile,
            ToolName::ListDirectory,
            ToolName::GitRead,
        ],
        ApprovalOperation::Network => &[ToolName::WebFetch],
        ApprovalOperation::GitWrite => &[ToolName::GitWrite],
        ApprovalOperation::GitPush => return Ok(RecordedReview::NotFound),
        ApprovalOperation::Memory => &[ToolName::MemoryPropose],
    };
    let calls =
        ActionJournal::approval_calls(data_directory, approval.id).map_err(
            |error| match error {
                ActionJournalError::Busy => ReviewError::Busy,
                ActionJournalError::Corrupt(_) => ReviewError::Journal("corrupt"),
                _ => ReviewError::Journal("read_failed"),
            },
        )?;
    let linked: HashSet<&str> = calls
        .iter()
        .filter(|call| {
            call.session_id == approval.session_id
                && call.workspace_id == approval.workspace_id
                && call
                    .request_sha256
                    .as_deref()
                    .is_none_or(|digest| digest == approval.request_sha256)
        })
        .map(|call| call.call_id.as_str())
        .collect();
    if linked.is_empty() {
        return Ok(RecordedReview::NotFound);
    }
    let mut found: Option<ToolCall> = None;
    for candidate in candidates {
        if !linked.contains(candidate.call_id) {
            continue;
        }
        let Some(tool) = tools
            .iter()
            .copied()
            .find(|tool| tool.as_str() == candidate.tool)
        else {
            continue;
        };
        let reviewed = ReviewCandidate {
            tool: candidate.tool,
            arguments: candidate.arguments,
        };
        let Some(call) = parse_candidate(&reviewed, tool) else {
            continue;
        };
        match &found {
            None => found = Some(call),
            Some(first) if same_request(first, &call) => {}
            Some(_) => return Ok(RecordedReview::Ambiguous),
        }
    }
    let Some(call) = found else {
        return Ok(RecordedReview::NotFound);
    };
    Ok(
        recorded_fields(approval, &call).map_or(RecordedReview::NotFound, |fields| {
            RecordedReview::Recorded(ReviewedRequest {
                tool: call.name.as_str().to_owned(),
                fields,
                allow_host: None,
            })
        }),
    )
}

/// Whether two parsed calls make the same request. The call identifier and
/// the argument spelling do not matter.
fn same_request(first: &ToolCall, second: &ToolCall) -> bool {
    first.name == second.name
        && first.arguments == second.arguments
        && first.folder == second.folder
}

/// The display fields of a recorded call, from its parsed arguments only.
/// `None` for a call the dispatcher would have refused before asking.
fn recorded_fields(approval: &ApprovalStatus, call: &ToolCall) -> Option<Vec<ReviewField>> {
    let fields = match &call.arguments {
        ToolArguments::Command {
            profile,
            program,
            arguments,
            cwd,
        } => {
            // The accounts, and with them the network, came from the
            // settings when the call was made; they are not shown.
            let request = command_run_request(
                approval.workspace_id,
                profile,
                program,
                arguments,
                cwd.as_ref(),
                Vec::new(),
            );
            command_fields(&request)
                .into_iter()
                .filter(|field| field.label != "Network")
                .collect()
        }
        ToolArguments::ReadFile { .. } | ToolArguments::ListDirectory { .. } => {
            read_fields(&ReadRequest::of(call)?)
        }
        ToolArguments::GitRead { request } => git_read_fields(request),
        ToolArguments::WebFetch {
            url,
            offset,
            max_bytes,
        } => {
            let url = FetchUrl::parse(url).ok()?;
            vec![
                single("URL", display_safe_line(url.as_str())),
                single("Host", display_safe_line(url.host())),
                single("Offset", offset.to_string()),
                single("Maximum bytes", max_bytes.to_string()),
            ]
        }
        ToolArguments::GitWrite { request } => git_write_request_fields(request),
        ToolArguments::EditFile {
            path,
            old_text,
            new_text,
            ..
        } => vec![
            single("File", display_safe_line(&normalized_path(path))),
            multiline("Old text", old_text),
            multiline("New text", new_text),
        ],
        ToolArguments::MultiEditFile { path, edits, .. } => {
            let mut fields = vec![
                single("File", display_safe_line(&normalized_path(path))),
                single("Edits", edits.len().to_string()),
            ];
            for (edit, (old_label, new_label)) in edits.iter().zip(EDIT_LABELS) {
                fields.push(multiline(old_label, &edit.old_text));
                fields.push(multiline(new_label, &edit.new_text));
            }
            fields
        }
        // Unlike an edit's or delete's, a create's size and SHA-256 are of the
        // content its recorded arguments name, not of a file read live, so they
        // match what the pending review showed and stay (ADR-0167).
        ToolArguments::CreateFile { path, content, .. } => create_fields(
            &normalized_path(path),
            content,
            &artifact(content.as_bytes())?,
        ),
        ToolArguments::CreateDirectory { path } => create_directory_fields(&normalized_path(path)),
        ToolArguments::RenameFile { from, to } => vec![
            single("From", display_safe_line(&normalized_path(from))),
            single("To", display_safe_line(&normalized_path(to))),
        ],
        ToolArguments::DeleteFile { path } => {
            vec![single("File", display_safe_line(&normalized_path(path)))]
        }
        // The scope and the text the store would save, from the arguments
        // alone; the pending review's workspace folder came from the settings
        // and is not shown (ADR-0168).
        ToolArguments::MemoryPropose { text, scope } => {
            let text = memory_tool::checked(text).ok()?;
            let reach = match scope {
                memory_tool::ProposedScope::Global => "Global",
                memory_tool::ProposedScope::Workspace => "This workspace only",
            };
            vec![
                single("Scope", reach.to_owned()),
                multiline("Memory text", &text),
                single("Source", "Proposed by the model".to_owned()),
            ]
        }
        ToolArguments::ReviewFetch { .. } | ToolArguments::ReviewDraft { .. } => return None,
    };
    Some(with_folder(call, fields))
}

/// A Git write's fields from its arguments alone: the operation, and the
/// paths, message, or branch the call named. The parent, the resolved target,
/// and each path's change came from the preparation and are not shown.
fn git_write_request_fields(request: &GitWriteRequest) -> Vec<ReviewField> {
    let mut fields = vec![single(
        "Operation",
        git_write_tool::operation_name(request).to_owned(),
    )];
    match request {
        GitWriteRequest::Stage { paths } | GitWriteRequest::Unstage { paths } => {
            let lines: Vec<String> = paths.iter().map(|path| display_safe_line(path)).collect();
            fields.push(lines_field("Paths", &lines));
        }
        GitWriteRequest::Commit { message } => fields.push(multiline("Message", message)),
        GitWriteRequest::BranchCreate { branch, revision } => {
            fields.push(single("Branch", display_safe_line(branch)));
            fields.push(single(
                "Revision",
                revision
                    .as_deref()
                    .map_or_else(|| "HEAD".to_owned(), display_safe_line),
            ));
        }
        GitWriteRequest::BranchDelete { branch } => {
            fields.push(single("Branch", display_safe_line(branch)));
        }
    }
    fields
}

fn multiline(label: &'static str, text: &str) -> ReviewField {
    ReviewField {
        label,
        value: display_safe(text),
        multiline: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action_journal::{
        ActionTool, Authorization, RefusalReason, RefusedAction, StartedAction,
    };
    use crate::control::ApprovalState;
    use crate::policy::WorkspaceId;
    use uuid::Uuid;

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const OTHER_DIGEST: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    const EDIT: &str = "workspace_edit_file";

    fn approval() -> ApprovalStatus {
        ApprovalStatus {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            workspace_id: WorkspaceId::from_uuid(Uuid::new_v4()).expect("workspace"),
            operation: ApprovalOperation::FileWrite,
            request_sha256: DIGEST.to_owned(),
            summary: "edit".to_owned(),
            settings_revision: 1,
            created_unix: 1,
            expires_unix: 2,
            state: ApprovalState::Denied,
            writers_stopped: false,
        }
    }

    /// Record that `call_id` in `session` was denied `approval`.
    fn deny(directory: &std::path::Path, approval: &ApprovalStatus, session: Uuid, call_id: &str) {
        let mut journal = ActionJournal::open(directory).expect("journal");
        journal
            .record_refused(&RefusedAction {
                session_id: session,
                workspace_id: approval.workspace_id,
                call_id,
                tool: ActionTool::EditFile,
                targets: &["a.txt"],
                request_sha256: None,
                reason: RefusalReason::ApprovalDenied {
                    approval_id: approval.id,
                },
                after_web_content: false,
            })
            .expect("refusal");
    }

    /// Record that `call_id` consumed `approval` with request digest `digest`.
    fn consume(
        directory: &std::path::Path,
        approval: &ApprovalStatus,
        call_id: &str,
        digest: &str,
    ) {
        let mut journal = ActionJournal::open(directory).expect("journal");
        journal
            .record_started(&StartedAction {
                session_id: approval.session_id,
                workspace_id: approval.workspace_id,
                call_id,
                tool: ActionTool::EditFile,
                targets: &["a.txt"],
                request_sha256: Some(digest),
                authorization: Authorization::Approval {
                    approval_id: approval.id,
                    settings_revision: 1,
                },
                after_web_content: false,
            })
            .expect("start");
    }

    fn edit<'a>(call_id: &'a str, arguments: &'a str) -> RecordedCandidate<'a> {
        RecordedCandidate {
            call_id,
            tool: EDIT,
            arguments,
        }
    }

    const EDIT_A: &str = r#"{"path":"a.txt","old_text":"bc","new_text":"b"}"#;
    const EDIT_A_SPACED: &str = r#"{"path": "a.txt", "new_text": "b", "old_text": "bc"}"#;
    const EDIT_B: &str = r#"{"path":"a.txt","old_text":"bc","new_text":"x"}"#;

    fn labels(review: &RecordedReview) -> Vec<&'static str> {
        match review {
            RecordedReview::Recorded(reviewed) => {
                reviewed.fields.iter().map(|field| field.label).collect()
            }
            other => panic!("not recorded: {other:?}"),
        }
    }

    #[test]
    fn the_linked_call_is_shown_from_its_arguments_alone() {
        let directory = tempfile::tempdir().expect("directory");
        let approval = approval();
        deny(directory.path(), &approval, approval.session_id, "call_1");
        let candidates = [
            edit("call_0", EDIT_B),
            edit("call_1", EDIT_A),
            RecordedCandidate {
                call_id: "call_1",
                tool: "workspace_read_file",
                arguments: r#"{"path":"a.txt"}"#,
            },
        ];
        let review =
            review_recorded_approval(directory.path(), &approval, &candidates).expect("review");
        assert_eq!(labels(&review), ["File", "Old text", "New text"]);
        let RecordedReview::Recorded(reviewed) = review else {
            unreachable!("checked above");
        };
        assert_eq!(reviewed.tool, EDIT);
        assert_eq!(reviewed.fields[2].value, "b");
        assert!(reviewed.allow_host.is_none());
    }

    #[test]
    fn spellings_of_one_request_are_one_request_and_different_requests_are_ambiguous() {
        let directory = tempfile::tempdir().expect("directory");
        let approval = approval();
        deny(directory.path(), &approval, approval.session_id, "call_1");
        consume(directory.path(), &approval, "call_2", DIGEST);
        let same = [edit("call_1", EDIT_A), edit("call_2", EDIT_A_SPACED)];
        assert!(matches!(
            review_recorded_approval(directory.path(), &approval, &same).expect("review"),
            RecordedReview::Recorded(_)
        ));
        // A model that reused `call_1` in another turn for another edit.
        let reused = [edit("call_1", EDIT_A), edit("call_1", EDIT_B)];
        assert_eq!(
            review_recorded_approval(directory.path(), &approval, &reused).expect("review"),
            RecordedReview::Ambiguous
        );
    }

    #[test]
    fn a_record_for_another_session_or_digest_or_an_absent_journal_links_nothing() {
        let directory = tempfile::tempdir().expect("directory");
        let approval = approval();
        let candidates = [edit("call_1", EDIT_A)];
        assert_eq!(
            review_recorded_approval(directory.path(), &approval, &candidates).expect("empty"),
            RecordedReview::NotFound
        );
        deny(directory.path(), &approval, Uuid::new_v4(), "call_1");
        consume(directory.path(), &approval, "call_1", OTHER_DIGEST);
        assert_eq!(
            review_recorded_approval(directory.path(), &approval, &candidates).expect("review"),
            RecordedReview::NotFound
        );
    }

    #[test]
    fn a_call_the_dispatcher_would_refuse_and_a_git_push_show_nothing() {
        let directory = tempfile::tempdir().expect("directory");
        let mut approval = approval();
        deny(directory.path(), &approval, approval.session_id, "call_1");
        let malformed = [edit("call_1", r#"{"path":"a.txt"}"#)];
        assert_eq!(
            review_recorded_approval(directory.path(), &approval, &malformed).expect("review"),
            RecordedReview::NotFound
        );
        approval.operation = ApprovalOperation::GitPush;
        let candidates = [edit("call_1", EDIT_A)];
        assert_eq!(
            review_recorded_approval(directory.path(), &approval, &candidates).expect("review"),
            RecordedReview::NotFound
        );
    }

    #[test]
    fn a_memory_proposal_shows_its_scope_and_saved_text_without_the_workspace_folder() {
        let directory = tempfile::tempdir().expect("directory");
        let mut approval = approval();
        approval.operation = ApprovalOperation::Memory;
        deny(directory.path(), &approval, approval.session_id, "call_1");
        let arguments = r#"{"text":"  Prefer metric units.  ","scope":"workspace"}"#;
        let review = review_recorded_approval(
            directory.path(),
            &approval,
            &[RecordedCandidate {
                call_id: "call_1",
                tool: "memory_propose",
                arguments,
            }],
        )
        .expect("review");
        assert_eq!(labels(&review), ["Scope", "Memory text", "Source"]);
        let RecordedReview::Recorded(reviewed) = review else {
            unreachable!("checked above");
        };
        assert_eq!(reviewed.tool, "memory_propose");
        assert_eq!(reviewed.fields[0].value, "This workspace only");
        assert_eq!(reviewed.fields[1].value, "Prefer metric units.");

        // A text the store refuses was never asked about.
        let refused = review_recorded_approval(
            directory.path(),
            &approval,
            &[RecordedCandidate {
                call_id: "call_1",
                tool: "memory_propose",
                arguments: r#"{"text":"   ","scope":"global"}"#,
            }],
        )
        .expect("review");
        assert_eq!(refused, RecordedReview::NotFound);
    }

    #[test]
    fn recorded_fields_leave_out_every_live_value() {
        let approval = approval();
        let parse = |tool: &str, arguments: &str| {
            let name = [
                ToolName::Command,
                ToolName::WebFetch,
                ToolName::RenameFile,
                ToolName::DeleteFile,
                ToolName::GitWrite,
                ToolName::CreateFile,
            ]
            .into_iter()
            .find(|name| name.as_str() == tool)
            .expect("tool");
            parse_candidate(&ReviewCandidate { tool, arguments }, name).expect("parse")
        };
        let label_list = |call: &ToolCall| -> Vec<&'static str> {
            recorded_fields(&approval, call)
                .expect("fields")
                .iter()
                .map(|field| field.label)
                .collect()
        };
        let command = parse(
            "workspace_run_command",
            r#"{"profile":"system","program":"echo","arguments":["hi"]}"#,
        );
        let command_labels = label_list(&command);
        assert!(command_labels.contains(&"Program"));
        assert!(!command_labels.contains(&"Network"));
        assert!(!command_labels.contains(&"Source control accounts"));
        let fetch = parse("web_fetch", r#"{"url":"https://Docs.Example.com/a?b=1"}"#);
        assert_eq!(
            label_list(&fetch),
            ["URL", "Host", "Offset", "Maximum bytes"]
        );
        let rename = parse("workspace_rename_file", r#"{"from":"a.txt","to":"b.txt"}"#);
        assert_eq!(label_list(&rename), ["From", "To"]);
        let delete = parse("workspace_delete_file", r#"{"path":"a.txt"}"#);
        assert_eq!(label_list(&delete), ["File"]);
        let commit = parse(
            "workspace_git_write",
            r#"{"operation":"commit","message":"Fix\nit"}"#,
        );
        assert_eq!(label_list(&commit), ["Operation", "Message"]);
        // A create's size and digest are of its own content, not of a file.
        let create = parse("workspace_create_file", r#"{"path":"n.txt","content":"x"}"#);
        assert_eq!(label_list(&create), ["File", "Size", "SHA-256", "Content"]);
    }
}
