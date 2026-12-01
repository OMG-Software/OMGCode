# 0133: Read Git history for the model in a confined worker

- Status: Proposed
- Date: 2026-12-01
- Builds on: [ADR-0085](0085-read-git-status-with-gix-without-running-programs.md)
  (isolated `gix` open, no repository-configured program)

## Context

The operator asked for Git tools that let the model inspect and change a
repository without starting a shell or a `git` process, and for each desktop
session to work in its own linked worktree. This record covers the first part:
reading. Writing, session worktrees, and network access are later decisions.

ADR-0085 reads Git status in the desktop process with `gix` and shows only
path names to the operator. A model tool is different in two ways:

1. **It returns content.** Diffs, commit messages, and file versions go back
   to the model and into the session journal.
2. **The model can shape `.git`.** Since ADR-0129, a new workspace starts with
   `execute` at `allow`. A confined command can create a junction or symbolic
   link anywhere inside the workspace, for example at `.git/refs/heads`,
   `.git/objects/ab`, or, on Linux, a single loose-object file. It can also
   write `.git/objects/info/alternates`, which tells Git to read objects from
   another folder. The command itself cannot read outside its sandbox, but a
   `gix` read in the unconfined desktop process would follow the link or the
   alternate with the operator's authority and return another repository's
   content to the model.

`gix` opens files by path, not through the file broker's anchored handles.
Checking every directory and file under `.git` for links before each read
would walk the whole object store and still race a concurrent planter. The
[security rules](../security-coding-rules.md#git-and-credentials) already
require Git workers to run in confinement with controlled configuration.

## Decision

1. **One read tool.** Chat offers `workspace_git_read` with an `operation` of
   `status`, `diff`, `log`, `show`, or `branches`, and the optional arguments
   `revision`, `path`, `staged`, and `limit`. It follows the workspace's
   `read` preference exactly as the file read tool does, and is offered only
   when `model_tools` is on. It reads the repository at the workspace folder.
   No new preference is added; a `git` preference arrives with the write tool.

2. **Confined worker.** The tool's work runs in a separate process: the
   `omgcode` executable's hidden `git-worker` subcommand, started with
   `spawn_confined_streaming` inside the workspace's own sandbox (the
   per-workspace AppContainer on Windows, Landlock and the seccomp socket
   filter on Linux). The workspace folder is exposed read-only. The network is
   denied. On Linux the system library folders `/usr`, `/lib`, `/lib64`, and
   `/bin` and the worker program's folder are read-only; on Windows the
   workspace container must hold a recorded read-execute grant on the worker
   program's folder. A planted link or alternate that leads outside these
   roots is denied by the operating system, not by a check in OMGCode.

3. **Program and grant.** The desktop uses the `omgcode` executable beside
   the desktop application, as the Claude Code relay does (ADR-0111); the
   trusted CLI uses its own executable. When there is no worker program, or on
   Windows the workspace container has no read-execute grant covering its
   folder, the tool is not offered. The operator records that grant with the
   existing container-grant commands; this decision adds no grant path of its
   own.

4. **Protocol and limits.** The host writes one JSON request of at most
   8 KiB to the worker's standard input and reads one JSON reply of bounded
   size from its standard output. Both use `deny_unknown_fields`. The worker
   runs under tree limits (512 MiB of memory, 16 processes, 20 seconds of CPU
   time) and a 30-second wall deadline, after which it is stopped and the call
   fails with a recoverable result. On Linux the tree limits need the
   delegated cgroup v2 that the command tool already requires.

5. **Same isolation inside the worker.** The worker opens the repository with
   ADR-0085's isolated options and section filter, now shared by
   `git_status` and the worker through one `git_open` module, so no filter,
   diff driver, `core.fsmonitor`, or hook is known to it. It accepts only a
   plain `.git` folder or a linked worktree whose Git folder and common folder
   both lie inside the workspace, and refuses any repository that has an
   `objects/info/alternates` file. These checks are defence in depth; the
   sandbox is the boundary.

6. **Bounded, sanitised output.** The reply is at most the read tool's
   15 KiB, cut on a character boundary and marked truncated. A log returns at
   most 100 commits, a branch list at most 200 branches, and status at most
   1,000 paths. A file side larger than 1 MiB or containing a NUL byte is
   reported as a binary or large file. Repository text is converted lossily
   to UTF-8 and every control character other than newline and tab is
   replaced, so a crafted commit message cannot carry terminal escapes.
   Revisions are at most 256 bytes, have no control characters, and may not
   start with `-`. Paths are repository-relative filters and are never opened.

7. **Journal.** Every call, run or refused, is recorded in the model action
   journal as a read action that names the operation, as other model tools
   are.

8. **Tool limit.** The provider request and session-manifest limits on
   offered tools rise from 10 to 12, to hold this tool and the planned write
   tool, and the schema-size estimate rises to match. An older build refuses
   a session manifest that lists more than 10 tools.

## Alternatives considered

- **Read in the desktop process.** It is what ADR-0085 does for names only.
  For content it exposes other repositories through planted links and
  alternates, and a link check before the read is incomplete and racy.
  Rejected.
- **Run `git` in the command sandbox.** It needs the `execute` preference and
  a Git toolchain profile, and Git runs repository-configured filters,
  drivers, and hooks inside the sandbox, where they can still damage the
  workspace. Rejected.
- **A tool per operation.** Five read tools and five write tools would exceed
  the provider and journal limits and cost schema bytes on every request.
  Rejected for one tool with an `operation` argument.
- **Gate reads on a new `git` preference.** Reading Git data is reading
  workspace files, which `read` already governs; the model can read `.git`
  with the file tools today. Rejected for reads.

## Consequences

- The model can inspect history and changes without a shell, a Git
  installation, or a toolchain profile.
- On Windows the tool needs one extra container grant per workspace; without
  it the tool is silently absent.
- On Linux the worker runs only where the command tool runs: in a delegated
  cgroup v2. The desktop on Linux remains unverified.
- Linked worktrees are readable by the model when their Git folders lie
  inside the workspace. The Git status tab is unchanged.
- The worker adds the `gix` `revision` feature.
- No real model has used the tool at the time of writing.

## References

- [Security coding rules: Git and credentials](../security-coding-rules.md#git-and-credentials)
- [Execution contract](../execution.md)
- [ADR-0085](0085-read-git-status-with-gix-without-running-programs.md),
  [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md),
  [ADR-0109](0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md),
  [ADR-0111](0111-choose-and-chat-through-a-claude-code-connection-in-the-desktop.md),
  [ADR-0129](0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md)
