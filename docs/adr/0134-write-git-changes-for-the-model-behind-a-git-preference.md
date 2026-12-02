# 0134: Write Git changes for the model behind a Git preference

- Status: Accepted
- Date: 2026-12-02
- Builds on: [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)
  (confined Git worker), [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)
  (deny, prompt, or allow), [ADR-0119](0119-set-default-permissions-for-new-workspaces.md)
  (defaults for new registrations)

## Context

The operator asked for Git tools that change a repository without a shell or
a `git` process, controlled by their own workspace preference. ADR-0133 added
reading in a confined worker. This record adds writing: staging, commits, and
branches. Session worktrees are a later record, and network operations later
still.

`gix` 0.91 offers the parts for these writes, observed in its sources: blob
and tree writing, an index file written through a lock file and a rename, a
commit write whose reference update is a compare-and-swap, and reference
edits with an expected previous value. It runs no hook, signs nothing, and
starts no program unless a filter driver is configured, and the isolated open
of ADR-0085 knows none. It has no safe checkout into a worktree that already
has files: its checkout truncates existing files without checking them. It
has no `add` command; staging is built from the parts.

Two facts follow from rejecting the repository's configuration:

1. **No identity.** `gix` takes the author and committer from `user.*` and
   `committer.*`, which the open drops. A commit or reflog entry written
   without a signature fails.
2. **No conversion settings.** Without `core.autocrlf` and `core.eol`, a
   Windows checkout with CRLF line ends would be staged as CRLF into a
   repository whose blobs are LF, and every line would change.

The [security rules](../security-coding-rules.md#git-and-credentials) require
an unsupported required filter to fail explicitly rather than change stored
content.

## Decision

1. **A `git` preference.** Each workspace gains a `git` preference of `deny`,
   `prompt`, or `allow`, shown as **Git** in workspace settings. A new
   registration starts at `prompt` (**Ask**). An existing registration has no
   saved value and reads as `deny`, so it keeps its saved behaviour
   (ADR-0119). `git` controls only the write tool; `workspace_git_read` still
   follows `read`. Changing it needs no confirmation (ADR-0115).
2. **One write tool.** Chat offers `workspace_git_write` when `model_tools` is
   on, `git` is not `deny`, `read` and `write` are not `deny`, and the Git
   worker is available (ADR-0133). Its `operation` is one of:
   - `stage`: one to 64 workspace-relative `paths`. Each names a regular file
     or symbolic link, or a path that the index has and the worktree no longer
     has, which stages its removal. Directories, `.git`, `.OMGCode`, and
     submodule entries are refused.
   - `unstage`: one to 64 `paths`, each reset to its `HEAD` entry or removed
     from the index when `HEAD` has none.
   - `commit`: a `message` of 1 to 4,000 characters, committing the index on
     the current branch, or as the first commit of an unborn branch. A
     detached `HEAD` is refused.
   - `branch_create`: a `branch` name, valid under Git's reference rules, and
     an optional `revision` (default `HEAD`). An existing branch is refused.
   - `branch_delete`: a `branch` that is not checked out and whose tip is
     reachable from `HEAD`, like `git branch -d`.
   There is no switch, checkout, reset, merge, rebase, tag, or stash
   operation. With it, the offered tool count reaches 12, the existing limit.
3. **Prepare, then apply.** Each call runs the worker twice. A `prepare` run
   reads the state the operation depends on and returns it as expectations:
   the blob id of each path to stage and the index entry it replaces, the
   `HEAD` commit and index tree for a commit, the target commit for a branch.
   The approval digest binds the session, workspace, operation, arguments, and
   those expectations. The `apply` run is given the expectations and refuses
   with `git_changed` when any differs, so an approval never covers content
   that changed after it was reviewed. Under `allow` the same two runs happen
   without an approval. No settings lock is held while either run works; the
   settings revision must be the same before the gate as when `prepare`
   started. A rejected `apply` may leave blobs that nothing references, which
   Git's own garbage collection removes.
4. **A new approval kind.** `prompt` uses a single-use approval of the new
   operation `git_write`. Its review shows the operation, the arguments, and
   what `prepare` found: the paths and their sizes, or the commit's parent,
   staged paths, and message, or the branch and its target. The digest binds
   repository state, so a review cannot reproduce it from the arguments
   alone: the reviewer runs `prepare` again in the same confined worker,
   never in the desktop or CLI process, for at most four recorded candidates.
   A review with no worker program finds nothing; one whose worker cannot
   run, or whose repository changed, is stale.
5. **A confined write worker.** The same `omgcode git-worker` runs both
   steps, with the wire version raised to 2 and the request limit raised from
   8 KiB to 512 KiB, which a 64-path `apply` with its expectations needs. A
   write run keeps the read
   run's limits and confinement, except that the repository's Git folder and
   common folder are writable; the worktree stays read-only on Linux. On
   Windows the workspace container already has read and write on the
   workspace from registration (ADR-0107). Index, reference, and object
   writes use `gix`'s lock files and renames. A held lock fails the call with
   `git_locked`; nothing waits.
6. **Conversion settings read as values.** The worker reads `core.autocrlf`,
   `core.eol`, `core.filemode`, `core.symlinks`, and `core.ignorecase` from
   the repository's own `config` (and `config.worktree` when
   `extensions.worktreeConfig` is set) as plain values, with no include, and
   gives them to the open as overrides. No other key is read. Staging applies
   `.gitattributes` `text` and `eol` through `gix`'s pipeline. A path whose
   attributes name any `filter` driver, or a `working-tree-encoding`, is
   refused with `git_filter_unsupported`. A staged file is at most 32 MiB,
   and one call stages at most 128 MiB of distinct paths.
7. **An OMGCode commit identity.** The control store keeps one application
   commit identity: a name of 1 to 128 characters and an email of 3 to 254
   characters, with no `<`, `>`, control character, or leading or trailing
   whitespace or U+FEFF. The `settings` window sets it under **Git**, and the trusted
   CLI with `git-identity set` and `git-identity clear`, each at an expected
   settings revision. It needs no confirmation: it grants nothing. Core
   passes it to the worker as both author and committer, and the worker
   checks it again. A `commit`, `branch_create`, or `branch_delete` without
   one is refused with `git_identity_missing` before the worker runs; the
   branch changes need it for their reflog entries. Repository and global Git configuration are never read
   for it.
8. **Revocation and journal.** A write run holds the same settings lease as a
   read (ADR-0133): a settings change stops it, and an apply stopped mid-run
   leaves only what `gix`'s lock and rename discipline leaves, either the old
   or the new file. A stop kills the worker, so a lock file it held
   (`index.lock`, or a `.lock` beside a branch reference) is not removed:
   every later write then fails with `git_locked`, whose message says that a
   stopped write may have left the lock and that the operator removes it
   once no Git process runs. Nothing removes it automatically, because a
   real Git process may hold it. Each call is journaled in the model action journal as
   `git_write`, with the operation (and branch) as its target and the
   approval digest. An apply that finished is `succeeded` even when the
   settings changed after it; one stopped by a timeout, cancellation, or
   settings change is `uncertain`, and the model is told to read the
   repository before it retries. An uncertain apply that a timeout, settings
   change, worker stop, or engine failure caused ends the turn with
   `tool_failed`, as other tools' uncertain outcomes do, so no later call of
   the same model response runs first. A failure before any worker process
   started, such as a missing delegated cgroup, a sandbox that cannot be
   built, or a cancellation already set, changed nothing: it is `failed`,
   under its own code, and the turn continues. One that the operator's cancellation
   stopped keeps the cancellation: the turn is recorded as cancelled, not
   `tool_failed`, and the action is still journaled `uncertain`. After a
   cancellation, check the action journal and the repository. The new commit, index tree, or reference id
   is in the tool result that the session journal records, not in the action
   journal.
9. **Limits.** The tool schema version rises to 0.12.0 and the schema
   allowance to 14 KiB.
10. **What the index write keeps.** `gix` writes the index entries, the
   untracked cache, and the sparse marker, but not the resolve-undo (`REUC`)
   extension that `git add` records when it resolves a conflict. A stage or
   unstage therefore drops it, and `git checkout -m <path>` can no longer
   recreate that conflict. Git keeps the extension through later commits and
   adds, so refusing an index that has it would block staging long after
   any resolved merge; the loss is accepted instead. Under `core.ignorecase`
   (the default on Windows), paths and branch names are compared without
   ASCII case: a new path whose file or folder name differs only by case
   from an indexed one is refused, a new branch whose name differs only by
   case from a loose or packed one, or clashes with one as a file and a
   folder, is `git_branch_exists`, and a delete must name one stored branch
   exactly. A branch name component ending in `.` is refused everywhere,
   because Windows drops the dot.

## Alternatives considered

- **Run `git` inside the sandbox.** The worker would then depend on an
  installed Git, read every configuration file, and run hooks and filters
  that the sandbox only contains. Rejected: the same reason as ADR-0133.
- **Gate writes on `write`.** Git writes change history and branches, which
  an operator may want to allow separately from file edits. Rejected in
  favour of the requested separate preference. `write` must still permit the
  call, so a workspace that denies file writes cannot change the index.
- **Bind only the arguments in the approval.** On the CLI, an approved
  `commit` could be consumed after the model staged more files. Rejected for
  prepare-and-apply expectations.
- **Take the identity from Git configuration.** The repository's own
  configuration is model-writable, and the operator asked for an OMGCode
  setting. Rejected.
- **Accept the repository's `core` section.** It also carries `hooksPath`,
  `fsmonitor`, `sshCommand`, and `editor`. Reading five named values is
  narrower. Rejected.
- **Offer branch switching.** `gix` has no checkout that protects modified
  files, and one built here would be a new data-loss surface. Rejected; the
  session worktrees record will give each session its own branch instead.

## Consequences

- The model can stage, commit, and manage branches without a shell, under a
  preference the operator chooses per workspace.
- Existing workspaces see no new tool until the operator sets **Git**.
- A repository that relies on Git LFS or another filter cannot be staged by
  the model for the filtered paths.
- The reader of ADR-0133 still reads no conversion setting; the unstaged diff
  keeps its documented behaviour.
- Not yet observed: a real model's write calls, and any write run stopped
  mid-run by a settings change.

## References

- [Workspace settings](../workspace-permissions.md)
- [Security coding rules: Git and credentials](../security-coding-rules.md#git-and-credentials)
- [ADR-0085](0085-read-git-status-with-gix-without-running-programs.md),
  [ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md),
  [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md),
  [ADR-0115](0115-apply-workspace-preference-changes-without-a-confirmation.md)
