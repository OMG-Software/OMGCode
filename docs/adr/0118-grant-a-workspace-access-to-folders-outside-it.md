# 0118: Grant a workspace access to folders outside it

- Status: Accepted
- Date: 2026-11-29
- Implemented: version 0.80.0
- Amends: [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)
  for where a preference applies,
  [ADR-0070](0070-keep-checkpoints-in-a-protected-per-workspace-omgcode-folder.md)
  for whose folder keeps a checkpoint, and
  [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)
  for which folders a container may be granted

## Context

A workspace is one folder under the development root. A model that must read
another project, a reference folder, or a toolchain outside the workspace could
not: every file tool took a workspace-relative path, the broker opened exactly
one root plus one workspace beneath it, and a command's sandbox held the
workspace and the folders of an assigned toolchain profile.

Facts established before the decision, on 2026-11-29:

- Settings are an append-only journal of events replayed into a snapshot
  ([workspace settings](../workspace-permissions.md)). Each workspace holds one
  `PermissionSet`; there was no per-folder permission or list of extra folders.
  The nearest analogue is the one package cache root per workspace.
- The file layer, the file audit, the model action journal, approval bindings,
  and the checkpoint stores of ADR-0070 all key on a `WorkspaceId`. The
  checkpoint folder is the scope directory's own `.OMGCode`, on the same volume.
- The platform broker opens a root and a directory beneath it and re-checks the
  identity and creation time of the directory it walks to. It never needed the
  root's identity to be recorded, because everything after the walk is relative
  to the opened directory.
- A command's sandbox lists read-only and read-write paths. Read and execute
  travel together, and read-write includes execute (Landlock on Linux; a
  per-workspace AppContainer with recorded access-control grants on Windows,
  ADR-0107). `check_grant_scope` refused read-write grants outside the
  workspace folder and read grants inside the development root but outside the
  workspace.
- The security rules restrict a session to its active workspace by default,
  require every folder to come from a native dialog Rust opens, and require a
  native confirmation before a change that widens access.

## Decision

1. **A workspace holds granted folders.** A granted folder records one existing
   directory (identity and creation time, as a workspace does), a name, and
   three independent flags: `read`, `write`, and `execute`. At least one is
   set. A workspace holds at most 16. It is configuration and authorizes
   nothing by itself. Three events record it: add, change access, and remove.
   Unregistering the workspace drops its folders and their checkpoint records;
   no folder on disk is touched.
2. **The flags widen where, not how.** The workspace's own `read`, `write`, and
   `execute` preferences still decide whether a call is denied, asks for an
   approval, or runs (ADR-0063). A granted folder's scope is its workspace's
   preferences with each operation the folder lacks set to `deny`. A call that
   names a folder without the needed flag is denied; a tick never turns a
   denied preference on.
3. **A granted folder is a scope.** Its identifier has the shape of a workspace
   identifier, no workspace has it, and the file broker, file audit, approval
   digests, and checkpoint stores take it where they took a workspace
   identifier. The approval record and the model action journal keep the owning
   workspace's identifier, and the journal names the folder in its target.
   Policy resolves a scope to its owning workspace. Code that has not been
   taught about scopes finds no workspace and fails closed.
4. **Only safe folders are accepted.** The folder must exist and be a
   directory. It must not be a filesystem or drive root, the home folder or any
   ancestor of it, or application storage. It must not be the workspace, contain
   it, or lie inside it, and it must not overlap another folder of the same
   workspace (the same folder may be granted to two workspaces), and it must
   not overlap a Claude Code connection's sign-in folder. Both admission
   paths check this, so the order of registration makes no difference. Its name must
   pass the broker's name rules, which refuse `.OMGCode` and Windows device
   names. No list of sensitive folders such as `~/.ssh` is kept: the operator
   chooses the folder in a native dialog and confirms a message that names it.
5. **The broker opens a folder through its parent.** The folder's parent is
   captured at each use as the walk's anchor, and the broker refuses unless the
   folder's recorded identity and creation time match. A folder that is a mount
   point, or on another volume than its parent, is refused by the broker's own
   rules and cannot be used.
6. **The model names a folder with an optional `folder` argument.** The eight
   file tools (`read`, `list`, and the six write tools) take it; when it is
   absent the path is workspace-relative as before. The read and list tools need
   the folder's `read` flag. The six write tools need `write` and `read`, because
   every write tool first reads its target, as the workspace's write tools need
   `read` too, so a folder with `write` alone is not offered to them. The
   property is advertised, with the names that carry what the tool needs as its
   allowed values, only when the workspace holds such a folder, so a workspace
   with none sends tool definitions byte for byte as before. An unknown name or a missing flag is a
   recoverable result, recorded as refused, and the turn continues (ADR-0099).
   An approval digest and the action journal's target bind the folder.
7. **A checkpoint stays in the granted folder.** An edit or delete of an
   existing file keeps its checkpoint in the folder's own `.OMGCode`, created on
   the first such write under the rules of ADR-0070, and the trusted CLI restores
   it by the folder's scope identifier. Removing the grant drops the checkpoint
   record and leaves `.OMGCode` in place, so granting the same folder again
   needs it moved or emptied, as registering a workspace again does. On Windows
   the broker refuses a folder whose permissions name an untrusted principal;
   such a folder can be read, listed, and written to by create, rename, and
   directory creation, but an edit or delete fails with the broker's refusal.
8. **`execute` puts the folder in the command sandbox.** A folder with `execute`
   is readable and runnable by a model command, and writable as well when
   `write` is also set. Read without execute adds nothing to a command: it
   concerns the file tools only. On Linux the paths join the Landlock rules. On
   Windows the folder's container grant is recorded, applied, and revoked
   through the ADR-0107 mechanism, which changes the folder's access-control
   list for the workspace's container; that is allowed for a granted folder
   only, for read-execute, or read-write when `write` is set, and only when this
   account can change the folder's access. Losing `execute`, losing `write`
   while `execute` stays, and removal stop a running command that held the
   access, as a container revocation does. The record never claims less than
   the native grant gives: widening is recorded first and then granted, so a
   crash between them leaves a command refused for lack of access, and
   narrowing revokes first. Only an `active` grant of the wanted level counts
   as matching; a `pending` or `revoking` one is revoked and made again. Adding
   a folder and an ordinary container grant on the same directory for the
   same workspace is refused in either order, regardless of the flags.
   The native grant record identifies its owning folder grant by scope ID.
   Folder changes and failed adds revoke only the native grant they own.
   Older records without an owner still open. An unowned record on a folder
   with `execute` needs explicit container revocation before folder access
   can change or the folder can be removed. A file-only folder can be removed
   independently of an unowned record.
9. **The desktop adds a folder through two native steps.** The `settings` window
   sends the workspace, the three flags, and the revision. Rust opens the
   native folder dialog, then a native confirmation that names the folder and
   the operations, and says on Windows that `execute` changes the folder's
   permissions. Widening (adding a folder, or ticking a flag) confirms;
   narrowing and removal do not. A granted folder is not a workspace
   preference, so [ADR-0115](0115-apply-workspace-preference-changes-without-a-confirmation.md),
   which removes the box for preference changes, does not apply: like a package
   cache root or a web host, a folder keeps its confirmation. No request carries
   a path, the webview gains no authority, and the trusted CLI offers
   `folder-add`, `folder-set`, `folder-remove`, and `folder-list`.
10. **Saved results from a folder are replayed only while it is readable.** A
    tool result from a resolved grant carries `folder` and `folder_id` in its
    JSON body. File text sits inside a string value. Saved tool results and any
    compaction summary built from them replay only when the workspace still
    allows model reads and each original grant still has `read`. Restoring
    `read` on the same grant restores replay. A new grant has its own ID, even
    if it reuses the name. One withdrawn grant or an older folder result with
    no grant ID withholds all saved tool results of the session because the
    summary cannot be split by origin. Refusals without folder data do not
    add a replay dependency.
    A command result records the folder grant IDs in its admitted sandbox.
    Replay requires both `read` and `execute` on each of those grants. An
    earlier command result without this list cannot establish its provenance.
    Before a model request, the runtime checks the grants for folder data in
    the request. It ends the turn with `folder_access_withdrawn` if a grant is
    no longer authorized. For a command result from the current turn, the
    check uses `execute`. Saved command results also require `read`.
11. **A journal with a granted folder needs this build.** The three events are
    new `Action` variants, and a build before this change refuses a journal that
    holds one, as ADR-0063 documents for other additions.

## Alternatives considered

- **Register each folder as its own workspace.** A workspace is a development
  root child with its own preferences, sessions, and instructions. A reference
  folder is none of those, and a session could not use a second workspace's
  files without switching to it. Rejected.
- **A path prefix such as `@name/` in the existing `path` argument.** It adds no
  parameter, but a workspace directory can already be named `@types`, so a path
  would mean two things. A separate property is unambiguous and, being
  advertised only when a folder exists, costs a workspace without one nothing.
  Rejected.
- **Absolute paths checked against a list.** That reverses the broker's
  rooted-open model and its refusal of absolute paths. Rejected.
- **Checkpoints in the workspace's own store.** The store requires the same
  volume as its target, so a folder on another drive could never be edited, and
  one workspace's ledger would describe another folder's files. Rejected.
- **No edit or delete in a granted folder.** It avoids creating a `.OMGCode`
  folder in another project, but makes the folder unusable for the main reason
  to grant write. The operator chose the checkpoint folder. Rejected.
- **Execute alone, or write without read, in the sandbox.** The confinement
  lists carry read with execute and read-write; neither alone can be expressed
  there. The flags are independent for the file tools and combine as item 8 says
  for commands. Accepted as stated.
- **Treat the home folder or system folders as grantable.** A single grant would
  hand over everything beneath. Refused; the operator can grant a subfolder.

## Consequences

- A model can read and, where the operator allows, change files in another
  project, and a command can use its tools, without moving them into the
  workspace. The operator names each folder and each operation.
- A granted folder with `write` and `execute` lets a command change every file
  in it, and `read` lets the model see every file in it, including secrets the
  operator did not think of. The confirmation names the folder; nothing else
  guards its contents.
- The first edit or delete in a granted folder creates a hidden `.OMGCode`
  folder in it. In a Git repository that shows as untracked unless it is
  ignored; the folder carries its own `.gitignore`.
- An older build cannot open the settings journal once a folder is granted.
- The advertised tool definitions grow with the folders: 16 folders with
  32-character names add 6,002 bytes to the eight file tools. The request
  estimate for the definitions stays 11 KiB, and a workspace's granted folders
  add exactly what their names add (`folder_schema_bytes`), so a workspace with
  none reserves what it did before and one with 16 reserves about 6,000 more
  tokens, since the estimate counts about one token per byte.
- Records and the broker were tested with the real file broker on Windows. The
  `.OMGCode` checkpoint inside a granted folder was tested on Linux only, like
  the other native apply tests. No real model was observed addressing a granted
  folder, and the Windows grant of an arbitrary folder was observed only with
  the test fixtures in this change.

## References

- [Workspace settings](../workspace-permissions.md),
  [file access](../file-access.md), [execution](../execution.md),
  [desktop interface](../desktop-interface.md)
- [ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md),
  [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md),
  [ADR-0070](0070-keep-checkpoints-in-a-protected-per-workspace-omgcode-folder.md),
  [ADR-0099](0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md),
  [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)
