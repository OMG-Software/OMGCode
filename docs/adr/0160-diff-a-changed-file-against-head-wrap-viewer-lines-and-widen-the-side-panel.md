# 0160: Diff a changed file against HEAD, wrap viewer lines, and widen the side panel

- Status: Accepted
- Date: 2026-12-15

## Context

The operator asked for four changes to the `main` window:

- The right-hand panel stopped at 720 pixels (ADR-0072). They want to widen
  it as far as they like.
- The Git tab's file menu (ADR-0155) should offer a diff view that shows the
  file in the viewer with added and removed lines highlighted in green and
  red, in colours that people with colour blindness can tell apart.
- The diff view should offer stacked and side-by-side layouts.
- The viewer and the diff view should offer line wrapping, and a wrapped
  line should show a small mark at the end of each row it continues past.

The Git tab reads the status in process with `gix` and runs no program
(ADR-0085). The viewer shows at most 1 MiB of a file read through the broker
and renders nothing (ADR-0155). The webview has no authority, writes no style
except listed section sizes (ADR-0101), and its content security policy
allows no `data:` image.

## Decision

1. **The side panel has no width limit of its own.** Its maximum is the
   largest section size the frontend writes, 16,384 pixels. The existing
   rules still bound it: the conversation keeps 360 pixels, and the sessions
   panel narrows to its 200-pixel minimum or, when the operator collapses it,
   to its rail. The sessions panel keeps its 480-pixel maximum.
2. **One `main` command compares a file with `HEAD`.**
   `workspace_file_diff` takes the session identifier and the file's relative
   name components, as `workspace_file_view` does, and Rust resolves the
   session's registered workspace and releases the settings lock first.
   - The working file is read through the broker exactly as **View** reads
     it: at most 1 MiB, no link, no special or multiply linked file, nothing
     outside the workspace, and not the `.OMGCode` store.
   - The `HEAD` version is read in process by `gix` from the repository that
     the Git tab opens: the same anchored `.git/HEAD` check, isolated options
     with no repository configuration sections, and only the plain
     `<workspace>/.git` repository. No program runs. The commit's tree entry
     must be a regular or executable file; its blob is read only when it is
     at most 1 MiB, and its stored bytes are compared, with no attribute,
     filter, or diff driver.
   - The blob must come from the workspace's own object store. Before it is
     read, `.git/objects` is checked through the anchored workspace handle,
     which follows no link. A repository with an `objects/info/alternates`
     file, or one `gix` reports alternate stores for, is `unavailable`.
     `.git/objects`, its `pack` folder, and the blob's loose folder must be
     folders, not links, and every pack file and the blob's loose file must be
     an ordinary single-link file. A repository whose objects are hard links,
     such as a local clone made with them, is therefore `unavailable` too. A
     folder with more than 512 entries cannot be checked and is refused.
   - No entry at the path, or a branch with no commit, means the file is new:
     every line is added.
   - Lines are compared with `gix`'s built-in histogram diff, which the
     model's `workspace_git_read` diff already uses. No dependency is added.
   - When the `HEAD` version holds no CR and the working file has CRLF
     endings, the working file is compared as LF and the answer says so, so a
     checkout that converts line endings does not show every line changed.
   - The answer is a state (`text`, `binary`, `too_large`, `not_repository`,
     or `unavailable` with a fixed note), both texts, and runs of `same`,
     `removed`, and `added` lines. The webview splits the texts into lines,
     checks that the runs add up to both texts' line counts, and refuses the
     answer otherwise.
   - The command is in the `main` window policy and capability only. It is
     not a model action, is not journaled, needs no `read` preference, and
     grants nothing, as **View** does. A review session has no registered
     workspace and is refused.
3. **The Git tab's menu adds Diff.** It sits after **View** on every
   openable Git row. The Files tab's menu is unchanged, and Enter or a
   double-click on a row still views the file.
4. **The viewer draws lines, not one text node.** Each line is its own text
   node in a numbered table row, so links, markup, and styles in the file are
   still text. The diff view draws the comparison:
   - **Stacked:** both line numbers, a sign, and the text, in order.
   - **Side by side:** the `HEAD` version on the left and the working file on
     the right. Unchanged lines face each other; in each block of changes the
     removed lines pair in order with the added ones, and the longer side's
     extra lines face an empty cell.
   - A changed line has a tinted background, a coloured `+` or `−` sign, and a
     coloured bar at its start, and a screen reader hears "Added" or
     "Removed" before it. Colour is never the only cue.
   - The colours are a bluish green (`#3fd9b4` on `#10413a`) and a vermilion
     red (`#fb6a56` on `#461410`). `tests/tokens.test.ts` simulates
     deuteranopia and protanopia with the Machado, Oliveira, and Fernandes
     (2009) matrices and requires a CIE76 difference of at least 15 between
     the two tints and 25 between the two signs, and WCAG AA contrast for
     text on each tint.
   - The header shows the added and removed counts and notes a new file,
     converted line endings, or no changes.
5. **Wrap lines** is a toggle in both views. Without it a long line scrolls
   sideways. With it the line wraps, and a `↩` mark sits in the line's right
   padding at the end of each visual row the line continues past. The marks
   are text, hidden from assistive technology and not selectable. They are
   measured after layout, in one read pass and one write pass, and redrawn
   when the view's width changes. The wrap choice and the diff layout carry
   over to the next file the viewer opens, so closing the viewer keeps them;
   they last until the `main` window closes or reloads, and nothing is
   stored.
6. **Large files stay responsive.** At most 20,000 rows are drawn. A longer
   file in **View** is one text node without numbers or marks, as before, and
   a longer comparison shows its first 20,000 rows and says so.

## Alternatives considered

- **Compute the line diff in the webview.** It would need a new frontend
  dependency or a hand-written diff, and the webview would decide what
  changed. Rust already has a reviewed diff in `gix`.
- **Return unified-diff text and parse it in the webview.** Hunks alone do
  not show the whole file, and parsing text with `+` and `-` prefixes is
  more fragile than two texts and counted runs.
- **Run `git diff`.** That runs a program whose behaviour the repository's
  configuration can change, which ADR-0085 rules out.
- **Compare with the index, or offer staged and unstaged diffs separately.**
  One comparison with `HEAD` shows everything a commit would change in the
  file and needs one read of the object store. Separate views can be added
  later.
- **Blue and orange.** That is the usual colour-blind-safe pair, but the
  operator asked for green and red, and orange already marks actions in this
  theme. A bluish green and a vermilion red, with signs and bars, meet the
  request and the simulation bounds.
- **Draw the wrap marks with CSS alone.** A `data:` image is refused by the
  content security policy, and a pseudo-element can repeat a glyph only a
  fixed number of times. Measuring each line gives one mark per wrapped row
  with no limit.
- **Read through the object store as the status run does.** An
  `objects/info/alternates` entry, a linked object folder, or a linked pack
  could then show a blob from another repository on the host. The status run
  only lists paths, but the diff shows bytes, which would disclose host data
  the workspace was not granted.
- **Remove the side panel's minimum for the conversation as well.** The
  composer needs its width; the operator can still collapse the sessions
  panel for more room.

## Consequences

- The `main` window has 47 commands and the shell 106.
  `workspace_file_diff` returns at most 2 MiB of file text, from one file the
  operator chose, and starts nothing.
- The webview now receives a file's committed text as well as its working
  text. Both are shown as text nodes. The status run (ADR-0085) may still
  read an alternate object store outside the workspace to decide which paths
  to list, but the diff shows bytes, so it reads only objects whose files are
  inside `.git/objects`. A loose tree or commit is not checked by name: it
  only chooses which blob is read, and the shown bytes always come from a
  pack or loose file inside the workspace. The check and the read are
  separate steps, so a writer that swaps an object file between them is not
  detected.
- The two reads happen at different moments, so a file or commit that
  changes between them is compared as found. The comparison is display only.
- Deleted files still offer no menu, so they cannot be diffed yet.
- Observed:
  - Core tests cover the line runs, a changed final newline, CRLF
    normalization, binary and oversized sides, nested paths, a link or folder
    in `HEAD`, a branch with no commit, and a refused alternate store,
    linked or hard-linked loose object, linked pack, and linked object
    folder.
  - App tests through `DesktopService` cover a changed, an unchanged, and a
    new file in a real repository made with `gix`, a folder that is not a
    repository, a binary side, refusals, and a link.
  - Frontend tests cover the menu, both layouts, the states and notes, an
    answer whose runs do not add up, the row cap, the wrap toggle and marks
    with a faked layout, the side panel's width past 720 pixels, the colour
    simulation, and the mock.
  - In the browser mock at 1,600 by 900, the side panel reached 1,038 pixels,
    both layouts drew, and a wrapped line showed its mark.
- Not observed:
  - The desktop crate was not built locally for lack of GTK and WebKit
    development packages, so its handler, policy, and layer tests run only in
    CI.
  - No diff was opened in the running desktop application, and the Windows
    path has not run.

## References

- [ADR-0072](0072-resize-and-collapse-the-main-window-panels-and-follow-the-transcript-end.md)
- [ADR-0085](0085-read-git-status-with-gix-without-running-programs.md)
- [ADR-0101](0101-make-every-section-divider-movable.md)
- [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)
- [ADR-0155](0155-view-a-workspace-file-and-open-it-with-an-installed-application.md)
- [Desktop interface](../desktop-interface.md#viewing-and-opening-a-file)
- Machado, G. M., Oliveira, M. M., and Fernandes, L. A. F. (2009). A
  physiologically-based model for simulation of color vision deficiency.
  IEEE Transactions on Visualization and Computer Graphics, 15(6).
