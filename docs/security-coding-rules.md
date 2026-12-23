# Security coding rules

These rules define requirements for each implemented boundary. The CLI prototype
has bounded prompt/provider/journal checks. It has trusted workspace settings
and a bounded native file broker for manual commands. The core has a bounded
turn/tool runtime for read and list, the write and command tools (approval-gated
unless the operator sets `allow`), and `web_fetch`. Chat runs it with the selected provider adapter only
for a workspace whose `model_tools` preference is enabled (`web_fetch` has its
own preference); otherwise chat rejects model-requested tools. A prototype
desktop shell
(see the [desktop interface guide](desktop-interface.md)) renders session
content in a webview, decides approvals in a separate window, and shows a
read-only configuration view in a third; the rules below apply to it. Native confinement exists only for the trusted `run` command
and the approval-gated command tool, and it is not whole-user containment.
Configuration diagnostics always deny execution and do not replace per-target
authorization. The [security baseline](security/baseline.md) sets the
external minimum. Many rules here go beyond it, and loosening any of them
erodes the minimum just as weakening a baseline status does (ADR-0179). See
[workspace settings](workspace-permissions.md) and [current limits](development.md). Apply these rules with the
[coding rules](coding-rules.md) and [testing standards](testing-standards.md).

## Trust and permissions

- Treat model output, repository files, tool output, provider responses, and
  frontend messages as untrusted input.
- The Rust core must authorize every tool and IPC request. Hidden buttons,
  prompts, model compliance, and frontend validation do not enforce policy.
- A model, repository instruction file, or plugin cannot grant permissions.
  Only the trusted user-settings and approval flow can change access.
- Bind authorization to a session, workspace, operation, target, policy revision,
  and lifetime. Validate it at execution. Invalidate pending grants when their
  scope or policy changes.
- Narrowing permissions must block new affected work and stop tasks that retain
  revoked access. Observe cleanup before reporting revocation complete. A
  task's watcher checks every recorded settings state since it last read
  them, so restoring the access before it reads cannot keep the task running
  (ADR-0061).
- Keep permission-setting controls separate from rendered untrusted content.
  Validate and limit every command exposed to a webview.
- Declare every webview command to the permission layer, grant it to named
  windows only, and authorize the calling window in Rust as the first statement
  of its handler. Keep one list of command names for the build script, the
  policy, and the tests. Grant no `core:` permission to a webview without an
  ADR.
- No command accepts a host path. Address sessions by UUID, workspaces by their
  registered identifier, and approvals by identifier, and resolve any path in
  Rust from trusted state. Never return a journal path, the data root, or a
  token to a webview.
- A desktop terminal starts the operator's shell, so it runs outside every
  sandbox. Start one only after a native confirmation that names the program
  and the folder, take both from Rust and never from the webview, let only the
  `main` window call it, give no model tool a path to it, and keep its output
  out of journals, model context, and logs. Render its output as inert text
  and parse and ignore its titles, links, clipboard writes, and mouse modes
  (ADR-0124).
- Decide an approval only from the window that renders no transcript content,
  and only with a single-use review token that core issued for an `exact`
  binding between the approval and a recorded request. Show request fields next
  to a decision control only when core reproduces the approval's digest. The
  webview is still web content, not a trusted computing base.
- Resolve the provider endpoint and read the provider token outside the
  webview. A `main` webview request cannot supply either. The `settings`
  window and the `main` window's model box and new-session dialog may request
  an eligible recorded connection by profile name. Rust resolves the choice
  and confirms the provider and endpoint in a native dialog. The new-session
  command holds one prepared choice for up to ten minutes. Creation rechecks
  and consumes it (ADR-0120). A launch argument can fix the connection and
  disable provider selection. The `settings` window may
  supply a loopback endpoint for a new local profile without a credential,
  or an HTTPS endpoint for an `openai_compatible` profile with a write-only
  API key (ADR-0092), and core validates it. Refuse a `main` request whose endpoint differs from
  the one resolved for the turn (ADR-0064).
- Show the trusted configuration view only in the `settings` window, which
  renders no transcript text, tool output, or skill description or body, and
  grant the configuration commands to that window only (ADR-0059). The
  `main` window may receive only the workspace summaries of `workspace_list`
  (identifier, folder display text, the `model_tools`, `read`, `write`,
  and `execute` preferences, and the names of the source control accounts it
  uses), the name and host of each recorded source control account and never
  its username, token, or sign-in state (ADR-0183), the fixed endpoint text,
  and the names of the skills enabled for a session's workspace. Return recorded
  paths and names as display-safe text, never a secret, and never accept them
  back as input.
- A desktop settings change runs only from the `settings` window and through
  the same core function, revision check, and audit event as the CLI. One
  other command changes settings from the `main` window:
  `workspace_account_select` lets the new-session dialog choose the source
  control account of a workspace, after the same native confirmation, and can
  end no selection (ADR-0183). Get
  every folder from a native dialog that Rust opens; never accept a path from
  a webview. Apply a change that widens access only after the operator
  confirms a native dialog whose text Rust composes from fixed words and
  display-safe values. The one exception is a workspace's own preferences and
  tool limits, which the operator may set without a dialog (ADR-0115). They
  decide what a model call needs, and `execute` is also the live check that
  `omgcode_core::run::run` makes, but a program still starts only with an
  assigned profile and, for a model call at `prompt`, a trusted approval. Hold no settings lock while a dialog is open, apply
  with the revision read before it, and observe the stop of runs that lost
  access. Open native dialogs from Rust without a Tauri plugin, so no webview
  can reach a dialog command (ADR-0060).
- Saved desktop preferences carry no endpoint, provider, credential, or
  permission and grant nothing. Bound and strictly parse the file, and fall
  back to built-in values when it cannot be read.
- A per-turn skill selection from a webview names skills only. Bound it, and
  let core load and check each skill for that turn as for the CLI's
  `chat --skill`.

## Instructions, summaries, caches, and skills

- Follow the [instruction](agent-instructions.md), [context](context-management.md),
  and [skills](skills.md) contracts. Keep policy and operation state outside
  generated text. Never deserialize a model summary into an approval or grant.
- Compile the visible base prompt into the application. Do not accept runtime
  replacements or promote editable preferences into the base's instruction
  channel. Prompt priority guides the model; core authorization must still deny
  unauthorized actions even when model instruction following fails.
- Preserve source trust when transforming content. Repository/skill/tool text
  must not become a trusted user addition through summarization or cache reuse.
- Validate current access before using cached data. Content hashes and TTLs do
  not authorize disclosure. Invalidate derived context after relevant permission,
  prompt, account, source, or skill changes.
- Keep application context caches and skill registries outside task-writable
  storage. Protect sensitive cached code and journal data with per-user access
  and retention rules. General caches must not store credentials.
- Treat imported skills and their resources as untrusted packages. Bound parsing
  and loading, reject escaping paths and unsafe links, and separate import from
  enablement and execution. Skill metadata cannot pre-approve tools.
- Skill scripts use the ordinary confined runner. Disabling a skill must block
  new dependent work and observe cleanup of attributed tasks before completion.
- Do not replay cached model tool calls or infer a fresh verification from an
  old result. Reconcile ambiguous side effects against core-owned records.
- Follow the [memory contract](memories.md). Only the trusted user flow can save
  or broaden a memory's scope. Project IDs, source trust, current revisions, and
  per-user protections govern retrieval. Memories cannot alter permissions.
  Withdrawal invalidates dependent context; old journals cannot recreate entries.

## Filesystem boundary

- The development root is the maximum host-development-data boundary.
  Restrict a session to its active workspace by default. Declare read-only
  runtimes, toolchains, and private writable scratch resources separately.
- Deny undeclared host data. Do not expose the host home directory, application
  settings, secret stores, or general caches to tasks.
- Base authorization on native paths and the object actually opened. Address
  traversal, links, junctions, reparse points, hard links, mount boundaries,
  alternate Windows path forms, and path-swap races.
- A string-prefix comparison or check-then-open canonicalization is insufficient.
  Use appropriate operating-system containment and object-relative operations.
- Do not automatically follow Git metadata or links outside the permitted root.
  A display of the checked-out branch reads only `HEAD`, bounded, through the
  anchored broker, with no Git process, and follows a linked worktree's
  `gitdir` only inside the development root (ADR-0064).
  Refuse layouts whose required access cannot be enforced.
- Bound reads, writes, searches, extraction, and temporary storage. Check the
  original content and version before replacing a file or applying a patch.
- Make recovery preserve unrelated changes. A checkpoint must not restore over
  later user work without detecting it.
- A read-only edit preview compares bytes read through the broker with trusted
  operator-selected proposed content. It is untrusted evidence, not a write
  grant. Its digest is a snapshot, not a conflict-free replacement token. The
  preview must not write, checkpoint, or promise that apply can proceed.
  Open a trusted proposed source without following a final link and reject
  reparse, device, or non-regular handles before reading it.
- The [accepted replacement contract](file-access.md#replacement-contract)
  defines gates for the trusted apply path. The core's read-only
  record inspectors validate claims in supplied bytes only. Its native Linux
  checkpoint store checks actual opened objects, owner/mode, scope, payloads,
  and manifests before admission. A recorded ready,
  prepared, commit, outcome, or acknowledgement cannot prove a native effect,
  authorize access, or trigger replay. Apply requires fresh
  read/write authority, expected exact bytes, native object checks, a durable
  private checkpoint, bounded storage, and a separately versioned ledger.
  Detected conflicts must leave workspace entries unchanged. Stage only in
  private storage on the target filesystem; refuse unavailable native or
  persistence controls. A precheck plus rename cannot guarantee no lost update
  against independent writers. Preserve uncertain outcomes without automatic
  retry, cleanup, or restore. A restore needs fresh current-content checks and
  must checkpoint later user work before replacing it.
- Checkpoint deletion is an explicit trusted-operator action for one resolved,
  retained checkpoint. Record a durable deletion intent before removing anything.
  Remove only the fixed artifact names, one native entry at a time, without
  recursion or following links, and refuse hard-linked or substituted entries.
  Never repair ACLs, clear attributes, evict history, or delete as a side effect
  of inspection, acknowledgement, admission, or quota pressure. An interrupted
  deletion blocks other file work until the same request finishes it.
- Checkpoint preparation requires fresh read/write authority and a source
  capture whose bytes, identity, and supported security metadata came from the
  same pinned file. Keep private initialization separate from an unused-store
  observation. When at least one checkpoint path remains, missing or invalid
  evidence must block new file work without repair, retry, eviction, or old-log
  growth. This layout cannot detect complete erasure of both checkpoint paths.
  Operator inspection/acknowledgement cannot grant authority or expose payload
  bytes.
  The Windows backend must verify exact protected
  per-user DACLs and refuse a failed directory flush. That flush has no Microsoft
  durability contract, so it must not be described as power-loss safe. The older
  journal helper's Windows directory-sync no-op is not a checkpoint durability
  primitive.
- Linux apply must retain the source and both parents, check the same accepted
  mount (ext4, btrfs, XFS, tmpfs, or ZFS; ADR-0069), preserve supported
  owner/group/mode, and refuse unsupported metadata.
  Verify the stage before syncing commit intent. Recheck the native objects and
  live authority before one rename attempt. Sync the published file and both
  changed parents before success. An error after intent preserves uncertainty;
  no replay, retry, stage cleanup, or rollback is authorized. The stop-writers
  flag acknowledges a caller responsibility. It provides no isolation.

The v0.3.0 native file broker currently exposes bounded read, list,
exclusive-create, and single-directory creation through trusted CLI commands.
The v0.4.0 core turn runtime exposed only read and list to its caller-supplied
model interface; later versions add the tools named below. It validates strict tool schemas and limits, opens the control
store for each call, obtains a fresh binding, releases the settings lock before
the next model request, and records tool intents and results as untrusted
evidence.
Its checks do not isolate hostile same-user processes or provide process
containment. Since 0.12.0, chat drives this runtime when the session's
workspace enables `model_tools`. Since 0.28.0 the model writes only through
tools that need a trusted approval unless the operator set the preference to
`allow` (ADR-0063): the exact edit (ADR-0043), since 0.36.0 the multi-edit
and create tools (ADR-0054), since 0.38.0 the rename and delete tools
(ADR-0055), and the directory tool (ADR-0079). `web_fetch` (ADR-0098) is a
network tool under its own preference. General file tools remain disabled;
capability output keeps `workspace_file_tools` false. For model tools:

- Check the live `model_tools` preference before each call, then let the broker
  check the operation preference. A journal only selects a registration; never
  build a workspace ID from journal data.
- Reject absolute, rooted, prefixed, and parent-relative model paths before the
  broker, and keep the broker's native containment checks.
- Parse provider tool calls strictly. Refuse duplicate keys, legacy function
  calls, unexpected call fields, and more than 64 raw calls in one response.
- Remove known secrets from tool text before it is recorded or sent. The CLI
  removes the configured LM Studio token.
- Do not add a tool to the advertised set without an ADR, tests, and a settings
  decision.
 Do not treat journal metadata or enabled
preferences as authority. Follow the [workspace file-access contract](file-access.md)
for current native operations, failure states, and explicit recovery.

## Process and sandbox boundary

The [execution guide](execution.md) owns the runner contract. Version 0.13.0
added an unconfined process-tree runner core. Version 0.14.0 added
`run_confined`, with Landlock and a seccomp socket filter on Linux. Version
0.15.0 added a per-workspace AppContainer on Windows with recorded ACL grants.
Version 0.16.0 adds the trusted CLI `run`, which calls `run_confined` through
`omgcode_core::run`. Never call the unconfined `run` from the CLI, a model
tool, or the core. Do not call `run_confined` on a platform until its
confinement is implemented and tested. Its Windows `CreateProcessW`, job,
AppContainer, and ACL wrappers and its Linux pre-exec `prctl`, seccomp,
`close_range`, and Landlock calls are reviewed unsafe code in the platform
crate.
- Load a native library by its full path or from the system folder, never from
  the program's folder, the current folder, or `PATH`. Each program calls
  `library_search::restrict_to_system_folder` before anything else, and nothing
  may undo it (ADR-0180). Review a new native dependency for loads by name.
- Start processes only through `omgcode_core::run::run`. It checks the live
  `execute` preference, records the intent before the start and the outcome
  after it, and builds the environment from the profile only. Never inherit
  the caller's environment, and never search the caller's `PATH`.
- Give every trusted run tree limits. Never start a run without them, and
  never fall back to an unlimited run when they cannot be applied. On Linux a
  run cgroup must be joined by the child before `exec`, and limit files must
  stay outside the confined tree's Landlock rules.
- Give every trusted run a disk-growth limit. The supervisor measures the
  confinement's writable roots before the run and while it runs, as allocated
  bytes and as file lengths; a failed measurement stops the run rather than
  claiming a limit. The disk limit is sampled and is not a kernel or
  filesystem quota. Do not describe it as one, and do not count the read-only
  roots or host data. A run's recorded limit and peak growth are evidence, not
  authority.
- Never record argument text, environment values, or output in a journal.
  Record the argument digest and byte counts.
- Treat profile variables as public. Do not add a way to pass credentials
  through a profile without a reviewed credential design.
- Change container ACLs only through `ControlStore` grant and revoke methods,
  so every change has a synced intent and outcome. Never grant read-write
  beyond the workspace directory, and never let a full journal block
  revocation.
- On Windows, build a run's `Confinement` from the recorded grants. Never
  create a container profile at run time.
- Default to `UnixSocketAccess::PairsOnly`. `HostServices` exposes every
  pathname Unix socket the user can reach, including container daemons and
  credential agents. Select it only when the workspace `host_services`
  preference and the run's own flag both ask for it, and never for a model.

- Apply policy and operating-system restrictions before untrusted code starts.
  Never fall back to unrestricted execution when setup or a capability fails.
- Keep process permissions minimal and apply limits to descendants. Restrict
  filesystem access, networking, inherited handles, environment variables,
  host IPC, privileges, and resource consumption.
- Do not expose administration services, container-daemon sockets, credential
  agents, or host-local services through an unrestricted broker channel.
- Use explicit executable paths and structured arguments. Do not build shell
  commands by concatenating untrusted strings. Shell scripts require explicit
  permission, correct platform-specific argument handling, and the same sandbox.
- Track, terminate, and reap the full task process tree. Wait for cleanup on
  cancellation, timeout, permission revocation, and fatal task failure.
  A nonzero command exit must still drain and clean up its task's descendants.
- Keep broker interfaces narrow, authenticated, session-scoped, and bounded.
  A broker must not become a general host shell or arbitrary network relay.

## Provider traffic and tool calls

- Follow the [authentication contract](provider-authentication.md) for
  subscription and API-key connections. Check identity, usage entitlement,
  credential audience, and billing mode separately.
- Bind login callbacks to the current trusted attempt, validate provider
  responses, and protect token refresh and sign-out state. A login must not
  grant filesystem or command permissions.
- Model traffic, Git traffic, and task networking need separate policy.
  An approved model endpoint does not grant terminal networking.
- Sending workspace context to a cloud model is data egress. Require an explicit
  permitted provider/model profile and disclose routing changes. A localhost
  endpoint alone does not prove that inference stays local.
- Restrict destinations, redirects, and provider fallbacks. Protect credentials
  when a destination or redirect changes. Enabling a destination also permits
  some data to reach it; do not describe a destination allowlist as content
  confidentiality.
- A model-chosen URL is untrusted input and a possible egress channel. For the
  `web_fetch` tool, apply the URL policy before any approval, refuse IP
  literals and local names, check every resolved address, connect only to the
  checked addresses, follow no redirect to another host, use no proxy,
  cookies, or credentials, and release the settings lock before network I/O
  ([ADR-0098](adr/0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)).
  Label fetched text as untrusted web content from its host, never as
  workspace data or instructions.
- Provider profiles record only a name, kind, authentication mode, and an
  optional endpoint that core validates on record and on replay (ADR-0048,
  ADR-0092). Never store a token, password, certificate, or account in them.
  Keep subscription and API-key usage separate, and do not implement an
  adapter or login without the reviewed credential service and the provider's
  supported route. A profile is configuration, not authentication. See ADR-0038.
- Store provider credentials only through `omgcode_platform::credentials`
  (ADR-0042): DPAPI files with verified private DACLs on Windows and Secret
  Service items on Linux, never a plaintext fallback. Read secrets only from a
  trusted input stream, never from arguments or environment, and hold them in
  `Secret`, which is zeroed on drop and redacted from `Debug`. Journals record
  only the opaque identifier and backend. Never prompt to unlock a store or
  run a Secret Service prompt, and record a binding before deleting the
  credential it replaces. Never delete a new credential whose binding write
  may have been recorded; report its identifier instead.
- A future model tool that changes host state must consume a trusted,
  single-use approval bound to the session, workspace, operation, exact
  request digest, and settings revision. Refuse a missing, denied, expired,
  consumed, mismatched, or settings-invalidated record. Prompt text, model
  claims, and recorded intents never grant authority. See ADR-0039.
- The `workspace_edit_file` model tool may be advertised and dispatched only
  under live `model_tools`, `read`, and `write`. Take the expected current
  size and SHA-256 from a live audited broker read, never from the model or a
  saved conversation, and bind the approval digest to the session, workspace,
  normalized path, and both current and proposed size and digest under its own
  domain tag. Keep file text out of the approval summary and the success
  result. Require the recorded writers-stopped acknowledgement before
  consuming a `file_write` approval, consume it before the apply, and use only
  the checkpointed apply. Do not claim concurrent-writer detection. See
  ADR-0043.
- The `workspace_multi_edit_file` and `workspace_create_file` model tools follow
  the same advertisement, live-recheck, approval, and writers-stopped rules as
  `workspace_edit_file`, each under its own digest domain tag
  (`omgcode-file-multi-edit-v1`, `omgcode-file-create-v1`) so no approval can be
  consumed by another tool. A multi-edit matches every `old_text` against the
  original live bytes, refuses ambiguous, missing, overlapping, unchanged, or
  oversized results before recording an approval, and uses only the checkpointed
  apply. A creation must find the path absent and its parent present through
  audited broker calls before recording an approval, and uses only the broker's
  exclusive create after consuming the approval; it never replaces, retries, or
  deletes, and leaves an uncertain outcome's pending record for the trusted
  acknowledgement. Keep file text out of summaries and results. See ADR-0054.
- The `workspace_rename_file` and `workspace_delete_file` model tools follow the
  same advertisement, live-recheck, approval, and writers-stopped rules, under
  their own digest domain tags (`omgcode-file-rename-v1`,
  `omgcode-file-delete-v1`). Each reads its source live through the audited
  broker (at most 1 MiB, bytes not interpreted) before recording an approval,
  and binds the approval to that size and SHA-256 and to the normalized names.
  A rename must find its destination absent and its parent present before an
  approval, never replaces an entry, and is not checkpointed. A delete uses only
  `FileBroker::apply_removal`, which checkpoints the original bytes first and
  follows the checkpointed apply's gates, recheck, and uncertain-outcome rules.
  The native rename must pin the source, verify its bytes through the pinned
  handle, and use a no-replace primitive; the native removal must verify the
  object it removes (a verified handle on Windows, the pinned inode's link count
  afterwards on Linux). Neither retries, repairs, or deletes after an uncertain
  outcome, and neither reports concurrent-writer detection. Keep file text and
  full paths out of results. See ADR-0055.
- The `workspace_create_directory` model tool follows the same advertisement,
  live-recheck, approval, and writers-stopped rules under its own digest domain
  tag (`omgcode-directory-create-v1`). It must find the path absent and its
  parent present through audited broker calls before recording an approval,
  and uses only the broker's single-directory create after consuming it: no
  recursive creation, no replacement, and no retry. See ADR-0079.
- The `workspace_run_command` model tool may be advertised only under live
  `model_tools`, `execute`, `read`, and `write` and a recorded toolchain
  profile for the platform; a call that names another profile is refused
  before any approval (ADR-0100). Under `prompt` its first call records a
  pending approval and starts nothing; only a later exact call (in the desktop
  shell, the same call after the turn waits for the decision) may consume an
  approved record and call the trusted runner. The model cannot approve,
  select limits, select network or host services, or reuse an approval. It
  cannot ask the tool to compose or re-parse a shell command line; it may
  name a program the approved profile exposes, including an interpreter, and
  the operator's exact-request approval covers that program and its
  arguments. Treat its output as untrusted. See ADR-0040.
- Do not enforce a package or task destination list with proxy environment
  variables or an advisory loopback proxy: a confined tree can ignore them and
  connect directly. A package-network profile is configuration only until a
  mechanism constrains every egress path, including direct IP, IPv6, UDP, DNS,
  loopback, and alternate socket families. See ADR-0034.
- A trusted `packages fetch` is an operator action, never a model tool. It may
  contact only a declared origin and path prefix, must disable redirects and
  proxy variables, cap and hash the response, and write only the private
  per-workspace cache. It sends no credential unless the operator bound one to
  the matched origin (ADR-0056): then it sends only that origin's credential,
  read through core's load under the open control store, as one sensitive
  `Authorization` header, and never to another origin. A bound credential that
  cannot be read stops the fetch before any request; it never falls back to no
  credential or another credential. Never put it in a URL, run environment,
  journal, report, error text, or model context, and record only its opaque
  identifier. Record the intent and outcome without
  the URL text. A run may read only the selected per-workspace cache root; do
  not expose its parent, journals, settings, or another workspace's root. On
  Windows the root needs a read-execute container grant, and overlapping cache
  roots are refused. Do not expose the cache on a platform that cannot
  enforce the same boundary.
- Assemble and validate a complete structured tool call before dispatch.
  Validate names, arguments, limits, session scope, and provider call identity.
  A provider adapter must parse provider JSON strictly; the core runtime then
  revalidates names, argument shape, paths, and bounds before any broker call.
  A call with a usable identifier that fails this check is answered with a
  recoverable result and recorded as refused; it dispatches nothing
  ([ADR-0099](adr/0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md)).
- Deduplicate calls within the correct request/session scope. After an ambiguous
  result, reconcile the operation instead of automatically executing it again.
- Parse malformed, oversized, interrupted, and unsupported provider responses as
  controlled failures. Model-supplied claims of success are not execution results.

## MCP boundary

- Follow the [MCP contract](mcp.md). Core-owned clients must authorize calls
  independently of model requests, server metadata, annotations, and prompts.
- Launch local servers through the same confined runner as development tools.
  SDK defaults must not create an unrestricted process or inherit host secrets.
- Give remote MCP traffic its own explicit destination/account/tool scopes.
  Treat authorization discovery URLs, redirects, tool headers, resources, and
  results as untrusted. Do not pass unrelated tokens to servers.
- Expose only implemented client capabilities. Server-requested input or work
  cannot silently grant consent, model usage, host access, or UI privileges.
- Revoke affected calls/grants on disable and observe local cleanup. Preserve
  uncertain remote outcomes; disconnection is not evidence of rollback.

## Git and credentials

- Treat Git configuration, hooks, filters, helpers, external diff/merge commands,
  submodules, transports, and worktree metadata as untrusted.
- Run Git workers in confinement with controlled configuration. Do not run
  repository-selected executable hooks or helpers with host privileges.
- Limit remote access to the authorized repository, destination, and operation.
  Use the credential service without exposing general host credential stores.
- Bind push approval to the source commit, destination ref, remote identity,
  and relevant expected remote state. Reassess changed operations.
- Unsupported required filters or repository layouts must produce explicit
  compatibility failures, rather than silently changing stored content.
- Keep model/API keys and Git credentials out of frontend state, model context,
  task environments, process arguments, logs, and error reports. Use narrow
  host-side credential services and redact before recording diagnostics.
  One reviewed exception exists ([ADR-0149](adr/0149-sign-source-control-accounts-in-through-git-credential-manager-and-give-validated-git-and-gh-runs-a-workspaces-accounts.md),
  which replaced ADR-0147's): a source control account that the operator
  selected for a workspace may reach the environment of a model command whose
  program is `git`, running `push`, `fetch`, `pull`, `clone`, or `ls-remote`,
  as a command-scope HTTPS header, or `gh`, as `GH_TOKEN`, under that
  decision's binary, argument, configuration, network, run-alone, and
  output-redaction rules. The runner must check that each program and every
  folder on the run's `PATH` can be changed only by an administrator, and on
  Windows that each program carries its pinned publisher's signature, before
  any token is read. Those rules must refuse every feature that can read the
  environment into output, such as a jq filter, start a child that inherits
  it, such as an editor, browser, hook, helper, or other transport, or send
  the token to another host, because redaction matches only the token's exact
  bytes. No other task environment may hold a credential, and the trusted CLI
  `run` passes none.
- Apply the same protections to subscription access/refresh tokens, login codes,
  and verifier values. Do not import unrelated client login caches or silently
  switch subscription requests to separately billed API usage.
- An adapter obtains a stored credential only through core's load that checks
  the profile's provider kind, authentication mode, binding, and backend. Do not
  read the native store directly, and do not send a credential to a provider
  other than the one it was recorded for.
- When a selected credential cannot be read, stop the request. Do not fall back
  to another credential or to no credential.
- The operator chooses the credential source outside the webview and the model
  (a command-line argument or trusted setting). Do not combine two credential
  sources for one request.
- Send a stored credential only to the endpoint recorded with its profile. Do
  not edit a recorded endpoint in place; replacing it means removing the
  profile, which removes the credential.
- Validate an endpoint with one core rule, both when it is recorded and when
  it is used, so a journal cannot introduce an endpoint the command would
  refuse. A provider kind with no adapter accepts no endpoint.
- An adapter takes its endpoint and its credential decision from one core
  result. Do not take the endpoint from one place and the credential from
  another, and do not accept an endpoint argument beside a selected profile.
- Review secret-bearing types for accidental `Debug`, serialization, cloning,
  and long retention. Use reviewed secret-handling libraries where needed;
  do not claim that dropping an ordinary string erases its memory.
- Use established cryptographic and TLS libraries. Never disable certificate
  validation to make a connection work.
- Start every HTTP client from `omgcode_core::http_client::builder`, which
  sets TLS 1.2 as the minimum, and add a test that the new client refuses
  the self-signed fixture in `test_support::untrusted_tls`. The workspace
  `clippy.toml` refuses any other way to start a `reqwest` client and every
  method that changes its TLS versions, turns off certificate or host name
  verification, or replaces its TLS backend (ADR-0176).

## Pull request reviews

Review hosts (ADR-0143), which are also source control accounts (ADR-0149), review folders, review sessions, and the fetch
adapters for every host kind (ADR-0144, ADR-0145) are implemented; posting is
planned. These rules bind the changes that implement the
[pull request reviews](reviews.md) contract.

- Treat everything a review host returns as untrusted: titles, descriptions,
  paths, file content, and diffs. Label it, and never load it as project or
  custom instructions, even when a changed file is named `AGENTS.md`.
- Send a review host's token only to that host's recorded REST origin. Never
  follow a redirect to another origin, and never fall back to another token or
  to no token.
- Never request a URL, host, or scheme that a host's response names: a `next`
  or `Link` entry, `_links`, `url`, or a redirect. Read one page token or
  number from a link, within a short character set, and build the request from
  the adapter's own segments on the recorded origin. End a list on a repeated
  or non-advancing token, a cap, or an empty page. When a host cannot name the
  merge base, refuse the review; never substitute the target branch's tip.
- Keep a review host's token only in protected OS storage, bound to the host
  record by an opaque identifier, and read it only through core's checked load
  into the client that sends it. The request builder takes path segments and
  query pairs, never a URL, so a caller cannot name another origin. Show a
  token in no journal, log, process argument, output, error, or model
  context, and let it cross the `settings` webview once, in a write-only field
  that is emptied when the button is pressed. Record a host's removal and the
  closing of its reviews before deleting the native item, and report an item
  that cannot be deleted as `credential_orphaned`, never as success.
- A GitHub sign-in (ADR-0148) sends its device and token requests only to
  GitHub's fixed sign-in addresses, opens only `https://github.com/login/device`,
  and refuses any other verification address GitHub names. Store no client
  secret, and keep the device code and every token out of the webview, the
  journal, and output. Never hold the settings lock across a GitHub request,
  record the tokens with the revision the operator started from, and refresh
  only under the binding's session lock after checking its signed-out marker.
  Write the marker before deleting a replaced or removed sign-in's slots,
  and keep the slots when the lock or the marker fails. Write the refresh
  marker before a refresh request and refuse the token while it remains.
  Refresh only the
  sign-ins the operation can load. Do not record a token without the scope
  the confirmation named.
- Let only an operator-recorded self-hosted review host resolve to a private
  address. Refuse loopback, link-local, unspecified, multicast, and broadcast
  addresses for every host, and pin the connection to the checked addresses.
- Store fetched files only through the file broker's anchored exclusive
  create. Refuse a path that is not portable, names `.git` or `.OMGCode`, or
  collides with a stored path when case is ignored. Ignore case the way a
  volume does, by a per-character simple uppercase and then lowercase fold,
  for the reserved names too, and treat a volume's own refusal of a name that
  differs only in a way the check cannot see (an existing entry, a file where
  a directory is needed) as the same collision, not as a failure of the fetch.
- Keep each review folder apart from operator workspaces. Never register it
  as an ordinary workspace or record a container grant on it. Refuse to
  register a workspace or grant a folder that contains a review folder or
  lies inside one, and apply only the review workspace's fixed rules to it.
- Give the model no tool that posts, approves, votes, or fetches an address of
  its choosing. Its writes reach only the review's `scratch/` folder, and its
  on-demand fetch only a path already listed in the reviewed head tree.
- Bind a review to its host record's immutable identifier and REST origin,
  never to the host's name, and check the binding before every request.
  Removing or replacing the host closes the review: refuse new work, stop and
  join its turns, then delete its downloaded files. Report a deletion that
  cannot be completed as `review_removal_incomplete`, never as success, and
  keep the review closed until a retry deletes them. Report that for every
  review a host's removal closes, and ask every review start in flight to stop
  as soon as a host's removal or its token's replacement is recorded (never for
  a change that was refused), because a start holds the token in memory. The
  request is cooperative and recalls nothing: a start sends at most the request
  it is in, with the token it loaded, and the contract says so. Never describe
  it as ending the start or revoking the token, which stays valid at the host
  until the operator revokes it there. Judge the turns of each closing review on
  their own, so one that does not end leaves only its own folder.
  Check that the review is
  open at every tool dispatch, under the lock that closes it, so a running
  turn cannot make another call after the close.
- Parse every path a host names with the portable relative-path parser before
  it reaches the file layer, and send a host's text to the model only as a
  file in the review folder or as the labelled PR context message. Escape
  control and bidirectional characters in any host text that core prints into
  a message, a log, or an error. Give an error a fixed text, never the host's.
- Start a review so that every step can be undone: write the review record
  only after the fetch succeeded, delete the folder and ledger on a failure or
  a cancel, and never delete a folder that the record does not name at the
  place it names. A start that holds the settings lock does no network work.
- Count a review's on-demand fetches in a ledger that a damaged file refuses
  rather than resets, and count every retry against the request budget. Let one
  call at a time change a ledger, with an exclusive lock that refuses a second
  call instead of waiting, so concurrent calls cannot overrun a budget. Count a
  file that was stored before a failed ledger save only when its bytes are the
  bytes the host sends, and never replace a stored file.
- Fence host text that core prints into the PR context message: mark every line
  of a description so that no line of it can pass for a field, its own end, or a
  file of the list, and size every file that the fetch writes (the manifest, the
  file list) while its records are built, so that a limit is met by ending the
  list as partial and never by failing after the downloads.
- Keep the characters that the review text shows as escapes and the characters
  that the path parser refuses the same set, with one shared predicate and a
  test over every code point, so the path the context shows is the path a draft
  names.
- Do not let a caller that cannot see the desktop's turns delete a review
  folder. The trusted CLI closes reviews and reports `review_removal_incomplete`;
  the desktop, which stops its own turns first, deletes. Bound any comparison of
  host files that cannot be cancelled by a size limit.
- Give a review's tool only the actions its contract lists. A review session
  offers no command, web fetch, Git, or host-services tool, and the file layer
  refuses a write outside `scratch/` even when the model names a path that
  only looks inside it.
- Post only recorded drafts, after the operator's own action and a native
  confirmation, against the head commit that was reviewed, checked again
  after the confirmation. Never use a host call that can publish anything but
  the text it sends, such as GitLab's bulk publication of pending draft notes.
  Record each draft's outcome, and never retry an uncertain post
  automatically.

## Development toolchains

- Follow the [development-tool contract](development-tools.md). Explicitly
  declare installed or managed toolchain inputs and narrowly scoped exceptions
  to workspace-only data access.
- Expose required compilers, helper binaries, libraries, SDKs, and non-secret
  setup resources read-only. Keep trusted discovery and broker search paths
  outside project control.
- Redirect outputs, virtual environments, temporary files, and mutable caches
  to designated writable resources. Prevent alternate writable paths to a
  supposedly read-only toolchain.
- Do not inherit a general host PATH, home, credential-bearing configuration,
  or global package cache. Derive the required environment without secrets.
- Apply containment to build scripts, package hooks, test programs, code
  generators, language servers, and all descendants. Tool registration is not
  permission to run commands outside confinement.
- Toolchain profile discovery only proposes profiles. It runs no program,
  reads no repository configuration such as `rust-toolchain.toml`, and grants
  nothing; the operator selects proposals and confirms a native dialog before
  core records them
  ([ADR-0103](adr/0103-generate-toolchain-profiles-from-installed-toolchains.md)).
- Separate toolchain installation/updates and package networking from ordinary
  execution. Do not make a host installation writable to an untrusted task.

## Frontend, persistence, and dependencies

- Render untrusted content through safe text or sanitized Markdown. Disable
  executable HTML and automatic remote resource loads.
- Build the desktop interface only from elements and text nodes. Do not use
  `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `document.write`, `eval`,
  `new Function`, inline script or style, browser storage, or remote URLs in
  the frontend. Tests must scan for each. Show bidirectional override
  characters as visible markers.
- Escape any untrusted field that appears beside a decision control with core's
  display-safe functions, so control, bidirectional, zero-width, and other
  invisible format characters are visible. They do not detect homoglyphs or mixed
  scripts, and new code must not claim they do.
- Treat the derived session index as a cache. It is never an authority. Resolve
  a journal path from it only through a function that revalidates the stored
  path against the strict layout and the file name's UUID, and then validate the
  journal again when it is opened. Build a search expression from user text by
  quoting terms and binding it as a parameter, never by concatenating query
  syntax. Opening an observer must not take the writer lock.
- Do not load remote pages or previews into a webview with privileged IPC.
  Restrict navigation, resource loading, clipboard effects, and terminal escape
  features. Terminal output must not change application permissions.
- Parameterize database queries and validate serialized state. Preserve
  transaction and migration integrity during failure and restart.
- Store tool lifecycle and authorization records outside the task's writable
  view. An interrupted operation must remain visibly incomplete until reconciled.
  Schema-version-2 session tool intents and results are inspection evidence;
  a recorded intent is not permission to replay, and a failed turn may leave an
  intent without a result.
- Follow [session storage](session-storage.md) for core-owned JSONL journals,
  single-writer durability, bounded parsing, recovery, and archive transitions.
  Keep journals/indexes/artifacts outside task access and redact known secrets
  before persistence. Historical grants or transcript role labels cannot confer
  current authority. Never execute recorded tool calls during replay or restore.
- Review dependency updates, build scripts, procedural macros, frontend packages,
  and update mechanisms as executable supply-chain inputs.
- Explain the threat, failure behaviour, and tests for changes to these
  boundaries. Passing memory-safety checks alone is not security verification.
