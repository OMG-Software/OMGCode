# 0115: Apply workspace preference changes without a confirmation

- Status: Accepted
- Date: 2026-11-29
- Implemented: version 0.77.0
- Amends: [ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md)
  for which changes need a native confirmation, and
  [ADR-0090](0090-set-every-file-write-tool-limit-at-once.md) for **Set all**

## Context

ADR-0060 required a native confirmation before every desktop settings change
that widens access. For a workspace's preferences that meant a message box,
**Allow more access**, each time a preference or a file-write tool limit moved
towards Allow: from Deny to Prompt or Allow, or from Prompt to Allow. The box
named each widened preference with its old and new state.

The operator found it more annoying than useful. The operator opened the
`settings` window, moved a control, and then answered a second question about
the same choice.

Facts established before the decision, on 2026-11-29:

- Only `settings_set_permissions` raised this box. It is the only command that
  sets a workspace's `read`, `write`, `execute`, `task_network`, `model_tools`,
  `host_services`, and `web_fetch` preferences and its six file-write tool
  limits.
- A preference decides what a model call needs, and `execute` is also the
  live check that the trusted `run` command makes before it starts a program.
  Raising one starts nothing by itself. At `prompt`, each model call still
  waits for a trusted single-use approval, and a command, model or CLI, still
  needs an assigned toolchain profile
  ([ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md),
  [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)).
  A fetch under `allow` still reaches only the hosts on the workspace's
  allowlist, and changing that list keeps its own confirmation
  ([ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)).
- The command is authorized for the `settings` window only. No other window
  and no model output reaches it.
- The settings change is recorded with the same revision check and audit event
  as the CLI, so a change stays visible in the settings history.

## Decision

1. **`settings_set_permissions` shows no dialog.** It applies the preference
   set it is given, in either direction, with the revision the window read. A
   change made meanwhile still fails with `stale_revision`.
2. **The service takes no prompt.** `DesktopService::settings_set_permissions`
   loses its `SettingsPrompt` argument, so no dialog can open on this path, and
   a later edit cannot bring one back without changing the signature.
3. **Nothing else changes.** These settings changes keep their native
   confirmation: setting the development root, registering and unregistering
   a workspace, setting a package cache root, adding a web host to a
   workspace's allowlist, every toolchain, package-network, container-grant,
   and Claude Code change, turning a skill on at a scope and removing a skill,
   the model connection choices, and the **Allow host** button in the
   approvals window. Importing a skill and turning one off never asked and
   still do not. A model call's approval in the approvals window is
   unchanged.
4. **`write` and the tool limits keep their rule.** A file-write tool limit
   can only narrow `write` (ADR-0063). **Set all** still sends the whole
   preference set once, now with no box.

## Alternatives considered

- **Keep the box for `allow` only.** Rejected for now. `allow` is the state
  that removes per-call approval, so a box there has the most value, but the
  operator asked for the box to go, and a state-dependent rule is harder to
  predict than none.
- **Keep the box for `execute` only.** Rejected for the same reason, and
  because `execute` alone starts no program: a model or CLI command also
  needs an assigned profile, which is confirmed.
- **Ask once per session, or add a "do not ask again" choice.** Rejected. A
  saved opt-out is a persistent setting that weakens a control, and the
  frontend may not keep web storage.
- **Replace the box with an undo notice in the window.** Not built. The
  settings history already records the change, and a revert is the previous
  control state. It can be added if a mistaken raise becomes a problem.

## Consequences

- Moving a preference control takes one click. **Set all** changes six limits
  with one click and no box.
- **Accepted risk.** The box was a native check, outside the webview, that a
  raise was the operator's own act. Without it, script running in the `settings`
  window could raise a workspace's preferences, including to `allow`. This
  is the one place the box stood between a script and the setting. The Tauri
  command policy allows the command from the `settings` window only, and the
  frontend source has no `innerHTML`, `outerHTML`, `insertAdjacentHTML`, or
  `document.write`, so text it shows (workspace names, imported skill text)
  becomes text nodes. The window does show text the operator imported, so
  this is a reduction of the risk, not proof of its absence, and no script
  injection test was run for this decision.
- A raised preference still needs the rest of its chain: a model command also
  needs an assigned profile and, on Windows, the container grants that
  assignment records.
- The desktop contract, the security coding rule, and `AGENTS.md` no longer
  list a workspace's preferences among the changes that need a confirmation.
- The Rust tests that expected `cancelled` for a declined raise are replaced
  with tests that a raise applies and that the service has no prompt.

## References

- [ADR-0059](0059-configure-trusted-settings-in-an-isolated-desktop-settings-window.md)
- [ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md)
- [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)
- [ADR-0090](0090-set-every-file-write-tool-limit-at-once.md)
- [Desktop interface](../desktop-interface.md)
- [Security coding rules](../security-coding-rules.md)
