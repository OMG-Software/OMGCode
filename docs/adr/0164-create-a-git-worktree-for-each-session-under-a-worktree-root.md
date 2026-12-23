# 0164: Create a Git worktree for each session under a worktree root

- Status: Accepted; amended by [ADR-0183](0183-choose-a-workspaces-source-control-account-only-in-its-settings.md)
- Date: 2026-12-15
- Builds on: [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)
  (confined Git worker), [ADR-0134](0134-write-git-changes-for-the-model-behind-a-git-preference.md)
  (Git writes, which named session worktrees as a later record),
  [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)
  (container grants), [ADR-0149](0149-sign-source-control-accounts-in-through-git-credential-manager-and-give-validated-git-and-gh-runs-a-workspaces-accounts.md)
  (credentialed `git` runs), [ADR-0152](0152-guide-a-first-run-through-setup-in-the-settings-window.md)
  (setup guide)
- Amends: ADR-0149 item 7, for the operator's own fetch at session start

## Context

The operator asked for Git worktree support:

- a **worktree root** setting beside the development root, defaulting to
  `<development root>/.worktrees`, which the operator can point at any
  folder, with the permissions it needs applied;
- a **Create a worktree** checkbox in the new-session dialog, on by default,
  that gives the session its own worktree, made from the tip of
  `origin/main` or whatever the main branch is;
- a choice between fetching from `origin` first and using the local
  `origin/main` as last fetched, with the network need stated, also in the
  setup guide;
- worktree creation in process with `gix`, with no `git` program;
- each worktree registered as a child workspace of the workspace it came
  from;
- an offer to remove the worktree when its session is archived (sessions
  have no delete).

Constraints found in the code:

1. A session, its file broker scope, its sandbox, its Git tools, and every
   side-panel tab resolve the workspace through the identifier recorded in
   the session journal. A worktree therefore needs a registration of its own.
2. Workspaces must lie inside the development root, and the broker opens a
   workspace beneath the root's handle. A worktree root can be anywhere.
3. A linked worktree's `.git` is a file that names
   `<repository>/.git/worktrees/<id>`. The Git status tab, the diff viewer,
   the Git worker, and the credentialed-run configuration check all refuse a
   Git folder outside the workspace.
4. The control journal never rotates (4,096 events). Copying a parent's
   settings into a child with one event per item would spend that budget,
   and some settings cannot be shared: a package cache root is refused when
   it overlaps another workspace's, and Windows container grants belong to
   the container named by the workspace identifier.
5. `gix` 0.91 creates and removes linked worktrees
   (`Repository::add_worktree`, `remove_worktree`) behind its
   `worktree-mutation` feature. It runs no hook and, with the isolated open
   of ADR-0085, no filter driver. It does not set upstream tracking. Both
   resolve paths with `std::fs::canonicalize` and fail when it fails, and
   it fails inside the Windows Server 2025 AppContainer (ADR-0133): a
   confined add on Windows CI failed with `git_unreadable`.
6. `gix` has no fetch without its network transport features. A confined,
   credentialed `git fetch` already exists for model commands (ADR-0149).

## Decision

### Worktree root

1. **A recorded root, or the default.** The settings journal gains
   `worktree_root_set { directory }` and `worktree_root_cleared`; each
   advances the revision. With no recorded root the effective root is
   `<development root>/.worktrees`. Core creates that folder when the first
   worktree is made and records it then, so every later use is
   identity-checked like any recorded folder.
2. **Any folder the operator chooses**, through the trusted CLI
   `workspace set-worktree-root <path> --revision <n>` or the **Worktree
   root** card beside **Development root** in the `settings` window, which
   opens a native folder dialog and a native confirmation. **Use default**
   (`workspace reset-worktree-root`) clears it. Core refuses a folder that
   overlaps application storage or a Claude Code sign-in folder, contains
   the development root, or is a drive root or the home folder or one of
   its ancestors.
3. **Changing the root moves nothing.** Existing worktrees stay where they
   are and stay usable: a worktree workspace's broker scope is its own
   folder, not the root.
4. **Permissions applied per worktree.** The root itself gets no grant. Each
   worktree, when it is made, is granted what its parent workspace's
   sandbox has (item 8), so a root outside the development root works the
   same as the default.

### Worktree workspaces

5. **A child registration.** `worktree_registered { worktree }` records the
   new folder's identity, its parent workspace, its branch, and the
   identity of the parent repository's `.git` folder. It is a workspace
   with its own identifier, so sessions, the broker, tools, tabs, and
   journals work unchanged.
6. **Settings follow the parent.** The child keeps copies of the parent's
   permissions, `web_fetch` allowlist, and profile assignments, which replay
   re-derives after every event, so a change to the parent reaches every
   child with no extra event. Granted folders, source control accounts,
   skill overrides, and custom instructions are read through the parent.
   Changing any of these on the child is refused with `worktree_follows_parent`,
   the `web_fetch` allowlist included. **Allow host** in a worktree session
   adds the host to the parent's list, and its native confirmation names the
   parent's folder and how many session worktrees share the list. A file
   tool call from a worktree session that names one of the parent's granted
   folders is judged as the worktree's own, with the shared preferences; the
   parent workspace itself stays another workspace to that session.
   A package cache root is not inherited.
7. **Scope.** A worktree workspace must still be its recorded folder, its
   parent must be registered and in scope, and the folder must not overlap
   application storage. Its broker scope is its own folder (the root
   itself, a case the broker already supports), so it need not lie in the
   development root.
8. **Sandboxes.** The child's Git common folder is the parent's `.git`.
   - The Git worker, the Git status tab, the status bar's branch, the diff
     viewer, and the credentialed-run configuration check accept a linked
     worktree whose Git folder is `<parent>/.git/worktrees/<id>` and whose
     common folder is the recorded parent `.git`, rechecked by identity. The
     tab, the branch, and the diff read that folder through its own anchored
     handle; the diff checks object files in its `objects`. The worker's
     wire protocol becomes version 3, which carries the common folder.
   - On Linux a command run and a Git write run in the child also get the
     parent's `.git` read-write, bound to its recorded identity, and a read
     run gets it read-only.
   - On Windows the child runs in its **parent's AppContainer**. The
     parent's grants (its folder, which holds `.git`, and its profile roots)
     cover it, and the child adds one read-write grant on its own folder.
     Any other container grant on a child is refused with
     `worktree_follows_parent`, and a folder is granted once per container,
     so revoking one record never removes access another still relies on.
     Because the container is shared, a command run in any of them can
     write the parent's folder and every sibling worktree's folder. A
     command run lists each of those folders that is still the recorded one
     among its writable roots, so the container's access to it is checked
     before the run and its growth counts against the disk limit; a sibling
     with no recorded grant, such as one whose removal stopped after its
     revocation, is left out rather than refusing the run. Every run thus
     samples the parent and every worktree, and a run fails once their
     entries pass the disk monitor's budget (4,000,000 entries or 30 seconds
     a scan), so many large worktrees of one workspace stop its runs until
     some are removed. Worktrees are therefore not isolated from each other
     or from their parent on Windows. The container's grant limit (32) is
     shared too, and a revocation of any of their grants waits for the runs
     of all of them, which share its access. A container profile
     is deleted only with the last grant of any workspace that uses it.
   - The Git worker's worktree actions name the parent's `.git` as core
     recorded it, and the worker refuses one that is not among its writable
     folders. On Linux the worker also refuses a `.git` that was replaced
     between core's check and the sandbox's binding of its writable folders.
9. **Unregistering.** A parent with worktree children cannot be
   unregistered (`workspace_has_worktrees`), and the refusal comes before
   any of its grants is revoked. The `settings` window does not unregister
   a child (`worktree_remove_instead`): its page explains how to remove it
   instead. The trusted CLI `workspace unregister` still can, as an escape
   hatch; it revokes the child's own grant first, as for any workspace, and
   leaves its folder and its Git worktree: after that neither **Remove
   worktree** nor `workspace remove-worktree` knows it, and the operator
   removes it with their own `git worktree remove`, or deletes the folder
   and runs `git worktree prune`. Remove a worktree before unregistering it.
   A replayed registration must lie directly in the worktree root recorded
   at the time, which is no drive root and does not contain the development
   root, and name a common folder inside the parent's folder, by the
   recorded paths. A replayed grant of a child must be its read-write grant
   on its own folder. Every use checks live identity and scope again, and
   holds the folder's root to the rules of item 2: not the home folder or
   an ancestor, no sign-in folder, no development root inside it.

### Creating a session worktree

10. **The dialog.** **Create a worktree** is on by default for an ordinary
    workspace and hidden for a worktree workspace. **Fetch origin first**
    is off by default and says that it needs task networking, a Git
    toolchain profile assigned to the workspace, and the workspace's
    source control account for a private remote.
11. **Fetch (optional).** One confined `git fetch origin` runs in the parent
    workspace through the trusted runner, with the workspace's selected
    accounts, under all of ADR-0149's binary, argument, and configuration
    checks. This amends ADR-0149 item 7: the operator's own checked fetch at
    session start is the one non-model `git` run that gets credentials. As
    a trusted run it needs the parent's `execute` and `task_network`
    preferences to permit it (`prompt` counts: the operator asked) and an
    assigned profile of this platform whose `PATH` has `git`; it uses the
    first assigned profile whose name contains `git`, or else the first
    assigned one. A failed fetch fails the session start with
    `worktree_fetch_failed`, and nothing is created.
12. **Base.** The worker resolves, in order, the target of
    `refs/remotes/origin/HEAD`, then `refs/remotes/origin/main`,
    `refs/remotes/origin/master`, `refs/heads/main`, and `refs/heads/master`.
    None gives `git_worktree_base_missing`.
13. **Branch and folder.** The branch is `omgcode/<slug>-<6 hex>` and the
    folder `<parent folder name>-<slug>-<6 hex>` in the worktree root, where
    the slug comes from the title (lower-case ASCII letters, digits, and
    `-`, at most 40 characters, `session` when empty).
14. **Order.**
    1. Core creates the empty folder in the worktree root (no
       replacement of an existing entry).
    2. It records the child registration and, on Windows, its read-write
       grant.
    3. The Git worker, confined to the parent's Git folders and the new
       folder, creates the branch with a compare-and-swap that requires it
       to be absent, then adds the linked worktree and checks out the base
       commit. The worker writes the worktree's Git folder
       `<common>/worktrees/<id>` (`id` is the folder's name, with a number
       added when it is taken) and its files itself: `locked`
       (`initializing`), `gitdir`, `commondir` (`../..`), `HEAD`, and the
       worktree's `.git` link, each path resolved with the platform's
       resolution (ADR-0133) and written in the ordinary form Git writes,
       with `/` separators and never the Windows extended-length prefix
       (`//?/C:/...`), which Git for Windows refuses as possibly not local.
       `gix` builds the index from the base commit's tree and checks the
       files out, as its own add does; the worker then writes the index and
       removes the lock. A failure deletes the Git folder and the files
       checked out, and takes the branch back. `gix`'s own add is not used,
       because it resolves the destination with `std::fs::canonicalize`. The base is read again once the branch exists; if it
       moved in between, the branch is taken back and the creation retried,
       and after three attempts the add fails with `git_changed`. A branch
       that cannot be taken back, because another writer changed it, ends
       the attempts with `git_changed` at once and stays with that writer's
       change; a later name skips it. Reflog entries use OMGCode's Git identity when one
       is set, and no reflog is written otherwise. The worktree's own
       `HEAD` gets no reflog. A request already cancelled starts nothing, not even the fetch.
    4. The session journal is created in the child workspace.
    The checkout reports a file it could not write, such as one of two names
    that differ only by case on a case-insensitive volume, in its outcome
    rather than as an error. A checkout with any such file is taken back
    whole, the worktree and its branch, and fails with
    `git_worktree_checkout_incomplete`. A base whose full name is longer than
    1,024 bytes is refused as `git_worktree_base_missing` before anything
    changes.
    A failure after step 1 is taken back by the removal of item 17, which
    nothing interrupts: a clean checkout and Git's entry go, and then the
    child's grant is revoked, the folder removed, and the child
    unregistered, in that order. The branch goes too only when the worker
    was stopped, timed out, cancelled, or crashed after it started, since
    only such a worker may have created it and left it: one that answered
    took back its own, and one that refused the branch as taken
    (`git_branch_exists`), never started, or was never reached created none.
    A branch that an answering worker could not take back is named with
    `worktree_branch_kept`, not deleted. A worker stopped during the
    checkout leaves the worktree locked as `initializing`, the lock the
    worker holds while it adds one, as Git and `gix` do; removal treats exactly that lock as an
    interrupted add and removes the worktree despite it. Core recorded the branch name, absent
    then, in the control journal before the worker ran, so that branch is
    this creation's own. Even then it goes only when it is the folder's own
    (its `-<hex>` suffix ends the folder's name), is checked out in no
    worktree, and has no commit of its own (its tip is reachable from
    `HEAD` or the base), so no commit is lost. When this cleanup succeeds,
    the creation fails with the code of the failed step, or with
    `worktree_branch_kept`, naming the branch, when such a branch stays.
    Only when a cleanup step fails
    (files that are not a clean checkout, a folder Git lists but that is
    gone, a worker that cannot run, or a grant or journal failure) is the
    failure `worktree_cleanup_incomplete`, which names the workspace and
    `omgcode workspace remove-worktree <id>`, and the registration stays so
    that removal can finish the work. A new name also skips a suffix whose
    branch exists, so a branch left behind is never reused. The worker's
    own take-back of a checkout that was incomplete is best effort for this
    reason: what it leaves is seen here. A worker whose stop could
    not be confirmed may still be writing, so nothing is undone then either.
    A session journal that cannot be created removes the new worktree
    again, unless a journal recording the child exists anyway (its file was
    written but its folder could not be synced), in which case the worktree
    is kept for that session, with its registration. That case, and an
    index that cannot be brought up to date or that holds a journal whose
    workspace cannot be read, which may be that one, is not a cleanup
    failure: the error keeps the journal failure's own code and adds a note
    that names the kept workspace, no removal is attempted, and archiving
    the session offers it later. When the worktree is removed, its branch,
    which is at the base with no commit of its own, is deleted with it, with
    or without a Git identity (item 18); a branch that stays, such as one
    checked out elsewhere since, gives `worktree_branch_kept`. A removal
    that is attempted and fails is `worktree_cleanup_incomplete`, as above.
    The desktop redeems the new session's provider choice before the fetch
    and checkout, which can outlast its lifetime, so a choice that has
    expired fails before anything is created.
15. **Worker limits.** The add and remove actions get a 10-minute deadline,
    540 seconds of CPU time, 2 GiB of memory, 64 processes and threads, and
    16 GiB of net disk growth in their writable folders, since a checkout's
    size is not bounded by its input.
    The checkout is asked for one worker (`checkout.workers=1`) and the
    removal's status check for one thread, because the tree limit counts
    threads; the removal's deletion runs on the worker's own thread.
16. **No program runs** except the optional `git fetch`. No hook, filter,
    or upstream tracking is set; the branch has no upstream.

### Removing a worktree

17. **After archive.** Archiving a session whose workspace is a worktree
    offers **Remove worktree** in the main window (`worktree_offer`,
    `worktree_remove`). The offer appears only while the session is
    archived, no turn runs in the worktree, and no other active session
    records it. Session state comes from the journals, read again for the
    check, and every session that records the worktree counts, however many
    sessions there are; an index that cannot be brought up to date in time
    keeps the worktree. So does any session of the worktree whose journal a
    writer holds (`busy`, whose archive state may be stale) and any busy
    journal whose workspace was never read, since it may be one of them.
    The same journals keep a worktree whose session journal could not be
    created, and an unreadable one with an unknown workspace keeps it too. After a native confirmation that names the folder
    and branch, `worktree_remove` reserves the worktree and checks all three
    again. Until the removal ends, a restore, a new session, or a turn in
    that worktree from the desktop is refused with `worktree_removing`.
    The worker refuses a worktree with changes or untracked files
    (`git_worktree_dirty`) or one locked for any reason but an interrupted
    add (`git_worktree_locked`); a worktree still locked as `initializing`
    is removed with whatever its add checked out, since no session used it.
    Before it deletes anything, the worker opens the worktree through the
    contained open, which proves that its `.git` link names the Git folder
    that names it, and, unless the add was interrupted, checks status with
    untracked files and refuses an initialized submodule, as
    `git worktree remove` does. It then deletes the files itself, never
    following a link and never entering a folder on another device on
    Linux, with the `.git` link last, and then the
    `.git/worktrees/<id>` entry; `gix`'s own removal is not used, because it
    resolves both folders with `std::fs::canonicalize`. It
    never removes the folder itself (on Linux the sandbox does not allow it,
    and on Windows the worker holds the folder open without delete sharing
    while it works). Core then revokes the child's own container grant,
    waits, as any revocation does, for the runs of the parent and its
    worktrees that share the container, and keeps the registration when one
    is not seen to stop; it removes the empty folder if it is still the
    recorded one, and only then
    unregisters the child, so a step that fails leaves the registration for
    a retry. A removal that stopped part way is finished by the next one,
    which reads Git's `worktrees/*/gitdir` links in process to see whether
    Git still lists the folder: a folder that is empty, or gone, and that
    Git no longer lists is removed and unregistered. Its branch is kept,
    except that, for an empty folder and a removal that asks for the branch,
    the worker deletes a branch with no commit of its own (its tip reachable
    from `HEAD` or the base, and checked out nowhere), which is what a
    creation that stopped after its branch leaves. An empty folder that Git
    still lists has its Git entry removed by the worker.
    A folder that is gone while Git still lists it is refused as
    incomplete, since nothing shows what happened to its files, and the
    error asks for `git worktree prune` in the parent. The
    trusted CLI `workspace remove-worktree <id> [--keep-branch]` does the
    same. It first reads every journal and refuses with `worktree_in_use`
    unless every session that records the worktree is archived and none,
    nor any journal of unknown workspace, is held by a writer; it takes no
    desktop reservation, so the operator closes the desktop's sessions in
    that worktree first.
18. **The branch.** The confirmation can also delete the branch. The worker
    deletes the worktree's own branch (the one whose `-<hex>` suffix ends
    the folder's name) only when it is checked out nowhere and its tip is
    reachable from the parent's `HEAD` or from the base, so a branch whose
    work is already in `origin`'s main branch goes even when the local
    branch is behind; it needs no Git identity. Any other branch name is
    deleted only when it is merged into `HEAD`, as `git branch -d` does,
    with an identity. Otherwise the branch is kept, and the result says so.
    Removal never deletes a commit that no other reference reaches.

## Alternatives considered

- **Run `git worktree add` through the confined runner.** It would set
  upstream tracking and match Git exactly, but it runs the repository's
  `post-checkout` hook unless suppressed and starts a program for every
  session. The operator chose in-process `gix`.
- **A per-session root override on the parent workspace.** Every broker,
  runner, Git, and tab path would need a second root. Rejected for the many
  places it could be missed.
- **Copy the parent's settings into the child with events.** Spends the
  non-rotating journal and cannot copy cache roots or container grants.
- **Fetch with `gix`.** Needs its HTTP transport and TLS features and a
  second credential path beside ADR-0149's.
- **A container per worktree on Windows.** Would need its own profile-root
  grants and a read-write grant on the parent's `.git`, which ADR-0107's
  rule (read-write only on the workspace folder) refuses.
- **Remove the worktree automatically on archive.** Could lose work; the
  operator chose an offer.

## Consequences

- The worker carries its own code for the parts of `git worktree add` and
  `remove` that `gix` does with `std::fs::canonicalize`: the Git folder's
  files and a deletion that follows no link. A later `gix` that resolves
  paths without it could take them back.
- `gix` gains the `worktree-mutation` feature, for the checkout, which adds
  `gix-worktree-state`, `dua-core`, `io-close`, and `crossbeam` crates (see
  the dependency table in the development guide).
- A worktree session sees its own checkout: its own `AGENTS.md`, status,
  branch, and diff. Commits made in it land in the parent repository's
  object store.
- The branch has no upstream; a push must name the remote branch.
- A session start with **Create a worktree** takes as long as a checkout of
  the base commit and, with a fetch, the fetch. Neither can be cancelled
  from the dialog in this record.
- On Linux a test creates, reads, writes, and removes a session worktree
  through the real confined worker, and reads its branch, status, and diff.
  A smaller test adds and removes one through the confined worker on Linux
  and Windows. That test first failed on Windows with `git_unreadable`,
  since `gix`'s own add resolves paths with `std::fs::canonicalize`, so the
  worker now writes the Git folder and deletes the files itself and keeps
  `gix` for the checkout and the status check. The other Windows paths (shared
  container, child grant) are covered by the cross-platform unit tests of
  the recorded state only. No fetch has run against a real remote, and no worktree was
  created from the running desktop.
- A worktree left by a failed add may keep its `.git/worktrees/<id>` entry
  until `git worktree prune`.

## References

- [Workspace permissions](../workspace-permissions.md#worktree-workspaces)
- [Desktop interface](../desktop-interface.md)
- [Execution contract](../execution.md)
- `git-worktree(1)` and `gitrepository-layout(5)` for the linked-worktree
  layout
