# 0150: Configure the chat completion timeout and default tool calls to 500

- Status: Accepted
- Date: 2026-12-14

## Context

Each request to an OpenAI-compatible connection had a fixed total deadline:
30 seconds for Chat Completions and 120 seconds for the ChatGPT plan route's
Responses API (ADR-0093). Hosted models, reasoning models in particular, often
take longer than 30 seconds to finish one reply, and the request then failed
with a transport error while the turn still had most of its 1800-second
budget (ADR-0129). The operator could raise the turn timeout but not the
request deadline.

The built-in tool-call budget was 1000 per turn (ADR-0129), the most the
runtime accepts.

The `settings` window's **Chat defaults** page showed its four budget fields
in a grid that placed several on one row.

## Decision

1. A new chat budget, **Chat completion timeout (seconds)**, sets the total
   deadline of each model request to an OpenAI-compatible connection, from
   sending the request until the last byte of the reply, streamed or not.
   It applies to Chat Completions requests, local or hosted, to the plan
   route's Responses requests, and to the compaction requests of a turn. The
   five-second connect timeout and the 25 ms cancellation poll are unchanged.
2. It accepts whole seconds from 1 to 3600 and defaults to 1800. The upper
   bound equals the longest turn deadline. Core's
   `LocalModelClient::with_request_timeout` refuses a value outside it with
   `InvalidConfiguration`; the app refuses one with a `configuration` error,
   "Chat completion timeout must be between 1 and 3600 seconds.", before any
   request.
3. It is saved with the other chat budgets as `request_timeout_seconds` in
   `chat-preferences.json`. A file without the field reads as 1800; a saved
   value is kept. `settings_save_chat_defaults` requires the field, and the
   overview's `chat` block reports `request_timeout_seconds_max`. The CLI's
   `chat --request-timeout-seconds` sets it for one turn.
4. A Claude Code connection keeps using the turn timeout for each request
   (ADR-0109); the new value does not apply to it. The `session compact`
   command, the model list, and sign-in requests keep their own deadlines.
5. The built-in tool-call budget, `DEFAULT_MAX_TOOL_CALLS`, is 500. The
   limit stays 1 to 1000. A file without the field reads as 500; a saved
   value is kept. The tool-enabled turn timeout default stays 1800 seconds.
6. The **Budgets** card shows each field on its own line, one below
   another: **Context tokens**, **Max output tokens**, **Tool calls per
   turn**, **Tool-enabled turn timeout (seconds)**, then **Chat completion
   timeout (seconds)**.

## Alternatives considered

- **Raise the fixed deadline.** A larger constant would help slow hosted
  models but leave a fast local server waiting as long for a stalled reply,
  and give the operator no control.
- **Bound each request by the turn's remaining time.** This couples two
  budgets the operator may want apart, and a text-only turn has no turn
  deadline.
- **Keep the plan route's 120 seconds.** One setting labelled for chat
  completions that silently does not apply to one OpenAI route would be
  surprising; the plan route streams the same kind of reply.
- **Apply it to Claude Code too.** That connection's deadline bounds the
  whole `claude` process turn, which already uses the turn timeout.

## Consequences

- A stalled hosted or local request now waits up to 30 minutes by default
  before it fails. Cancellation still stops it within about 25 ms.
- A single request may use the whole default turn budget, as a plan request
  could before at a smaller scale.
- No hosted provider was observed with the new deadline; the bound and its
  use are tested against client construction, saved preferences, the
  `settings` save, and the window's form.

## References

- [Desktop interface](../desktop-interface.md)
- [Development](../development.md)
- ADR-0077, ADR-0093, ADR-0109, ADR-0112, ADR-0129
