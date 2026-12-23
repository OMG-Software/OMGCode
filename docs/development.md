# Build and run the core prototype

OMGCode 0.69.0 is a developer CLI prototype with workspace permission
settings and bounded native file operations through trusted operator commands.
It can send a text conversation to an explicitly selected local LM Studio model
and save that conversation. It can read/list files, exclusively create new
files/directories, and preview a bounded diff against trusted proposed content
in a registered workspace. When a workspace enables `model_tools`, chat runs
the core's bounded turn/tool runtime so the model can read and list files in
that workspace; with `read` and `write` enabled it can request an exact edit
or multi-edit of an existing file, the creation of a new file, the rename of a
file, the deletion of a file after a checkpoint, or the creation of one
directory whose parent exists, and with `execute`, `read`, and `write` enabled
it can request a command once a toolchain profile is recorded for the running
platform. Each write or command needs an approval under `prompt` and none
under `allow`
([ADR-0063](adr/0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)).
With `model_tools` enabled and a `web_fetch` preference of `prompt` or
`allow`, it can also fetch one public HTTPS page per call (ADR-0098).
Trusted CLI apply can
replace an existing file on Linux ext4, btrfs, XFS, tmpfs, or ZFS or on Windows
NTFS or ReFS ([ADR-0069](adr/0069-allow-refs-btrfs-xfs-tmpfs-and-zfs-for-trusted-apply.md)). Trusted restore puts a
retained checkpoint's original bytes back through apply, and trusted checkpoint
deletion removes one resolved private entry. The trusted `run` command starts
one program in a workspace whose `execute` preference is enabled, under
Landlock and a seccomp socket filter on Linux or a per-workspace AppContainer
on Windows. It uses an operator-declared toolchain profile and records each
run in a run journal. Every run is limited in memory, live processes, and CPU
time. A program started by `run` can create, change, and
delete workspace files without a checkpoint. The CLI's `file` commands cannot
delete workspace files, and the CLI cannot use Git or connect to MCP servers.
When a workspace enables `model_tools`, chat lets the model read and list
files in that workspace, request an exact edit, multi-edit, file creation,
rename, checkpointed deletion, or directory creation
([ADR-0079](adr/0079-add-a-model-tool-that-creates-one-directory.md)) with
read/write, and request a command with
execute/read/write once a toolchain profile is recorded for the running
platform
([ADR-0100](adr/0100-list-the-recorded-toolchain-profiles-in-the-command-tool.md)).
Each write or command needs an approval under `prompt` and none under `allow`.
A separate `web_fetch`
preference lets it fetch one public HTTPS page per call, with an approval
for each fetch under `prompt` and for each host off the workspace allowlist
under `allow` (ADR-0098). Other model network tools, and Git and MCP tools,
are not implemented. Trusted commands record and apply the Windows container
grants; see [command execution](execution.md).

Version 0.29.0 also adds a prototype Tauri desktop shell,
`omgcode-desktop`, with a session tree, search, chat, and an approvals window.
It has no Windows installer and has run only on Windows; the testing build's
Linux packages ([ADR-0151](adr/0151-publish-linux-distribution-packages-in-the-latest-release.md))
were only start-checked in containers. See [Desktop shell](#desktop-shell)
below and the [desktop interface guide](desktop-interface.md).

The core's byte-input replacement inspectors remain read-only. Its file broker
also provides `checkpoint_prepare` on Linux and Windows with fresh read/write
authority.
Private initialization, exact manifest/payload validation, bounded retention,
and synced journal appends are implemented. No CLI command creates a standalone
checkpoint. The CLI provides existing-only inspection and acknowledgement:

```text
omgcode --data-dir /private/omgcode-data file checkpoints --workspace WORKSPACE_UUID
omgcode --data-dir /private/omgcode-data file acknowledge-checkpoint OPERATION_UUID \
  --workspace WORKSPACE_UUID
```

Checkpoints live in each workspace's `.OMGCode` folder, which Git ignores
and the broker refuses to open. `--workspace` selects that folder; without
it, the checkpoint commands use the legacy store in the data directory
that versions before 0.49.0 wrote ([ADR-0070](adr/0070-keep-checkpoints-in-a-protected-per-workspace-omgcode-folder.md)).

These commands require existing workspace settings, but no workspace/session
selection. Inspection never initializes storage and returns metadata only.
Acknowledgement never applies, restores, deletes, retries, or grants access.
A standalone prepared checkpoint remains unresolved until acknowledged.
On Windows the data folder must grant access only to the current user, SYSTEM,
and Administrators, including through inherited grants. Otherwise checkpoint
storage is refused; choose a private `--data-dir` or remove the extra grant.
See the
[checkpoint storage contract](file-access.md#implemented-checkpoint-storage-phase-a2b).

For a trusted apply, stop all independent writers before starting. Use the
preview's current SHA-256 and exact byte count as the precondition. Supply the
complete proposed content from a local file:

```text
omgcode --data-dir /private/omgcode-data file apply WORKSPACE_UUID notes.txt --session SESSION_UUID --content-file /private/proposed.txt --expected-sha256 CURRENT_SHA256 --expected-bytes CURRENT_BYTES --writers-stopped
```

The flag confirms an operating assumption. It does not lock external editors
or make the rename conditional on the expected bytes. A reported uncertainty
requires inspection of the target and retained checkpoint evidence before
acknowledgement or any new apply. See the
[native apply contract](file-access.md#implemented-native-apply-phase-a2c).

To restore a retained checkpoint, read the file's current SHA-256 and byte count
first. Those values describe the current file, not the checkpoint. The restore
checkpoints the current bytes as a new operation before it publishes:

```text
omgcode --data-dir /private/omgcode-data file restore WORKSPACE_UUID notes.txt --session SESSION_UUID --checkpoint OPERATION_UUID --expected-sha256 CURRENT_SHA256 --expected-bytes CURRENT_BYTES --writers-stopped
```

A checkpoint restores only the workspace and exact path it recorded. A later
edit causes `checkpoint_conflict` without mutation.

To get back a file that the model's approved `workspace_delete_file` removed,
name its checkpoint and add `--removed` instead of a current-file digest and
size. The file must not exist, and the restore recreates it through the
exclusive create:

```text
omgcode --data-dir /private/omgcode-data file restore WORKSPACE_UUID notes.txt --session SESSION_UUID --checkpoint OPERATION_UUID --removed --writers-stopped
```

The output reports `restored_from`, and the checkpoint stays retained. An
existing entry of any name is `checkpoint_conflict` and is never replaced. The
recreated file takes the broker's default creation mode or inherited access
list; its former mode, owner, access list, and timestamps are not restored. No
new checkpoint is recorded, because nothing is destroyed. A replacement
checkpoint is refused with `--removed`, and a removal checkpoint is refused
without it. `--removed` cannot be combined with the digest and size options. To free checkpoint capacity,
acknowledge any unresolved operation, then permanently delete one entry:

```text
omgcode --data-dir /private/omgcode-data file delete-checkpoint OPERATION_UUID \
  --workspace WORKSPACE_UUID --permanent
```

Deletion removes the entry's payloads, manifest, and any retained stage. The
ledger keeps its history. If deletion is interrupted, every file operation is
refused until the same command is repeated. See the
[restore and deletion contract](file-access.md#implemented-restore-and-checkpoint-deletion-phase-a4).

Deletion keeps the deleted entry's ledger records until the ledger is
compacted. Apply, restore, and deletion compact it first when it lacks room.
To compact it on request, discarding every deleted entry's history:

```text
omgcode --data-dir /private/omgcode-data file compact-checkpoints \
  --workspace WORKSPACE_UUID --discard-history
```

Copy `.OMGCode/replacement-v1/ledger.jsonl` first if that history is needed.
See [ledger compaction](file-access.md#implemented-ledger-compaction-phase-a5).

If the `.OMGCode` folder is deleted or changed outside OMGCode, every file
operation in the workspace is refused with `checkpoint_store_missing` or
`checkpoint_store_changed`. To abandon the folder and start a new one:

```text
omgcode --data-dir /private/omgcode-data file forget-checkpoint-store \
  --workspace WORKSPACE_UUID --abandon
```

The folder is left in place. Move, delete, or empty it before the next
write. See the [workspace checkpoint folder](file-access.md#workspace-checkpoint-folder-adr-0070).

## Build

Install Rust through rustup and use a native Windows or Linux development
environment. Windows needs the MSVC linker and Windows SDK, normally supplied by
Visual Studio Build Tools with Desktop development with C++. Linux needs a
working C linker. Run these commands from the repository root:

```text
rustup toolchain install 1.99.1 --profile minimal --component rustfmt --component clippy
cargo build --workspace --locked
cargo run --locked -p omgcode-cli -- capabilities
cargo run --locked -p omgcode-cli -- prompt
```

`cargo build --workspace` includes the desktop crate, which embeds the built
frontend. Build the frontend first (see [Desktop shell](#desktop-shell)), or
build only the crates you need with `-p`. The core crate compiles SQLite's C
source through the `cc` crate, so a C compiler is required on every host.

The repository pins Rust 1.99.1, edition 2024, for all five crates. This is also
the declared minimum version; no older compiler is supported. Cargo.lock fixes
the resolved dependency graph. The executable is named omgcode.

## Desktop shell

The shell needs Node 24 for its frontend, and on Linux the WebKitGTK packages
listed in [platform support](platform-support.md#desktop-shell). Build the
frontend before any Cargo command that includes `omgcode-desktop`, including
`check`, `clippy`, `build`, and `test`. Without `ui/dist` the build fails with
`The frontendDist configuration is set to "ui/dist" but this path doesn't exist`.

```text
cd crates/omgcode-desktop/ui
npm ci
npm run build
cd ../../..
cargo build -p omgcode-desktop --locked
cargo run -p omgcode-desktop --locked -- --data-dir <scratch-directory>
```

Always pass a scratch `--data-dir` when developing, so a run does not use the
real per-user data. `--provider-profile <name>` makes the shell take its
endpoint and its server token from a profile and its stored credential (see
[Use a stored credential for chat](#use-a-stored-credential-for-chat)); it
cannot be combined with `--endpoint`. `--stream <on|off>` (default `on`) chooses
whether chat turns send streamed model requests and show the reply as it is
generated; `off` sends non-streaming requests. Any other value is a usage error
(exit status 2). The frontend commands, the launch arguments, the Tauri
development command, and the limits are in the
[desktop interface guide](desktop-interface.md#development). The shell has not
run on Linux.

## Application namespace and existing prototype data

The command is `omgcode`, the model-token variable is `OMGCODE_LM_TOKEN`,
and new session filenames start with `omgcode-`. Default private storage uses
the OMGCode application identity; Linux normalizes its directory name to
`omgcode`. The application does not search for or move previous data.

Version 0.7.0 replaces the OrangeCode namespace. Update scripts and Rust
dependencies to the new command and crate names. Set `OMGCODE_LM_TOKEN` in
trusted launch configuration if authentication is required. The earlier
`ORANGECODE_LM_TOKEN` name is no longer read. Existing private data remains in
its original location; the new default does not import earlier settings.

To keep existing workspace settings, select their original private directory
explicitly with `--data-dir`. Do not relocate the control journal: its recorded
directory path and native identity must still match. Configure a new store
through the trusted workspace commands if the old directory must move.

To reuse a session with a different filename prefix, first close all writers
and keep a private backup. Change only the filename prefix to `omgcode-`;
retain the timestamp, UUID, `.jsonl` extension, and all journal bytes. Then use
`session inspect` with its explicit path and the intended `--data-dir` before
continuing. The JSONL schemas are unchanged. Inspection does not grant workspace
access or replay actions. For an earlier `orangecode-` filename, replace only
that prefix with `omgcode-`. See
[ADR-0020](adr/0020-rename-the-project-to-omgcode.md).

## Workspace settings

Use a private application data directory outside your development root. These
examples use Windows paths; on Linux use separate paths such as
`/home/me/.local/share/omgcode` and `/home/me/dev`. Create the root and
project directories first. Each command returns JSON. Use the current revision
from its output for the next mutation; replace WORKSPACE_ID and SESSION_UUID
with returned workspace ID and a UUIDv4 session selection.

```text
omgcode --data-dir C:\omgcode-data workspace status
omgcode --data-dir C:\omgcode-data workspace set-root C:\dev --revision 0
omgcode --data-dir C:\omgcode-data workspace register C:\dev\project --revision 1
omgcode --data-dir C:\omgcode-data workspace permissions WORKSPACE_ID --revision 2 --write false
omgcode --data-dir C:\omgcode-data workspace permissions WORKSPACE_ID --revision 3 --model-tools true
omgcode --data-dir C:\omgcode-data workspace check WORKSPACE_ID --session SESSION_UUID --operation read
omgcode --data-dir C:\omgcode-data workspace audit --limit 20
omgcode --data-dir C:\omgcode-data workspace container-grant WORKSPACE_ID C:\dev\project --access read-write --revision 4
omgcode --data-dir C:\omgcode-data workspace container-grant WORKSPACE_ID C:\Users\me\.cargo --access read-execute --revision 5
omgcode --data-dir C:\omgcode-data workspace container-revoke GRANT_UUID
omgcode --data-dir C:\omgcode-data workspace unregister WORKSPACE_ID --revision 6
```

`status` initializes an absent store at revision zero. `check` and `audit`
require existing state. `unregister` removes a registration and its settings,
deletes its saved desktop instructions, and touches no file in the folder; a
container grant refuses it until it is revoked
([ADR-0081](adr/0081-unregister-a-workspace.md)). The `--read`, `--write`,
`--execute`, `--task-network`, `--host-services`, and `--web-fetch` flags take
`deny`, `prompt`, or `allow`; `true` and `false` still work for the first five
(`true` means `prompt`, except for `--read`, where it means `allow`). The six
per-tool flags (`--edit-tool`, `--multi-edit-tool`, `--create-tool`,
`--rename-tool`, `--delete-tool`, `--create-directory-tool`) take only those
three words and can only narrow `--write`. `--model-tools` takes `true` or
`false`. A workspace keeps the preferences recorded for it. One registered
under ADR-0119 started with `read` and `write` at `allow`, `execute`,
`task-network`, `host-services`, and `web-fetch` at `prompt`, and `model-tools`
off; one registered before that started with `read` at `allow`, `write` at
`prompt`, and `execute`, `task-network`, `host-services`, and `web-fetch`
denied and `model-tools` off. From 0.83.0 (ADR-0129), new workspaces allow
`read`, `write`, `execute`, and `web-fetch`, prompt for `task-network` and
`host-services`, and turn `model-tools` on. All decisions
still report `execution_allowed: false`; only the trusted `run` command starts
a process, and the model command tool reaches it after a consumed approval
under `prompt`, or without one under `allow`; the model write tools follow the
same rule. Settings commands do not dispatch
tools. `--model-tools true` lets chat offer the model read/list tools, with
read/write the edit, multi-edit, create, rename, delete, and
create-directory tools, with execute/read/write the command tool when a
toolchain profile is recorded for the platform, and with `--web-fetch` other
than `deny` the `web_fetch` tool. `web-host-add`, `web-host-remove`, and
`web-host-list` manage the workspace's allowlist of at most 100 host patterns,
which lets `--web-fetch allow` skip the approval for those hosts
([ADR-0098](adr/0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md),
[ADR-0110](adr/0110-allow-a-web-host-from-a-fetch-approval-and-list-100-hosts.md)).
`account-select <workspace> <account>`, `account-deselect`, and
`account-list` choose the source control accounts a workspace uses, so a
model's `git push`, `fetch`, `pull`, `clone`, or `ls-remote`, and `gh` for a
GitHub account, get the account's token and, under `task_network`, the
network
([Source control accounts in runs](execution.md#source-control-accounts-in-runs), ADR-0149).
`omgcode review-host log-in` adds or logs in an account through Git
Credential Manager.
See [model tools](workspace-permissions.md#model-readlist-and-command-tools).
See the [workspace contract](workspace-permissions.md) for limits and failures.
`container-grant` and `container-revoke` work on Windows only. They change ACLs
for the workspace's AppContainer and record each change; see
[container grants](execution.md#container-grants).

## Provider credentials

Version 0.27.0 stores provider API keys in protected OS storage and binds each
one to an `api_key` provider profile ([ADR-0042](adr/0042-store-provider-credentials-in-protected-os-storage.md)).
Subscription and `none` profiles refuse a stored API key; a signed-in ChatGPT
`subscription` profile holds the tokens its sign-in stored instead
([ADR-0093](adr/0093-sign-in-with-chatgpt-and-use-the-plan-through-the-responses-api.md)).
On the CLI a stored credential is read only through `--provider-profile`: an
`lm_studio` profile's server token, a hosted `api_key` profile's key
(ADR-0092), or a signed-in ChatGPT profile's tokens (see
[Use a stored credential for chat](#use-a-stored-credential-for-chat)). Without
that flag `chat` uses the prototype `OMGCODE_LM_TOKEN` input.

A profile can record one endpoint (ADR-0048). `provider-profile-add` takes an
optional `--endpoint <url>` of at most 256 bytes, checked against the
profile's kind. A local kind (`lm_studio`, `ollama_local`) accepts the form
`http://<literal loopback IP>:<non-zero port>/v1`, with no user information,
query, or fragment. A hosted kind accepts only its provider's one documented
endpoint (ADR-0092); an `openai` profile, including a ChatGPT `subscription`
profile, accepts only `https://api.openai.com/v1`. An `openai_compatible`
profile accepts an `https://` base URL under the rules in
[provider authentication](provider-authentication.md). The endpoint is not a secret, and no
command changes it. To use another endpoint, remove the profile and add a new
one. For example:

```powershell
omgcode --data-dir C:\omgcode-data workspace provider-profile-add example-lms --kind lm_studio --auth api_key --endpoint http://127.0.0.1:1234/v1 --revision 6
```

`provider-profile-show` and `status` print an `endpoint` field only when the
profile records one.

In PowerShell:

```powershell
omgcode --data-dir C:\omgcode-data workspace provider-profile-add work --kind openai --auth api_key --revision 6
$key = Read-Host -AsSecureString -Prompt 'API key'
[System.Net.NetworkCredential]::new('', $key).Password | omgcode --data-dir C:\omgcode-data workspace provider-credential-set work --revision 7
Remove-Variable key
omgcode --data-dir C:\omgcode-data workspace provider-profile-show work
omgcode --data-dir C:\omgcode-data workspace provider-credential-remove work --revision 8
```

`provider-credential-set` reads the secret from standard input only. It never
accepts the secret as an argument or environment variable, and it refuses a
terminal, which would echo the secret as it is typed. It reads at most 16 KiB
plus one line ending, removes exactly one trailing `\n` or `\r\n`, and refuses
empty input. Pipe the secret without placing it on a command line, as above.
The secret is read before the control store is opened, so no settings lock
is held while the command waits for input.

Windows PowerShell 5.1 sends piped text in its `$OutputEncoding`, which is
ASCII by default, and appends CRLF; the CLI removes the CRLF. A non-ASCII key
needs PowerShell 7 or an explicit UTF-8 `$OutputEncoding`. The plaintext is
briefly held as a .NET string in the shell.

In bash, `read -s` does not echo, and `printf` is a builtin, so the key is not
in a process argument list or the shell history:

```sh
IFS= read -rs key && printf '%s' "$key" | omgcode --data-dir ~/omgcode-data workspace provider-credential-set work --revision 7; unset key
```

Each set stores a new credential under a fresh random identifier, then records
`provider_credential_bound` with the profile, the identifier, and the backend.
Setting a credential on a bound profile rotates it: the old native item is
deleted only after the new binding is recorded. `provider-credential-remove`
records `provider_credential_removed`, then deletes the native item.
`provider-profile-remove` names a bound credential in its own
`provider_profile_removed` event and then deletes the item. Output and
`workspace status` report the identifier and backend, never the secret. When
an unbound item cannot be deleted, the command still succeeds and reports a
`warning` with code `credential_orphaned` and the identifier to remove by hand.

Credential failures use stable error codes: `credential_unavailable`,
`credential_storage_not_private` (Windows: the data folder grants another
account access or is not an ordinary folder; the message names the failed
check), `credential_locked`, `credential_not_found`, `credential_exists`,
`credential_corrupt`, `credential_input`, `credential_io`,
`credential_prompt_required` (the Secret Service asked for confirmation,
which OMGCode never shows), `credential_orphaned` (nothing was recorded, and
an item for the named identifier may remain and could not be deleted), and
`credential_binding_uncertain`. The last means the binding's journal write
failed after it began, so it may or may not be recorded. The new item is
kept and the message names it, and any replaced identifier. Run
`provider-profile-show`: if it shows the new identifier, keep it or remove it
with `provider-credential-remove`, and delete the replaced item by hand;
otherwise delete the new, unbound item by hand. A recorded binding never
names an item that OMGCode deleted. A review host's removal whose record may
be on disk is `credential_removal_uncertain`: it names the kept item, and
`review-host list` no longer shows it once the host is gone. `capabilities` reports `credential_store` with the
backend and its state. A control journal written by 0.27.0 cannot be read by
0.26.0.

- **Windows:** each credential is a DPAPI blob for the current user in
  `<data-dir>\credentials-v1`, written create-only with an owner-only DACL.
  The data folder must meet the private-root rule used by checkpoint storage.
  A folder that grants another account access is
  `credential_storage_not_private`; a missing folder is
  `credential_unavailable`. The desktop `settings` window can remove the
  extra grants after a native confirmation (ADR-0073); the CLI cannot. An
  edited, truncated, or
  copied blob, or a broadened DACL, is `credential_corrupt`.
- **Linux:** each credential is one item in the Secret Service default
  collection on the session bus, for example the gnome-keyring login
  collection. OMGCode never unlocks a collection: unlock it outside OMGCode,
  or the command fails with `credential_locked` before anything is recorded.
  It never runs a Secret Service prompt either: a service that asks to
  confirm a new item or a deletion gets the prompt dismissed, and the command
  fails with `credential_prompt_required`. An item is first created as an
  empty placeholder with an `omgcode_state=pending` attribute; the secret is
  then sent through the encrypted session and the marker removed. A
  placeholder left by an interrupted store loads as `credential_corrupt`.
  Each operation reads the service's `Collections` property before it opens
  the encrypted session, because gnome-keyring can abort on an
  `OpenSession` that is a connection's first call
  ([ADR-0161](adr/0161-read-the-secret-service-before-opening-a-session.md)).
  No bus, service, or default collection is `credential_unavailable`. Nothing
  falls back to a plaintext file.

Any process running as the same user can read these credentials. The stores
protect them at rest and from other users, not from same-user code.

### Registry credentials for package fetch

[ADR-0056](adr/0056-send-registry-credentials-to-one-declared-origin.md) binds a stored secret to one declared origin of a package-network
profile. The commands are trusted-CLI only:

```powershell
omgcode --data-dir C:\omgcode-data workspace package-credential-set crates --origin https://registry.example.com/api/ --auth bearer --revision 9
omgcode --data-dir C:\omgcode-data workspace package-profile-show crates
omgcode --data-dir C:\omgcode-data workspace package-credential-remove crates --origin https://registry.example.com/api/ --revision 10
```

`package-credential-set` takes `--auth bearer` or `--auth basic` and reads the
secret from piped standard input exactly as `provider-credential-set` does (see
[provider credentials](#provider-credentials)): no argument or environment
input, a terminal refused, one trailing line ending removed, and the secret read
before the control store opens. A `basic` secret is `user:password`. A bound
secret is sent only by `packages fetch`, only to that origin, and the output
reports the identifier and backend, never the secret.
`package-credential-remove` and `package-profile-remove` delete the native
items after the journal event. `capabilities` reports
`package_registry_credentials`. The error codes are those of provider
credentials.

### Use a stored credential for chat

ADR-0047 lets `chat` and `session compact` read the LM Studio server token
from the credential bound to a recorded `lm_studio` profile. ADR-0048 makes the
profile supply the endpoint too. Use a profile added with `--kind lm_studio
--auth api_key --endpoint <url>` and a bound credential. The profile name below
is a placeholder:

```text
omgcode --data-dir C:\omgcode-data chat --provider-profile example-lms --journal <journal-path> --model google/gemma-4-e4b --context-tokens 131072 "Reply with READY."
omgcode --data-dir C:\omgcode-data session compact <journal-path> --provider-profile example-lms --model <name> --context-tokens <n> --summary-tokens <n>
```

With the flag, `OMGCODE_LM_TOKEN` is not read, and the endpoint is the one
recorded with the profile. `--endpoint` and `--provider-profile` together are a
usage error (exit status 2). A local profile, a hosted `api_key` profile, and
a signed-in ChatGPT profile can be used. Core refuses an unknown profile, a
profile with no recorded endpoint, a `subscription` profile that is not a
signed-in ChatGPT connection (below), an unbound `api_key` profile, and a
binding from another backend. A `none` profile sends
no token. Any failure ends the command with a `credential` error whose message
is `<cause code>: <text>`; nothing falls back to no token or to another token.
The credential is resolved before the endpoint check and before any session or
journal is created, so the error JSON has no session locator. The causes are
listed in [provider authentication](provider-authentication.md#stored-credential-use-0300).
A profile recorded before 0.31.0 has no endpoint and cannot be selected. A
selected profile with no endpoint fails with `endpoint_not_recorded` before any
native store access or request. Remove the profile, add it again with
`--endpoint`, and store the credential again. The stored token goes only to the
endpoint recorded with its profile. The desktop shell takes the same flag at
launch and then uses the profile's endpoint
([desktop shell](desktop-interface.md#development)).

### Sign in with ChatGPT

ADR-0093 adds a ChatGPT connection: an `openai` profile with `--auth
subscription` and `--endpoint https://api.openai.com/v1`. The profile name
below is a placeholder:

```text
omgcode --data-dir C:\omgcode-data workspace provider-profile-add example-plan --kind openai --auth subscription --endpoint https://api.openai.com/v1 --revision 7
omgcode --data-dir C:\omgcode-data workspace provider-signin example-plan --revision 8
omgcode --data-dir C:\omgcode-data models --provider-profile example-plan
omgcode --data-dir C:\omgcode-data workspace provider-signout example-plan --revision 9
```

`provider-signin` prints OpenAI's authorization address on standard error,
opens it in the system browser, and waits at most five minutes for the
loopback callback; Ctrl-C cancels the wait. It prints the profile, the
account label, the credential identifier, and the new revision, and says that
a sign-in does not show that plan-backed requests will be accepted. A profile
that is not an `openai` subscription profile with that endpoint, or one
already signed in, is refused with a `control` error before the browser step.
`chat --provider-profile` and `session compact --provider-profile` use the
plan through the Responses API for a signed-in profile. `provider-signout`
revokes the refresh token once, records the sign-out, deletes the tokens, and
adds a `warning` when OpenAI did not confirm the revocation. A token slot
that could not be deleted is listed in `orphaned_credential_ids`.
`provider-credential-remove` refuses a subscription profile, and
`provider-profile-remove` refuses one that is signed in. See
[provider authentication](provider-authentication.md#chatgpt-sign-in-adr-0093).
No real sign-in was made with these commands. On 2026-11-24 `chat
--provider-profile` completed a real text turn for a profile signed in from
the desktop (ADR-0096). A non-streamed one-call and a streamed two-call
read and list tool turn then finished (ADR-0097).

### Use a signed-in Claude Code CLI

ADR-0109 adds a `claude_code` connection that drives the operator's own
signed-in `claude` program. Sign it in first, in a terminal, with a folder
kept for OMGCode alone; OMGCode never reads that folder's files. The paths
and names below are placeholders:

```powershell
$env:CLAUDE_CONFIG_DIR = "C:\omgcode-claude"; claude auth login
```

```text
omgcode --data-dir C:\omgcode-data workspace claude-code-add --name example-claude --program C:\Users\example\.local\bin\claude.exe --config-folder C:\omgcode-claude --revision 10
omgcode --data-dir C:\omgcode-data workspace claude-code-grant example-claude --revision 11
omgcode --data-dir C:\omgcode-data chat --workspace C:\dev\project --provider-profile example-claude --model sonnet --context-tokens 200000 --stream "Summarize README.md"
omgcode --data-dir C:\omgcode-data workspace claude-code-revoke example-claude
omgcode --data-dir C:\omgcode-data workspace provider-profile-remove example-claude --revision 16
```

`claude-code-add` records the canonical program and the sign-in folder's
identity; a program that is not a regular file (an `.exe` on Windows) and a
folder that holds or overlaps application storage, the development root, or
a workspace are refused. `claude-code-grant` is Windows only and grants the
connection's own AppContainer the four folders that
[execution](execution.md#claude-code-connection-process) lists, including
the folder of the `omgcode` executable that runs it. Run `chat` and `session
compact` from that same executable, because it is the MCP relay. On Linux,
run them inside `systemd-run --user --scope -p Delegate=yes`, as for `run`.
`--model` takes a Claude Code model name or alias, and `--reasoning-effort`
takes `low` to `max`. A turn that the CLI reports as not signed in fails with
`claude_code_not_signed_in`. `models` and the desktop's `--provider-profile`
launch argument refuse the profile with `claude_code_cli_only`, and core's
selectable check keeps it from being the active selection.

Since ADR-0111 the desktop shell can use the connection too. In the
`settings` window's **Connections** page, choose **Claude Code** in the add
dropdown and press **Add connection**. Rust finds `claude` on your `PATH`
or in the native installer's `~/.local/bin` (it asks for the program only
when neither has it, and never takes one inside a workspace, the
development root, or application storage), creates the connection's own sign-in folder under
`omgcode-claude-code` in your local data folder, and asks you once to
confirm. On Windows the same Add grants the four folders, with the
`omgcode` executable beside `omgcode-desktop` as the relay, so keep both
executables in one folder, as the testing archives do; a grant made by an
`omgcode` in another folder does not cover the desktop's turns. It then
opens Claude's own sign-in in a new console window: finish it in the
browser, and the window closes when `claude` exits. On Linux run the
command the confirmation shows. To sign in once more, revoke the folders
on Windows, then remove the connection and add it again; on Linux, where
nothing is granted, run the new confirmation's command. Then choose the
connection for a session in the `main` window's model box and confirm. It
is never the default connection. A connection removed and added again under
the same name is another profile, so each session that chose the first one
must choose and confirm it again. On Linux a desktop turn needs the desktop
application in a delegated cgroup v2, as the CLI does. The packaged desktop
entry starts it with
`systemd-run --user --scope --quiet -p Delegate=yes -- omgcode-desktop`;
start a development build the same way. The command line has no argument to
expand, so it needs no `--expand-environment=no` and also runs on systemd
before 254. The desktop prepares the cgroup before it starts any child, so
its WebKit processes do not block the controllers (ADR-0153); it prints
`runs with tree limits are unavailable` and the reason to stderr when it
cannot. That launch and a Linux desktop turn have not been tested. When a revocation
or removal reports that a turn was not observed to end with its whole
process tree, check that tree before anything else: no `claude` process of
the connection, none of its MCP relays, and none of their descendants may
remain. Only then run `workspace claude-code-acknowledge <profile id>` with
the identifier the error names; if you cannot confirm that the tree ended,
keep the record, which also keeps the sign-in folder reserved. The command
removes the record only and records nothing about your check. A revocation
that stopped on such a record is retried only after that acknowledgement.
On Windows a moved sign-in folder must be
moved back before `claude-code-revoke` can revoke its grant. See
[provider authentication](provider-authentication.md#claude-code-connection-adr-0109).
No signed-in turn of the real `claude` has run inside the AppContainer.

## Trusted runs

Enable `execute`, declare a toolchain profile, and run a program. On Windows,
grant the workspace read-write first, and grant read-execute on any toolchain
root that application packages cannot already read. These examples continue
the revisions above.

```text
omgcode --data-dir C:\omgcode-data workspace permissions WORKSPACE_ID --revision 6 --execute true
omgcode --data-dir C:\omgcode-data workspace container-grant WORKSPACE_ID C:\Users\me\.rustup\toolchains\1.99.1-x86_64-pc-windows-msvc --access read-execute --revision 7
omgcode --data-dir C:\omgcode-data workspace profile-add rust --root C:\Users\me\.rustup\toolchains\1.99.1-x86_64-pc-windows-msvc --path C:\Users\me\.rustup\toolchains\1.99.1-x86_64-pc-windows-msvc\bin --root C:\Windows\System32 --path C:\Windows\System32 --revision 8
omgcode --data-dir C:\omgcode-data run WORKSPACE_ID --profile rust -- cargo build --offline
omgcode --data-dir C:\omgcode-data runs audit --limit 20
omgcode --data-dir C:\omgcode-data runs acknowledge RUN_UUID
omgcode --data-dir C:\omgcode-data runs archive --archive-dir C:\omgcode-archive
```

A Windows profile that links with MSVC also needs the MSVC tools and Windows
Kits directories as roots, the MSVC `bin\Hostx64\x64` directory on `PATH`, and
the `INCLUDE`, `LIB`, and `VCINSTALLDIR` values a developer prompt would set.
On Linux a typical profile is `--root /usr --path /usr/bin` plus the
toolchain's own root. The run receives only the profile's `PATH` and
variables, plus runner-owned home and temporary locations. Output is printed,
never stored. `--host-services` also needs `--host-services true` on the
workspace and works only on Linux. `--max-memory-mib`, `--max-processes`,
`--max-cpu-secs`, and `--max-disk-mib` set the
[tree limits](execution.md#tree-limits); the defaults are 8192 MiB, 1024, 7200
seconds, and 8192 MiB of net disk growth. The disk limit is sampled, not a
filesystem quota. The [execution guide](execution.md#trusted-runs)
owns the checks, the journal, and the known limits, including those for Node
on Windows.

On Linux, start `run` in a delegated cgroup of its own, or it is refused:

```text
systemd-run --user --scope --expand-environment=no -p Delegate=yes -- omgcode --data-dir ~/omgcode-data run <workspace-id> --profile system -- cargo test
```

`--expand-environment=no` keeps `$` in the arguments literal; systemd 258 and
later expand it in scopes by default
([delegated cgroup](execution.md#linux-delegated-cgroup)).

The scope must hold only that command, so do not start a shell inside it and
run several commands there.

When a root is configured, new sessions use stable IDs from the persisted
workspace registration. Invalid settings or outside-root selections fail.
Existing text-only journals remain readable without inferred access grants.
With no configured root, the earlier text-only behavior remains available and
sets no implicit root. Registrations store settings and audit history; they do
not create project folders or grant access. A broader project registry remains
future work. The desktop shell's session tree groups sessions by the workspace
path each journal recorded; it is not a project registry.

## Workspace files

Scoped file commands (`read`, `list`, `create`, `mkdir`, `diff`, `apply`, and
`restore`) require
existing workspace settings, a configured development root, a registered
workspace ID, and an explicit session UUID. They do not initialize settings,
infer a root, or treat a journal's workspace metadata as a grant. `read`, `list`,
and `diff` require the read preference. `create` and `mkdir` require the write
preference. `apply` and `restore` require both preferences and a supported
native mount. Execute remains disabled. The `audit`, `acknowledge`,
`checkpoints`, `acknowledge-checkpoint`, `delete-checkpoint`, and
`compact-checkpoints` commands require existing workspace settings.
`forget-checkpoint-store` also requires the workspace to be registered.
They do not require a configured root, workspace registration, or session
selection. Chat advertises the read/list tools when the session's workspace
enables `model_tools`, the edit, multi-edit, create, rename, delete, and
directory-creation tools when `read` and `write` are also enabled, the command
tool when `execute`, `read`, and `write` are also enabled and a toolchain
profile is recorded for the running platform, `web_fetch` when the
`web_fetch` preference is also `prompt` or `allow`, and `workspace_git_read`
when `read` permits it and a worker program is available
([ADR-0133](adr/0133-read-git-history-for-the-model-in-a-confined-worker.md)).
It also advertises `workspace_git_write` when the `git` preference permits it,
`read` and `write` also permit it, and the same worker program is available
([ADR-0134](adr/0134-write-git-changes-for-the-model-behind-a-git-preference.md)).
Twelve tools are the most it can offer. Without `model_tools`, none
of them is advertised; see
[model tools](workspace-permissions.md#model-readlist-and-command-tools).

Capability JSON separates implementation from availability. On Linux and
Windows, `workspace_file_broker_implemented` is `true`, while
`workspace_file_broker` and `exclusive_file_creation` are `null` (unknown). On
other platforms, all three values are `false`. The CLI does not probe the ambient
filesystem for capability reporting. A command checks settings, scope, policy,
and native requirements when it runs. These values do not promise that an
operation can proceed. `edit_previews` is `true` on Linux and Windows for the
trusted CLI preview. `existing_file_replacement` is `true` on Linux and Windows to indicate
implementation, and `false` elsewhere. The CLI does not probe the mount, metadata,
or permissions for that flag. `checkpoint_restore` and `checkpoint_deletion`
follow the same rule for `file restore` and `file delete-checkpoint`.
`model_read_list_tools` is `true` on Linux and Windows, and `tool_policy` is
`read_list_when_workspace_model_tools_enabled_edit_multi_edit_create_rename_delete_and_command_require_approval`
there. `model_write_tools` and `model_command_tool` are `approval_required`.
None of them reports whether any workspace enables the preference.
`workspace_file_tools`, which covers general model file tools beyond the edit,
multi-edit, create, rename, delete, and directory-creation tools, remains
`false`.

```text
omgcode --data-dir C:\omgcode-data file read WORKSPACE_ID --session SESSION_UUID src\main.rs --max-bytes 65536
omgcode --data-dir C:\omgcode-data file list WORKSPACE_ID --session SESSION_UUID src --limit 100
omgcode --data-dir C:\omgcode-data file create WORKSPACE_ID --session SESSION_UUID notes.txt --content "Review this file"
omgcode --data-dir C:\omgcode-data file mkdir WORKSPACE_ID --session SESSION_UUID notes
omgcode --data-dir C:\omgcode-data file diff WORKSPACE_ID --session SESSION_UUID src\main.rs --content-file C:\drafts\main.rs
omgcode --data-dir C:\omgcode-data file audit --limit 20
omgcode --data-dir C:\omgcode-data file acknowledge OPERATION_UUID
omgcode --data-dir C:\omgcode-data file rotate --archive-dir C:\private-audit-exports
omgcode --data-dir C:\omgcode-data file audit --archive ARCHIVE_PATH --limit 20
```

Omit the list path to list the selected workspace root. The empty path is not
valid for read, create, mkdir, or diff. Reads return bounded bytes as untrusted
data. Creation refuses every existing entry. `file diff` reads the current file
through the broker, reads the complete proposed content from the trusted
operator-selected local file, and returns a bounded single-hunk diff with exact
digests and sizes. The proposed source is opened read-only without following a
final link; Windows reparse, device, and non-regular handles are rejected. It
accepts only UTF-8 content, limits each side to 1 MiB and, when a diff is
needed, 65,536 lines, and limits the rendered diff to 64 KiB. It never writes to the workspace, creates no
checkpoint, and is not a replacement operation. The preview is a snapshot of the
bytes read; a later replacement must recheck the content identity. File-operation intents and outcomes use
a separate private `file-operations-v1.jsonl`; the `control-v1` settings journal
and session journal schema remain unchanged. The file journal stores operation
metadata, not file contents. If a create result is uncertain, inspect the path
and audit record, then acknowledge the operation. Acknowledgement records
inspection only. It does not retry, repair, or delete the entry. See the
[workspace file-access contract](file-access.md) for bounds and native failures.

The archive directory must already exist, be private, be on the same filesystem,
and be outside both the development root and application-data directory.
`file rotate` and archived audit inspection need existing settings, but no
workspace/session selection. Rotation refuses unresolved operations and returns
a lossless path, SHA-256, and event count. It preserves the original bytes and
does not delete or replay archives. The next file operation starts a fresh log.
A `file_rotation_uncertain` error requires inspection of the active path and the
reported candidate before retry. Export retention is managed by the operator.
See [archive and recovery details](file-access.md#explicit-operation-journal-archive).

## Core turn/tool lifecycle

`omgcode_core::turn` provides a session-owned runtime for one bounded
model/tool turn. `chat` runs it when the session's workspace enables
`model_tools`. A caller supplies a model implementation, an open schema-version-2 session, the
trusted application-data directory, and the workspace ID. The runtime:

- parses strict OpenAI-style function calls for `workspace_read_file`,
  `workspace_list_directory`, `workspace_edit_file`,
  `workspace_multi_edit_file`, `workspace_create_file`,
  `workspace_rename_file`, `workspace_delete_file`,
  `workspace_create_directory`, `workspace_run_command`, `web_fetch`, and
  `workspace_git_read`, and `workspace_git_write`;
- answers a call that has the supported shape and a usable, unique call
  identifier but names an unknown tool, carries arguments over the tool's
  limit, malformed or unknown-field arguments, or an absolute or parent path,
  with a recoverable `unsupported_tool`, `arguments_too_large`,
  `invalid_arguments`, or `invalid_path` result and continues the turn
  ([ADR-0099](adr/0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md));
  a response element with no supported shape or no usable identifier, and a
  duplicate call identifier, still end the turn before any dispatch;
- opens the control store for each broker call, obtains a fresh session binding,
  and releases the settings lock before the next model request;
- reserves assembled-prompt capacity and enforces the selected per-message limit
  before recording any tool intent, result, or message;
- enforces a configurable per-turn limit of 1 to 1000 tool calls, defaulting
  to 500 (ADR-0150; 1000 in ADR-0129, and 1 to 256 and 128 before). It budgets a model request per
  allowed call plus the final reply. The 256 KiB limit on aggregate tool text per
  turn did not rise with it, so a turn whose results carry much text ends on that
  limit before its call limit (ADR-0129). Because the runtime keeps room for one
  full 16 KiB result before each call and each result carries a short source
  label, that is about 16 reads of 15 KiB each, or about 30 at the 8 KiB default.
  Other maxima include eight calls per response, 16 KiB per source-labelled tool
  message, and 256 KiB of aggregate tool text. The core deadline defaults to
  30 seconds. Chat defaults to 1800 seconds and accepts 1 to 3600 seconds.
- records `tool.requested`, `tool.completed`, and schema-version-2 tool messages,
  and records the exact tool schema version and names in the request manifest;
- treats every tool result as source-labelled untrusted user-level content and
  never promotes it to the system role;
- denies every call with `model_tools_disabled` unless the workspace's live
  `model_tools` preference is still enabled;
- sends saved tool results from earlier turns again only while the live
  `model_tools` and `read` preferences both allow it, and otherwise replaces
  each with a fixed withheld notice;
- offers `workspace_edit_file`, `workspace_multi_edit_file`,
  `workspace_create_file`, `workspace_rename_file`, `workspace_delete_file`,
  and `workspace_create_directory` only under live `model_tools`, `read`, and
  `write`, and `workspace_run_command` only when `execute` is also enabled and
  at least one toolchain profile is recorded for the running platform, with
  those profile names listed in its `profile` parameter (ADR-0100);
  every edit, multi-edit, creation, rename, deletion, or command first needs a
  trusted single-use approval while its preference is `prompt`, and runs
  without one under `allow`;
- offers `web_fetch` under live `model_tools` and a `web_fetch` preference
  other than `deny`, whatever `read`, `write`, and `execute` say (ADR-0098);
- lets the read, list, and six file-write tools address a folder granted to
  the workspace through an optional `folder` argument
  ([ADR-0118](adr/0118-grant-a-workspace-access-to-folders-outside-it.md)). The
  argument is a string of 1 to 32 ASCII letters, digits, `-`, `_`, or `.`,
  starting with a letter or digit, and any other value is an
  `invalid_arguments` result; the command and web-fetch tools do not accept
  it. The `folder` property is added to a tool's definition, with the names
  that carry what the tool needs as its allowed values and a one-sentence
  description, only when the settings snapshot that selects the tools holds at
  least one such folder: `read` for the read and list tools, `read` and
  `write` together for the write tools, because each write tool performs a
  live read first, as the workspace's `write` already requires `read`. A
  workspace with no granted folder sends every definition byte for byte as
  before. Sixteen folders with names of 32 characters add 6,002 bytes to the
  eight tools' definitions; the desktop's 14 KiB tool-schema allowance (13,623
  bytes for the largest set of thirteen tools without folders, ADR-0169) and its
  test cover the definitions without folders only;
- resolves the name again against the live settings at every dispatch and
  never trusts the advertised list. A name the workspace does not hold is a
  recoverable `folder_not_granted` result, and a folder without the needed
  tick is a recoverable `folder_access_denied` result. Neither falls back to
  the workspace, both name the folder in the result, and each is recorded as
  refused in the model action journal while the turn continues. Otherwise the
  call runs in the folder's scope: the broker target, the approval digest, and
  the checkpoint store take the folder's identifier, while the session binding,
  the approval record, and the action record keep the owning workspace's. The
  workspace's `deny`, `prompt`, or `allow` for the operation still decides
  whether the call asks, runs, or is refused. A successful or failed result
  carries `"folder": "<name>"` when the call named one and is otherwise
  unchanged;
- reports the final reply's provider `finish_reason`.

The runtime has no MCP tool, and its only network
tool is `web_fetch`,
which sends one HTTPS `GET` from the OMGCode process and writes nothing
(ADR-0098). Its only writes are the exact
edit and multi-edit through checkpointed apply, the creation of one new file
through the exclusive create, the rename through the no-replace rename, the
deletion through the checkpointed removal, and the creation of one directory
whose parent exists, and the Git writes of `workspace_git_write` (stage,
unstage, commit, and create or delete a branch), which change only the
repository's Git folders (ADR-0134). Its only process execution is the command
through the trusted runner and the confined `omgcode git-worker` that serves
`workspace_git_read`, a read of repository history that writes nothing
(ADR-0133), and `workspace_git_write` (ADR-0134). Each needs an approval under
`prompt` and runs without one under `allow`. Every call, executed or refused, is recorded in the model action
journal. `omgcode actions list` shows the newest records, with `--limit`
(1 to 1000, default 100), `--session`, and `--after-web-content` to select
calls made after the session's first fetched web content.
`LocalToolModel` adapts the LM Studio client to its model interface. The adapter
sends the tool definitions in the OpenAI-compatible `tools` field, parses the
response with the strict duplicate-key-rejecting parser, and returns each call
unvalidated for the runtime to check. Other provider adapters must do the same
and keep the subscription/API profile split. See the
[session contract](session-storage.md) for the event sequence and the
[file-access contract](file-access.md) for broker checks.

## Local chat

Start LM Studio separately and load the model you intend to use. Check the
loaded model's context capacity in LM Studio. A model's advertised maximum can
differ from its loaded capacity. The following example uses the user's loaded
google/gemma-4-e4b profile with a verified capacity of 131,072 tokens:

```text
cargo run --locked -p omgcode-cli -- chat --workspace . --model google/gemma-4-e4b --context-tokens 131072 --max-output-tokens 512 "Reply with READY."
```

The default endpoint is http://127.0.0.1:1234/v1. Override it with --endpoint
only for an explicitly selected local service. A selected `--provider-profile`
supplies its own recorded endpoint, and giving `--endpoint` as well is a usage
error. This prototype accepts HTTP,
literal loopback IP addresses, an explicit nonzero port, and the /v1 path.
Hostnames, remote addresses, redirects, and proxy discovery are disabled. A
loopback connection does not establish how the selected server handles data
upstream. Verify the server's own configuration before sending sensitive text.

The CLI sends the compiled base prompt, optional --instructions user-level
preferences, the saved user/assistant history, and the current message. When the
session's workspace does not enable `model_tools`, it sends no tool
definitions and rejects structured tool calls. Saved tool results from earlier
turns are not sent: each is replaced by a fixed withheld notice, and the journal
keeps the original. The output reports `model_tools.mode` as `disabled` with a
reason and a `withheld_tool_results` count. Text which resembles a command
remains text.

When the workspace enables `model_tools`, chat offers `workspace_read_file` and
`workspace_list_directory`. When `read` and `write` also allow it, it offers
`workspace_edit_file`, `workspace_multi_edit_file`,
`workspace_create_file`, `workspace_rename_file`, `workspace_delete_file`, and
`workspace_create_directory`.
`workspace_read_file` takes `path`, an optional `max_bytes` (1 to 15 KiB,
default 8 KiB) for the text one call returns, and an optional `offset`, a byte
position from 0 to 1 MiB (ADR-0114). The runtime reads the whole file through
the broker, which refuses one over 1 MiB, and returns the longest slice that
starts at `offset`, holds at most `max_bytes` (except that a first character
wider than it is returned whole), ends on a character boundary,
and fits one tool message once encoded as JSON, so text that JSON escapes
heavily comes back in more, shorter slices instead of failing. A read of a
whole file from its start returns `tool`, `path`, and `text` as before. Any
other read adds `offset`, `bytes`, `total_bytes`, `truncated`, `next_offset`
while text remains, and the file's `sha256`; to continue, the model passes
`next_offset` as `offset`. An `offset` inside a multi-byte character is
`offset_not_boundary`, and one past the end is `offset_out_of_range`; neither
is moved to a boundary. Each slice is a separate call that reads the file again,
so the runtime does not detect a change between slices; a changed `sha256`
shows it to the model. When not even one character fits the selected tool
message limit the result is `output_too_large`.
When `execute`, `read`, and `write`
also allow it and a toolchain profile is recorded for the running platform, it
offers `workspace_run_command` (a result over the message limit is shortened,
with `stdout_truncated` or `stderr_truncated` set, and never replaced once the
command ran), whose `profile` parameter
lists those profiles; a call naming another profile gets `profile_not_recorded`
before any approval is requested (ADR-0100). The write tools and the command
tool need an approval under `prompt` and none under `allow`. When the
workspace's `web_fetch` preference is `prompt` or `allow`, it offers
`web_fetch` (ADR-0098). Set
`--max-tool-calls <1–1000>` to override the default of 500 for this turn. A batch
that would exceed the cap is refused before any of its calls run. The `tool_limit`
error reports the configured cap, calls used, and calls requested. Start a new
turn or raise the limit to continue. Each read/list call is
rechecked against live settings and stays inside the workspace. Results return
to the model as source-labelled user messages; on the ChatGPT plan route, a
result in the live turn goes as a call and output item pair instead (ADR-0097). The configured LM Studio token is removed from
each result before it is recorded or sent. A tool call that contains the token
is refused with a `provider` error before it is recorded, because editing its
arguments could change the requested path. Add
`--auto-compact --compact-threshold <tokens>` to compact older active context
before a turn. `session compact <journal> --endpoint <url> --model <name>
--context-tokens <n> --summary-tokens <n>` (or `--provider-profile <name>` in
place of `--endpoint`) performs the same manual action.
Compaction records a schema-v3 `context.compacted` event, keeps the original
messages, and injects a labelled untrusted summary; it never grants authority.
Chat reports a conservative context meter. Saved tool results are sent again,
to a turn or to the summarizer, only while the live `model_tools` and `read`
preferences both allow it; a summary built from them follows the same rule. Chat
prompts for no approval: a command or edit call first records a pending
approval and returns `approval_required`; the operator decides it between
turns, and a later identical call consumes it. A command then calls the trusted
runner; an edit calls the checkpointed apply, as the
[model edit workflow](#model-edit-workflow) shows.
The output reports `model_tools.mode` as `enabled`, with the workspace ID,
rounds, call count, tool bytes, and withheld count. `reply.finish_reason` is `length` when the token
limit cut the final reply short; the turn is still recorded as complete. A call
that is denied by a preference ends the turn with a `permission` error, which
the session journal records as `tool_denied`. A response with no supported
call shape, or a duplicate call identifier, ends it with a `tool_call` error,
recorded as `invalid_tool_call`. A spent turn budget ends it with
`tool_limit`, recorded under the same code. A call rejected for its tool name,
argument size, arguments, or path does not end the turn (ADR-0099).

```text
omgcode --data-dir C:\omgcode-data chat --journal <journal-path> --model google/gemma-4-e4b --context-tokens 131072 "Summarise README.md."
```

Output is JSON so untrusted control characters are escaped rather than written
as terminal instructions. The CLI's own JSON writer escapes every control
character (C0, DEL, and C1 such as U+009B) and every invisible or
bidirectional formatting character (such as U+200B and U+202E) as a `\uXXXX`
escape, so the output stays valid JSON that parses back to the original text.

`chat --stream` sends streamed model requests and writes the provisional reply
text to standard error as it arrives, one line per model request that produced
text. The text is escaped like the JSON output, so model output cannot send
control sequences to the terminal. Standard output still carries the one JSON
result. The streamed text is provisional: a later failure fails the turn and the
journal records only the validated reply. A failed write to standard error stops
further writes and does not fail the turn. `session compact` has no `--stream`
flag, and compaction requests are never streamed. See
[streamed replies](provider-authentication.md#streamed-replies-0320).

Since 0.34.0 an interrupt cancels `chat` and `session compact` (ADR-0051). Once
the journal is open, Ctrl-C or Ctrl-Break on Windows and `SIGINT` or `SIGTERM`
on Linux set the command's cancel token instead of ending the process. The
model or summarizer request in flight stops within about 25 ms, streamed or
not. The command then fails with the code `cancelled`: a chat turn that had
started is recorded as cancelled with no final assistant reply and no open turn,
and a cancelled compaction leaves the journal unchanged. A read, list, or edit
tool call already running finishes first. Before the journal is open, an
interrupt ends the process as before. A handler that cannot be installed fails
the command with the code `interrupt` before any model request.

```text
omgcode --data-dir C:\omgcode-data chat --stream --journal <journal-path> --model google/gemma-4-e4b --context-tokens 131072 "Summarise README.md."
```

Since 0.67.0 `chat --reasoning-effort <none|minimal|low|medium|high|xhigh|max>`
sends that reasoning effort with every chat request of the turn (compaction
summary requests send none) and records it in the turn's request manifest
(ADR-0102). Without the flag nothing is sent and
the provider's default applies. A connection whose provider documents no
effort field refuses the flag with the code `provider` before any request,
and a version 1 or 2 session refuses it with `session`. A Chat Completions
server that refuses the value and names `reasoning_effort` in its error
fails the turn with the code `effort_refused` (ADR-0108); LM Studio does
this for `max`. See [reasoning effort](provider-authentication.md).

Each text-only invocation sends one request, which is not streamed unless
`--stream` is given. A tool-enabled turn sends at most one request more than
its tool-call budget. When `--auto-compact`
compacts before the turn, the summarizer requests come first, with at most 24
requests per round (16 before ADR-0129) and at most four combination rounds after the first.
`session compact` sends only summarizer
requests under the same bound. There is a five-second connect timeout and a
chat completion timeout per request, 1800 seconds by default, which
`chat --request-timeout-seconds <1–3600>` changes (ADR-0150; it was a fixed
thirty seconds). `session compact` keeps its existing deadlines: thirty seconds
(120 on the ChatGPT plan route, 600 on Claude Code). There is no automatic retry or provider fallback. Set
`chat --turn-timeout-seconds <1–3600>` to change the tool-enabled turn's
cooperative deadline from its 1800-second default. The runtime checks it
between operations and excludes desktop approval waits. A slow first inference
can time out. Its remote outcome can be unknown, and a retry is a new explicit
user action.

Optional server authentication can be supplied to the trusted CLI process with
OMGCODE_LM_TOKEN. The CLI retains the token in memory only and sends it as a
sensitive Authorization header. It does not save it or pass it to a child task.
Environment-based input is a temporary prototype interface, not protected
credential storage or a claim of memory erasure. Protected storage for API
keys exists (see [provider credentials](#provider-credentials)). With
`--provider-profile <name>` the adapter reads the token from a stored
credential, and the endpoint from the same profile, and never reads the
variable; the provider clients still
hold an unzeroed header copy. Hosted providers are reached only through
recorded profiles (ADR-0092), and ChatGPT sign-in is the only account login
(ADR-0093); no hosted provider's request shapes were verified with a real key.
Use the no-token profile only for an explicitly selected service configured for
it.

### Model edit workflow

`workspace_edit_file` takes a workspace-relative `path`, a non-empty
`old_text` that must occur exactly once, and a `new_text`, all within the 32 KiB
argument limit of the three file-text tools (ADR-0099). It edits only an existing UTF-8 regular file of at most 1 MiB,
before and after the edit. A missing, repeated, or unchanged `old_text`
returns the recoverable `edit_no_match`, `edit_ambiguous`, or `edit_unchanged`
result. The tool description asks the model to read the file if the current text
is unknown or an edit returns `edit_no_match`. Each edit call reads the live file
through the audited broker. Its approval digest covers the session, workspace,
normalized path, and the size and SHA-256 of the current and proposed bytes,
so a file that changed after the request
needs a new approval ([ADR-0043](adr/0043-gate-the-model-file-edit-tool-with-approvals-and-checkpointed-apply.md)).

```text
omgcode --data-dir C:\omgcode-data chat --journal <journal-path> --model google/gemma-4-e4b --context-tokens 131072 "Rename the helper in src\lib.rs."
omgcode --data-dir C:\omgcode-data session inspect <journal-path>
omgcode --data-dir C:\omgcode-data approvals list
omgcode --data-dir C:\omgcode-data approvals approve APPROVAL_UUID --writers-stopped
omgcode --data-dir C:\omgcode-data chat --journal <journal-path> --model google/gemma-4-e4b --context-tokens 131072 "The edit is approved; retry it."
```

1. The first chat turn returns the tool result `approval_required` with an
   approval ID. Nothing is written.
2. `session inspect` lists the recorded `tool_requests`. Review the exact
   `old_text` and `new_text` in the `workspace_edit_file` request's arguments.
   The approval summary shows only the path, sizes, and short digests, never
   file text.
3. Stop every other writer to the file, then approve with `--writers-stopped`.
   Without the flag, approval of a `file_write` request is refused; the flag is
   refused for other operations. Use `approvals deny <id>` to refuse the edit.
4. In a later turn, the model repeats the identical call. It consumes the
   approval and applies the edit through a checkpoint. The result reports the
   path, new size, SHA-256, and checkpoint operation ID, never file contents.

The approval is consumed before the apply, so a failed apply spends it. A
conflict, pending or busy checkpoint store, or unsupported filesystem returns a
recoverable result with its checkpoint code. The apply cannot detect a
concurrent writer; the acknowledgement records the operating assumption only.
Restore and checkpoint management stay trusted `file` commands.

`workspace_multi_edit_file` takes a `path` and one to 16 `edits`, each with a
non-empty `old_text` and a `new_text`, all within the 32 KiB argument limit.
Every `old_text` must occur exactly once in the original file, so no
replacement can see another's output. The matches must not overlap
(`edit_overlap`); touching matches are allowed. A missing or repeated
`old_text` returns `edit_no_match` or `edit_ambiguous` with the 1-based edit
index in the message, and a call whose result equals the file returns
`edit_unchanged`. The tool tells the model to read the file when any `old_text`
is unknown or the call returns `edit_no_match`. The approval digest uses its
own domain tag, so an approval for a `workspace_edit_file` call never applies
a multi-edit. Review shows each
`Old text N` and `New text N`. One approval covers one checkpointed apply, and
there is no atomicity across files.

`workspace_create_file` takes a `path` and `content` (possibly empty) within the
same 32 KiB argument limit, which also bounds the new file to a little under
32 KiB. A larger file is written as a create followed by edits; a call over the
limit returns `arguments_too_large` with the limit and the received size. Before recording an approval
it reads the path through the audited broker and lists its parent: an existing
file returns `file_exists`, and a missing parent returns `parent_not_found`,
and neither records an approval. After approval, the approval is consumed and the
broker's exclusive create runs. If another writer created the file in the
meantime, the create returns `file_exists`, replaces nothing, and the approval
is spent. An uncertain creation outcome is a terminal failure that leaves the
file-operation journal's pending record for the trusted acknowledgement. Creation
is not checkpointed: there is no prior content to keep. The result reports the
path, size, SHA-256, and operation ID, never the content.

`workspace_rename_file` takes `from` and `to`, which must differ. Before
recording an approval it reads `from` through the audited broker (at most
1 MiB, any bytes), requires `to` to be absent, and lists its parent: a missing
source returns `not_found`, a missing parent returns `parent_not_found`, an
existing destination returns `file_exists`, a source over 1 MiB returns
`edit_too_large`, and identical names return `invalid_request`; none records an
approval. After approval, the
broker pins the source, rechecks its size and SHA-256, and renames it without
ever replacing an entry. A destination that another writer created in the
meantime returns `file_exists` and the approval is spent. An uncertain outcome
is a terminal failure that leaves the file-operation journal's pending record
for the trusted acknowledgement. Renaming is not checkpointed: renaming back
reverses it. The result reports the old and new names, size, SHA-256, and
operation ID.

`workspace_delete_file` takes a `path`. Before recording an approval it reads
the file as above, so a missing file returns `not_found` and one over 1 MiB
returns `edit_too_large`. After approval, the checkpointed removal checkpoints
the bytes, rechecks the file, and removes it. The result reports the path,
size, SHA-256, and the checkpoint's operation ID, which the trusted
`file restore --removed` takes to recreate the file. A file that changes after
approval conflicts and records no removal. An uncertain outcome leaves the
checkpoint operation unresolved until the trusted acknowledgement. Neither tool
detects a concurrent writer, and neither is power-loss qualified.

`workspace_create_directory` takes a `path`. Before recording an approval it
reads the path and lists its parent: an existing entry returns `file_exists`
and a missing parent returns `parent_not_found`, and neither records an
approval. Under `prompt` the call then needs an approval; under `allow` it
runs without one. The broker creates exactly that one directory; it creates no
missing parent and replaces nothing, so nested directories need one call per
level. Creation is not checkpointed, and no dedicated model tool removes a
directory; a command can, when its approved profile exposes a program that
does (ADR-0079).

## Saved sessions

By default, journals use the platform's per-user local application data
directory. A trusted operator can override this with --data-dir. Keep that
directory outside project folders, under an account-protected location. Do not
paste credentials into messages or preferences: these inputs are saved as text.

```text
omgcode session new --workspace . --title "Prototype test"
omgcode session inspect <journal-path>
omgcode chat --journal <journal-path> --model google/gemma-4-e4b --context-tokens 131072 "Continue the conversation."
omgcode session archive <journal-path>
omgcode session restore <journal-path>
```

Use the full journal path returned in the JSON output. The commands above use an
installed executable; during development, prefix each with cargo run --locked
-p omgcode-cli -- instead of omgcode. --instructions applies to the
current invocation and is recorded in its manifest. Resume does not silently
reuse earlier custom instructions or model settings. Supply them again when
needed. The current compiled base always replaces historical base snapshots.

Results also include a lossless journal_native object. The journal string is
null when the path cannot be represented as Unicode; journal_display is always
display text. Supply the serialized native object with --journal-native instead
of a positional path for session commands, or instead of --journal for chat.
Only the originating OS's encoding is accepted. Post-open chat failures include
the same locator under error.session, so a failed first request can be inspected
without searching for its journal or creating another session.

Archive and restore keep the same filename and session ID. They start no work.
Archiving an active turn fails. If the CLI stopped during a turn, inspect the
journal, then explicitly mark that turn failed before resuming or archiving:

```text
omgcode session interrupt <journal-path>
```

Interrupt acquires the exclusive journal lock. It cannot interrupt another
running writer. It records operator_interrupted for an abandoned turn, without
retrying a request or claiming remote rollback. Invalid or truncated journals
are rejected without modification. Automated repair and a recovery interface
remain planned. The desktop shell reads journals without the writer lock and
can archive, restore, and interrupt a session; see the
[desktop interface guide](desktop-interface.md). See the complete
[session contract](session-storage.md).

## Implemented limits

| Resource | Prototype limit |
| --- | --- |
| Custom instructions | 16 KiB of UTF-8 text |
| Each user message | 16 KiB of UTF-8 text |
| Each recorded assistant message | 16 KiB of UTF-8 text; a longer reply is recorded as consecutive messages |
| Assistant reply, all parts | 2 MiB (128 messages, at most 129 for three-byte characters), and room in the journal for every part; a longer reply fails the turn with `response_too_large`, and one that does not fit the journal with a limit error, and none of it is recorded (ADR-0131) |
| History in one request | 2,384 messages (ADR-0129) |
| Assembled text / encoded request | 4 MiB each, checked separately (ADR-0099); the configured context budget normally binds first |
| Encoded provider response | 1 MiB |
| Streamed provider response (Chat Completions and Responses) | 8 MiB |
| Encoded journal event, including LF | 80 KiB |
| Journal | 8 MiB and 10,000 events |
| Tool call arguments, create, edit, and multi-edit tools | 32 KiB |
| Tool call arguments, every other tool | 4 KiB |
| Tool call arguments in a session event | 32 KiB |
| Model edit and multi-edit file size, before and after | 1 MiB |
| Model rename and delete source size | 1 MiB |
| Model multi-edit replacements per call | 16 |
| Read file size | 1 MiB, the broker's bound; a longer file is refused (ADR-0114) |
| Read text per call | 15 KiB at most, 8 KiB default, and never more than fits one 16 KiB tool message once encoded; a longer file is read in slices with `offset` |
| Edit preview content | 1 MiB per side |
| Edit preview lines | 65,536 per side when changed |
| Edit preview diff | 64 KiB |
| Source-labelled tool message | 16 KiB |
| Model requests per tool-enabled turn, including the final reply | 501 default, 1,001 maximum |
| Tool calls per response / per turn | 8 / 500 default, configurable from 1 to 1000 (ADR-0150) |
| Aggregate tool text per turn | 256 KiB |
| Cooperative turn deadline | 30 seconds in the core by default. Chat defaults to 1800 seconds and accepts 1 to 3600 seconds. |
| Raw tool calls accepted from one response | 64 before runtime validation |

These are ordinary quotas. Active turns reserve one terminal event and 1 KiB
for it. CLI requests preflight their encoded manifest and user event, and reserve
space for a maximum-size assistant event before recording the turn marker. A
deterministic reply-size failure closes the turn; an uncertain write/sync failure
stops the writer instead. For older journals already full with an active turn,
one terminal recovery event of at most 1 KiB may exceed the ordinary quotas.
Readers accept only that bounded exception. Full journals remain inspectable;
further ordinary events require a new session. No history is removed to make room.

The context guard estimates input from UTF-8 bytes plus fixed message overhead,
then reserves the configured output tokens and headroom. This is a conservative
heuristic, not a tokenizer or a guarantee for every chat template. The operator
must supply a validated loaded-model capacity. Without `--auto-compact` or
`session compact`, no history is dropped or selected: a request over a limit
fails before inference.
Provider-reported usage and finish reason appear in the reply JSON. Durable
usage events and large-output artifacts remain planned. Streamed chunks are
not stored.

## Code boundaries

| Crate | Responsibility |
| --- | --- |
| omgcode-core | Compiled prompt, bounded model adapter, session/control/file-operation/run journals, lock-free journal inspection and discovery, the derived SQLite session index, approval review, workspace policy and toolchain profiles, discovery of installed toolchains for profile proposals (`toolchain_discovery`, ADR-0103), broker orchestration, trusted runs, bounded turn/tool lifecycle, and non-destructive edit previews |
| omgcode-cli | Trusted operator input as a thin adapter over `omgcode-app`, bounded file and preview commands, trusted `run`, approvals, JSON output |
| omgcode-app | Front-end-neutral chat turn with the model read/list, write, command, and `web_fetch` tools under their preferences, session creation, compaction, the data-root resolver, token redaction, and `DesktopService`. It grants no authority |
| omgcode-desktop | The Tauri shell: windows, per-window capability files, the Rust window policy, command handlers, and the navigation guard. The TypeScript frontend is in `ui/` |
| omgcode-platform | Native journal validation, directory identity, opening an `https` sign-in address in the default browser (ADR-0094), handle-relative workspace file operations, Windows AppContainer grants, interrupt-to-cancel handling, a Windows foreground-window ownership check for the approvals window (ADR-0105), the Windows library search limit (ADR-0180), and a process-tree runner with Linux Landlock/seccomp and Windows AppContainer confinement |

Core, CLI, application, and desktop crates forbid unsafe code through the
workspace lint. Their dependencies, such as Tauri and SQLite, use it. The platform crate denies unsafe code except
inside its reviewed Windows handle wrappers for directory identity, native file
operations, process creation and job control, AppContainer profiles and ACL
grants, the library search limit, and console control handler registration, and its Linux pre-exec
`prctl`, seccomp, and `close_range` calls and `sigaction` registration. Linux uses Rustix's safe `openat2` API. Directory registration
uses native file IDs and requires directory creation-time metadata. The broker
reopens the registered root and workspace, checks their identities and creation
times, then accesses relative names through retained handles. These live checks
apply to broker calls; directory identity recording alone remains configuration
metadata.
Rust's stable metadata API does not
provide the needed Windows hard-link count. The wrapper borrows the existing
handle and checks GetFileInformationByHandle; it never takes ownership of a raw
handle. Linux broker traversal requires kernel 5.6 or later for `openat2` and
available `/proc/self/fd` support. Required beneath-root, no-symlink,
no-magic-link, and no-mount-crossing resolution has no weaker fallback.
Unsupported APIs fail closed. Windows uses native handle-relative and
reparse-point controls. Existing
parent directories must remain trusted. Windows ACL hardening, local filesystem
qualification, and power-loss durability are still required. The broker is not
whole-user or process containment.

Session workspace IDs in session journals are descriptive metadata. They grant
no access. Each scoped file operation supplies the workspace ID and session
UUID to the loaded control store; the broker checks the current binding, policy
revision, registration, and native directory identity. Audit and acknowledgement
commands use existing settings to inspect or resolve file-operation recovery;
they do not use a workspace or session binding. The control journal persists
workspace registrations, settings, revisions, and policy audit events. File
operations use a separate journal, so they do not change the `control-v1.jsonl`
or session JSONL schemas. A broader project registry remains future work. The
desktop shell lists sessions from the derived index and addresses them by UUID.
The CLI's explicit journal path is a trusted operator interface; it must not
become a raw-path command in the web interface.

## Dependencies

Direct dependencies have specific purposes:

| Dependency | Purpose and selected surface |
| --- | --- |
| serde / serde_json | Typed JSON serialization and bounded protocol parsing; derive macros run during compilation |
| uuid | Random UUIDv4 identifiers and typed JSON identifiers; OS-backed randomness through its dependency graph |
| libc (Unix only) | Locked at 0.2.192; supplies `O_DIRECTORY` and `O_NOFOLLOW` constants to safe `std::fs::OpenOptions` flag configuration, avoiding ABI-specific numeric flags without adding unsafe core code |
| rustix (Linux only) | Locked at 1.1.7 with the `fs` feature; supplies safe Rust wrappers for `openat2`, directory-relative opens, metadata, enumeration, and sync without adding unsafe Linux code |
| time | UTC date layout and RFC 3339 formatting/parsing |
| sha2 | Standard SHA-256 prompt digest; no custom cryptography |
| thiserror | Typed component errors; derive macro runs during compilation |
| reqwest | HTTP client; default features disabled, with `json` and `native-tls` (the platform TLS stack). Used for loopback local models, hosted provider endpoints, ChatGPT sign-in, `packages fetch`, and `web_fetch` |
| tokio | `rt`, `time`, `net`, `fs`, and `io-util` only; the async runtime behind the HTTP client and its connection sockets |
| rsa, base64, getrandom, bytes | ChatGPT sign-in (ADR-0093): RS256 ID-token verification with a public key, base64url decoding, random state, nonce, and PKCE values, and a zeroed buffer for outgoing token forms. Default features disabled |
| saphyr-parser | Event-level YAML parser for skill frontmatter (ADR-0057); builds no value tree |
| zbus (Linux only) | Pinned to `=6.8.0`, the version `secret-service` uses, with only `default-rt`, for raw Secret Service calls that refuse prompts (ADR-0042, ADR-0175). zbus 6 has no blocking API; the calls run through `zbus::block_on` on its own runtime, zruntime, with no Tokio feature. MIT. Since 0.108.4 it brings `zruntime`, `zocket`, and `zbus_utils` from the zbus project, none with a build script; the tests add `p2p` and `service` |
| rfd (`omgcode-desktop`) | 0.18.0 with `gtk3` and default features disabled; native folder and confirmation dialogs that Rust opens for the `settings` window (ADR-0060). Adds no IPC command. Do not go below 0.18.0: earlier versions gave a GTK message's text to a printf-style function, so a `%` in a folder name could garble a confirmation or crash |
| clap | CLI parsing and help; derive macro runs during compilation |
| directories | Platform application-data location selection |
| windows-sys | Maintained Windows API bindings behind narrow reviewed wrappers for Win32/WDK Foundation and Storage/FileSystem, Security, DPAPI (`Win32_Security_Cryptography`), I/O handles, processes and jobs, and console control events; the full feature list is in `crates/omgcode-platform/Cargo.toml` and includes window-message calls for the foreground-ownership check (ADR-0105) and `SetDefaultDllDirectories` (ADR-0180) |
| windows (Windows only, `omgcode-platform`) | Pinned at `=0.62.2`, already locked through other crates, with default features disabled and only `std`, `Win32_System_Com`, and `Win32_UI_Shell`. Its COM interface wrappers list a file type's recommended shell handlers and invoke one for **Open with** (ADR-0155). Not compiled on a development host without a Windows target |
| zeroize | Zeroes owned secret buffers on drop; `alloc` only, no derive macro |
| secret-service (Linux only) | 6.0.0. Freedesktop Secret Service client over pure-Rust zbus, with zbus's default runtime and Rust AES/DH session crypto (`rt-default`, `crypto-rust`); its blocking API runs each call with `zruntime::block_on` on the calling thread (ADR-0175). MIT OR Apache-2.0 |
| rusqlite | 0.44.0 with `default-features = false` and `bundled`; SQLite 3.55.0 with FTS5 for the derived session index. MIT. Compiles SQLite's C amalgamation through `cc` at build time, so a C compiler is required. Uses `unsafe` internally; core uses only its safe API. Adds `libsqlite3-sys`, `fallible-iterator`, and `fallible-streaming-iterator` |
| tauri (`omgcode-desktop`) | 2.13.1 with `default-features = false` and features `wry` and `x11`. Apache-2.0 OR MIT. No plugin, tray, updater, asset protocol, or devtools feature. Linux needs the WebKitGTK development packages. The lockfile gained about 283 entries |
| tauri-build (`omgcode-desktop`, build dependency) | 2.8.1 with `config-json`. Runs in `build.rs` to declare the application commands and generate permission manifests |
| gix (`omgcode-core`) | 0.91.0, pinned with `=`, `default-features = false` and features `status`, `sha1`, `revision`, and `worktree-mutation` (the last since 0.105.0). MIT OR Apache-2.0. Pure Rust: reads the Git index, objects, and worktree for the Git status tab without running Git (ADR-0085). No network, transport client, credential, `fsmonitor`, or `max-performance` feature; compression is `zlib-rs`. The lockfile gained 81 packages net (82 added, one `syn` patch release replaced), the `gix-*` crates and helpers such as `jiff`, `dashmap`, `memmap2`, and `prodash`. `gix-filter` and `gix-command` compile but the status run is opened with isolated permissions and a section filter that rejects the repository's own configuration, so no filter, diff driver, hook, or fsmonitor command is known to it. Not audited beyond the feature selection. Version 0.105.0 adds the `worktree-mutation` feature for session worktrees (ADR-0164): `Repository::add_worktree` and the linked-worktree removal, run only in the confined Git worker with no hook or filter. It adds seven packages: `gix-worktree-state` (checkout), `dua-core` (MIT; parallel deletion; its build script acts only on macOS and its `unsafe` is Windows FFI), `io-close`, and `crossbeam`, `crossbeam-deque`, `crossbeam-epoch`, and `crossbeam-queue`. The checkout is asked for one worker and the removal for one thread. Not audited beyond the feature selection |
| tempfile | Private disposable test data; development dependency only |

The frontend in `crates/omgcode-desktop/ui` has one runtime dependency,
`@tauri-apps/api` 2.13.0. Its build and test tools are `@tauri-apps/cli`
2.13.1, `typescript` 7.1.2, `vite` 8.4.5, `vitest` 5.1.2, `jsdom` 31.3.0,
`@biomejs/biome` 2.6.12, and `@vitest/coverage-v8` 5.1.2. Versions are exact,
`package-lock.json` is committed, and `.npmrc` sets `ignore-scripts=true`.
`@vitest/coverage-v8` is Vitest's own coverage provider, published with each
Vitest release under the MIT licence. It is a development dependency that
writes the report the Sonar quality gate needs, and nothing in the built
bundle uses it. It added 12 packages to the lockfile, none with an install
script. `npm audit` reported no vulnerabilities on 2026-12-23. See the
[desktop interface guide](desktop-interface.md#development).

The selected direct crates declare MIT and/or Apache-2.0 licensing and support
the build targets. Cargo.lock and each update's metadata need review; this is
not a full audit of transitive dependencies, unsafe code, build scripts, or
procedural macros. No Git dependencies or downloaded execution backends are used.
Use maintained libraries for HTTP, cryptography, and OS bindings instead of
custom implementations. Build dependencies execute with the developer's build
permissions, not with future OMGCode task restrictions.

## Verification

Run the [Cargo verification baseline](testing-standards.md#cargo-verification-baseline)
on both Windows and Linux. The Rust workflow runs formatting, strict Clippy,
unit/integration tests, and separate documentation tests. On Linux the run and
tree-limit tests start themselves in `systemd-run --user` scopes, so they need
a running user service manager; without one they fail. The Linux credential
tests need an unlocked Secret Service default collection on the session bus
and fail without one. With gnome-keyring, one empty password line creates and
unlocks a login collection:
`printf '\n' | gnome-keyring-daemon --unlock --components=secrets`. Use a
scratch `XDG_DATA_HOME` to keep test keyrings apart from your own. CI starts
the daemon through a transient D-Bus activation file written by
`.github/scripts/start-secret-service.sh`, so the bus starts an unlocked
replacement if it ends, and keeps its output for diagnosis
([repository checks](repository-checks.md#rust-and-frontend-workflows)).
Tests use private data and loopback fixtures. They do not call a live model. Live compatibility checks
are explicit, bounded checks of a particular server/model/auth profile.

The toolchain acceptance tests are ignored by default. After a change to runs,
profiles, or confinement, run them on both platforms with the toolchain
variables listed in `crates/omgcode-cli/tests/toolchain_acceptance.rs`:

```text
cargo test -p omgcode-cli --test toolchain_acceptance --locked -- --ignored
```

Do not infer whole-user/process containment, Git safety, same-user credential
isolation, release filesystem support, or full coding-agent support from these tests. The
broker supports bounded file operations through trusted CLI input and the core
turn runtime, which chat drives for the model's read/list, write, command, and
`web_fetch` tools when a workspace enables `model_tools`. Live provider tool-call compatibility and
process containment
remain separate boundaries.
