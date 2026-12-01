# 0112: Group tool calls in a closed card and default the turn timeout to 300 seconds

- Status: Accepted, amended by [ADR-0116](0116-put-each-tool-call-and-its-output-in-its-own-card-inside-the-tool-card.md)
  decisions 1 and 2, which add the tool output and a card for each call, and by
  [ADR-0129](0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md),
  which raises the default timeout to 1800 seconds
- Date: 2026-11-29
- Implemented: version 0.75.0
- Amends: [ADR-0077](0077-configure-the-tool-enabled-turn-timeout.md) for the
  default, and [ADR-0065](0065-redesign-the-desktop-windows-with-one-dark-theme-and-split-layouts.md)
  for how the `main` window shows tool rows

## Context

The operator asked for two changes while chatting with a model that uses
tools:

1. Every tool request and result was a row of its own in the transcript. The
   information is useful, but a turn that makes several calls put a long run
   of rows between the operator's prompt and the model's reply, which blurred
   the two texts.
2. A tool-enabled turn stopped after 120 seconds, which was too short.

Facts established before the decision, on 2026-11-29:

- The journal records, for one turn, a `turn_started` entry, a
  `request_manifest` before each model request, a `tool_requested` and a
  `tool_completed` entry for each call, and the reply message. A manifest sits
  between one round of calls and the next, so tool entries are never adjacent
  when a turn makes more than one round.
- The turn timeout was already a saved setting. **Tool-enabled turn timeout
  (seconds)** in the `settings` window's chat defaults and `chat
  --turn-timeout-seconds` on the CLI accept 1 to 3600, and a saved value
  overrides the built-in default
  ([ADR-0077](0077-configure-the-tool-enabled-turn-timeout.md),
  [ADR-0080](0080-move-chat-budgets-to-settings-and-add-workspace-instructions.md)).
  Only the built-in default, which applies where nothing is saved, was 120.
- A ChatGPT plan request may take 120 seconds on its own
  ([ADR-0093](0093-sign-in-with-chatgpt-and-use-the-plan-through-the-responses-api.md)),
  so with a 120-second turn default a second request of a plan turn could
  not finish.
- The transcript is rebuilt from the loaded entries on every render, and
  pages of at most 200 entries can split a request from its result.

## Decision

1. **A run of tool activity is one closed card.** The `main` window shows the
   entries from a tool request or result to the last tool entry before any
   other entry as one `details` element, closed by default. A run continues
   through further tool entries and through the request manifests between
   them. A message, a turn note, or any other entry ends it, and a manifest
   after the last tool entry stays outside, because it belongs to the request
   that produces the next reply. Entries are never reordered, so a model that
   speaks between calls gives one card before its message and one after.
2. **A closed card hides no problem.** Its summary shows the number of calls,
   up to four distinct tool names and a count of the rest, and, when a call
   failed or was denied, how many calls did not succeed. Inside, every call
   keeps the row it had, so a request still opens to its full arguments.
3. **Nothing about a card is stored.** Whether a card is open is not kept, and
   a reload closes every card. The frontend may not use web storage
   ([ADR-0062](0062-send-the-desktop-message-on-enter-as-a-saved-chat-preference.md)),
   and the journals gain no field. A search hit inside a closed card opens
   that card and the cards around it, so the highlighted entry is visible.
4. **The grouping is presentation only.** It reads the same entries, renders
   every string as text through the same helpers as before, writes no style,
   and grants no authority. Approvals, the action journal, the **Processes**
   and **Web** tabs, and the recorded entries are unchanged.
5. **The built-in turn timeout is 300 seconds.** `DEFAULT_TURN_TIMEOUT_SECONDS`
   is 300, and a preferences file or a chat request that omits the value reads
   300. The accepted range, 1 to 3600, and the setting are unchanged. A value
   the operator saved, including 120, is kept: nothing can tell a saved 120
   from a default that was written out, and raising a saved limit would
   override a choice. The documentation says to change it in the settings
   window.

## Alternatives considered

- **One card for the whole turn, hoisting every call to the first.** This
  gives the fewest cards, but it reorders the record when the model speaks
  between calls, so a reply could appear to precede the calls it describes.
  Rejected; a run keeps the order.
- **Group only adjacent tool entries.** A manifest sits between every round,
  so each call would be its own card and nothing would be saved. Rejected.
- **Hide the manifest lines entirely.** They show which tools a request
  offered, which the operator may want, and hiding a record is a larger change
  than grouping it. Manifests between calls move into the card; the others
  stay as they were.
- **Open the card while a turn runs, or remember which cards are open.** The
  transcript shows the saved journal only when a turn settles, so there is
  nothing to open earlier, and remembering needs storage the frontend may not
  use. Rejected.
- **Raise a saved 120 to 300 on load.** Rejected for the reason in decision 5.
- **A larger default, or no deadline.** The deadline is also the operator's
  limit on a runaway turn, and 3600 seconds stays available. Five minutes
  gives a multi-step turn more room than two without making the limit
  nominal, but it does not guarantee that a long plan turn fits.
- **A separate setting for tool turns.** The existing setting already is the
  timeout of tool-enabled turns; a second one would split a limit that the
  turn checks once.

## Consequences

- A prompt and its reply are no longer separated by a list of rows. Seeing
  the calls takes one click, and a failure is visible without it.
- A turn can run for five minutes by default before it stops, so a stuck
  model request holds the session longer. Cancelling interrupts a model
  request at once, but a read, list, or edit tool call already in progress is
  not interruptible, so the turn ends only after that call finishes.
- The higher default permits longer plan turns, which eases the limit that
  ADR-0093 described, but it does not guarantee that they fit: three
  sequential plan requests of 120 seconds each need 360 seconds, more than
  300. The turn deadline is still checked between operations, so one slow
  request can end a turn whose setting is shorter.
- An operator whose saved value is 120 must raise it in the settings window.
- Not observed: the card in a running application with a real model. The
  behaviour is covered by unit and window tests with a fake IPC, and the
  bundle checks pass.

## References

- [Desktop interface](../desktop-interface.md), **Transcript** and
  **Tool-enabled turn timeout (seconds)**
- [ADR-0077](0077-configure-the-tool-enabled-turn-timeout.md),
  [ADR-0093](0093-sign-in-with-chatgpt-and-use-the-plan-through-the-responses-api.md)
