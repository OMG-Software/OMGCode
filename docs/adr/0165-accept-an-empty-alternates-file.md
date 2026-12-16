# 0165: Accept an empty alternates file

- Status: Accepted
- Date: 2026-12-16
- Amends: [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)
  (the layout checks refuse `objects/info/alternates`) and
  [ADR-0160](0160-diff-a-changed-file-against-head-wrap-viewer-lines-and-widen-the-side-panel.md)
  (a diff is `unavailable` when that file exists)

## Context

`gix` reads `objects/info/alternates` when it opens a repository and then
reads objects from every folder the file names. It has no switch to turn
that off, so the Git layout checks refused any repository with the file
(ADR-0133), and the **Diff** viewer answered `unavailable` for one
(ADR-0160).

Claude Code's sandbox creates empty files and folders in a repository's
`.git` so that a sandboxed command cannot create them there. One of them is
an empty `objects/info/alternates`. In a repository that Claude Code had
used, creating a session worktree from the desktop failed with
`git_refused`, "the repository layout is refused". The same check also
refuses that repository's model Git reads and the Git write tool.

The failure was reproduced with a copy of that repository's `.git`: the
in-process add and the confined worker both refused it, and both succeeded
once the empty file was accepted.

The alternates parser of `gix-odb` 0.88, which the pinned `gix` 0.91.0
uses (`gix_odb::alternate::parse`), skips empty lines and lines that start
with `#`, so a file with no bytes names no folder. A file with no bytes
names none under any parser, so the rule does not depend on that version.

## Decision

1. The layout checks accept `objects/info/alternates` when it is opened
   without following a link and its handle is a regular, non-reparse file
   with exactly one link and length 0. A link, a hard link (whose other
   name may lie outside the repository and be written after the check), a
   special entry, or a file with any content, including only a blank line
   or a comment, is still refused as "the repository uses alternate
   objects".
2. The **Diff** viewer's object check accepts an `alternates` entry that the
   broker lists as a file and reads, through its anchored handle with no
   link followed and as a single-link file, as empty. `gix`'s own list of alternate stores must still
   be empty. Anything else is still `unavailable` with the
   objects-outside note.

## Alternatives considered

- **Accept a file whose lines are all blank or comments.** That is what
  `gix` ignores today, but it ties the rule to one parser's details, which
  could change with an update. The sandbox leaves an empty file, so the
  narrower rule is enough.
- **Delete the empty file before opening.** That changes the operator's
  repository and would undo the other sandbox's protection.
- **Tell the operator to delete it.** The file comes back the next time
  that sandbox runs, and the error did not name it.

## Consequences

- Worktree creation, model Git reads and writes, the Git tab, and **Diff**
  work in a repository that holds an empty `alternates` file.
- The file can still be written after the check, as a missing one can be
  created. That race existed before. The confined worker's sandbox is the
  boundary for the model's reads and writes (ADR-0133), and the **Diff**
  viewer re-checks `gix`'s resolved alternate stores.
- A session worktree created by this or a later version, from a parent
  that still holds the empty file, cannot be removed by an earlier version:
  its worker refuses the parent before removal starts. Running this
  version again, or deleting the empty file, lets the removal finish.
- Unit tests cover an empty file for the reader, the worktree add, and the
  diff; a file with a blank line (reader) or a comment (diff), which is
  still refused; a hard link to an empty file outside the repository
  (reader); and a symbolic link to one (reader, Unix only).

## References

- [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)
- [ADR-0160](0160-diff-a-changed-file-against-head-wrap-viewer-lines-and-widen-the-side-panel.md)
- [ADR-0164](0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md)
