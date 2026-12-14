# 0152: Guide a first run through setup in the settings window

- Status: Accepted
- Date: 2026-12-14
- Amends: [ADR-0136](0136-group-the-settings-window-into-six-pages-of-cards.md)
  for the settings window's navigation

## Context

A new operator who starts the desktop shell sees an empty session tree. Chat
needs a model connection. A session needs a registered workspace, a workspace
needs a development root, and commands need a toolchain profile assigned to the
workspace. Git, gh, and reviews need a source control account. Each of these
has its own page in the `settings` window (ADR-0136), but nothing says which to
visit first, or that they are needed at all. The operator asked for a first-run
wizard with five steps in this order: a workspace root, toolchain generation,
source control accounts, LLM connections, and a first workspace with its
settings. A final step then says setup is done.

The window's contracts constrain any guide. The webview has no authority. Each
control sends identifiers and the revision, and Rust opens every folder dialog
and confirmation (ADR-0059, ADR-0060). A change that widens access still needs
its native confirmation. The settings store is an append-only journal that an
older build refuses when it sees an action it does not know.

## Decision

1. **The guide is a mode of the `settings` window.** It adds no window and no
   capability. Its step list replaces the navigation. Each step shows cards
   that the window's pages already have, wired to the same actions, so every
   control sends the same command with the same arguments and gets the same
   native dialogs as on its page:
   1. **Workspace root**: the **Development root** card from **All
      workspaces**. The guide calls it the workspace root, since that is the
      folder every workspace sits in.
   2. **Toolchains**: the **Toolchain profiles** card, with discovery
      (ADR-0103) first.
   3. **Source control**: **Add account…** and the account cards from
      **Source control** (ADR-0149), then the **Git** commit identity card
      (ADR-0134).
   4. **Model connections**: the **Connections** page's cards (ADR-0064,
      ADR-0092).
   5. **First workspace**: **Register workspace…**, then the page of the
      workspace just registered, without its removal card: permissions,
      toolchain profile assignments, accounts, folders, and instructions.
      The registration's reply names the registered workspace, new or the
      existing one for the same folder, and the guide selects it.

   A sixth screen, **Done**, sums up what each step recorded, read from the
   overview, and offers **Finish setup**.
2. **Moving through the guide is display state.** **Back**, **Next** (or
   **Skip** while a step has nothing recorded), and the step list move between
   steps without a command. A step shows a check when what it asks for is
   recorded: a root, a toolchain profile, an account, a connection, or a
   workspace. A step is never required, because each later page explains
   what is missing when it matters. Registration stays disabled until a root
   is set, as it is on **All workspaces**.
3. **Finish and Skip setup record one marker.** The new `settings` command
   `settings_finish_setup` takes no arguments and opens no dialog, because it
   grants nothing. It writes `{"version":1,"finished":true}` to
   `<data_root>/desktop-v1/setup.json` through the chat preferences' storage
   rules: bounded, strictly parsed, and replaced through a synced temporary
   file. It then returns the overview, whose new `setup_finished` field the
   window reads. The window then shows **All workspaces**.
4. **The first answer is recorded, so it stays stable.** With no marker,
   setup counts as not finished when the settings store is absent or still at
   revision 0. A store above revision 0 counts as finished, because someone
   already configured this data root through the CLI or an earlier build.
   Either answer is written at once, so choosing a root during the guide does
   not end the guide on the next launch, and an existing installation never
   sees it. The answer is decided while the settings store is held open, so
   its exclusive lock orders the decision against any other process that
   configures the store or decides, and **Finish setup** writes under the
   same lock, so no other process's first answer can replace it. An answer that cannot be written is kept
   in the process and written again on each read, so a root chosen meanwhile
   cannot turn it into "finished". A marker that exists but cannot be used
   counts as finished and is left alone. A poisoned lock also counts as
   finished. An uncertain answer never opens the guide on its own.
5. **Rust decides at launch.** Before any window loads, the shell asks the
   service whether setup is finished. It asks before the window loads because
   the `settings` window's first read creates the store. The launch check
   opens the store, creating it empty when it is absent, and decides under its
   lock. When setup is not
   finished, the shell shows the `settings` window in front of `main`. The
   window opens on the guide when its first overview says setup is not
   finished. Later reads never reopen the guide, so a refresh or focus change
   does not throw the operator back to the first step. If the store cannot be
   read at launch, the guide stays closed and the window reports the failure
   when it is opened.
6. **The guide can be run again.** A **Setup** group closes the navigation
   with a **Setup guide** entry, which opens the guide at its first step
   without a command. A scope from the main window's **Workspace settings**
   takes precedence over the guide. The guide returns with **All settings**.

## Alternatives considered

- **A separate wizard window.** It would need its own capability, policy
  entries, and copies of every control that the settings window already
  checks. A mode of the existing window reuses them unchanged.
- **The marker as a settings store action.** The store is the audited journal
  of permissions. A new action would make the journal unreadable to an older
  build, and the marker records nothing about access. A small desktop file
  beside the chat preferences has neither cost.
- **A field in the chat preferences file.** That file is parsed strictly. An
  older build would refuse it after an upgrade and a downgrade, and lose the
  operator's chat defaults rather than only the marker. The `main` window also
  writes it.
- **Show the guide whenever nothing is configured, with no marker.** An
  operator who chose a root and closed the window would not see the guide
  again. One who skipped everything would see it on every launch.
- **Required steps.** A connection, root, or account cannot always be added at
  first run, for example offline or without a token. Each page already says
  what is missing, so every step can be skipped.
- **Rust hides the window on Finish.** Showing the ordinary pages afterwards
  tells the operator where each choice lives. Closing the window still hides
  it.

## Consequences

- A first launch on an empty data root opens the `settings` window on the
  guide. Upgraded installations whose store has any revision are unaffected.
  The CLI's `workspace status` alone creates a revision-0 store, so the
  desktop then still offers the guide.
- There are now 102 commands, 56 of them in `settings`. Every change the guide
  makes uses an existing command, dialog, and confirmation.
- `setup.json` is a new desktop file. Removing it while the store is at
  revision 0 offers the guide again. Otherwise the marker is written as
  finished.
- The guide was tested in Vitest against a fake IPC layer and the browser
  mock, and its marker in Rust unit tests against a temporary data root. The
  real shell's launch-time showing of the window, its native dialogs during
  the guide, and Windows were not observed.

## References

- [Desktop interface: settings window](../desktop-interface.md#settings-window)
- [ADR-0059](0059-configure-trusted-settings-in-an-isolated-desktop-settings-window.md),
  [ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md),
  [ADR-0080](0080-move-chat-budgets-to-settings-and-add-workspace-instructions.md),
  [ADR-0103](0103-generate-toolchain-profiles-from-installed-toolchains.md),
  [ADR-0136](0136-group-the-settings-window-into-six-pages-of-cards.md),
  [ADR-0149](0149-sign-source-control-accounts-in-through-git-credential-manager-and-give-validated-git-and-gh-runs-a-workspaces-accounts.md)
