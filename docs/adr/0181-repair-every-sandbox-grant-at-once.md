# 0181: Repair every sandbox grant at once, and allow editor notes in a fetch's repository configuration

- Status: Accepted
- Date: 2026-12-22
- Amends: [ADR-0139](0139-show-why-the-git-tools-are-not-offered-and-grant-the-worker-folder.md)
  (the grant on a deleted folder, and a rejected alternative),
  [ADR-0149](0149-sign-source-control-accounts-in-through-git-credential-manager-and-give-validated-git-and-gh-runs-a-workspaces-accounts.md)
  decision 10 (the allowed configuration keys)

## Context

An operator on Windows could not create a session worktree
([ADR-0164](0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md)):

- With **Fetch origin first**, the fetch was refused because the repository's
  configuration sets `branch.*.github-pr-owner-number`. The GitHub pull
  request extension of VS Code writes that key; Git does not read it.
- Without it, the Git worker had no grant (`git_worker_not_granted`).

The operator extracts each release to a new folder. A grant belongs to a
folder's identity, so each update drops the worker's grant for every
workspace, and the relay's for every Claude Code connection. ADR-0139 grants
one workspace at a time and says that the grant on a deleted folder cannot be
revoked. An attempt left it `revoking`, which refuses every run of the
workspace with no way out.

## Decision

1. **One repair.** **Repair sandbox access…** on the **Sandbox grants** page,
   and on a workspace's **Git worker** line when a grant is the cause, calls
   the new `settings`-only command `settings_repair_access` with the settings
   revision only. Windows only.
2. **Core plans it.** `ControlStore::plan_access_repair` changes nothing. For
   every workspace, with its session worktrees, it plans to revoke a grant
   that is `pending` or `revoking`, whose folder was moved, replaced, or
   deleted, whose access-list entry is gone or too weak, or that is on an
   earlier release's folder that nothing else needs. It plans to grant what is
   then missing: read-write on the workspace's and each worktree's own folder,
   and read-execute on the running release's folder, the assigned
   profiles' roots, and the workspace's package cache root, without which its
   runs are refused; each granted folder with `execute` gets the access
   recorded for it. A usable read-execute grant the operator chose is
   made again when only its entry was lost. A grant whose entry cannot be read
   is kept and named, never reported as in place; a connection with one such
   grant keeps all of them, even if another is missing. A Claude Code connection without
   an active grant and a live access-list entry for each folder it uses now
   has its grants revoked and made again. One that holds none is granted too,
   as a workspace is, so a grant that failed after its revocation is retried;
   the confirmation lists it apart. All connections are revoked before any is
   granted, because a grant on a folder that is gone refuses the sign-in
   folder of every other connection. A running release whose folder cannot be
   opened is named, not taken as absent, and so is a missing `omgcode` program
   beside the desktop application.
3. **One confirmation.** The native dialog names every folder with its access
   and workspaces, every grant removed, every connection with its folders, and
   what is left alone and why. A plan holds about 40 steps, whole workspaces at a time, and
   says when more remain. Core plans again under its lock and refuses a plan
   that differs from the confirmed one, or a changed settings revision. The
   plan holds each folder's identity, also the running release's for a
   connection, so another folder put at the same path is refused.
4. **No new rule.** Every step uses the existing grant and revoke methods,
   with their scope, overlap, identity, and limit checks. Planning applies
   the same rules, counting what the plan itself revokes and grants, so a grant
   that would be refused is named instead. A workspace is planned again until
   nothing more is refused, because a grant that stays frees no place under
   the limit; a folder that another planned grant reaches takes none. An active
   grant that cannot be made again is then not revoked, also while its
   workspace's own folder is not where it was recorded. Nor are a connection's grants while another
   grant that stays, such as one on a drive that is not connected or in a
   workspace left for the next plan, would refuse the new ones. A `pending` or
   `revoking` grant is still revoked, because it refuses every run; if it
   cannot be made again, the confirmation says so and why, and asks the
   operator to grant a folder that nothing else records. A release folder
   that is a drive root, the home folder, or an ancestor of it is not granted.
   A folder whose list only an administrator can change is skipped. Every step
   is attempted, a grant whose list change fails is revoked again, and the
   command reports what failed. Its errors give a folder's own name without
   the path, which only the native confirmation shows. Runs and Claude Code turns that lose a grant
   are stopped and waited for. A connection is granted again only after its
   turns were observed ended, because a `claude` still running would get its
   access back. One whose turns did not end holds no grant, so the next repair
   plans it, and waits for it, again.
5. **A revocation follows the folder.** When the recorded folder is not at its
   path, a revocation opens it by its volume and file identifier with
   `OpenFileById`. A moved folder's entry is removed where it is. A folder
   that no longer exists has no entry, so its grant is recorded as revoked.
   This applies to every container revocation, also from the trusted CLI, and
   to Claude Code grants.
   - Only NTFS is accepted, and only while the recorded volume is at its drive
     letter. Anything else fails as before.
   - Windows documents no error for an absent identifier. NTFS is assumed to
     answer `ERROR_INVALID_PARAMETER`, which a malformed call would too, so
     the same call must first open the volume's root by its own identifier.
     A Windows test covers a moved and a deleted folder.
6. **Notes in a repository's configuration.** A credentialed run also accepts
   `branch.*.github-pr-owner-number`, `branch.*.github-pr-base-branch`,
   `branch.*.vscode-merge-base`, `branch.*.gh-merge-base`, and
   `remote.*.github-pr-remote`. Git reads none of them. `remote.*.gh-resolved`
   is accepted for `git` only: `gh` takes the repository it contacts from it.
   The rule of ADR-0149 stands: no accepted key starts a program or changes a
   transport.

## Alternatives considered

- **Repair without asking when a new release starts.** It changes access lists
  with no decision by the operator, which
  [ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md)
  forbids.
- **Revoke everything and grant it again.** It stops every run even when one
  grant is missing, and a failure halfway leaves working workspaces broken.
- **Copy the worker to a fixed folder.** ADR-0139 rejected it: a second copy
  must be kept in step with the release.
- **Record a grant as revoked whenever its path is gone.** A moved folder
  would keep access that OMGCode no longer lists.
- **Ignore every unknown configuration key.** A key that a later Git or `gh`
  reads as a program or a proxy would pass. The list stays closed.
- **Add a CLI command.** The trusted CLI can already grant and revoke each
  folder. It can be added later over the same core calls.

## Consequences

- After an update the operator uses one button and one confirmation.
- The repair gives every workspace read access to the release folder, also one
  whose Git tools were never used. The confirmation names each.
- A read-execute grant on a folder the operator chose is recorded nowhere
  else. If its replacement fails or the repair is interrupted, a later repair
  does not know it. The confirmation and the error ask the operator to grant
  it again.
- Another extension's key can still refuse a fetch. The refusal names it.
- While a Claude Code connection's sign-in folder is not where it was recorded,
  core refuses every container grant. The repair then says so for each folder,
  and works again once the folder is restored or the connection is removed.
- The Windows tests pass in CI, with real access lists. The repair was not
  observed in the running desktop application, nor was its native dialog.

## References

- [Execution](../execution.md)
- [Desktop interface](../desktop-interface.md)
- [Security baseline](../security/baseline.md): LOCAL-ACC-1 to LOCAL-ACC-4,
  LOCAL-WEB-1, LOCAL-WEB-5, DASA-1.4.1, DASA-1.4.2, and DASA-1.8.1
