# 0153: Prepare the Linux desktop's cgroup before it starts any child

- Status: Accepted
- Date: 2026-12-14

## Context

On Linux every run with tree limits needs its runner in a delegated cgroup v2
(ADR-0031). On first use the runner moves itself into an
`omgcode-supervisor` leaf and writes `+memory +pids` to the delegated
cgroup's `cgroup.subtree_control`. The kernel's no-internal-process rule
refuses that write with `EBUSY` while the delegated cgroup holds any process.
A child starts in its parent's cgroup, and moving a process moves only that
process.

The desktop prepared its cgroup lazily, at the first limited run: a Claude
Code turn (ADR-0109, ADR-0111) or a command tool call. By then Tauri had
already started the WebKit network and web processes, which stayed in the
delegated cgroup. The write always failed, so every Claude Code turn ended
with `claude_code_failed` before `claude` started. The journals record such a
turn only as `turn.failed` with `model_error`. This was observed with the
0.99.0 Fedora 45 package started from its desktop entry: five Claude Code
turns failed within about 30 ms each, and the delegated cgroup held four
WebKit processes and an empty `cgroup.subtree_control`. The documented
launch, `systemd-run --user --scope -p Delegate=yes -- omgcode-desktop`, has
the same fault, because the WebKit processes start in the new scope too.

The packaged desktop entry started `omgcode-desktop` directly, in whatever
cgroup the session's launcher chose. That cgroup belongs to the user but is
not delegated to the application.

## Decision

- `omgcode-desktop` calls `check_tree_limits` once it has parsed its command
  line and before it opens the service or starts Tauri, so before it starts
  any child process. On Linux this moves the process into the supervisor
  leaf and enables the controllers. Every later child, the WebKit processes,
  the operator's terminal, and the Git worker included, starts in the leaf,
  and the delegated cgroup holds only run cgroups. On Windows the call does
  nothing.
- A failure is printed to stderr and the application still starts. Chat with
  connections that start no limited run keeps working; each limited run
  prepares again and reports its own failure, as before.
- The Linux desktop entry starts the application with
  `systemd-run --user --scope --quiet -p Delegate=yes -- omgcode-desktop`, so
  the cgroup is delegated to it by its owner. The command line has no
  argument, so it needs no `--expand-environment=no` and runs on systemd
  before 254.
- Core, the runner, and the CLI are unchanged: the checks of ADR-0031 still
  decide whether limits are available.

## Alternatives considered

- **Move the WebKit processes into the leaf at the first run.** The desktop
  would have to find and move processes it did not start, and any helper
  started in between would fail the run again. Rejected.
- **Start limited runs from a separate supervisor process.** It would keep the
  desktop's own children away from the delegated cgroup, but it adds a process
  and a protocol for a fault that ordering removes. Rejected for now.
- **Only change the desktop entry.** The new scope would still hold the WebKit
  processes, so the write would still fail. Rejected.
- **Only prepare early, without `systemd-run`.** It works in a user-owned
  launcher scope, but that cgroup is not delegated, and systemd may change
  its controllers. The entry is the supported launch; a direct launch still
  prepares and works where the checks allow it.
- **Add a package dependency on systemd.** Every distribution of ADR-0151
  ships `systemd-run` on a systemd desktop, and the install check containers
  would gain a service manager they never run. Rejected; the requirement is
  documented instead.

## Consequences

- The desktop moves itself into a leaf of whatever cgroup it starts in, also
  when the checks then fail. That leaf is the one the CLI and the old first
  run already used.
- The desktop entry fails to start the application on a system without
  `systemd-run` or without a user service manager. Start `omgcode-desktop`
  directly there; limited runs then work only where the checks allow them.
- A turn that still cannot use limits reports `claude_code_failed`, and the
  reason appears only on stderr.
- Verified: two platform tests in a delegated scope show that a helper started
  before preparation makes it fail with `ResourceBusy`, and that one started
  after joins the leaf while a limited run succeeds. Not verified: the desktop
  crate was not built or started on the Linux host where the fault was seen,
  because its GTK and WebKit development files are not installed there, and
  no Linux desktop turn of the real `claude` has run.

## References

- [ADR-0031: Limit whole run trees with job objects and delegated cgroups](0031-limit-whole-run-trees-with-job-objects-and-delegated-cgroups.md)
- [ADR-0109: Drive the signed-in Claude Code CLI as a model connection](0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md)
- [ADR-0111: Choose and chat through a Claude Code connection in the desktop](0111-choose-and-chat-through-a-claude-code-connection-in-the-desktop.md)
- [ADR-0151: Publish Linux distribution packages in the latest release](0151-publish-linux-distribution-packages-in-the-latest-release.md)
- [Execution contract: Linux delegated cgroup](../execution.md#linux-delegated-cgroup)
- [Linux cgroup v2: no internal process constraint](https://docs.kernel.org/admin-guide/cgroup-v2.html#no-internal-process-constraint)
- [systemd: Control Group APIs and Delegation](https://systemd.io/CGROUP_DELEGATION/)
