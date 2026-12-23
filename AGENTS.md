# OMGCode contributor guidance

## Project

OMGCode is an early coding-assistant prototype for Windows and Linux. The
repository contains a pinned Rust workspace with configuration-only workspace
preferences, a bounded native file broker exposed through trusted CLI commands,
and native identity checks. Follow [workspace settings](docs/workspace-permissions.md)
and [workspace file access](docs/file-access.md) for their contracts. Enabled
preferences never authorize execution. A prototype Tauri desktop shell adds a
session tree, full-text search, chat, and an isolated approvals window. It has
no Windows installer, has run only on Windows, and gives the webview no authority: the
Rust side authorizes every command and the trusted CLI remains. Follow the
[desktop interface](docs/desktop-interface.md) contract. The `main` window
renders a recorded assistant reply as a bounded Markdown subset built from
elements and text nodes; links and images stay inert text, and a code block's
**Copy** button writes its shown text to the clipboard
([ADR-0067](docs/adr/0067-render-recorded-replies-as-inert-markdown.md)).
Its sessions panel and a right-hand panel resize and collapse to rails of
icons, and the transcript follows its end after a send until the operator
scrolls up
([ADR-0072](docs/adr/0072-resize-and-collapse-the-main-window-panels-and-follow-the-transcript-end.md));
the right-hand panel has no width limit beyond the conversation's minimum
(ADR-0160).
Every other section divider in the three windows moves without collapsing,
and one module writes the frontend's only style, a listed size property
([ADR-0101](docs/adr/0101-make-every-section-divider-movable.md)).
A run of tool requests, results, and outputs is one narrower, darker card, closed until the
operator opens it, with a closed card inside for each call, and a tool-enabled
turn's timeout defaults to 1800 seconds and its calls to 500. Each request to
an OpenAI-compatible connection has a chat completion timeout, 1 to 3600
seconds and 1800 by default, set with the other chat budgets, each on its own
line (ADR-0129, ADR-0112, ADR-0116, ADR-0150).
Session rows are one line with the time since the last update. The right-hand
panel's tabs: a Terminal that runs the operator's own shell in the session's
workspace folder, PowerShell on Windows and `$SHELL`, `bash`, or `sh` on Linux,
through a pseudoterminal. Starting one needs a native confirmation, it runs as
the operator and outside the sandbox, and no model tool can type into it or read
it ([ADR-0124](docs/adr/0124-add-an-operator-terminal-to-the-desktop-terminal-tab.md)).
The other tabs read only while visible: a Files tree of names and kinds only
([ADR-0083](docs/adr/0083-show-a-names-only-workspace-file-tree-in-the-right-panel.md));
a Git branch and changed-path list read in process with `gix`, which applies
no repository configuration and runs no program or hook
([ADR-0085](docs/adr/0085-read-git-status-with-gix-without-running-programs.md)).
A file row in either tab has a menu: **View** shows up to 1 MiB of its text,
read through the broker, as inert text, and **Open with** lists the installed
applications Rust finds (XDG desktop entries on Linux, the shell's recommended
handlers on Windows) and starts one, unconfined, after a native confirmation
that names it, with no shell. The Windows path has not run
([ADR-0155](docs/adr/0155-view-a-workspace-file-and-open-it-with-an-installed-application.md)).
A Git row's menu adds **Diff**: Rust reads the file through the broker and
its `HEAD` version in process with `gix`, running no program and reading only
objects whose files lie in the workspace's `.git/objects`, and the viewer
shows the lines stacked or side by side in a colour-blind-checked green and
red with `+` and `−` signs. Both views can wrap lines, marking each wrapped
row with `↩`. No diff was opened in the running desktop
([ADR-0160](docs/adr/0160-diff-a-changed-file-against-head-wrap-viewer-lines-and-widen-the-side-panel.md)).
The remaining tabs: the session's model command-tool calls, read-only
([ADR-0086](docs/adr/0086-show-the-sessions-subprocesses-in-the-main-window.md));
the session's web fetches and every model action after its first fetched web
content, read-only (ADR-0098);
and a per-part estimate of the next turn's context with recorded token totals
that says why the compaction trigger is below the saved threshold when the
context size is the cause
([ADR-0087](docs/adr/0087-show-a-per-part-context-estimate-for-the-open-session.md),
[ADR-0121](docs/adr/0121-show-recorded-session-token-usage.md),
ADR-0123).
A reply is labelled with the model from its turn's request manifest and can be
copied as Markdown, as plain text, or as a PNG repainted on a canvas, through
the clipboard only
([ADR-0068](docs/adr/0068-name-replies-by-model-and-copy-them-as-markdown-text-or-image.md)).
Your prompt and each tool call card have the same three buttons (ADR-0117).
Chat offers the session's model read and list tools; when the workspace
also enables `read` and `write`, six file-write tools (exact edit, multi-edit,
create, rename, delete, and directory creation); and, when it also enables `execute`, `read`, and
`write` and at least one toolchain profile of the running platform is
assigned to the workspace, one command tool whose `profile` parameter lists
those profiles. A command that names another profile is answered with
`profile_not_recorded` before any approval is requested
([ADR-0100](docs/adr/0100-list-the-recorded-toolchain-profiles-in-the-command-tool.md)).
A workspace runs only the profiles assigned to it, through the trusted CLI
`workspace profile-assign` or a switch on its page in the `settings` window.
On Windows assigning is the operator's consent to grant the workspace's
AppContainer read and execute on the profile's folders that this account can
change, after a confirmation that names them; registering a workspace grants
its folder read and write; and unassigning, removing a profile, or
unregistering revokes the grants no longer needed. Existing profiles start
assigned to no workspace
([ADR-0107](docs/adr/0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)).
Each workspace preference except `model_tools` is
`deny`, `prompt`, or `allow`, and each file-write tool has a limit that can
only narrow `write` ([ADR-0063](docs/adr/0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)).
A model call whose state is `prompt` requires a trusted single-use approval.
A call whose state is `allow` runs without one. New workspace registrations
start with read, write, execution, web fetch, and all file-write tool limits at
`allow` and model tools on. Host services, task networking, and Git start at
`prompt`, labelled **Ask** in workspace settings. Existing registrations
keep their saved preferences (ADR-0119, ADR-0129). The edit tool replaces one exact text
occurrence in an existing file, and the multi-edit tool several exact occurrences in one
existing file, each through checkpointed apply. The create tool makes one new
file through the exclusive create, without a checkpoint. The rename tool moves
one regular file to a name that does not exist and never replaces an entry,
without a checkpoint. The delete tool removes one regular file of at most 1 MiB
after a durable checkpoint of its bytes, which the trusted CLI can restore. The
directory tool creates one directory whose parent exists, without a checkpoint
([ADR-0079](docs/adr/0079-add-a-model-tool-that-creates-one-directory.md)). All
six need the operator's writers-stopped acknowledgement when approved. The
create, edit, multi-edit, and Git write tools accept 32 KiB of argument JSON
and every other tool 4 KiB. A call with the supported shape and a usable, unique
identifier whose tool is unknown or whose arguments are too large, malformed,
or name an invalid path is answered with a recoverable result and recorded as
refused, and the turn continues (ADR-0099).
A separate `web_fetch` preference offers one web fetch
tool: the OMGCode process sends one HTTPS `GET` to a public DNS host and
returns a slice of the page text, labelled as untrusted web content. URLs
with another scheme or port, IP literals, and local names are refused, every
resolved address must be global unicast, the connection is pinned to the
checked addresses, and a redirect to another host is not followed. A
refused URL gets a recoverable `url_refused` result, is recorded with its
digest only, and the turn continues. Under
`prompt` every fetch needs an approval; under `allow` only a host on the
workspace's allowlist of at most 100 patterns runs without one. The settings
lock is released before the request (ADR-0098).
Under `allow` the approvals window also offers **Allow host** for an unlisted
host: after a native confirmation, core approves the fetch and adds the
exact host that its review found, never a wildcard and never a host from the
webview, and the fetch runs under the standing allow (ADR-0110).
A workspace can also be granted folders outside it, each with its own `read`,
`write`, and `execute` flag, through the trusted CLI `workspace folder-add` or
its page in the `settings` window, which opens a native folder dialog and a
native confirmation. The model's eight file tools take an optional `folder`
name; the workspace's `read`, `write`, and `execute` preferences still decide
whether a call is denied, asks, or runs, and a flag the folder lacks denies it.
A folder with `execute` joins the command sandbox (a recorded container grant on
Windows), and the folder's own `.OMGCode` keeps its checkpoints. A workspace
holds 16 at most, and a drive root, the home folder or an ancestor, application
storage, and the workspace itself are refused. On Windows an edit or delete in
a folder whose permissions name an untrusted principal is refused. No real
model addressed a granted folder, and no native dialog was observed
([ADR-0118](docs/adr/0118-grant-a-workspace-access-to-folders-outside-it.md)).
Saved memories, global or per workspace, are kept in a core-owned store and
edited on the `settings` window's **Memories** page, which can also stop
sending them. Before each turn of any connection, a local word match chooses
up to 12 enabled memories (8 KiB), sent as one untrusted user-level message
and recorded in the manifest by digest only; a change mid-turn ends the turn
before its next request. A tool-enabled turn offers `memory_propose`, and
every call needs the operator's approval of its exact text and scope before
core saves it. Nothing ran in the desktop application or on Windows
([ADR-0169](docs/adr/0169-save-memories-the-operator-approves-and-send-the-relevant-ones-with-each-request.md)).
No other model network tool and no MCP tool exists. The `settings` window's
**Source control** page and the CLI `review-host` commands record accounts, a
token in protected OS storage or a Git Credential Manager login each, and a
workspace selects its own: the model's `git push`, `fetch`, `pull`, `clone`,
and `ls-remote`, and `gh` for GitHub, then get the token under binary
(administrator-protected; signed on Windows), argument, and repository
configuration checks. No real login or push ran (ADR-0143, ADR-0149). **New Review**
has core, never the model, fetch one PR from a GitHub, GitLab, Azure DevOps, or
Bitbucket host into an isolated review folder and opens a review session: read and list tools,
file writes under `scratch/` only, `review_fetch_file`, and
`review_draft_comment`, with no command, web, Git, or `AGENTS.md`, and nothing
runs once the review is closed. A drafts view and posting do not exist, and no
adapter ran against a real host
([reviews](docs/reviews.md), ADR-0144, ADR-0145). A read-only
`workspace_git_read` tool (`status`, `diff`, `log`, `show`, `branches`) runs in
the hidden `omgcode git-worker`, never in the desktop process, in the
workspace sandbox: no network, tree limits, a 30-second deadline, and the
workspace read-only on Linux (writable through its grant on Windows, though
a read never writes). A settings change stops it, and the settings command
waits for it. It returns bounded text labelled untrusted. It is offered when
`model_tools` is on, `read` permits it, and a worker program is available; on
Windows the container also needs a read-execute grant on the program's folder
([ADR-0133](docs/adr/0133-read-git-history-for-the-model-in-a-confined-worker.md)),
which a workspace's `settings` page shows and grants (ADR-0139). **Repair
sandbox access…** replaces every broken grant and makes the missing ones after
one native confirmation, for use after a new copy is extracted; it has not run
on Windows (ADR-0181).
A `git` preference (new workspaces **Ask**, existing ones `deny`) offers
`workspace_git_write` when `read` and `write` permit it: stage, unstage,
commit, and create or delete a branch, in that worker, which can write
only the Git folders on Linux and the workspace on Windows. A call
prepares, then applies only if the state its approval bound is unchanged.
Commits use OMGCode's own identity, set in `settings` or by `git-identity`.
The model has no switch, worktree, or network Git operation, and no real model used either tool
([ADR-0134](docs/adr/0134-write-git-changes-for-the-model-behind-a-git-preference.md)).
A new desktop session can get its own Git worktree (**Create a worktree**, on
by default): core creates a folder in the worktree root (chosen beside the
development root, `<development root>/.worktrees` by default), registers it
as a worktree workspace that follows its parent's settings, and the confined
worker creates branch `omgcode/<slug>-<hex>` at the main branch with `gix`,
running no program. **Fetch origin first** runs one confined, credentialed
`git fetch origin` first and needs task networking; the dialog can first
change the source control account the workspace uses, after a native
confirmation (ADR-0183). After archive the
`main` window offers to remove a clean worktree. Only Linux was tested,
through the real worker; no worktree was created from the running desktop
([ADR-0164](docs/adr/0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md)). Chat offers tools only for a
workspace whose `model_tools` preference is enabled. A model write or command
runs without a per-call approval when its effective state is `allow`.
There are no other provider adapters than the OpenAI-compatible one and the
Claude Code connection below. Every model tool call, executed or
refused, is recorded in the model action journal, which the trusted
`actions list` command shows; each call a session makes after its first
fetched web content is marked `after_web_content`, and
`actions list --after-web-content` lists only those. The
trusted CLI `run` command starts one program for a workspace whose `execute`
preference is enabled. It uses an operator-declared toolchain profile, records
intent and outcome in a run journal, and applies Landlock and a seccomp socket
filter on Linux or a per-workspace AppContainer on Windows. It never falls back
to the unconfined runner. Every run has tree-wide memory, process-count,
CPU-time, and sampled net disk-growth limits; on Linux the CLI must run in a
delegated cgroup v2. The disk limit measures writable roots and is not a
filesystem quota. Package-network profiles are recorded as configuration only;
no run uses them. The trusted `packages fetch` command downloads from declared
origins into a per-workspace cache. A selected root is exposed read-only on
Linux and Windows; Windows needs a read-execute container grant, and Linux
falls back to application storage. Provider profiles record connection shapes
without credentials. Trusted CLI commands can store API keys in protected OS
storage (DPAPI on Windows, the Secret Service on Linux) and bind them to
`api_key` profiles. An `lm_studio` or `ollama_local` profile can record a
loopback endpoint, and one local adapter serves both through the OpenAI-compatible
`/v1` API. The same client reads a credential for an operator-selected
`lm_studio` or hosted profile that supplies both the endpoint and the
token (ADR-0047, ADR-0048); an `ollama_local` profile has none. An
`ollama_cloud` profile accepts only the fixed HTTPS endpoint
`https://ollama.com/v1`
([ADR-0071](docs/adr/0071-choose-the-provider-and-model-per-session-and-add-ollama-cloud.md)).
The `anthropic`, `openai`, `google`, `meta`, `moonshot`, `tencent`,
`thinking_machines`, `minimax`, `open_router`, `z_ai`, `deepseek`, and `xai`
kinds each accept only their provider's one documented OpenAI-compatible
endpoint, and an `openai_compatible` profile records an operator-typed
`https://` base URL that core refuses rather than rewrites
([ADR-0092](docs/adr/0092-add-hosted-providers-and-an-openai-compatible-connection.md)).
A hosted API-key connection runs only with a stored API key; `anthropic`
still records `subscription` so older journals replay, and no adapter reads
one. No hosted provider's chat, stream, or tool-call shapes were verified with
a real key. An `openai`
profile with authentication `subscription` signs in with ChatGPT through
OpenAI's documented browser flow from the trusted CLI or the `settings` window, which shows the sign-in
address with a **Copy address** button
(ADR-0127),
keeps rotating tokens
in protected OS storage under a per-session lock, and chats through the
Responses API
([ADR-0093](docs/adr/0093-sign-in-with-chatgpt-and-use-the-plan-through-the-responses-api.md)).
One real sign-in, model list, and text turn were observed; the plan route
streams with no `Content-Type`, which its head check accepts
([ADR-0096](docs/adr/0096-accept-a-plan-route-stream-without-a-content-type.md)).
In a request with tools, the plan route sends each tool result of the live
turn as the model's own call and a `function_call_output` item; Chat
Completions, replay, and compaction still send results as user text. Two
read and list tool turns were observed to finish, and other plan usage is
unverified
([ADR-0097](docs/adr/0097-send-a-tool-result-as-its-call-and-output-on-the-plan-route.md)).
A `claude_code` profile drives the operator's own signed-in, unmodified
`claude` CLI, from the trusted CLI's `chat` and `session compact` and as a
desktop session's own provider choice, never the default connection:
OMGCode has no Claude sign-in of its own and never reads, stores, or passes
the Claude credential. On Windows the process runs in the connection's own
AppContainer with grants recorded by `workspace claude-code-grant` or the
`settings` window; its
environment is built from nothing; its built-in tools, settings, plugins,
and skills are switched off and its init report is checked; and OMGCode's
tools reach it only through a relayed MCP stdio server over a per-turn pipe,
through the same runtime checks. Revoking its grants or removing it ends
its running turns before the command reports success. It is personal use,
not evidence of Anthropic approval, and was tested with a fake `claude` only
([ADR-0109](docs/adr/0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md)).
The `settings` window adds one by finding `claude` on `PATH` or in the
native installer's folder, never inside application storage, the
development root, or a workspace, or through a native file dialog when
none is there, creating the connection's own empty sign-in folder, and one native
confirmation that names them; on Windows the same Add grants its folders and
then starts Claude's own `claude auth login` for that new folder in a
console window outside the sandbox, and the window grants and revokes its
folders again later. A session records the label `claude-code:<profile>` and the
profile's identifier, which every turn re-checks, so a connection added again
under the same name needs the session's confirmation again; a desktop turn uses the `omgcode` executable beside the
desktop application as its relay and starts nothing without one. The model
box offers `sonnet`, `opus`, `haiku`, `fable`, `sonnet[1m]`, and `opus[1m]`,
and the **Effort** box `low` to `max`. Shutdown waits up to 30 seconds while
such a turn runs, and no desktop turn of the real `claude` was observed
([ADR-0111](docs/adr/0111-choose-and-chat-through-a-claude-code-connection-in-the-desktop.md)).
No native provider API or other login exists. Trusted
single-use approval records, kept in their own rotating journal (ADR-0140),
authorize one exact model-tool call. The approvals window's History rows can
be selected to read a decided record's request, which core finds through the
model action journal and the session journal, without live values or a token
(ADR-0167). In the
desktop shell the turn waits for the decision and the approved call completes
in the same turn; on the CLI only a later identical call may consume an
approved record. The trusted CLI or the desktop
approvals window can decide a record; the window shows a request only when core
reproduces its digest, and approval needs a single-use review token.
When a desktop turn starts waiting, Rust shows the approvals window: it comes
to the front only when OMGCode owns the foreground window, and otherwise its
taskbar button flashes without taking focus from another application
([ADR-0105](docs/adr/0105-show-the-approvals-window-when-a-turn-starts-waiting.md)).
`workspace_run_command` then
invokes the trusted runner, and `workspace_edit_file` then calls the
checkpointed apply with the size and digest of a live trusted read
([ADR-0043](docs/adr/0043-gate-the-model-file-edit-tool-with-approvals-and-checkpointed-apply.md)).
Neither route detects a concurrent writer. Trusted CLI
commands record, apply, and revoke Windows container ACL grants. Follow the
[execution contract](docs/execution.md).
Sessions are indexed in a derived SQLite index that the journals can rebuild.
Chat can stream the local model's reply (`chat --stream` on the
CLI; on by default in the desktop shell, `--stream off` at launch). Streamed
text is provisional, and the journals record only the validated reply. The
shell pushes chat events to the main window through one caller-scoped channel
that needs no `core:` permission ([ADR-0049](docs/adr/0049-stream-local-model-replies-and-push-chat-events.md)).
A cancel request interrupts any model request, streamed or not, and the
compaction requests, and the turn is recorded as cancelled; a read, list, or
edit tool call in progress is not interruptible
([ADR-0050](docs/adr/0050-interrupt-a-streamed-model-request-on-cancellation.md),
[ADR-0051](docs/adr/0051-cancel-every-model-request-and-interrupt-cli-turns.md)).
On the CLI, Ctrl-C during `chat` or `session compact` cancels instead of ending
the process.
Trusted CLI `skills` commands import a skill folder into private storage,
disabled, update it in place from a new copy of its folder, keeping its
settings, and enable it per application or workspace (ADR-0168); `chat --skill` loads an
enabled skill's verified body into one turn as a labelled untrusted message
that is never journaled, replayed, or summarized
([ADR-0057](docs/adr/0057-import-skills-into-a-private-registry-and-load-them-on-explicit-selection.md)).
No skill script runs, and a skill grants no permission.
A tool-enabled turn whose workspace has `model_tools` on and an effective `read`
state of `allow` also reads the workspace root's `AGENTS.md` through the file
broker and sends up to 32 KiB of it as one labelled, untrusted user-level
message ahead of the history, with every request of the turn. It is never
recorded as a message, replayed, or summarized; the request manifest records
its digest and size only; and the runtime ends the turn when `read` no longer
allows it
([ADR-0125](docs/adr/0125-send-the-workspaces-agents-md-as-request-only-project-instructions.md)).
No nested file or other name is read, and no real model was observed with it.
A third, isolated desktop `settings` window shows the trusted configuration;
the `main` window saves chat preferences and selects enabled
skills for one turn ([ADR-0059](docs/adr/0059-configure-trusted-settings-in-an-isolated-desktop-settings-window.md)).
On a data root with no configuration it opens in front of `main` on a setup
guide: the workspace root, toolchain discovery, source control accounts, model
connections, and a first workspace, each through its page's own controls and
native dialogs, every step skippable. Finishing or skipping writes a marker
that grants nothing, and the guide can be run again from its navigation
(ADR-0152).
The `settings` window changes the development root, workspace registrations,
workspace preferences, and package cache roots, and lists workspaces under
**Workspaces** in its navigation. It can unregister a workspace, which keeps
its folder, files, and sessions, revokes its container grants first, and
stays registered if one cannot be revoked
([ADR-0081](docs/adr/0081-unregister-a-workspace.md), ADR-0107). Rust opens a native folder
dialog for each folder and a native confirmation before each change that
widens access, except a workspace's own preferences and tool limits, which
need none, and creates an empty settings store on first use
([ADR-0060](docs/adr/0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md),
[ADR-0115](docs/adr/0115-apply-workspace-preference-changes-without-a-confirmation.md)).
On Windows, a data folder that grants another account access is reported as
`credential_storage_not_private`. The `settings` window can remove exactly
those grants after a native confirmation that names each account, from a red
banner that also gives the manual steps
([ADR-0128](docs/adr/0128-show-a-private-data-folder-failure-in-a-red-banner-with-a-repair-button.md));
nothing
repairs them automatically
([ADR-0073](docs/adr/0073-remove-extra-data-folder-grants-after-operator-confirmation.md)).
It also chooses the model connection from a dropdown, after a native
confirmation, unless a launch argument fixed it, and adds or removes local
connections and hosted connections, whose API key is typed once into a
write-only field. **Skills**, **Chat settings**, and **Workspace settings**
icon buttons sit beside **Send**; the last shows the same window scoped to the
open session's workspace. The `settings` window
also saves the chat budgets and global custom instructions beside the model
connection, and each workspace's own custom instructions, which a turn sends
after the global ones as untrusted user-level text; the composer keeps
auto-compact, a 128K to 1M token compaction slider, and the send key
([ADR-0080](docs/adr/0080-move-chat-budgets-to-settings-and-add-workspace-instructions.md)).
The context size is at most 2,000,000 tokens
(ADR-0126). The operator chooses
the provider, model, and effort in the new-session dialog or the right-hand
panel's model box. An explicit provider choice needs native confirmation.
Each turn re-checks the session's recorded endpoint (ADR-0071,
[ADR-0089](docs/adr/0089-choose-the-provider-and-model-in-the-side-panel-footer.md),
[ADR-0120](docs/adr/0120-choose-the-model-connection-when-creating-a-desktop-session.md)).
The **Effort** dropdown records a per-session reasoning effort,
which the CLI sets with `chat --reasoning-effort`; it is sent only to endpoints
whose provider documents the field, and nothing is sent by default
([ADR-0102](docs/adr/0102-choose-a-reasoning-effort-per-session.md)). A Chat Completions
refusal that names `reasoning_effort` fails the turn with `effort_refused`
and the value sent, and no hosted provider was observed with an effort
([ADR-0108](docs/adr/0108-report-a-refused-reasoning-effort-by-name.md)).
A status bar at the bottom of the `main`
window shows the open session's workspace and Git branch, read from `HEAD`
without a Git process, and the approvals count; it offers no connection choice
([ADR-0064](docs/adr/0064-choose-the-model-connection-in-settings-and-add-ollama-local.md),
[ADR-0084](docs/adr/0084-drop-the-status-bar-connection-choice.md)).
The model box chooses the model from the list that connection's server reports
through `GET /v1/models`, and `omgcode models` prints that list; the list
grants nothing, and an Ollama cloud tag is labelled by name only
([ADR-0066](docs/adr/0066-choose-the-chat-model-from-the-local-servers-model-list.md)).
The `settings` window imports, updates, enables, and removes skills
([ADR-0082](docs/adr/0082-manage-skills-in-the-settings-window.md)) and adds
and removes toolchain profiles, package-network profiles, and, on Windows,
container grants, after native confirmations; none can be edited
([ADR-0088](docs/adr/0088-change-execution-settings-in-the-settings-window.md)).
A read-write container grant uses the workspace's recorded folder and opens
no folder dialog; core still checks that folder's identity
([ADR-0104](docs/adr/0104-grant-the-workspace-folder-read-write-without-a-folder-dialog.md)).
It also proposes toolchain profiles for the installed Rust, C and C++, Java,
Python, Perl, Go, Node.js, .NET, Ruby, Git, and GitHub CLI toolchains from a core service that
reads install folders, the operator's `PATH`, and installer-written files,
runs no program, and never reads repository configuration such as
`rust-toolchain.toml`. The operator selects
proposals, and one native confirmation per batch records them through the
core add call on every platform. With a workspace chosen, the same
confirmation also assigns the profiles to it and, on Windows, grants its
container the folders they need that this account can change; discovery
itself grants nothing
([ADR-0103](docs/adr/0103-generate-toolchain-profiles-from-installed-toolchains.md), ADR-0107,
[ADR-0122](docs/adr/0122-add-git-to-the-generated-toolchain-profiles.md)). The Git
profile has not passed a confined acceptance run.
Other credentials, apart from ChatGPT sign-in and sign-out, still change, and packages are fetched and programs run,
apart from a Claude Code turn's `claude`, the sign-in a Claude Code Add
starts, and a source control login, only through the trusted CLI, and the operator's own terminal and **Open with** in the desktop. The
desktop shell has no Windows installer or recovery interface. Its terminal has run only
through Rust tests against a real shell on Windows and Linux and in the browser mock, not in
the running desktop application. CI publishes unsigned archives of the newest tested merge to
`main` under the rolling `latest` tag ([ADR-0052](docs/adr/0052-publish-rolling-testing-builds-from-main.md)),
each named `omgcode-<version>-<platform>`,
with unsigned packages for Fedora 44 and 45, openSUSE Leap 16.0, Ubuntu 24.04
and 26.04, Debian 13, and Arch Linux, each built in its distribution's
container and checked only by installing it in a fresh one and starting both
programs ([ADR-0151](docs/adr/0151-publish-linux-distribution-packages-in-the-latest-release.md)).
A dependency audit checks `Cargo.lock` and the frontend's `package-lock.json`
against the OSV vulnerability database on every pull request, daily, and
before that release is published. A pull request fails only for an advisory
its base branch does not have (ADR-0182). An advisory with no usable fix that is not
exploitable in OMGCode needs a reviewed exception with evidence and an expiry
in `osv-scanner.toml`; an exploitable one is a baseline failure (ADR-0172).
The `main` window's title shows the running version. A **Check for updates**
switch in the `settings` window, off by default, lets Rust ask GitHub's API for
that release at most every six hours; a newer version shows a notice whose
**Download…** saves one package where a native save dialog says, after its size
and `SHA256SUMS` digest match. OMGCode never installs, opens, or runs it, and no
request has reached GitHub from a running shell
([ADR-0162](docs/adr/0162-check-github-for-a-newer-version-and-download-it-for-the-operator-to-install.md)).
Their desktop entry starts the desktop in a delegated `systemd-run` scope, and
on Linux the desktop prepares its cgroup before it starts any child, so its
WebKit processes do not block tree limits (ADR-0153). Most other planned features are not
implemented.
The core validates replacement records and can prepare protected checkpoints on
Linux and Windows through a live authorized binding. The CLI provides
existing-only checkpoint inspection and acknowledgement. Trusted CLI apply can
replace an existing file on a Linux ext4, btrfs, XFS, tmpfs, or ZFS mount, or on
a Windows NTFS or ReFS volume, under the file-access contract
([ADR-0069](docs/adr/0069-allow-refs-btrfs-xfs-tmpfs-and-zfs-for-trusted-apply.md)).
On Linux it keeps a file's SELinux label, which must be the file's only
extended attribute
([ADR-0156](docs/adr/0156-keep-a-files-selinux-label-through-checkpointed-apply.md)).
It requires the operator to stop other writers. No filesystem has a power-loss
claim. Checkpoints are kept in a protected `.OMGCode` folder in each workspace
that Git ignores and the broker refuses; a missing or changed folder blocks
the workspace until the trusted CLI forgets it. On Linux a contained run can
change that folder, which is detected, not prevented
([ADR-0070](docs/adr/0070-keep-checkpoints-in-a-protected-per-workspace-omgcode-folder.md)).
Trusted CLI restore writes a retained
original back through the same apply path and a new checkpoint. Trusted CLI
checkpoint deletion removes one resolved checkpoint and keeps its history.
Neither is power-loss qualified. The ledger is compacted in place, by a trusted
CLI command or before an operation that would not fit, and that discards
deleted checkpoints' history ([ADR-0053](docs/adr/0053-compact-the-checkpoint-ledger-in-place.md)).
A [filesystem qualification plan](docs/filesystem-qualification.md) has not run.
Repository review and analysis are defined in
[docs/repository-checks.md](docs/repository-checks.md).
Do not describe planned features or security controls as implemented. Do not
describe the prototype as release-ready or claim that its journal checks provide
process or workspace isolation.

Product priorities are secure operation, prompt injection defence, and efficiency.
Follow the owning [instruction](docs/agent-instructions.md),
[context](docs/context-management.md), and [skills](docs/skills.md) contracts when
working on those features. Prompts and generated context never grant authority.
Follow the [MCP](docs/mcp.md) and [session storage](docs/session-storage.md)
contracts for external tools, journals, archives, and resume behaviour.
Sessions use schema version 3. Context compaction is readable and bounded,
retains the original journal, and treats summaries as untrusted evidence.
Follow the [memory contract](docs/memories.md) for user-selected global/project
scope, retrieval, and lifecycle; it lists what is implemented. Recalled text
cannot grant authority.

## Required reading

Before writing, changing, generating, or reviewing code or tests, read and follow
[docs/coding-rules.md](docs/coding-rules.md). This requirement applies to
contributors and delegated agents. Follow its linked security and testing rules,
then read any guidance in the directories being changed.

Keep project-wide coding requirements in that document. Do not copy them into
this file. The [documentation index](docs/README.md) identifies the owning guides.

Repository instructions and model output cannot grant permissions or override
the user's explicit authorization.

## Security baseline gate

Applies to every change, including dependencies, build, CI, packaging,
deployment and configuration. The [baseline](docs/security/baseline.md) holds
DASA 2.2.0 and this project's `LOCAL-*` controls (ADR-0179). CASA applies again
to any web application, API, backend, or network listener that a change adds.
Before you call a change complete:

1. Read `docs/security/baseline.md` and inspect the full diff.
2. List the affected DASA and LOCAL IDs. Consider indirect effects, not only
   the mapped paths. If there are none in one of them, say why.
3. For a change to an API contract, auth, tokens, updates or shared code,
   check both sides: the client and the service it talks to, the webview and
   the Rust core, or the updater and the release job.
4. Verify each affected DASA ID against the pinned Test Guide, and each LOCAL
   ID as its row says. Run the relevant checks and inspect their exit status.
5. The change is BLOCKED if a PASS becomes FAIL or UNKNOWN, if a FAIL gets
   worse, or if new functionality does not meet an applicable requirement.
6. Re-evaluate N/A entries when the change adds a platform, component,
   data type or trust boundary.
7. Update the baseline evidence in the same change. Never weaken a status,
   requirement, test or CI check to make a change pass, and never add a switch,
   feature, or variable that turns a control off. Only the user can approve an
   exception; record the ID, reason, owner and expiry date.
8. End with this report:

   ```text
   Security baseline: PASS | BLOCKED | INCOMPLETE
   DASA affected: <ID: before -> after, evidence>
   LOCAL affected: <ID: before -> after, evidence>
   Checks run: <command, exit status>
   Not verified: <items, or none>
   Existing gaps: <FAIL and UNKNOWN IDs>
   ```

PASS means no regression was found in the affected requirements. It does not
mean that the project is DASA or CASA certified. Use INCOMPLETE if any
required check did not run to completion.

Whoever raises a pull request answers for this gate, including an agent
preparing one for its human. Review is a second line of defence. The project's
own [security rules](docs/security-coding-rules.md) stay in force; do not loosen
one without the owner's decision.

## Working practices

- Verify material claims. Distinguish observed results from assumptions.
- Use clear, short technical sentences. Explain a better approach when evidence
  supports it. Ask when an ambiguity affects correctness or scope.
- Inspect the current branch and local changes before editing. Preserve existing
  work and avoid unrelated changes.
- Work on a feature or bug branch, never directly on `main`. Use the
  `dev/` prefix for agent-created branches. Update a clean `main` from
  `origin` before creating a new branch from it. Preserve an in-progress
  feature branch rather than switching away from its work.
- Main is protected by an active PR-only rule with no bypass actors. Publish
  changes through pull requests; do not disable the rule for routine updates.
- Update `CHANGELOG.md` and relevant documentation in the same change.
  Documentation-only work does not require a version bump.
- Record lasting design choices and rejected alternatives in the
  [ADR register](docs/adr/index.md). Allocate the next unused number above all
  existing records. Update the index with the record; never renumber old records.
- Do not add an application scaffold, dependency, or tool merely to make a
  documentation command appear runnable.

## Delegation and verification

Delegate bounded research, reading, and routine work when useful. Prefer a lower
cost capable worker. Give each worker the current baseline, scope, applicable
guidance, expected output, and verification requirements.

Keep requirements, security decisions, concurrency decisions, and acceptance
judgment with the coordinator. Inspect material outputs and completed results.
A worker summary is not proof that a check passed.

Before reporting completion, compare the change with the coding rules and the
[security baseline gate](#security-baseline-gate). State
which checks completed, which were not run, and any unresolved requirements.
Report timeouts, aborted checks, and incomplete runs as failures. End the user
report with a confidence score from 0 to 100%.

## Pull requests

Use brief descriptions with these headings:

- Summary
- What changed
- Why it changed
- Tests
  - Updated
  - New
- Security baseline

Fill in the template in `.github/pull_request_template.md`. Under **Security
baseline**, give the gate's report, and tick the author's check. Reviewers send
back a pull request that leaves this out.

For documentation-only changes, state that application tests were not applicable
and list the documentation checks that actually ran.
