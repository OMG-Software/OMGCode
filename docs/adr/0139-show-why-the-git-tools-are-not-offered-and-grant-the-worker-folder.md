# 0139: Show why the Git tools are not offered and grant the worker's folder

- Status: Accepted
- Date: 2026-12-02
- Amends: [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)
  decision 3

## Context

Both model Git tools, `workspace_git_read`
([ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md)) and
`workspace_git_write`
([ADR-0134](0134-write-git-changes-for-the-model-behind-a-git-preference.md)),
run in the hidden `omgcode git-worker` inside the workspace's sandbox. A turn
offers them only when that worker can start. On Windows that needs two active
grants of the workspace's AppContainer: read-write on the workspace folder,
which registration records (ADR-0107), and read-execute on a folder that holds
the worker program. Only the trusted CLI `workspace container-grant` recorded
the second, and without it both tools were silently absent (ADR-0133,
Consequences).

An operator asked a desktop session that used the Claude Code connection to
address the comments on a pull request. The workspace had `read`, `write`,
`execute`, and `git` at `allow`, but its sandbox had no grant on the folder of
the release extracted under the Downloads folder. Neither Git tool was offered.
The model ran `git` through the command tool, then asked for the GitHub CLI.
Nothing in the `settings` window said why the Git tools were missing. A grant is
also bound to the folder's identity, not its path, so extracting a new release
over the old one drops it without notice.

## Decision

1. **Core reports a worker state.** `git_worker::worker_state` returns
   `Ready`, `NoProgram`, `Unavailable` (the workspace is not registered or its
   scope cannot be used), `FolderNotGranted` with the program's canonical
   folder, or `WorkspaceNotGranted`. It checks the program folder's grant
   before the workspace folder's, because registration normally records the
   second. `worker_offerable` is now `worker_state == Ready`, so when the tools
   are offered is unchanged. The state reads recorded grants and the program's
   file only and starts nothing; it says nothing about the preferences.
2. **The workspace page shows it.** Each workspace in the settings overview
   carries `git_worker`, a state and, for `folder_not_granted`, the folder's
   display-safe text. A **Git worker** line under the **Git** row of the
   **Permissions** card says **Ready** or **Not offered** and one sentence for
   the state.
3. **One button grants the folder.** For `folder_not_granted` the line names
   the folder and offers **Grant the Git worker's folder…**, which calls the new
   `settings`-only command `settings_grant_git_worker_folder` with the settings
   revision and the workspace, never a path. Windows only. Rust:
   - finds the folder again from the `omgcode` executable beside the desktop
     application, the program a desktop turn starts as the worker;
   - refuses with `invalid_request` before any dialog unless the state is
     still `folder_not_granted`, or when the folder is a filesystem or drive
     root or the home folder or one of its ancestors
     (`git_worker::too_broad_to_grant`);
   - captures the folder's identity (`git_worker::WorkerFolder`) before it
     shows one native confirmation that names the workspace and the folder,
     says the workspace's commands can then read and execute everything in it
     and that OMGCode belongs in a folder of its own, and says a copy
     extracted again at the same path needs the grant again;
   - records the grant through `git_worker::grant_worker_folder`, with the
     revision the operator confirmed. It applies core's scope, identity,
     overlap, and limit checks as any read-execute grant does, and refuses
     before anything is recorded when the folder at the path is no longer the
     one captured, so a folder put there while the confirmation was open is
     never granted, as a profile assignment's grants are bound
     ([ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)).

   No folder dialog opens: the folder has one right answer, as for the
   workspace folder's own grant
   ([ADR-0104](0104-grant-the-workspace-folder-read-write-without-a-folder-dialog.md)).
4. **Nothing is granted on its own.** Registration, the overview, and a turn
   grant nothing new
   ([ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md)).
   The trusted CLI command is unchanged.
5. **ADR-0133 decision 3 is amended.** It said the decision added no grant
   path of its own; the `settings` window now has one, and shows why the tools
   are withheld.

## Alternatives considered

- **Grant when a workspace is registered or the tools are first offered.** It
  changes a folder's access-control list without a separate, revocable
  decision, which ADR-0060 forbids, and the folder can be wide, such as a
  Downloads folder that holds the executable loose.
- **Tell the model why the tools are absent.** The model cannot grant, and the
  note would cost every request and carry host paths into model-facing text.
  The operator is the one who can act.
- **Copy the worker into application storage and grant that copy.**
  Application storage holds credentials and journals, and no part of it is
  granted to a sandbox by design. A second copy would also have to be kept in
  step with the release.
- **Open a folder dialog, as Grant folder… does.** The dialog would offer a
  choice with one valid answer.
- **Accept any folder, as the generic grant does.** There the operator chooses
  the folder in a dialog. Here Rust chooses it, so a drive root or the home
  folder could be confirmed without the operator having picked it. Those are
  refused; a narrower folder such as Downloads is allowed, and the
  confirmation says that everything in it becomes readable.

## Consequences

- The operator sees why the Git tools are missing, and on Windows one
  button and one confirmation fix the usual case.
- A release extracted again at the same path shows **Not offered** with the
  folder again. The earlier grant stays listed under **Sandbox grants**.
- The settings overview now reads the worker program's file and, on Windows,
  each workspace's grants and program folder identity on every read. It starts
  nothing.
- On Linux the state is `ready` or `no_program`, and the command is refused as
  `unsupported_platform`.
- The desktop has 83 commands, 43 of them in `settings`.
- Core tests make real grants on temporary folders on Windows to check each
  state, including a grant on a folder since replaced at the same path, and
  that a captured folder replaced before its grant is refused. App tests
  drive the command with a scripted prompt, including one real grant that the
  fixture revokes and a folder replaced while the confirmation is open. The broad-folder refusal is tested in core only,
  because the app tests cannot place the program in a root or the home folder.
  No native dialog was observed, and the running desktop application was not
  driven.

## References

- [ADR-0133](0133-read-git-history-for-the-model-in-a-confined-worker.md),
  [ADR-0134](0134-write-git-changes-for-the-model-behind-a-git-preference.md),
  [ADR-0104](0104-grant-the-workspace-folder-read-write-without-a-folder-dialog.md),
  [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md),
  [ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md),
  [ADR-0111](0111-choose-and-chat-through-a-claude-code-connection-in-the-desktop.md)
- [docs/execution.md](../execution.md#git-worker)
- [docs/desktop-interface.md](../desktop-interface.md)
