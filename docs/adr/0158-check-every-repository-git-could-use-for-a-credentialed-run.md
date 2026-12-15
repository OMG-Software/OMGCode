# 0158: Check every repository Git could use for a credentialed run

- Status: Accepted
- Date: 2026-12-15

## Context

ADR-0149 item 10 refuses a credentialed `git` or `gh` run when the
repository's configuration holds a key outside an allowlist, because a
repository's own configuration can start programs, rewrite remotes, or
change the transport. The runner found that repository itself, walking up
from the run's working folder to the workspace and taking the first `.git`
entry.

Git's own discovery differs in two ways, so the runner could check one file
while Git loaded another:

- Git skips a `.git` folder that is not a valid Git folder, such as an empty
  one, and keeps searching upwards. The runner took the empty folder, found
  no configuration in it, and passed the run.
- Git takes a folder that is itself a Git folder (with `HEAD`, `objects`, and
  `refs`) as a bare repository when `safe.bareRepository` is `all`, its
  default. The runner never looked for one.

The model chooses the working folder inside the workspace and can lay out
either shape with its file tools or an uncredentialed `git init --bare`.

This was found in a static bug hunt and checked with the system Git 2.56.1
on synthetic repositories, with no OMGCode code running.

- In both layouts, a repository-level `protocol.ext.allow=always` beat the
  run's command-scope `protocol.allow=never`. Git reads `protocol.allow` only
  for a transport that has no `protocol.<name>.allow` key in any scope.
- An `ext::` remote then started its command.
- That command inherited `GIT_CONFIG_VALUE_<n>`, which holds the account's
  `Authorization` header. Output redaction matches only exact bytes, and the
  run has network access, so the token could leave the machine.

## Decision

1. **Every folder Git could take as the Git folder is checked**
   (`source_control/git_config.rs`). From the working folder up to the
   workspace, the runner checks:
   - each `.git` folder, whether or not Git would accept it;
   - each folder that could be a bare repository: one holding `HEAD` and any
     of `objects`, `refs`, or `commondir`, the entries Git requires of a Git
     folder;
   - the folder a `.git` file names, where the search stops, because Git uses
     that folder or fails.

   Git takes the first of these it accepts, so whichever it takes has been
   checked. Each one's `config`, `config.worktree`, and common folder's
   `config` must pass the ADR-0149 allowlist. Each must lie inside the
   workspace or a granted folder.
2. **The command-scope hardening pins each transport**
   (`source_control/git_environment.rs`). Besides `protocol.allow=never` and
   `protocol.https.allow=always`, the run sets `protocol.<name>.allow=never`
   for `ext`, `fd`, `file`, `git`, `ssh`, and `http`. Command scope is read
   last, so a repository's per-transport key loses.
3. **`safe.bareRepository=explicit`** is set in the same scope. Git then uses
   a bare repository only when it is named, never one it finds by searching.
   This needs Git 2.38 or later. An older Git ignores the key, and item 1
   still holds.

Items 2 and 3 are defence in depth. Item 1 is the control, because a
repository's configuration can also set proxies, TLS checks, URL rewrites,
and filters that no transport key covers.

## Alternatives considered

- **Mirror Git's discovery exactly and check only the folder Git will take.**
  Git's acceptance rules (a valid `HEAD`, `objects` and `refs` through
  `commondir`, `safe.bareRepository`, the `.git` exemption) differ between
  versions. A mirror that judged one folder valid where Git did not would
  reopen the bypass. Checking every candidate does not depend on those rules.
- **Set `GIT_DIR` to the folder the check resolved.** This fails for a run in
  no repository, such as `git clone`, which is exactly where a bare
  repository at the working folder would be found. It also changes how
  `GIT_WORK_TREE` and linked worktrees resolve for every run.
- **Refuse every working folder below a nested repository.** This refuses
  ordinary vendored clones whose configuration passes the allowlist.

## Consequences

- A credentialed run from a nested clone now also checks the outer
  repositories in the workspace. One that sets a refused key refuses the run,
  where before only the nearest one was read.
- A folder that holds a `HEAD` entry and an `objects`, `refs`, or `commondir`
  entry is read as a possible Git folder. If its `config` is not a regular
  file, the run is refused.
- A credentialed run can no longer use a bare repository found by searching,
  even one the operator made. Naming it is not possible either, because
  `--git-dir` is refused (ADR-0149 item 11).
- Tests:
  - New tests cover a bare repository at and above the working folder, an
    empty `.git` below a repository, an ordinary nested clone, and look-alike
    files.
  - A real-`git` test runs a planted `ext::` remote under the earlier
    hardening, as a control, and shows that the new hardening stops it in
    both layouts.
  - Not covered: Windows (that test is Unix only), and a full credentialed
    run through the runner.

## References

- [ADR-0149](0149-sign-source-control-accounts-in-through-git-credential-manager-and-give-validated-git-and-gh-runs-a-workspaces-accounts.md)
- [Execution contract](../execution.md)
- Git `setup.c` (`setup_git_directory_gently_1`), `transport.c`
  (`get_protocol_config`), and `git-config(1)` `safe.bareRepository`
