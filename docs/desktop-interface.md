# Desktop interface

This guide owns the desktop shell: what it is, how to start it, what each
window may call, how the session tree, search, chat, and approvals behave, and
what the design does and does not defend. It is a prototype. It is not
release-ready, and it has no Windows installer. CI publishes unsigned archives of
the binaries as a rolling `latest` prerelease
([ADR-0052](adr/0052-publish-rolling-testing-builds-from-main.md)), with
unsigned Linux packages that install both binaries in `/usr/bin` with a desktop
entry ([ADR-0151](adr/0151-publish-linux-distribution-packages-in-the-latest-release.md)).
On Linux the shell names its GTK program after the application identifier,
`org.omg-software.omgcode`, before GTK starts, so the windows' Wayland app_id
and X11 `WM_CLASS` instance name that entry and desktop shells show its icon
([ADR-0163](adr/0163-name-the-gtk-program-after-the-application-identifier.md)).

The decisions behind it are recorded in
[ADR-0044](adr/0044-observe-journals-without-the-writer-lock-and-index-them-in-sqlite.md),
[ADR-0045](adr/0045-build-the-desktop-shell-on-tauri-with-a-narrow-command-surface.md),
[ADR-0046](adr/0046-decide-model-tool-approvals-in-an-isolated-desktop-window.md),
[ADR-0049](adr/0049-stream-local-model-replies-and-push-chat-events.md), and
[ADR-0050](adr/0050-interrupt-a-streamed-model-request-on-cancellation.md).
The trusted CLI and the contracts it enforces are unchanged. Other guides own
the rules this shell relies on: [session storage](session-storage.md),
[approval records](agent-instructions.md#approval-records),
[execution](execution.md), [workspace file access](file-access.md), and the
[security coding rules](security-coding-rules.md).

## Status and scope

Implemented (Phase E, version 0.29.0, branch `codex/desktop-interface`; not
merged to `main` at the time of writing):

- A Tauri 2 shell with two windows, `main` and `approvals`. Version 0.40.0
  adds a third, `settings`.
- A session tree grouped by workspace folder, with archived and active views.
- Full-text search over session titles and transcript text.
- A paged transcript view that reads a journal without taking the writer lock.
- Chat turns against the local model endpoint, using the same chat turn as the
  trusted CLI.
- Approval review and decision in the isolated `approvals` window.
- Archive, restore, and interrupt for sessions.
- A derived SQLite index of the sessions.
- Since version 0.30.0 (Phase D2, ADR-0047), an optional launch argument,
  `--provider-profile`, makes the service read the local server token from a
  stored credential instead of `OMGCODE_LM_TOKEN`.
- Since version 0.31.0 (Phase D3, ADR-0048), a selected profile also supplies
  the endpoint. `--endpoint` and `--provider-profile` are mutually exclusive.
- Since version 0.44.0 (ADR-0064), the `settings` window chooses the model
  connection from a dropdown: the default LM Studio endpoint or a recorded
  `lm_studio` or `ollama_local` profile, after a native confirmation. The
  `settings` window can also add and remove local connections without a
  credential. The status bar at the bottom of the `main` window shows the
  open session's workspace and its Git branch. It offered the same
  dropdown until ADR-0084 removed it; the model box in the
  right-hand panel's footer chooses a session's provider (ADR-0089). A launch argument still fixes the connection for the
  process.
- Since version 0.32.0 (Phase D4 and E6, ADR-0049), a chat turn streams the
  local model's reply and the shell pushes chat events to the `main` window
  through one caller-scoped channel. The window shows the provisional text
  while the turn runs, and no longer polls for the end of a turn. The launch
  argument `--stream off` restores non-streaming requests.
- Since version 0.33.0 (Phase D5, ADR-0050), cancelling a streamed turn
  interrupts its model request, and the turn ends as cancelled. Exit cancels
  every running streamed turn within the grace period.
- Since version 0.34.0 (Phase D6, ADR-0051), cancelling also interrupts a
  non-streamed request (`--stream off`) and the compaction request before a
  turn. No command or wire type changed.
- Since version 0.40.0 (Phase S1, ADR-0059), an isolated `settings` window
  shows a read-only view of the trusted configuration. The `main` window
  saves its chat preferences and can select up to four enabled skills for
  one turn. See [settings window](#settings-window).
- Since version 0.41.0 (Phase S2, ADR-0060), the `settings` window changes
  the development root, workspace registrations, all six workspace
  preferences, and package cache roots. Rust opens a native folder dialog for
  every folder and a native confirmation before every change that widens
  access, except a workspace's preferences, which need none since 0.77.0
  (ADR-0115). The settings store is created empty the first time the window
  reads it, so no CLI command is needed first.
- Since version 0.42.0 (ADR-0062), Enter sends the composer's message and
  Shift+Enter adds a newline. An **Enter to send** chat preference, on by
  default, can be turned off to restore Ctrl+Enter. See [chat](#chat).
- Since version 0.43.0 (ADR-0063), each preference except `model_tools` is
  Deny, Prompt, or Allow, and each model file-write tool has its own limit. A
  chat turn waits for each approval it needs, and an approved call completes
  in the same turn. Every model tool call is recorded in the model action
  journal.
- Since version 0.45.0 (ADR-0065), all three windows use one dark theme and
  new layouts. The `approvals` window shows its queue beside a fixed review
  pane, the `settings` window is split into Model, Workspaces, and Advanced
  sections (six pages under Chat, Workspaces, and System since ADR-0136), and
  the `main` window moves its view options, skills, and chat
  settings into menus. No command, IPC shape, or permission changed. See
  [appearance](#appearance).
- Since version 0.51.0 (ADR-0072), the `main` window's sessions panel and a
  new terminal panel can be resized and collapsed to a rail of icons, chat
  entries are centred and follow the window's width, and the transcript
  follows its end after a send until the operator scrolls up. The terminal
  panel holds no terminal. No command, IPC shape, or permission changed. See
  [appearance](#appearance) and [transcript view](#transcript-view).
- Since version 0.56.0 (ADR-0083, ADR-0085 to ADR-0087), the `main`
  window's right-hand panel has tabs. The Terminal tab keeps its note;
  **Files** shows a lazily expanded tree of the open session's workspace
  through `workspace_entries`; **Git** shows the branch and changed paths
  through `workspace_git_status`; **Processes** lists the session's model
  command-tool calls through `session_processes`; and **Context** estimates
  the next turn by part through `session_context_breakdown`. A fixed footer
  sits under every tab. See [right-hand panel](#right-hand-panel).
- Since version 0.101.0 (ADR-0155), a file name in the Files tab or a
  changed path in the Git tab has a right-click menu: **View** shows the
  file's text, at most 1 MiB, read-only in a dialog through
  `workspace_file_view`, and **Open with** lists the installed applications
  for the file through `workspace_file_handlers` and opens it in one, after a
  native confirmation, through `workspace_file_open_with`. See
  [viewing and opening a file](#viewing-and-opening-a-file).
- Since version 0.102.0 (ADR-0160), the Git tab's menu adds **Diff**, which
  compares the file with its version in `HEAD` through
  `workspace_file_diff` and shows it stacked or side by side, the viewer and
  the diff view have **Wrap lines**, which marks each wrapped row with `↩`,
  and the right-hand panel has no width limit of its own. See
  [viewing and opening a file](#viewing-and-opening-a-file) and
  [appearance](#appearance).
- Since version 0.64.0 (ADR-0098), the right-hand panel has a **Web** tab
  that lists the open session's `web_fetch` calls and every model action
  made after its first fetched web content, through `session_web_audit`.
  The approvals window reviews a `network` approval as **Web fetch**, and
  the `settings` window sets each workspace's `web_fetch` preference and
  edits its host allowlist. See [Web tab](#web-tab).
- Since version 0.66.0 (ADR-0101), every section divider moves: the
  `approvals` queue's, the `settings` section list's, the line above the
  `main` window's composer, which sets the message box's height, and the
  line above the right-hand panel's footer. Each is a window splitter like
  the column separators, without collapse. No command, IPC shape, or
  permission changed. See [section dividers](#section-dividers).
- Since version 0.81.0 (ADR-0124), the **Terminal** tab runs the operator's own shell in
  the open session's workspace folder through five `main` commands,
  `terminal_open`, `terminal_input`, `terminal_resize`, `terminal_ack`, and
  `terminal_close`.
  Starting one needs a native confirmation, and the shell runs as the
  operator, outside the sandbox. See [Terminal tab](#terminal-tab).
- Since version 0.81.0 (ADR-0123), the **Context** tab shows the saved compaction
  threshold and, when the saved context size is what keeps the trigger below
  it, says why and what size the threshold needs. A provider's refusal of a
  request that outgrew the context size says the same. See
  [Context tab](#context-tab).
- Since version 0.56.0 (ADR-0089, ADR-0084), the provider and model choice
  moved from the composer to a box in the right-hand panel's fixed footer,
  with a **Model** rail icon when the panel is collapsed, and the status bar
  offers no connection choice.
- Since version 0.56.0 (ADR-0081, ADR-0082, ADR-0088), the `settings` window
  lists workspaces under **Workspaces** in its navigation, unregisters a
  workspace, manages skills, and adds and removes toolchain profiles,
  package-network profiles, and, on Windows, container grants. See
  [settings window](#settings-window).
- Since version 0.68.0 (ADR-0103), the **Toolchain profiles** group generates
  profile proposals from the toolchains installed on this computer. Since
  0.70.0 (ADR-0107), adding them with a workspace chosen also assigns them to
  it and, on Windows, grants that workspace's container the folders it needs
  that this account can change, in the same native confirmation; folders that
  need an administrator, or whose access-control list could not be read, are
  named and skipped. Discovery runs no program.
- Since version 0.70.0 (ADR-0107), each workspace's page has a switch per
  toolchain profile of this platform. Turning one on assigns the profile to
  the workspace and, on Windows, grants its container the profile's folders,
  after a native confirmation that names them; turning one off revokes the
  grants no other assigned profile needs. On Windows, registering a workspace
  grants its container read and write on its folder, and removing one revokes
  its grants first. When only an administrator can grant the folder, or
  whether this account can could not be read, the workspace is registered,
  nothing is attempted, and the change returns `workspace_grant_skipped` with
  the reason; a failed grant returns `workspace_grant_failed`, as does a
  grant refused because the folder has a read-execute, pending, or revoking
  grant of the workspace, which its message says to revoke first. The read-write
  folder grant's confirmation says that registering normally grants the
  folder and that the sandbox has no read-write grant on it now.
- Since version 0.73.0 (ADR-0110), a pending web fetch review under Allow
  offers **Allow host**, which approves the fetch and adds its exact host to
  the workspace's allowed web hosts after a native confirmation, and a
  workspace may list 100 hosts instead of 32. See [Approvals](#approvals).
- Since version 0.74.0 (ADR-0111), a session can choose a Claude Code
  connection in the model box, and its turns run the operator's signed-in
  `claude` program as the trusted CLI does. The `settings` window adds one
  through native dialogs and, on Windows, grants and revokes its folders. It
  is never the default connection. See
  [Choosing the model connection](#choosing-the-model-connection).
- Since version 0.92.0 (ADR-0144), **New Review** starts a pull request review
  from a pasted pull request address through `review_start`,
  `review_progress`, and `review_cancel`; a **Reviews** section of the sessions
  panel lists review sessions apart from the workspace groups, and a review
  session's right-hand panel offers **Files**, **Context**, and **PR context**
  (`review_info`, `review_remove`). Review hosts and review skills are recorded in
  the `settings` window (ADR-0142, ADR-0143). Since version 0.93.0 (ADR-0145)
  an address of any of the eight host kinds is read; no adapter has run
  against a real host. See [right-hand panel](#right-hand-panel).

Not implemented:

- A Windows installer, signing, and Tauri bundles. `bundle.active` is
  `false`. The `latest` archives hold the bare binaries only; its Linux
  packages are built with each distribution's own tools (ADR-0151).
- Interrupting a read, list, or edit tool call in progress. Cancelling such a
  turn waits for the call to end.
- Binding a credential to a local
  LM Studio profile, which changes only through the trusted CLI. The
  `settings` window adds a hosted connection (Ollama Cloud since ADR-0071, the
  other hosted providers and an OpenAI-compatible service since ADR-0092) with
  its API key, replaces the key, and removes the connection, through the
  write-only key field. The rest of phase
  S3 (a local profile's credential) and phases S4 and S5 of
  [ADR-0059](adr/0059-configure-trusted-settings-in-an-isolated-desktop-settings-window.md)
  are not implemented: credentials and the trusted package fetch and run. Skills
  are imported, enabled, and removed in the `settings` window since ADR-0082,
  and toolchain profiles, package-network profiles, and container grants are
  added and removed there since ADR-0088 (none can be edited).
- Development panels: task logs and diffs. The Files tab (ADR-0083) shows
  file and folder names, and a file's text only when the operator chooses
  **View** (ADR-0155), with no search or editing. The
  Terminal tab is the operator's own shell (ADR-0124); it is not confined and
  has no mouse reporting.
- Git actions (the Git tab reads the status and compares one file with
  `HEAD`: no staging, commit, or branch change), MCP, and memory interfaces. The `main` window
  can only select an already enabled skill for one turn; the `settings`
  window manages skills (ADR-0082) and updates one from a new copy of its
  folder (ADR-0168). Keeping an old skill version, Git sources, and the
  per-skill description and body view are not implemented.
- A recovery interface for damaged journals or an incomplete tail.
- A provider API other than OpenAI-compatible Chat Completions and the
  ChatGPT plan's Responses route (ADR-0093), such as Anthropic's native
  Messages API, and any subscription sign-in other than ChatGPT. A Claude
  Code connection drives the operator's own signed-in `claude` program, not
  an API, and OMGCode never signs it in (ADR-0109, ADR-0111). Stored API keys
  are used only for an LM Studio server's token and a hosted connection's key.
  The `main` window shows nothing about the credential source beyond the
  endpoint text and the hosted label. A model the server does not list, such
  as a Thinking Machines Lab checkpoint, cannot be chosen in the model box.
- A native operating-system confirmation dialog for **Approve** and **Deny**.
  Only **Allow host** (ADR-0110) opens one, because it also changes the
  workspace's settings.

Platform status. The shell was built, tested, and driven end to end on Windows
11 (build 26300) with WebView2 on 2026-11-16. On Linux (WSL 6.6, Ubuntu 24.04)
the whole workspace, including this crate, compiled against WebKitGTK and
passed formatting, Clippy, and every test on the same day. The Linux binary was
started only far enough to check its launch arguments: no window has been
opened on Linux, so the webview, IPC, capability enforcement, and navigation
guard are unverified there. The CI workflows now build and test this crate on
Ubuntu and Windows Server 2025; that compiles and tests it but opens no
window ([repository checks](repository-checks.md#rust-and-frontend-workflows)).
See [platform support](platform-support.md).

## Architecture

| Layer | Crate or directory | Owns |
| --- | --- | --- |
| Core | `crates/omgcode-core` | Journal inspection, discovery, the session index, approval review, and every authorization decision |
| Application | `crates/omgcode-app` | The chat turn, session creation, compaction, the data-root resolver, token redaction, and `DesktopService` |
| Shell | `crates/omgcode-desktop` | Windows, capability files, the window policy, and one handler per command |
| Frontend | `crates/omgcode-desktop/ui` | The strict TypeScript interface that renders the results |

`omgcode-app` is front-end neutral. The trusted CLI and the shell both call it,
so they run the same chat turn. It grants no authority: workspace
preferences, approvals, checkpointed edits, confinement, and journal
validation are still decided in `omgcode-core`. The CLI is a thin adapter over
it; `model_tools.rs` and `context_cli.rs` moved from `omgcode-cli` into it.

The shell is a thin adapter. Each handler checks the calling window, runs the
service in a blocking task, and returns the result. It holds no policy of its
own beyond the window table.

The webview is untrusted. It renders text that models, repositories, and other
users can influence. The Rust side is the only authority.

## Start the desktop shell

Build the frontend first. The shell embeds `ui/dist` at compile time, and any
Cargo command that includes the crate needs it, including `check`, `clippy`,
`build`, and `test`:

```text
cd crates/omgcode-desktop/ui
npm ci
npm run build
cd ../../..
cargo build -p omgcode-desktop --locked
```

Without `ui/dist`, Cargo fails with a message that contains:

```text
proc macro panicked ... The `frontendDist` configuration is set to "ui/dist"
but this path doesn't exist
```

The frontend needs Node 24. A C compiler is needed for the bundled SQLite. On
Linux, the Tauri build also needs the WebKitGTK development packages listed in
[platform support](platform-support.md#desktop-shell).

Launch:

```text
omgcode-desktop [--data-dir <path>] [--endpoint <url> | --provider-profile <name>]
                [--stream <on|off>]
```

| Argument | Default | Meaning |
| --- | --- | --- |
| `--data-dir <path>` | The per-user OMGCode data directory | The application data root, the same one the CLI uses |
| `--endpoint <url>` | None: the connection chosen in the `settings` window, else `http://127.0.0.1:1234/v1` | The loopback model endpoint, fixed for the process. Not allowed with `--provider-profile` |
| `--provider-profile <name>` | None: as for `--endpoint`, with the token from `OMGCODE_LM_TOKEN` for the default endpoint | A recorded `lm_studio` or `ollama_local` provider profile that supplies the endpoint and, for `lm_studio`, the stored credential used as the server token, fixed for the process. Not allowed with `--endpoint` |
| `--stream <on\|off>` | `on` | Whether chat turns send streamed model requests and push their text to the window. `off` sends non-streaming requests. The `finished` event is still pushed |

An unknown argument, a missing value, a repeated flag, an empty value, a value
that starts with `--`, a `--stream` value other than `on` or `off`, or both
`--endpoint` and `--provider-profile` prints the usage text to stderr and exits with status 2. An invalid endpoint, an unusable data
root, or a service that cannot open prints `omgcode-desktop: <message>` to
stderr and exits with status 1.
With `--provider-profile`, the shell resolves the profile once at launch. The
profile's recorded endpoint becomes the endpoint of the process, and the shell
also resolves the credential once. An unknown profile, a profile of another
provider kind, a profile with no recorded endpoint, an unbound profile, or an
unreadable credential prints `omgcode-desktop: credential: <cause>: <text>` and
exits with status 1. Both kinds of failure happen before any window opens. A
normal close exits with status 0.

With neither `--endpoint` nor `--provider-profile`, the connection is not
fixed. Each chat turn resolves the active connection recorded in the
settings store when it starts: a profile chosen in the `settings` window
(ADR-0064), or, with none chosen, `http://127.0.0.1:1234/v1` and
`OMGCODE_LM_TOKEN`. An unusable selection fails the turn, not the launch, so
the `settings` window stays reachable to change it.

The command line and that recorded selection are the only configuration. The
shell reads no other environment variable and no configuration file for these
values. The local server token has two sources. For the default endpoint or
`--endpoint`, if `OMGCODE_LM_TOKEN` is set, the service reads it for each chat
turn. For a profile, from `--provider-profile` or chosen in settings, the
service reads the credential bound to it from protected OS storage for each
chat turn and never reads the variable; an `ollama_local` profile has no
credential and sends no token. The flag carries a profile name, not a secret.
The endpoint comes from the same source as the token. No webview receives the
token. The `main` window cannot choose or see the profile. The service caches nothing, so a rotated credential is used by
the next turn. An unreadable credential makes `chat_send` fail at once with a
`credential` error, and no turn thread starts. See
[stored credential use](provider-authentication.md#stored-credential-use-0300)
and [endpoint binding](provider-authentication.md#endpoint-binding-0310).

A Windows release build has no console window. Stderr is visible only when the
process is started with redirection.

Use a scratch `--data-dir` for development. The default is the real per-user
data root, which holds real sessions and workspace registrations.

Chat tools follow the workspace settings, as in the CLI. A command tool turn
runs a process through the trusted runner, which on Linux requires the process
to run inside a delegated cgroup v2 and refuses otherwise
([execution](execution.md)). That behaviour is inherited. On Linux the shell
prepares its cgroup before Tauri starts any WebKit process, and its desktop
entry starts it in a delegated scope; a failure is printed to stderr and the
shell still starts
([ADR-0153](adr/0153-prepare-the-linux-desktops-cgroup-before-it-starts-any-child.md)).
The shell on Linux has not been run in a delegated scope, so how it behaves
there is unverified.

## Windows and commands

The shell has three webview windows and 125 commands (53 in `main`, 3 in `approvals`, and 69 in `settings`). No other command exists.
No command accepts a host path. Sessions are addressed by UUID, workspaces by
their registered identifier, and approvals by identifier.

| Command | Window | Purpose |
| --- | --- | --- |
| `app_info` | main | Version, platform, and whether the build supports model tools |
| `session_tree` | main | List sessions grouped by workspace folder. The sessions of review workspaces are never in a group: they come in a separate `reviews` list, and each session carries `review` (`open`, `closed`, or `null`), read from the settings store (ADR-0144) |
| `session_search` | main | Search titles and transcript text |
| `session_transcript` | main | Read one page of a session transcript |
| `session_archive` | main | Archive an idle session |
| `session_restore` | main | Restore an archived session |
| `session_interrupt` | main | Close a session's unfinished turn as `operator_interrupted` |
| `workspace_list` | main | List the registered workspaces a session can be created in, with the names of the source control accounts each uses, and every recorded account by name and host (ADR-0183) |
| `workspace_account_select` | main | After a native confirmation, let the workspace a new session will start in use a recorded source control account, and return the names of the accounts it then uses; takes the workspace identifier and the account name (ADR-0183) |
| `session_setup` | main | Prepare a recorded provider choice and obtain its models and supported effort values for a new session |
| `session_create` | main | Create a session in a registered workspace and save its initial model choices; with `worktree`, first create a Git worktree of the workspace and create the session there, and with `fetch`, run one confined `git fetch origin` before that (ADR-0164) |
| `chat_defaults` | main | Return the endpoint the next turn uses and the saved or built-in chat preferences |
| `chat_models` | main | List the model ids a session's connection reports, for the composer's model choice; takes the session id |
| `chat_preferences_save` | main | Save the composer's own chat defaults: compaction threshold, auto-compact, and the send key (ADR-0080) |
| `session_skills` | main | List the names of the general skills enabled for a session's workspace; review skills are never listed, and a session that bound a review skill lists none (ADR-0142) |
| `session_context_breakdown` | main | Estimate each part of the session's next request and report recorded usage totals; takes the session id and reads the journal without sending or recording anything (ADR-0087, ADR-0121) |
| `session_context` | main | Report whether a session's workspace is registered and the Git branch it has checked out, for display |
| `workspace_entries` | main | List the names and kinds in one directory of a session's registered workspace, for the Files tab; takes the session id and relative name components; for a review session it lists the review's folder the same way and refuses a closed review with `review_closed` (ADR-0083, ADR-0144) |
| `workspace_file_view` | main | Return one file of a session's workspace or open review folder as text, at most 1 MiB, or say it is binary or too large; takes the session id and relative name components (ADR-0155) |
| `workspace_file_handlers` | main | List the installed applications that can open one file of a session's workspace, as names and identifiers; starts nothing, and a review folder gets none and a note (ADR-0155) |
| `workspace_file_diff` | main | Compare one file of a session's registered workspace, by line, with its version in the workspace's `HEAD` commit, read in process by `gix` with no program run; returns both texts, at most 1 MiB each, and runs of same, removed, and added lines, or a state; takes the session id and relative name components (ADR-0160) |
| `workspace_file_open_with` | main | Open one file of a session's workspace in one listed application after a native confirmation that names the application, its program, and the file; takes the session id, the name components, and the handler identifier, never a program (ADR-0155) |
| `session_processes` | main | List a session's model command-tool calls, newest first, at most 100, read-only (ADR-0086) |
| `session_web_audit` | main | List a session's `web_fetch` calls and every model action marked `after_web_content`, newest first, at most 100, read-only (ADR-0098) |
| `terminal_open` | main | Start the operator's shell in the session's workspace folder after a native confirmation, and push its output through a channel; takes the session id, columns, and rows, never a program or a folder; a review session has no terminal (`terminal_unavailable`) (ADR-0124, ADR-0144) |
| `terminal_input` | main | Send the operator's keystrokes or paste to a terminal, at most 64 KiB (ADR-0124) |
| `terminal_resize` | main | Change a terminal's columns and rows within 2 to 500 and 1 to 200 (ADR-0124) |
| `terminal_ack` | main | Tell a terminal how many bytes of its output the screen has parsed, so it may send more; at 1 MiB sent and unacknowledged it stops reading the shell. An unknown terminal is not an error (ADR-0124) |
| `terminal_close` | main | Hang up a terminal and end its shell if it stays; closing a closed terminal is not an error (ADR-0124) |
| `review_skills` | main | List the enabled review skills a review can bind, by name and description, for **New Review**; a general skill is never listed (ADR-0142, ADR-0144) |
| `review_start` | main | Start a review on its own thread and answer at once with an operation identifier; takes the pasted address, a review skill name, and an optional provider choice prepared by `session_setup`, never a host, a token, or a path. Rust parses the address against the recorded hosts, fetches, and records the review. At most two starts run (`busy`). It shows no dialog: the host's token was confirmed for its one origin when the host was added (ADR-0144) |
| `review_progress` | main | Where a start stands: `running` with its phase and counts, `done` with the new session, `cancelled`, or `failed` with a stable code and a fixed text that never repeats the address or a host's words (ADR-0144) |
| `review_cancel` | main | Ask a running start to stop and report where it stands; a start that has ended is unchanged (ADR-0144) |
| `review_info` | main | Read what a review session reviews: the host, repositories, number, commits, counts, the recorded PR context text, and, for an open review whose `review.json` is still the manifest it started with, the title, author, and state. Every text is escaped for display; `busy` while a turn runs (ADR-0144) |
| `review_remove` | main | Close a review and delete its folder after a native confirmation that says the folder and scratch files are deleted and the session is kept: the settings record closes first, running turns are cancelled and waited for, the folder is deleted only if it is still the recorded one, and the session's journal records `review.closed`. A review that stayed closed with its folder asks again; `code` is `review_removal_incomplete` when the folder or a ledger file is left (ADR-0144). The one-change-at-a-time flag is taken after the confirmation, for the closing record only (a start that needs it is not held up by the dialog), and the command waits ten seconds for a change that is running, then fails with `settings_change_running` and changes nothing |
| `workspace_git_status` | main | Report the Git branch and a bounded list of changed paths for a session's registered workspace, read in process by `gix` with no program run (ADR-0085); takes the session id |
| `connection_status` | main | Return a session's connection, where it comes from, its model, its reasoning effort and the efforts its connection takes, and the connections that may be chosen; takes the session id or `null` |
| `connection_select` | main | Request the default or a recorded profile, a Claude Code connection included (ADR-0111), as one session's provider; Rust shows a native confirmation |
| `session_model_select` | main | Record the model chosen for one session; no dialog |
| `session_effort_select` | main | Record the reasoning effort chosen for one session, or no effort (Default) for `null`; no dialog; an effort the session's connection does not take is refused; `null` is accepted on any connection (ADR-0102) |
| `chat_send` | main | Start one chat turn on a supervised thread |
| `chat_status` | main | Report the state and outcome of a session's turn |
| `chat_cancel` | main | Request cooperative cancellation of a running turn |
| `chat_subscribe` | main | Subscribe a caller-created channel to chat events |
| `approvals_summary` | main | Return the advisory count of pending approvals |
| `approvals_show_window` | main | Show the existing approvals window |
| `settings_show_window` | main | Clear the settings window's workspace scope and show the existing settings window |
| `settings_show_workspace` | main | Scope the settings window to a session's registered workspace, then show it |
| `approvals_list` | approvals | List pending approvals and recent decisions |
| `approval_detail` | approvals | Review one approval and obtain a review token |
| `approval_decide` | approvals | Approve or deny one approval, or, with `allow_host`, approve a web fetch and add its exact host to the workspace's allowlist after a native confirmation (ADR-0110) |
| `settings_overview` | settings | Return the trusted configuration, creating an empty settings store when none exists |
| `settings_save_chat_defaults` | settings | Save the chat budgets and the global custom instructions; no dialog (ADR-0080) |
| `settings_set_git_identity` | settings | Record the application's Git commit identity, a name and an email that core validates, with the revision the window read; no dialog, because it grants nothing (ADR-0134) |
| `settings_clear_git_identity` | settings | Remove the Git commit identity; no dialog (ADR-0134) |
| `settings_finish_setup` | settings | Record that the first-run setup guide is finished or skipped; no arguments and no dialog, because it grants nothing (ADR-0152) |
| `settings_updates` | settings | The update check's switch and last result; contacts nothing ([Updates](#updates), ADR-0162) |
| `settings_set_update_check` | settings | Turn **Check for updates** on or off; takes `enabled`, opens no dialog, and contacts nothing (ADR-0162) |
| `settings_check_for_updates` | settings | **Check now**: ask GitHub at once and show a dismissed notice again; `update_check_off` while the check is off, `busy` while a check or download runs (ADR-0162) |
| `settings_memories` | settings | The **Memories** page: the two memory switches, the workspaces a memory can belong to, and every saved memory; reads the memory store, no dialog (ADR-0169) |
| `settings_memory_add` | settings | Save a memory the operator typed: `scope`, `workspace_id` (a registered workspace that is neither a worktree nor a review, or `null` for global), `text`, `enabled`, and `always`; no dialog (ADR-0169) |
| `settings_memory_update` | settings | Replace one memory's scope, text, and switches; takes its `id` and the `revision` the page showed, and answers `memory_conflict` when it changed since; no dialog (ADR-0169) |
| `settings_memory_delete` | settings | Delete one memory by `id` and `revision`, after the page's own in-row confirmation; no native dialog (ADR-0169) |
| `settings_memory_preview` | settings | The editor's draft (`text`, at most four times the 2,048-byte limit) as the list would show it: `display_text` from core's `display_safe`. Reads and writes nothing; **Save** waits for the preview of the current draft (ADR-0169) |
| `settings_set_memory_switches` | settings | Set **Send saved memories** (`use_memories`), **Let models propose memories** (`proposals`), or both; a switch not given is kept, and every memory is kept (ADR-0169) |
| `update_check` | main | The update check's result, after a request to GitHub when the check is on and the last one started six hours ago or more (ADR-0162) |
| `update_download` | main | Save one package of a newer release where a native save dialog says, after its size and SHA-256 check out; takes the package name from the last result, never a URL or path, and answers with the file name and digest only (ADR-0162) |
| `update_dismiss` | main | Hide the notice for the version the check found; takes that version (ADR-0162) |
| `worktree_offer` | main | The folder and branch of an archived session's worktree that may be removed, or `null`; read-only, no dialog (ADR-0164) |
| `worktree_remove` | main | Remove an archived session's worktree after a native confirmation that names its folder and branch; takes the session id and `delete_branch`, never a path, and answers with what became of the branch (ADR-0164) |
| `settings_set_workspace_instructions` | settings | Replace one registered workspace's custom instructions; empty removes them; no dialog (ADR-0080) |
| `settings_choose_root` | settings | Choose the development root in a native folder dialog, after a native confirmation |
| `settings_choose_worktree_root` | settings | Choose the folder that holds session worktrees in a native folder dialog, after a native confirmation (ADR-0164) |
| `settings_reset_worktree_root` | settings | Forget the chosen worktree root, so new worktrees use `<development root>/.worktrees`; no dialog (ADR-0164) |
| `settings_register_workspace` | settings | Register a folder below the root, chosen in a native dialog, after a native confirmation; on Windows the confirmation also says the workspace's sandbox gets read and write on the folder, which registering grants (ADR-0107) |
| `settings_set_permissions` | settings | Set one workspace's preferences and per-tool write limits; no confirmation, in either direction (ADR-0115) |
| `settings_choose_package_cache` | settings | Choose one workspace's package cache root in a native dialog, after a native confirmation |
| `settings_clear_package_cache` | settings | Clear one workspace's package cache root; files stay in place |
| `settings_add_web_fetch_host` | settings | Add one host pattern to a workspace's `web_fetch` allowlist after a native confirmation that names the folder and the canonical pattern (ADR-0098) |
| `settings_remove_web_fetch_host` | settings | Remove one host pattern from a workspace's `web_fetch` allowlist after a native confirmation (ADR-0098) |
| `settings_add_granted_folder` | settings | Grant a workspace one folder outside it: the workspace, `read`, `write`, `execute`, and the revision; Rust opens a native folder dialog, then a native confirmation that names the workspace folder, the folder, and the operations and, on Windows for `execute`, says the folder's permissions change for the workspace's sandbox. No path or name is sent (ADR-0118) |
| `settings_set_granted_folder_access` | settings | Replace the operations one granted folder allows, by its identifier, three flags, and the revision. Ticking an operation is confirmed natively; clearing operations is not, and the runs that lost access are stopped. Flags equal to the recorded ones record nothing (ADR-0118) |
| `settings_remove_granted_folder` | settings | Remove one granted folder by its identifier and the revision, with no dialog, and stop the runs that held it. The folder and its files are untouched (ADR-0118) |
| `settings_unregister_workspace` | settings | Remove one workspace's registration after a native confirmation that names its folder and the container grants revoked first; its settings and instructions file go, its files and sessions stay (ADR-0081, ADR-0107) |
| `settings_select_connection` | settings | Choose the default or a recorded profile with an endpoint (a hosted one also needs a bound credential) as the model connection, after a native confirmation |
| `settings_add_connection` | settings | Record an `lm_studio` or `ollama_local` profile with a loopback endpoint and no credential, a named hosted profile with its fixed endpoint and a write-only API key, or an `openai_compatible` profile with a typed HTTPS endpoint and a write-only API key (ADR-0092) |
| `settings_set_api_key` | settings | Replace the stored API key of a hosted `api_key` profile; the key is write-only and no dialog is shown |
| `settings_remove_connection` | settings | Remove a provider profile; one with a stored API key, or the active one, needs a native confirmation, and the key is deleted with the profile; a removed Claude Code connection's running turns end first, within 30 seconds (ADR-0109) |
| `settings_add_claude_code` | settings | Add a Claude Code connection by name: Rust finds the `claude` program, or opens a native file dialog when none is found, creates a new empty sign-in folder, core checks both, a native confirmation names them, and on Windows core grants the four folders and Claude's own sign-in starts in a console window (ADR-0111) |
| `settings_grant_claude_code` | settings | Windows only. Grant a Claude Code connection's AppContainer its program, sign-in, runtime, and relay folders after a native confirmation that names all four (ADR-0111) |
| `settings_revoke_claude_code` | settings | Revoke every grant of a Claude Code connection and delete its AppContainer profile after a native confirmation; its running turns end first, within 30 seconds (ADR-0111) |
| `settings_sign_in_chatgpt` | settings | After a native confirmation, sign a connection in with ChatGPT, recording an `openai` subscription profile first when the name has none; Rust opens the browser and waits at most five minutes (ADR-0093) |
| `settings_cancel_chatgpt_sign_in` | settings | End the running ChatGPT sign-in's or sign-out's wait; takes nothing and grants nothing |
| `settings_chatgpt_sign_in_address` | settings | Return the running ChatGPT sign-in's authorization address, or `null` before its browser step begins or when none runs, so the window can show it for pasting into a browser; takes nothing, grants nothing, and returns only an OpenAI sign-in address (ADR-0127) |
| `settings_sign_out_chatgpt` | settings | After a native confirmation, revoke a ChatGPT session once, record the sign-out, and delete its tokens; reports whether OpenAI confirmed the revocation |
| `settings_clear_scope` | settings | Clear the window's workspace scope and return the unscoped overview |
| `settings_repair_data_folder` | settings | Remove the data folder's extra grants, listed by Rust, after a native confirmation that names each account (ADR-0073) |
| `settings_import_skill` | settings | Import a skill folder, chosen in a native dialog, through core as `omgcode skills add` does; the skill arrives disabled and no confirmation follows (ADR-0082) |
| `settings_import_review_skill` | settings | Import a review skill folder, chosen in a native dialog, with purpose `review`, as `omgcode skills add --purpose review` does; it arrives disabled and no confirmation follows (ADR-0142) |
| `settings_add_review_host` | settings | Record a source control account with a pasted token and store the token. Rust checks the name, kind, base URL, organization, optional Git `username`, and token before any dialog; a native confirmation then names the kind, the one REST origin the token is sent to, and that PR files are downloaded from there. The token is typed once into a write-only field and never returned (ADR-0143, ADR-0149) |
| `settings_set_review_host_token` | settings | Replace an account's token, or change a GCM login to a token, with an optional `username`: store the new item, record the binding, then delete the old item. It shows no dialog, because the token goes only to the origin the account already records; a failure to delete the old item is `credential_orphaned` (ADR-0143, ADR-0149) |
| `settings_log_in_source_control` | settings | Add an account (`name`, `kind`, `base_url`, `organization`, optional `username`) through Git Credential Manager: Rust checks the fields and finds and checks GCM before any dialog, asks a native confirmation that names the kind, the REST origin, and GCM, then runs GCM outside the sandbox, with no lock held, for up to 10 minutes, and records the username GCM returns; no token reaches the window or the journal (ADR-0149) |
| `settings_log_in_source_control_again` | settings | Log a recorded account in through GCM again after a native confirmation: GCM first forgets its saved login for that username, and a token account becomes a GCM login and its token is deleted (ADR-0149) |
| `settings_cancel_source_control_log_in` | settings | Stop the running GCM login, also while its confirmation is open; with none running it does nothing (ADR-0149) |
| `settings_remove_review_host` | settings | Remove a review host after a native confirmation that says its token is deleted and how many reviews it closes: the removal is recorded first, then the reviews close, then the native item is deleted (ADR-0143) |
| `settings_sign_in_github` | settings | Sign a review host in with GitHub through the operator's OAuth app (`name`, `client_id`): Rust checks both, asks a native confirmation that names GitHub, the `repo` scope, what then acts with the token, and the revoke page, then runs GitHub's device flow, opens only `https://github.com/login/device` (a browser that does not open leaves the code for the operator to enter by hand), and records the token as the host's, adding a `github` host when none has the name (ADR-0148) |
| `settings_cancel_github_sign_in` | settings | Cancel the running GitHub sign-in, also while its confirmation is open; with none running it does nothing (ADR-0148) |
| `settings_github_sign_in_code` | settings | Return the running GitHub sign-in's user code and `https://github.com/login/device`, or `null`s before GitHub issued the code or when none runs; the device code and tokens stay in Rust (ADR-0148) |
| `settings_set_skill_state` | settings | Set a skill's application setting or one workspace's override (`enabled`, `disabled`, `inherit`); a change that leaves it enabled needs a native confirmation that names it (ADR-0082); a review skill takes only the application setting (`review_skill_application_only`, ADR-0142) |
| `settings_remove_skill` | settings | Remove a skill and delete its stored copy after a native confirmation that names it; the source folder is kept (ADR-0082) |
| `settings_update_skill` | settings | Replace a skill with a new copy of its folder, chosen in a native dialog, as `omgcode skills update` does; it keeps its purpose and settings, and an enabled skill first needs a native confirmation that names it and the folder (ADR-0168) |
| `settings_add_toolchain_profile` | settings | Open a native folder dialog for each read-only root and `PATH` entry, then, after a native confirmation that lists them and the variable names, record a toolchain profile as `workspace profile-add` does (ADR-0088) |
| `settings_remove_toolchain_profile` | settings | Remove a toolchain profile after a native confirmation that names each workspace it is assigned to and the grants revoked there; the runs the settings then withdraw are stopped (ADR-0088, ADR-0107) |
| `settings_assign_toolchain_profile` | settings | Assign a toolchain profile to one workspace after a native confirmation that names the workspace, the profile, each folder the workspace's container is granted read and execute, and the folders it cannot grant (ADR-0107) |
| `settings_unassign_toolchain_profile` | settings | End one assignment after a native confirmation that names the grants it revokes and says the workspace's runs stop (ADR-0107) |
| `settings_select_source_control_account` | settings | Let a workspace's `git` and `gh` use a source control account (`workspace_id`, `account`) after a native confirmation that names the workspace folder and the account and says which commands then get its token and network access; a selected account of the same host is replaced and its runs stopped. Names only, no token reaches the window (ADR-0149) |
| `settings_deselect_source_control_account` | settings | End that selection with no dialog, because it narrows access; the runs that used it are stopped (ADR-0149) |
| `settings_add_package_profile` | settings | Record a package-network profile (configuration only) after a native confirmation that lists the origins core parsed (ADR-0088) |
| `settings_remove_package_profile` | settings | Remove a package-network profile, which also unbinds and deletes the credentials bound to its origins, after a native confirmation (ADR-0088) |
| `settings_grant_container_folder` | settings | Windows only. Open a native folder dialog and, after a native confirmation that names the workspace, folder, and access and says the folder's access-control list changes, grant it to the workspace's container (ADR-0088) |
| `settings_revoke_container_grant` | settings | Windows only. Revoke one recorded grant after a native confirmation and stop the workspace's earlier runs (ADR-0088) |
| `settings_grant_git_worker_folder` | settings | Windows only. Open no folder dialog: while the workspace's sandbox cannot read the folder of the `omgcode` executable beside the desktop application, and unless that folder is a drive root or the home folder or one of its ancestors, grant it read and execute to the workspace's container after a native confirmation that names the workspace and the folder and says everything in it becomes readable, so the Git worker can start; the grant is bound to the folder's identity captured before the confirmation, and a folder put at the same path meanwhile is refused (ADR-0139) |
| `settings_repair_access` | settings | Windows only. Send the revision only. Core plans which sandbox grants no longer work and which ones every workspace, session worktree, and Claude Code connection needs now; one native confirmation names each folder, and core refuses a plan that changed meanwhile. Stop the runs and turns that lose a grant, and grant a connection again only after its turns ended. `nothing_to_repair` when nothing would change, which names each folder left alone, `access_repair_incomplete` when a step failed (ADR-0181) |
| `settings_discover_toolchains` | settings | Read the standard install folders and the operator's `PATH` and return toolchain profile proposals with core's refusal reason for each; with a workspace, on Windows, each root's container access. Runs no program and records nothing (ADR-0103) |
| `settings_add_discovered_profiles` | settings | Discover again and, after one native confirmation that lists every root, `PATH` entry, and variable, record the proposals whose digests the window sent as `workspace profile-add` does; with a workspace, also assign them to it, granting on Windows the folders its container needs, named in the same confirmation (ADR-0103, ADR-0107) |

`main` shows the session tree, search, transcripts, and chat. It renders
transcript text. `approvals` lists approval records, shows the reviewed
request, and holds the only decision controls. It starts hidden and never
renders transcript content. `settings` shows the read-only configuration
view. It starts hidden, never renders transcript text, tool output, or a
skill's description or body, and has no decision control. Closing
`approvals` or `settings` hides it. Closing `main` hides every window, runs a
bounded shutdown, and exits.

## Appearance

Since 0.45.0 ([ADR-0065](adr/0065-redesign-the-desktop-windows-with-one-dark-theme-and-split-layouts.md))
every window uses one dark theme defined in `ui/src/styles/tokens.css`:
near-black greys with an orange accent, and `color-scheme: dark`. Since 0.61.0
([ADR-0095](adr/0095-use-the-omg-software-palette-and-omgcode-icons-in-the-desktop.md))
those are the OMG Software brand colours: neutral greys around charcoal
`#151515` and switch orange `#ff761f`, with charcoal text on orange. There is
no light theme. Rust opens each window with the same background colour, and a
unit test keeps it equal to `--bg`, so a window does not flash white before
its page paints. Native folder and confirmation dialogs follow the operating
system's theme.

- **Brand.** The sessions panel, the `settings` navigation, and the
  `approvals` header lead their heading with the OMGCode knob, an SVG built
  through the DOM from one fixed path and hidden from assistive technology.
  It is 18 pixels in the sessions panel, where **New session** must fit
  beside it at the default width, and 24 pixels in the other two windows
  (ADR-0136, ADR-0137). The app icons in `crates/omgcode-desktop/icons/` are the
  OMGCode project icons.

- **Orange marks action.** It is used for primary buttons, focus, selection,
  and "waiting for you", never for a permission at Allow. A permission control
  draws Deny muted, Prompt outlined in orange, and Allow solid neutral, and
  every state also shows its word.
- **Contrast.** `tests/tokens.test.ts` checks that each text colour reaches
  WCAG AA (4.5:1) on every surface, that text on tinted and filled backgrounds
  reaches 4.5:1, and that control borders and the focus colour reach 3:1 on
  the page and panel surfaces. It checks token pairs, not every rendered
  combination.
- **Shared components.** `ui/src/ui/` holds a segmented control (radio-group
  semantics: one tab stop, arrow keys move, Space or Enter chooses), a tab
  strip (tablist semantics: arrow keys select), a `<details>` popover that
  closes on Escape or a click outside it, and a splitter (see
  [section dividers](#section-dividers)). They import no IPC code, so every
  bundle can use them. The segmented control never changes itself; its window
  draws it again from the state the core returns.
- **Cards design.** Since ADR-0137 the `main` and `approvals` windows use the
  `settings` window's "Cards" design (ADR-0136): rounded cards on the window
  background with uppercase grey headings, an orange uppercase eyebrow over a
  page title, decorative icon tiles, darker inset panels, navigation rows led
  by an icon, and the outlined switch, a native checkbox with
  `appearance: none` whose label, keys, and change event are unchanged. The
  segmented control is a darker tray of separate rounded choices in every
  window. Uppercase applies only to fixed text the window writes: a workspace
  folder, a session title, and other recorded text keep their case.
  `ui/src/ui/cards.ts` builds the headers, tiles, cards, and navigation rows
  from elements and text nodes, and `ui/src/styles/cards.css` holds their
  rules; each window stylesheet imports it after `tokens.css` and before its
  own rules. The design adds no colour token and no style write, and changes
  no control, command, request field, confirmation, or keyboard behaviour.
- **Window sizes.** `main` opens at 1200 by 800 pixels with a minimum of 800
  by 560. `approvals` and `settings` open at 960 by 720 with a minimum of 600
  by 480, wide enough for their two columns.

The `main` window is laid out as follows.

- **Columns.** The sessions panel, the conversation, and the right-hand panel,
  with a one-pixel separator between each pair (ADR-0072). A separator is a
  focusable window splitter: drag it, or use the arrow keys (16 pixels, 64
  with Shift), Home and End for the limits, and Enter or a double click to
  collapse or expand its panel. Dragging a panel more than 80 pixels below
  its minimum collapses it. The sessions panel is 200 to 480 pixels and opens
  at 260; the right-hand panel is at least 240, opens at 360, and starts
  collapsed. Since ADR-0160 it has no maximum of its own: only the
  conversation's minimum and the sessions panel's width, or its rail, bound
  it. Neither may take the conversation below 360 pixels: when the
  window narrows the terminal panel gives way first. A panel dragged or keyed
  wider grows into the other, which narrows down to its minimum; a panel
  expanding from its rail takes the free room first. When both minimums do not fit,
  as at the 800-pixel minimum window width, the other panel collapses to its
  rail (on narrowing, the terminal panel first) and stays collapsed until the
  operator expands it. Widths and collapsed
  states last until the window closes. The shell's two width properties are
  written through `ui/src/ui/size_property.ts`, the frontend's only style
  write (ADR-0101).
- **Conversation header.** An orange **Session** eyebrow sits over the title
  (ADR-0137). The title clamps to two lines and the workspace folder to one.
  Each carries its full text, neutralised, as a `title` tooltip; there is no
  separate disclosure that repeats them. With no session open, the pane shows
  a large sessions tile over its one line of text.
- **Session header actions.** **Archive** and **Restore** are icon buttons
  named in their tooltip and accessible name; **Interrupt**, **Confirm
  interrupt**, **Keep**, and **Cancel** stay text buttons.
- **Collapsed panels.** A collapsed panel is a 44-pixel rail of icon buttons,
  each with an accessible name and a tooltip. The sessions rail holds Expand,
  **New session**, Search, Sessions, **Approvals** with the waiting count, and
  **Settings**; Search and Sessions expand the panel and focus the search box
  or the open session. The right-hand rail holds one icon per tab, each
  expanding the panel on its tab, and, at its bottom, a **Model** icon button
  that expands the panel to the model box (ADR-0089).
- **Right-hand panel.** Tabs, a scrolling content area, and a fixed footer;
  see [right-hand panel](#right-hand-panel). The Terminal tab is the operator's
  shell (ADR-0124); see [Terminal tab](#terminal-tab).
- **Sidebar.** A title row with **New session**, **New Review**, and a collapse
  button, then the search field with a **View** menu beside it. The menu holds Active or
  Archived as a segmented control, the sort field, and the direction toggle.
  The session tree follows, with quiet group labels, a chevron that turns
  when a group is collapsed (ADR-0137; it was a `+` or `-` sign), and an
  accent bar on the open session. Each session row is one line: the title, shortened with an
  ellipsis when it does not fit, then any status chip, then a muted age of the
  last update at the right ("now", "5m", "3h", "2d", "4w", then a short date;
  a missing or unreadable time reads "unknown"). The ages are drawn again in
  place every 30 seconds, and the timer stops when the panel is disposed. A
  row's tooltip holds the full title and the full update time. A group label
  is also one line, with a **New session in <folder>** icon button before its
  session count that opens the new-session dialog with the workspace showing
  that folder selected, or says that the folder is not a registered workspace
  or that more than one workspace shows its text (ADR-0130). An unreadable session adds its reason as a second
  line. A **Reviews** section follows the workspace groups, collapsible like a
  group, and lists the review sessions, open and closed, under one fixed
  folder label, never a path; a closed review's row says so. Search hits keep their own layout. **Approvals**, with the pending-count badge, and **Settings**
  are navigation rows at the bottom, each led by an icon, drawn like the
  `settings` navigation (ADR-0137). At the panel's 200-pixel minimum the
  search field narrows so that the **View** menu stays inside the panel.
- **Status bar.** The workspace, the branch, and an approvals segment.
  It has no model or provider control and shows no connection message
  (ADR-0084). The segment reads "N approvals waiting" with a
  **Review** button while the advisory count is above zero, and is hidden at
  zero. **Review** and the sidebar row only call `approvals_show_window`;
  Rust also shows the window when a turn starts waiting (ADR-0105). The
  notice line above the status bar now only reports a failure to open a
  window, with **Dismiss**; the earlier "An approval is waiting." banner is
  gone.
- **Transcript.** Every entry is centred and takes 96% of the transcript's
  available width, so it follows the window and the panels (ADR-0074).
  Operator messages and live and recorded replies use that width, with
  left-aligned text. A reply sits in a response block one shade lighter than
  the transcript. A recorded reply is
  rendered as a Markdown subset (ADR-0067): paragraphs, headings, rules, block
  quotes, nested lists, tables, inline code, strong, emphasis, and
  strikethrough. A fenced code block is a darker monospace block with its
  language label and a **Copy** button that writes the block's shown text to
  the clipboard. Links and images are inert text that show their destination.
  A reply over 100,000 UTF-16 code units is shown as plain text. A reply is
  labelled with the model id from its turn's request manifest, or "Assistant"
  when none is loaded (ADR-0068). Its header holds three icon buttons, left of
  the time (ADR-0137; they were under the reply before), each named
  in its tooltip and accessible name (ADR-0080): **Copy Markdown** copies the
  recorded text, **Copy text** copies the rendered reply without Markdown
  symbols, and **Copy image** copies a PNG of the whole reply without its
  buttons. After a click a tick or a cross replaces the icon, and the
  tooltip says "Copied" or "Copy failed", for 1.5 seconds. The image is repainted on a canvas from the computed layout and bounded at
  8,192 pixels on a side, 4096 × 4096 in area, and 50,000 text runs. Each
  writes to the clipboard on a click and nothing reads it. Your prompt has the
  same three buttons in its header, in a group named **Prompt actions**
  (ADR-0117); it is shown as typed, not as Markdown, so its first two buttons
  copy the same text. A prompt's or a reply's buttons show only while the
  pointer is over its card or focus is inside it; they are hidden by opacity
  alone, so they stay in the tab order and tabbing to one shows them, and a
  device that cannot hover shows them always. Each tool call card has them at the end of its body, in a
  group named **Tool call actions**, so they show while the card is open (a
  click on the summary only opens or closes it). **Copy Markdown** writes a
  heading with the tool, the arguments and the output each in a code fence
  longer than any run of backticks inside it, and the result; **Copy text**
  writes the tool and its arguments, the output, and the result row without
  Markdown symbols, with one final newline dropped from each part; **Copy
  image** paints the open card without its buttons. A part the call does not
  have, such as a request on an unloaded page, is left out. Both texts are
  built from the recorded entries, so they do not depend on whether a card is
  open. A run of tool
  activity is one card, closed until the operator opens it (ADR-0112), so the
  calls do not come between a prompt and its reply. A run starts at a tool
  request, a tool result, or the output a tool returned (a message whose role
  is `tool`) and continues through further ones and the request manifests
  between them; a message from the assistant or the operator, a turn note, or
  any other entry ends it, and a manifest after the last call stays outside.
  The order of entries never changes, so a model that speaks between calls
  gives one card on each side of its message. The summary shows the number of
  calls, up to four distinct tool names and a count of the rest, and, when any
  call failed or was denied, how many did not succeed, so a closed card hides
  no problem. Inside, each call is its own closed card (ADR-0116): the
  entries of one call are found by their call identifier, wherever they sit,
  and shown together at the place of the call's first entry. The call card's
  summary shows the tool name, a one-line preview of its arguments (whitespace
  collapsed, cut at 160 UTF-16 code units without splitting a surrogate pair),
  and the outcome, in red when the call failed or was denied; opening it shows
  the full arguments, the output the model was shown, in a block of at most
  240 pixels that scrolls, and the result as a compact muted row. Turn notes,
  the request manifest, and archive or restore notes are thin divider lines. A
  call's entries can be on different pages; a card is built from the entries
  loaded, so a result or output whose request is on an unloaded page still
  forms a card, and **Load more** joins them. Opening a search hit that is
  inside a closed card opens that card, the call card around it, and the hit
  itself when it is a call. Nothing is stored: a reload closes every card.
- **Composer.** A movable top line that sets the message box's height
  (see [section dividers](#section-dividers)), a turn activity indicator, the
  message box, then one toolbar on the right. Since version 0.104.0 the
  indicator shows while the open session's turn runs: three dots that pulse
  in turn and the text "Working…", or "Cancelling…" with grey dots after a
  cancel request until the turn ends. It is a `role="status"` live region;
  the dots are hidden from assistive technology and stay still when the
  system asks for reduced motion. It shows only that the turn has not ended.
  It does not say whether the model, a tool call, or an approval is the wait
  (see "No waiting marker" below). Left to
  right the toolbar holds the byte counter, a **Skills** icon button
  (a puzzle piece) that opens the skills menu, hidden when no skill is
  enabled, a **Chat settings** icon button (a gear) that opens the chat
  settings menu, the **Workspace settings** icon button (see "Settings
  window"), the reason **Send** is disabled (such as "A turn is running.",
  wrapping when long), **Cancel**, and **Send**. Each menu button is named
  and tooltipped by `aria-label` and `title`, and reports `aria-expanded` and
  `aria-controls`.
  The Skills tooltip is "Skills for this turn", or "Skills for this turn (n
  selected)" when n skills are chosen, and a small badge with n shows on the
  button then (hidden from assistive technology). The gear is distinct from the
  three-slider **Settings** icon. The chat settings menu holds the read-only
  endpoint, **Auto-compact**, the compaction slider, **Enter to send**, and
  **Save as defaults**; **Auto-compact** and **Enter to send** draw as the
  outlined switch (ADR-0137). Panels open upward and end at the toolbar's
  right edge.
  The counter appears only above 80% of the
  message limit or when the message is over it. The composer holds no
  provider or model control since ADR-0089: a send reads the chosen model
  from the model box and the endpoint from the shared connection.
- **No waiting marker.** The `main` window cannot tell which session an
  approval belongs to: `chat_status`, the chat events, and `approvals_summary`
  carry no such signal, and the approval detail is not available to its
  bundle. It therefore shows only the advisory count.

### Section dividers

Since 0.66.0
([ADR-0101](adr/0101-make-every-section-divider-movable.md)) every line
between two sections of content moves. The `main` window's columns use the
separators described above, which also collapse. Every other divider is built
by `ui/src/ui/splitter.ts`, sizes one section against one neighbour, and
never collapses either:

| Window | Section | Neighbour | Pixels | Starts at | Neighbour keeps |
| --- | --- | --- | --- | --- | --- |
| `approvals` | Queue width | Review pane | 200 to 640 | 300 | 280 |
| `approvals`, under 720 wide | Queue height | Review pane | 96 to 640 | 240 | 160 |
| `settings` | Section list width | Content | 150 to 420 | 220 (190 before ADR-0136) | 320 |
| `main` | Message box height | Transcript | 64 to 1200 | three rows | 120 |
| `main` | Right-hand panel footer height | Tab content | 48 to 720 | its content | 96 |

- **Use.** Drag the line, or focus it and use the arrow keys along its
  movement (16 pixels, 64 with Shift), Home for the section's minimum, and End
  for the largest size its neighbour allows. A double click restores the
  starting size, or the stylesheet's own size for the message box and the
  footer. Enter does nothing. A drag ends on release, even over another
  window. Only the pointer that starts a drag moves, ends, or restarts it;
  another pointer cannot take it over. Each line is a focusable `separator`
  with an accessible name ("Resize the approval list", "Resize the settings
  sections", "Resize the message box", "Resize the side panel footer"),
  `aria-controls`, `aria-orientation`, and its current, least, and greatest
  values.
- **Giving way.** The neighbour shrinks as the section grows, down to the
  size it keeps. When the window or the neighbour shrinks, the section
  narrows until the neighbour has that size again, even when the window
  shrinks past the neighbour in one step, and does not grow back by itself.
  This holds for a section still at its stylesheet size too, such as the
  footer at its content's height, which then keeps the narrowed size.
  A hidden section, such as the footer of a collapsed panel, keeps its size.
- **Orientation.** Below 720 pixels wide the `approvals` panes stack and the
  queue's divider turns horizontal; each orientation keeps its own size.
- **Where the lines are.** The message box's divider is the composer's top
  line, and it replaces the box's own resize grip. The footer's divider sits
  between the tab content and the model box; a footer shorter than the box
  scrolls. The `settings` divider hides with the section list when the
  window is scoped to one workspace.
- **Not dividers.** Headers, tab strips, toolbars, the status bar, the
  sidebar's two-button footer, and the review pane's sticky decision row hold
  fixed controls and do not move.
- **Not kept.** Sizes last until the window closes.

### Right-hand panel

The right-hand column (ADR-0072, ADR-0083) is one panel with tabs built by
`ui/src/main/side_panel.ts`. Its layout, resizing, and collapsing are those of
[the columns](#appearance). It holds:

- **A tab strip and a collapse button.** The strip follows the WAI-ARIA tabs
  pattern through `ui/src/ui/tabs.ts`: arrow keys move focus and select, and
  each tab controls a `tabpanel`. The selected tab is remembered until the
  window closes; no storage is used. The tabs are **Terminal**, **Files**,
  **Git**, **Processes**, **Web**, and **Context**. A new tab is one entry in the list `app.ts` gives
  `createSidePanel`: an id, a label, a rail icon, its content, an optional
  callback that says when it becomes visible or hidden, and an optional `fill`
  that gives the content the content area's whole height instead of its own
  (the Terminal tab).
- **A rail.** Collapsed, the panel shows one icon button per tab. A click
  expands the panel on that tab.
- **A scrolling content area** with the selected tab's content.
- **A fixed footer** under the content area, outside its scrolling and shown
  on every tab. The panel's API exposes it as `footer`. It holds the model
  box (ADR-0089). Since 0.66.0 the line above it moves, so the footer can be
  taller or shorter than the box, which then scrolls
  (see [section dividers](#section-dividers)).
- **The model box** (`ui/src/main/model_box.ts`, ADR-0089): a "Model" heading,
  the **Provider** dropdown, the **Model** dropdown with its **Refresh**
  button, the **Effort** dropdown (`ui/src/main/effort_select.ts`,
  ADR-0102), and the status notes (list status, off-machine warning, no
  effort setting, connection message, unreadable saved choices), stacked
  vertically. It does not scroll
  with the tab content and stays when the tab changes. A collapsed panel
  hides it, so the rail's **Model** icon button (named and tooltipped
  "Model") expands the panel. The controls are the ones ADR-0071 placed in
  the composer, over the same shared connection state, with the same
  commands, native confirmation, and disabled states: disabled while no
  session accepts a message or a turn runs. Only the place changed.

**Terminal tab.** The operator's own shell (ADR-0124), not a `panelTab` view: a
terminal keeps running while its tab is hidden or another session is open, so
the tab does not clear when hidden. See [Terminal tab](#terminal-tab).

**Git, Processes, Web, and Context tabs.** Each wraps one session view
(`createGitTab`, `createProcessesTab`, `createWebTab`, `createContextTab`) through
`ui/src/main/panel_tab.ts`, which reads only while the tab is visible: a
hidden or collapsed tab is cleared, so it reads nothing, polls nothing, and
keeps no stale data, and showing it again reads the open session afresh.
Opening a session passes it to every tab; a visible tab reads it at once.
When a turn settles, or the session tree changes after an action, the visible
tab reads again. The Processes tab's own two-second poll therefore runs only
while it is visible; the Web tab does not poll. See [Git status tab](#git-status-tab),
[Processes tab](#processes-tab), [Web tab](#web-tab), and [Context tab](#context-tab).

**Files tab.** A lazily expanded tree of the open session's workspace. It
loads nothing while the tab is hidden or collapsed. Opening a session clears
the tree and loads the workspace's top level once the tab is visible; opening
a folder lists just that folder, and opening it again lists it again. A
chevron shows each folder's state, **Refresh** lists the top level again and
keeps open folders open, and loading, empty, truncated, and error states are
text. A top level that failed to list keeps its error until the tab is shown
again, which lists it again. At most 5,000 rows are drawn across the open folders; closing a folder
drops its rows, and a listing that arrives after its folder closed is
discarded. A name that is not valid Unicode is shown
but its folder is not opened, nor is a folder Rust says it would not list
(too deep, or a name the path rules refuse), and a link or special entry is
shown but not opened. Names are text nodes, never markup. The tree shows names and kinds
only: no content, no size, no date. A file's own menu can show its content;
see [viewing and opening a file](#viewing-and-opening-a-file).

`workspace_entries` takes the session id and `path`, an array of relative name
components for the folder to list (empty lists the workspace). Rust finds the
workspace from the session's recorded, registered workspace; the webview never
supplies a host path. Each component must be non-empty, not `.` or `..`, free
of separators, NUL and the `.OMGCode` store name, at most 255 characters, and
at most 32 components are allowed. Rust takes the recorded folders while the
settings store is open and releases that lock before the listing touches the
file system. The listing goes through the platform
broker's directory handle, which does not follow links out of the workspace,
and returns at most 512 entries (the broker's bound) with a `truncated` flag,
directories first and then by name. Entries are `directory`, `file`, or `other`
(the broker does not tell a link from a special entry); a name that is not valid
Unicode is shown lossily with `lossy` set. Each entry's `openable` is true for
a directory or a file whose name, joined to the listed path, passes the
component checks above, and false for a link or special entry. The tab opens
no other folder, and offers the file menu only on an openable, non-lossy file
(ADR-0155). `.OMGCode` is hidden. The command
does not need the workspace's `read` preference, is not a model action, and is
not journaled; it needs a registered workspace and refuses an unregistered one
with `unknown_workspace`. It grants nothing: a listing never authorizes a
read, edit, or run.

**Review sessions.** A session whose `review` is `open` or `closed` offers three
tabs only (ADR-0144): **Files** (the review's folder through `workspace_entries`),
**Context**, and **PR context**, which exists for no other session. **Terminal**,
**Git**, **Processes**, and **Web** are not offered, the Terminal tab opens no
shell, and `terminal_open` refuses one. **PR context** calls `review_info` and shows the
host, the repositories, the number, the commits, the file counts by outcome, and the
recorded context message, every text as an inert text node. A closed review shows that its
pull request details are gone. A header above the transcript calls `review_info` for the
pull request's title, author, and state, and offers **Remove review…**, which calls
`review_remove` after Rust's native confirmation; a review that stayed closed with its
folder shows **Retry**. For an open review the header also says "Partial: N of M changed
files" and "Incomplete: K changed files without stored content" with the counts by
outcome, when the manifest records them. A `review_info` that answers `busy` shows the
loading line, not an error, and is asked again every second, at most 30 times, by the
header and by the **PR context** tab. The new-review dialog treats a `busy` answer of
`review_progress` the same way, because a start that has just finished can make the
session list busy for a moment; after 30 in a row it stops, shows the error, and says the
review may have been created.

## Session tree

The tree lists sessions from the derived index. Sessions are grouped by their
recorded workspace folder. A session whose journal records no workspace is
listed under `(unknown folder)`. Groups appear in the order their first session
appears in the sorted listing. A group identifier is the first 16 hexadecimal
characters of a SHA-256 over the recorded path encoding. It is an opaque key,
not a path.

- **Views.** Active or archived. A session whose archive state is unknown
  counts as active.
- **Sorting.** By updated time, created time, or title, ascending or
  descending. Titles sort by a Unicode-lowercased key.
- **Limit.** One listing returns at most 5,000 sessions. The response also
  carries the total for the view.
- **Skipped entries.** Discovery skips symbolic links and reparse points and
  counts other unexpected entries. The tree reports that count so the operator
  knows the listing is not a complete view of the directory.
- **Review sessions.** A session of a review workspace is listed in `reviews`,
  not in a group, open and closed, in the same sorted order and under the same
  limit (ADR-0144).
- **Placeholders.** A session with no recorded title shows a fixed
  placeholder by status: `(untitled session)` for `idle` and `turn_open`,
  `(session in use)` for `running` and `busy`, and `(unreadable session)` for
  `invalid`.

Each session has one of five statuses:

| Status | Meaning |
| --- | --- |
| `running` | A chat turn is running in this shell process |
| `invalid` | The journal failed validation. The tree shows a stable code and offers no transcript |
| `busy` | Another process holds the journal (Windows only, see below). The tree shows the last known metadata |
| `turn_open` | The journal records a turn that never finished |
| `idle` | Nothing is running and no turn is open |

The shell derives the status in that order: a turn running here wins, then
index state `invalid`, then `busy`, then an open turn, then `idle`.

`busy` is a Windows state. The writer lock is mandatory there, so inspection
cannot read a journal that a running writer holds, and it does not retry. On
Linux the writer lock is advisory, so inspection beside a live writer succeeds,
and a just-created empty journal can show as `invalid` until its first record
is written. That Linux behaviour is designed but has not been observed.

Archive, restore, and interrupt open the journal as the writer, apply one
change, and release it. Archive refuses a running session (`turn_running`) and
a session with an open turn (`turn_open`). Restore refuses a running session.
Interrupt records the failure code `operator_interrupted` for the open turn. It
starts no work and replays nothing. The trusted CLI offers the same
operations on an explicit journal path.

## Search

The index holds, for each session, its title and the text of user, assistant,
and tool messages and of compaction summaries.

Not indexed: tool-call arguments, request manifests, custom instructions, tool
outcomes, and failure codes. A search cannot find text that appears only
there.

Rules for a query:

- Search text is never query syntax. Each whitespace-separated term is quoted,
  the terms are combined with AND, and the last term is a prefix match.
- At most 256 characters and 16 terms. A query with more terms is refused, not
  truncated. A query with a NUL character is refused.
- A request returns at most 200 hits, ordered by relevance, then updated time,
  then session identifier, then sequence number.
- Hits carry a snippet of about 24 tokens. The snippet is returned as parts,
  each marked matched or not, so the interface never parses markers out of
  text. The two private-use code points that mark a match are replaced in the
  text before indexing, so a transcript cannot forge a highlight.
- Search covers the active or the archived view, not both at once.
- Only `ok` and `busy` index rows are searched. An `invalid` session has no
  searchable text.

The index is a cache that the shell refreshes before each listing and search.
See [session storage](session-storage.md#session-index) for its files and
limits.

## Transcript view

A transcript page returns entries after a given sequence number, at most 200
entries and at most 1 MiB of text per page, and always at least one entry. When
more remain, the response gives the last returned sequence number to continue
from.

Entry kinds: message, turn started, turn completed, turn failed, tool
requested, tool completed, request manifest, context compacted, session
archived, and session restored. A request manifest entry shows the model, the
prompt version, and tool names only. It never shows the base prompt or custom
instructions.

Reading a transcript uses the lock-free inspection path:

- A journal with bytes after its last line feed is shown with an incomplete
  tail notice. The file is not changed. The writer open still rejects such a
  file, so the shell offers no repair for it.
- While a turn runs here for the session, the request reports `busy`. The
  `main` window then shows the transcript it last showed for that session, the
  live preview after it, and a notice that the saved messages appear when the
  turn ends; a session it never loaded shows the failure. Opening a session
  without a search hit reads pages to the end, up to 50, and follows its end
  (ADR-0130). Opening a search hit reads pages until the hit's entry is loaded,
  within the same 50; when the last page read ends inside a stored reply, up to
  four more pages are read to finish it, so a hit in those pages also loads. A
  hit on a later part of a joined reply highlights that reply, and a hit that
  is not loaded highlights nothing. A session action, send, or cancel that
  fails or finishes after the operator opened another session changes nothing
  in that session's pane. An action that succeeds then refreshes the tree, and
  if the operator has since returned to its session, the pane reads that
  session again. A late failure refreshes nothing, and a late send or cancel
  does not refresh the tree itself; the tree is refreshed when the turn's
  settled chat status arrives.
- A journal that fails validation reports `invalid_journal` with a stable code.

Transcript text, tool arguments, and snippets are returned as recorded. The
frontend renders them as text and marks bidirectional override characters. They
are not escaped by the service.

Tool-call groups use a narrower, darker card than the prompt and reply cards.
Subtle rules separate tool details and transcript notes.

Since 0.51.0 (ADR-0072) the transcript follows its end:

- Sending a message scrolls to the end and pins the transcript there. While
  it is pinned, the live preview, the reload at a turn's end, and a change in
  the transcript's size keep the end in view.
- A scroll that moves up and leaves the end unpins it; the place is kept
  while content arrives. Scrolling back to the end pins it again. Content
  growth alone fires no scroll event, so it never unpins.
- Opening another session joins it at its most recent message and follows its
  end (ADR-0130); a search hit starts unpinned, and the transcript pins once it
  is at its end. **Load more** unpins it when pressed, so the
  next page is read from where the operator is, and a send made while the
  page loads still follows the end.

## Chat

A new session is created in a workspace the operator has already registered
in the `settings` window or with the trusted CLI. The webview cannot name a
folder. `workspace_list`
returns each registered workspace with its folder display text and its
`model_tools`, `read`, `write`, and `execute` preferences and the names of its
source control accounts. A workspace whose
folder was recorded by another operating system cannot be used to create a
session here. When no workspace is registered, the new-session dialog offers
**Open settings**, which calls `settings_show_window`. The `main` window
registers no workspace itself, and changes only the source control account a
workspace uses, as described below.

The **New session** dialog contains **Workspace**, **Title**, **Provider**,
**Model**, and **Effort**. **Follow Settings default** uses the active model
connection. Choose a specific provider to give the session its own connection.
Provider menus group choices under **Local**, **Subscription**, and **Cloud
API**, with alphabetical order within each group. A launch argument can fix
the connection and disable the provider selector.

`session_setup` shows the native confirmation for a specific provider, then
lists models and the effort values the connection accepts. **Refresh models**
can retry with the prepared choice. If a server is offline, the operator can
create the session and select its model later. `session_create` checks the
registered workspace and the prepared provider again, then saves the selected
model and effort with the initial connection. It consumes the prepared choice
once (ADR-0120).

Since 0.105.0 the dialog also has **Create a worktree**, on by default, and
**Fetch origin first**, off by default and enabled only while **Create a
worktree** is on
([ADR-0164](adr/0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md);
[contract](workspace-permissions.md#worktree-workspaces)). Each box sits at
the dialog's left edge with its label on one line beside it, and the help
text is indented under the labels (0.105.1). Both are hidden
for a worktree workspace, which cannot have worktrees of its own. Help text
under **Fetch origin first** says that the fetch runs through the trusted
runner and needs the workspace's `execute`, `read`, `write`, and task
networking preferences set to Allow or Ask, a Git toolchain profile assigned
to it, and a source control account for a private remote, and that a
worktree without a fetch needs none of these. It also gives the base order:
the branch that `origin/HEAD` points to, or else the first of `origin/main`,
`origin/master`, `main`, and `master` that exists, with origin's branches as
last fetched when there is no fetch.

Since 0.110.0, turning **Fetch origin first** on shows **Source control
account**
([ADR-0183](adr/0183-choose-the-fetch-account-in-the-new-session-dialog.md)).
Its first entry is what the workspace uses now, and keeping it changes
nothing. Choosing another account changes the workspace, for all its sessions,
when **Create** is pressed: `workspace_account_select` shows the native
confirmation of the workspace page's switch, with a note on that wider effect,
before `session_create` runs. A declined change creates nothing and keeps the
rest of the form. An accepted one stays when the fetch then fails, and the
dialog shows it as the workspace's own. A failed fetch names the accounts it
had and, when the host refused access, says what to check about the token.

With **Create a worktree** on, `session_create`
creates the worktree and its workspace before the session, and on a failure
creates no session and undoes the worktree as far as it can. When the undo
is incomplete, the error says what was left: a workspace that is still
registered (`worktree_cleanup_incomplete`, with the CLI command that removes
it), a branch kept because it could not be deleted, such as one checked out
in another worktree (`worktree_branch_kept`), or a worktree kept because a
journal of the failed session exists, under the failure's own code. The
dialog shows the error code.

After **Archive** succeeds, the `main` window calls `worktree_offer`. When it
names a worktree, a notice above the transcript shows its folder and branch
with **Remove worktree** and **Keep**. **Remove worktree** calls
`worktree_remove` with `delete_branch` on; Rust shows a native confirmation,
removes a clean worktree, and deletes the branch only when no commit would
be lost. The
notice then says what became of the branch. A declined confirmation leaves the
offer; a refusal, such as `git_worktree_dirty`, is shown in the notice.
Restoring the session, opening another, **Keep**, or any summary of the open
session that is no longer archived hides it, and an archive whose reload
finishes after a Restore asks for no offer. From the confirmation until the
removal ends, Rust reserves the worktree: a restore, a new session, or a
turn in it is refused with `worktree_removing`. The checks read the
sessions' journals, so a restore through the CLI before the removal counts.

A turn takes the model name, the context size, the output reserve, optional
user instructions, and the compaction settings. The composer starts from the
saved chat preferences, or from built-in values when none are saved, and
each can be changed before a turn. Since 0.83.0 (ADR-0129) the built-in values
are a context size of 1,100,000 tokens (it was 0, which a connection refuses),
an output reserve of 256,000 tokens (it was 1,024), 1000 tool calls per turn
(it was 128), and a 1800-second turn timeout (it was 300). Since 0.98.0
(ADR-0150) the built-in tool-call budget is 500 and the chat completion
timeout is 1800 seconds. A value already saved is kept. The built-in context is a number to adjust, not a measurement:
set it to what the loaded model holds. The model is chosen from a list, not
typed (see **Model choice**). The server must be able to load it, and the
context size must match what the server loaded. A context of
8,192 tokens was too small for a tool-enabled turn in testing, because the
estimate reached the compaction trigger. A context of 32,768 tokens worked.

**Tool calls per turn**, on the settings window's **Chat defaults** page
(ADR-0080, ADR-0136), accepts a whole number from 1 to 1000 and
defaults to 500 (ADR-0150; 1000 in ADR-0129, and 1 to 256 and 128 before). **Save chat defaults** keeps the value.
If the next batch would exceed the cap, the turn stops and reports the cap,
calls used, and calls requested. Calls from that batch are skipped.

**Tool-enabled turn timeout (seconds)**, below it, defaults to 1800 since
version 0.83.0 (ADR-0129; it was 300 from 0.75.0, ADR-0112, and 120 before) and
accepts whole numbers from 1 to
3600. A value already saved, even 120, is kept: the default applies only where
nothing is saved, so change it here to use a longer deadline.
The runtime checks the deadline between operations and excludes approval waits.
**Chat completion timeout (seconds)**, below it (ADR-0150), is the total
deadline of each model request to an OpenAI-compatible connection, local or
hosted, streamed or not, the ChatGPT plan route and a turn's compaction
requests included. It accepts whole numbers from 1 to 3600 and defaults to
1800; before 0.98.0 it was fixed at 30 seconds (120 on the plan route,
ADR-0093). A Claude Code connection uses the turn timeout instead.
The settings window gets the maximum output reserve (4,294,967,295, the
largest 32-bit count the request holds), tool-call, and both timeout values from
the overview's `chat` block, and refuses a value outside them before sending.
The composer reads the saved context size, output reserve, tool-call limit,
timeout, and global instructions from `chat_defaults` when it starts, when
the `main` window gains focus, and again just before each send, and sends
them in `chat_send`; it has no control for them. Send is disabled while no
context size is saved, and the composer says to set it in Settings, under
Model. When `chat_defaults` cannot be read, the composer says so and keeps
**Send** enabled: a click reads them again, and nothing is sent until a
read succeeds, even with values read earlier. The message and skills are
taken at the click. After a successful
send the composer removes the sent text from the draft only when the draft
still starts with it, and unticks only sent skills left unchanged since the
click, so text typed, or skills ticked or unticked, while the defaults or the
turn were awaited are kept.

**Auto-compact** and the compaction slider stay in **Chat settings**. The
slider runs from 128K to 1M tokens (128,000 to 1,000,000) in steps of 8,000
and shows its value, such as "400K tokens"; `chat_defaults` reports the
range and, since 0.58.0, the step (`compact_threshold_step`), and the slider
uses them once they arrive. When no chat preferences are saved, **Auto-compact** is on and the
threshold is 400K tokens (since 0.58.0, ADR-0091). A saved preferences file
keeps its own values. The CLI keeps a 200,000-token default and an opt-in
`--auto-compact`. Compaction still triggers earlier when the model's safe input is
smaller (`min(threshold, safe input)`). A saved threshold outside the range,
such as one saved before 0.54.0, is shown and sent at the nearest end of
the range. When defaults arrive after the operator has begun editing, only
untouched controls take the returned values.

- **Send key.** With **Enter to send** on, the default, Enter sends the
  message and Shift+Enter or Alt+Enter adds a newline. With it off, Enter
  adds a newline. Ctrl+Enter (Cmd+Enter) sends in both modes. An Enter that
  confirms an input-method composition never sends. A send key never adds a
  newline, so Enter on an empty message shows why it cannot be sent. The
  check box is in **Chat settings** and applies at once; **Save as defaults**
  keeps it for the next run. A change made before the saved defaults load is
  kept; the loaded value does not replace it. `chat_defaults` returns it as `enter_to_send`,
  outside the turn settings, because it never reaches a turn (ADR-0062).
- **Model choice.** Since 0.46.0 (ADR-0066) the model is a dropdown with a
  **Refresh** button, in the model box in the side panel footer since ADR-0089
  (the composer toolbar from ADR-0071 until then). `chat_models`
  takes the session id, resolves that session's connection exactly as
  `chat_send` does, stored credential included, and sends one
  `GET /models` under its endpoint's base path, which is a loopback endpoint,
  a hosted provider's fixed endpoint, or a typed `openai_compatible` endpoint
  (ADR-0092). Core refuses the whole list when it is not a `data` array of at
  most 2048 entries (512 before ADR-0092) with string ids, or when an id is empty, over
  256 bytes, repeated, or holds a control or bidirectional formatting
  character. The deadline is ten seconds. A signed-in ChatGPT connection
  first gets its access token, which can wait up to 40 seconds for the
  session lock and run a refresh of up to 30 seconds, so its list can take
  about 80 seconds. The answer carries the session id,
  the endpoint it asked (display only), and the provider kind. **The list is
  keyed on the session and the request, never on endpoint text.** The
  composer keeps an answer only when it is for the session still shown and no
  later request or reset began; it never compares the endpoint of an answer
  with another endpoint. It once did, and discarded the whole list
  whenever the connection had changed outside this window (a regression test
  covers it). The list loads when a session opens, after a provider is
  chosen for it, when the connection read for it changes, and on
  **Refresh**, which is disabled while a list is being read. While it loads,
  the dropdown is empty and disabled, so no model of another server is
  offered. The ids are sorted and shown as text. A chosen or saved model the
  server did not report stays chosen and is marked "(not reported by the
  server)". An id whose last tag is `cloud` or ends in `-cloud` is marked
  "(Ollama cloud)", and while it is chosen a warning says that prompts and
  workspace text sent to it leave this computer. On a hosted connection
  (any kind but LM Studio and Ollama) every model is marked "(hosted)" and a
  warning says that
  prompts, workspace text read by tools, and command output leave this
  computer. The warning is read from the chosen id itself and from the
  connection, so it also shows while the list loads or after listing fails. A
  chosen id is sent exactly as listed, never trimmed. The mark follows
  Ollama's naming convention and is not proof; an unmarked model is not shown
  to be local. A failure is shown beside the toolbar with its code. Nothing
  is chosen automatically: with no saved model, Send stays disabled until a
  model is chosen. Choosing a model grants nothing; `chat_send` validates it
  as before. Embedding models are listed too and cannot answer a turn.
- **Provider and model per session** (ADR-0071 decisions 6 to 11). The
  provider and the model belong to the open session. The model box's
  (ADR-0089; the composer's until then) **Provider** dropdown renders a state read from `connection_status` for
  the session; the status bar no longer has a provider dropdown (ADR-0084). Opening a session reads its connection and model and lists its
  models; switching sessions switches both and shows no dialog, because the
  choice was confirmed when it was made. Choosing a provider calls
  `connection_select` with the session id and the profile name or `null`;
  Rust shows the native Yes/No dialog, and only on Yes records the choice and
  clears the session's model, because model ids belong to one server. The
  model dropdown is then empty and disabled until the session's list
  arrives. Choosing a model calls `session_model_select`, which shows no
  dialog. A status or list that arrives for a session that is no longer open
  is ignored. A session that never chose follows the global default chosen in
  the `settings` window. **Chat settings** keeps the endpoint as read-only text
  (the open session's endpoint). A launch argument
  (`--endpoint` or `--provider-profile`) fixes the connection of every
  session: the model box's **Provider** dropdown is disabled and shows "Set
  at launch", and the model is still chosen from that connection's list. `chat_send` keeps
  sending the endpoint of the shared connection and the model the model box shows; Send is disabled without a model
  and while the session's provider is being read or has gone stale. A
  recorded Claude Code connection is listed as Claude Code; the session's
  endpoint is then its label `claude-code:<profile>`, and its model list is
  the fixed aliases `sonnet`, `opus`, `haiku`, `fable`, `sonnet[1m]`, and
  `opus[1m]`, because `claude` has no list request (ADR-0111).
- **Reasoning effort per session** (ADR-0102). Under **Model**, the
  **Effort** dropdown offers "Default", which sends no effort field, and the
  efforts `connection_status` reports in `reasoning_efforts`: None, Minimal,
  Low, Medium, High, Extra high (`xhigh`), and Max. Loopback connections, an
  operator-typed `openai_compatible` address, and the fixed Ollama Cloud,
  OpenAI, Google, Moonshot, MiniMax, OpenRouter, Z.ai, and xAI endpoints take
  all seven; the fixed Anthropic, DeepSeek, Tencent, Meta, and Thinking
  Machines Lab endpoints take none, and there the dropdown is disabled with
  the note "This connection does not take an effort setting." The endpoint
  decides, not the kind: an `openai_compatible` address typed as exactly one
  of the fixed endpoints takes that endpoint's rule. A Claude Code
  connection takes Low, Medium, High, Extra high, and Max, the values
  `claude --effort` takes (ADR-0111). Choosing an
  effort calls `session_effort_select`, which shows no dialog and shares the
  model choice's serialized writes. A provider choice clears the effort with
  the model; a model choice keeps it. It is disabled with the other dropdowns
  (no session that accepts a message, a turn running, or a provider choice in
  flight), but not by a launch argument that fixes the connection.
  `chat_send` sends the effort the box shows in its settings as
  `reasoning_effort`, and Rust refuses one the turn's connection does not
  take. The server still decides whether its model accepts the value. A
  Chat Completions refusal that names `reasoning_effort` fails the turn with
  the code `effort_refused` and a message naming the value sent, such as
  LM Studio's refusal of `max`; any other Chat Completions refusal arrives
  as the provider's HTTP status (ADR-0108), and a ChatGPT plan failure keeps
  its own code (ADR-0093).
- **Saved preferences.** Two windows save one file, each its own fields,
  under one service lock, so neither overwrites the other's (ADR-0080). The
  composer's **Save as defaults** sends the compaction threshold, the
  automatic compaction switch, and the **Enter to send** choice to
  `chat_preferences_save`, which refuses a threshold outside 128,000 to
  1,000,000 and any other field. The settings window's **Save chat
  defaults** sends the context size, output reserve, tool-call limit,
  tool-enabled turn timeout, chat completion timeout, and global custom
  instructions to
  `settings_save_chat_defaults`, which refuses a context size outside 1 to
  2,000,000 (ADR-0126) or a zero output
  reserve, a tool-call limit or either timeout out of range, and global
  instructions longer than the room the overview reports (see "Settings
  window"). Neither saves the model name; a file's saved
  name is kept. A file without `max_tool_calls` reads as 128, and one
  without `turn_timeout_seconds` reads as 300 (120 before 0.75.0). A file or request
  without `enter_to_send`, such
  as a file saved before version 0.42.0, reads it as on. An older build
  refuses a file that has the field as unknown, reports it as `unreadable`,
  and uses its built-in values until the next save. They carry no
  endpoint and grant nothing. The request refuses an unknown field, so an
  endpoint cannot be saved. A saved model name over 256 bytes or with a
  control character, or instructions over 64 KiB, make the file damaged
  when it is read: `chat_defaults` reports it as `unreadable` and gives the
  built-in values until the next save replaces it. No save writes such
  values. A file saved before 0.54.0 may hold global instructions up to
  64 KiB, which a turn refuses. The tool-call limit and turn
  timeout are validated on save, load, and send.
  `chat_send` validates the other budgets before starting a turn. The file is
  `<data_root>/desktop-v1/chat-preferences.json`, at most 512 KiB, read only
  as a regular file and parsed strictly. A save writes a new temporary file,
  syncs it, and renames it over the old one; on Unix it is created with mode
  0600 and the directory is synced. A missing file gives the built-in
  values. A file that cannot be read or parsed also gives the built-in values,
  `chat_defaults` reports it as `unreadable`, and the composer shows a note
  in its **Chat settings** menu. Since the built-in values set no context
  size, the composer's reason beside **Send** then says the saved defaults
  could not be read and asks for them to be saved in Settings, instead of
  only asking for a context size.
  Because each save keeps the other window's fields, it reads the file first.
  The next save replaces a damaged regular file (one too large, not valid
  JSON, or holding a value over its bound), starting from the built-in
  values. A file that exists but cannot be read, such as one another program
  holds, a link, or a directory, is left unchanged: the save fails with
  `preferences`, since its fields are unknown, and the operator must close the
  program, remove the entry, or correct its access before saving again.
- **Skills.** When a session opens, `main` calls `session_skills`. It returns
  the names of the general skills effectively enabled for the session's
  registered workspace, and nothing for a workspace that is not registered here or when
  no settings store exists. The composer lists them as check boxes in its
  **Skills** menu and allows at most four. `chat_send` carries the selected names in `skills`, and the
  composer clears them after a send. The service refuses more than four, or
  a name that is not a valid skill name, with `invalid_request`, and a
  repeated name with `skill_selection_invalid`, before a turn starts. Core
  then loads each skill as the CLI's `chat --skill` does (ADR-0057): a skill
  that is no longer enabled fails the turn before any model request. A
  selected skill reaches only that turn's first request, as a labelled
  untrusted message, and is never journaled. The window shows names only.
  A review skill is never listed, and naming one is refused with
  `review_skill_not_selectable`. A session whose `session.started` binds a
  review skill loads it in every turn and accepts no selection (ADR-0142):
  `session_skills` lists none for it, read from the session index rather
  than the journal, so a running turn's lock does not change the answer, and
  the composer offers none. A well-formed selection sent anyway is refused
  with `skill_selection_not_offered` after the usual shape checks. A row that
  has not inspected the journal has no workspace either, so nothing is
  offered for it, and a busy one is read again on each call until its
  journal is free. A busy row with earlier metadata keeps the binding, which
  never changes after creation. No desktop
  control creates a bound session yet.
- **Endpoint.** `chat_defaults` returns the endpoint the next turn would
  use, and the composer shows it as text, not as an input. A launch argument
  fixes it. A request whose endpoint is not byte for byte the launch endpoint
  is then refused with `invalid_request`. Without a launch argument, each
  turn resolves the active connection, and a request whose endpoint differs
  from it is refused with `connection_changed`: the `settings` window chose
  another connection after `main` read the endpoint. No turn starts. The
  composer then reads the endpoint again, lists that connection's models,
  and keeps the draft and the chosen model, marked when the new server does
  not report it, so the operator can check the model before sending again
  (ADR-0064, ADR-0066). With `--provider-profile`, each turn also resolves the profile
  again. If its recorded endpoint no longer equals the
  launch value, because the profile was removed and added again, `chat_send`
  fails at once with a `credential` error that starts `endpoint_changed:` and
  tells the operator to restart the application. No turn starts. A profile
  replaced with the same endpoint and a new credential is accepted, and the
  turn uses the new credential.
- **Token.** Resolved for each turn from the same source as the endpoint:
  the stored credential of the profile, none for an `ollama_local` profile,
  or else `OMGCODE_LM_TOKEN`. It is held in
  a zeroing type with a redacted `Debug` and no serializer, and removed from any
  recorded or returned text. The provider clients' header copies are not
  zeroed. With a profile selected, a failure to read the credential ends the
  turn with a `credential` error before any model request, with no fallback.
- **Tools.** Offered only as in the CLI: a workspace with `model_tools`
  enabled, plus the permissions each tool needs. Otherwise the turn runs
  text-only and the response says why.
- **Concurrency.** At most two turns run at once. A third request is refused
  with `too_many_turns`. Finished results stay until the session's next turn;
  the oldest of more than 64 is dropped.
- **Validation.** `chat_send` checks the settings and builds the provider
  clients before it starts the thread, so a bad setting fails at once. The
  message and instructions are first bounded at 64 KiB each; core then applies
  its own limits.
- **Status.** `chat_status` reports the state and outcome of a turn. The
  frontend reads it once when the `finished` event arrives, and keeps a
  five-second reconcile check while a turn runs in case an event is lost. If
  subscribing fails, it polls every 750 ms instead. The result reports the finish reason, whether tools were
  offered, rounds, tool calls, and the context meter line: estimated tokens,
  context size, and the compaction trigger.
- **Live preview.** With streaming on (the default), `chat_subscribe` gives the
  `main` window one channel for chat events. They are `request_started`,
  `delta`, `preview_truncated`, and `finished`, tagged by `kind`, each with a
  session identifier. A `delta` carries at most 1,024 bytes of text. The
  service keeps the preview of each running turn for the current request only,
  at most 16 KiB; at the bound it sends `preview_truncated` and no more deltas
  for that request. A new subscription replaces the old one and first replays
  the preview of every running turn. The open session shows one live entry
  labelled "<model> (generating, not saved yet)", with the model this window
  sent or the loaded last turn's, else "Assistant", updated at most once per
  animation frame. The preview is plain text; Markdown is rendered only once
  the recorded reply replaces it. The frontend removes it when the turn
  settles and shows the recorded transcript, and shows a note when the
  preview was cut off. It keeps
  previews for up to 4 sessions it is not tracking, each bounded at 64 KiB of
  UTF-16 code units. The preview is provisional: a later failure discards it,
  and a reply over 16 KiB is shown in part, then recorded whole as consecutive
  assistant messages that the transcript joins into one reply card, up to 2 MiB;
  a longer reply fails the turn and records none of it (ADR-0131). The journal
  never holds preview text. `finished` is sent by
  a guard after the result is recorded, and a panicked turn is recorded as
  failed first, so `chat_status` read after `finished` never reports
  `running`. With `--stream off` no preview exists, and `finished` is still
  pushed. See
  [streamed replies](provider-authentication.md#streamed-replies-0320).
- **Cancellation.** Cooperative. Every turn, text-only or tool-enabled,
  streamed or not, hands its cancel token to the service before the
  compaction check and its first model request (ADR-0051). `chat_cancel` sets
  it, the state becomes `cancelling`, and the model or compaction request in
  flight stops within about 25 ms (see
  [cancellation](provider-authentication.md#cancelling-every-request-0340)).
  The turn ends as `failed` with the error code `cancelled`, and `finished` is
  pushed. A turn that had started leaves a turn-failed record with the reason
  `cancelled`, no final assistant reply, and no open turn; an assistant
  message recorded with an earlier round's tool calls stays. A turn cancelled
  during its compaction, or before its token was handed over, records nothing;
  a compaction that had already finished stays recorded. The
  preview text is never recorded. The window shows the plain notice "Turn
  cancelled." with no error styling. It decides by the error code only. A
  tool-enabled turn also checks the token between model rounds and tool
  calls. A read, list, or edit tool call already in progress is not
  interrupted.
- **Archived or open sessions.** A chat request for an archived session fails
  with `archived`, and for a session with an open turn with `turn_open`.
- **Exit.** Closing `main` asks every running turn to cancel and waits up to
  five seconds, or up to 30 seconds while a Claude Code turn runs, so its
  cancel can stop the `claude` process tree and observe its end (ADR-0111). A turn waiting on a model or compaction request ends within
  that period and leaves no open turn. A turn in a step that cannot be
  interrupted, a read, list, or edit tool call, is abandoned if it is still
  running when the period ends. Its journal keeps an open turn. The tree shows
  it as `turn_open`, and the operator can interrupt it.

A panicked turn thread is recorded as a failed turn with the code `internal`.

## Context tab

The **Context** tab of the right-hand panel shows `createContextTab()` from
`ui/src/main/context_tab.ts`, which the `session_context_breakdown` command
serves (ADR-0087). The tab reads when it is shown, when the open session
changes while it is shown, and again when a turn settles; see
[right-hand panel](#right-hand-panel).

- **Command.** `session_context_breakdown { session_id }` is `main`-only. Rust
  resolves everything from trusted state by session id: the journal through the
  index, the saved chat budgets and global instructions, the session
  workspace's saved instructions (read under the preferences lock, as
  `chat_send` reads them), the session's recorded reasoning effort, and live
  settings for the tool decision. It
  sends nothing to a model, appends nothing to any journal, and returns no
  instruction or message text, only numbers and fixed codes. It runs on a
  blocking task.
- **Parts.** In display order: the system prompt (compiled base prompt and its
  message overhead), global instructions, workspace instructions (including the
  headings that join the two texts), tool definitions, the compaction summary,
  the conversation history after the compaction boundary (with its message
  count; the boundary is named only when a summary is sent), memories sent
  every turn, selected skills, and message framing. Framing is the fixed overhead
  no part owns (the instructions label, the instruction message's
  overhead, and the reasoning effort field when the session records an
  effort, ADR-0102), reported as its own part so the parts add up to the
  estimate.
  Tool definitions count only when live settings would offer tools (the same
  rule a turn applies); otherwise the part is not included and carries a fixed
  reason such as `preference_disabled`. Skills are loaded only when selected
  for one turn, so the part is always not included (`selected_per_turn`).
  The memories part (ADR-0169) is the labelled message of the enabled
  memories marked **Always send** that apply to the session, within the
  12-memory, 8 KiB budget, chosen as a
  turn chooses them for an empty message. Word-matched memories depend on the
  operator's next message, so, like it, they are left out here and counted
  by the trigger. With none marked the part is not included
  (`chosen_per_message`); with memories switched off, an unreadable store,
  or a journal older than version 3 it is `memories_off`.
- **One estimator.** The parts come from the arithmetic the pre-turn trigger
  uses (`estimate_history_parts` in core, whose total is
  `estimate_history_input_tokens`), applied to the same history the next
  request would send. The estimate leaves out the operator's next message,
  which is not known; the trigger counts it. Tests show that the parts sum to
  the preflight total for the same session state, less that message.
- **Totals.** The estimate, the output reserve, the saved compaction
  threshold, the effective compaction trigger, the saved context capacity
  (`null` when none is saved; the trigger is then the saved threshold alone),
  and whether auto-compaction is on. They come from the saved chat budgets and
  composer preferences, the values the composer sends with a turn.
- **Why the trigger is lower (ADR-0123).** The trigger is the smaller of the
  threshold and the safe input budget (the context size less the output
  reserve and 512 tokens). When the context size is the smaller, the command
  also returns `context_needed_for_threshold`: the threshold plus the output
  reserve plus the 512 tokens, the smallest context size at which the
  threshold applies. The tab then shows a note with the trigger, the threshold,
  and that size, and tells the operator to raise **Context tokens** under
  **Chat defaults** in the `settings` window. The webview computes none of the
  numbers. When no context size is saved the field is `null` and there is no
  note.
- **Errors.** `not_found` for an unknown session; `busy` while a turn runs
  for the session or another process holds its journal; `invalid_journal`;
  `instructions_unreadable` when a turn would also refuse. A session whose
  workspace is no longer registered is not an error: as in `chat_send`, its
  workspace instructions are not sent even when a saved file remains, so that
  part and the tool definitions part are not included
  (`workspace_unregistered`, ADR-0081).
- **View.** A horizontal stacked bar of the included parts scaled to the
  context capacity (or to the larger of the estimate and the trigger when the
  capacity is unknown) with the compaction trigger marked, then a table of
  every part with its tokens, its share of the estimate, and a note (the reason
  a part is not included, or the history's message count), then the totals and
  the plain statement "Conservative estimate before the next turn". The bar is
  an SVG drawn through the DOM with sizes in attributes, so the view sets no
  inline style. Each part has a colour from the shared tokens and a text label,
  so colour is never the only cue. With no session open the view shows an empty
  state; a failure shows as text, and a failed reload keeps the session's last
  estimate below the error until a reload succeeds; **Refresh** reloads. A slow
  answer for a session that is no longer open is ignored, and opening another
  session clears the previous one's estimate.
- **Limits.** The estimate counts one byte as one token, so it overstates a
  real tokenizer's count. It is not provider-reported usage and is not
  recomputed while a turn runs.
- **Recorded token usage.** At the bottom, the tab shows total tokens in,
  total tokens out, and their combined total for the session. The totals
  use the provider counts saved with terminal turn records and compactions.
  A direction with no recorded count shows **Unavailable**. The combined
  total needs a count in each direction. Older turns and provider replies
  that omit usage can leave totals incomplete (ADR-0121).

## Terminal tab

The **Terminal** tab of the right-hand panel is the operator's own shell
(ADR-0124). It is `createTerminalTab()` in `ui/src/main/terminal_panel.ts`,
with the screen in `ui/src/main/terminal/`. It replaces the placeholder that
ADR-0072 left.

- **What runs.** On Windows, Windows PowerShell under `%SystemRoot%\System32`,
  by absolute path, started with `-NoLogo`. On Linux, `$SHELL` when it is an
  absolute program, else `/bin/bash`, else `/bin/sh`. It starts in the open
  session's registered workspace folder, which core returns only while it is
  still the recorded directory, and inherits the application's environment with
  `TERM=xterm-256color` and `COLORTERM=truecolor`. The webview names none of
  this: `terminal_open` takes a session id, columns, and rows, and a push
  channel.
- **Authority.** The shell runs as the operator with no sandbox. Starting one
  shows a native confirmation, which no webview can answer, naming the program
  and the folder and saying so. Declining starts nothing. Only the `main`
  window may call the four commands. No model tool reaches a terminal, and its
  output is not journaled, sent to a model, or logged. After one terminal is
  confirmed, script in the `main` webview could type into it; the confirmation
  guards starting a shell, not typing.
- **Limits.** Rust allows at most four open terminals across all sessions; the
  tab offers one per session, which Rust does not enforce. The keyboard moves to
  a terminal only when the operator selects the tab or starts a shell, never
  because a shell ended in the background. Input is at most 64 KiB per call, and the tab sends
  one call at a time and joins what waits, because commands do not run in the
  order they are sent. A longer paste goes in pieces, and the end marker of a
  bracketed paste is never split between two. When a later piece is refused, the
  refusal is shown at once and the tab sends the end marker so the shell is not
  left inside the bracket. The marker can be refused too: the tab offers it
  again, refuses other input until Rust accepts it, and after about five seconds
  of refusals closes the terminal and says why. Output
  is throttled to 256 KiB per 100 ms and queued in a bounded queue, and Tauri
  holds a large channel payload until the webview fetches it, so a send that was
  accepted is not one that was consumed. Each terminal therefore keeps at most
  1 MiB of output sent and unacknowledged. The tab calls `terminal_ack` with
  the bytes the screen has parsed; at the bound the terminal stops reading the
  shell, its pipe fills, and the program blocks, so neither the queue nor the
  webview's channel grows without bound. The screen keeps 1,000 lines of
  scrollback.
- **Library search.** On Windows `portable-pty` tries an optional `conpty.dll`
  by name. OMGCode ships none and limits such a load to the system folder, so a
  planted one is not run; the shell does not inherit the limit
  ([ADR-0180](adr/0180-search-only-the-system-folder-for-libraries-loaded-by-name.md)).
- **Ending.** A shell that ends reports its exit code and the tab offers **New
  terminal**; its place is freed. **Close** hangs the terminal up (on Unix,
  SIGHUP sent to the shell's process group, because `portable-pty` keeps a
  duplicate of the master descriptor in its reader and writer, so dropping the
  master does not hang the shell up by itself; on Windows, the pseudoconsole
  closed), kills a shell still alive after one second, and on Unix its process
  group. Closing the application first asks every chat turn to stop, then does
  this to every terminal at once, refuses
  any terminal asked for from then on, and waits, through a lock with no
  deadline, for a start already under way, so that start's terminal is closed
  too; the operator's confirmation dialog is outside that lock. A start whose
  streams cannot be opened after the shell started ends the shell and waits, for
  at most one second, until it is confirmed gone before it reports the failure;
  one that is still there then is reaped by a thread and counted until it is,
  and shutdown waits for that within its grace period and reports what remains,
  with any terminal whose shell outlived its kill or whose end could not be
  confirmed, as `shells_still_running`. The same shutdown cancels every review
  start under way (a start holds a host token in memory), waits for the start
  threads within the grace period, and reports those that remain as
  `review_starts_still_running` (ADR-0144). A
  closing terminal stays in the list that counts toward the four, and that
  shutdown closes, until its shell has ended. On Unix the shell is signalled only
  while it is known not to have been reaped. After the operator answers the
  confirmation dialog the folder is checked again, and a folder that is gone
  starts nothing. A webview that goes away ends
  its shell at once and frees its place, and so does one that has not
  acknowledged anything for five seconds after the shell has ended: the rest of
  the output is dropped and the exit is reported. So does output that is still
  arriving ten seconds after the shell ended, from a descendant that holds the
  terminal open: the rest is dropped. Every close, the operator's or
  shutdown's, waits for the shell to be seen to end after the kill, and a
  terminal whose shell the system would not end stays listed, where shutdown
  reports it. A terminal whose shell has ended, by
  itself or because its webview went away, closes its input, which ends its
  writer thread, and takes no more input. A program that detaches or ignores the
  hang-up can outlive the terminal, and so can a foreground job of its own
  process group that ignores it: only the shell's group is killed.
- **The screen.** `@xterm/headless` parses the shell's bytes and keeps the
  buffer; it has no DOM, network, clipboard, or links, and answers the
  terminal queries a Windows pseudoconsole waits for. `ui/src/main/terminal/`
  draws the visible rows as text nodes and class names through `dom.ts`, so
  bidirectional controls are made visible. Colors are the 256 palette classes of
  `ui/src/styles/terminal_palette.css`, and true color is matched to the
  nearest. No inline style is written. Titles, hyperlinks, clipboard writes, and
  mouse modes in the output are parsed and ignored, and a test feeds them in.
- **Size.** The tab is the side panel's one filling tab (`fill` on its
  `SideTab`): its pane takes the whole content area, so the screen grows and
  shrinks with the window and the footer's divider, and never falls below 260
  px, where the area scrolls instead. The view measures one cell and fits as
  many columns and rows as the surface holds, within 2 to 500 and 1 to 200,
  and sends `terminal_resize` once a drag settles. Since 0.100.1; before, the
  pane kept its content's height and the screen stayed near twelve rows.
- **Keyboard.** `keys.ts` maps keys to xterm sequences. Control+Shift+C
  copies the selection, and Control+C copies one when something is selected
  and otherwise interrupts. A paste turns line breaks into Enter, drops every
  control character including Escape, and is bracketed when the program asked.
  Text that arrives as an input event, such as dictation, is sent once. The
  wheel and Shift+Page keys scroll. The webview reads no clipboard.
- **Not supported.** Mouse reporting, links, a changed title, a scrollbar, and
  a reflow of history on resize. Wide characters follow the text flow.
- **Errors.** `invalid_request` for a size out of range, input over 64 KiB, no
  shell found, four terminals open, or a shell that cannot start; `not_found`
  for an unknown session or terminal; `unknown_workspace`; `cancelled` when the
  operator declines. The tab shows a refusal as text, and says nothing more
  than "No terminal was started." for a decline.
- **Verification.** The Rust service ran against a real PowerShell through
  ConPTY on Windows and a real shell through a pseudoterminal on Linux (WSL,
  Ubuntu 24.04): a start after a confirmation, a command evaluated in the
  workspace folder, an exit code, a safe double close, the limit of four, and
  shutdown. The frontend ran in jsdom and against the mock backend in the
  browser pane. A terminal in the running desktop application, with its real
  dialog and channel, was not observed.

## Processes tab

The **Processes** tab of the right-hand panel shows `createProcessesTab()`
([ADR-0086](adr/0086-show-the-sessions-subprocesses-in-the-main-window.md)).
It reads only while it is visible; see [right-hand panel](#right-hand-panel).

The only subprocess a session starts for the **Processes** tab is a model
`workspace_run_command` call. A model `workspace_git_read` call
(ADR-0133) also starts one, the confined `omgcode git-worker`, from the
`omgcode` executable beside the desktop application, and so does a model
`workspace_git_write` call (ADR-0134). The desktop offers those tools under the
conditions in
[model Git read tool](workspace-permissions.md#model-git-read-tool-adr-0133)
and [model Git write tool](workspace-permissions.md#model-git-write-tool-adr-0134)
and lists nothing about them in this tab; the Git tab and the status bar still
read in process (ADR-0085), unchanged. The model action journal records the
call as `git_read` (a write as `git_write`), so the **Web** tab's
`after_web_content` list shows it when it follows a fetch. A Git write changes
the repository's Git folders. The Git tab shows the checked-out branch and the
changed paths the next time it reads; creating a branch does not switch to it,
and `workspace_git_read`'s `branches` operation lists the branches.
`session_processes { session_id }` lists those calls for one session, newest
first, at most 100, with `truncated` set when older calls may exist: more
than 100 matched, or the 1,000-record window was full. It is
read-only: it cancels, restarts, and runs nothing, and the webview names only
the session identifier. Rust resolves every source from trusted state, on the
blocking pool, with the same bounded readers the trusted CLI uses.

| Source | Gives |
| --- | --- |
| Model action journal (`ActionJournal::recent`, the 1,000 newest records of all sessions) | The call identifier, start and refusal time, how the call was authorised or why it was refused, the finish time and outcome, and the run identifier a finished call recorded |
| Run journal (`run::audit_existing`, the newest 100 events; one attempt, no wait, nothing created) | Through that run identifier: the resolved program, the profile name, the result (exit code, signal, deadline, cancellation, or the limit that stopped it: memory, processes, CPU time, or disk growth), and the elapsed time |
| Session journal (`SessionInspection`) | The program and argument text the model sent, matched to the action records by call identifier |

The action journal records no argument text and the run journal records only
an argument count and digest, so the command text comes from the session
journal. A call identifier is unique within one turn only, so records and
requests that share one are paired in order from the newest end. A call
with no matching request, or a session journal that cannot be read (for
example while a turn holds it on Windows), shows the run journal's program
when it has one, and otherwise "(command unavailable)". A run journal that
cannot be read sets `run_details` to `unavailable`, and one that another holder
has locked sets it to `busy`: results and durations are then absent and the
action journal data is still listed. The run journal read never creates the
settings store or the journal, and never waits. A missing store or journal
lists no runs and is not an error. A run holds the settings and journal locks
only while it records its start and its finish, not while the program runs.
The action journal read waits at most 250 ms for a writer, well under the
two-second poll, and then fails with `busy`; the shared poller never starts a
read while one is in flight.

Each entry has a `state`:

- `running`: started, no finish recorded, and this desktop has a chat turn
  active for the session.
- `unfinished`: started, no finish recorded, and no turn is active here, for
  example after a crash. The outcome is unknown, never failed.
- `finished`: started and finished. `result` and `limit` come from the run
  journal; a finished call with no run result shows its failure code.
- `refused`: never started, with the refusal reason.

The reply returns, per entry, only: the call identifier, the state, the start
and finish times, the run's elapsed milliseconds, the program, the arguments,
whether text was shortened, the argument count, the profile name, the result
kind with exit code or signal, the limit, and a reason code. It never returns
captured output, environment values, credentials, working directories, or
digests. Program, arguments, and the profile name are untrusted model-chosen
text. Rust escapes each to one line with `display_safe_line`, renders a
non-Unicode program path lossily, and bounds them: 256 characters per item, 32
arguments, 2,048 characters per call, charged to the program, then the profile
name, then the arguments. The view builds text nodes only and shows
the full command line in a tooltip.

`createProcessesTab()` in `ui/src/main/processes_tab.ts` returns a
`PanelView` (`element`, `showSession`, `refresh`, `dispose`). It shows each
call on one ellipsized line with a state badge, start time, duration, and
outcome, the empty state "No subprocess has run in this session.", errors as
text, and a **Refresh** button. A `truncated` answer adds "Older calls may not
be shown."; with no call listed it can only mean the record window was full,
so the empty state reads "No recent subprocess was found in this session."
instead. While the list holds a `running` call it reads
again every two seconds, through the shared poller, which also pauses while the
page is hidden; it stops when nothing runs, on `showSession(null)`, and on
`dispose()`. An answer for a session that is no longer shown is dropped.

## Web tab

The **Web** tab of the right-hand panel shows `createWebTab()`
([ADR-0098](adr/0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)).
The operator chose to keep `allow` unchanged after a fetch and to review
what the model did instead, so this tab lists, for the open session, each
`web_fetch` call and every model action recorded with `after_web_content`,
newest first. It reads only while it is visible, on **Refresh**, and when a
turn ends; it never polls, so a fetch in progress shows as unfinished until
the next read. See [right-hand panel](#right-hand-panel).

`session_web_audit { session_id }` reads the 1,000 newest records of the
model action journal, keeps the session's records whose tool is `network`
or that carry `after_web_content`, and returns at most 100, with
`truncated` set when more matched or the window was full. It creates no
file, takes no settings lock, runs nothing, and fails with the same
`not_found`, `busy`, `invalid_journal`, and `internal` errors as
`session_processes`. Each entry returns only the call identifier, the time,
the tool's journal name, whether it is a fetch, whether it carries
`after_web_content`, its targets, its outcome (`succeeded`, `failed`,
`uncertain`, `unfinished`, or `refused`), the refusal reason or finish code,
and whether it ran under the settings (`standing_allow`) or an approval. A
target is a validated workspace path or fetch URL as text, up to 4,096
characters, or a withheld value shown only as withheld with its byte
length; no digest is sent. A `run_command` record has no target, so its
program and arguments come from the session journal under the Processes
tab's bounds and pairing, and are absent when that journal cannot be read.
No entry names the files a command touched.

Each row shows the time since the call, the tool, its whole target as
inert, wrapping text (never a link), the outcome, and how it was
authorised. Fetch rows have an accent edge and a filled chip, so they stand
apart from the actions after them. The tab says "This session has not
fetched web content." when nothing matches, notes truncation, keeps the
list with a note when the journal is busy, and clears it with an error when
the journal fails validation. The trusted CLI's
`omgcode actions list --after-web-content --session <id>` lists the same
records, with `truncated` true when its 1,000-record search window was full
or more calls matched than `--limit`.

## Settings window

**Settings** in the session sidebar calls `settings_show_window`, which shows
the hidden `settings` window. The window calls `settings_overview` when it
starts, when it becomes visible again or gains focus, and when **Refresh** is
pressed. When
no settings store exists, that call creates an empty one, as the CLI's
`workspace status` does (ADR-0060). The window loads hidden at launch, so the
store exists from the first launch.

Since 0.45.0 (ADR-0065) a sidebar chooses the page. Since ADR-0136 it lists
six pages with icons under three uppercase group labels, after the OMGCode
mark and **Settings**: **Chat** (**Connections**, **Chat defaults**),
**Workspaces** (one entry per registered workspace, then **All workspaces**,
shown first), and **System** (**Toolchains**, **Skills**, **Sandbox
grants**, and since 0.97.0 **Source control**). Since ADR-0142 a fourth
group, **Reviews**, follows, with **Review skills**; its **Review hosts** page
(ADR-0143) became **Source control** (ADR-0149). Since ADR-0152 a fifth
group, **Setup**, holds **Setup guide**, which opens the
[setup guide](#setup-guide) and is never marked as the current page. The group labels
are text, not controls. Each page opens with a
header: its group as an orange eyebrow, its title, and one line of help.
**All workspaces**, **Skills**, **Source control**, and **Review skills** also put
their main button, **Register workspace…**, **Import skill…**, **Add account…**, or
**Import review skill…**, on the right; the other pages keep their
buttons in their cards. Its contents are rounded cards on the window
background, each with an uppercase heading; longer help sits behind each
card's information button. Since 0.66.0 (ADR-0101) the
line beside the sidebar moves, so a long workspace path can be read in full
(see [section dividers](#section-dividers)). The settings revision and
**Refresh** sit at the bottom of the sidebar, and errors and notices above
the page. The workspace list is collapsible: a chevron button beside the
**Workspaces** label (`aria-expanded`, named "Workspaces list") opens or
closes it, each entry showing a folder icon and its folder with an ellipsis
and the full text as a tooltip. The list starts open and is hidden
when no workspace is registered. The chosen page, the chosen workspace,
whether the list is open, and which disclosures are open are kept in memory
only and survive a refresh and every change. The sidebar, the chevron, and
the workspace entries are disabled with every other control while a change
waits. The window shows:

- **Connections.** An **Active connection** card outlined in orange: the
  connection the next turn uses, with a **Model provider**
  dropdown, and its provider, endpoint, and source. The dropdown lists the
  default LM Studio endpoint and every selectable profile; when a launch
  argument fixed the connection, it is disabled and says so. Then an **All
  connections** card with one row per
  provider profile, with its name, an **Active** chip, its provider,
  endpoint, and authentication, whether a credential is bound, and
  **Remove**. A hosted profile also has a **Hosted** chip and a line saying
  that prompts, workspace text read by tools, and command output leave this
  computer for its endpoint's host. A hosted `api_key` profile with a
  recorded endpoint also has a **Set key…** disclosure with a password field
  and **Save key**. A `subscription` profile has no key field, and a profile
  recorded without an endpoint has none either; its line says instead that it
  cannot be used and must be removed and added again. Then **Add connection**, a disclosure with
  labelled provider, name, and endpoint fields. Provider options are grouped
  under **Local**, **Subscription**, and **Cloud API**, in that order, with
  names in alphabetical order within each group. **Subscription** contains
  **ChatGPT** and **Claude Code**. For a local provider
  the endpoint is prefilled with its usual address
  (`http://127.0.0.1:11434/v1` or `http://127.0.0.1:1234/v1`). For a named
  hosted provider the endpoint field is hidden and its fixed endpoint is
  shown as read-only text. For `OpenAI compatible` the endpoint field is
  empty with the hint `https://llm.example.org/v1`. Every hosted kind shows a
  labelled **API key** password field (`autocomplete="off"`) and a line that
  names the host prompts go to, or "the address you enter".
- **Chat defaults.** Its own page since ADR-0136, beside the model
  connection until then (ADR-0080). A **Budgets** card holds number fields,
  each on its own line, one below another (ADR-0150), for **Context tokens**
  (at most 2,000,000,
  which `chat_defaults` reports as `context_tokens_max`; ADR-0126), **Max output
  tokens**, **Tool calls per turn**, **Tool-enabled turn timeout
  (seconds)**, and **Chat completion timeout (seconds)**, and the line on what
  holds compaction down; a **Global
  instructions** card holds the **Global custom instructions** box with a UTF-8 byte
  counter against the room left beside the longest workspace text, and **Save chat defaults**, which calls
  `settings_save_chat_defaults` with no native dialog and no settings
  revision, because none of it is a permission. What the operator types is
  kept in window memory until a save succeeds, so a redraw or a section
  change keeps it. A note says when the saved file could not be read.
  Since 0.105.1 the Git commit identity is on the **Source control** page,
  not here.
- **Git commit identity** (ADR-0134). A **Git commit identity** card, on
  the **Source control** page after the account cards since 0.105.1 (it
  followed the **Global instructions** card on **Chat defaults** before),
  holds **Commit name** and **Commit email** fields with **Save Git
  identity** and **Clear**. They call
  `settings_set_git_identity` and `settings_clear_git_identity` with the
  settings revision and no native dialog, because the identity grants
  nothing. The window checks the length, `<`, `>`, control-character, and
  edge-space rules before it calls, and shows core's refusal if it still
  differs. What is typed stays in window memory until a save or clear
  succeeds.
- **Workspaces.** **All workspaces** has **Register workspace…** in its
  header, disabled until a root is set; a **Development root** card with
  **Choose folder…** or **Change…**; a **Worktree root** card (ADR-0164)
  that shows the chosen root, or the default `<development root>/.worktrees`
  marked "(default)", with **Choose…**, disabled until a development root is
  set, and **Use default** while a root is chosen; and a **Registered workspaces** card
  with one line per workspace, showing whether its model tools are on, that
  opens its page, or a line saying when no workspace is registered. Each
  line's accessible name is its folder and that state, such as
  `/home/dev/a, Model tools on`, so a screen reader hears both. Opening
  a workspace from that list moves keyboard focus to its page's title, which
  is not in the tab order; its sidebar entry keeps focus when chosen there.
  Choosing a workspace's entry in the sidebar or that list shows that
  workspace instead and marks only its sidebar entry as the current page; choosing
  sends nothing, and the window shows the first workspace when the chosen one
  is gone, or the overview when none is left. A workspace's page opens with its folder and, on the
  right, a **Model tools** switch for `model_tools` with its state in words,
  then the meaning of **Deny**, **Ask**, and **Allow**, stated once. A
  **Permissions** card has one row each for `read`, `write`, `execute`,
  `host_services`, `task_network`, `web_fetch`, and `git`, with an icon and
  one line saying what it covers. Each permission has a
  **Deny**, **Ask**, or **Allow** control. **Git** (ADR-0134) is for the
  model Git write tool, and its information button says "Lets the model
  stage, commit, and create or delete branches with the Git tool. Reading
  Git history follows Read." A new registration shows **Ask**, and its
  confirmation names it. Under Git, a **Git worker** line (ADR-0139) says
  **Ready** or **Not offered** and, in one sentence, why: no `omgcode`
  executable beside the desktop application, a workspace folder that cannot
  be used, and on Windows a grant of the workspace that is pending or being
  revoked (`grants_unsettled`, named first, since it refuses every run), a
  worker's folder that cannot be opened now (`folder_unavailable`), a
  sandbox that cannot read the worker's folder, which it names, or one without
  its read-write grant on the workspace folder. For the
  folder case, **Grant the Git worker's folder…** calls
  `settings_grant_git_worker_folder` with the revision and the workspace only.
  For the three cases a grant causes, **Repair sandbox access…** calls
  `settings_repair_access` with the revision only (ADR-0181).
  What narrows or extends a
  permission sits in a darker panel under its row. **Granted folders** and
  **Details** (the identifier and package cache) share a row of cards, then
  the workspace's instructions have a card of their own. Information buttons expand help
  beside workspace options, including tool limits and assigned toolchains.
  Under Web fetch, **Allowed web hosts** lists the workspace's host
  patterns, each with a remove button, and a field and **Add** button add one,
  up to 100 (32 before 0.73.0, ADR-0110). Rust checks the pattern before any dialog, then adds or removes it
  through `settings_add_web_fetch_host` or `settings_remove_web_fetch_host`
  after a native confirmation, with the revision the window read. With no
  pattern it says that every fetch asks first. Under Write, the disclosure
  **File-write tool limits** holds a row for each model file-write tool's limit
  (edit, multi-edit, create, rename, and delete since 0.43.0, ADR-0063; create
  directory since 0.55.0, ADR-0079). A tool whose limit is wider than `write`
  says "Limited by Write:" and the `write` state. The **Set all** row is
  available while the disclosure is closed. It uses a **Deny**, **Ask**, or
  **Allow** control named "All file-write tools" (ADR-0090). Choosing a state sends the whole
  preference set once with all six limits at that state and `write`
  unchanged, and since 0.77.0 it shows no confirmation (ADR-0115). It marks
  a state only while all six limits share it,
  and none while they differ. Under Execute, **Toolchain profiles**
  (ADR-0107) has one switch per recorded profile of this platform, named
  "Use NAME in this workspace" and on while the profile is assigned. The
  profile's information button shows its read-only roots and PATH folders,
  with one path on each line.
  With no profile of this platform
  it says to add one on the **Toolchains** page. Turning a switch on calls
  `settings_assign_toolchain_profile` with the revision, the workspace
  identifier, and the profile name. Rust plans the grants and shows a native
  confirmation that names the workspace folder, the profile, each folder the
  workspace's sandbox is granted read and execute, and the folders that need
  an administrator or whose access could not be read, then grants and assigns
  with the confirmed plan. When the assignment fails after granting, the
  grants it made that no assigned profile needs are revoked, the
  workspace's runs those revocations withdrew are waited for, and the error
  counts any grant that could not be revoked, for its **Revoke**, and says
  when only the AppContainer profile could not be deleted. Turning one off calls
  `settings_unassign_toolchain_profile`, whose confirmation names the grants
  it revokes and says the workspace's running commands stop. A declined
  confirmation or a refusal shows the recorded state again. ADR-0147's
  per-profile **GitHub token** select is removed (ADR-0149).
  Under the **Task network** row a **Source control accounts** block has one
  switch per recorded account, named **Use <account> in this workspace**.
  Turning one on calls `settings_select_source_control_account`, whose
  confirmation names the workspace folder and the account and says that the
  model's `git push`, `fetch`, `pull`, `clone`, and `ls-remote`, and for a
  GitHub account `gh`, then get its token and network access; turning it off
  calls `settings_deselect_source_control_account`, which opens no dialog.
  The overview lists each workspace's accounts by name only. With no account
  recorded, a note points to **System > Source control**.
  Then **Granted
  folders** (since 0.80.0,
  [ADR-0118](adr/0118-grant-a-workspace-access-to-folders-outside-it.md)) lists the folders outside the workspace
  that the operator granted to it, up to 16, as `n of 16`. Each row shows the
  folder's name and display-safe folder text, **Read**, **Write**, and
  **Execute** checkboxes named for the folder, and **Remove**. Ticking or
  clearing a box sends the whole new set through
  `settings_set_granted_folder_access`; Rust confirms natively when the set
  gains an operation and applies a set that only loses operations at once,
  and a set with nothing ticked is not sent. The model's file-write tools read
  a file before they change it, so ticking **Write** also ticks **Read**, and
  clearing **Read** clears **Write** unless **Execute** is ticked, where a
  command can still change the folder. Clearing **Execute** while **Read** is
  off also clears **Write** in the proposed set. The add control follows the
  same rules.
  Flags equal to the recorded ones are still sent, so core can finish a native
  change that an earlier failure left undone; no dialog opens for them. Where
  the sandbox has permissions to set, a folder with **Execute** also shows
  **Apply again**, which sends the recorded set as it is, because after a change
  that failed halfway the record already shows the new set and a tick would
  clear it.
  **Remove** calls
  `settings_remove_granted_folder` with no dialog. Below the list, three
  checkboxes (Read ticked at first, kept while the window is open) and
  **Choose folder…** call `settings_add_granted_folder`; the button is
  disabled while nothing is ticked and when the workspace holds 16 folders.
  The request carries the workspace, the three flags, and the revision. Rust
  opens the native folder dialog, then a native confirmation that Rust
  composes from fixed words and display-safe values: the workspace folder,
  the chosen folder, the operations, that the folder is outside the
  workspace, that each operation still follows the workspace's own `read`,
  `write`, and `execute` preferences, and, on Windows only when `execute` is
  ticked, that the folder's permissions on disk change for the workspace's
  sandbox. A closed dialog or a declined confirmation records nothing and the
  window says nothing changed. The window holds and sends no path and no name:
  core derives the name, and a refusal such as the workspace folder itself,
  an overlapping folder, or a drive root shows core's display-safe reason. A
  change made while the operator decides is refused as `stale_revision`, and a
  second change while one waits as `settings_change_running`. Only the
  `settings` window offers any of this; the `main` window's `workspace_list`
  summaries carry no granted folder. Then the
  workspace identifier and its package cache root with
  **Choose…** and, when one is set, **Clear**, and one line of help: the root
  is where the trusted CLI command `omgcode packages fetch` stores downloads
  for that workspace, a trusted run exposes it read-only, and the app never
  fetches packages. Then **Custom instructions**
  (ADR-0080): a box with a byte counter and **Save instructions**, which
  calls `settings_set_workspace_instructions` with the workspace identifier
  and the text, with no dialog. Rust refuses a workspace that is not
  registered and text longer than the workspace's `instructions_max_bytes`;
  saving empty text removes the workspace's file. The counter counts against
  that room, and the window refuses longer text before sending it.

  A turn sends the global and workspace texts together under headings,
  within 16 KiB (ADR-0080). So that every accepted save can be sent, each
  save checks the pair: a workspace's room is 16 KiB less its 24-byte heading
  when no global text is saved, or less the global text and 47 bytes of both
  headings and the blank line otherwise; the global room is 16 KiB when no
  workspace has text, or 16 KiB less 47 bytes and the longest workspace
  text. Both saves hold the service's preferences lock, so neither can
  overtake the other's check, and `chat_send` reads the workspace's file
  under the same lock, so a turn sees one whole save. For the room, a damaged
  other text counts as empty. A turn sends a damaged global file as the
  built-in empty text, but refuses a workspace whose own file is damaged
  with `instructions_unreadable` until it is saved again, and that save
  checks the room. An other text that exists but cannot be read
  now leaves the room unknown: a save of non-empty text is refused with
  `preferences`, but saving empty text needs no room and always proceeds.
  The overview applies the same rule without the lock and reports an
  unknown room as a `null` `instructions_max_bytes`; the counter then says
  the room is unknown, and the window leaves the decision to Rust's save,
  which reads the other text again. Each workspace's typed draft is kept in window memory
  until its save succeeds. A note says when the saved file could not be
  read; until it is saved again, that workspace's sessions cannot send.

  **Remove workspace…** (ADR-0081) ends each workspace's page, in a card
  with a dim red edge; the scoped view has none. It calls
  `settings_unregister_workspace` with the workspace identifier and the
  revision the window read, never a path. Rust refuses an unknown workspace, a
  stale revision, and a workspace in which a chat turn is running, all
  before any dialog. A native Yes/No confirmation then names the folder,
  lists the folders its container was granted, which are revoked first and
  whose runs stop (ADR-0107), and states that its preferences, toolchain
  profile assignments, instructions, package cache selection, skill
  overrides, and checkpoint record are removed, that its files are not
  touched, and that its sessions stay and can chat without tools only. On
  Yes, the grants are revoked; when every revocation is confirmed, one
  `workspace_unregistered` event is recorded and the workspace's
  instructions file is deleted under the preferences lock. When a grant
  cannot be revoked, the workspace stays registered with the grants not yet
  revoked, the runs the revocations withdrew are stopped and waited for, and
  the command fails with `container_access_failed` or
  `revocation_incomplete`, saying how many grants were not revoked, to retry
  each one's **Revoke**, and to remove the workspace again; a grant revoked
  whose AppContainer profile could not be deleted is reported apart, because
  it is no longer listed, and when that is the only failure the message says
  every grant was revoked. When every grant was revoked but the removal
  cannot be recorded, the workspace stays registered and the command fails
  with `revocation_incomplete` after the same wait. If that file cannot
  be deleted, the command still stops and waits for the runs the removal
  withdraws, then fails with `instructions_orphaned` (a run that was not
  stopped is reported first); no turn sends the file, because `chat_send`
  checks registration and reads a workspace's instructions under the same
  lock, only while that workspace is registered. A turn that starts
  while the dialog is open is found again before the change; a turn that
  starts in the instant after that loses its tools, because every tool call
  reads the live settings. A `settings` window opened for the removed
  workspace shows the full view with the existing notice.
  A session worktree's line reads "Worktree, branch <name>", and its page
  names the workspace it came from and its branch, says it follows that
  workspace's settings, and shows its preferences as text with no control
  that changes them. It has no **Remove workspace** card: a card says to
  archive its sessions and remove it with **Remove worktree** or the CLI
  `workspace remove-worktree`, which remove its Git worktree too, and
  `settings_unregister_workspace` refuses a worktree with
  `worktree_remove_instead`. A worktree session opens with the worktree's
  folder in the status bar, and opening an archived worktree session again
  asks for the removal offer, as archiving it did.
- **System.** Four groups, each with controls (ADR-0082, ADR-0088), on three
  pages since ADR-0136: **Toolchains** holds the toolchain and
  package-network profiles, **Skills** the skills with **Import skill…** in
  its header, and **Sandbox grants** the container grants. Where grants are
  unsupported, that page says so and its card has no control. The
  window sends identifiers, counts, typed names, origins, and variables, and
  never a path; Rust opens every folder dialog and composes every
  confirmation. Core has no edit operation for a toolchain profile, a
  package-network profile, or a grant, so there is none here: remove and add
  again. Adding is not atomic with removing, which is why no edit is offered.

  **Toolchain profiles** list each profile's platform, read-only roots, path
  entries, and environment variable names, without values, and a **Remove**
  button. **Add toolchain profile** takes a name, how many read-only roots
  (1 to 16) and `PATH` entries (0 to 16) to choose, and the variables as
  `NAME=VALUE` lines, typed in the webview because they are stored in plain
  text by design; a line says never to put a secret in one. **Add profile…**
  calls `settings_add_toolchain_profile`, and Rust then opens one native folder
  dialog per root and per entry (the entry dialogs start at the first chosen
  root), shows one native confirmation with the name, platform, every root and
  `PATH` entry, and the variable names (never the values), and applies the
  change with the revision the window read. A closed dialog or a declined
  confirmation changes nothing; core's refusals (name, variables, overlap
  with the development root or application storage, a `PATH` entry outside a
  root, a name in use) come back as controlled errors after the dialogs.
  Removing is confirmed natively and stops the runs the settings then
  withdraw, as `workspace profile-remove` does; a run already started keeps
  its recorded profile. Since ADR-0107 the confirmation says the profile is
  assigned to no workspace, or names each workspace it is assigned to and
  the grants revoked there, which no profile still assigned needs.

  **Generate toolchain profiles from local packages** (ADR-0103) sits above
  the add form. It asks Rust for proposals, which core makes by reading the
  standard install folders, the operator's `PATH`, `JAVA_HOME`, `GOROOT`, and
  `RUSTUP_HOME`, and small installer-written files; it runs no program and
  never reads repository configuration such as `rust-toolchain.toml`. Each
  proposal shows its name, family, version, roots, `PATH` entries, variables
  with their values, notes, and, when core would refuse it now, the reason,
  with its checkbox disabled. A line says how many installations the list
  left out when a bound was reached. An **Assign to workspace** choice
  names a workspace on every platform (ADR-0107). On Windows each root then
  says whether that workspace's container can read it, needs a grant, needs
  an administrator to grant, or could not have its access-control list
  read; the add names and skips a folder in either of the last two states.
  Changing the choice generates a list on screen again, keeping the
  selection. A line says when the workspace lacks the active read-write
  grant on its own folder, and another that the profiles added are also
  assigned to it. **Add selected profiles…** sends the revision, the list's
  workspace or none, and the digests of 1 to 8 selected proposals; Rust
  discovers again, refuses a list that no longer matches as
  `discovery_changed`, checks every folder to grant with core's grant rules,
  shows one native confirmation that lists everything and, with a
  workspace, the folders it grants, records each profile, and then grants
  those folders and assigns the profiles to the workspace. Only folders this
  account can change are granted. The separate grant button of 0.68.0 is
  gone. A declined confirmation or a refusal keeps the list and the
  selection.

  **Package-network profiles** list each profile's origins and how many
  credentials are bound, and a **Remove** button. A line says a profile is
  configuration only: no run uses it and it grants no network access.
  **Add package profile…** sends a name and 1 to 8 origins typed one per line;
  Rust has core parse them first (a bad origin is refused before any dialog)
  and the native confirmation lists the canonical origins. Removing is
  confirmed natively; when credentials are bound to the profile's origins the
  confirmation says they are unbound and their stored keys deleted, as
  `workspace package-profile-remove` does, and `credential_orphaned` reports a
  key that could not be deleted. Binding a credential stays CLI-only.

  **Container grants** are Windows only. Elsewhere the group says so and offers
  no control, the overview's `container_grants_supported` is false, and the
  commands return `unsupported_platform`. On Windows each grant lists its
  folder, workspace, access, and state (`pending`, `active`, `revoking`) with a
  **Revoke** button. The group's help says that each workspace's commands run
  in its own AppContainer, a Windows sandbox with no access to the operator's
  files until a grant adds it, that registering a folder grants it read and
  write there, and that turning a profile on for a workspace grants its
  folders (ADR-0107). **Repair sandbox access…** above the list replaces every
  grant that no longer works and makes the missing ones, for use after a new
  copy of OMGCode is extracted (ADR-0181).
  **Grant a folder** has a **Workspace whose commands get access** select, an
  access select (**Read and execute a folder you choose**, or **Read and write
  the workspace's own folder**), and a hint that follows the access. Both
  buttons call `settings_grant_container_folder` with the workspace and the
  access. For read and execute, **Grant folder…** has Rust open the folder
  dialog. For read and write, **Grant the workspace folder…** opens no
  dialog: core accepts that access only on the workspace's own directory, so
  Rust uses the recorded one, and core still checks that the directory at
  that path is the recorded directory
  ([ADR-0104](adr/0104-grant-the-workspace-folder-read-write-without-a-folder-dialog.md)).
  A recorded path this system cannot form is refused as `invalid_request`.
  Either way Rust shows a confirmation that names the workspace, the folder
  (once, for read and write), and the access, says that the access goes to
  the workspace's sandbox, and says that the folder's access-control list
  changes on disk until the grant is revoked. A failed list
  change leaves the grant `pending` (the command fails with
  `container_access_failed`); **Revoke** tries again, and a revocation that
  fails stays `revoking`. Revoking checks the revision under the lock, stops
  the workspace's earlier runs, and needs no revision from core.

  The **Skills** group (ADR-0082): **Import skill…** calls
  `settings_import_skill` with only the revision; Rust opens a native folder
  dialog and imports the folder through the call `omgcode skills add` uses,
  so the skill arrives disabled, nothing in it runs, and core's checks apply
  (a folder named as the skill, `SKILL.md`, the size and shape bounds, at
  most 64 skills). A refusal comes back as a controlled error with core's
  code and fixed text that names no path. Each skill then has one select
  for its **Application** setting (enabled or disabled; "Not set (disabled)"
  while unset) and one select per registered workspace, shown by its folder,
  with **Inherit the application setting**, **Enabled**, and **Disabled**,
  which call `settings_set_skill_state` (a `null` workspace is the
  application scope; `skill_state` is `enabled`, `disabled`, or `inherit`),
  an **Update…** button, which calls `settings_update_skill`, and a **Remove**
  button, which calls `settings_remove_skill`. Enabling lets
  the `main` window select the skill for a turn, which sends its text to the
  model as a labelled untrusted message, so Rust shows a native confirmation
  that names the skill, its scope, and a bounded display-safe description
  before any change that leaves the skill enabled at that scope, including an
  inherit that ends enabled; a change that leaves it as it was, and every
  disable, asks nothing. Removing is always confirmed: the text says the
  registration, its settings, and its stored copy in private storage are
  deleted, the imported folder is not touched, and the skill must be imported
  again, disabled, to return. When the registration is removed but the stored
  copy cannot be fully deleted, the command fails with `package_orphaned`;
  the copy is inert, and the window reads the settings again and shows the
  skill gone. **Update…** (ADR-0168) sends the name and the revision; Rust
  opens a native folder dialog titled "Choose the skill's updated folder",
  refuses a folder of another name with `skill_name_mismatch` before any
  confirmation, and replaces the skill through the call `omgcode skills
  update` uses. The skill keeps its settings, so when the application
  setting or any workspace override enables it, Rust first shows a native
  confirmation that names the skill, the folder, and where it is enabled,
  and says it stays enabled; a skill that no scope enables is updated
  without one. The previous stored copy is deleted; when that fails, the
  command fails with `package_orphaned` and the update stands. Each select
  shows the recorded state again after a declined dialog or a refusal. The
  window shows a skill's name only; its description and body stay
  unrendered. The group lists only general skills.

  The **Review skills** page (ADR-0142), under **Reviews**, works the same way
  for review skills. **Import review skill…** calls
  `settings_import_review_skill` with only the revision; Rust opens the
  native folder dialog and imports with purpose `review`, disabled. The
  window never sends a purpose. Each review skill has only the **Application**
  select, **Update…**, and **Remove**, and no workspace is listed, because a review skill
  has no workspace override: Rust refuses one with
  `review_skill_application_only` before any dialog. The enable confirmation
  says the skill can be chosen when a review is created and that its text is
  then sent in every turn of that review as an untrusted message, and the
  update confirmation for an enabled review skill says the same of its new
  text; an update keeps the `review` purpose. The remove
  confirmation says a review that bound it can no longer run a turn. The page
  help says a review is started from **New Review** in the main window.

  The **Source control** page (ADR-0149), last under **System**, records the
  accounts that reviews and a workspace's `git` and `gh` use, and ends with
  the **Git commit identity** card described above. It replaced the
  **Review hosts** page (ADR-0143). **Add account…** opens a form in the page:
  a provider select, a name, the field the kind needs (a base URL for a
  self-hosted kind, an organization for Azure DevOps, nothing for the others),
  an optional username, and a choice of **Log in with your browser (Git
  Credential Manager)**, the default, or **Paste a token**, which adds a
  write-only password field for the token. The form does not show a fixed
  cloud address: the native confirmation names the derived REST origin. The
  scopes the kind's documentation recommends for reviews and for Git sit
  behind an information button, and say OMGCode cannot check them. With
  **Paste a token**, numbered plain-text steps under the provider select say
  how to create a token on that kind's host and change with the kind; each
  account's **Set token…** shows them too (ADR-0146). **Log in** sends
  `settings_log_in_source_control`; while GCM runs, the window shows that the
  login waits for the window GCM opens and **Cancel login**, which sends
  `settings_cancel_source_control_log_in`. **Add account** sends
  `settings_add_review_host`. Rust checks every field's shape and length and
  the token's form before any dialog, so a bad field or a
  token with a space opens none. A native confirmation then names the kind,
  the REST origin the token will be sent to, and that PR files will be
  downloaded from there; for a self-hosted kind it adds that private addresses
  are allowed and loopback is not. The form keeps what was typed after a
  refusal, empties the token as the button is pressed, and closes only when
  core has recorded the account. Each account is a card with its provider, REST address,
  base URL, organization, Git username, how it signs in (**Logged in** through
  GCM, **Signed in with GitHub**, or **Token**, which says whether it can be
  read), and the workspaces that use it. A GCM account has **Log in again**
  and a token account **Log in with your browser**, which send
  `settings_log_in_source_control_again`. An account whose token cannot be
  read says so. **Set token…** sends `settings_set_review_host_token`
  and shows no dialog, because the token goes only to the origin the host
  already records. A token typed but not sent survives a redraw only in the
  field of the same name, kind, and REST address, so a host that the CLI
  removed and added again under that name at another address starts empty.
  **Remove…** calls `settings_remove_review_host` after a
  native confirmation that says the token is deleted and, when reviews would
  close, how many. The record is removed first, the host's reviews close next
  (the desktop asks every review start in flight to stop as soon as the record
  is written, and does not wait for them; it then cancels and waits for the
  running turns of each review, and deletes the folder of each review whose
  turns ended, so a review whose turns did not end leaves only its own folder),
  and the native item is deleted last. Replacing a token asks the starts in
  flight to stop too, once the new binding is recorded. A removal or a
  replacement that core refuses before it records anything (a stale revision,
  an unknown host, or settings that changed) asks none; a replacement whose
  journal write has an uncertain outcome may have recorded the binding, so it
  asks them and still reports the error. An
  item that cannot be deleted is `credential_orphaned` and inert, and a closed
  review whose folder stayed is `review_removal_incomplete`: the host is gone,
  and removing that review from the Reviews section tries again. When both
  happen the code is `review_removal_incomplete` and the message also names
  each item that stayed. The page
  help says that every kind has a fetch adapter and none has run against a
  real host (ADR-0144, ADR-0145). Since 0.97.0 the page has no **Sign in with
  GitHub** card, because it needs an OAuth app that the operator registers
  (ADR-0148, ADR-0149). An account that signed in that way keeps its login,
  scopes, client ID, and revoke page as text on its card, and **Sign in with
  GitHub again** with the recorded client ID, which sends
  `settings_sign_in_github`. While it runs, the window's sign-in
  bar polls `settings_github_sign_in_code` and shows **Enter this code at
  https://github.com/login/device:** with the code in a read-only field,
  **Copy code**, and **Cancel sign-in**, which sends
  `settings_cancel_github_sign_in`; the code goes with the bar.
- **Workspace scope** (ADR-0071). **Workspace settings**, an icon button
  with a folder beside **Send** (ADR-0080), calls `settings_show_workspace` with
  the open session's identifier and nothing else; it is disabled until a
  session is open. Rust resolves the workspace the session was recorded in
  through the session index and the settings store, never from the webview.
  A session that is unknown, or whose workspace is not registered, is
  refused with `not_found` or `unknown_workspace`, and the composer shows the
  message. Otherwise Rust records that workspace as the window's scope in
  memory, one short mutex-protected write, and shows the `settings` window.
  Every overview carries `scope`, either `{ workspace_id }` or `null`. While
  the scope names a registered workspace, the window hides the
  sidebar and shows only that workspace's page under a bar that says so
  (ADR-0136): its folder, **Model tools**, the Deny, Ask, and Allow help, the
  permission rows, **File-write tool limits** with **Set all**, its identifier, its
  package cache, and
  its **Custom instructions**.
  It shows no development root or **Register workspace…**, and the hidden
  sidebar lists only that workspace. **All settings** calls `settings_clear_scope`, a `settings`
  command, and the window then shows the pages as before. **Settings** in
  the sidebar calls `settings_show_window`, which clears the scope first. If
  the scoped workspace is no longer registered, the window shows the full
  view with a note. The window also reads the overview when it gains focus,
  so a window that was already visible picks up a new scope; this uses no
  `core:` event permission. The scope is display state: the `settings` window
  could already change every workspace, and the scope grants and removes
  nothing. A poisoned scope lock reads as no scope.
- **Status bar.** A footer along the bottom of `main` shows the open
  session's workspace folder, its Git branch, and the approvals segment
  (ADR-0064). Until ADR-0084 it also held a **Model** provider dropdown and
  a connection message; both are removed because the model box in the side
  panel footer chooses the provider and model per session (ADR-0071, ADR-0089)
  and shows the failure or
  "The model provider was not changed." note beside its own dropdowns, so no
  connection message is lost. The footer calls no connection command, but
  its focus and tree-change refresh still asks the shared connection state
  to read `connection_status` again, so the model box follows a connection
  changed in the `settings` window. `connection_select` stays in the `main`
  capability only for the model box's **Provider** dropdown, with the native
  Yes/No dialog described there. The branch comes from
  `session_context`, which reads only `HEAD` through the anchored broker (see
  "Git branch display"). The footer reads the branch again when the window
  regains focus, when a session opens, and after a turn settles. The footer
  uses no `title` tooltips; the reason a branch is unavailable is shown as
  text. Elsewhere in `main` a tooltip holds fixed text, or untrusted text
  that is neutralised: the session row, the conversation header, a
  transcript label, and the Processes command line.
- **Git branch display.** `session_context` opens the session's registered
  workspace by its recorded root and workspace identities and reads
  `.git/HEAD`, at most 4096 bytes, without following a link. No Git program
  runs, and no Git configuration, ref, or object is read. When `.git` is a
  file of the form `gitdir: <path>`, the named directory's `HEAD` is read
  only when it lies inside the development root, from the root's own handle.
  The check compares names with the recorded root, so a pointer that spells
  the root another way (an 8.3 short name, a junction, or a `subst` drive)
  shows "Branch unavailable".
  `ref: refs/heads/<name>` shows the name, another ref shows in full, and a
  40- or 64-digit commit shows as "Detached at" its first seven digits. A
  missing `.git` shows "Not a Git repository". Anything else, a name over
  255 bytes, or a name with whitespace or a control character shows "Branch
  unavailable" with a fixed reason. The name is display-safe text and is
  never sent to the model.

Only this window receives the configuration view. The `main` window receives
only the workspace summaries of `workspace_list` (each registered
workspace's identifier, folder display text, and `model_tools`, `read`,
`write`, and `execute` states), the endpoint text of
`chat_defaults`, the model ids of `chat_models`, the enabled skill names of `session_skills`, the branch
display of `session_context`, and the connection view, the session's model,
and the profile names, kinds, and endpoints of `connection_status`. None
carries a credential.

The view reads the settings store through the same core functions as the
trusted CLI and releases it before returning. It reads no stored secret and
returns no secret value. Every path and recorded name is passed through
core's display-safe functions; a path that this system cannot represent is
shown as a fixed note. A skill's description and body are never returned.
An error is shown with its code, and **Refresh** stays available.

### Memories page

Since 0.108.0 (ADR-0169) the **Chat** group lists a **Memories** page after
**Chat defaults**. It shows saved memories, the facts and preferences OMGCode
sends with chat requests to every kind of connection, and two switches:

- **Send saved memories with chat requests.** Off keeps every memory and
  sends none. A running turn that carries chosen memories ends before its
  next request; a turn that carries none goes on, so the switch is not a way
  to stop a turn.
- **Let models propose memories (each needs your approval).** Off removes
  the `memory_propose` tool from new turns.

**Add memory** opens an editor with the text, a byte counter, after the
trim core applies, against the 2,048-byte limit, a **Scope** choice (**Global**, or one registered workspace
that is neither a worktree nor a review), and **Enabled** and **Always send**
boxes. Choosing **Global** shows a warning that every workspace's sessions
can receive the text. A search box and a **Show** filter (all, global, or one
workspace) narrow the list. Each row shows the text as plain text, its scope,
its source (typed, or proposed by a model in a named session and approved),
its revision, and its last change, with **Edit**, **Disable** or **Enable**,
and **Delete**, which asks again in the row. The row's text and the
buttons' names use core's `display_safe` text, so an invisible or
direction-changing character shows as an escape; the editor edits the saved
text and shows the escaped saved text above it, and beside **Save** core's
escape of the current draft (`settings_memory_preview`); **Save** stays off
until that preview is of the draft it would send. While a change is saved the
editor and the row buttons are locked, and a read the window asks for
meanwhile runs once it finishes. A memory of a workspace that is
no longer registered is shown as such and is never sent.

Every change carries the revision the page showed. A change that meets
`memory_conflict` or `memory_not_found` reloads the page and says so. So does
`memory_store_unconfirmed`, a change that may have been saved although
publishing it failed; an add that meets it also closes the editor, so
**Save** never sends the same text twice. A list the store could not read
says nothing about the memory being edited: **Save** and the recovery
buttons stay off until a read succeeds. When
the memory being edited changed or was deleted meanwhile, the editor keeps
the draft, disables **Save**, and offers **Use my draft over the change** or
**Add my draft as a new memory**; nothing takes the new revision without
that choice. Each request reads the settings store before it changes the
memory store, so a busy settings store fails the request before anything is
saved, never after. A store
that cannot be read shows its code in a banner and disables every control;
nothing rewrites it. A text with a known credential marker is refused with
`memory_looks_like_credential`. The page never renders a memory as markup.

### Setup guide

Since ADR-0152 the `settings` window guides a first run through five steps.
Each step shows cards the window's pages already have, wired to the same
actions, so every control sends the same command with the same arguments and
Rust opens the same native dialogs and confirmations as on its page:

1. **Workspace root**: the **Development root** and **Worktree root** cards
   from **All workspaces**, and a note on what **Fetch origin first** needs:
   task networking, a Git toolchain profile, and a source control account
   for a private remote (ADR-0164).
2. **Toolchains**: the **Toolchain profiles** card, discovery first
   (ADR-0103).
3. **Source control**: **Add account…**, the account cards (ADR-0149), and the
   **Git commit identity** card (ADR-0134), as on the **Source control** page.
4. **Model connections**: the **Connections** page's cards.
5. **First workspace**: **Register workspace…**, disabled until a root is set,
   then the page of the workspace just registered (or the first, before one
   is), without its removal card. The registration's reply names that
   workspace in `registered_workspace_id`, so a folder that was already a
   workspace selects the existing one.

A **Done** screen then sums up the root and how many toolchain profiles,
accounts, connections, and workspaces are recorded, and offers **Finish
setup**. While the guide is shown, a row of step buttons replaces the
navigation. The current step has `aria-current="step"`, and a step whose
thing is recorded shows a check and is named "<step>, done". Each step opens
with "Step N of 5", its title, one line of help, and **Skip setup**, and ends
with **Back** and **Next**, or **Skip** while nothing is recorded for it.
Moving between steps sends nothing and moves focus to the step's title. Every
control is inside the window's disabled body while a change waits.

**Finish setup** and **Skip setup** call `settings_finish_setup`, which takes
no arguments and shows no dialog. Rust writes
`<data_root>/desktop-v1/setup.json` (`{"version":1,"finished":true}`, at most
4 KiB, parsed strictly and replaced through a synced temporary file) and
returns the overview. The window then shows **All workspaces**. On a failure
the guide stays on its step with the error (`setup`) above it.

The overview's `setup_finished` says whether the guide was finished. With no
marker file, Rust decides once and records the answer: not finished when the
settings store is absent or at revision 0, finished when it has any later
revision, so an installation configured by the CLI or an earlier build never
sees the guide. Rust decides while it holds the settings store open, so the
store's exclusive lock orders the decision against the CLI or another
process; **Finish setup** writes under the same lock. An answer that cannot be written is kept in the process and written
again on each read, so choosing a root meanwhile does not end the guide. A
marker that cannot be read counts as finished and is left alone. At launch,
before any window loads, the shell asks the same question, creating the empty
store when none exists, as the window's first read would.
When setup is not finished it shows the `settings` window in front of `main`,
and the window opens on the guide when its first overview says so. Later reads
never reopen it. A scope from the main window takes precedence over the guide,
which returns with **All settings**. **Setup guide** in the navigation opens
it again at its first step. A store that cannot be read at launch leaves the
guide closed; nothing shown at launch was observed in the running shell.

### Changing settings

The five change commands call the same `ControlStore` functions as the CLI's
`workspace set-root`, `register`, `permissions`, `set-package-cache`, and
`clear-package-cache`. They use the same expected-revision check, validation,
and audit events. Each takes only identifiers, the revision the window last
read, and for `settings_set_permissions` the complete preference set:
`model_tools`, the six three-state preferences, and `write_tools`. None
takes a path. Each returns the new overview.

- **Folders come from a native dialog.** Rust opens the operating system's
  folder picker through `rfd`, modal to the settings window. The chosen path
  goes from the dialog to core and never reaches a webview. Registration
  starts the picker at the development root. No Tauri plugin and no dialog
  command exists, so no webview can open, answer, or read a dialog.
- **Widening needs a native confirmation.** These changes are applied only
  after the operator answers Yes in a native message box: setting the root,
  registering a workspace, and choosing a package cache root. The service
  composes the text from fixed words and display-safe values. Clearing a cache
  root shows no dialog. Setting a workspace's preferences and per-tool write
  limits shows none either, in either direction, since 0.77.0
  (ADR-0115): the service method takes no prompt, so no dialog can open on
  that path, and a model call at `prompt` still needs its own trusted approval.
- **No lock while the operator decides.** The service checks the revision,
  releases the store, shows the dialogs, and then reopens the store and
  applies the change with the same revision. A change made meanwhile, for
  example by the CLI, makes the request fail with `stale_revision`, and
  nothing is applied.
- **Revocation is observed.** The runs a change withdraws are listed while
  the settings lock is still held, then they and any others the settings
  withdraw are stopped and observed. A run stops even if a later change
  restores its access before its watcher reads the settings, because the
  watcher checks every recorded settings state (ADR-0061). A run that is not
  observed to stop, or a run journal that cannot be read, fails the command
  with `runs_not_stopped`, and the change stays recorded.
- **One change at a time.** While one change waits for the operator, another
  fails with `settings_change_running`. The window disables its controls
  until the answer arrives.

A closed dialog or a No answer returns `cancelled`. The window shows "No
change was made." and reads the configuration again, so every control shows
the recorded value. Any other failure is shown with its code and is followed
by the same re-read.

### Choosing the model connection

The `main` window's `connection_select` chooses the provider of **one
session** (ADR-0071). It takes the session id and a profile name, or `null` for
the default, and nothing else. Rust refuses, before any dialog, a launch
argument that fixed the connection (`connection_fixed`), an unknown session
(`not_found`), a profile core would not accept (`control`), and a choice the
session already has (`control`). It then shows the native Yes/No dialog:
"Send this session's chat turns to `<provider>` through the connection
`<name>`?" with the endpoint, and, for a hosted provider, a paragraph saying
that prompts, workspace text read by tools, and command output leave this
computer for the endpoint's host. For an `openai_compatible` profile it adds
that the address was typed when the connection was added (ADR-0092). The command takes the one settings change at a time, so a
second change is refused with `settings_change_running`. After Yes the
settings are read again, and a profile removed or given another endpoint while
the dialog was open records nothing (`stale_revision`). Only then is the
choice recorded with the endpoint that was confirmed, and the session's model
is cleared. It does not change the global default or the settings revision.
A Claude Code connection (ADR-0111) is offered to a session only. Its dialog
asks "Send this session's chat turns through the Claude Code connection
`<name>`?", names the `claude` program and the sign-in folder, and says that
each turn's messages, instructions, selected skills, and tool results go to
that program and through it to Anthropic. The record keeps the label
`claude-code:<profile>` and the profile's identifier as an optional
`profile_id`, which no other choice writes. Every turn reads the settings
store again: a profile that is gone, is no longer a Claude Code connection,
has another label, or is another profile added under the same name refuses
the turn with `session_connection_stale`. The status shows such a choice as
stale, and choosing the connection again is a change that is confirmed. Core's `resolve_claude_code`
then checks the recorded program, the sign-in folder and its overlap rules,
and on Windows every grant, with the `omgcode` executable beside the desktop
executable as the relay. A missing relay or any refusal there fails the turn
with the code `credential` and a message that starts `claude_code_unusable`,
before any process starts, and a resolved profile with another identifier
than the session's is refused as stale. The turn then runs the clients the CLI builds for
the connection, and an approval waits in the turn as for any provider.
`session_model_select` records a model for a session with no dialog; it
applies the rule `chat_send` applies (at most 256 bytes, no control
character; an empty id clears the choice). A session with no record gets one
that follows the default connection, so choosing a model never pins a
provider the operator did not confirm.
`session_effort_select` records a session's reasoning effort the same way,
with no dialog (ADR-0102). It deserializes only the seven names and `null`,
refuses an effort the session's connection does not take with
`invalid_request`, and keeps the session's model. `null` records no effort
(Default, which is not the `none` effort) and is accepted on any connection.
It runs as one settings change, so
a provider choice cannot land between its check and its save; while another
change runs, such as a provider choice awaiting its confirmation, it is
refused with `settings_change_running`. The per-session record stores it as
an optional `reasoning_effort`, omitted when none is chosen, so
`session-connections.json` keeps version 1. `connection_select` clears it.
The `settings` window's `settings_select_connection` keeps choosing the
**global default**, which sessions without their own choice follow; it uses
the same checks and dialog, and refuses a Claude Code connection. The `settings` connection commands call
the same `ControlStore` functions as the
CLI's `workspace provider-profile-select`, `provider-profile-add`,
`provider-credential-set`, and `provider-profile-remove`, with the same
revision check and validation (ADR-0064, ADR-0071).

- **Selecting needs a native confirmation.** `settings_select_connection`
  takes the revision and a profile name, or none for the default. The
  service refuses an unknown profile, a profile that cannot be chosen (core's
  selectable rule: a local kind with a recorded endpoint, or a hosted
  profile with its endpoint and a bound credential), and an unchanged choice
  before any dialog. It then asks "Send chat turns of sessions that have no
  connection of their own to Ollama through the connection `<name>`?" (or
  LM Studio, a hosted provider, or the default), with the endpoint,
  and records the choice only on Yes. It applies to turns of sessions
  without their own choice that start afterwards. When a launch argument fixed the connection, the command is
  refused with `connection_fixed`.
- **Adding needs no dialog.** `settings_add_connection` takes a name of at
  most 256 bytes and a kind. For `lm_studio` or `ollama_local` it takes an
  endpoint and no key, and records a profile with authentication `none`;
  core refuses an endpoint that is not `http://<loopback IP>:<port>/v1`. For
  a named hosted kind (`ollama_cloud` and, since ADR-0092, `anthropic`,
  `openai`, `google`, `meta`, `moonshot`, `tencent`, `thinking_machines`,
  `minimax`, `open_router`, `z_ai`, `deepseek`, and `xai`) it takes an
  `api_key` and no endpoint: Rust supplies the kind's one fixed endpoint and
  records authentication `api_key`. For `openai_compatible` it takes both an
  endpoint and an `api_key`; core applies the typed-endpoint rule of
  [provider authentication](provider-authentication.md#hosted-providers-adr-0092).
  A request that gives a local kind a key, gives a named hosted kind an
  endpoint, or omits the field its kind needs is refused as
  `invalid_request` before anything is recorded. A `claude_code` kind is
  refused the same way before its key is read: `settings_add_claude_code`
  records that connection (ADR-0111). The window names a recorded one
  **Claude Code**, marks it **Per session** with no key field or hosted
  notice, shows its program and sign-in folder, and can remove it. A new
  profile is not used until it is selected.
- **The API key is write-only** (ADR-0059 decision 6, ADR-0071 decision 5).
  The key is typed into a password field, sent once in `settings_add_connection` or
  `settings_set_api_key`, and the field is emptied as the button is pressed,
  whether the answer is success or failure. The window keeps it in no state
  object, log, or message. In Rust the request type moves it into a zeroing
  buffer on arrival, its `Debug` form is fixed text, and core's secret type
  refuses an empty key, one over 16 KiB, and (in the desktop) one with a
  control character, as one fixed `invalid_request` message that never
  repeats the key or its length. Core's credential store keeps the key in
  DPAPI or the Secret Service and binds it to the profile; no command returns
  the key, its length, or a digest of it. Because a profile cannot be bound
  before it exists, Rust opens the native store first (an unavailable or locked
  store refuses the request before anything is recorded), records the profile,
  then stores and binds the key. If storing or binding fails, the profile is
  removed again in the same locked store and a binding it gained is deleted,
  so a failure leaves no profile without a key; the settings revision still
  advances by the two recorded events. If the profile cannot be removed,
  the error is `credential_orphaned`, with the opaque identifier of an item
  that could not be deleted. A binding whose journal write failed may still be
  recorded, so then neither the profile nor the new item is removed: the
  error is `credential_binding_uncertain` and names the kept item's
  identifier (and any item it replaced), as the CLI does, for the operator to
  check with `provider-profile-show`. No error shows the key or native error
  text. `settings_set_api_key` replaces the key
  of a hosted `api_key` profile (and refuses a local kind, a `subscription`
  profile, which never holds a key and shows no **Set key…**, a profile
  recorded without an endpoint, which can never be used and whose row says
  so, or an unknown name) the way the CLI's `provider-credential-set` does: the new item is
  stored, then bound, then the old item is deleted. It shows no dialog,
  because the key goes only to the same host the profile already names
  and choosing the connection stays confirmed separately; a failure to delete
  the old item is reported as `credential_orphaned`, which says the new key is
  set and names the old item's identifier, since no profile names it any more.
- **A data folder that is not private can be repaired** (ADR-0073, ADR-0128).
  On Windows a data folder that grants another account access refuses every key
  change with `credential_storage_not_private`, and a ChatGPT sign-in, which
  opens the credential store itself, reports the same cause under the generic
  `credential` code with `credential_storage_not_private:` as the first words of
  its message. The window treats both alike. It leads its content with a solid
  red banner, which sticks to the top while the content scrolls and has the alert
  role. The banner names the problem, shows the error text, and says that
  credentials cannot be kept until the folder allows only the operator's
  account, SYSTEM, and Administrators. It holds **Correct permissions…** and an
  information button, "Correcting the permissions by hand", whose help lists the
  File Explorer steps and the three `icacls` commands for the default data
  folder, `%LOCALAPPDATA%\OMG-Software\OMGCode\data`, and says to use the
  operator's own folder if they started OMGCode with one. The text is fixed in
  the window: no path reaches the webview. The button calls
  `settings_repair_data_folder` with no arguments.
  Rust lists the folder's allow entries for principals other than the current
  user, SYSTEM, and Administrators and shows the folder and each account, by
  name and SID, in a native Yes/No dialog. On Yes it removes every allow
  entry for those accounts, refusing with `data_folder_changed` if the set of
  accounts differs when it looks again (a changed access mask for a listed
  account does not). It keeps every other entry, makes inherited entries explicit, and
  stops the folder inheriting. A folder with nothing to remove succeeds with
  no dialog. A link, an untrusted owner, an unknown entry type, or a result
  that would not give the user the rights the store needs on the folder is
  `data_folder_not_repairable`. Both the user's own entries and Windows'
  `AccessCheck` must grant them. After No, `data_folder_changed`,
  `data_folder_unreadable` (the folder could not be opened, read, or
  checked before the dialog), or `settings_change_running` (another
  settings change held the guard) nothing has changed, so the button stays
  on offer. After a repair the
  window says that only the user, SYSTEM, and Administrators have access,
  and asks the operator to try the change again. When reading the settings
  again then fails (`data_folder_repaired`) it says the same about access,
  and the error alone gives the next step: close and reopen the window.
  The key field was already emptied, so the operator types the key again.
- **Removing a connection with a stored key, or the active one, is
  confirmed.** `settings_remove_connection` removes a profile and, through
  the same core path as the CLI's `provider-profile-remove`, deletes its
  bound credential. A profile with a stored key first asks "Remove the
  connection `<name>` and delete its stored API key?", and, when it is the
  selected profile and no launch argument fixed the connection, adds that new
  turns for sessions without their own connection go to the default
  connection and its endpoint. Removing the selected profile without a key asks
  the ADR-0064 question about the default endpoint, which receives
  `OMGCODE_LM_TOKEN` when it is set. Removing any other profile shows no
  dialog. No keeps the profile, its key, and its selection. The native store is
  opened before anything is removed, so an unavailable one refuses the
  removal; a native item that cannot be deleted after the profile is gone is
  reported as `credential_orphaned` with that item's identifier. A session that chose the removed profile
  refuses its next turn with `session_connection_stale` until the provider is
  chosen again.
- **Adding, granting, and revoking a Claude Code connection** (ADR-0111). The
  add dropdown lists Claude Code last; for it the form hides the endpoint and
  key fields and says what Add does. **Add connection** sends
  `settings_add_claude_code` with the revision and the name only. On Windows
  Rust first refuses it with `invalid_request` when no `omgcode` executable
  sits beside the desktop application. Rust takes the first `claude`
  (`claude.exe` on Windows) in the absolute folders of the operator's
  `PATH`, at most 128, then in the native installer's `~/.local/bin` (and
  `~/.claude/local` outside Windows), that core accepts. It skips one whose
  folder is, or lies inside, application storage, the development root, or
  a workspace, where a model could have written it, through core's
  `claude_code_program_discoverable`. It opens a native file dialog only
  when no other file exists, and reports core's first refusal when files
  exist but each is refused. It creates a new, empty
  sign-in folder with a random name under `omgcode-claude-code` in the
  per-user local data folder. Core applies every check of `omgcode
  workspace claude-code-add` before the operator is asked: a regular program
  file, a sign-in folder that does not overlap application storage, the
  development root, or a workspace, and a valid, unused name. A cancelled or
  refused add records nothing and removes the folder. One native
  confirmation names the program, the folder, and on Windows the four
  folders to grant; core records the connection at the revision the window
  read and, on Windows, grants them. On Windows the shell then starts
  Claude's own `claude auth login` in a console window of its own, outside
  the sandbox, with no inherited handle, the folder as its working folder
  and `CLAUDE_CONFIG_DIR`, and an environment built from nothing
  (`SystemRoot`, `windir`, `SystemDrive`, `USERPROFILE`, `APPDATA`,
  `LOCALAPPDATA`, `TEMP`, `TMP`, a `PATH` of the system folders, `ComSpec`,
  `PATHEXT`, `CLAUDE_CODE_SAFE_MODE`, `DISABLE_AUTOUPDATER`, and
  `DISABLE_TELEMETRY`). The operator finishes the sign-in in the browser;
  OMGCode waits for nothing and does not read the folder's files. Elsewhere
  the confirmation names the terminal command instead. A failed grant or a
  sign-in that does not start fails the command with `control` after the
  connection was recorded, and the message names the terminal command. A
  failed write of the settings journal fails it with `connection_uncertain`:
  the connection may be recorded, so the folder is kept, and the message
  names the folder and the terminal command; the window then reads the
  settings again. The sign-in starts only for the folder Add just created,
  so on Windows the row says that signing in again is revoking, removing,
  and adding the connection again, and elsewhere removing and adding it and
  running the command its confirmation shows.
  On Windows the row lists the connection's grants and offers **Grant
  folders**, which sends `settings_grant_claude_code` to grant them again
  after a revocation. Rust refuses it with `invalid_request` when no
  `omgcode` executable sits beside the desktop application, then shows one
  confirmation that names the program's folder, the sign-in folder, the
  runtime folder, and the relay folder, and calls core's `grant_claude_code`.
  **Revoke folders** sends `settings_revoke_claude_code`; after a
  confirmation core revokes every grant and deletes the container profile,
  and Rust waits up to 30 seconds, with the settings store released, until
  the connection's running turns are observed ended. Outside Windows the
  grant command is refused with `unsupported_platform` and the row shows no
  grant buttons. Removing the connection is refused while it holds grants.
- **Signing in with ChatGPT** (ADR-0093). Choose **ChatGPT** in **Model** →
  **Add connection**. The form takes a connection name (default `chatgpt`). A
  signed-out ChatGPT row offers the same button. `settings_sign_in_chatgpt`
  takes the revision and the name. Rust refuses a stale revision, a profile
  that is not an `openai` subscription profile, one already signed in, and a
  new name the settings store would not record (for example a blank one),
  then asks "Open OpenAI's sign-in page in your browser to connect `<name>`
  to your ChatGPT plan?", which names what goes to OpenAI and says that a
  completed sign-in does not show the plan will accept OMGCode's requests.
  After Yes a new name is recorded as an `openai` subscription profile with
  OpenAI's endpoint, and Rust opens the system browser itself: the webview
  never receives the callback or a token. It receives the authorization
  address only from `settings_chatgpt_sign_in_address` (ADR-0127), once the
  browser step has begun, and only so that it can show the address for the
  operator to copy. From
  the confirmation to the end of the browser step, the window shows a bar
  reading "Confirm the sign-in, then finish it in your browser." with
  **Cancel sign-in** outside the disabled body. When Rust has the address the
  bar adds "If your browser did not open, copy this address and paste it into
  one:" with a read-only field that selects its text when focused and a **Copy
  address** button, which writes the shown text to the clipboard and reads
  nothing from it. The window asks every half second until Rust answers with an
  address, and removes the field with the bar. The address holds the sign-in's
  `state`, `nonce`, and PKCE challenge and never the PKCE verifier; only a
  callback that reaches the loopback listener Rust owns can finish the
  sign-in. A sign-out shows the bar without it. Cancel calls
  `settings_cancel_chatgpt_sign_in`, which only sets the sign-in's cancel
  token, so a cancel sent while the confirmation is open is kept. A cancel
  that arrives after the browser step but before the tokens are recorded
  revokes them (best effort) and returns `cancelled`; once the one local
  recording write starts, the sign-in completes. A failed
  sign-in shows its stable code, such
  as `plan_usage_not_granted`, and stores no token, except in two cases. When
  the write that binds the new tokens has an uncertain result, the tokens are
  kept and not revoked, and the error (`signin_binding_uncertain`) names their
  identifier and says to check it with `provider-profile-show`; if the
  profile does not name it, the operator deletes the item and disconnects
  OMGCode in ChatGPT's settings. When the
  binding certainly failed but the new token item could not be deleted, the
  session is revoked (best effort) and the error (`signin_not_recorded`) names
  the item's identifier; the item may remain in the operating system's
  credential store, and the operator deletes that named item there. A
  settings change during the browser step that makes the recording stale or
  refused stores nothing and returns the `control` conflict or refusal; the
  operator reads the settings again and signs in again. A sign-in or
  sign-out that was recorded but whose settings could not be read again
  for the window is `signed_in_unread` or `signed_out_unread`, which says
  the change took effect and to reopen the window. A signed-in
  row reads
  "Signed in with ChatGPT as `<email>`", carries a **ChatGPT plan** chip and
  no API key field, and offers **Sign out**, which asks "Sign `<name>` out of
  ChatGPT?" and calls `settings_sign_out_chatgpt`. From the confirmation to
  the end of the revocation the same bar reads "Confirm the sign-out. OMGCode
  then asks OpenAI to end the session, which can take a minute." with
  **Cancel sign-out**, which calls the same cancel command. A cancel before
  the sign-out holds the session lock returns `cancelled` and changes
  nothing; a later cancel stops the wait for OpenAI, and the sign-out is
  still recorded here as unconfirmed. When OpenAI did not
  confirm the revocation the window says so and points to ChatGPT's
  settings. A token slot that could not be deleted makes a recorded
  sign-out `credential_orphaned`, naming each slot's identifier and saying
  whether OpenAI confirmed the revocation; a sign-out whose record is
  uncertain is a `credential` error whose `signout_uncertain` message names
  them instead. A signed-in connection cannot be removed. A ChatGPT profile
  recorded without OpenAI's endpoint shows the no-endpoint note and offers no
  sign-in, because core would refuse it. No real sign-in was
  made from the shell, and the browser launch is not driven by a test.
- **Ollama context length.** OMGCode cannot set Ollama's context length over
  this API. Set it in Ollama, for example with `OLLAMA_CONTEXT_LENGTH`, and
  give the composer the same context size.

## Approvals

A model tool call needs a trusted single-use approval when its effective
state is `prompt`, labelled **Ask** in workspace settings. Since 0.83.0
(ADR-0129) new workspaces start with **Model tools** on and at **Allow** for
reads, writes, execution, and web fetch, and at **Ask** for host services and
task networking; before, execution and web fetch started at **Ask** and model
tools off. A model command then runs without an approval once a toolchain
profile is assigned to the workspace, and a fetch still asks until its host is
on the allowlist. Per-tool write limits can
require approval for individual write tools
([agent instructions](agent-instructions.md#approval-records),
[deny, prompt, or allow](workspace-permissions.md#deny-prompt-or-allow-adr-0063)).
Since 0.64.0 (ADR-0098) the `web_fetch` tool needs one under Prompt, and under
Allow for a host that is not on the workspace's allowlist. Since 0.108.0
(ADR-0169) every `memory_propose` call needs one, whatever the preferences
say: its review shows the scope, with a warning for a global one, the exact
text, and that a model proposed it, and the queue tile reads **Memory**.
A call whose state is Allow needs none otherwise. The CLI
commands `approvals list`, `show`, `approve`, and `deny` still work and remain
the surface for headless use. The approvals window is a second surface for the
same records. It adds no authority. Core still enforces single decisions,
expiry, the settings revision, and the writers-stopped acknowledgement.

The flow:

1. A chat turn makes a call whose state is Prompt. Core records a pending
   approval, and the turn waits for the decision (ADR-0063). It publishes the
   exact call it waits on so that the approvals window can review it.
2. The `main` window polls `approvals_summary` every 3 seconds and shows the
   pending count. It can show the approvals window and nothing more.
   Since 0.69.0 (ADR-0105) Rust also shows the approvals window as soon as a
   desktop turn starts waiting, before the wait begins, through an observer
   the shell registers with the service at startup. The observer posts one
   closure to the event loop, which checks the foreground and acts in the
   same callback. When OMGCode owns the foreground window (on Windows, read
   with `GetForegroundWindow`), the window is unminimized, shown, and
   activated with `SetForegroundWindow` alone, not tao's `set_focus`. When
   another application owns it, or Windows refuses, the window is shown and
   its taskbar button flashes until the operator comes to it, and the
   foreground is not taken: on Windows that would send the other
   application a simulated key press. No
   webview can trigger this, and the window decides as below. An approval
   recorded by a CLI turn shows only in the count.
3. The operator opens the `approvals` window, or it opens itself (step 2).
   It polls `approvals_list` every 3
   seconds. Polling stops while a window is hidden. Since 0.69.0 (ADR-0105)
   it also lists again when the window gains focus, so a request that
   brought it forward is listed without waiting for the next poll; a new
   request never replaces the one under review. Since 0.45.0 (ADR-0065)
   the window shows a queue beside a review pane; each column scrolls on its
   own, and below 720 pixels wide they stack. Since 0.66.0 (ADR-0101) the
   line between them moves, to widen the queue or, stacked, make it taller
   (see [section dividers](#section-dividers)). The queue has two tabs:
   **Pending (n)**, the pending records soonest-expiring first as selectable
   rows with a countdown, and **History (n)**, the 50 most recent decided
   records, newest first. Decided records therefore never push the review
   or its buttons down. Until ADR-0167 a History row had no control; it is
   now a selectable row with a state chip where a pending row shows its
   countdown (see [decided records](#decided-records)). Since ADR-0137 the
   queue is drawn like the `settings` navigation: rounded rows on a panel,
   each led by a decorative tile with its operation's icon (a terminal for a
   command, an eye for a read, a pencil for a file change, a branch for a Git
   push or a Git change, and a globe for a web fetch), and the row under
   review has an orange edge and tile. When a row's text would be narrower
   than 110 pixels, its countdown or state moves to a line of its own at the
   right, so at the queue's 200-pixel minimum the operation and the start of
   the summary stay visible. An empty tab shows a large tile over its one
   line.
4. The window selects a record: the soonest-expiring pending one when it
   opens, and the next one whenever the selected record stops being pending
   (decided, expired, or gone). A poll that only adds a record keeps the
   selection. The operator can select another row by clicking it or with the
   up and down arrow keys in the pending list, or a decided record the same
   way in the History list, which keeps it selected until the operator
   chooses the **Pending** tab or another row; Escape in the review returns
   focus to the selected row on whichever tab lists it. Each selection calls `approval_detail`, and
   only the answer to the newest request is shown, because a newer request
   replaces the review token. Core
   looks for the recorded tool request that the approval is bound to by
   recomputing the approval digest with the same function the tool handler
   uses. The result is one of three bindings:
   - `exact`: a recorded request reproduces the digest. The window shows the
     request fields and a review token.
   - `stale`: a request of that kind exists but no digest matches, for example
     because the file or the settings changed. The window shows no arguments
     and offers Deny only.
   - `not_found`: no recorded request exists to review. Deny only.
5. For a file change, the operator must tick the writers-stopped checkbox. This
   is the operator's statement that no other process is writing the file.
   Neither this window nor the CLI detects a concurrent writer.
6. Approve is enabled only for an `exact` binding with a token, after the
   checkbox for a file edit, and one second after the review panel renders.
   It is never the default focus. Every newly shown review, including the one
   the window moves to after a decision and one loaded again after an expired
   token, starts with the checkbox unticked and its own one-second delay. When
   the operator selects a record or the window moves on after a decision,
   focus goes to the review heading. No key approves or denies. The effect
   line, the checkbox, and **Deny** and **Approve** stay in a bar at the
   bottom of the review pane; the request digest, tool identifier, and
   binding are in a collapsed **Technical details** section. Since ADR-0137
   the review opens with a page header: a **Review** eyebrow, the operation
   as the title, the tool under it, and the status chip on the right. The
   request fields are one **Request** card, each change is a card with its
   line difference in a darker panel, **Technical details** is a card, and
   the bar at the bottom is a card whose top corners are rounded.
7. `approval_decide` redeems the token against the record's current digest in
   the same critical section as the decision, then calls core to approve. A
   token is random, single use, bound to the approval identifier and digest,
   valid for 120 seconds, and kept in memory only. A new detail request for the
   same approval replaces it. At most 64 tokens are outstanding. Deny needs no
   token. **Allow host** (ADR-0110) redeems its token before its native
   confirmation opens, and the token returns the host core's review found.
8. The waiting turn sees the decision within about 250 ms. An approved call
   is dispatched again, so every live check and digest is repeated, then it
   consumes the record and runs through the broker, the trusted runner, or
   checkpointed apply, in the same turn. A denied call ends with
   `approval_denied` and the turn continues; cancelling the turn ends the
   wait and leaves the record pending. The time spent waiting does not count
   against the turn deadline.

The detail reports `waiting`, which is true only when a turn waits on that
approval now. Above the decision buttons, an exact pending review states the
effect: "Approving runs this request now" when its turn is waiting, or that
approving runs nothing now and only lets the model's next identical request
run once, for example after the turn was cancelled or from the CLI. The
window's introduction says the same.

Reviewed fields:

- **Command:** Profile, Program, Arguments (numbered, one per line), Working
  directory, Network (`off`), Host services (`off`), Time limit (`20 seconds`),
  and Output limit (`4096 bytes per stream`).
- **Edit:** File, Old text, New text, Size, Current SHA-256, and Proposed
  SHA-256. The multi-edit tool numbers its texts (`Old text 1`, `New text 1`,
  and so on), and the create tool shows File, Size, SHA-256, and Content.
  Since 0.45.0 the window draws each old and new pair as a line difference,
  labelled **Changes** or "Edit 1 of N", with `-`, `+`, or a space before
  each line and runs of more than six unchanged lines collapsed to "N
  unchanged lines" with three lines of context. The difference is computed in
  the window from the display-safe text, over at most 2,000 lines a side and
  an edit distance of at most 2,000; past either bound it shows the two blocks
  and "Too large to compare line by line.". A create shows its content as
  added lines, or one block past 2,000 lines.
- **Create directory:** Directory (ADR-0079).
- **Rename:** From, To, Size, and SHA-256 of the source. The review is stale
  once the source changed or the destination exists.
- **Delete:** File, Size, and SHA-256. The review is stale once the file
  changed or is gone.
- **Read:** Action (`Read a file` or `List a directory`), Path, and `Most bytes` or
  `Most entries`, and, since 0.79.0 for a file read that starts after its first
  byte, `Starting at byte` (ADR-0114). Reviewing it reads no file.
- **Web fetch** (since 0.64.0, ADR-0098): URL, Host, Host on the allowlist
  now (`yes` or `no`), Offset, and Maximum bytes. The URL is shown whole,
  escaped to one line. An exact pending review adds "Approving sends this
  exact URL, including its path and query, to that host.", and, when the
  host is not listed, "This host is not on the workspace allowlist." A web
  fetch needs no writers-stopped checkbox, and its decision sends
  `writers_stopped: false`. Reviewing it fetches nothing and reads no file.
  Since 0.73.0 (ADR-0110) the detail also reports `allow_host`: `offered`
  with the exact host, `not_allow`, `full`, or `unavailable`, which core's
  review decides. When it is `offered`, a third button, **Allow host**, sits
  between **Deny** and **Approve**, waits the same second as **Approve**, and
  a note says that it approves this fetch and adds the host to the
  workspace's allowed web hosts after a system dialog. `not_allow` shows
  "Allow host is offered only while Web fetch is Allow. Under Prompt every
  fetch asks, even from a listed host." and `full` shows that the workspace
  lists the most web hosts it can. The button sends `approval_decide` with
  the decision `allow_host` and the review token, never a host: Rust takes
  the host it kept with that token. Rust then shows a native confirmation,
  modal to the approvals window, that names the host and the workspace
  folder. If the operator declines it, the window says "Allow host was
  cancelled. Nothing changed." and reviews again, because the token was
  spent. On success the result reads "Decision recorded: approved." followed
  by "*host* is now an allowed web host." Core appends the approval and the
  host in one hold of the settings store; the waiting fetch runs under the
  standing allow, and other pending approvals become stale
  ([workspace permissions](workspace-permissions.md#web-fetch-adr-0098)).
- **Git change** (since 0.85.0,
  [ADR-0134](adr/0134-write-git-changes-for-the-model-behind-a-git-preference.md)):
  the operation `git_write`, shown as **Git change** in the queue and the
  review, with the fields that `prepare` found. **Operation** is `stage`,
  `unstage`, `commit`, `branch_create`, or `branch_delete`. A stage lists
  **Paths**, each with `added`, `modified`, `removed`, or `unchanged` and its
  size in bytes; an unstage lists **Paths**; a commit shows **Branch**,
  **Parent** (`none (first commit)` for an unborn branch), **Staged paths**
  (at most 200, then "and N more"), and the **Message**; a branch creation
  shows **Branch** and **Target**, and a deletion **Branch** and **Tip**. Every
  value is display-safe text. The digest binds that repository state, so the
  review is `stale` once a staged file, the index, `HEAD`, or a branch moved.
  A Git change needs no writers-stopped checkbox, and its decision
  sends `writers_stopped: false`. Reviewing it starts the worker described
  below and changes nothing.

Review reads only what the approval needs:

- Only `command`, `file_read`, `file_write`, `network`, and `git_write`
  approvals can be reviewed.
- Opening a command approval changes nothing.
- Opening a Git change approval (ADR-0134) runs the `prepare` step of up to
  four distinct recorded `workspace_git_write` requests, newest first, in the
  confined `omgcode git-worker` and never in the desktop process, with the
  settings store released while it runs. It reads the repository and writes
  nothing, and it uses the `omgcode` executable beside the application as its
  program. With no program the binding is `not_found`. A worker that cannot
  run, a settings change while it runs, or a repository that no longer
  reproduces the digest gives `stale`. Either way the window offers Deny only.
- Opening a file-write approval makes one audited broker read of the target
  file (two for a rename, which also reads the destination), under the same
  live `read` requirement as the tool, and writes one audit record per read.
  It tries at most eight distinct candidate requests, newest first.
  It happens only when the window shows that approval's review, never while
  listing. Since 0.45.0 the window shows a review when the operator selects a
  record and also when it selects one itself: on opening, and when the
  selected record stops being pending. Each of those is one detail request,
  so each shown review makes the reads of one detail request: one, or two for
  a rename. If a detail request fails, the error stays on screen until the
  operator selects a request or a review is shown; the window does not retry
  it, because each retry would be another audited read.
- Opening a record that is no longer pending reads nothing.
- Review does not check that the approval is still unexpired. Core checks that
  when the record is consumed.
- While a turn waits on an approval, the review uses the call the turn
  published instead of reading the locked journal. Core still recomputes the
  digest from that call and the live workspace, so only the recorded request
  can be `exact`. While a turn runs for any other reason, its journal is
  locked on Windows, so the detail request reports `busy` until the turn
  ends.
- Tokens are lost when the application exits. The operator reviews again.

Display-safe text. Core renders the fields the window shows, plus session
titles, folders, and approval summaries. Control characters other than the line
feed, the soft hyphen, bidirectional and zero-width characters, variation
selectors, tag characters, and several other invisible format characters become
visible `\u{xxxx}` escapes. A backslash that could forge such an escape is
escaped too. The character list is `is_hidden_format` in
`crates/omgcode-core/src/turn.rs`. It does not cover look-alike letters
(homoglyphs), mixed scripts, or ordinary spaces. An operator can still be
misled by a request that uses such text.

### Decided records

Since ADR-0167 `approval_detail` describes a decided record from the records
instead of the live workspace. Core's `review_recorded_approval` reads the
model action journal for the calls that asked for, were denied, outlived, or
consumed the approval, keeps those of the approval's own session and
workspace (and its digest, when the record holds one), and parses the session
journal's tool requests with those call identifiers with the dispatcher's
parser. The bindings are:

- `recorded`: one distinct request. The detail carries its tool and the
  fields of the pending review, less every value that review read live: an
  edit's or delete's size and digests, a rename's source size and digest, the
  host allowlist, a command's network and source control accounts, and a Git
  write's parent, target, and per-path changes. A create keeps the size and
  SHA-256 of its own content. A memory proposal shows its scope, the text
  the store would save, and its source, but not the workspace folder the
  pending review read from the settings (ADR-0169).
- `ambiguous`: the records tie the approval to requests that differ, for
  example a call identifier a model reused in another turn. Nothing is shown.
- `not_found`: no retained record, a turn that was cancelled while it waited
  (its refusal names no approval), a session the index no longer knows, or a
  Git push.

None carries a token, `waiting` is false, and nothing in the workspace is
read. The review shows a **History** eyebrow, the record's state as its chip,
a line that says the request is shown from the session's records and what is
not repeated, the **Request** card and change views, and no decision bar.
`approval_decide` still refuses a decided record with `not_pending`. The
action journal keeps four archives besides its active file, so an old
record's request can be `not_found`.

## Git status tab

`workspace_git_status` and the view in `ui/src/main/git_tab.ts` show the open
session's Git branch and changed files, read-only
([ADR-0085](adr/0085-read-git-status-with-gix-without-running-programs.md)).
The **Git** tab of the right-hand panel shows `createGitTab()` with the
`gitStatus` rail icon, and its styles are part of `ui/src/styles/main.css`. It
reads when it is shown, when the open session changes while it is shown, and
when a turn settles, so the status run never starts for a hidden tab; see
[right-hand panel](#right-hand-panel).

- **Scope.** The command takes only a session id. Rust resolves the session's
  recorded workspace, opens it by its recorded identities as the branch reader
  does, and refuses an unregistered workspace with `unknown_workspace`. A
  folder with no `.git` is the `not_repository` state, shown as "Not a Git
  repository.", not an error. When `.git/HEAD` cannot be read, the anchored
  handle names what `.git` is, and nothing is followed: a `.git` file (a
  linked worktree or submodule pointer) shows "Git status unavailable: the
  .git entry is a file, so linked worktrees and submodules are not shown",
  except in a session worktree's workspace, whose status is read through the
  parent's recorded `.git` (ADR-0164); a
  `.git` folder without a readable `HEAD`, and a `.git` link or special entry,
  each show their own reason.
- **No program runs.** The repository is read in process with the `gix` crate,
  opened with isolated permissions (no system, global, user, or environment
  configuration, no includes). Every section of the repository's own
  `.git/config` is rejected, so a `filter.<name>.*` or `diff.<name>.*` command
  is never known, and `core.fsmonitor` is read by nothing. No hook runs.
  Submodules are ignored. The status run writes nothing, not even the index.
  A test sets each of those keys to a command that would create a marker file
  and asserts that none appears.
- **Result.** The branch is the same view as the status bar's. Up to 1,000
  changed paths are sorted by path, each with a `HEAD`-to-index state (added,
  modified, deleted, renamed, type change) and an index-to-worktree state
  (modified, deleted, untracked, conflicted). An untracked folder is one entry
  with a trailing `/`. `truncated` is true when more paths changed. A run that
  takes over 10 seconds is interrupted and reported as unavailable. A path is
  display-safe text, lossy for non-Unicode names, and never used as a path.
  The command runs on the blocking pool.
- **View.** A branch line and a **Refresh** button, then the paths grouped as
  **Staged**, **Changed**, **Untracked**, and **Conflicted**, each row a
  state letter (`A`, `M`, `D`, `R`, `T`, `?`, `U`) and the path. A path both
  staged and changed appears in both groups. The letter's tooltip is fixed
  text such as "Staged: added"; a path is never placed in a tooltip. "No
  changes." shows for a clean repository, a note shows when the list is
  truncated, and an error shows as text. `showSession(null)` clears the view
  and a new session reads again; an older answer is dropped.
- **Files.** Each path carries `openable`, true when the path can name a
  workspace file: false for a lossy path, a deleted file, an untracked folder,
  an entry Git or the disk records as a link or other non-file or as a type
  change, a path the display escaping changed, or one whose `/`-split
  components fail the Files tab's checks. An openable row has the file menu of
  [viewing and opening a file](#viewing-and-opening-a-file) (ADR-0155).
- **Mock.** `npm run dev` answers `workspace_git_status` with a small fixed
  status that includes a markup-like name.

## Viewing and opening a file

`workspace_file_view`, `workspace_file_diff`, `workspace_file_handlers`, and
`workspace_file_open_with`, with `ui/src/main/file_menu.ts`,
`ui/src/main/file_viewer.ts`, and `ui/src/main/diff_rows.ts`, let the operator
look at a file, compare it with its version in `HEAD`, or open it in an
installed application
([ADR-0155](adr/0155-view-a-workspace-file-and-open-it-with-an-installed-application.md),
[ADR-0160](adr/0160-diff-a-changed-file-against-head-wrap-viewer-lines-and-widen-the-side-panel.md)).

- **Menu.** A right-click, the context-menu key, or Shift+F10 on an openable
  file row in the Files or Git tab opens a menu anchored to the row: **View**,
  **Diff** in the Git tab only (ADR-0160), then **Open with** and the applications Rust lists, the default first and
  marked "(default)". Enter or a double-click on the row views the file. One
  menu is open at a time; Escape, a click outside, or changing the session
  closes it. While a confirmation is open every item is disabled. A declined
  confirmation closes the menu quietly, and any other failure is shown in the
  menu as text.
- **Scope.** Each command takes the session id and `path`, the relative name
  components of one file, checked as `workspace_entries` checks a folder's
  and refused when empty. Rust resolves the session's registered workspace, or
  its open review folder, and releases the settings lock before the file
  system is touched. No command takes a host path or a program, and no
  answer has the file's host path. On Linux a handler identifier is a
  desktop-file id; on Windows it is the shell's handler name, usually the
  program's path. None needs the `read` preference, is a
  model action, or is journaled.
- **View.** One broker read of at most 1 MiB, which refuses links, special
  and multiply linked files, the `.OMGCode` store, and anything outside the
  workspace. The state is `text` (UTF-8 with no NUL byte), `binary`, or
  `too_large`, and only `text` returns content. The viewer is a modal dialog
  that draws each line as its own text node in a numbered row; it renders
  nothing. A file over 20,000 lines is one text node in a `<pre>` with no
  numbers or marks. A newer read replaces an older answer.
- **Diff** (ADR-0160). `workspace_file_diff` reads the working file as
  **View** does and the `HEAD` version in process with `gix`, from the
  repository the Git tab opens, with no program, filter, attribute, or diff
  driver; a `HEAD` entry that is not a regular file is `unavailable`, and no
  entry, or no commit yet, makes every line added. The blob is read only
  from the workspace's own `.git/objects`, checked through the anchored
  handle first: an alternate object store (an `objects/info/alternates`
  entry other than an empty, single-link regular file; ADR-0165), a linked
  object folder or pack,
  or a linked or hard-linked object file makes the answer `unavailable`. Each side is at most
  1 MiB. Lines are compared with `gix`'s histogram diff; when `HEAD` holds no
  CR and the working file has CRLF endings, they are compared as LF and the
  answer says so. The state is `text`, `binary`, `too_large`,
  `not_repository`, or `unavailable` with a fixed note. The webview splits
  both texts into lines and refuses runs that do not add up to them.
  **Stacked** shows both line numbers, a sign, and the text; **Side by side**
  shows `HEAD` on the left and the working file on the right, pairing each
  block's removed and added lines in order. A changed line has a tint, a
  `+` or `−` sign, a bar at its start, and a hidden "Added" or "Removed" for
  screen readers. The tints and signs stay apart under simulated
  deuteranopia and protanopia, which `tests/tokens.test.ts` checks. At most
  20,000 rows are drawn. A review session is refused.
- **Wrap lines** (ADR-0160). A toggle in both views. Off, a long line scrolls
  sideways; on, it wraps, and a `↩` mark, hidden from screen readers and not
  selectable, sits at the end of each visual row the line continues past.
  The marks are measured after layout and redrawn when the width changes.
  The choice and the diff layout carry over to the next file, so closing
  the viewer keeps them; they last until the `main` window closes or
  reloads, and nothing is stored.
- **Handlers.** On Linux Rust reads the XDG desktop entries, `mimeapps.list`,
  and the shared-mime-info glob, alias, and subclass files in process, and
  runs nothing; it does not enter a linked folder inside `applications`, and
  each data folder gets a fair share of the directory entries read. Hidden,
  `NoDisplay`, `Terminal`, and other-desktop entries,
  and entries whose program is missing or whose `Exec` line cannot be parsed,
  are left out, as is an entry that puts `%f`, `%F`, `%u`, or `%U` inside a
  quoted argument or after a shell, interpreter, or launcher such as `sh -c`
  or `env` (ADR-0159). On Windows it asks the shell for the extension's recommended
  handlers, one call at a time on a COM thread with a 10-second wait; a busy
  shell or a late answer is an error, not an empty list. At most 24 are
  listed. Each is a display-safe name, an identifier, and a default flag. A
  review folder's file, once found, gets no handlers and a note.
- **Open.** Rust finds the file and the chosen handler first, and refuses an
  identifier that is not offered for that file. A native confirmation names
  the file, the application, the program, and the host path, and says the
  application runs as the operator outside the sandbox, that a model may
  have written the file, and that the application opens the path, which can
  be replaced after OMGCode's last check. After the operator confirms, Rust resolves both
  again, and starts nothing if the file no longer passes the workspace-file
  checks or resolves to another path, or if the handler differs in any field:
  name, program, or on Linux its arguments or working folder. One ordinary
  file replaced by another at the same path is not detected, and the
  application opens the file by path after the check. On Linux the entry's
  `Exec` line is split by the specification's quoting rules, the file's path
  is one argument (its `file:` URI for `%u` and `%U`), an empty argument stays
  one, and the program starts directly, with no shell, in a new process group
  with null standard streams. On Windows the shell handler is invoked with the
  file; a call still running after 10 seconds is reported as an unknown
  outcome, not as done. OMGCode does not supervise or confine the
  application.
- **Not verified.** The Windows handler list and launch have not run, and no
  application was opened from the running desktop.
- **Mock.** `npm run dev` answers the four commands with fixed text, binary,
  and too-large files, a fixed comparison with a long line, and two fake
  applications, and starts nothing.

## Updates

**Check for updates** asks GitHub for a newer OMGCode and saves a package
where the operator says. The operator installs it
([ADR-0162](adr/0162-check-github-for-a-newer-version-and-download-it-for-the-operator-to-install.md)).

- **Off by default.** The **Updates** page under System in the `settings`
  window has the switch, this version, the last result, and **Check now**.
  The switch and one dismissed version are kept in
  `<data_root>/desktop-v1/updates.json`; a missing or unusable file is off.
  Turning it on or off needs no confirmation and contacts nothing.
- **Version.** The `main` window's title shows this build's version after
  **OMGCode**, smaller and in the muted colour, from `app_info`.
- **Check.** While the check is on, the `main` window asks `update_check`
  when it opens and every five minutes while visible. Rust sends one `GET`
  to `https://api.github.com/repos/OMG-Software/OMGCode/releases/tags/latest`
  at most once every six hours, with no credential, proxy, cookie, retry, or
  redirect. The version comes from the asset names,
  `omgcode-<version>-<platform>`, which must all agree. The last result is
  kept in memory only; a check that ends after the switch was turned off
  records nothing.
- **Notice.** When the release names a later version, a notice above the
  status bar names it and lists this platform's packages, the recommended one
  first: the Windows archive, or on Linux the package named for the
  `os-release` `ID` and `VERSION_ID`, else that release's archive. Every
  package is x86-64, so another architecture is offered none. A release
  replaced with the same version and other packages redraws the list.
  **Dismiss** hides that version's notice until a check finds another or
  **Check now** runs.
- **Download.** **Download…** sends the package name. Rust opens a native
  save dialog in the Downloads folder with the release's file name, fetches
  `SHA256SUMS` and the package from
  `https://github.com/OMG-Software/OMGCode/releases/download/latest/`,
  following HTTPS redirects only to `github.com`,
  `objects.githubusercontent.com`, or `release-assets.githubusercontent.com`,
  and renames a hidden `.part` file, which only the operator can read on
  Linux, onto the chosen name only when the size and SHA-256 match. The
  notice then says the file name and digest. Nothing is opened, unpacked, or
  installed.
- **Limits.** The packages are unsigned, and `SHA256SUMS` comes from the
  same release, so the check finds a damaged or swapped download, not a
  replaced release. No proxy is used. A process that ends during a download
  leaves its `.part` file. No request has reached GitHub from a running
  shell, and no native save dialog has been opened.

## Security properties and limits

What the design does:

- **Two enforcement layers.** Every command is declared to the Tauri build, so
  each needs an explicit permission in a capability file. The `main` file does
  not grant the three approval commands or any of the thirty-two settings-window
  commands. The `settings` file grants only those thirty-two. Every handler also calls the Rust
  window policy as its first statement. A capability file edited by mistake
  does not expose a decision to `main`.
- **No `core:` permissions.** Neither window is granted any Tauri core
  permission. Adding one needs an ADR.
- **One style write.** `ui/src/ui/size_property.ts` sets one of a fixed list
  of size custom properties to a whole number of pixels from 0 to 16 384, or
  removes one, through the CSSOM, and throws for any other name or value
  (ADR-0072, ADR-0101). `ui/src/main/layout.ts` passes the column widths and
  `ui/src/ui/splitter.ts` the section sizes, each computed and clamped. No
  other frontend code sets a style, and no text reaches one;
  `tests/security.test.ts` checks both.
- **An operator terminal.** `terminal_open` starts a program, as does
  `workspace_file_open_with` (below). It takes no program, folder, argument, or environment
  from the webview, shows a native confirmation that names both, and runs the
  shell as the operator, unconfined (ADR-0124). The guards that keep it
  narrow are the window policy, the confirmation, the absence of any model
  path, and the screen's inert rendering; `tests/layers.rs` lists
  `terminal_open` and `workspace_file_open_with` as the `main` handlers
  besides the two provider choices that may open a dialog.
- **Opening a file elsewhere.** `workspace_file_open_with` starts an
  installed application that Rust found for one workspace file, as the
  operator and unconfined, after a native confirmation that names it and its
  program; it takes a listed identifier, never a program (ADR-0155).
- **A names-only file tree.** `workspace_entries` lets the `main` webview learn
  the file and folder names of the open session's registered workspace without
  the `read` preference (ADR-0083). It returns no content, size, or date,
  hides the `.OMGCode` store, never follows a link out of the workspace, takes
  no host path, and grants nothing. `workspace_file_view` returns one file's
  text, at most 1 MiB, when the operator chooses **View**, through the same
  broker rules (ADR-0155). `workspace_file_diff` returns the same file's text
  and its `HEAD` version's, each at most 1 MiB, when the operator chooses
  **Diff**; the `HEAD` version is read in process with no program run
  (ADR-0160).
- **No host paths.** No command accepts a host path; `workspace_entries` and the four
  file commands take only relative name components that Rust validates and resolves below the
  session's workspace. The service returns no journal
  path, no data root, no token, and no tool output digest. The path-like
  text the `main` window receives is: workspace folder display text; the
  Files tab's names, which are names and kinds only, at most 512 per folder,
  with `.OMGCode` hidden and no link followed (ADR-0083); the Git tab's
  changed paths relative to the workspace, as lossy text, at most 1,000
  (ADR-0085); and the Processes tab's program text, escaped to one line and
  at most 256 characters, which can be the run's resolved program path
  (ADR-0086); and, for **Open with**, each application's display name and
  handler identifier, which on Windows is the shell's handler name and
  usually the program's path (ADR-0155). The view shows all of it as text
  nodes. `workspace_entries` and the four file commands take listed names
  and Git paths back, as relative components, and `workspace_file_open_with`
  takes a handler identifier back only to look it up in a list Rust builds
  again; it never runs it as given. The
  `settings` window also receives the recorded development root, profile
  roots and path entries, package cache roots, and grant folders, all as
  display-safe text. No command takes any of them back as input. A settings
  change gets its folder from a native dialog that Rust opens.
- **Endpoint and token outside `main`.** The `main` webview cannot supply an
  endpoint, choose the credential source, or read the token. It may only
  request a recorded profile, or the default, for one session with
  `connection_select`; Rust records it only after the operator confirms a
  native dialog, and not at all when a launch argument fixed the connection
  (ADR-0064, ADR-0071). The `settings` window chooses the global default
  through the same check and dialog. No webview reads a token. A stored credential goes only to the endpoint
  recorded with its profile (ADR-0048).
- **An API key crosses the `settings` webview once.** The operator types an
  hosted connection's key into a password field of the `settings` window
  (ADR-0059 decision 6, ADR-0071 decision 5, ADR-0092). A review host's token
  does the same (ADR-0143), through `settings_add_review_host` or
  `settings_set_review_host_token`. The key is in that webview's memory
  while it is typed and in one IPC message (`settings_add_connection` or
  `settings_set_api_key`); the field is emptied as the button is pressed,
  whether the command succeeds or fails, and the window holds the key in no
  state object, storage, log, or message. That is a weaker boundary than the
  CLI's standard input, and it is the cost the operator chose over a native
  prompt. The window renders no model- or repository-controlled text, which
  narrows who can reach it. Rust moves the key into a zeroing buffer on
  arrival (zeroing reduces, and cannot guarantee, the removal of copies the IPC layer
  or the operating system make), applies the CLI's checks, stores it in the
  native credential store, and returns nothing derived from it: no key, length,
  or digest, and no error text that repeats it. The `main` window has no
  command that carries or reads a key. A key replaced by a compromised
  `settings` webview still reaches only the host that profile already
  records, which a replaced key cannot change; choosing
  that connection for a session or as the default stays behind a native
  confirmation, which is why replacing a key shows none.
- **Per-session choices are re-checked and not tamper-evident.**
  `<data root>/desktop-v1/session-connections.json` maps a session id to the
  provider chosen for it and its model. Only Rust writes it, atomically, under
  one in-process lock and an exclusive file lock on the neighbouring
  `session-connections.lock`, so two desktop processes on one data folder do not
  drop each other's choices; a write waits at most two seconds for that lock and
  then fails with `busy`. Reads take no lock, because a write is an atomic
  rename. Neither lock is ever held across a dialog or a request. It holds a profile
  name, the confirmed endpoint, and a model name, and no credential. It is
  limited to 4,096 sessions and 1 MiB; a new entry beyond that is refused with
  `session_choices`. It is parsed strictly (a version, no unknown field); a
  damaged file is reported by `connection_status` as unreadable, treated as
  empty, and replaced by the next choice, so it never blocks chat. While it is
  reported unreadable, the composer shows a warning that the session follows
  the default connection and that the next choice replaces every session's
  saved choice. It is not
  tamper-evident: a process running as the same user can edit it, as it can
  edit the settings journal. Every turn, model list, and status resolves the
  order launch argument, then the session's record, then the global default.
  A recorded profile is resolved through core each time. If it is gone, is
  not selectable, or its endpoint no longer equals the recorded one, the turn
  and the list are refused with `session_connection_stale`, so an edit can
  only choose a profile that is already recorded and selectable, and a profile
  removed and added again with another endpoint receives nothing until the
  operator confirms it again. The existing `connection_changed` check still
  compares the endpoint the window sent with the resolved one.
- **Channel, no `core:` permission.** `chat_subscribe` takes a Tauri IPC
  channel that the `main` webview creates. It needs no capability beyond the
  command's own permission. Tauri events would need a `core:event` permission,
  and both windows still have none. Events are sent while the hub lock is
  held, so replay and live events stay in order, and the sink must not block.
  The `turns` lock and the `events` lock are never held together.
- **Content policy.** The content security policy is `default-src 'none'`, with
  `'self'` for scripts, styles, images, and fonts, and IPC as the only
  connection target. Tauri appends three hashes for its own bootstrap scripts.
  The global Tauri object is disabled and the object prototype is frozen. File
  drop is disabled.
- **Navigation guard.** A window may navigate only to the application origin
  (`http://tauri.localhost` on Windows, `tauri://localhost` elsewhere) and, in a
  debug build, `http://localhost:1420`. New-window requests are denied.
  `about:blank` is denied.
- **Text-only rendering.** The frontend builds its document from elements and
  text nodes. Tests scan the source for markup-injecting interfaces, inline
  script or style, remote resources, and browser storage. The Markdown
  renderer for recorded replies (ADR-0067) builds elements the same way: raw
  HTML stays literal text, no element gets an `href` or `src`, and a link
  always shows its destination. Its parse is bounded in input size, nesting
  depth, and delimiter search, and tests cover hostile and pathological
  replies.
- **Decisions only from `approvals`.** The approvals window loads a separate,
  smaller bundle. The main bundle contains neither `approval_decide` nor
  `approval_detail`. The command name `chat_subscribe` lives in
  `src/ipc/chat_events.ts`, which only the main bundle imports, and a bundle
  test checks that no approvals asset contains it.
- **The configuration view and changes only in `settings`.** The settings
  window loads its own bundle. The thirty-two settings-window command names appear
  only in `src/ipc/settings_client.ts`. Bundle tests check that no main or
  approvals asset contains any of them, and that no settings asset contains
  `approval_decide`, `approval_detail`, or `chat_subscribe`.
- **No dialog surface for webviews.** The manifest has no Tauri plugin, and
  only the settings handlers open dialogs. A test checks both.
- **The index is a cache.** It authorizes nothing. A journal path from the
  index is revalidated against the strict layout, and the writer open
  validates the journal again by replay.

What it does not do:

- A compromised `main` webview can use every `main` command. It can read
  transcripts, search, create sessions in registered workspaces, send chat
  turns, archive, restore, and interrupt. It can subscribe to chat events and
  read the provisional text of running turns, which it could already read from
  transcripts once recorded. It cannot name a host path, choose
  the endpoint, read the token, or decide an approval. It can cause approval
  requests; it cannot decide them. It can overwrite the saved chat
  preferences, which grant nothing, and select enabled skills for a turn,
  which load as untrusted text and grant no permission. It can show the
  settings window. It cannot call any settings-window command.
- A compromised `settings` webview can read the configuration view: recorded
  paths, profile names, endpoints, origins, and skill names. It can turn
  preferences off, clear package cache roots, disable a skill, remove an
  unselected connection that holds no API key, and open the native dialogs
  again and again, one at a time. It can also ask to delete, each behind a
  native confirmation it cannot answer: a workspace registration with its
  settings and instructions file, a skill's stored copy, a connection with
  its stored API key, a toolchain profile, a package-network profile with
  the credentials bound to its origins, and a Windows container grant. It
  cannot choose a folder, answer a dialog, widen access or enable a skill
  without the native confirmation, read a secret, or call any other window's
  command. It can ask to import a
  folder only through the native folder dialog, so it cannot name one.
- On Windows the native confirmation's default button is Yes, because `rfd`
  offers no way to change it. A keyboard Enter confirms.
- The approvals webview is still web content. The design reduces what reaches
  it and what it can call. It does not make the webview a trusted computing
  base. A native dialog for the final confirmation remains a possible later
  step.
- Display-safe escaping does not detect homoglyphs, mixed scripts, or every
  invisible code point.
- The default WebView2 context menu stays enabled. Developer tools are enabled
  in debug builds only.
- Transcript text is shown as recorded. Only text rendering and the content
  security policy stand between it and the page. Markdown formatting is chosen
  by the model: a reply can make text look like a heading, a quote, or a code
  block that the operator did not write. A code block's **Copy** button writes
  what the block shows, including any command the model chose; it is
  user-initiated and write-only. The DOM builder neutralises the
  attributes a person reads or hears (`title`, `aria-label`, and the like) as
  it does text, and so do the icon-button and popover helpers, so recorded
  text such as a workspace folder in a tooltip or an accessible name cannot
  reorder what is shown or announced. Visible markers replace bidirectional
  overrides, but zero-width and other invisible characters are neither marked
  nor removed, so they are copied too. The **Copy Markdown**, **Copy
  text**, and **Copy image** buttons of a reply, a prompt, and a tool call
  follow the same rule (ADR-0068, ADR-0117). A
  reply's label is the model id from the turn's request manifest, which the
  model server chooses; it names the model asked, not an identity. Copying has
  been checked under jsdom with stubbed clipboard, canvas, and layout, and as
  a refused write in a Chromium pane; a successful copy of text or an image in
  WebView2 or WebKitGTK has not been exercised. Preview text is returned as
  received after token redaction, like transcript text. The frontend renders
  it as text and marks bidirectional overrides.
- Core's approval checks, the trusted runner, and checkpointed apply apply
  unchanged. They do not detect a concurrent writer and are not process or
  workspace isolation.
- The index file holds transcript text. It is protected like the journals and
  is not encrypted.
- The per-window capability enforcement is a Tauri property. The Rust layer has
  unit tests. A live call that reaches the Rust check, past a capability
  refusal, has not been exercised.

## Limits and constants

| Item | Value |
| --- | --- |
| Commands | 112 |
| Update check interval and deadline | 6 hours between automatic checks; 30 seconds; a 1 MiB release body |
| Update download | 512 MiB, 15 minutes, 5 redirects; `SHA256SUMS` at most 64 KiB |
| Git status changed paths | 1,000, and a 10-second deadline |
| Sessions per listing | 5,000 |
| Search terms and length | 16 terms, 256 characters |
| Search hits per request | 200 |
| Transcript entries per page | 200 |
| Transcript text per page | 1 MiB (at least one entry) |
| Running chat turns | 2 |
| Chat preview per request | 16 KiB |
| Chat delta text | 1,024 bytes |
| Sessions with a recorded provider or model | 4,096 |
| `session-connections.json` | 1 MiB |
| Previews kept for untracked sessions | 4 |
| Client preview bound | 64 KiB of UTF-16 code units |
| Finished chat results kept | 64 |
| Message and instructions prefilter | 64 KiB each |
| Skills selected per turn | 4 |
| Saved model name | 256 bytes, no control characters |
| Listed models | 2,048 ids of at most 256 bytes, a 4 MiB body, a 10-second deadline |
| Saved instructions | 64 KiB |
| Chat preferences file | 512 KiB |
| Review token lifetime | 120 seconds, single use |
| Outstanding review tokens | 64 |
| Decided approvals listed | 50 most recent |
| Journals discovered | 50,000, and 500,000 directory entries |
| Journals inspected per refresh call | 1,000 |
| Refresh chunk and deadline in the shell | 200 journals, 2 seconds |
| Refresh reuse window | 1 second |
| Settings store retry | 2 seconds at 20 ms |
| Index busy timeout | 2 seconds |
| Shutdown grace | 5 seconds |
| Model request cancel check interval | 25 ms |
| Approve button delay | 1 second |
| Processes listed | 100 calls; 32 arguments and 256 characters per item, 2,048 characters per call; 100 run journal events read; polled every 2 seconds only while a call runs (ADR-0086) |
| Web audit listed | 100 calls from the 1,000 newest action records; 4,096 characters per target; command text under the Processes bounds; never polled (ADR-0098) |
| Review starts | 2 running at once, 16 finished kept, an address of at most 2,048 bytes, progress read every 500 ms while the dialog is open (ADR-0144) |
| Poll and check intervals | chat reconcile 5 seconds, chat fallback poll 750 ms, approvals 3 seconds |

## Development

Run frontend commands from `crates/omgcode-desktop/ui`:

| Script | Purpose |
| --- | --- |
| `npm ci` | Install the locked dependencies. `.npmrc` sets `ignore-scripts=true`, so no install script runs |
| `npm run dev` | Vite dev server on port 1420 |
| `npm run build` | `tsc --noEmit`, then `vite build` into `dist/` |
| `npm run check` | Strict type check |
| `npm run lint` | `biome check .` |
| `npm run format` | `biome format --write .` |
| `npm test` | Vitest with jsdom |
| `npm run coverage` | The same tests with coverage; writes `coverage/lcov.info` for the Sonar analysis and prints a summary |
| `npm run test:dist` | Build, then check the built bundles |

Outside Tauri, the Vite dev server serves an in-memory mock backend from
`src/mock/` so the interface can be reviewed without a service. Production
builds drop it, and a test fails if a mock fixture reaches `dist/`.

To run the real shell in development, use the Tauri CLI through the frontend
package, and always pass a scratch data directory so the run does not touch the
real per-user data:

```text
cd crates/omgcode-desktop/ui
npm run tauri -- dev -- -- --data-dir <scratch-directory>
```

The `tauri` script changes to `crates/omgcode-desktop` before it runs the Tauri
CLI. The first `--` passes the arguments through npm. After `dev`, the next two
`--` separators pass `--data-dir` through the Tauri CLI and Cargo to
`omgcode-desktop`. Use an empty scratch directory. See the
[frontend README](../crates/omgcode-desktop/ui/README.md) for the current
script notes. `tauri dev` drops the `custom-protocol` feature and loads the dev
server.

On a Windows host whose temporary directory is not on NTFS or ReFS or whose
ACLs the private store refuses, see the notes in
[testing standards](testing-standards.md#desktop-shell-and-frontend).

## Tests

- **Frontend (Vitest, jsdom).** Model, transcript, composer, approvals, polling,
  mock, and security scans. The scans assert the rules in the content policy
  list above, that `@tauri-apps/api` is imported only in `src/ipc/client.ts`,
  that the main bundle has no decision command, that no approvals asset
  contains `chat_subscribe`, and that no mock fixture is in `dist`. The suites
  `ui/tests/chat_runner.test.ts` (subscription, reconcile, and fallback poll),
  `ui/tests/live_preview.test.ts` (the live entry and its bounds), and
  `ui/tests/client.test.ts` (the channel wrapper) cover the streaming frontend.
  The main window tests also cover the cancelled notice, which is decided by
  the error code only, saving preferences, the unreadable note, the send
  keys with **Enter to send** on and off, and the skill choice and its
  limit. `ui/tests/settings_window.test.ts` covers the
  read-only view, hostile recorded text, errors, and refresh. The scans
  also confine the settings command to the settings client and keep the
  settings window free of main, approvals, and chat code. Since 0.45.0
  (ADR-0065): `ui/tests/tokens.test.ts` checks the theme's contrast;
  `ui/tests/ui_components.test.ts` the segmented control, tabs, and popover;
  `ui/tests/approvals_diff.test.ts` the line difference and its bounds;
  `ui/tests/approvals_flow.test.ts` the queue, automatic selection, the fresh
  delay and checkbox for every shown review, focus, the absence of a decision
  key, and that a late detail answer is dropped;
  `ui/tests/settings_sections.test.ts` the pages and their groups, the workspace field, the
  workspace scope (one workspace, no sidebar, **All settings**, a focus read),
  permission rows, the System pages' groups, and the workspace page's toolchain
  profile switches (ADR-0107); `ui/tests/settings_skills.test.ts`
  the Skills controls and the mock skill commands (ADR-0082);
  `ui/tests/settings_execution.test.ts` the profile and grant controls and
  their mock commands, including assignment (ADR-0088, ADR-0107);
  `ui/tests/settings_discovery.test.ts` the generated proposals, selection,
  add requests with and without a workspace, and their mock commands
  (ADR-0103, ADR-0107); `ui/tests/settings_setup.test.ts` the setup guide's
  steps, the commands each step sends, finishing, skipping, a failed finish,
  the scope, reopening it, and the mock's marker (ADR-0152); and
  `ui/tests/main_redesign.test.ts` the View menu, the status-bar approvals
  segment, the composer menus and counter, and the compact transcript rows.
  Since ADR-0071: `ui/tests/model_picker.test.ts` covers the model
  list, including the regression that the list is kept when its endpoint
  differs from the composer's; `ui/tests/session_connection.test.ts` covers
  reading a session's provider and model when it opens, switching sessions
  without a dialog, choosing a provider for the open session (the model is
  cleared and disabled until the list arrives), the status bar showing
  no provider dropdown, a status or list that arrives for a session that was left,
  the hosted warning, launch-fixed connections, and a stale choice.
  `ui/tests/settings_window.test.ts` and `ui/tests/settings_sections.test.ts`
  also cover the Ollama Cloud form (the endpoint hidden and the fixed one
  shown, a password field, the key sent once and the field cleared after a
  success and after a refusal, and absent from the page and from every other
  call), a named hosted provider's fixed endpoint and an `openai_compatible`
  endpoint and key (ADR-0092), **Set key…**, **Remove** for a profile with a
  stored key, and the
  hosted label.
  Since ADR-0072: `ui/tests/layout.test.ts` covers the column order, the
  separators' splitter attributes, collapsing each panel to its rail and
  moving focus, each rail button, the waiting count on the rail, the terminal
  panel's note and its absence of any command, keyboard and pointer resizing
  with limits, collapse by drag and by Enter, the conversation's minimum,
  narrowing the window, expanding a panel beside a wide one, collapsing the
  other panel when both minimums do not fit, the size observer, focus on a
  visible row when the open session is in a collapsed group, and disposal.
  `ui/tests/live_preview.test.ts` covers following the end: a send from
  higher up, scrolling up and back down, growth without a scroll, a turn's
  end while pinned and while scrolled up, and **Load more**, including a
  send made while its page loads. `ui/tests/transcript_layout.test.ts`
  checks the cascade that centres operator messages and live and recorded
  replies at 96% width with left-aligned text. jsdom reads the properties
  that decide the layout. The security scan keeps every style write in
  `src/ui/size_property.ts`, checks its two writes and its checks, checks
  that every listed name is a width or height property, and that
  `src/main/layout.ts` still passes a clamped width for one of two sides.
  Since ADR-0101: `ui/tests/splitter.test.ts` covers the splitter's
  attributes, keys in both orientations and placements, Shift steps, the
  limits, a drag that leaves the line, the primary button only, the
  stylesheet's size until a move and its restoration, the neighbour's least
  size, narrowing when the neighbour shrinks, a size per orientation,
  disposal, and the size property's refusals.
  `ui/tests/approvals_flow.test.ts`, `ui/tests/settings_window.test.ts`, and
  `ui/tests/layout.test.ts` cover each window's divider: its place, name,
  control, and property, the stacked `approvals` orientation through a stubbed
  `matchMedia`, the media query matching `approvals.css`, and the `settings`
  divider hiding in a scoped window.
  Vitest processes CSS, so the stylesheet scans read the real source and
  assert it is non-empty.
- **Shell (no webview).** The policy table; the capability files against the
  policy; the build script's command list against the policy; the frontend's
  command names against the policy; the configuration and the content security
  policy; the navigation guard; handler registration; that every handler
  authorizes first with the matching command; handler parameter names against
  the frontend's argument keys; the launch argument parser; and the shutdown
  gate.
- **Service.** Tests with a mock provider cover chat, approvals, review
  tokens, shutdown, and the index. `crates/omgcode-app/tests/desktop_events.rs`
  covers the event hub. `crates/omgcode-app/tests/desktop_settings.rs` covers
  the configuration view, session skills, skill selection, and saved
  preferences. `crates/omgcode-app/tests/desktop_session_connection.rs` covers
  the per-session choice: the confirmation, the recorded choice and model, the
  model list and turn for that session, the launch argument winning, a removed
  or re-added profile making the choice stale, refusals before any dialog, the
  Ollama Cloud dialog text, a hosted provider's dialog naming its host and
  flagging a typed address, model validation, and a damaged file.
  `crates/omgcode-app/tests/desktop_claude_code.rs` covers a Claude Code
  connection (ADR-0111) with a scripted prompt that records each sign-in
  instead of starting it and an empty program file: adding one found on the
  search path, skipping one in a workspace and one in a folder below it,
  with one confirmation and a new empty folder; the file dialog when nothing is found; a cancelled dialog, a
  declined confirmation, and core's refusals before the confirmation, which
  record nothing and leave no folder; a session's choice, its dialog, label,
  aliases, and efforts; a declined choice; the global selection's refusal; a
  removed connection making the choice stale; a connection added again
  under the same name making it stale until it is chosen and confirmed
  again; a revocation with nothing granted; and a turn refused without a
  relay. A unit test in `session_connections.rs` checks that only a Claude
  Code choice writes `profile_id`. On Windows it covers an add that grants
  four active folders and records one sign-in whose environment holds only
  the listed variables, then revokes them; an add refused without a relay; a
  sign-in that does not start naming the terminal command; the grant's
  refusal without a relay, its confirmation naming four folders, and a turn
  refused for a missing grant; elsewhere, the add's terminal command and the
  grant's platform refusal. Unit tests in `claude_code_sign_in.rs` cover the
  environment built from nothing, the terminal command's quoting, and the
  new folder's removal; one in `settings_claude_code.rs` covers the
  uncertain add's message. A platform test starts a fixture in a console
  window of its own that waits for a release sent only after the start
  returned. Core tests cover the program search order, its bound of 128
  `PATH` folders before the installer's folders, and discovery skipping
  application storage, the development root, a workspace, and a folder
  below one. No test starts a `claude` process.
  `crates/omgcode-app/tests/desktop_cloud_connection.rs` covers adding Ollama
  Cloud with a key against the real settings and native credential stores
  (the profile, the fixed endpoint, the bound item, selectability), refusals
  that record nothing and never repeat the key, that a request never prints
  its key, replacing a key, removing a bound profile with a declined and an
  accepted dialog (the native item is deleted), the active-profile dialog
  text, and a session that chose a removed profile becoming stale, and since
  ADR-0092 adding a named hosted provider with its fixed endpoint and an
  `openai_compatible` connection with its typed endpoint, with their
  refusals. `crates/omgcode-desktop/tests/layers.rs` checks that the frontend
  names every provider kind and shows core's fixed endpoints. Unit tests in
  `session_connections.rs` cover the file's round trip, bounds, and damage. The desktop chat and event tests also cover cancelling
  a streamed turn and shutting down while one runs, and cancelling a turn
  whose request is not streamed.
- **End to end.** The real Windows shell was driven over the WebView2 remote
  debugging port with real mouse and text input against a mock local model
  server, on 2026-11-16. A second run on the same day drove streaming and the
  pushed events against a paced event-stream mock, and a third drove
  cancellation and exit against a mock that holds a stream open. See
  [testing standards](testing-standards.md#desktop-shell-and-frontend) for the
  procedure and what each run proves.

## Known limits

- A local profile (`lm_studio` or `ollama_local`) records only a literal
  loopback address over plain HTTP. A hosted profile uses its kind's one fixed
  HTTPS endpoint, or, for `openai_compatible`, a typed HTTPS address, and
  needs a stored API key; an `openai` profile with `subscription` uses a
  ChatGPT sign-in instead (ADR-0093). No hosted provider's chat, stream, or
  tool-call shapes were verified with a real key.
  A profile recorded before 0.31.0 has no endpoint and cannot be selected until
  it is removed and added again with `--endpoint`. Any process running as the
  same user can read the stored credential. The Phase D2 and D3
  stored-credential tests ran against DPAPI on Windows and the Secret Service
  on Linux under WSL. A chat turn with a stored credential was not driven
  through the real shell's windows on either platform; the service-level
  tests cover it.
- Linux: the shell builds and its tests pass, but no window has been opened
  there. Nothing that needs a webview has run on Linux. The Unix-only
  inspection and index branches (`O_NOFOLLOW` opens, inspection beside a live
  writer) and the file-symlink refusals ran in the Linux test run.
- Two tests that need file symbolic links print `SKIPPED link assertions` and
  return on a host without the privilege to create them. They did not run on
  the Windows development host; they ran on Linux.
- Not exercised: a live call that reaches the Rust `authorize` check. The
  real shell's windows were not driven again for 0.34.0; the service tests
  cover cancelling a non-streamed turn.
- The CI workflows build and test the shell on Ubuntu and Windows Server
  2025 but open no window there.
- Phase S1 (0.40.0): the `settings` window, saved preferences, and skill
  selection were checked by unit, service, and bundle tests and in the Vite
  development server against the mock backend. The real shell's windows were
  not driven for 0.40.0.
- ADR-0082: the skill commands were checked by service tests with a scripted
  prompt (`crates/omgcode-app/tests/desktop_settings_skills.rs`), by unit,
  layer, and bundle tests, and against the mock backend. The native dialogs
  and the real shell's settings window were not driven by automation, and
  nothing ran on Linux.
- ADR-0088: the profile and grant commands were checked by service tests with
  a scripted prompt (`crates/omgcode-app/tests/desktop_settings_execution.rs`),
  by unit, layer, and bundle tests, and against the mock backend. Until
  ADR-0107 no test applied a container grant, because that changes a
  folder's access-control list and creates an AppContainer profile on the
  host; the confirmation text
  and the paths before the change are tested instead, and the platform refusal
  is tested only for non-Windows builds, which did not run here. A package
  profile with a bound credential was not exercised. The native dialogs and
  the real shell's settings window were not driven by automation.
- ADR-0103: discovery was checked by core tests with Windows and Linux fixture
  trees for every family, and the commands by service tests with a scripted
  prompt and a fixture host
  (`crates/omgcode-app/tests/desktop_settings_discovery.rs`), by layer and
  bundle tests, and by Vitest against a fake transport and the mock backend.
  On Windows the root checks read real access-control lists of fixture
  folders; until ADR-0107 no test applied a grant. The Linux-only core tests (a linked root
  and a FIFO at an installer's path) and the service tests ran in WSL Ubuntu
  24.04 and in CI. Discovery ran against real toolchains only through an
  ignored test run by hand on one Windows computer, the native dialogs and
  the real shell's settings window were not driven by automation, and the
  desktop shell never ran on Linux.
- ADR-0107: assignment was checked by core tests (recording, replay,
  refusals, removal, plans, a changed plan, the grants a removal releases,
  and the workspaces a revocation names), by run and turn tests, by CLI
  tests, and by service tests with a scripted prompt
  (`crates/omgcode-app/tests/desktop_settings_execution.rs`,
  `desktop_settings_changes.rs`, and `desktop_settings_discovery.rs`). On
  Windows the CLI and service tests that register, assign, add with a
  workspace, unassign, remove, or unregister apply and revoke real grants on
  temporary folders, and each test revokes every grant it recorded before it
  ends; service tests that are not about registration record workspaces
  without granting. Layer and bundle tests check the command lists, and
  Vitest checks the switches and the discovery panel against a fake
  transport and the mock backend, and that the mock's unassignment releases
  the same read-execute grants as core, parent folders and pending or
  revoking grants included. The core,
  CLI, and app suites also ran in WSL Ubuntu 24.04. The native dialogs and
  the real shell's settings window
  were not driven by automation.
- Phase S2 (0.41.0): the change commands were checked by service tests with a
  scripted prompt, by unit, layer, and bundle tests, and in the Vite
  development server against the mock backend. The native dialogs and the
  real shell's settings window were not driven by automation. The Linux
  dialog path has never run.
- 0.42.0 (ADR-0062): the send keys were checked by unit, main window, and
  service tests and in the Vite development server against the mock backend.
  The real shell's window was not driven, and no input method was used, so
  the composition guard is checked against synthetic events only.
- 0.45.0 (ADR-0065): the redesigned windows were checked by unit, window, and
  bundle tests and in the Vite development server against the mock backend.
  The real shell's windows, the window background colour, and the native
  dialogs over the dark theme were not driven by automation, and nothing ran
  on Linux. The contrast test covers token pairs, not every rendered
  combination.
- The approvals polls (3 seconds) add a small constant IPC load while a window
  is visible, and the session tree does not update by push.
- Streaming: the stream rules were checked against local fixtures only, and no
  live LM Studio server was used. No window has been opened on Linux, so the
  channel is unverified there. A streamed text reply has no usage counters
  unless the server sends them. Cancellation interrupts every model and
  compaction request but not a read, list, or edit tool call in progress, and
  the cancel path was checked against local fixtures only, with no live
  server. The chat completion timeout, `request_timeout_seconds` (1800
  seconds by default, ADR-0150), is the request deadline on both the Chat
  Completions and the ChatGPT plan route and covers the whole response, so a
  generation that lasts longer than the configured timeout fails. While a turn runs, the transcript is not
  reloaded, so the message just sent is not shown above the live entry until
  the turn settles.
- Opening a very large first index can take seconds, because each journal
  commits once.
- No Windows installer, signing, auto-update, or crash reporting exists. The
  Linux packages were installed and start-checked only in containers without a
  display (ADR-0151).
- ADR-0118: the window's granted folder commands were checked by service
  tests with a scripted prompt
  (`crates/omgcode-app/tests/desktop_settings_folders.rs`: the two native
  steps and their text, a closed dialog, a declined confirmation, stale and
  unknown requests, no dialog for narrowing, removal, or an unchanged set,
  the 16-folder limit, core refusals, a change made while confirming, and a
  second change while one waits), by layer and unit tests that count the
  commands, by Vitest against a fake transport and the mock backend
  (`ui/tests/settings_folders.test.ts`), and by the bundle test. The native
  dialogs and the real shell's settings window were not driven by
  automation, and the run stop after a narrowing or removal was not observed
  from the window.
- ADR-0111: the Claude Code connection in the desktop was checked by service
  tests with a scripted prompt, by layer and bundle tests, and by Vitest
  against a fake transport and the mock backend. No desktop turn of the real
  or the fake `claude` ran, the desktop's grants were made only for
  temporary folders, the native file dialog and the real shell's windows were not driven by
  automation, and a Linux desktop turn, which needs a delegated cgroup v2,
  is not verified.
- ADR-0153: two platform tests in a delegated scope show that a process
  started before the cgroup is prepared blocks it and one started after does
  not. The desktop crate was not built or started on the Linux host where the
  fault was observed, and the packaged desktop entry was checked only with
  `desktop-file-validate`.
