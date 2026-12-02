# 0136: Group the settings window into six pages of cards

- Status: Accepted
- Date: 2026-12-02
- Amends: [ADR-0065](0065-redesign-the-desktop-windows-with-one-dark-theme-and-split-layouts.md)
  for the settings window's three sections, and
  [ADR-0080](0080-move-chat-budgets-to-settings-and-add-workspace-instructions.md)
  for where the chat defaults sit

## Context

The operator called the `settings` window "still awful" and asked for three
new designs that follow the OMG Software brand guide, then chose the first,
"Cards" (design A). Three sidebar sections held about a dozen jobs.
**Model** mixed the active connection, the connection list, the add form,
and the chat budgets. **Advanced** held toolchain profiles, toolchain
discovery, package-network profiles, container grants, and skills. A
workspace was one long flat column of rows, and most groups opened with a
paragraph of help, so the controls were hard to find.

The window's contracts constrain any layout. The webview has no authority:
each control sends identifiers and the revision, and Rust opens every
folder dialog and confirmation (ADR-0059, ADR-0060). The content security
policy allows no inline style, and one module writes the frontend's only
style, a listed size property (ADR-0101). Untrusted text reaches the page
only as text nodes with bidirectional controls neutralised. The theme
tokens are checked for contrast (ADR-0065, ADR-0095). A Deny, Ask, or Allow
control never marks Allow in the accent colour.

## Decision

1. The sidebar lists six pages under three uppercase group labels, after
   the OMGCode mark and **Settings**:
   - **Chat**: **Connections** and **Chat defaults**.
   - **Workspaces**: one entry per registered workspace, then **All
     workspaces**, which the window shows first. The chevron that collapses
     the workspace list stays.
   - **System**: **Toolchains**, **Skills**, and **Sandbox grants**.

   Each entry has a decorative icon; its label is its accessible name. The
   group labels are text, not controls. The revision and **Refresh** stay
   at the bottom.
2. Each page opens with a header: its group as an orange eyebrow, its title
   (the page's one `h2`), and one line of help. **All workspaces** and
   **Skills** also put their main button, **Register workspace…** or
   **Import skill…**, on the right; the other pages keep their buttons in
   their cards. The title can take focus but is not in the tab order:
   opening a workspace from a line on **All workspaces** replaces that
   line, so focus moves to the new page's title, as the approvals window
   does with its review title. Its
   contents are rounded cards on the window background, each with an
   uppercase `h3`. Longer help moves behind each card's existing
   information button, except where it is the one thing to know: where
   grants are unsupported, the card says so and offers no control at all.
3. A workspace's page opens with its folder and, on the right, the **Model
   tools** switch with its state in words. A **Permissions** card gives each
   preference an icon and one line saying what it covers, and keeps the
   existing Deny, Ask, and Allow control. Tool limits, toolchain profile
   switches, and web hosts sit in a darker panel under the row they narrow
   or extend. **Granted folders** and **Details** share a row of cards, the
   workspace's instructions have their own card, and **Remove workspace…**
   ends the page in a card with a dim red edge.
4. **Connections** outlines the active connection's card in the accent
   colour. **Chat defaults** splits into a **Budgets** card and a **Global
   instructions** card, followed by the **Git** commit identity card that
   ADR-0134 added under **Model**. The workspace **Git** preference is one
   more **Permissions** row. **All workspaces** lists each workspace on a
   line that opens its page.
5. On/off settings of a workspace draw as the brand's outlined switch: a
   native checkbox with `appearance: none`, an outlined track, and a knob
   that turns orange when on. The checkbox, its label, and its change
   handler are unchanged.
6. The stylesheet uses only existing tokens. The danger card's dim edge is
   `color-mix` of `--danger`, so no colour token is added. The sidebar
   starts 220 pixels wide instead of 190; its limits are unchanged.

No control, command, request field, confirmation, or draft rule changes.
Pages are display state, kept in memory like the sections were.

## Alternatives considered

- **Design B, a permission matrix.** One table of workspaces against
  permissions is compact, but a row of 18 small controls is hard to read,
  and the per-permission panels for hosts, tool limits, and toolchains have
  no place in it.
- **Design C, a native settings list.** Plain grouped rows match an
  operating system's settings, but they read as flat as the old window and
  keep the long help paragraphs.
- **Keep three sections and restyle them.** This leaves the mixed **Model**
  and **Advanced** sections, which were the main complaint.
- **A custom switch element with `role="switch"`.** It would need its own
  keyboard handling and tests; a styled checkbox keeps the native semantics
  the tests already drive.
- **A new colour token for the danger edge.** It would need its own contrast
  check for a decorative line; `color-mix` derives it from the checked one.

## Consequences

- Each job has its own page, and a workspace's permissions read as one card
  with their extensions beside them.
- Tests that navigated to **Model** or **Advanced** now open the page that
  holds the control. The checks of what the window types, sends, and
  disables cover every page.
- `advanced_section.ts` is now `system_section.ts`, and `ADVANCED_HELP` is
  replaced by `SYSTEM_HELP`, `TOOLCHAINS_PAGE_HELP`, and `GRANTS_PAGE_HELP`.
- The design was checked in the browser mock at 1100 by 800 and 600 by 600
  pixels, and every page at the narrowest content the navigation splitter
  allows (320 pixels), where cards and their panels keep to one column of
  the card's width and nothing scrolls sideways. The real shell's settings
  window, its native dialogs, and Linux were not observed with it.

## References

- [Desktop interface: settings window](../desktop-interface.md#settings-window)
- [ADR-0059](0059-configure-trusted-settings-in-an-isolated-desktop-settings-window.md),
  [ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md),
  [ADR-0071](0071-choose-the-provider-and-model-per-session-and-add-ollama-cloud.md),
  [ADR-0095](0095-use-the-omg-software-palette-and-omgcode-icons-in-the-desktop.md),
  [ADR-0101](0101-make-every-section-divider-movable.md)
