//! The per-part context estimate of a session's next turn (ADR-0087).
//!
//! [`DesktopService::session_context_breakdown`] serves the `main` window's
//! Context tab. It resolves everything from trusted state by session id: the
//! journal through the index, the saved chat budgets and global instructions,
//! the session workspace's saved instructions, the session's recorded
//! reasoning effort, and live settings for the tool decision. It sends nothing
//! to a model, records nothing in any journal, and returns names and numbers
//! only, never instruction or message text.
//!
//! The arithmetic is the pre-turn trigger's own (`estimate_history_parts` in
//! core, applied by the chat module), so the parts add up to the estimate the
//! composer's meter compares with the trigger, apart from the next user
//! message, which is not known yet.

use omgcode_core::context::ContextBudget;
use omgcode_core::session::SessionJournal;

use super::DesktopService;
use super::error::DesktopError;
use super::instructions;
use super::wire::{ContextBreakdown, ContextPartDto, ContextPartId, SessionRequest};
use crate::chat::{
    NextTurnExtras, NextTurnParts, always_sent_memory_bytes, estimate_next_turn_parts,
};
use crate::tool_mode::{self, ToolMode};

/// The fixed label of what the estimate covers.
const ESTIMATE_SCOPE: &str = "pre_turn_conservative";

impl DesktopService {
    /// Estimate, by part, what the session's next turn would send.
    ///
    /// The parts are the base prompt, the global and the workspace custom
    /// instructions, the tool definitions (only when live settings would offer
    /// tools), the active compaction summary, the retained conversation, and
    /// the fixed framing no part owns, which includes the reasoning effort
    /// field when the session records an effort (ADR-0102), and the saved
    /// memories marked **Always send** that apply (ADR-0169); skills are
    /// listed as not included because they are chosen for one turn, and
    /// word-matched memories are not counted because they depend on the
    /// operator's next message. The totals are
    /// those of the composer's meter: the estimate, the output reserve, the
    /// effective trigger, the saved capacity (`null` when none is saved), and
    /// whether auto-compaction is on. They come from the saved chat budgets,
    /// the same source the composer sends with a turn.
    /// The session usage totals come from provider counts in the journal.
    ///
    /// A session whose workspace is no longer registered is not an error. As in
    /// `chat_send`, its workspace instructions are not sent, even when a saved
    /// file remains, so that part and the tools part are reported as not
    /// included with the reason `workspace_unregistered` (ADR-0081).
    ///
    /// The journal is opened for reading its state and released before the
    /// call returns; no event is appended. Run it on a blocking task.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown session; `busy` while a turn runs for it
    /// here or another process holds the journal; `invalid_journal`;
    /// `instructions_unreadable` for a workspace instructions file that cannot
    /// be read (a turn would refuse for the same reason); `invalid_request`
    /// when the global and workspace instructions together exceed the bound;
    /// `control` for unreadable settings; `context` when a count overflows.
    pub fn session_context_breakdown(
        &self,
        request: SessionRequest,
    ) -> Result<ContextBreakdown, DesktopError> {
        let inner = &self.inner;
        let session_id = request.session_id;
        if inner.is_running(session_id)? {
            return Err(DesktopError::busy());
        }
        let path = inner.resolve_path(session_id)?;
        let settings = self.chat_defaults().settings;
        let journal =
            SessionJournal::open(&path).map_err(|error| DesktopError::from_session(&error))?;
        // The same read `chat_send` makes, under the lock every writer of
        // these files holds, so one whole save is seen. As there, a workspace
        // that is no longer registered contributes none, even when a file
        // remains (ADR-0081).
        // The registration is checked under that lock too, as `chat_send`
        // checks it.
        let workspace_id = journal.snapshot().workspace_id;
        let (registered, workspace_text) = {
            let _lock = inner
                .preferences
                .lock()
                .map_err(|_| DesktopError::poisoned())?;
            match inner.instructions_workspace(workspace_id)? {
                Some(owner) => {
                    let text = instructions::load(&inner.data_root, owner)
                        .map_err(|_| DesktopError::instructions_unreadable())?;
                    (true, text)
                }
                None => (false, String::new()),
            }
        };
        let workspace_reason = if !registered {
            Some("workspace_unregistered")
        } else if workspace_text.is_empty() {
            Some("none_saved")
        } else {
            None
        };
        let composed = instructions::compose(&settings.instructions, &workspace_text)?;
        let global_bytes = instructions::global_share(&settings.instructions, &workspace_text);
        let mode = tool_mode::select(&inner.data_root, &journal)
            .map_err(|error| DesktopError::from_app(&error))?;
        let (tools_enabled, tools_reason, folder_schema_bytes) = match mode {
            ToolMode::Enabled {
                folder_schema_bytes,
                ..
            } => (true, None, folder_schema_bytes),
            ToolMode::Disabled { reason } => (false, Some(reason), 0),
        };
        // The effort the composer sends with the next turn is the one the
        // session records; an unreadable choices file records none.
        let (records, _) = inner.session_records();
        let reasoning_effort = records
            .get(&session_id)
            .and_then(|record| record.reasoning_effort);
        let memories = always_sent_memory_bytes(&inner.data_root, &journal);
        let parts = estimate_next_turn_parts(
            &journal,
            &inner.data_root,
            &composed,
            global_bytes,
            NextTurnExtras {
                tools_enabled,
                folder_schema_bytes,
                reasoning_effort,
                memories_bytes: memories.unwrap_or(0),
            },
        )
        .map_err(|error| DesktopError::from_app(&error))?;
        let usage = journal.recorded_token_usage();
        drop(journal);

        let budget = ContextBudget {
            threshold: settings.compact_threshold,
            context_tokens: settings.context_tokens,
            max_output_tokens: settings.max_output_tokens,
        };
        // Without a saved capacity the safe input budget is unknown, so only
        // the threshold applies and nothing limits it.
        let context_limits = settings.context_tokens > 0 && budget.limited_by_context();
        Ok(ContextBreakdown {
            session_id,
            parts: part_list(
                &parts,
                !settings.instructions.is_empty(),
                workspace_reason,
                tools_reason,
                memories_reason(memories),
            ),
            estimated_input_tokens: parts.total,
            max_output_tokens: settings.max_output_tokens,
            effective_trigger: if settings.context_tokens == 0 {
                settings.compact_threshold
            } else {
                budget.trigger()
            },
            compact_threshold: settings.compact_threshold,
            context_needed_for_threshold: context_limits.then(|| budget.required_context_tokens()),
            context_tokens: (settings.context_tokens > 0).then_some(settings.context_tokens),
            auto_compaction: settings.auto_compact,
            estimate_scope: ESTIMATE_SCOPE,
            total_input_tokens: usage.input.map(|count| count.to_string()),
            total_output_tokens: usage.output.map(|count| count.to_string()),
            total_combined_tokens: usage
                .input
                .zip(usage.output)
                .map(|(input, output)| (input + output).to_string()),
        })
    }
}

/// The wire parts, in display order.
fn part_list(
    parts: &NextTurnParts,
    has_global: bool,
    workspace_reason: Option<&'static str>,
    tools_reason: Option<&'static str>,
    memories_reason: Option<&'static str>,
) -> Vec<ContextPartDto> {
    let part = |id, tokens, included, reason| ContextPartDto {
        id,
        tokens,
        included,
        messages: None,
        reason,
    };
    vec![
        part(ContextPartId::System, parts.system, true, None),
        part(
            ContextPartId::GlobalInstructions,
            parts.global_instructions,
            has_global,
            (!has_global).then_some("none_saved"),
        ),
        part(
            ContextPartId::WorkspaceInstructions,
            parts.workspace_instructions,
            workspace_reason.is_none(),
            workspace_reason,
        ),
        part(
            ContextPartId::Tools,
            parts.tools,
            tools_reason.is_none(),
            tools_reason,
        ),
        part(
            ContextPartId::Summary,
            parts.summary.unwrap_or(0),
            parts.summary.is_some(),
            parts.summary.is_none().then_some("no_compaction"),
        ),
        ContextPartDto {
            messages: Some(parts.history_messages),
            ..part(ContextPartId::History, parts.history, true, None)
        },
        part(
            ContextPartId::Memories,
            parts.memories,
            memories_reason.is_none(),
            memories_reason,
        ),
        part(ContextPartId::Skills, 0, false, Some("selected_per_turn")),
        part(ContextPartId::Framing, parts.framing, true, None),
    ]
}

/// Why the memories part is not included: `memories_off` when the session
/// sends none (switched off, an unreadable store, or an older journal), and
/// `chosen_per_message` when none is marked **Always send**, so any sent
/// depend on the next message.
fn memories_reason(bytes: Option<usize>) -> Option<&'static str> {
    match bytes {
        None => Some("memories_off"),
        Some(0) => Some("chosen_per_message"),
        Some(_) => None,
    }
}
