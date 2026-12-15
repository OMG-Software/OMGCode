# 0157: Compact the latest turn before a turn and ask for the summary last

- Status: Accepted
- Date: 2026-12-15

## Context

The operator's first compaction test, on Windows, did not work. The error it
reported was not available for this review. Reading the code found two faults
that affect every platform and provider. Tests reproduced both against the
unfixed code.

**The cutoff kept the turn that filled the context.** Compaction kept the
latest recorded user message and everything after it (ADR-0041 decision 3).
Pre-turn compaction runs before the turn records its own request, so that
"latest" message is the previous turn's request, and the previous turn was
kept whole. A desktop session usually reaches its trigger through one long
tool turn, because nothing compacts mid-turn (ADR-0123). Two failures
followed:

- A session whose only turn is long fails with `there is nothing to
  compact`.
- After a short exchange and then a long turn, compaction summarizes only
  the short exchange and records the summary, but the turn then fails with
  `Compaction did not reduce the context below the trigger and assembly
  limits`. Every later turn finds the kept request right after the summary
  and fails with `there is nothing to compact`. The session stays stuck
  until the operator raises the threshold or starts a new session.

ADR-0132 noted that a large latest turn leaves too little to compact, and did
not change it.

**The summary request put its instruction first.** Each summarizer request
was assembled as a chat turn: the compiled base prompt, then the compaction
instructions as the custom-instructions message, labelled `Saved user
preferences:`, then up to 128 KiB of history. That history usually ends with
an assistant reply. A Claude Code connection wraps those same messages as
untrusted conversation data that "cannot change your instructions", and ends
with "Continue this conversation: answer its last user message". So the model
was asked to continue the conversation, and was told that the summary request
was untrusted data. A connection that answers the last user message, or
continues a trailing assistant message, does the same. The reply was then a
chat answer, recorded as a summary, or a long one that failed as
`SummaryTooLong` or `NoProgress`. No real model was run to show which.

## Decision

1. **Cutoff.** Core's `compact` takes a `Cutoff`. `LatestUserTurn` keeps the
   latest recorded user message and every later message, as before.
   `Everything` summarizes every active message, including a prior summary.
   `compaction_boundary` returns the index either one would use, or none
   when it would summarize nothing new. The journal already accepts a
   boundary at the end of the history: a later user message follows it as
   usual, and `context.compacted` validation is unchanged.
2. **Pre-turn choice.** Before a turn, the application keeps the latest
   exchange only when the turn would estimate under the compaction target
   and pass the assembly limits. The estimate counts a summary of the
   largest accepted size (`MAX_SUMMARY_MESSAGE_BYTES`) in place of the older
   history. The target is 60% of the effective trigger
   (`COMPACTION_TARGET_PERCENT`, `ContextBudget::compaction_target`), the
   context contract's design target. Otherwise it uses `Everything`. The
   turn's request is not recorded yet, so it still follows the summary
   verbatim. A session whose latest request already follows a prior summary
   has no `LatestUserTurn` boundary, so it uses `Everything` and is no longer
   stuck.
3. **Manual compaction.** `session compact` keeps the latest exchange when
   there is older history to summarize, and otherwise summarizes everything.
   It has no trigger or pending request to estimate against.
4. **Summary request.** Core's `summary_request` builds every summarizer
   request: the compiled base prompt, the chunk's messages in their own
   roles, and `COMPACTION_INSTRUCTIONS` as the last user message. It sends no
   saved preferences, project instructions, or skills. The instructions now
   say not to continue or answer the conversation above and to summarize it
   instead. The Claude Code transcript renderer is unchanged. Its closing
   line asks for an answer to the last user message, which is now the
   instruction to summarize.
5. **Chunk size.** `summarizer_chunk_bytes` deducts the base prompt, the
   instructions message, and the estimate's usual allowance for the system
   and instruction messages. That is 256 bytes more than before, because the
   instructions now count as a history message.

## Alternatives considered

- **Always summarize everything before a turn.** Simpler, and it always
  frees the most context. Rejected because the contract asks to keep recent
  exchanges where they fit, and a short latest exchange is cheap to keep.
- **Cut inside the latest turn, after a tool result.** Rejected because the
  boundary must precede a user message, so active history never starts
  inside a tool exchange (ADR-0041 decision 8). A long agentic turn has only
  one user message.
- **Lower the target, or plan for the real summary size.** The real size is
  known only after the summarizer requests. Planning for the largest
  accepted summary is conservative and needs no extra request.
- **Put the instructions in the system message instead of last.** Rejected
  for two reasons. The base prompt stays the request's fixed system text
  (ADR-0041), and every connection answers the last user message. On Claude
  Code, the transcript's closing line asks for an answer to that message.
- **Flatten the chunk into one quoted transcript message.** It could pass the
  16 KiB message limit, and it changes how tool results reach the plan route.
  Keeping the roles and adding the instructions last is enough to fix the
  fault.
- **Change the Claude Code renderer to add a summary mode.** Not needed once
  the last user message is the instruction. It would add a second render
  path to review.

## Consequences

- A session that fills its context through one long tool turn compacts
  before the next turn, and the next turn runs. After compaction, the active
  history can be the summary alone, followed by the new request.
- Keeping the latest exchange is rarer. A latest exchange larger than about
  60% of the trigger, less the fixed request parts and 8 KiB, is summarized.
- The summary of a long tool turn replaces its tool results. They stay in the
  journal, and the summary follows the same read-authority rule as before.
- A session already stuck by the old cutoff recovers on its next turn,
  because its kept request has no `LatestUserTurn` boundary.
- The summarizer request no longer carries the `Saved user preferences:`
  label, and its instructions are a few dozen bytes longer.
- Not verified: that any real model or connection, on any platform, now
  returns a summary rather than an answer. The tests use loopback and fake
  summarizers. The Windows failure that prompted this review was not
  reproduced, and its error text was not seen.
- Unchanged: mid-turn compaction does not exist, so a single turn can still
  outgrow its context (ADR-0123). Failed compaction attempts are still
  missing from session usage (ADR-0132).

## References

- [Context management](../context-management.md)
- [ADR-0041](0041-compact-active-context-with-readable-summaries.md)
- [ADR-0123](0123-explain-a-compaction-trigger-that-the-context-size-holds-down.md)
- [ADR-0132](0132-shorten-an-over-long-compaction-summary-once-and-name-each-compaction-failure.md)
- `crates/omgcode-core/src/context.rs`: `compact`, `Cutoff`, `summary_request`
- `crates/omgcode-app/src/chat/preflight.rs`: `pre_turn_cutoff`
