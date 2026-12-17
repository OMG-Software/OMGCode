//! The tool-enabled chat turn.
//!
//! Authority comes from the live settings preference, rechecked by the core
//! runtime before every tool call, and each call stays inside the selected
//! workspace. The edit and command tools also need a trusted single-use
//! approval, which the core checks; nothing here grants or widens it.

use std::cell::RefCell;
use std::time::Duration;

use omgcode_core::policy::WorkspaceId;
use omgcode_core::prompt::ModelMessage;
use omgcode_core::provider::ProviderError;
use omgcode_core::session::{RequestManifest, SessionJournal};
use omgcode_core::turn::{
    ModelError, ToolModel, ToolModelReply, ToolModelRequest, TurnError, TurnLimit, TurnLimits,
    TurnReport, TurnRuntime,
};
use serde_json::Value;

use super::output::{ToolTurnOutput, ToolTurnReply, ToolTurnSummary};
use super::skills::LoadedSkillSummary;
use super::stream::StreamSink;
use super::{ChatHooks, ChatSettings, Turn};
use crate::context::{ContextMeter, explain_context_limit};
use crate::error::{AppError, ErrorKind};
use crate::model_client::{ModelClient, TurnModel};
use crate::secrets::redact_known_secret;

/// Runtime limits for a validated chat budget, with room for the final reply.
fn chat_limits(settings: &ChatSettings) -> TurnLimits {
    TurnLimits {
        max_rounds: settings.max_tool_calls + 1,
        max_tool_calls: settings.max_tool_calls,
        deadline: Duration::from_secs(settings.turn_timeout_seconds),
        ..TurnLimits::default()
    }
}

/// Run one tool-enabled turn through the core runtime, which uses the turn's
/// cancel token for its checkpoints and every model request.
pub(super) fn run(
    journal: &mut SessionJournal,
    workspace_id: WorkspaceId,
    client: &ModelClient,
    turn: &Turn<'_>,
    manifest: RequestManifest,
    context: ContextMeter,
    hooks: &mut ChatHooks<'_>,
) -> Result<ToolTurnOutput, AppError> {
    let token = turn.token;
    let approval_wait = hooks.approval_wait.clone();
    // Streaming is on only when the front end asked for provisional text. One
    // sink serves every request of the turn; each request restarts it.
    let sink = hooks
        .on_stream
        .as_deref_mut()
        .map(|on_stream| RefCell::new(StreamSink::new(on_stream, token)));
    let mut forward = |piece: &str| {
        if let Some(sink) = &sink {
            // The sink is borrowed only for the span of one call and its
            // callback cannot reach this cell, so a failed borrow cannot
            // happen. If it did, dropping a provisional piece is harmless.
            if let Ok(mut sink) = sink.try_borrow_mut() {
                sink.text(piece);
            }
        }
    };
    let inner = if sink.is_some() {
        client.tool_model(Some(&mut forward))
    } else {
        client.tool_model(None)
    };
    let mut model = RedactingModel {
        inner,
        token,
        stream: sink.as_ref(),
        secret_in_tool_call: false,
    };
    // Tool results are recorded before the next model request, so they need
    // their own redaction; the model wrapper sees them only afterwards.
    let redact_tool_text = |text: &str| redact_known_secret(text, token);
    let file_text_allowed =
        |text: &str| token.is_none_or(|token| token.is_empty() || !text.contains(token));
    let limits = chat_limits(turn.settings);
    let report: TurnReport = TurnRuntime::new(journal, turn.data_root, workspace_id, limits)
        .and_then(|runtime| {
            let runtime = runtime
                .with_cancel_token(turn.cancel.clone())
                .with_tool_text_filter(&redact_tool_text)
                .with_file_text_guard(&file_text_allowed)
                .with_skills(turn.skills.to_vec())
                .with_project_instructions(turn.project_instructions.cloned())
                .with_memories(turn.memories.cloned())
                .with_git_worker(turn.git_worker);
            let mut runtime = match approval_wait {
                Some(slot) => runtime.with_approval_wait(slot),
                None => runtime,
            };
            runtime.run(
                &mut model,
                turn.message,
                turn.instructions,
                manifest,
            )
        })
        .map_err(|error| {
            if model.secret_in_tool_call {
                return AppError::new(
                    ErrorKind::Provider,
                    "The model returned a tool call containing the configured server token; it was not recorded or run",
                );
            }
            explain_context_limit(
                turn_error(error, model.inner.last_error(), limits.deadline),
                turn.settings,
            )
        })?;
    Ok(ToolTurnOutput {
        skills: LoadedSkillSummary::from_prompts(turn.skills),
        reply: ToolTurnReply {
            content: report.reply,
            finish_reason: report.finish_reason,
        },
        model_tools: ToolTurnSummary {
            mode: "enabled",
            workspace_id: workspace_id.to_string(),
            rounds: report.rounds,
            tool_calls: report.tool_calls,
            tool_bytes: report.tool_bytes,
            withheld_tool_results: report.withheld_tool_results,
        },
        context,
    })
}

/// Remove a known local server token from text sent to and received from the model.
///
/// A tool call that contains the token is refused rather than redacted, because
/// editing its arguments could change the requested path. The runtime records
/// calls before any result filter runs, so the refusal happens here.
struct RedactingModel<'a, 's> {
    inner: TurnModel<'a>,
    token: Option<&'a str>,
    /// The turn's stream sink, shared with `inner`'s text callback.
    stream: Option<&'a RefCell<StreamSink<'s>>>,
    secret_in_tool_call: bool,
}

impl RedactingModel<'_, '_> {
    /// Run `step` on the stream sink, when the turn streams.
    fn with_stream(&self, step: impl for<'x> FnOnce(&mut StreamSink<'x>)) {
        // Borrowed only for this call, which no callback can re-enter.
        if let Some(Ok(mut sink)) = self.stream.map(RefCell::try_borrow_mut) {
            step(&mut sink);
        }
    }
}

impl ToolModel for RedactingModel<'_, '_> {
    fn complete(&mut self, request: ToolModelRequest<'_>) -> Result<ToolModelReply, ModelError> {
        let messages: Vec<ModelMessage> = request
            .messages
            .iter()
            .map(|message| ModelMessage {
                // A tool result's call needs no redaction: a call that held
                // the token was refused below before it could be dispatched.
                role: message.role.clone(),
                content: redact_known_secret(&message.content, self.token),
            })
            .collect();
        self.with_stream(|sink| sink.start_request());
        let result = self.inner.complete(ToolModelRequest {
            messages: &messages,
            tools: request.tools,
            cancel: request.cancel,
        });
        if result.is_ok() {
            self.with_stream(|sink| sink.finish_request());
        }
        let mut reply = result?;
        if let Some(token) = self.token.filter(|token| !token.is_empty())
            && reply
                .tool_calls
                .iter()
                .any(|call| contains_secret(call, token, true))
        {
            self.secret_in_tool_call = true;
            return Err(ModelError::InvalidResponse);
        }
        reply.content = redact_known_secret(&reply.content, self.token);
        Ok(reply)
    }
}

/// Report whether any key or string in a raw tool-call value contains `token`.
///
/// Tool-call arguments arrive as a JSON-encoded string, so a string that parses
/// as JSON is searched once more after decoding. Decoding is not repeated
/// inside that nested value.
fn contains_secret(value: &Value, token: &str, decode_nested: bool) -> bool {
    match value {
        Value::String(text) => {
            text.contains(token)
                || (decode_nested
                    && serde_json::from_str::<Value>(text)
                        .is_ok_and(|nested| contains_secret(&nested, token, false)))
        }
        Value::Array(items) => items
            .iter()
            .any(|item| contains_secret(item, token, decode_nested)),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, item)| key.contains(token) || contains_secret(item, token, decode_nested)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Map a runtime failure to a stable application error without echoing model text.
fn turn_error(error: TurnError, provider: Option<ProviderError>, deadline: Duration) -> AppError {
    match error {
        TurnError::Model(_) => provider.map_or_else(
            || AppError::new(ErrorKind::Provider, "Local model request failed"),
            AppError::provider,
        ),
        TurnError::ToolDenied(_) => AppError::new(
            ErrorKind::Permission,
            "A model tool call was denied by the current workspace preferences",
        ),
        TurnError::InvalidToolCall(error) => AppError::new(
            ErrorKind::ToolCall,
            format!("The model returned an invalid tool call: {error}"),
        ),
        TurnError::Limit(limit @ TurnLimit::ToolCalls { .. }) => AppError::new(
            ErrorKind::ToolLimit,
            format!("{limit}. Start a new turn or increase the limit."),
        ),
        TurnError::Limit(limit) => AppError::new(
            ErrorKind::ToolLimit,
            format!("Turn limit exceeded: {limit}"),
        ),
        TurnError::Session(error) => AppError::session(error),
        TurnError::Prompt(error) => AppError::new(ErrorKind::Prompt, error.to_string()),
        TurnError::Archived => AppError::new(
            ErrorKind::Session,
            "Restore the archived session before chatting",
        ),
        TurnError::ActiveTurn => AppError::new(ErrorKind::Session, ACTIVE_TURN_MESSAGE),
        TurnError::Cancelled => AppError::new(ErrorKind::Cancelled, CANCELLED_MESSAGE),
        TurnError::Timeout => AppError::new(
            ErrorKind::Turn,
            format!(
                "The tool-enabled turn reached its time limit of {} seconds. Start a new turn or increase the limit.",
                deadline.as_secs()
            ),
        ),
        TurnError::SkillWithdrawn => AppError::skill(
            "skill_withdrawn",
            "A selected skill was disabled, removed, or changed during the turn; the turn ended",
        ),
        TurnError::ProjectInstructionsWithdrawn => AppError::new(
            ErrorKind::Permission,
            "The workspace no longer lets OMGCode read its AGENTS.md, which the turn had sent; the turn ended",
        ),
        TurnError::MemoriesWithdrawn => AppError::new(ErrorKind::Turn, MEMORIES_WITHDRAWN_MESSAGE),
        TurnError::FolderAccessWithdrawn => AppError::new(
            ErrorKind::Permission,
            "Access to a folder needed for the next model request was withdrawn",
        ),
        other => AppError::new(ErrorKind::Turn, other.to_string()),
    }
}

/// The message of a turn whose saved memories changed while it ran
/// (ADR-0167), on the text-only and the tool-enabled path.
pub(super) const MEMORIES_WITHDRAWN_MESSAGE: &str = "A saved memory this turn sent was changed, deleted, or disabled, or memories were switched off; the turn ended. Send the message again to use the current memories";

/// The message of a cancelled turn, on the text-only and the tool-enabled path.
pub(super) const CANCELLED_MESSAGE: &str = "turn was cancelled";

/// The message for a session whose previous turn never reached a terminal event.
pub(super) const ACTIVE_TURN_MESSAGE: &str = "The previous turn is incomplete; inspect it, then use session interrupt to mark it failed without retrying";

#[cfg(test)]
mod tests {
    use omgcode_core::session::SessionError;

    use super::*;
    use crate::chat::{ChatClients, DEFAULT_TURN_TIMEOUT_SECONDS};
    use crate::model_client::ModelClient;

    fn pair(error: AppError) -> (&'static str, String) {
        (error.code(), error.into_message())
    }

    #[test]
    fn chat_reserves_a_final_request_for_each_valid_tool_call_budget() {
        let mut settings = ChatSettings::new("http://127.0.0.1:1234/v1", "model", 8192);
        assert_eq!(settings.max_tool_calls, 500);
        for limit in [1, 128, 500, 1000] {
            settings.max_tool_calls = limit;
            assert!(ChatClients::new(&settings, None).is_ok());
            let limits = chat_limits(&settings);
            assert_eq!(limits.max_tool_calls, limit);
            assert_eq!(limits.max_rounds, limit + 1);
        }
        for limit in [0, 1001] {
            settings.max_tool_calls = limit;
            let error = ChatClients::new(&settings, None)
                .err()
                .expect("invalid budget");
            assert_eq!(
                pair(error),
                (
                    "configuration",
                    "Tool calls per turn must be between 1 and 1000.".to_owned()
                )
            );
        }
    }

    #[test]
    fn chat_applies_the_configured_deadline_and_rejects_invalid_timeouts() {
        let mut settings = ChatSettings::new("http://127.0.0.1:1234/v1", "model", 8192);
        assert_eq!(chat_limits(&settings).deadline, Duration::from_secs(1800));
        for timeout in [1, 900, 3600] {
            settings.turn_timeout_seconds = timeout;
            assert!(ChatClients::new(&settings, None).is_ok());
            assert_eq!(
                chat_limits(&settings).deadline,
                Duration::from_secs(timeout)
            );
        }
        for timeout in [0, 3601] {
            settings.turn_timeout_seconds = timeout;
            let error = ChatClients::new(&settings, None)
                .err()
                .expect("invalid timeout");
            assert_eq!(
                pair(error),
                (
                    "configuration",
                    "Tool-enabled turn timeout must be between 1 and 3600 seconds.".to_owned()
                )
            );
        }
        assert_eq!(pair(turn_error(TurnError::Timeout, None, Duration::from_secs(900))),
            ("turn", "The tool-enabled turn reached its time limit of 900 seconds. Start a new turn or increase the limit.".to_owned()));
    }

    /// The chat completion timeout reaches both clients of a hosted
    /// connection, and a value outside one second to one hour is refused
    /// before any request (ADR-0150).
    #[test]
    fn chat_applies_the_chat_completion_timeout_to_both_clients() {
        let mut settings = ChatSettings::new("https://ollama.com/v1", "model", 8192);
        assert_eq!(settings.request_timeout_seconds, 1800);
        let deadlines = |clients: &ChatClients| {
            [&clients.chat, &clients.summary].map(|client| match client {
                ModelClient::Http(client) => client.request_timeout(),
                ModelClient::ClaudeCode(_) => panic!("an HTTP connection"),
            })
        };
        for timeout in [1, 1800, 3600] {
            settings.request_timeout_seconds = timeout;
            let clients = ChatClients::new(&settings, Some("not-a-real-key")).expect("clients");
            assert_eq!(deadlines(&clients), [Duration::from_secs(timeout); 2]);
        }
        for timeout in [0, 3601] {
            settings.request_timeout_seconds = timeout;
            let error = ChatClients::new(&settings, Some("not-a-real-key"))
                .err()
                .expect("invalid timeout");
            assert_eq!(
                pair(error),
                (
                    "configuration",
                    "Chat completion timeout must be between 1 and 3600 seconds.".to_owned()
                )
            );
        }
    }

    #[test]
    fn model_failures_keep_the_provider_message_or_the_generic_one() {
        assert_eq!(
            pair(turn_error(
                TurnError::Model(ModelError::InvalidResponse),
                Some(ProviderError::Transport),
                Duration::from_secs(DEFAULT_TURN_TIMEOUT_SECONDS),
            )),
            ("provider", "local model transport failed".to_owned())
        );
        assert_eq!(
            pair(turn_error(
                TurnError::Model(ModelError::InvalidResponse),
                None,
                Duration::from_secs(DEFAULT_TURN_TIMEOUT_SECONDS),
            )),
            ("provider", "Local model request failed".to_owned())
        );
    }

    #[test]
    fn runtime_failures_map_to_the_published_codes_and_messages() {
        let turn_error = |error, provider| {
            turn_error(
                error,
                provider,
                Duration::from_secs(DEFAULT_TURN_TIMEOUT_SECONDS),
            )
        };
        assert_eq!(
            pair(turn_error(TurnError::Archived, None)),
            (
                "session",
                "Restore the archived session before chatting".to_owned()
            )
        );
        assert_eq!(
            pair(turn_error(TurnError::ActiveTurn, None)),
            ("session", ACTIVE_TURN_MESSAGE.to_owned())
        );
        assert_eq!(
            pair(turn_error(TurnError::Limit(TurnLimit::Rounds), None)),
            (
                "tool_limit",
                "Turn limit exceeded: model round limit".to_owned()
            )
        );
        assert_eq!(
            pair(turn_error(TurnError::Limit(TurnLimit::ToolCalls {
                limit: 128, used: 127, requested: 2,
            }), None)),
            ("tool_limit", "The latest response would exceed the per-turn limit of 128 tool calls (127 used, 2 requested). Skipped all calls in that response. Start a new turn or increase the limit.".to_owned())
        );
        assert_eq!(
            pair(turn_error(TurnError::Cancelled, None)),
            ("cancelled", "turn was cancelled".to_owned())
        );
        assert_eq!(
            pair(turn_error(
                TurnError::Session(SessionError::LimitReached),
                None
            )),
            ("session", SessionError::LimitReached.to_string())
        );
    }

    #[test]
    fn secrets_are_found_in_keys_values_and_nested_arguments() {
        let call = serde_json::json!({
            "id": "c1",
            "function": {"name": "read", "arguments": "{\"path\":\"has-\\u0073ecret-9\"}"}
        });
        assert!(contains_secret(&call, "secret-9", true));
        assert!(!contains_secret(&call, "secret-9", false));
        assert!(!contains_secret(&call, "other", true));
    }
}
