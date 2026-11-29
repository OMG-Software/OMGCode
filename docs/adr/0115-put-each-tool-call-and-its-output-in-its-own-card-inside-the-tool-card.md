# 0115: Put each tool call and its output in its own card inside the tool card

- Status: Accepted
- Date: 2026-11-29
- Implemented: version 0.77.0
- Amends: [ADR-0112](0112-group-tool-calls-in-a-closed-card-and-default-the-turn-timeout-to-300-seconds.md)
  decisions 1 and 2

## Context

The operator used the closed tool card of ADR-0112 and reported that it worked
but not as intended. The tool's output was not in the card, and where several
tools were called, each call should have its own card inside one large closed
card.

Facts established before the decision, on 2026-11-29:

- For each call the journal records three entries: `tool.requested`, then
  `tool.completed`, then a message whose role is `tool` and whose source is the
  core, which holds the exact output text the model was shown. All three carry
  the call identifier. A request manifest sits between one round of calls and the
  next.
- ADR-0112 ended a run at any message, so the output message ended every card
  and showed as its own `Tool` bubble between two cards. This is what the
  operator saw, and it was seen again in the browser pane with the mock backend.
- Inside the card each request, result, and output were separate rows, so a call
  was not one thing.
- A tool message is at most 16 KiB, and a turn may make up to 256 calls.

## Decision

1. **The output is part of the run.** A tool entry is a request, a result, or a
   message whose role is `tool`. A run starts at a tool entry and continues
   through further tool entries and the request manifests between them. A message
   from the assistant or the operator, a turn note, or any other entry ends it,
   and a manifest after the last tool entry stays outside, as before.
2. **Each call is a closed card inside the closed outer card.** The entries of
   one call are found by call identifier, wherever they sit in the run, and shown
   as one card at the place of the call's first entry. A request manifest between
   calls stays a thin line in the outer card. An output with no call identifier is
   a call of its own. Order is otherwise unchanged.
3. **A call card shows what the operator needs, and nothing opens by itself.**
   Its summary has the tool name, the one-line argument preview, and the outcome,
   in red when the call failed or was denied. Its body has the full arguments, the
   output, and the result row. The output is text in a block that wraps and
   scrolls at 240 pixels. A call whose request is on an earlier page shows
   "Tool call" with no name.
4. **The outer summary counts calls.** It counts distinct calls, not entries, and
   "not succeeded" counts calls whose result was not `succeeded`.
5. **A search hit opens what contains it.** A hit on an output opens the outer
   card and the call card. A hit on a request opens the outer card and that call
   card, because the hit is the call.
6. **This is presentation only.** The journals, approvals, the action journal, the
   **Processes** and **Web** tabs, and every string's handling are unchanged. All
   text is still set as text, and no card state is stored.

## Alternatives considered

- **Leave the output outside the card.** It is the largest part of a call and
  was the clutter the card was meant to hide. Rejected.
- **A flat list of rows in the outer card.** This keeps a call's request, result,
  and output apart, and the operator asked for a card per call. Rejected.
- **Open the call card, or show a preview of the output, in the summary.** An
  output can be 16 KiB of file text. A closed summary of tool, arguments, and
  outcome is what is wanted at a glance. Rejected.
- **Match a call's entries only when they are next to each other.** The journal
  records them in order today, but nothing requires it, and a call split by a
  page boundary would show in two cards. Matching by call identifier does not
  depend on order. Rejected.

## Consequences

- A turn with many calls shows one line. Reading an output takes two clicks, one
  for the outer card and one for the call.
- The output text is still in the page when its card is closed, as the bubble
  was, so the page is no smaller. A very large transcript is no worse.
- A call whose three entries are on different pages is one card once the pages
  load, and shows only the loaded parts until then.
- Not observed: a real model's turn in the desktop app. The behaviour is covered
  by unit and window tests with a fake IPC and was seen in the browser pane with
  the mock backend.

## References

- [Desktop interface](../desktop-interface.md), **Transcript**
- [Session storage](../session-storage.md), tool events
- [ADR-0112](0112-group-tool-calls-in-a-closed-card-and-default-the-turn-timeout-to-300-seconds.md)
