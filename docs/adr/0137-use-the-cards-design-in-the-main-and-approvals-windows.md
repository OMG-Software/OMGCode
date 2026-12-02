# 0137: Use the Cards design in the main and approvals windows

- Status: Accepted
- Date: 2026-12-02
- Amends: [ADR-0065](0065-redesign-the-desktop-windows-with-one-dark-theme-and-split-layouts.md)
  for how the `main` and `approvals` windows are drawn,
  [ADR-0068](0068-name-replies-by-model-and-copy-them-as-markdown-text-or-image.md)
  and [ADR-0117](0117-copy-a-prompt-or-a-tool-call-as-markdown-text-or-an-image.md)
  for where a prompt's and a reply's copy buttons sit, and extends
  [ADR-0136](0136-group-the-settings-window-into-six-pages-of-cards.md) to
  every window

## Context

ADR-0136 redrew the `settings` window in the "Cards" design the operator
chose: rounded cards with uppercase grey headings, an orange eyebrow over
each page title, icon tiles, darker inset panels, grouped navigation rows,
the brand's outlined switch, and a tray for the Deny, Ask, and Allow
control. The `main` and `approvals` windows still used the earlier flat
style, so the three windows no longer looked like one application.

The settings window's builders lived in `src/settings/parts.ts` and
`src/settings/nav.ts`, and its rules in `settings.css`. The settings bundle
may not import `main/` code, and each window keeps its own stylesheet, so
copying the rules would let the windows drift apart.

The contracts of ADR-0136 still hold: the webview has no authority, the
content security policy allows no inline style, one module writes the only
style (ADR-0101), untrusted text reaches the page only as text nodes, the
theme tokens are checked for contrast, and Allow is never drawn in the
accent colour.

## Decision

1. The design's shared parts move out of the settings window.
   `src/ui/cards.ts` builds the page header (`pageHead`), the icon tile
   (`tile`), the card (`card`), and the navigation row (`navEntry`) from
   elements and text nodes. `src/styles/cards.css` holds their rules, the
   uppercase card title, the card grid, a generic darker `inset` panel, and
   the outlined switch. Each window stylesheet imports `tokens.css`, then
   `cards.css`, then its own rules, so a window rule wins at equal
   specificity and each window's own `[hidden]` rule still hides a card or
   row. The card radii (14 and 12 pixels) become `:root` tokens, and the
   segmented control's base rule in `tokens.css` becomes the darker tray of
   separate rounded choices. The settings window imports these and looks
   the same.
2. The `main` window:
   - The sessions panel's **Approvals** and **Settings** rows become
     navigation rows led by an icon. A workspace group shows a chevron that
     turns when the group is collapsed, instead of a `+` or `-` sign, and
     session rows and search hits are rounded.
   - The conversation header puts an orange **Session** eyebrow over the
     title, and the empty pane shows a large tile over its one line.
   - Messages, replies, tool cards, the summary block, the chat settings and
     skills menus, and the new-session dialog have the cards' rounder
     corners; the dialog opens with a page header whose eyebrow is
     **Sessions**.
   - **Auto-compact** and **Enter to send** draw as the outlined switch.
   - A prompt's and a reply's three copy buttons move from a row under the
     text into the card's header, left of the time, and show only while the
     pointer is over the card or focus is inside it. They are hidden by
     opacity alone, so they stay in the tab order and appear when one takes
     focus, and a device that cannot hover shows them always. The header
     stays one text line tall. A tool call card keeps its buttons at the end
     of its open body (ADR-0117), because its time is in the `<summary>`,
     where a click opens or closes the card.
   - Right-hand panel titles are uppercase card titles, and process entries,
     web entries, and the context totals sit in darker inset panels.
3. The `approvals` window:
   - The queue is drawn like the settings navigation: rounded rows on a
     panel, each led by a decorative tile with its operation's icon, and the
     row under review has an orange edge and tile. A row wraps: when its
     text would be narrower than 110 pixels, the countdown or state moves to
     a line of its own at the right. At the queue's 200-pixel minimum the
     tile, the countdown, and the gaps otherwise left the text 26 pixels,
     the summary none, and the operation drawn over the countdown. An empty
     tab shows a large tile over its one line.
   - The review opens with a page header: a **Review** eyebrow, the
     operation as the title, the tool under it, and the status chip on the
     right. The request fields are one **Request** card, each change is a
     card with its line difference in a darker panel, **Technical details**
     is a card, and the decision bar is a card whose top corners are
     rounded.
4. Only fixed text the window writes is uppercase: card headings and
   eyebrows, as the settings navigation's group labels already were. A
   workspace folder, a session title, a tool name, and other recorded text
   keep their case.
5. The sessions panel's brand keeps its 15-pixel name and 18-pixel mark. At
   the settings window's 16 and 24 pixels, **New session** wrapped under the
   brand at the panel's default 260 pixels. The approvals header uses the
   settings size.
6. The sessions panel's header is one column as wide as the panel. Its
   implicit `auto` column grew to the search field's own width and pushed
   the **View** menu 47 pixels past the panel at its 200-pixel minimum, in
   the old style too.

No control, command, request field, confirmation, approval rule,
permission, or keyboard behaviour changes. No colour token is added, and no
style is written.

## Alternatives considered

- **Copy the settings rules into `main.css` and `approvals.css`.** It keeps
  each window self-contained, but three copies of the same card drift apart
  with the next change.
- **Put the shared rules in `tokens.css`.** It is already imported
  everywhere, but it holds the theme and the base controls; the design's
  layout pieces are easier to find and change in their own module.
- **Uppercase the session tree's folder labels like the settings group
  labels.** A folder label is recorded text, and changing its case changes
  how a case-sensitive path reads.
- **The settings brand size in the sessions panel.** It wraps **New
  session** under the brand at the default width.
- **Hide the copy buttons with `visibility` or `display`.** Either takes
  them out of the tab order, so a keyboard user could not reach them without
  a pointer.
- **Put a tool call's copy buttons in its summary too.** A click there opens
  or closes the card, and controls inside a `<summary>` are hard to operate
  and announce, which is why ADR-0117 kept them in the body.
- **Hide the queue tiles in a narrow queue.** It gives the text the most
  room, but it needs a container query, which no window uses yet, and the
  rows would change shape at one width instead of wrapping where each row's
  own text runs out.
- **Leave the 200-pixel header overflow for later.** It was there before
  this change, but the restyle already changed that header, and the fix is
  one rule.

## Consequences

- One builder and one rule set draw cards, headers, tiles, navigation rows,
  and switches in every window, and the settings window's own files shrink.
- The settings window was checked unchanged by comparing 53 computed
  properties of every element on all eight of its pages, at 1400 by 860
  pixels, against the build before this change, with running transitions
  finished first.
- `tests/cards.test.ts` covers the builders, the stylesheet order, the
  hidden rule for each shared class in each window, the tray, Allow never in
  the accent colour, and the main window's new parts; `tests/approvals.test.ts`
  covers the queue tiles and the review header and cards; and
  `tests/reply_actions.test.ts` covers the copy buttons' place in the header
  and that they appear when focus moves into them.
- The design was checked in the browser mock at 1400 by 860, 1000 by 600,
  and 800 by 560 pixels for `main`, with every splitter at its minimum and
  each right-hand tab at 240 pixels; at 1000 by 600, 740 by 560, and 700 by
  560 for `approvals`, with the queue at 200 and the review at 280, and
  stacked at 96 and 160; and at 800 by 560 for `settings` with the
  navigation at 150 and 420 on every page. Nothing scrolls sideways except
  the right-hand panel's tab strip, which needs 324 pixels for its six
  labels and scrolled the same way before. That check looked for sideways
  scrolling only and missed the queue rows' squeezed text, which a review
  found. Once rows wrapped, the mock showed, at the queue's 200-pixel
  minimum, each operation and 40 to 46 pixels of its summary beside the
  tile, with nothing overlapping. A pending row stays on one line from 296
  pixels, so the 300-pixel default is unchanged. The real shell, its
  native dialogs, and Linux were not observed with it.

## References

- [Desktop interface: appearance](../desktop-interface.md#appearance)
- [Desktop interface: approvals](../desktop-interface.md#approvals)
- [ADR-0065](0065-redesign-the-desktop-windows-with-one-dark-theme-and-split-layouts.md),
  [ADR-0095](0095-use-the-omg-software-palette-and-omgcode-icons-in-the-desktop.md),
  [ADR-0101](0101-make-every-section-divider-movable.md),
  [ADR-0136](0136-group-the-settings-window-into-six-pages-of-cards.md)
