# 0183: Choose a workspace's source control account only in its settings

- Status: Accepted; amends [ADR-0164](0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md)
- Date: 2026-12-23

## Context

**Fetch origin first** in the new-session dialog runs `git fetch origin` with
the source control accounts that the workspace selects (ADR-0149). A fetch of
a private repository failed because GitHub refused the token. The operator
added an account with a new token and tried again. The fetch failed in the
same way, because recording an account does not select it for a workspace.
Nothing in the dialog or its error said which account was used or where to
change it, and the help beside the workspace's account switches named only the
model's commands.

## Decision

1. **One place.** An account belongs to the workspace, and the operator
   chooses it with the switches under **Source control accounts** on the
   workspace's page in the `settings` window, or with the trusted CLI. The
   new-session dialog offers no choice of account.
2. **The error points there.** When Git ran and failed,
   `worktree_fetch_failed` names the accounts the fetch had. A fetch that
   could not start keeps its own reason. When Git's text shows that the host
   refused access or hides the repository, the error adds fixed advice: check
   that an account is for origin's host, because Git sends a token only to its
   own host; that the token has not expired, covers the repository, may read
   its contents, and is approved by the organization; or turn on another
   account in the workspace's settings.
   Git's text selects the advice and nothing else, and it stays escaped and
   bounded.
3. **A narrow rule exception.** The error is shown in the `main` window,
   which the [security rules](../security-coding-rules.md) did not let receive
   account names. The project owner approved one exception on 2026-12-23: the
   names of the accounts a failed fetch had, in that error only, as
   display-safe text. No username, token, or other account is included.
4. **The help says so.** The help of the account switches names the
   new-session fetch, and the dialog's help names the workspace's settings.

## Alternatives considered

- **An account choice in the new-session dialog.** It was built and withdrawn
  before release. It made an account look like the session's own while it
  changed the workspace for every session. It also needed a settings command
  and the names of recorded accounts in the `main` window, both wider
  exceptions to the security rules than decision 3.
- **An account per session or per fetch.** A later `git push` could use
  another account than the fetch did, and every credentialed run, approval
  digest, and withdrawal check would need a second source of accounts.
- **An error without account names.** It needs no rule exception, but a retry
  that still uses the old account would look the same as before.

## Consequences

- The operator leaves the new-session dialog to change the account.
- The advice depends on Git's English text. In another language, the error
  still names the accounts but gives no advice.
- OMGCode still cannot check a token's access before it uses the token.
- No fetch against a real host was observed with this change.

## References

- [Workspace settings](../workspace-permissions.md#worktree-workspaces)
- [Personal access token policy for an organization](https://docs.github.com/en/organizations/managing-programmatic-access-to-your-organization/setting-a-personal-access-token-policy-for-your-organization)
