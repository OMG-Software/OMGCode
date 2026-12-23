# 0183: Choose the source control account of a new session's fetch in its dialog

- Status: Accepted; amends [ADR-0059](0059-configure-trusted-settings-in-an-isolated-desktop-settings-window.md),
  [ADR-0149](0149-sign-source-control-accounts-in-through-git-credential-manager-and-give-validated-git-and-gh-runs-a-workspaces-accounts.md),
  and [ADR-0164](0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md)
- Date: 2026-12-23

## Context

**Fetch origin first** runs `git fetch origin` with the source control
accounts that the workspace selects. The new-session dialog neither named
those accounts nor let the operator change them.

On 2026-12-23 the operator's fetch of a private repository failed because
GitHub refused the token. They added an account with a new token and tried
again. The fetch failed in the same way, because recording an account does not
select it for a workspace, and nothing in the dialog said which account was
used. The message was Git's own, "Write access to repository not granted",
for a fetch that only reads. The operator asked to choose the token in the
new-session window.

Two rules stood in the way. The `main` window received no account name, and a
settings change ran only from the `settings` window (ADR-0059).

## Decision

1. **A choice under the fetch.** While **Fetch origin first** is on, the
   dialog shows **Source control account**. Its first entry is what the
   workspace uses now and changes nothing. The others are the recorded
   accounts that the workspace does not use, by name and host. With no
   recorded account, the dialog says where to add one.
2. **It changes the workspace.** An account belongs to the workspace, so the
   fetch and the session's later Git commands use the same token. The operator
   chose this over an account for one fetch only.
3. **Same check, dialog, and record.** Before `session_create`, the dialog
   calls the `main` window's `workspace_account_select` with the workspace's
   identifier and the account's name. Rust shows the native confirmation of
   the `settings` switch, with a note that the change applies to every session
   in the workspace and stops commands that still run with a replaced account.
   It then makes the same core call. The revision is the one Rust read for the
   confirmation, so a change made while the dialog is open is refused. An
   account already in use opens no dialog and records nothing. The command
   cannot end a selection, and a session worktree is refused, because it
   follows its parent.
4. **What the `main` window sees.** `workspace_list` adds each workspace's
   account names, and every recorded account's name and host in words. It
   carries no username, token, credential identifier, or sign-in state.
5. **Order and failure.** A declined or refused change creates nothing and
   keeps the prepared provider choice. An accepted change stays when the fetch
   then fails, and the dialog shows it as the workspace's own.
6. **A failed fetch says more.** The message names the accounts the fetch had.
   When Git's text shows that the host refused access, it adds fixed advice:
   check that the token has not expired, covers the repository, may read its
   contents, and is approved by the organization, or choose another account.
   Git's text selects the advice and nothing else, and it stays escaped and
   bounded.

The [security rules](../security-coding-rules.md) now name this one command
and these fields as exceptions.

## Alternatives considered

- **An account for one fetch only.** The session's later `git push` would use
  the workspace's other account and could fail for the reason just avoided. It
  would also need a run whose account the workspace does not select, which the
  runner refuses (ADR-0149).
- **An account per session.** Every credentialed run, approval digest, and
  withdrawal check reads the workspace's selection. A second source of
  accounts is a larger change to a security control than this problem needs.
- **A link to Settings only.** It adds no command to the `main` window, but
  the operator would leave a half-filled dialog to find another page.
- **An argument of `session_create`.** The confirmation would open inside a
  call that also redeems the provider choice and creates files, so a declined
  dialog would cost more to undo.
- **Preselecting the account that matches `origin`.** Core would have to read
  the repository's configuration for a label. The confirmation already names
  the host and any account it replaces.

## Consequences

- A compromised `main` webview can ask for the confirmation. It cannot answer
  it, and the text comes from Rust. The same holds for the provider choice
  (ADR-0120).
- The `main` window can show the names of recorded accounts.
- The advice depends on Git's English text. In another language, the message
  still names the accounts but gives no advice.
- OMGCode still cannot check a token's access before it uses the token.
- Tests use a scripted prompt and the browser mock. No native dialog and no
  fetch against a real host was observed with this change.

## References

- [Desktop interface](../desktop-interface.md)
- [Workspace settings](../workspace-permissions.md#worktree-workspaces)
- [Managing personal access tokens](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens)
- [Personal access token policy for an organization](https://docs.github.com/en/organizations/managing-programmatic-access-to-your-organization/setting-a-personal-access-token-policy-for-your-organization)
