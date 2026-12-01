# 0132: Shorten an over-long compaction summary once and name each compaction failure

- Status: Accepted
- Date: 2026-12-01

## Context

A long desktop session on a Claude Code connection (`sonnet`, 1,000,000-token
context, 400,000-token threshold, auto-compaction on) failed its pre-turn
compaction with `compaction made no useful progress (context)`. No compaction
had ever been recorded in that data folder.

A summary request reserves 2048 output tokens: `summary_output_tokens`, sent
to Claude Code as `CLAUDE_CODE_MAX_OUTPUT_TOKENS`. Core refuses a summary
over 8 KiB (`MAX_SUMMARY_BYTES`), which keeps it under the 16 KiB session
message limit. English prose runs about four bytes per token, so a summary
that fills its reserve is close to 8 KiB and often over it. The instructions
asked for a detailed summary (goal, corrections, decisions, file versions,
checks, pending work, failures) and gave no length. A reply that stops at the
token limit is still a normal reply, and every chunk and combining request
must pass, so one long reply failed the whole run.

The same error also stood for an empty reply, a reply containing NUL, too many
combining rounds, and a summary that would not shrink the history. The operator
could not tell which had happened.

Observed: the session's journal and settings, and a regression test in which a
summarizer returns 8193 bytes and compaction fails with that error on the
unfixed code. Not observed: the summary text Claude Code returned in the failed
run, which compaction does not record. The over-long reply is the only refusal
that this session's sizes allow: about 262 KB of older history makes the
summary smaller, and three chunks combine in one round.

## Decision

- The compaction instructions ask for a summary under 900 words and to condense
  input that is already a summary. That is about 6 KB of prose.
- A reply over the byte limit is sent back once, as the only message of a new
  summarizer request, labelled `Summary to shorten (untrusted evidence)`. The
  shorter reply is used. A second over-long reply fails the run. Each chunk
  makes at most two requests, and the call count and token usage include the
  shortening request.
- The shortening request goes through the same wrapper as every summarizer
  request, so live read authority is checked before it when the input carries
  tool-derived content.
- Each refusal has its own error and message: `EmptySummary`,
  `InvalidSummary` (NUL), `SummaryTooLong { bytes, limit }`, `TooManyRounds`,
  and `NoProgress { summary_bytes, replaced_bytes }`. The application still
  reports them with the `context` code, and the message now names the cause
  and sizes.
- The 8 KiB limit, the 2048-token reserve, and fail-closed handling are
  unchanged. Nothing is recorded when compaction fails.

The [context management guide](../context-management.md) owns the behaviour.

## Alternatives considered

- **Truncate an over-long summary.** No extra request, but it silently drops
  the end of the summary, which the instructions fill with pending work and
  failures. Rejected.
- **Raise `MAX_SUMMARY_BYTES`.** The session message limit caps it near
  16 KiB, and token size in bytes has no fixed bound, so a larger limit only
  makes the failure rarer. It also makes every later request larger. Rejected.
- **Lower the summary output reserve.** This shortens the reply by cutting it
  off mid-sentence at the token limit. Rejected.
- **Retry the whole chunk.** This repeats the most expensive request and is
  likely to produce a similar length. Shortening the reply sends a request of
  at most a few KiB.
- **Keep one error.** The operator's report could not be diagnosed from the
  message alone. Rejected.

## Consequences

- A summary that fills its token reserve no longer fails compaction if the
  model can shorten it. A run can make up to twice as many summarizer requests
  as before, which is still bounded by the chunk and round limits.
- The changed instruction text changes the fixed size deducted from each chunk
  by a few dozen bytes.
- The shortening request does not pass through the input-chunking rules for
  history. It is checked as one chunk, and a reply too large for a chunk fails
  with `TooLarge` without the shortening request. The check counts the
  labelled reply as JSON-escaped text plus message overhead, so it can fail
  when the raw reply is below the chunk limit: under a small context, or for a
  reply far over the summary limit or full of characters that expand when
  escaped. The trusted CLI's `session compact` accepts any `--summary-tokens`
  below `--context-tokens`, so a large reserve both allows a long reply and
  shrinks the chunk; for example, 40,000 of 60,000 tokens leaves a chunk of
  about 12.5 KiB (19,488 tokens of safe input less about 6,700 for the base
  prompt, the compaction instructions, and their framing).
- A failed compaction records nothing, so the calls and tokens of its
  summarizer requests are missing from session usage, which the
  [context management guide](../context-management.md) requires to count
  compaction calls and tokens. This gap predates this decision; a failure after
  a shortening request now leaves two unrecorded requests for that chunk
  instead of one. Recording them needs a journal event for a failed
  compaction and is not part of this change.
- Not verified with a real model: that Claude Code or any other connection
  keeps under the word target or shortens on request. The tests use fake
  summarizers.
- Not changed: pre-turn compaction still keeps the last user message and
  everything after it. A session whose latest turn holds most of the context
  can still have too little older history to compact.

## References

- [Context management](../context-management.md)
- [ADR-0109: Drive the signed-in Claude Code CLI as a model connection](0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md)
- [ADR-0129: Raise the chat budget defaults](0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md)
- `crates/omgcode-core/src/context.rs`: `compact`, `bounded_summary`
- `crates/omgcode-app/src/context.rs`: `summary_output_tokens`
