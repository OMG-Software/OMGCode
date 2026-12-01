# 0130: Return to a running session and start a session from a workspace row

- Status: Accepted
- Date: 2026-12-01

## Context

Two problems in the desktop `main` window:

1. An operator who left a session while its turn ran and came back saw the
   "Another process is writing this session" panel. `session_transcript`
   answers `busy` for any session whose turn runs in this service. On Windows
   the turn also holds a mandatory lock on the journal, so no other handle can
   read it (ADR-0044). The same return opened the transcript at its top, not
   at its newest message, because opening read one page and did not follow
   the end.
2. Starting a session in a known workspace needed the **New session** button
   and a pick in the dialog's Workspace list.

## Decision

1. The conversation pane keeps the transcript it last showed for each of the
   four most recently shown sessions, in memory only. When core answers
   `busy` for a session whose turn this window tracks (`ChatRunner.isActive`),
   the pane shows that transcript, the live preview after it, and a notice
   that the saved messages appear when the turn ends. Any other `busy`, any
   other failure, and a session never loaded in this window still show the
   failure panel. A read that succeeds replaces the kept transcript. The
   kept transcript is display state only: it is not an authority and is not
   written anywhere.
2. Opening a session without a search hit reads pages to the end, up to the
   existing 50-page bound, and follows the end until the operator scrolls
   up. A search hit still opens where the hit is. A longer transcript still
   offers **Load more**, after the 50th page.
3. Each workspace group row has a **New session in <folder>** icon button
   between its title and its session count. It opens the dialog with the
   workspace whose display text equals the group's folder text selected, when
   exactly one does. When no registered workspace has that text, the dialog says
   so and offers Settings. When more than one has it, which display text allows
   because it is lossy, the dialog says so and shows no form. Apart from the
   residual case under the alternatives below, it shows no form that could
   create a session in a workspace other than the row's. The button handles
   its own click and Enter or Space, so it does not toggle the row.

## Alternatives considered

- **Read the running journal.** Not possible on Windows while the turn holds
  its lock. Reading it on Linux would also show a record that is being
  written (`incomplete_tail`). Rejected.
- **Publish the running turn's entries from the turn thread.** It would show
  the prompt and tool calls as they happen. It changes the journal writer's
  contract and needs its own design and tests. Not done; a follow-up.
- **Match a group to a workspace by the identifier its journals recorded.** A
  group is keyed by a hash of the path a journal recorded, and the index holds
  each session's recorded workspace identifier, so the wire group could carry
  one. It is not a reliable link. A journal header always holds an identifier,
  and a session made without a registered workspace gets a random one. A
  workspace that is unregistered and registered again at the same folder gets a
  new identifier, so the rows of its older sessions would stop matching a
  workspace that is registered at that folder. Matching by identifier alone
  would refuse those rows, and matching by identifier with a fallback to text
  adds the wire change without removing the text case. Display text is used
  instead, and it needs no Rust or wire change. It counts only when exactly one
  registered workspace shows it, and it fails closed (no session is created) if
  the text differs, for example after a workspace folder moves.
- **Resolve a row whose workspace was unregistered.** If an unregistered
  workspace's folder text equals that of a different registered workspace, a
  row selects the registered one. Text is the folder path, so this needs two
  different paths with identical lossy text, such as names that differ only in
  invalid UTF-8 bytes. The dialog shows the selected workspace and its
  permissions, and the operator confirms with **Create**, so the residual case
  is accepted and recorded here.
- **Keep reading one page on open.** A session of more than 200 entries
  would open at its 200th entry, not its newest. Rejected.

## Consequences

- While a turn runs, a return shows the transcript from before the turn plus
  the live preview. It does not show the operator's prompt, tool calls, or
  tool results of the running turn. They appear when the turn ends, as they
  do for an operator who stays on the session.
- A load never stops inside a stored reply (ADR-0131): when the last entry it
  has read is a reply part and more entries follow, it reads on, up to four
  extra pages, so a reply that straddles the 50-page cap or a **Load more**
  page is one card and not two. A page holds up to 200 entries and 1 MiB of
  text, which is at least 64 parts of 16 KiB, so four extra pages cover the 129
  parts of the longest reply.
- Opening a long session reads up to 50 pages (10,000 entries) before it
  renders, as the reload after each turn already does.
- Only workspaces that already have sessions have a row, so only they have the
  button. The top **New session** button remains for the others.
- Tests cover the new behaviour, and three existing test files changed for the
  read-to-end open. The type check, Biome, and the Vitest suite passed. The
  running desktop was not observed, so how the button and the notice look and
  feel is unchecked.

## References

- [ADR-0044](0044-observe-journals-without-the-writer-lock-and-index-them-in-sqlite.md)
- [ADR-0072](0072-resize-and-collapse-the-main-window-panels-and-follow-the-transcript-end.md)
- [ADR-0120](0120-choose-the-model-connection-when-creating-a-desktop-session.md)
- [Desktop interface](../desktop-interface.md)
