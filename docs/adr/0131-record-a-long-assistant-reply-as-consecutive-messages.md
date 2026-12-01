# 0131: Record a long assistant reply as consecutive messages

- Status: Accepted
- Date: 2026-12-01
- Amends the 16 KiB message rule in the [session storage contract](../session-storage.md) for assistant replies, and resolves the limitation that [ADR-0129](0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md) recorded

## Context

A recorded message holds at most 16 KiB. A reply over it failed the turn with
`response_too_large` and was not recorded, even when the provider returned it
whole. At the old default of 1,024 output tokens that was out of reach. ADR-0129
raises the default to 256,000 output tokens, which can produce about a mebibyte
of text, so a long answer would be lost.

The 16 KiB figure is not one constant. It bounds a stored message, replay, the
prompt's history messages, the 80 KiB journal event, and each compaction chunk,
and compaction refuses any message larger than its chunk. The journal as a whole
holds 8 MiB and 10,000 events.

## Decision

An assistant reply longer than 16 KiB is recorded as consecutive assistant
messages. `SessionJournal::record_assistant_reply` cuts it at character
boundaries into the fewest parts of at most 16 KiB and records them back to
back. The parts' texts joined in order are the reply. Both chat paths use it,
the tool-enabled turn and the text-only turn. A reply of at most 16 KiB is one
message, recorded as before.

- Text that a model sends with tool calls is recorded the same way, and the
  turn's request history holds the same parts, because the prompt refuses a
  history message over 16 KiB. Before this record that text failed the turn at
  16 KiB, as a final reply did.
- The most a reply may hold is 2 MiB, which is 128 parts of ASCII text. A part
  ends on a character boundary, so three-byte characters give parts of 16,383
  bytes and a reply of 2 MiB can take 129. A longer reply fails
  the turn with `response_too_large` and none of it is recorded. Only a streamed
  reply can reach it, because a non-streamed provider response is bounded at
  1 MiB and a streamed one at 8 MiB.
- Room for every part, and for the terminal record that an active turn keeps in
  reserve, is checked before the first part is written. A reply that does not
  fit writes nothing and returns `LimitReached`, as one message does.
- Nothing else changes. A stored message, an event, a history message, and a
  compaction chunk are each still bounded as before. The journal's schema
  version stays 3, replay already accepts consecutive assistant messages, and an
  earlier build opens a journal that holds parts.
- The desktop `main` window joins consecutive assistant message entries into one
  reply card, so a long reply has one label, one set of copy buttons, and one
  Markdown rendering. A search hit on a later part scrolls to the joined card.
  The live preview stays at 16 KiB and is replaced by the recorded reply when the
  turn ends.
- The prompt sends the parts as consecutive assistant messages and does not join
  them. The history already holds consecutive user messages, because tool
  messages are sent as user text.

## Alternatives considered

- **Raise the stored message limit.** Every derived bound would move with it:
  the event limit, the prompt's per-message check, and the compaction chunk. A
  session with one long reply could not be compacted, so it could not continue.
  An earlier build would refuse the journal.
- **A separate, larger limit for assistant messages only.** It has the same
  event, prompt, chunk, and compatibility problems.
- **Cut the reply at 16 KiB and record a marker.** The turn would succeed, but
  the operator would lose the rest of an answer that they asked for.
- **Bound generation to 16 KiB.** A token is not a fixed number of bytes, so a
  token budget cannot guarantee a byte limit, and a small budget defeats the
  larger default.
- **Join the parts when the prompt is built.** It would send one message larger
  than the per-message bound that the prompt checks. It can be added later if a
  provider is found to reject consecutive assistant messages.

## Consequences

- A long reply uses one history message for each 16 KiB, up to 129. The history
  limit of 2,384 messages and the 128-message compaction chunk count messages as
  before, so a session with long replies reaches the history limit and compacts
  sooner.
- Text sent with tool calls adds history messages beyond the two for each call
  that a turn reserves when it starts. A turn whose rounds send very long text
  can therefore reach the history limit part-way. The prompt's history check
  then refuses the next request and the turn ends with an error; the journal
  stays consistent. This path was read from the code and not exercised.
- A reply of 2 MiB takes a quarter of the journal's 8 MiB. A session with several
  long replies fills its journal and needs a new session, as a full journal
  always has.
- A reply of control characters still fails when a 16 KiB part encodes to more
  than the 80 KiB event limit, as it did before. Such a reply is not text.
- A provider or local chat template that requires strictly alternating roles
  could refuse the next request after a reply that was recorded in parts. No
  such refusal was observed, and no real model produced a long reply here.
- Tests cover the journal, the tool-enabled and text-only turns, the CLI, the
  desktop events, and the transcript rendering. The running desktop was not
  observed with a long reply.

## References

[Session storage](../session-storage.md),
[desktop interface](../desktop-interface.md),
[ADR-0007](0007-store-session-journals-as-dated-jsonl.md),
[ADR-0072](0072-resize-and-collapse-the-main-window-panels-and-follow-the-transcript-end.md),
[ADR-0129](0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md).
