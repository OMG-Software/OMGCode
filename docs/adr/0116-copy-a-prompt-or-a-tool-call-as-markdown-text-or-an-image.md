# 0116: Copy a prompt or a tool call as Markdown, text, or an image

- Status: Accepted
- Date: 2026-11-29
- Implemented: version 0.77.0
- Amends: [ADR-0068](0068-name-replies-by-model-and-copy-them-as-markdown-text-or-image.md)
  for which cards have the copy buttons

## Context

A recorded assistant reply has three icon buttons under it: **Copy Markdown**,
**Copy text**, and **Copy image**
([ADR-0068](0068-name-replies-by-model-and-copy-them-as-markdown-text-or-image.md)).
The operator asked for the same buttons on the prompt card and on each tool
request card.

Facts established before the decision, on 2026-11-29:

- The buttons write to the clipboard only on a click, and nothing in the
  frontend reads it. **Copy image** repaints the card on a canvas from its
  computed layout, leaves out buttons and anything marked `data-capture="skip"`,
  and is bounded in size and text runs (`src/main/capture.ts`).
- A prompt is a message with the role `user`. It is shown as typed, in a text
  block, not rendered as Markdown.
- A tool call is one closed card holding its arguments, the output the model was
  shown, and the result ([ADR-0115](0115-put-each-tool-call-and-its-output-in-its-own-card-inside-the-tool-card.md)).
  What it holds is untrusted: arguments are model text, and output is file text,
  command output, or web text.
- A closed `details` element has no layout for its body, so a PNG of a closed card
  would hold only its summary. A control inside a `summary` is also awkward: a
  click on it toggles the card, and assistive technology does not expect controls
  there.

## Decision

1. **A prompt has the same three buttons.** They sit under its text, in a group
   named **Prompt actions**, and use the same icons, tooltips, accessible names,
   feedback, and styling as a reply's. A prompt is not rendered as Markdown, so
   **Copy Markdown** and **Copy text** write the same text: the prompt as typed,
   with bidirectional overrides as visible markers. They are both kept so the
   three cards offer the same controls.
2. **A tool call has the same three buttons at the end of its body.** They are in
   a group named **Tool call actions**, below the result, so they show while the
   card is open and a click on the summary only opens or closes it. The outer
   card that groups a turn's calls has none, and each call has its own.
3. **Each button copies what the card holds.**
   - **Copy Markdown** writes a heading with the tool name, then the arguments and
     the output each in a code fence, then the result. A fence is longer than any
     run of backticks in its text, so the text cannot end it. A tool name is put on
     one line so it cannot start a block of its own.
   - **Copy text** writes the tool name and arguments, the output, and the result
     row, without Markdown symbols. One final newline is dropped from each part, so
     the parts are one blank line apart.
   - **Copy image** paints the card. It is the card as open, so the image holds
     what the operator sees. The row is left out of the image.
   A part the call does not have, such as a request on an unloaded page, is left
   out.
4. **The texts come from the recorded entries.** They are built from the call's
   journal entries, not read back from the page, so they do not depend on whether
   a card is open or on how it is laid out. Both pass through the same rule as a
   reply's: bidirectional overrides become visible markers, and zero-width and
   other invisible characters are neither marked nor removed.
5. **Nothing else changes.** The clipboard is still write-only and written only on
   a click, no markup is parsed, no style is written, and the journals and the
   approval flow are unchanged. The image bounds are the ones that apply to a
   reply.

## Alternatives considered

- **Put the buttons in the closed card's summary.** They would be reachable
  without opening the card, but a control in a `summary` toggles the card when
  clicked, is announced badly, and crowds a line that already holds the tool, its
  arguments, the outcome, and the time. Rejected.
- **Open the card, paint it, and close it again on a click in the summary.** This
  hides the layout work behind a surprise and flickers the page. Rejected.
- **Read the text back from the rendered card.** The page can show the card
  closed, or cut at a scrolling block, so the copy would depend on state. Building
  it from the entries gives one result. Rejected.
- **Give the prompt a single copy button.** The operator asked for the same
  buttons, and one set of controls on three kinds of card is easier to learn.
  Rejected.
- **Copy the whole turn's calls from the outer card.** It was not asked for, and a
  turn can hold many outputs of up to 16 KiB each. Not done.

## Consequences

- A prompt's **Copy Markdown** and **Copy text** buttons write the same text.
- The buttons on a tool call show only when the card is open, so copying a call
  takes one more click than copying a reply.
- **Copy image** of a tool call is bounded like a reply's. A very long output is
  shown in a block that scrolls, and the image holds the part that is visible
  there, not all of its text.
- A tool call's copy can hold up to 16 KiB of output and 32 KiB of arguments.
- Not observed: a copy to the real clipboard in the desktop app. The behaviour is
  covered by unit and window tests with a stubbed clipboard, canvas, and layout,
  and the buttons were seen in the browser pane.

## References

- [Desktop interface](../desktop-interface.md), **Transcript**
- [ADR-0068](0068-name-replies-by-model-and-copy-them-as-markdown-text-or-image.md),
  [ADR-0115](0115-put-each-tool-call-and-its-output-in-its-own-card-inside-the-tool-card.md)
