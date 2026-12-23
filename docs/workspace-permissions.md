# Workspace identity and permission settings

## Implemented boundary

The 0.2.0 CLI stores a user-selected development root, stable workspace IDs,
permission preferences, a global settings revision, and audit events. This is
configuration infrastructure. It does not implement a file broker, runner,
permission settings page, Git tools, or process isolation.

Every diagnostic result has `execution_allowed: false`. A result with
`configured_allowed: true` means the current preferences allow that operation
class for that binding. It is not a grant to open a file or start a process.
Future tools must check the target actually opened and apply native controls.
Never pass these results to an unrestricted executor.

Since 0.16.0 the live `execute` preference gates the trusted CLI command
`omgcode run`. The command checks the preference itself on every run and
starts the program only under native confinement. It does not consume a
diagnostic result; see [trusted runs](execution.md#trusted-runs).

## Trusted settings and identity

Only the trusted local CLI and, since 0.41.0, the desktop `settings` window
can change these settings (ADR-0060). Neither is a model tool. The window
also adds and removes toolchain profiles, package-network profiles, and
container grants (ADR-0088), and manages skills (ADR-0082). The window gets
every folder from a native dialog and asks for a native confirmation before
any change that widens access. Prompts, conversation history, imported IDs, skills, and repository files
cannot set a development root, change permissions, or recreate a binding.

Select an existing development root explicitly. Register an existing workspace
beneath it, including the root itself. Each workspace gets a random UUIDv4.
Each preference except `model_tools` is `deny`, `prompt`, or `allow`. A new
registration starts with file reads, writes, execution, web fetch, and all
file-write tool limits at `allow`, and model tools on. Host services, task
networking, and Git start at `prompt`, labelled **Ask** in desktop workspace
settings.
Existing workspace registrations keep their recorded preferences. Provider
connections remain separate from task networking. See
[permission states](#deny-prompt-or-allow-adr-0063),
[ADR-0119](adr/0119-set-default-permissions-for-new-workspaces.md), and
[ADR-0129](adr/0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md).
Before ADR-0129, execution and web fetch started at `prompt` and model tools
off. Before ADR-0134 there was no `git` preference and a new registration
started without one.

Registration stores the canonical native path, volume/filesystem ID, 128-bit
file ID, and directory creation timestamp. On Linux the volume is the device
number, and a record also stores the filesystem's `statfs` `f_fsid` when it
reports one. When both records being compared have that key, different keys
are different volumes, and equal keys at the same recorded path are the same
volume even under different device numbers, so a btrfs subvolume whose device
number changes at a reboot is still the same folder. Otherwise, including for
any record written before 0.108.1, the device numbers must be equal
([ADR-0170](adr/0170-match-a-recorded-linux-folder-by-filesystem-id-across-a-reboot.md)).

Canonicalization resolves a trusted
configuration selection; it does not authorize later I/O. Native path units are
preserved without Unicode replacement. Ancestor checks compare live directory
identities, with a maximum of 256 ancestors. Exhausting the bound is an error,
never proof that two directories are separate. They do not use string prefixes.
Directory creation-time support is required; unsupported filesystems fail.
After resolving a trusted selection, Unix opens the canonical path with
`O_DIRECTORY | O_NOFOLLOW`. A FIFO or a newly introduced final-component link
then fails at open. This does not protect parent-directory races.

Registering the same directory again reuses its ID without a revision change.
Aliases of that directory can reuse the same ID. A replacement at a registered
path cannot inherit the old ID or preferences. If a saved workspace path is
missing or now names a different directory, binding or registration fails with
`DirectoryChanged`. Renaming or moving a workspace does not migrate its
registration. While its saved path is missing or stale, registration at a new
path cannot reuse the old ID or preferences. Bindings recheck workspace identity and root
membership. The application data directory and development root must not
overlap in either direction; the saved application-data directory identity is
checked before the overlap check. Stale data-directory identity fails closed.

These metadata checks detect ordinary replacement and configuration mistakes.
They do not prevent path-swap races, hostile mount changes, file ID reuse with
forged metadata, or a malicious process running as the same user. File access
goes through the bounded native broker described in the
[file access contract](file-access.md); its limits are stated there.

## Revisions and bindings

Every mutation requires the expected global revision. A stale value fails
without changing state. Root changes, new registrations, and changed flags
increment the revision. Idempotent settings operations do not append an event.
Changing the root preserves saved registrations, but unavailable or out-of-root
workspaces cannot obtain a new binding. There is no automatic reassignment or
path migration. A renamed workspace with a missing saved path cannot be
re-registered at its new path by reusing the old record; an explicit future
migration flow would need to define that operation.

A process-local session binding identifies the control store, session,
workspace, and revision. It expires after 15 minutes on a monotonic clock. It
cannot be cloned or deserialized. Every configuration change makes all earlier
bindings stale. The core turn runtime opens the control store, obtains a fresh
binding, and releases the settings lock for every tool operation instead of
retaining one across model rounds; it never reconstructs a binding from journal
metadata. The read-only `file diff` preview also requires the read preference.
It is not a write grant. Trusted apply separately checks live read
and write preferences and the native replacement requirements. Evaluation
rejects store, session, workspace, revision, expiry,
availability, and flag mismatches before reporting configuration eligibility.
Checks append audit events without changing the settings revision.

Trusted CLI runs exist since 0.16.0. A run needs the live `execute`, `read`,
and `write` preferences, `host_services` when it selects host services, and,
since 0.18.0, `task_network` when it selects network access with
`--network`.
It checks them before it starts and again after every settings change while
it runs. A change that withdraws one stops the running tree, which is recorded
as `revoked`. Since 0.41.0 the run's watcher checks every recorded settings
state since it last read them, so turning the preference back on before it
reads does not keep the run going (ADR-0061). The `permissions` command reports success only after the runs it
affects have stopped; see [settings changes during a
run](execution.md#settings-changes-during-a-run). Per-target grants remain
required. Single-use approvals now exist for the model read, list, edit,
multi-edit, create, rename, delete, directory, command, and `web_fetch` tools:
the trusted CLI and the desktop approvals window decide them. The desktop
`settings` window changes the development root, registrations, the workspace
preferences, and package cache roots through the same store calls, and creates
an empty store on first use (ADR-0059 phase S2, ADR-0060).

## Persistence and audit

The source of truth is `<data-dir>/control-v1.jsonl`, outside the development
root. It combines settings changes and audit records in one append-only log.
This avoids a separate settings write succeeding without its audit event.
The process holds an exclusive writer lock only for the local operation and
releases it before a model request. It never holds a session lock while opening
the control store. Each acknowledged event is synced before state is published.

Every envelope has schema version 1, store/event UUIDv4 values, a contiguous
zero-based sequence, UTC timestamp, global revision, and tagged `action`:

| Action | Meaning |
| --- | --- |
| `created` | Initial store identity, sequence and revision zero |
| `root_set` | Selected directory identity; increment revision |
| `workspace_registered` | New ID, directory identity, default preferences; increment revision |
| `workspace_unregistered` | Remove one registration and the settings that name it, including its profile assignments; nothing on disk changes (ADR-0081); increment revision |
| `permissions_changed` | Existing ID and complete preference set; increment revision |
| `web_fetch_host_added` | Add one host pattern to a workspace's `web_fetch` allowlist (ADR-0098); increment revision |
| `web_fetch_host_removed` | Remove one host pattern from that allowlist; increment revision |
| `git_identity_set` | Set the application's Git commit identity, a validated name and email (ADR-0134); increment revision |
| `git_identity_cleared` | Remove that identity; increment revision |
| `policy_checked` | Explicit diagnostic binding/request check and decision; preserve revision |
| `container_grant_requested` | Windows container grant intent; increment revision |
| `container_grant_applied` | Grant applied to the access list; preserve revision |
| `container_revoke_requested` | Revocation intent for a grant; preserve revision |
| `container_grant_revoked` | Grant removed from the access list; preserve revision |
| `profile_added` | New toolchain profile; increment revision |
| `profile_removed` | Remove a toolchain profile and every assignment of it; increment revision |
| `profile_assigned` | Assign a recorded toolchain profile to one workspace (ADR-0107); increment revision |
| `profile_unassigned` | End that assignment; increment revision |
| `package_profile_added` | New package-network profile; increment revision |
| `package_profile_removed` | Remove a package-network profile and any credential bindings it ends; increment revision |
| `package_credential_bound` | Bind a stored credential to a package-network profile; increment revision |
| `package_credential_removed` | End that binding; increment revision |
| `package_fetch_started` | Trusted package-fetch intent; preserve revision |
| `package_fetch_finished` | Trusted package-fetch outcome; preserve revision |
| `package_cache_root_set` | Select one workspace's package cache root; increment revision |
| `package_cache_root_cleared` | Clear one workspace's package cache root; increment revision |
| `granted_folder_added` | Grant a workspace one folder outside it, with its name and `read`, `write`, `execute` flags (ADR-0118); increment revision |
| `granted_folder_access_changed` | Replace the flags of one granted folder; increment revision |
| `granted_folder_removed` | Remove one granted folder, and its checkpoint record; the folder is left in place; increment revision |
| `workspace_store_bound` | Create or adopt a workspace's `.OMGCode` checkpoint folder (ADR-0070); preserve revision |
| `workspace_store_forgotten` | Abandon that folder, which is left in place; preserve revision |
| `provider_profile_added` | New provider profile; increment revision |
| `provider_profile_removed` | Remove a provider profile and any credential binding it ends, and clear the active connection if it was that profile; increment revision |
| `active_provider_selected` | Choose a local provider profile, or none for the default, as the desktop's active connection; increment revision |
| `provider_credential_bound` | Bind a stored API key to a provider profile; increment revision |
| `provider_credential_removed` | End a provider credential binding, including a ChatGPT sign-out; increment revision |
| `provider_subscription_bound` | Record a completed ChatGPT sign-in (ADR-0093); increment revision |
| `skill_added` | Import a skill into the private registry, disabled (ADR-0057); a review skill also records `purpose` `review`, which older versions refuse (ADR-0142); increment revision |
| `skill_removed` | Remove a skill; increment revision |
| `skill_enablement_set` | Enable or disable a skill for the application or one workspace; a review skill has the application scope only (ADR-0142); increment revision |
| `approval_requested` | Written before 0.89.0 only: trusted approval request; preserve revision |
| `approval_decided` | Written before 0.89.0 only: approval granted or denied; preserve revision |
| `approval_consumed` | Written before 0.89.0 only: approval used once; preserve revision |

Operational file checks do not append `policy_checked`. They use current
settings and their separate [operation journal](file-access.md). This prevents
file traffic or a full operation log from consuming settings capacity.
Workspace registration and binding reject relative scopes beyond the broker's
name/depth bounds, with a workspace-specific error.

Limits are 8 MiB per journal, 4,096 events, 64 KiB per encoded event including
the newline, and 256 registered workspaces. Audit output returns 1 to 100 recent
events. Native paths have at most 32,768 units. Audit rows contain identifiers
and policy metadata, never prompts or dedicated credential fields. Native paths
can themselves contain secrets. Treat journal records and audit output as
private data.

Opening validates the complete bounded log. Empty files, incomplete tails,
duplicate JSON keys or event IDs, unknown fields/schema/events, invalid
transitions, and sequence/revision inconsistencies fail without repair. Only
an absent file permits initialization. Existing links, including dangling links,
are invalid state; they cannot select the legacy no-settings path. Write or sync failure poisons that
writer; no decision is returned if its audit append fails. A complete record
can still exist after an uncertain sync, so reopen validates without retrying
work. There is no rotation, automatic repair, deletion, or directory-rebind
command yet. Capacity exhaustion stops changes and checks; it never drops audit
events. Keep the original log for future reviewed migration/recovery. Since
0.89.0 approval records use none of this capacity: they are kept in their own
rotating journal ([approval records](#approval-records), ADR-0140).

New Unix directories request mode 0700 and files 0600. Existing permissions are
not changed. Windows inherits ACLs; explicit per-user ACL setup and power-loss
durability remain unqualified. Parent paths must be trusted. Native file checks
and locks do not protect against a hostile same-user application.

## Container grants

On Windows, `workspace container-grant` and `workspace container-revoke` give
and remove ACL grants for a workspace's AppContainer. A grant needs the expected
revision and increments it; revocation needs none and keeps it. `workspace
status` lists outstanding grants under `container_grants` and omits the field
when there are none, so settings without grants keep their exact output.
Version 0.14.0 refuses a settings log that records a grant. The
[execution guide](execution.md#container-grants) owns the rules. Since
[ADR-0088](adr/0088-change-execution-settings-in-the-settings-window.md) the
desktop `settings` window grants a folder and revokes a grant through the same
core calls, with native dialogs and confirmations; on other platforms it
returns `unsupported_platform`. It adds no new event. Since
[ADR-0104](adr/0104-grant-the-workspace-folder-read-write-without-a-folder-dialog.md)
a read-write grant there opens no folder dialog and uses the workspace's
recorded directory. Since
[ADR-0107](adr/0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)
the operator changes that need a grant make it: registering a workspace grants
its container read-write on its folder, and assigning a toolchain profile grants
read-execute on each of the profile's folders the container cannot read yet.
Unassigning or removing an assigned profile, and unregistering a workspace,
revoke the grants no longer needed. They use the same events.

## Unregistering a workspace

`workspace unregister <workspace-id> --revision <n>` removes one registration
([ADR-0081](adr/0081-unregister-a-workspace.md)). It needs the expected revision
and increments it, through one `workspace_unregistered` event that replay
applies. The event also drops what names the workspace: its preferences, its
package cache root selection, its skill workspace overrides, and its bound
`.OMGCode` checkpoint folder record (as `file forget-checkpoint-store` does). Nothing
on disk changes: the folder, its `.OMGCode` folder, cached packages, and the
sessions recorded in the workspace stay. Approval records, package-fetch
records, and policy-audit records stay as history. The revision change makes
every outstanding approval unusable, and a started run of the workspace is
withdrawn like any run whose workspace is no longer registered.

Since ADR-0107 the command first revokes every container grant of the
workspace, in any state, and lists them under `revoked`. It records
`workspace_unregistered` only when every revocation was confirmed. Every
grant is attempted, even after one fails. A failed revocation leaves the
workspace registered with the grants not yet revoked; the command names each
one, and `workspace container-revoke` retries it before the operator
unregisters again. When every grant was revoked but the event cannot be
recorded, the workspace also stays registered, and the command still waits
for the runs the revocations withdrew. The event itself is still refused while any
grant names the workspace (`grant refused`), so replay keeps ADR-0081's rule.
An unknown workspace and a stale revision are refused as for any other
settings change, before anything is revoked. Registering the same folder afterwards assigns a new
identifier and the default preferences; the old identifier is never reused.

The desktop `settings` window removes the workspace's saved custom
instructions file with the same event
([ADR-0080](adr/0080-move-chat-budgets-to-settings-and-add-workspace-instructions.md)),
and the CLI deletes it right after the event is recorded. Sessions recorded in
the removed workspace keep their journals and index entries. A turn in one
finds no registered workspace, so chat is text only with the reason
`workspace_unregistered`, as described under
[model tools](#model-readlist-and-command-tools), and sends no workspace
instructions. A control journal that records `workspace_unregistered` cannot be
read by 0.55.0 or earlier.

## Toolchain profiles

`workspace profile-add`, `profile-show`, and `profile-remove` manage the
operator-declared toolchain profiles that `omgcode run` uses. Adding and
removing need the expected revision and increment it, through the
`profile_added` and `profile_removed` events. `workspace status` lists
profiles under `profiles` and omits the field until a profile exists. Each
permission view now also includes `host_services`, so the output is not the
same as version 0.15.0's. Version 0.15.0 refuses a settings log
that records a profile. The
[execution guide](execution.md#toolchain-profiles) owns the rules. Profile
variables are stored here in plain text; never put secrets in them.
The desktop `settings` window adds and removes profiles through the same core
calls, with a native folder dialog for each root and `PATH` entry and a native
confirmation (ADR-0088); it records the same events and offers no edit.

A workspace runs only the profiles assigned to it
([ADR-0107](adr/0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)).
`workspace profile-assign <workspace> <name> --revision <n>` and
`profile-unassign` record `profile_assigned` and `profile_unassigned`, each
of which increments the revision. Replay refuses an unknown workspace or
profile, an assignment that exists already, and an unassignment of one that
does not; assigning also refuses a profile declared on another platform.
`workspace status` lists each workspace's assigned profile identifiers under
`assigned_profiles`, in assignment order, and omits the field when there are
none. Removing a profile ends every assignment of it, and so does
unregistering the workspace. On Windows assigning grants the folders the
workspace's container needs, and unassigning revokes those no other assigned
profile needs; the [execution guide](execution.md#toolchain-profiles) owns
those rules. The `settings` window assigns and unassigns with a switch per
profile on the workspace's page, after a native confirmation. Existing
profiles start assigned to no workspace. Version 0.69.0 refuses a settings
log that records an assignment.

## Package-network profiles

`workspace package-profile-add`, `package-profile-show`, and
`package-profile-remove` record operator-declared registry origins as
configuration only. Adding and removing need the expected revision and
increment it, through the `package_profile_added` and
`package_profile_removed` events. `workspace status` lists profiles under
`package_profiles` and omits the field until a profile exists. Each profile
has a name and 1 to 8 origins; there are at most 32 profiles, and one origin
text is at most 2,048 bytes. No run accepts a profile, and a profile never
authorizes network access. Version 0.19.0 refuses a settings log that records
one; a 0.20.0 control journal cannot be read by 0.19.0. The
[execution guide](execution.md#package-network-profile-contract-only) owns the
contract and the remaining enforcement gate. The desktop `settings` window adds
and removes profiles through the same core calls after a native confirmation
(ADR-0088); removal also unbinds the credentials bound to the profile's
origins. Binding a credential stays a trusted CLI action.

A trusted `packages fetch` appends `package_fetch_started` and
`package_fetch_finished` events. They preserve the settings revision. They
record the profile identity and revision, a SHA-256 of the request URL (never
the URL text), the cache name, limits, HTTP status, byte count, and content
digest. A failed fetch records a controlled reason; an abandoned fetch leaves
its start event. A control journal written by 0.21.0 cannot be read by 0.20.0.

A registry credential bound to one origin of a profile
([ADR-0056](adr/0056-send-registry-credentials-to-one-declared-origin.md))
appends `package_credential_bound` and `package_credential_removed` events,
each of which advances the settings revision. `package_profile_removed` then
lists the identifiers it unbinds, and `package_fetch_started` records the
`credential_id` of a credential it attached. A journal that holds these events
cannot be read by an earlier version. Journals record only opaque identifiers.

## Package cache roots

`workspace set-package-cache <workspace-id> <dir> --revision <n>` selects one
workspace's fetched-package cache directory. It must exist, must not overlap
application storage or the development root, and must not overlap another
workspace's cache root. `workspace clear-package-cache <workspace-id>
--revision <n>` removes the selection and leaves cached files in place. Both
use the expected revision and increment it through `package_cache_root_set`
and `package_cache_root_cleared`. `workspace status` lists selected roots under
`package_cache_roots` and omits the field until one exists. A control journal
written by 0.23.0 cannot be read by 0.22.0. The
[execution guide](execution.md#trusted-package-fetch) owns the fetch, exposure,
and grant rules.

## Granted folders (ADR-0118)

A workspace may be granted folders outside it, for example another project or
a reference folder. A grant records one existing directory (volume, file
identifier, and creation time, as a registration does), a name, and three
independent flags: `read` (the model's read and list tools), `write` (its six
file-write tools), and `execute` (model commands may use the folder). At least
one is set, and a workspace holds at most 16. A grant is configuration. It
authorizes nothing by itself and widens only *where* the workspace's own
`read`, `write`, and `execute` preferences apply: a call that names a folder
without the needed flag is denied, and a flag never turns a denied preference
on. The preference still decides whether a permitted call is denied, asks for
an approval, or runs ([deny, prompt, or allow](#deny-prompt-or-allow-adr-0063)).

`workspace folder-add <workspace-id> <dir> --revision <n> [--name <name>]
[--read] [--write] [--execute]` grants a folder. The folder must exist and
must not be a filesystem or drive root, the home folder or one of its
ancestors, or application storage. It must not be the workspace, contain it,
or lie inside it, must not overlap a Claude Code connection's sign-in folder,
and must not overlap another folder of the same workspace;
the same folder may be granted to two workspaces. Its own name must pass the
broker's name rules, which refuse `.OMGCode` and Windows device names. The
name the model uses is `--name`, or the folder's own name reduced to ASCII
letters, digits, `-`, `_`, and `.` and made unique in the workspace.
`folder-set <grant-id> --revision <n> [--read] [--write] [--execute]` replaces
the flags with exactly those named, `folder-remove <grant-id> --revision <n>`
removes the grant and leaves the folder and its files, and `folder-list
<workspace-id>` lists the grants. `workspace status` lists them under
`granted_folders` and omits the field until one exists. No list of sensitive
folders is kept: the operator names the folder, and the desktop shows it in a
native confirmation.

A grant's identifier is also the scope identifier of the file layer. It has
the shape of a workspace identifier, no workspace has it, and the file broker,
file audit, approval digests, and checkpoint stores take it where they take a
workspace identifier ([file access](file-access.md#granted-folders)). The
approval record and the [model action journal](#model-action-journal) keep the
owning workspace's identifier; an approval's digest covers the folder, and the
journal names it in the target as `@<name>/<path>`.
`execute` adds the folder to the sandbox of a model command, read-only
without `write` and read-write with it; on Windows that is a recorded
container grant ([execution](execution.md#granted-folders)). Narrowing
`execute`, losing `write` while `execute` stays, and removing a folder that had
`execute` count as a container revocation and stop a running command that held
the access, as [container grants](#container-grants) do. On Windows, a granted
folder and an ordinary container grant cannot use the same directory for the
same workspace. Each new folder container grant records the folder's scope
ID, and a folder change revokes only the entry it owns. If an older entry has
no owner and the folder currently has or would gain `execute`, revoke that
entry with `workspace container-revoke` first. Unregistering a
workspace drops its granted folders and their checkpoint records; no folder on
disk is touched. A control journal that holds a granted folder cannot be read
by a build before 0.80.0.

## Provider profiles

`workspace provider-profile-add <name> --kind <kind> --auth <auth>
--revision <n>`, `provider-profile-show <name>`, and
`provider-profile-remove <name> --revision <n>` record provider connection
shapes. They store no credential or account. Adding and removing
use the expected revision and increment it through `provider_profile_added`
and `provider_profile_removed`; `workspace status` lists them under
`provider_profiles` and omits the field until one exists. The
[provider authentication guide](provider-authentication.md) owns the kind and
authentication matrix. A control journal written by 0.24.0 cannot be read by
0.23.0.

`provider-profile-add` accepts `--endpoint <url>`. An `lm_studio` profile
(since 0.31.0) and an `ollama_local` profile (since 0.44.0) take a loopback
address. Each named hosted kind accepts only its provider's one documented
endpoint: `ollama_cloud` since 0.50.0 (ADR-0071) and the others since 0.59.0
(ADR-0092). An `api_key` profile of a named hosted kind that omits
`--endpoint` records that endpoint. An `openai_compatible` profile needs an
`https://` base URL that core validates and refuses rather than rewrites. The
endpoint is validated when recorded and again on replay, and it cannot be
changed without removing the profile. `provider_profile_added` carries an `endpoint` field
only when one is recorded, so a journal without one is unchanged; a control
journal that records an endpoint cannot be read by 0.30.0. The
[provider authentication guide](provider-authentication.md#endpoint-binding-0310)
owns the rules.

A `claude_code` profile (0.72.0,
[ADR-0109](adr/0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md))
is recorded with `workspace claude-code-add` or, since ADR-0111, the desktop
`settings` window instead, which `provider-profile-add` refuses. Its `provider_profile_added` event carries a `claude_code` field with
the program and the identities of its folder and of the sign-in folder, and no
endpoint or credential. The connection's container grants are recorded as
`claude_code_grant_requested`, `claude_code_grant_applied`,
`claude_code_revoke_requested`, and `claude_code_grant_revoked`, with the same
grant reserve as workspace grants, and replay refuses a profile removal while
any of its grants remains. A control journal that records one cannot be read
by 0.71.0. The profile grants no workspace permission.

Since 0.44.0, `provider-profile-select <name> --revision <n>` records
`active_provider_selected` with the profile's identifier, and `--default`
records it without one. Only an `lm_studio` or `ollama_local` profile with an
endpoint can be selected, and an unchanged selection is refused. Replay
checks each selection again. `workspace status` shows `active_provider` only
while one is selected, so a journal without a selection is unchanged; a
control journal that records one cannot be read by 0.43.0. The selection is
read only by a desktop shell started without `--endpoint` or
`--provider-profile`
([ADR-0064](adr/0064-choose-the-model-connection-in-settings-and-add-ollama-local.md)).

Since 0.27.0, `provider-credential-set <name> --revision <n>` and
`provider-credential-remove <name> --revision <n>` bind and unbind a credential
stored in protected OS storage for an `api_key` profile. They record
`provider_credential_bound` and `provider_credential_removed` with the profile
and an opaque credential identifier, never the secret, and increment the
revision. A removed profile's `provider_profile_removed` event names any
credential it unbinds. Each listed profile reports `credential` as
`{"state":"none"}` or `{"state":"bound","id":...,"backend":...}`. A control
journal written by 0.27.0 cannot be read by 0.26.0. See the
[development commands](development.md#provider-credentials).

## Approval records

`approvals request`, `list`, `show`, `approve`, `deny`, and `consume` manage
trusted per-call approvals. A request records a session, workspace, operation,
exact request digest, summary, settings revision, and expiry. The events
`approval_requested`, `approval_decided`, and `approval_consumed` preserve the
settings revision. A decision or consumption is refused after expiry,
mismatch, or reuse, and an approval or consumption is refused after any
settings change; a denial after a settings change is still recorded. The `workspace_run_command` model tool
consumes an approval; the CLI consume command marks a record used but executes
nothing. Since 0.43.0 a `prompt` model read records a `file_read` approval,
which needs no writers-stopped acknowledgement, and the desktop shell waits
in the turn for each decision (ADR-0063). The
[agent instructions guide](agent-instructions.md#approval-records) owns the
tool-side contract. See
[ADR-0039](adr/0039-gate-future-model-tools-with-bound-single-use-approval-records.md)
and [ADR-0040](adr/0040-gate-the-model-command-tool-with-approvals-and-the-trusted-runner.md).

**Approval journal (ADR-0140).** Since 0.89.0 the three events are written to
`<data-dir>/approvals-v1.jsonl`, never to the settings log. Each line holds
`schema_version` 1, the settings store's `store_id`, a consecutive `sequence`
starting at 1, a UTC `time`, and the tagged `event`. Only a holder of the
settings store opens the journal, so the lock order is the settings store, then
the approval journal, which also takes its own writer lock. A file holds at
most 2,048 lines and 1 MiB, and a line at most 4 KiB. A request that does not
fit rotates the file to `approvals-v1.<first sequence, 20 digits>.jsonl` and
empties it; four archives are kept and the oldest is deleted. While an
archive beyond that bound cannot be deleted, a request that needs a rotation
fails and no new archive is made, so at most five exist. Decisions and
consumptions never rotate: each request keeps two lines free for each pending,
unexpired record and one for each approved, unconsumed, unexpired record.

`approvals list` and the approvals window show the records in the active file
and the newest archive, and only those can be decided or consumed. A record
in an older archive is unknown: a waiting desktop turn stops waiting with the
approval unavailable, and a CLI call records a new request. At most 64 records
in the active file and the newest archive can be pending; a pending record in
an older archive can never be decided, so it does not count. There is no limit
on how many are recorded over time. An approved `file_write` decision must
carry the writers-stopped acknowledgement.

Opening removes a stale `approvals-v1.rotating.tmp` and completes a rotation
whose archive holds the same bytes as the active file, once both pass replay
and the archive's name is durable; each open makes the active file's directory
entry durable before its first write. A failure of a rotation's rename, of its
directory sync, or of emptying the active file poisons that writer; a failed
deletion of an old archive does not. If the archive was renamed into place, the
next opening completes the rotation; if not, the active file is unchanged and
the next request that needs room rotates again. Opening reads only the newest
archive and the active file; an older archive is never read, so damage to it is
not detected and grants nothing. Any other malformed or inconsistent line, a
missing active file beside archives, or a journal of another settings store
fails every approval call with `approval journal unavailable` until the
operator moves `approvals-v1.jsonl` and its archives aside; a turn waiting on a
decision ends that call with `approval_failed`. A new settings store starts its
revisions at 0 again, so a journal from an earlier store is never reused.
Nothing is repaired automatically.

Approval events that a build before 0.89.0 wrote to the settings log still
replay there with their earlier checks, as history only: they are not listed
and cannot be decided or consumed, so a call waiting on one asks again. A
build before 0.89.0 does not read the approval journal.

## Task network

`workspace permissions <id> --revision <n> --task-network true` lets a
trusted `run` of that workspace select outbound IP networking when the run
also passes `--network`. New workspaces start at `prompt`, which permits this
explicit flag. Setting the preference to `deny` stops networked runs of the
workspace. Model connections use their own settings. A networked Linux run can reach
every destination, including loopback and the local network; see
[network access](execution.md#network-access).

## Host services

`workspace permissions <id> --revision <n> --host-services true` lets a
trusted Linux `run` of that workspace select host-service Unix-socket access
when the run also passes `--host-services`. New workspaces start at `prompt`,
which permits this explicit flag. Changing the preference appends
`permissions_changed`. Windows refuses host services at run time whatever the
preference says. `workspace check` covers read, write, execute, and task networking.

`workspace status` always reports `host_services`. Persisted settings omit the
field while it is `false`, so settings that never enable it keep their exact
bytes. Once a `true` value is written, version 0.15.0 refuses the settings
log. Host-service access exposes every Unix socket the user can reach,
including the Docker daemon; see
[Unix-domain sockets](execution.md#unix-domain-sockets).

## Web fetch (ADR-0098)

`workspace permissions <id> --revision <n> --web-fetch deny|prompt|allow`
sets whether chat offers the model `web_fetch` tool, which sends one HTTPS
`GET` to a public host from the OMGCode process and returns a slice of the
page text. It has its own preference and needs `model_tools`. New workspaces
start at `allow` (ADR-0129; `prompt` before), and with an empty allowlist the
tool still asks for approval on every fetch. Stored
settings omit the preference while it is `deny`, so older records
keep their bytes; a build before 0.64.0 refuses a settings log that holds
another state.

Each workspace also has a host allowlist of at most 100 patterns (32 before
0.73.0, ADR-0110; an older build refuses a settings log with more).
`workspace web-host-add <id> <pattern> --revision <n>` adds one,
`workspace web-host-remove <id> <pattern> --revision <n>` removes one, and
`workspace web-host-list <id>` prints the preference and the list. A pattern
is an ASCII DNS name, which matches that host only, or `*.` followed by a
name, which matches its proper subdomains and not the name itself. IP
addresses, local names, and non-ASCII names are refused; use punycode. Each
change appends an event and increments the revision, so any pending fetch
approval becomes stale. The desktop `settings` window edits both after a
native confirmation.

| State | Allowlisted host | Any other public host |
| --- | --- | --- |
| `deny` | Tool not offered; a call is refused | Tool not offered; a call is refused |
| `prompt` | Each fetch needs a `network` approval | Each fetch needs a `network` approval |
| `allow` | Runs without an approval | Each fetch needs a `network` approval |

A URL that the network policy refuses, such as `http`, an IP literal, or
`localhost`, is answered with `url_refused` and recorded as refused; it
records no approval and is never fetched. An approval binds the exact
normalised URL, offset, and size, needs no writers-stopped acknowledgement,
and shows the URL, its host, and whether the host is allowlisted now. The
[execution guide](execution.md#model-web-fetch) describes the network
policy, and [ADR-0098](adr/0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)
records the design.

Since 0.73.0 the desktop approvals window can also decide a pending fetch with
**Allow host** (ADR-0110). It is offered only while `web_fetch` is `allow`, the
host is not listed, and the list has room. After a native confirmation that
names the host and the workspace folder, core approves the record and then
adds the URL's exact host, never a wildcard, in one hold of the settings
store. The host comes from core's review of the record, not from the window.
Adding it advances the revision, so the approved record is never consumed:
the waiting fetch is dispatched again and runs under the standing allow, and
other pending approvals become stale. The CLI has no combined decision.
`approvals approve` and `workspace web-host-add` are separate steps with
separate results. A waiting desktop turn can consume the plain approval
before the host is added, so that fetch runs once under the approval, and
only later fetches run under the standing allow. Adding the host first makes
the pending approval stale instead.
See [ADR-0110](adr/0110-allow-a-web-host-from-a-fetch-approval-and-list-100-hosts.md).

## Deny, prompt, or allow (ADR-0063)

Since 0.43.0, `read`, `write`, `execute`, `task_network`, and `host_services`
each hold one of three states. `model_tools` stays on or off.

| State | Trusted operator command | Model tool call |
| --- | --- | --- |
| `deny` | Refused | Tool not offered; a call is refused |
| `prompt` | Permitted | Each call needs a trusted single-use approval |
| `allow` | Permitted | Runs without an approval |

`workspace permissions <id> --revision <n>` takes `--read`, `--write`,
`--execute`, `--task-network`, and `--host-services` with `deny`, `prompt`, or
`allow`. The earlier `true` and `false` are still accepted: `false` is `deny`,
and `true` is `allow` for `--read` and `prompt` for the others, which is what
`true` meant before. The desktop `settings` window labels `prompt` as **Ask**.
It applies workspace preference changes when the operator selects a state
(ADR-0115).

**Per-tool write limits.** `--edit-tool`, `--multi-edit-tool`, `--create-tool`,
`--rename-tool`, `--delete-tool`, and `--create-directory-tool` set a limit for
one model file-write tool. Each defaults to `allow`. A limit can only narrow `write`: the tool's state is
the more restrictive of the two, and a `deny` limit removes the tool. For
example, `--write allow --delete-tool prompt` lets the model edit, create, and
rename files freely but still asks before each delete. `workspace status`
reports the limits as `write_tools`. In the desktop `settings` window,
**Set all** beside **File-write tool limits** sets all six limits to one state
in one change (ADR-0090); it does not change `write`.

**What a model tool call uses.** With `model_tools` off, every model tool is
denied. Otherwise:

- `workspace_read_file` and `workspace_list_directory` use `read`. Under
  `prompt` each call records a `file_read` approval for the exact path and
  limit, and nothing is read until it is approved. A read approval needs no
  writers-stopped acknowledgement.
- The six file-write tools use `write` and their own limit. They are denied
  unless `read` permits, because each reads the file first. A `prompt` read
  adds no prompt here: that read returns no file text to the model.
- `workspace_run_command` uses the most restrictive of `execute`, `read`, and
  `write`. The per-tool limits do not reach it: a permitted command can still
  create, change, or delete any file in the workspace.

- `web_fetch` uses its own preference and the workspace host allowlist; see
  [web fetch](#web-fetch-adr-0098).

`task_network` and `host_services` have no model tool. For them `prompt` and
`allow` mean the same today; `prompt` keeps any future model tool for them
gated.

**Waiting in the turn.** In the desktop shell, a call that needs an approval
waits in the turn. The operator decides in the approvals window, and an
approved call completes in the same turn. The call is dispatched again
first, so every live check and digest is repeated before the approval is
consumed. A denied call ends with `approval_denied`, an expired one with
`approval_expired`, and cancelling the turn ends the wait. A call waits at
most three times, and the wait does not count against the turn deadline. The
CLI `chat` command does not wait: it returns `approval_required`, and a later
identical call consumes the approved record.

**Stored form.** Settings keep their earlier bytes. A stored `false` is
`deny` and a stored `true` keeps its earlier meaning; a string is written only
for a state a boolean cannot express, such as `"allow"` for `write`.
`write_tools` is omitted while every limit is `allow`. A stored `write_tools`
without `create_directory` takes its `create` limit for directory creation
([ADR-0079](adr/0079-add-a-model-tool-that-creates-one-directory.md)). A settings log that uses
a new state cannot be read by version 0.42.0 or earlier. A non-canonical value,
such as the string `"deny"`, is refused.

## Model action journal

Every model tool call is recorded in `<data-dir>/model-actions-v1.jsonl`,
whether it ran or was refused (ADR-0063). The file operation, run, and
session journals keep their own records; this journal is the one place that
lists every call with its authorisation.

| Event | Written | Holds |
| --- | --- | --- |
| `action_started` | Before the call acts; synced first | Session, workspace, call ID, tool, targets, request digest, and authorisation |
| `action_finished` | After the call | Outcome (`succeeded`, `failed`, or `uncertain`), code, and the broker, checkpoint, or run record ID |
| `action_refused` | Instead of a start | The reason, and for a rejected call the SHA-256 of its received arguments |

The authorisation is `standing_allow` with the settings revision that held
`allow`, or `approval` with the consumed approval ID. A refusal reason is
`access_denied`, `approval_required`, `approval_denied`, `approval_expired`,
`invalid_request`, `policy_unavailable`, `cancelled`, `unsupported_tool`,
`arguments_too_large`, `invalid_arguments`, or `invalid_path`. The last four
record a call the runtime rejected and answered without running it
(ADR-0099); they have no target, and a call to a tool the runtime does not
have is recorded with the tool `unrecognized` and no name. A build before
0.63.0 reads none of these four reasons or `unrecognized`: it reports the
journal as corrupt, and each model tool call then ends the turn with
`audit_unavailable` until the operator moves `model-actions-v1.jsonl` and
every `model-actions-v1.<20-digit sequence>.jsonl` archive aside. A build
before the Git read tool likewise cannot read a record whose tool is
`git_read`. A target is a
validated workspace-relative path, or for `web_fetch`, recorded with the
tool `network`, the normalised URL, or for `workspace_git_read`, recorded with
the tool `git_read`, the operation name and, when a path filter was given, `:`
and that relative path (ADR-0133), or for `workspace_git_write`, recorded with
the tool `git_write`, the operation name alone (`stage`, `unstage`, `commit`) or
`branch_create:<branch>` or `branch_delete:<branch>` (ADR-0134; paths and
messages are never recorded in it); a value that failed validation is stored
only as its SHA-256 and byte length.

**After web content (ADR-0098).** Every model action that a session records
after its first successful `web_fetch` carries `after_web_content: true`,
whatever its tool or outcome, including refused and rejected calls. The
runtime finds a session's first fetched content again from its journal at
the start of each turn, so the marker survives a restart and compaction;
other sessions are unaffected. The record names the tool and its targets.
A `workspace_run_command` record has no target: its request digest binds the
program and arguments, which the session and run journals hold, and nothing
names the files the program touched. The desktop's right-hand panel shows a
command's program and arguments from the session journal. The field is omitted while it is `false`, so earlier
records keep their bytes; a build before 0.64.0 reports a journal that holds
it as corrupt. `omgcode actions list --after-web-content [--session <id>]`
lists only these records, newest first, and prints `after_web_content` on
every record; the filters search the 1,000 newest records, so an older call
of a busy journal is not listed. A filtered listing prints `truncated`, true
when that window was full or more calls matched than `--limit`.

If the start cannot be recorded, the call does not run and the turn ends with
`audit_unavailable`. An approval consumed just before that failure is spent.
A finish can be written by a later writer, so the journal is not locked while
a command runs. An executed call without a finish, for example after a crash,
has an unknown outcome, not a failed one.

The journal rotates at 4 MiB or 16,384 events and keeps at most four
archives; a record is at most 32 KiB. `omgcode actions list [--limit N]` lists
the most recent calls, newest first, from 1 to 1,000. Like the other journals
it is private data: targets and codes can reveal workspace names. It is not
tamper-evident against another process running as the same user.

The desktop shell reads this journal, read-only, to list one session's command
calls and which of them were refused or never finished (ADR-0086). It reads
the 1,000 newest records of all sessions, so an older call of a busy journal
is not listed.

## Model read/list and command tools

The paragraphs below describe `write` and `execute` at `prompt`, the state
that `true` has always meant. Under `allow` the approval steps are skipped
and the call runs at once; under `deny` the tool is not offered. See
[deny, prompt, or allow](#deny-prompt-or-allow-adr-0063).

`workspace permissions <id> --revision <n> --model-tools true` lets `chat` offer
the local model two tools for that workspace: `workspace_read_file` and
`workspace_list_directory`. A newly registered workspace starts with the
preference on (ADR-0129; off before), and there is no per-run flag or per-call confirmation. It is a trusted settings change like the
other flags. It needs the expected revision, appends `permissions_changed`, and
increments the revision. It is not an operation class, so `workspace check` and
policy audit records do not mention it.

While `model_tools` is on and `read` is `allow`, a chat turn also reads the
workspace root's `AGENTS.md` itself and sends it with every request of the turn
as untrusted project instructions
([ADR-0125](adr/0125-send-the-workspaces-agents-md-as-request-only-project-instructions.md)).
That read is the model's own, made by the application, so it needs the same
authority: under `prompt`, which asks for an approval per call, and under `deny`,
nothing is read. Setting `read` to `prompt` is how an operator stops the file
being sent. A turn whose workspace stops allowing it ends as
`project_instructions_withdrawn`.

When `model_tools`, `read`, and `write` are all enabled, the runtime also
offers `workspace_edit_file`. Because `read` and `write` default to enabled,
enabling `model_tools` offers it unless `write` is disabled. It replaces one
exact text occurrence in an existing file, and every call needs an approval:
the first call records a pending `file_write` approval bound to the live
file's size and SHA-256 and writes nothing. After `approvals approve <id>
--writers-stopped`, a later identical call consumes the approval and applies
the edit through a checkpoint. A call made while `read` or `write` is disabled
is denied with `edit_disabled` and ends the turn. Disable `write` to remove
the tool. See [model edit route](file-access.md#model-edit-route-adr-0043) and
[ADR-0043](adr/0043-gate-the-model-file-edit-tool-with-approvals-and-checkpointed-apply.md).

The same three preferences also offer `workspace_multi_edit_file`, which
applies up to 16 exact replacements to one existing file under one approval and
one checkpoint, and `workspace_create_file`, which creates one new file through
the exclusive create without a checkpoint. They share the edit tool's
`file_write` approvals, writers-stopped acknowledgement, per-call recheck, and
`edit_disabled` denial, and each has its own digest domain, so an approval for
one never authorizes another. Disabling `write` or `read` removes all three. See
[model multi-edit and create routes](file-access.md#model-multi-edit-and-create-routes-adr-0054)
and [ADR-0054](adr/0054-add-multi-edit-and-create-model-file-tools.md).

The same three preferences also offer `workspace_rename_file`, which moves one
file to a name that does not exist and never replaces an entry, and
`workspace_delete_file`, which removes one file after a checkpoint of its bytes.
Both refuse a source over 1 MiB. They share the edit tool's `file_write`
approvals, writers-stopped acknowledgement, per-call recheck, and
`edit_disabled` denial, and each has its own digest domain. Renaming is not
checkpointed; a deleted file is restored with the trusted
`file restore --removed`. Disabling `write` or `read` removes all six file-write
tools. See
[model rename and delete routes](file-access.md#model-rename-and-delete-routes-adr-0055)
and [ADR-0055](adr/0055-add-checkpointed-delete-and-no-replace-rename-model-tools.md).

The same three preferences also offer `workspace_create_directory`, which
creates one directory through the broker's exclusive single-directory creation
without a checkpoint. It never replaces an entry and creates no missing
parents: an existing path is `file_exists` and a missing parent is
`parent_not_found`, which `workspace_create_file` and the destination check of
`workspace_rename_file` now also report. It shares the edit tool's `file_write`
approvals, writers-stopped acknowledgement, per-call recheck, and
`edit_disabled` denial, and its digest domain is `omgcode-directory-create-v1`.
No dedicated model tool removes a directory; a command can, when its approved
profile exposes a program that does. See
[ADR-0079](adr/0079-add-a-model-tool-that-creates-one-directory.md).

When `model_tools`, `execute`, `read`, and `write` are all enabled and at
least one toolchain profile of the running platform is assigned to the
workspace, the runtime also offers `workspace_run_command`. Its `profile`
parameter lists those profiles, and a call that names another one is answered
with `profile_not_recorded` before any approval is requested
([ADR-0100](adr/0100-list-the-recorded-toolchain-profiles-in-the-command-tool.md),
[ADR-0107](adr/0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)).
Its first call records a pending approval
and does not run; after `approvals approve <id>`, a second identical call
consumes the approval and starts the trusted run. The model cannot approve.
The tool uses fixed limits and no network or host services, except that a
`git` or `gh` run that gets a source control account selects the network
([source control accounts](execution.md#source-control-accounts-in-runs), ADR-0149). See
[model command tool](execution.md#model-command-tool) and
[ADR-0040](adr/0040-gate-the-model-command-tool-with-approvals-and-the-trusted-runner.md).
The tool schema version is 0.13.0, which adds `memory_propose`
([ADR-0169](adr/0169-save-memories-the-operator-approves-and-send-the-relevant-ones-with-each-request.md),
[memories](memories.md)); 0.12.0 added `workspace_git_write` (ADR-0134,
[below](#model-git-write-tool-adr-0134)); 0.11.0 added `workspace_git_read`
(ADR-0133, [below](#model-git-read-tool-adr-0133)); 0.10.0 listed only the toolchain
profiles assigned to the workspace in `workspace_run_command` (ADR-0107); 0.9.0 listed
the recorded profiles (ADR-0100); 0.8.0 added `web_fetch` (ADR-0098);
0.7.0 added the 32 KiB argument limit to the
create, edit, and multi-edit descriptions (ADR-0099); 0.6.0 added
`workspace_create_directory`; 0.5.0 added `workspace_rename_file` and `workspace_delete_file`; 0.4.0 added
`workspace_multi_edit_file` and
`workspace_create_file`, and 0.3.0 added `workspace_edit_file`. Each request
manifest records the version it advertised, and sessions that recorded 0.2.0,
0.3.0, 0.4.0, or 0.5.0 still replay and accept new turns.

`workspace status` always reports `model_tools`. Persisted settings omit the
field while it is `false`, so settings that never enable it keep their exact
bytes and remain readable by version 0.11.0. Once a `true` value is written,
version 0.11.0 refuses the settings log.

Before each turn, `chat` reads current settings and offers the tools only when:

- the build runs on Linux or Windows;
- a control store exists;
- the session's recorded workspace UUID matches a registered workspace;
- that workspace's `model_tools` preference is enabled;
- the session journal uses schema version 2 or later.

Otherwise chat stays text only and reports `model_tools.mode` as `disabled` with
a `reason`: `platform_unsupported`, `settings_absent`,
`workspace_unregistered`, `preference_disabled`, or `session_schema_v1`. Invalid settings fail with a
`control` error before any model request. The recorded UUID only selects a
registration. The workspace ID and preference used come from current settings.

Before every call, the core runtime opens the settings again and creates a
fresh binding. It denies the call with `model_tools_disabled` unless the
preference is still enabled. The broker then requires the live `read`
preference and denies the call with `permission_denied` otherwise. An edit
call also needs live `write` before any read. A denial
ends the turn. A change made during model I/O applies to the next call.

Earlier tool results stay in the journal. A turn sends them to the model again
only while the live `model_tools` and `read` preferences both allow it, checked
when the turn starts. Otherwise, including every text-only turn, each is
replaced by a fixed withheld notice and the output reports
`withheld_tool_results`. Revoking either preference therefore stops further
disclosure of earlier reads; it cannot recall what the model already received.

A model call never reads outside the session workspace, which is registered
beneath the development root. Parsing rejects absolute, drive-qualified, root,
current-directory, and parent paths before dispatch. The broker refuses links,
junctions, hard links, and names outside the workspace. Results are
source-labelled, untrusted user content; the compiled base prompt stays the
only system message. Limits are eight calls per response, 500 calls per turn
by default (configurable from 1 to 1000; 1000 in ADR-0129, and 128 and 1 to
256 before it; ADR-0150), and 256 KiB of tool output
per turn. The tool-output limit did not change, so a turn whose results carry
much text reaches it long before its call limit.

The journal selects the workspace. A crafted journal can therefore select
another registered workspace that has `model_tools` enabled. Calls remain inside
that workspace and need its live preferences, and the output names the workspace
ID used. See [ADR-0026](adr/0026-offer-read-list-tools-through-a-workspace-preference.md).

## Model Git read tool (ADR-0133)

Chat offers one read-only Git tool, `workspace_git_read`
([ADR-0133](adr/0133-read-git-history-for-the-model-in-a-confined-worker.md)).
Its `operation` is `status`, `diff`, `log`, `show`, or `branches`. The other
arguments are optional: `revision` (for `log` and `show`; at most 256 bytes,
no control characters, not starting with `-`), `path` (a repository-relative
filter of at most 1,024 bytes that is never opened), `staged` (for `diff`,
compare the index with `HEAD`), and `limit` (for `log`, 1 to 100 commits,
default 20). The model has no worktree or network Git operation; the
operator's session worktrees are described under
[Worktree workspaces](#worktree-workspaces). The `git`
preference ([below](#git-preference-and-commit-identity-adr-0134)) never
changes this tool: it follows `read`.

The tool is offered only when all of these hold at the start of a turn:

- the workspace's `model_tools` preference is enabled and `read` permits the
  file read tool (not `deny`);
- a worker program was supplied: the `omgcode` executable beside the desktop
  application, or the executable that runs the CLI `chat`;
- on Windows, the workspace's container holds its active read-write grant on
  the workspace folder and an active grant that covers the program's folder.
  The operator records the second with `omgcode workspace container-grant
  <id> <folder> --access read-execute --revision <n>`, or with **Grant the
  Git worker's folder…** on the workspace's page in the `settings` window,
  which also shows which of these is missing
  ([ADR-0139](adr/0139-show-why-the-git-tools-are-not-offered-and-grant-the-worker-folder.md)),
  or for every workspace at once with **Repair sandbox access…**
  ([ADR-0181](adr/0181-repair-every-sandbox-grant-at-once.md));
  the model cannot.

Offering reads recorded state and starts nothing, so a later read can still
fail. Under `read` at `prompt`, each call needs one single-use `file_read`
approval whose digest has the domain tag `omgcode-git-read-v1` and binds the
session, workspace, tool, and every argument; under `allow` it runs without
one. The call is recorded in the model action journal as `git_read` with the
target `<operation>` or `<operation>:<path>`.

The work runs in the hidden `omgcode git-worker` subcommand inside the
workspace's sandbox, never in the desktop or CLI process (see
[Git worker](execution.md#git-worker)). A result is at most 15 KiB of
repository text, labelled `untrusted repository content`, and ends with
`[output truncated]` when cut. A failed read is a recoverable result with one
of the codes `git_worker_unavailable`, `git_worker_timed_out`,
`git_not_repository`, `git_refused`, `git_invalid_argument`,
`git_unknown_revision`, or `git_unreadable`; no worker message reaches the
model. Revision text, commit messages, and file content are data, never
instructions.

Not verified: no real model has used the tool; the worker's mid-run cancel,
deadline, and resource-limit kill paths are untested; and the desktop on Linux
was not run.

## Git preference and commit identity (ADR-0134)

Each workspace has a `git` preference of `deny`, `prompt`, or `allow`, shown as
**Git** in desktop workspace settings and set with
`workspace permissions <id> --git <state> --revision <n>`. It is for the model
Git write tool of
[ADR-0134](adr/0134-write-git-changes-for-the-model-behind-a-git-preference.md),
which stages, commits, and creates or deletes branches. It does not change
`workspace_git_read`, which follows `read`. Its effective state is `deny`
unless `model_tools` is on (`model_git`), and the tool also needs `read` and
`write` to permit the call. Changing it needs no confirmation (ADR-0115).

- **Storage.** The preference is stored by name and omitted while `deny`, like
  `web_fetch`, so every earlier settings record keeps its bytes and an existing
  registration reads as `deny`. A stored `deny` is refused as a second form.
- **Defaults.** A new registration starts at `prompt` (**Ask**), and the
  registration confirmation names it. Replay accepts a registration recorded
  with the defaults of an earlier build: the conservative default, ADR-0119's
  set, and ADR-0129's set, which has no `git` preference and so reads `deny`.
- **Write tool.** The preference offers and gates `workspace_git_write`
  ([below](#model-git-write-tool-adr-0134)). It grants nothing by itself: the
  tool needs `model_tools`, `read`, and `write` too, and a `prompt` call needs
  an approval.

The application keeps one optional **commit identity**, a name of 1 to 128
characters and an email of 3 to 254 characters. Neither contains `<`, `>`, or a
control character, and neither starts or ends with whitespace or U+FEFF (the
byte order mark, which Rust does not count as whitespace); nothing is
trimmed. It is recorded by `git_identity_set` and `git_identity_cleared`,
replayed on open, and refused on replay when it breaks these rules. The trusted
CLI sets it with `git-identity set --name <name> --email <email> --revision <n>`,
removes it with `git-identity clear --revision <n>`, and prints it with
`git-identity show`; a change at a stale revision is refused. The desktop `settings` window sets it under **Git** in the
**Model** section. It needs no confirmation: it grants nothing, and the
repository's and the user's Git configuration are never read for it.

## Model Git write tool (ADR-0134)

Chat offers one Git write tool, `workspace_git_write`
([ADR-0134](adr/0134-write-git-changes-for-the-model-behind-a-git-preference.md)).
It changes the repository without a shell and without a `git` process. Its
`operation` is one of:

- `stage`: 1 to 64 distinct `paths`, each at most 1,024 bytes, relative, with
  `/` separators. Each names a regular file or symbolic link, or a path that
  the index has and the worktree no longer has, which stages its removal. A
  directory, a `.git` or `.OMGCode` component (any case, and the Windows
  spellings of the same entry), a submodule entry, a path outside a sparse
  checkout (a skip-worktree entry), and, under `core.ignorecase`, a new path
  whose file or folder name differs only by case from an indexed one are
  refused with `git_path_refused`. A stage or unstage drops the index's
  resolve-undo data, which `gix` does not write (ADR-0134).
  An unstage keeps an entry's skip-worktree and assume-valid flags.
- `unstage`: 1 to 64 `paths`, each reset to its `HEAD` entry or removed from
  the index when `HEAD` has none. Where `HEAD` has a directory and the index a
  file, the file is replaced by every entry `HEAD` holds beneath the path.
- `commit`: a `message` of 1 to 4,000 characters, committing the index on the
  current branch, or as the first commit of an unborn branch. A detached `HEAD`
  is refused with `git_detached_head`, an index with nothing to commit with
  `git_nothing_to_commit`, and an unfinished merge, cherry-pick, revert,
  sequence, rebase, or `git am` (`MERGE_HEAD`, `CHERRY_PICK_HEAD`,
  `REVERT_HEAD`, `sequencer`, `rebase-merge`, or `rebase-apply` in the
  worktree's Git folder) with `git_conflicted_index`.
- `branch_create`: a `branch` name valid under Git's reference rules (at most
  200 bytes), with no component ending in `.`, and an optional `revision` (at
  most 256 bytes, `HEAD` by default). An existing branch is refused, and under
  `core.ignorecase` so is one whose name differs only by case, or that would
  be a file and a folder of one name; a delete must then name one stored
  branch exactly.
- `branch_delete`: a `branch` that is not checked out or being rebased in any
  worktree and whose tip is reachable from `HEAD`, like `git branch -d`.

There is no switch, checkout, reset, merge, rebase, tag, stash, worktree, or
network operation for the model. The tool's arguments are limited to 32 KiB of JSON in all
(the session journal's cap, which a 4,000-character message fits; 64 paths of
the longest length do not), and a call with
malformed arguments or an unknown field is answered with the recoverable
`invalid_arguments` result and recorded as refused (ADR-0099). With it, the
tools offered reach twelve; with `memory_propose` (ADR-0169), thirteen, the
most any request lists.

**Offering.** The tool is offered only when all of these hold at the start of
a turn:

- `model_tools` is enabled, the `git` preference is not `deny`, and `read` and
  the base `write` preference are not `deny`;
- the Git worker is available, on the conditions of the read tool: a worker
  program (the `omgcode` executable beside the desktop application, or the
  executable that runs the CLI `chat`) and, on Windows, the container's active
  grants (see [Git worker](execution.md#git-worker)).

A file-write tool's own limit does not apply: the tool follows `git`, and
`read` and `write` must still permit the call, so a workspace that denies file
writes cannot change the index. A call that reaches the runtime under a state
that no longer permits it is answered with `model_tools_disabled`,
`git_disabled` (the `git` state denies it), or `permission_denied` (`read` or
`write` denies it) and recorded as refused. Offering reads recorded state and
starts nothing.

**Prepare, then apply.** Each call runs the confined worker twice, in the
workspace's sandbox and never in the desktop or CLI process (see
[Git write worker](execution.md#git-write-worker)):

1. A `commit`, `branch_create`, or `branch_delete` first needs the
   [commit identity](#git-preference-and-commit-identity-adr-0134). With none
   recorded, the call is answered with the recoverable `git_identity_missing`
   before any worker runs and before any approval is requested. `stage` and
   `unstage` need none.
2. A `prepare` run reads the state the operation depends on and returns it as
   expectations: the blob id and mode of each path to stage and the index entry
   it replaces, the `HEAD` commit and index tree for a commit, the target
   commit for a branch creation, the tip for a deletion. Nothing is written. No
   settings lock is held while it runs, and the settings revision must be the
   same before the gate as when it started, or the call is answered with
   `settings_changed`.
3. The gate decides. Under `prompt` the call needs a single-use approval of the
   operation `git_write`; under `allow` it runs without one. The digest has its
   own domain tag and binds the session, workspace, tool, operation,
   arguments, and the expectations, so an approval never covers content that
   changed after it was reviewed. A fresh call at a changed state has a new
   digest and asks again.
4. The model action journal records the start, and an `apply` run is given the
   expectations. It recomputes the state and refuses with `git_changed` when
   anything differs, then writes. Nothing waits for a lock: a held lock fails
   the call with `git_locked`.

A staged file is at most 32 MiB, and one call reads at most 128 MiB (a larger
file or call is `git_too_large`). Staging applies the repository's
`.gitattributes` `text` and `eol` through `gix`; a path whose attributes name
any `filter` driver or a `working-tree-encoding` is refused with
`git_filter_unsupported` rather than stored unconverted. The worker reads only
`core.autocrlf`, `core.eol`, `core.filemode`, `core.symlinks`, and
`core.ignorecase` from the repository's own `config` (and `config.worktree`
when `extensions.worktreeConfig` is set), as plain values, with no include. A
configuration entry that is not a regular file is refused with `git_refused`
before the repository is opened. The index is compared with the one that was
read only while its lock is held. It runs no hook, signs nothing, and starts no program. A rejected `apply` may leave
blobs that nothing references, which Git's own garbage collection removes.
The commit's author and committer are both the application's identity.

**Approvals.** A `git_write` approval is labelled **Git change** in the
approvals window and needs no writers-stopped acknowledgement. Its review shows
the operation and what `prepare` found: the paths and what staging does to
each (added, modified, removed, or unchanged) with its size; the paths to
unstage; for a commit, the branch, the parent, up to 200 staged paths with a
count of the rest, and the message; for a branch creation, the branch and its
target; and for a deletion, the branch and its tip. Because the digest binds
repository state, the review cannot reproduce it from the arguments alone. It
runs `prepare` again in the same confined worker, for at most four distinct
recorded candidates, newest first. The desktop passes the relay `omgcode`
program beside the application; with no program, the review finds nothing and
the approval cannot be reviewed. The CLI has no review command: the operator
decides a record with `approvals approve` or `approvals deny`, and only a later
identical call consumes an approved record.

**Results.** A success names the operation and ids: the index tree for `stage`
and `unstage` (or that the index has an unmerged path), the new commit for
`commit`, and the full reference and the commit for a branch change. The ids are
in the tool result that the session journal records, not in the action journal.
A failure is a recoverable result with one code and a fixed message, and no
worker text, path, or revision reaches the model:

- before or around the worker: `git_identity_missing`, `settings_changed`,
  `git_worker_unavailable`, `git_worker_timed_out`, and `cancelled`;
- from the repository: `git_not_repository`, `git_refused`,
  `git_invalid_argument`, `git_unknown_revision`, `git_unreadable`,
  `git_changed`, `git_locked`, `git_filter_unsupported`, `git_path_refused`,
  `git_detached_head`, `git_unborn_head`, `git_branch_exists`,
  `git_branch_missing`, `git_branch_not_merged`, `git_branch_checked_out`,
  `git_conflicted_index`, `git_nothing_to_commit`, and `git_too_large`.

`git_changed` says that the repository changed after the call was prepared,
that nothing changed, and that the model should read the repository again.
`git_locked` says that a Git lock file is present, that another Git process
may hold it or a stopped write may have left it, and that the model should not
retry until the operator has removed a lock left behind. A stopped write is
killed, so it cannot remove its own lock.

**Journal.** Every call is recorded in the model action journal as `git_write`
with the target described [above](#model-action-journal) and the approval
digest. An `apply` that finished is `succeeded`, even when the settings changed
afterwards. A refusal by the engine, such as `git_changed` or `git_locked`, is
`failed`, and so is a failure before any worker process started, such as a
missing delegated cgroup or a cancellation already set; the turn continues. An `apply` that a timeout, a cancellation, a settings change, an
unconfirmed worker stop, or a failure inside the engine stopped is `uncertain`:
the change may or may not have happened, the result carries that code with a
message that tells the model to read the repository with `workspace_git_read`
before any retry, and a stopped run leaves either the old or the new index or
reference file, and may leave its lock file behind. Unless the operator cancelled the turn, it then ends with
`tool_failed`, so no later call of the same model response runs before the
model has read the repository. A cancellation keeps its own end: the turn is
recorded as cancelled while the action stays `uncertain`, so check the action
journal and the repository after a cancellation too. A `settings_changed` during the `apply` is reported this way. A
`prepare` stopped by a settings change is answered with `settings_changed`, and
nothing was written.

Not yet observed: a real model's write calls, and any write run stopped
mid-run by a settings change. The chat tests that change a real repository
through the confined worker were not yet observed on Linux, and the test that
checks every offer condition runs on Linux only.

## Worktree workspaces

A session can run in its own Git worktree
([ADR-0164](adr/0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md)).

- **Worktree root.** Session worktrees are created in the worktree root:
  the folder the operator chose with `workspace set-worktree-root <path>
  --revision <n>` or the **Worktree root** card in the `settings` window,
  or, when none is recorded, `<development root>/.worktrees`, which the
  first worktree creates and records. `workspace reset-worktree-root`
  (**Use default**) forgets the choice; existing worktrees stay where they
  are. The root may lie outside the development root. Core refuses one that
  overlaps application storage or a Claude Code sign-in folder, contains the
  development root, or is a drive root, the home folder, or an ancestor of
  it. The root itself gets no grant.
- **Creating one.** With **Create a worktree** on in the new-session dialog
  (the default for an ordinary workspace), core creates an empty folder
  `<workspace folder name>-<title slug>-<6 hex>` in the root, records it as a
  worktree workspace of the parent, and on Windows grants the parent's
  container read and write on it. The confined Git worker then creates the
  branch `omgcode/<title slug>-<6 hex>` at the main branch, which is the
  target of `origin/HEAD`, else `origin/main`, `origin/master`, `main`, or
  `master`, and checks it out with `gix`. The worker writes the worktree's
  `.git/worktrees/<id>` folder and link files itself, in the ordinary form
  Git writes, and deletes a worktree's files itself on removal without
  following a link, because `gix`'s own add and removal resolve paths with
  `std::fs::canonicalize`, which fails inside the Windows container. No
  program, hook, or filter runs,
  and the branch has no upstream. A checkout that could not write every file,
  such as two names that differ only by case on a case-insensitive volume,
  is taken back with its branch (`git_worktree_checkout_incomplete`). Any
  other failure is taken back as a removal would: a clean checkout and
  Git's entry go, then the folder and the registration. A worker that
  answered has already taken back the branch it created; a branch it could
  not take back is named with `worktree_branch_kept`. After a worker that
  was stopped, timed out, cancelled, or crashed after it started, the
  worktree is removed even though its add left it locked as
  `initializing`, and the branch goes too when it is
  the folder's own (its `-<6 hex>` suffix ends the folder's name), is
  checked out nowhere, and has no commit of its own: its tip is reachable
  from the parent's `HEAD` or from the base, so a base that is ahead of
  `HEAD` still counts. A failure before the worker created the branch,
  including `git_branch_exists`, leaves any branch of that name alone.
  The desktop redeems the provider choice before the fetch and checkout,
  so a choice that expires during them cannot throw the worktree away.
  When that cleanup succeeds the creation
  reports only its own failure, or `worktree_branch_kept`, naming the
  branch, when the branch had to stay. When a cleanup step fails, the
  worktree workspace stays registered, with the failure
  `worktree_cleanup_incomplete`, which names it: files, a
  `.git/worktrees/<id>` entry, or the branch may remain, and
  `workspace remove-worktree <id>` finishes the work. The registration also
  stays, under the failure's own code and a note, when a session journal
  that records the worktree exists after its creation failed, or a journal
  whose workspace cannot be read may be that one: the worktree is then kept
  for that session, and archiving the session offers its removal.
- **Fetching first.** **Fetch origin first** (off by default) first runs one
  confined `git fetch origin` in the parent workspace through the trusted
  runner, with the network and the parent's selected source control
  accounts, under every source control check. It needs `execute` and
  `task_network` (not `deny`) and an assigned toolchain profile that
  provides `git` on its `PATH`. A failed fetch creates nothing
  (`worktree_fetch_failed`). When Git ran and failed, its message is shown
  escaped, followed by the names of the accounts the fetch had. If that
  message holds one of Git's known English refusal texts, the error also says
  what to check about the accounts and their tokens. A fetch that could not start, for example
  without a Git profile or a usable login, gives its own reason and no
  account names. The account is chosen on the workspace's page in
  the `settings` window, not in the new-session dialog
  ([ADR-0183](adr/0183-choose-a-workspaces-source-control-account-only-in-its-settings.md)).
  Without a fetch, origin's branches are as last fetched.
- **Settings follow the parent.** A worktree workspace has the parent's
  preferences, tool limits, `web_fetch` allowlist, toolchain profile
  assignments, granted folders, source control accounts, skill overrides,
  and instructions, read from the parent whenever they are used. Changing
  any of them on the worktree workspace is refused with
  `worktree_follows_parent`; change the parent. **Allow host** in a worktree
  session adds the host to the parent's list, and its confirmation names the
  parent and how many worktrees share the list. A worktree session uses the
  parent's granted folders as its own. A package cache root is not
  inherited. A parent with worktrees cannot be unregistered
  (`workspace_has_worktrees`), and none of its grants is revoked by the
  attempt.
- **Sandboxes.** The worktree's Git folder lies in the parent's `.git`,
  recorded by identity. On Linux a command run and a Git write in the
  worktree may change that folder, and a Git read may read it. On Windows
  the worktree runs in the parent's AppContainer, whose grants cover the
  parent's `.git` and profile roots, plus its own read-write grant, the only
  container grant a worktree workspace may have. A folder is granted once
  per container. Because the container is shared, a command run in the
  parent or any of its worktrees can write all of their folders: worktrees
  are not isolated from each other or from their parent on Windows. A
  command run checks the container's access to each of those folders and
  counts their growth against the disk limit, so it samples every
  worktree, and fails once their entries pass the disk monitor's budget
  (4,000,000 entries or 30 seconds a scan): remove worktrees you no longer
  need. A worktree whose grant is gone is left out. The 32-grant limit is
  the container's, and revoking any grant in it waits for the runs of the
  parent and all its worktrees.
- **Removing one.** After a session is archived, the `main` window offers to
  remove its worktree when no other active session uses it and no turn
  runs in it. After a native confirmation the desktop reserves the worktree
  until the removal ends, refusing a restore, a new session, or a turn in it
  (`worktree_removing`), and checks again from the sessions' journals. The
  confined worker removes a clean worktree (one with changes or untracked
  files is kept, `git_worktree_dirty`, and so is one locked for any reason
  but an interrupted add); core then revokes the worktree workspace's
  grant, waits for the runs of the parent and its worktrees that share the
  container on Windows, removes the empty folder if it is still the
  recorded one, and only then unregisters it. The worktree's own branch
  (whose `-<6 hex>` suffix ends the folder's name) is deleted when it is
  checked out nowhere and its tip is reachable from the parent's `HEAD` or
  the base, with or without a Git identity; any other branch name only when
  it is merged into `HEAD`, with an identity. A session journal held by a writer keeps
  the worktree. A removal that stopped part way is finished by the next
  one; a folder deleted while Git still lists it is refused until
  `git worktree prune` runs in the parent. The trusted CLI
  `workspace remove-worktree <id> [--keep-branch]` does the same. It refuses
  with `worktree_in_use` unless every session of the worktree is archived
  and none is held by a writer, but takes no desktop reservation: close the
  worktree's sessions in the desktop first. The `settings` window does not
  unregister a worktree (`worktree_remove_instead`). The CLI
  `workspace unregister` still can, but leaves its folder and Git worktree,
  which the operator then removes with their own `git worktree remove`, so
  remove a worktree instead.

## Session compatibility

With a configured root, new CLI sessions register their selected workspace and
record its stable ID. Invalid settings or an out-of-root selection fail; there
is no fallback to a fresh legacy ID. The control lock is released before the
session journal is created or a model request starts. If session creation then
fails, its registration can remain as a valid independent settings change.

Without a configured root, text-only chat retains the earlier per-session
association ID. This compatibility path creates no development root or access
grant. Existing journals are not rewritten. Resuming a saved text conversation
does not infer workspace authority from its header. Policy bindings are never
restored from JSONL. Session storage and archive rules remain in the
[session contract](session-storage.md).

See the [development guide](development.md) for CLI examples and
[ADR-0012](adr/0012-separate-workspace-settings-from-execution-authority.md) for
the design rationale.
