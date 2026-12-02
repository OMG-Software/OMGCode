# 0135: Bind Linux Landlock rules to the checked folders

- Status: Accepted
- Date: 2026-12-02
- Builds on: [ADR-0028](0028-confine-linux-runs-with-landlock-and-a-socket-filter.md)
  (Landlock and a socket filter), [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)
  and [ADR-0134](0134-write-git-changes-for-the-model-behind-a-git-preference.md)
  (confined Git worker)

## Context

A Linux confined run builds its Landlock ruleset from the paths in
`Confinement::read_only` and `Confinement::read_write`. For each path the
platform layer opens the object with `openat2(O_PATH, RESOLVE_NO_SYMLINKS |
RESOLVE_NO_MAGICLINKS)`, checks only its type, and adds a rule for that
object.

The callers choose those paths before that open, after their own checks:

- `run` checks that the workspace, each toolchain-profile root, each granted
  folder, and a configured package-cache root are still the recorded folders.
- The Git worker's write run proves by path that the repository's Git folder
  and common folder lie inside the workspace, then lists both as writable.
- The Claude Code connection checks that its program, sign-in, and relay
  folders are still the recorded folders.

Between a check and the open, a process outside the sandbox can rename
another folder into the checked position. The rule then grants that other
folder. A sandboxed model command cannot do this: it would need to change a
folder outside the workspace. The project's security rules still reject
check-then-open gaps. A review of PR OMG-Software/OMGCode#95 found it.

## Decision

`Confinement` gains one field, `checked`: a list of `CheckedFolder` values,
each a listed path with the `DirectoryIdentity` (device and inode on Linux)
and the creation time that its caller checked.

- Validation requires every checked path to be listed in `read_only` or
  `read_write`, and allows at most 64 entries. A mistyped path therefore
  fails at start rather than silently going unchecked.
- On Linux, after opening a listed path, the ruleset compares the opened
  object with every checked entry for that path. The object must be a
  directory with that identity and that creation time, read from the same
  descriptor. A creation time that cannot be read matches nothing. Otherwise the run returns
  `ProcessError::Confinement` with `InvalidData` and starts nothing. The
  identity comes from the same platform function the callers use, and the
  rule is added through the descriptor that was compared. Creation time is
  compared as well because elsewhere "the same folder" means the same
  identity and creation time ([ADR-0012](0012-separate-workspace-settings-from-execution-authority.md),
  [ADR-0118](0118-grant-a-workspace-access-to-folders-outside-it.md)): a file
  system can reuse the inode of a deleted folder for a new folder at the same
  path, and the identity alone would pass it. The rule therefore
  names the checked folder even if the path changes afterwards.
- Windows validates the list and otherwise ignores it. Its access comes from
  container grants recorded on the objects themselves.

Each caller supplies the identity its own check used:

- **`run`.** The workspace, profile roots, granted folders with `execute`,
  and a configured package-cache root, each with its recorded identity and
  creation time. The run has just checked that each recorded folder is
  current.
- **Git worker.** The workspace with its recorded identity and creation time.
  For a write run,
  the Git folder and common folder are opened beneath the workspace's
  retained broker handle with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS |
  RESOLVE_NO_XDEV`, through a new Linux-only `Workspace::folder_identity_and_created`,
  and listed with the identity and creation time of what was opened, both read
  from that one handle. The folder granted is then
  a folder that was inside the recorded workspace when it was opened. A Git
  folder on another mount is now refused.
- **Claude Code connection.** `ClaudeCodePaths` and `ClaudeCodeConfig` carry
  the program, sign-in, and relay folders with their recorded identities and
  creation times.

System paths, the Git worker's program folder, and folders the runner
creates itself in application storage (run scratch and the Claude Code
per-turn folder) are not bound. No earlier check produced an identity for
them, and recording one at the point of use would prove nothing.

## Alternatives considered

- **Resolve each path beneath an opened root only** (`RESOLVE_BENEATH` from
  a root handle, as the broker's `open_name` does). Rejected as the whole
  fix. It shows that the object is beneath a root, but not that it is the
  folder that was checked: a folder replaced beneath the root still passes,
  and most listed paths (profile roots, granted folders, the sign-in folder)
  have no common root to resolve beneath. It is used only where it adds
  something: to take the Git folders' identities beneath the workspace.
- **Change `read_only` and `read_write` to carry an optional identity per
  entry.** Rejected. It changes every construction of `Confinement`,
  including about twenty in tests and the Windows grant checks that index
  those lists, for the same effect as a side list.
- **Leave the check to the callers.** Rejected. A caller cannot close the
  gap: only the descriptor the ruleset opens decides what the rule grants.

## Consequences

- A folder moved into a checked position before the sandbox is built stops
  the run, the Git worker, or the Claude Code turn before anything starts.
  The run journal records it as `not_started`. The Git worker names the
  cause rather than reporting a runner that cannot confine. For a Git folder
  it cannot open beneath the workspace, the worker keeps a layout refusal (a
  link, another mount, or not a folder) apart from a failure to read it.
- The `Confinement` and `ClaudeCodeConfig` structures each have one more
  public field. Code that builds them lists it, usually as an empty list.
- Unbound paths keep the earlier behaviour: their rule names whatever was at
  the path when it was opened, without a link.
- Observed: Linux tests that rename another folder into a checked read-write
  or read-only position see the run refused with nothing started. A test
  that puts a file where a checked folder was sees the same. No real
  `claude` turn or Git write was observed under the new check.

## References

- [Execution contract](../execution.md#linux-confinement)
- [Security coding rules](../security-coding-rules.md)
