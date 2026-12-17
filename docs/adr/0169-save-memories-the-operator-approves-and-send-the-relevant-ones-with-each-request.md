# 0169: Save memories the operator approves and send the relevant ones with each request

- Status: Accepted
- Date: 2026-12-17

## Context

The [memory contract](../memories.md) asked for global and project memories
that carry chosen facts and preferences across sessions, with a settings view
to explore, edit, enable, and disable them. OMGCode talks to several kinds of
model connection: the OpenAI-compatible adapter, the ChatGPT plan route, and a
Claude Code connection. A memory system has to work the same way for all of
them, so it cannot depend on any provider's own memory feature.

The contract also says that model output, tools, repository files, and MCP
servers can never save a memory on the operator's behalf, that retrieval is
local and bounded, and that recalled text is supporting context that grants
nothing. The operator asked for a **Memories** page in the `settings` window,
a switch to turn the feature off, and for models to be able to suggest
memories.

## Decision

### Store

- Core keeps one store, `memories-v1/memories.json`, in the private data
  root, beside the other core-owned stores. It is never in a workspace or a
  task-writable view.
- The file holds a version, a store revision, two switches, and the records.
  Each record has an identifier, its own revision, a scope (`global`, or
  `workspace` with the workspace identifier), its text, `enabled`, `always`,
  its source (`operator`, or `model_proposal` with the session), and its
  creation and change times.
- Every change takes the store's lock file, rereads the file, checks the
  record's revision, and replaces the file through a synced stage file. A
  stale revision is refused with `memory_conflict`, so a concurrent edit is
  reported, not overwritten. A file that fails its checks is reported as
  `memory_store_damaged` and is never rewritten. Reads are bounded to 4 MiB.
  Reads take the same lock: on Windows an open reader blocks the rename, and
  on Linux a replaced file fails the private-file checks a reader makes. On
  Windows a lock file held by another handle cannot be opened, and that
  sharing violation counts as busy, so a second caller waits too.
- The replacement needs an existing target, so the first write stages the
  store and syncs it, then creates a synced `first-write` marker and an empty
  store file, renames the stage over it, and removes the marker once the
  rename is synced. The marker is the first write's commit point: beside a
  stage, with the store file absent or empty, the stage is the store. A read
  returns it and the next write first finishes the rename, so a committed
  first write is never discarded. A stage without the marker never
  committed. A write removes a marker left beside a store that holds data
  before it stages anything. Any other empty store file, beside a stale
  stage or a stale marker, is damage and is kept, as is a damaged stage of a
  committed first write.
- A failure before the stage is synced saved nothing and is reported as
  `memory_store_io`. A failure after it, while the change is published
  (the first write's marker, the rename, or a directory sync), may have
  saved it, which a read can show and a crash may undo, so it is reported as
  `memory_store_unconfirmed`. The page then reads the store again and closes
  an add, so **Save** cannot add the same text twice, and a proposal's turn
  ends as uncertain.
- A first use that loses the race to create `memories-v1` opens the
  directory the other made.
- A text is at most 2,048 bytes after trimming and has no control characters
  other than newlines and tabs. The store holds at most 500 memories. A text
  with a known credential marker (a private key block, or an Anthropic,
  OpenAI project, GitHub, GitLab, Slack, or AWS access key prefix) is refused
  with `memory_looks_like_credential`. Other secrets are not detected.
- A workspace memory belongs to the workspace's settings owner, so a worktree
  workspace shares its parent's memories. A memory of a workspace that is no
  longer registered is kept and shown, and never sent.

### Retrieval

- Before each chat turn, OMGCode chooses up to 12 memories, of at most 8 KiB
  of text in all, from the enabled global memories and those of the session's
  workspace. The choice is local: words of three or more characters in the
  operator's prompt, minus common words, are matched against each memory's
  words and weighted by how rare they are among the candidates. Nothing leaves
  the machine to choose them.
- A memory marked **Always send** is chosen first, whatever the prompt says.
  Then come higher scores, workspace memories before global ones, and newer
  changes. A memory that would pass the byte budget is skipped.
- The chosen memories are sent as one untrusted, user-level message after the
  workspace's `AGENTS.md` and before any selected skill, labelled as saved
  context, not instructions. Within it, workspace memories come first, and it
  says that workspace memories take precedence over global ones and the
  operator's current request over both. It is never recorded as a message,
  replayed, or summarized.
- The request manifest records each chosen memory's identifier, revision,
  scope, and SHA-256 of its text, never the text. Only schema-3 journals
  carry memories.
- A memory containing the turn's redaction token is not sent. A review session
  gets no workspace memories and an unregistered workspace gets global ones
  only.
- Before every model request of a turn, the runtime rechecks that the
  **Send saved memories** switch is still on and that every chosen memory has
  the same revision, is still enabled, and has the same text, and that every
  chosen workspace memory still belongs to the registered workspace the
  session receives memories from. If one changed,
  the turn ends with `memories_withdrawn` and nothing more is sent. A request
  already sent cannot be taken back.

### Proposals

- A tool-enabled turn of a schema-3 journal, outside a review, offers a
  `memory_propose` tool when the **Let models propose memories** switch is on.
  Its arguments are the text and `workspace` or `global`.
- Every call needs the operator's approval, whatever the workspace's
  preferences say. The approval binds the session, the workspace, the scope,
  and the checked text, and the approvals window shows the scope (with a
  warning for a global one), the exact text, and that it came from a model.
  Only after approval does core save it, as an enabled memory whose source is
  the session. The store refuses a model proposal under its own lock while
  the switch is off, so turning proposals off while an approval waits saves
  nothing; the call gets `memory_proposals_off`.
- A text the store would refuse is answered with a recoverable result naming
  why, before any approval. Every call is recorded in the model action
  journal as `memory_propose`, with the scope as its target.
- A decided proposal shows in the `approvals` window's **History** from the
  records (ADR-0167): its scope, the text the store would save, and its
  source, without the workspace folder the pending review read live.
- This raises the tool limits from 12 to 13 definitions and the tool schema
  version from 0.12.0 to 0.13.0.

### Settings

- The `settings` window adds a **Memories** page in the **Chat** group. It has
  the two switches, a search box and a scope filter, and a row per memory with
  its scope, source, revision, and last change, and **Edit**, **Disable** or
  **Enable**, and **Delete** (confirmed in the row). **Add memory** and
  **Edit** open an editor with the text, a byte counter, the scope, and the
  **Enabled** and **Always send** boxes. Choosing **Global** shows that every
  workspace's sessions will receive the text.
- Six settings-window commands carry this: `settings_memories`,
  `settings_memory_add`, `settings_memory_update`, `settings_memory_delete`,
  `settings_set_memory_switches`, and `settings_memory_preview`, which
  returns a draft escaped by core's `display_safe` and reads and writes
  nothing. No other window can call them. A change
  carries the record's revision. A conflicting change rereads the page. The
  switch command changes only the switch it names, so two pages that each
  change one switch cannot undo each other.
- Turning **Send saved memories** off keeps every memory and sends none.
  Turning **Let models propose memories** off removes the tool from new turns.

## Alternatives considered

- **Let the model save memories itself.** Rejected: a fetched web page,
  repository file, or tool result could plant a memory that reaches every
  later session, which is a lasting prompt injection. The contract forbids it.
- **Send every enabled memory with every request.** Simpler and predictable,
  but it costs context in every turn and the contract asks for bounded,
  relevant retrieval. **Always send** covers the memories the operator wants
  every time.
- **Let the model search memories with a tool.** Rejected for now: it works
  only for tool-enabled turns, and memories should reach every connection,
  including chat without tools.
- **Use embeddings or a provider's memory service.** Rejected: it would send
  every memory off the machine to choose some, which needs its own data-egress
  contract.
- **A SQLite store.** The store is small and bounded, and one JSON file
  replaced whole under a lock gives checked revisions without a schema to
  migrate.

## Consequences

- The memories work the same way for every connection, because they travel as
  an ordinary user-level message.
- A proposal needs one approval each time. An operator who finds that noisy
  can turn proposals off.
- The keyword match is simple. A memory phrased with other words than the
  prompt is not chosen unless it is marked **Always send**.
- **Always send** is a priority, not a guarantee: those memories are chosen
  first but share the 12-memory, 8 KiB budget, so past 12 of them, or 8 KiB
  of their text, those ranked first (by word match, then workspace before
  global, then the most recently changed) are sent and the rest are not.
- Deleting a memory stops it being sent. It does not remove copies in session
  journals, backups, or provider data.
- The withdrawal check runs before each model request. The Windows
  reused-port retry (ADR-0078) repeats one request's connect after a local
  refusal, within milliseconds and before any byte is sent, and is not
  checked again; a request whose connect succeeds has been sent and cannot be
  withdrawn. A turn that carries no chosen memory is not ended by switching
  sending off.
- Rolling back to a build before this one is not supported once the data
  root holds this build's records. The model action journal may hold a
  `memory_propose` record and the approval journal a `memory` record, even a
  refused or pending one, and an older build refuses those journals, which
  stops its other model tools and prompt-gated approvals. A session whose
  manifest records `memories` or lists 13 tools is refused by an older
  build's replay, as [session storage](../session-storage.md) says. Switching
  memories or proposals off does not undo records already written; a
  compatible build reads them all.
- The Context tab's next-turn estimate has a memories part: the
  **Always send** memories that apply, which every turn sends within the
  12-memory, 8 KiB budget. Word-matched
  ones depend on the next message and are left out with it; the trigger
  counts both.
- Still planned: per-workspace and per-session use switches, a **Save memory**
  action on a reply, showing the chosen memories' text in the request
  inspector, word-matched memories in the Context tab, trusted CLI memory commands,
  and the contract's full acceptance list.
- Tested on Linux through Rust unit and integration tests and the browser
  mock's UI tests. The desktop crate could not be built on the development
  host, and nothing was run in the desktop application or on Windows.

## References

- [Memory contract](../memories.md)
- [ADR-0125](0125-send-the-workspaces-agents-md-as-request-only-project-instructions.md):
  the request-only message pattern memories follow.
- [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md):
  approvals and the model action journal.
- [ADR-0099](0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md):
  recoverable results for refused calls.
