# 0133: Read Git history for the model in a confined worker

- Status: Accepted; decision 3 amended by
  [ADR-0139](0139-show-why-the-git-tools-are-not-offered-and-grant-the-worker-folder.md)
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
   `revision`, `path`, `staged`, and `limit` (a log's commit count, 1 to 100,
   default 20). It reads the repository at the workspace folder. It follows
   the workspace's `read` preference exactly as the file read tool does: it is
   not offered when `read` is `deny` or `model_tools` is off, `prompt` needs
   an approval, and `allow` runs without one. No new preference is added; a
   `git` preference arrives with a write tool. No write, worktree, or network
   Git operation exists.

2. **Confined worker.** The tool's work runs in a separate process: the
   `omgcode` executable's hidden `git-worker` subcommand, started with
   `spawn_confined_streaming` inside the workspace's own sandbox (the
   per-workspace AppContainer on Windows, Landlock and the seccomp socket
   filter on Linux). On Linux the workspace folder is exposed read-only. The
   network is denied. On Linux the system library folders `/usr`, `/lib`, `/lib64`, and
   `/bin` and the worker program's folder are read-only. On Windows the
   container reads what it was granted: the workspace folder through its
   read-write grant, which the sandbox cannot make read-only there, and the
   program's folder through a recorded read-execute grant. The workspace is
   therefore writable to the worker process on Windows; the worker's code
   never writes. A planted link or alternate that leads outside these roots is
   denied by the operating system, not by a check in OMGCode.

3. **Program and grant.** The desktop uses the `omgcode` executable beside
   the desktop application, as the Claude Code relay does (ADR-0111); the
   trusted CLI `chat` uses its own executable. When there is no worker
   program, or on Windows the workspace container lacks either its active
   read-write grant on the workspace folder (every workspace holds one,
   ADR-0107) or an active grant that covers the program's folder, the tool is
   not offered. Offering the tool reads recorded state and starts nothing, so
   a later read can still fail with `git_worker_unavailable`. The operator
   records the second grant with the existing command `omgcode workspace
   container-grant <id> <program folder> --access read-execute --revision
   <n>`; this decision adds no grant path of its own.

4. **Protocol and limits.** The host writes one JSON request of at most
   8 KiB to the worker's standard input and reads one JSON reply of bounded
   size from its standard output. Both use `deny_unknown_fields`. The worker
   runs under tree limits (512 MiB of memory, 16 processes, 20 seconds of CPU
   time) and a 30-second wall deadline, after which it is stopped and the call
   fails with `git_worker_timed_out`. There is no disk limit: the spawn names
   no writable root for the disk monitor to measure, although on Windows the
   container's read-write workspace grant still applies. On Linux the tree
   limits need the delegated cgroup v2 that the command tool already
   requires, and with none nothing starts; there is no unconfined fallback.
   Cancelling the turn stops the worker's tree. Either the tree is observed
   empty before the call returns, or cleanup is unconfirmed and the call fails
   with `git_worker_unavailable`; processes may then remain until the tree's
   own drop fallback stops them. Before the turn releases the settings lock,
   the read takes a lease: a locked file under the run journal folder named
   by the settings revision that admitted it. A watcher checks the saved
   revision every 50 ms while the worker runs; any configuration change (a
   narrowed `read` or `model_tools`, an unregistration, or a disable followed
   by a restore) stops the worker's tree through the cancel path, and the call
   is answered with `settings_changed`. A change recorded after the worker
   ended still withholds its output. Every settings command that waits for
   withdrawn runs also waits, until the same 60-second deadline, for each
   lease admitted under an earlier revision to be released, and fails as
   not stopped while one is still held. A worker whose cleanup was unconfirmed
   keeps its lease until the process exits, so those commands keep reporting
   it. The host parses the reply strictly and cleans its text again before the
   model sees it.

5. **Same isolation inside the worker.** The worker opens the repository with
   ADR-0085's isolated options and section filter, now shared by
   `git_status` and the worker through one `git_open` module, so no filter,
   diff driver, `core.fsmonitor`, or hook is known to it. The options also
   enforce reduced trust, so no ownership or `safe.directory` check runs; the
   filter already drops the configuration that trust would decide. The
   worker resolves paths with the platform's own resolution, not
   `fs::canonicalize`: on Windows it reads the opened handle's normalized
   name below its volume root, adds the path's drive letter, and checks that
   the result opens the same file. `fs::canonicalize` asks for a drive-letter
   path, which queries the mount manager, and on the Windows Server 2025 CI
   runner it failed inside the container for the granted workspace folder
   while the same read in the unconfined test process succeeded. It accepts
   only a
   plain `.git` folder or a linked worktree whose Git folder and common folder
   both lie inside the workspace. It refuses any repository that has an
   `objects/info/alternates` file, because `gix` 0.91 cannot turn alternates
   off, and any link at a key Git entry. It skips files whose index stat data
   is unchanged, before it resolves their paths, and does not report a CRLF
   checkout of an LF blob as a change. Because it reads no `core.fileMode` or
   `core.symlinks`, the unstaged diff behaves as if both were off: a change of
   only the execute bit is not reported, and a link checked out as a plain
   file that holds its target text is unchanged. The staged diff still shows
   modes.
   These checks are defence in depth; the sandbox is the boundary.

6. **Bounded, sanitised output.** The reply is at most the read tool's
   15 KiB, cut on a character boundary and marked truncated. A log returns at
   most 100 commits, a branch list at most 200 branches, and status or a
   diff at most 1,000 paths. A file side larger than 1 MiB or containing a NUL byte is
   reported as a binary or large file. Repository text is converted lossily
   to UTF-8 and every control character other than newline and tab, and every
   bidirectional override, is replaced, so a crafted commit message cannot
   carry terminal escapes. Revisions are at most 256 bytes, have no control
   characters, and may not start with `-`. Paths are at most 1,024 bytes,
   repository-relative filters, and are never opened.
   A successful result starts with `Tool result [call <id>; source git_read;
   untrusted repository content]:` and a header naming the operation, and a
   cut result ends with `[output truncated]`. A failed read is a recoverable
   result with one stable code and no worker text: `git_worker_unavailable`,
   `git_worker_timed_out`, `git_not_repository`, `git_refused`,
   `git_invalid_argument`, `git_unknown_revision`, or `git_unreadable`. A
   result limit too small for the output is `output_too_large`, and a read
   cancelled with its turn ends the turn as cancelled.

7. **Approval and journal.** Under `read` at `prompt`, a call needs one
   single-use `file_read` approval. Its digest has its own domain tag,
   `omgcode-git-read-v1`, and binds the session, workspace, tool, and every
   argument but no repository state. The approvals window reproduces it as for
   other model calls, and the operator-facing summary names the operation and
   its arguments, never repository text. The call's scope is captured under
   the control lock, which is released before the worker starts. Every call,
   run or refused, is recorded in the model action journal as the tool
   `git_read`, with the target `<operation>` or `<operation>:<path>`. An older
   build cannot read a journal that holds a `git_read` record.

8. **Tool limit.** The provider request and session-manifest limits on
   offered tools rise from 10 to 12, to hold this tool and a planned write
   tool, the tool schema version becomes `0.11.0`, and the schema-size
   estimate rises from 11 KiB to 12 KiB. An older build refuses a session
   manifest that lists more than 10 tools.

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
- **Let a running read finish after a narrowing.** Claude Code checks a
  tool's permission when the call starts and lets it finish. OMGCode already
  stops a model command when its access is withdrawn and waits for it, so a
  read that outlived the change it was admitted under would be the one
  exception. Rejected.
- **Read `core.fileMode` and `core.symlinks` from the repository.** It
  would report execute-bit changes where Git does, but it opens the
  repository's own configuration to the reader, which the section filter
  closes, and a model that can run commands can set both. Rejected; the
  unstaged diff loses `chmod`-only changes instead.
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
- The mid-run cancel, the deadline, and the resource-limit kill paths of the
  worker are untested. A settings change stops the worker through the same
  cancel path; the watcher and the lease wait are tested with a stand-in for
  the worker only. The cleanup after a start failure (missing pipes, or an
  I/O thread that cannot start) is untested, because neither failure can be
  produced without injection in the platform process layer, which does not
  exist.
- Every settings command that can withdraw access lists one more folder,
  `git-reads` under the run journal folder, and waits for its live leases.

## Evidence

On Windows and on Linux (WSL, Ubuntu 24.04), a test planted a junction or
symbolic link at `.git/objects/<xx>` and at `.git/refs/heads/<dir>` that led
to another repository. An in-process read returned the other repository's
commit. The confined worker did not. An end-to-end CLI `chat` turn against a
fake model server called `workspace_git_read` and received the commit text on
Windows. On the Windows Server 2025 CI runner that turn failed with
`git_unreadable`, from `fs::canonicalize` inside the container, before the
worker used the platform resolution; the mount manager is the presumed cause
and was not confirmed. No real model has used the tool, and the cancel,
deadline, and resource-limit kill paths are untested.

## References

- [Security coding rules: Git and credentials](../security-coding-rules.md#git-and-credentials)
- [Execution contract](../execution.md)
- [ADR-0085](0085-read-git-status-with-gix-without-running-programs.md),
  [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md),
  [ADR-0109](0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md),
  [ADR-0111](0111-choose-and-chat-through-a-claude-code-connection-in-the-desktop.md),
  [ADR-0129](0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md)
