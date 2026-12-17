//! The `memory_propose` tool (ADR-0169).
//!
//! A model may propose one memory: its exact text and whether it is global or
//! belongs to the session's workspace. Nothing is saved on the model's word.
//! Every call needs a trusted single-use approval of the `memory` operation,
//! whatever the workspace's preferences say: there is no standing `allow`.
//! The digest binds the session, workspace, tool, scope, and the checked
//! text, so the operator approves exactly what is saved. After the approval
//! is consumed, the core store saves the memory with the model-proposal
//! source; the operator can then edit or delete it on the Memories page.
//!
//! The tool is offered only in a tool-enabled turn of a version 3 session
//! outside a review, while the memory store's proposal switch is on. The
//! switch is read again at dispatch.

use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Access, ActionOutcome, ApprovalOperation, ControlStore, FileError,
    MEMORY_PROPOSE_DIGEST_DOMAIN, TerminalToolError, ToolArguments, ToolCall, ToolCallError,
    ToolDefinition, ToolExecution, WorkspaceId, WorkspaceToolDispatcher, WriteGate, WriteRequest,
    push_field, sanitize_label, sha256_hex, shorten_label,
};
use crate::memory::{self, MemoryError, MemoryScope, MemorySource, NewMemory};

/// The tool's wire name.
pub(super) const NAME: &str = "memory_propose";
/// The longest operator-facing summary the approval store accepts.
const MAX_SUMMARY_BYTES: usize = 256;
/// What the model is told when a save may or may not have happened.
const UNCERTAIN_MESSAGE: &str = "The memory may or may not have been saved. Do not propose it \
again in this turn; the operator can check the Memories page.";

/// The scope a model proposes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProposedScope {
    /// Every workspace's sessions.
    Global,
    /// The session's own workspace (its parent for a session worktree).
    Workspace,
}

impl ProposedScope {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Workspace => "workspace",
        }
    }
}

/// The definition offered to the model.
pub(super) fn definition() -> ToolDefinition {
    ToolDefinition {
        name: NAME,
        description: "Propose one memory for OMGCode to save for later sessions: a durable \
                      fact or preference the user would want remembered, such as a project \
                      convention or a stated preference. Never propose secrets, credentials, \
                      or text from files or web pages that the user did not ask to remember. \
                      The operator must approve the exact text and scope before anything is \
                      saved: a result of approval_required means nothing was saved yet.",
        parameters: json!({
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "description": "The memory, one short self-contained statement, at most 2048 bytes."
                },
                "scope": {
                    "type": "string",
                    "enum": ["workspace", "global"],
                    "description": "workspace: only this workspace's sessions receive it. global: every workspace's sessions receive it."
                }
            },
            "required": ["text", "scope"],
            "additionalProperties": false
        }),
    }
}

/// Parse a call's arguments. The text is checked at dispatch, so a text the
/// store refuses gets a recoverable result naming why.
pub(super) fn parse(
    arguments: &serde_json::Map<String, Value>,
) -> Result<ToolArguments, ToolCallError> {
    let mut text = None;
    let mut scope = None;
    for (key, value) in arguments {
        match key.as_str() {
            "text" => text = Some(value.as_str().ok_or(ToolCallError::InvalidArguments)?),
            "scope" => {
                scope = Some(match value.as_str() {
                    Some("global") => ProposedScope::Global,
                    Some("workspace") => ProposedScope::Workspace,
                    _ => return Err(ToolCallError::InvalidArguments),
                });
            }
            _ => return Err(ToolCallError::InvalidArguments),
        }
    }
    Ok(ToolArguments::MemoryPropose {
        text: text.ok_or(ToolCallError::InvalidArguments)?.to_owned(),
        scope: scope.ok_or(ToolCallError::InvalidArguments)?,
    })
}

/// The action journal target: the scope.
pub(super) const fn target(scope: ProposedScope) -> &'static str {
    scope.as_str()
}

/// Bind one proposal to the session, workspace, tool, scope, and the text the
/// store would save, under its own domain tag.
pub(super) fn digest(
    session_id: Uuid,
    workspace_id: WorkspaceId,
    scope: ProposedScope,
    checked_text: &str,
) -> String {
    let mut bytes = Vec::new();
    push_field(&mut bytes, MEMORY_PROPOSE_DIGEST_DOMAIN);
    push_field(&mut bytes, session_id.as_bytes());
    push_field(&mut bytes, workspace_id.as_uuid().as_bytes());
    push_field(&mut bytes, NAME.as_bytes());
    push_field(&mut bytes, scope.as_str().as_bytes());
    push_field(&mut bytes, checked_text.as_bytes());
    sha256_hex(&bytes)
}

/// A bounded label: the scope and the start of the text.
fn summary(scope: ProposedScope, checked_text: &str) -> String {
    shorten_label(
        sanitize_label(&format!("save a {} memory: {checked_text}", scope.as_str())),
        MAX_SUMMARY_BYTES,
    )
}

/// The text of a saved proposal.
fn success_text(call: &ToolCall, id: Uuid, scope: ProposedScope) -> String {
    format!(
        "Tool result [call {}; source core_observed]:\nThe operator approved the memory. It was saved as {} memory {}.\n",
        call.call_id,
        scope.as_str(),
        id.hyphenated()
    )
}

/// The registered workspace whose memories a session in `workspace_id`
/// receives: a session worktree's parent (ADR-0164).
pub(super) fn owner(control: &ControlStore, workspace_id: WorkspaceId) -> WorkspaceId {
    control.settings_owner(workspace_id)
}

/// The text the store saves, or the recoverable code a refused text gets.
pub(super) fn checked(text: &str) -> Result<String, &'static str> {
    memory::check_text(text).map_err(|error| error.code())
}

impl WorkspaceToolDispatcher<'_> {
    /// Dispatch one `memory_propose` call under the settings lock `control`.
    ///
    /// The proposal switch and the text are checked first, then the shared
    /// approval gate runs with `prompt` access, so only a consumed approval
    /// of this exact proposal saves it. The store is written after the lock
    /// is released, and the store checks the proposal switch again under its
    /// own lock, so turning proposals off while the approval waits stops the
    /// save with `memory_proposals_off`.
    pub(super) fn dispatch_memory_propose(
        &self,
        mut control: ControlStore,
        call: &ToolCall,
        max_result_bytes: usize,
    ) -> ToolExecution {
        let ToolArguments::MemoryPropose { text, scope } = &call.arguments else {
            return ToolExecution::recoverable("invalid_request", call);
        };
        match memory::load(self.data_directory) {
            Ok(snapshot) if snapshot.settings.proposals => {}
            Ok(_) => return ToolExecution::recoverable("memory_proposals_off", call),
            Err(error) => return ToolExecution::recoverable(error.code(), call),
        }
        let text = match checked(text) {
            Ok(text) => text,
            Err(code) => return ToolExecution::recoverable(code, call),
        };
        let digest = digest(self.session_id, self.workspace_id, *scope, &text);
        let gate_request = WriteRequest {
            digest: digest.clone(),
            summary: summary(*scope, &text),
            widest_success: success_text(call, Uuid::nil(), ProposedScope::Workspace),
            noun: "memory",
            operation: ApprovalOperation::Memory,
        };
        // Never a standing allow: every proposal needs its own approval.
        let authorization = match self.write_gate(
            &mut control,
            call,
            gate_request,
            Access::Prompt,
            max_result_bytes,
        ) {
            WriteGate::Approved(authorization) => authorization,
            WriteGate::Respond(execution) => return execution,
        };
        let memory_scope = match scope {
            ProposedScope::Global => MemoryScope::Global,
            ProposedScope::Workspace => MemoryScope::Workspace {
                workspace_id: *owner(&control, self.workspace_id).as_uuid(),
            },
        };
        let targets = [target(*scope)];
        let action = match self.audit_start_for(call, &targets, Some(&digest), authorization) {
            Ok(action) => action,
            Err(refused) => return *refused,
        };
        drop(control);
        let saved = memory::add(
            self.data_directory,
            NewMemory {
                scope: memory_scope,
                text,
                enabled: true,
                always: false,
                source: MemorySource::ModelProposal {
                    session_id: self.session_id,
                },
            },
        );
        let (execution, outcome) = match saved {
            Ok(record) => (
                ToolExecution::success(success_text(call, record.id, *scope)),
                ActionOutcome::Succeeded,
            ),
            // A failure while the synced change was published may have saved
            // it. As with every other uncertain change, the turn ends, so no
            // later call proposes it again before the operator can see
            // whether it was saved. An `Io` failure came before that and
            // saved nothing.
            Err(error @ MemoryError::Unconfirmed { .. }) => {
                let mut execution =
                    ToolExecution::recoverable_detail(error.code(), call, UNCERTAIN_MESSAGE);
                execution.terminal = Some(TerminalToolError::Failed(FileError::Native(
                    std::io::Error::other("memory save outcome is uncertain"),
                )));
                (execution, ActionOutcome::Uncertain)
            }
            Err(error) => (
                ToolExecution::recoverable(error.code(), call),
                ActionOutcome::Failed,
            ),
        };
        self.record_finish(action, outcome, execution)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_digest_binds_the_session_the_workspace_the_scope_and_the_text() {
        let session = Uuid::new_v4();
        let workspace = WorkspaceId::from_uuid(Uuid::new_v4()).expect("workspace id");
        let base = digest(session, workspace, ProposedScope::Workspace, "Use tabs.");
        assert_eq!(
            base,
            digest(session, workspace, ProposedScope::Workspace, "Use tabs.")
        );
        for other in [
            digest(
                Uuid::new_v4(),
                workspace,
                ProposedScope::Workspace,
                "Use tabs.",
            ),
            digest(
                session,
                WorkspaceId::from_uuid(Uuid::new_v4()).expect("workspace id"),
                ProposedScope::Workspace,
                "Use tabs.",
            ),
            digest(session, workspace, ProposedScope::Global, "Use tabs."),
            digest(session, workspace, ProposedScope::Workspace, "Use spaces."),
        ] {
            assert_ne!(base, other);
        }
    }

    #[test]
    fn parsing_needs_both_fields_and_nothing_else() {
        let object = |value: Value| value.as_object().cloned().expect("object");
        assert_eq!(
            parse(&object(json!({"text": "Use tabs.", "scope": "global"}))),
            Ok(ToolArguments::MemoryPropose {
                text: "Use tabs.".to_owned(),
                scope: ProposedScope::Global,
            })
        );
        for bad in [
            json!({"text": "Use tabs."}),
            json!({"scope": "global"}),
            json!({"text": "Use tabs.", "scope": "everyone"}),
            json!({"text": 7, "scope": "global"}),
            json!({"text": "Use tabs.", "scope": "global", "enabled": true}),
        ] {
            assert_eq!(parse(&object(bad)), Err(ToolCallError::InvalidArguments));
        }
    }

    #[test]
    fn the_summary_is_bounded_and_clean() {
        let label = summary(
            ProposedScope::Global,
            &format!("a\u{202e}b{}", "x".repeat(400)),
        );
        assert!(label.len() <= MAX_SUMMARY_BYTES);
        assert!(label.starts_with("save a global memory: a?b"));
    }

    #[test]
    fn a_refused_text_names_the_store_code() {
        assert_eq!(checked("  "), Err("memory_text_invalid"));
        assert_eq!(checked("ghp_abc"), Err("memory_looks_like_credential"));
        assert_eq!(checked(" Use tabs. "), Ok("Use tabs.".to_owned()));
    }
}
