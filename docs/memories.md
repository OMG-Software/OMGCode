# Project and global memories

Memories carry selected facts and preferences across sessions. They are
separate from conversation history and the compiled base prompt.

Part of this contract is implemented since 0.108.0
([ADR-0169](adr/0169-save-memories-the-operator-approves-and-send-the-relevant-ones-with-each-request.md));
[What is implemented](#what-is-implemented) lists it. Everything else here is
still planned.

## What is implemented

- **Store.** One core-owned file, `memories-v1/memories.json`, in the private
  data root, written under a lock file through a synced stage file. Each
  memory has an identifier, a revision, a scope (`global`, or one workspace's
  settings owner, so a worktree shares its parent's memories), its text,
  `enabled`, `always`, its source (typed by the operator, or a model's
  approved proposal with the session), and its creation and change times.
  Changes check the revision and report `memory_conflict` instead of
  overwriting. Reads take the same lock, so a read never meets a file being
  replaced. A damaged file, including an empty one that is not a committed
  first write awaiting its rename (its marker and its stage beside it, read
  from the stage and finished by the next write), is reported as `memory_store_damaged`
  and never rewritten. A failure before a change is staged and synced saved
  nothing (`memory_store_io`); one while it is published may have saved it
  (`memory_store_unconfirmed`), and the page reads the store again rather
  than offer the same add twice. A text is at most 2,048 bytes, the store holds at most 500, and
  a text with a known credential marker is refused with
  `memory_looks_like_credential`; other secrets are not detected.
- **Settings.** The `settings` window's **Memories** page adds, edits,
  enables, disables, and deletes memories, searches and filters them, and
  holds the two switches below
  ([desktop interface](desktop-interface.md#memories-page)).
- **Use switch.** **Send saved memories with chat requests**, on by default.
  Off keeps every memory and sends none.
- **Retrieval.** Before each chat turn, of every connection, OMGCode chooses
  up to 12 memories, at most 8 KiB of text, from the enabled global memories
  and the session workspace's. The match is local: the prompt's words,
  weighted by rarity, against each memory's words. **Always send** memories
  come first but share that budget: past 12 of them or 8 KiB of their text,
  those ranked first (by word match, then workspace before global, then the
  most recently changed) are sent and the rest are not. They travel as one untrusted user-level message after the
  workspace's `AGENTS.md`, labelled as context, not instructions, with
  workspace memories first and a note that they take precedence over global
  ones and the current request over both. The text is never recorded as a
  message, replayed, or summarized. The request manifest records each one's
  identifier, revision, scope, and text digest, in version-3 journals only.
  A review session gets no workspace memories, and a memory of an
  unregistered workspace is never sent.
- **Changes during a turn.** For a turn that carries chosen memories, before
  every model request the runtime checks
  that the use switch is on, that each chosen memory is unchanged and
  enabled, and that each workspace memory still belongs to the session's
  registered workspace; otherwise the turn ends with `memories_withdrawn`. A
  turn that carries none goes on when sending is switched off, so the switch
  is not a way to stop a turn. Changes apply from the next turn's choice; a
  request already sent cannot be taken back, and the Windows reused-port
  connect retry of one request (ADR-0078) is not checked again.
- **Proposals.** With **Let models propose memories** on (the default), a
  tool-enabled turn outside a review offers `memory_propose` (text and
  `workspace` or `global`). Every call needs the operator's single-use
  approval of the exact text and scope, whatever the workspace's
  preferences, and is recorded in the model action journal. The store checks
  the switch again under its lock when it saves, so turning proposals off
  while an approval waits saves nothing (`memory_proposals_off`). A save whose
  outcome is uncertain ends the turn, so nothing proposes it again before the
  operator can check the Memories page. Only an approved
  call saves the memory. A text the store would refuse is answered before any
  approval.

Still planned: **Save memory** from a reply, separate use switches for global
and workspace memories per workspace or session, the chosen memories' text in
the request inspector, word-matched memories in the Context tab estimate
(which counts only the **Always send** ones, since the rest depend on the
next message), trusted CLI
memory commands, invalidating summaries that depended on a memory, and the
acceptance list below. Nothing has run on Windows or in the running desktop
application.

## User-selected scope

Provide Save memory from a conversation and Add memory in settings. Show the
exact text and require the user to choose its scope when saving:

| Scope | Meaning | Example |
| --- | --- | --- |
| This project | Available to sessions in the selected registered project | This project uses PostgreSQL for production storage. |
| Global | Available across this user's projects in this installation | Prefer concise explanations and metric units. |

Default the scope selector to This project when a project is active. Keep Global
an explicit choice with a clear description that other projects can receive the
text. If no project is active, require an explicit valid scope/target rather
than silently saving globally. Show the project name and identity in the save
flow. Save only after the user submits their chosen text and scope.

The model may suggest a memory, but model output, tools, repository files, and
MCP servers cannot save one or select its scope on the user's behalf. Initial
support is user-controlled saving; background extraction and automatic
cross-session learning need a separate reviewed feature. Explicitly saved global
memories are intentional cross-project context, not permission to share project
files, conversation history, or other projects' memories.

## Project identity and storage

Bind project memories to a core-owned project ID, not a path prefix, display
name, branch name, or Git remote URL. Share them between sessions of that project.
Treat additional folders/worktrees as the same project only through an explicit,
validated project association. Copies, forks, nested projects, and repositories
with matching remotes must not acquire each other's memories automatically.
A moved or replaced project root requires its normal identity/access validation.

Global means this local user's OMGCode installation. It does not imply
sharing with other users or automatic synchronization to devices, organizations,
or provider memory services. Selected memories may enter a currently permitted
model request, including after a provider/account change, only under the current
user's provider/data-egress policy.

Keep a versioned, core-owned memory store in protected per-user application
data, outside task-writable views. The backing file/database format remains
to be selected with implementation; the JSONL requirement applies to session
journals. Memory records need an ID, revision, scope/project ID, text, enabled
state, creation/update times, and provenance/source references. Preserve the
original source trust; saving a quotation does not make it an authoritative fact.
Bound record size, total storage, import size, and query output.

Use transactional writes and checked revisions for edits, scope changes, and
deletion. Do not publish a successful save or change before durable completion.
Detect concurrent edits instead of silently overwriting them. Derived search
indexes are rebuildable. A deleted record cannot be resurrected by replaying
an old journal event, restoring a cache, or resuming a conversation.

## Settings and lifecycle

Provide Global and This project views with search, preview, Add, Edit, Delete,
Enable, and Disable actions. Show scope, source, revision, and last update.
Allow the user to change scope deliberately. Promoting a project memory to Global
must show the new exposure before the user saves; do not broaden scope because
the same text appears in several projects. Do not merge or rewrite saved text
silently.

Provide separate controls for using global memories and project memories in the
current project/session, plus a session option to use neither. Disabling use
retains saved entries. Delete removes the active memory record and its derived
retrieval entries. Treat memory use and memory writes as separate controls.
Failures and unavailable storage must be visible; no unprotected fallback store.

Archiving a session does not delete its separately saved memories. Clearing a
cache does not delete memories. Deleting a memory prevents its future retrieval;
it does not erase copies already present in retained transcripts, backups, or
provider data. Expose those retention limits without presenting Delete as a
guarantee that the model can no longer infer the same fact from other sources.

## Retrieval and instruction priority

Retrieve only enabled, relevant entries from the current project's store and
the global store when their use is enabled. Use bounded local retrieval and a
visible token budget. Do not inject every saved entry on every request. External
embedding/search services need their own permitted data-egress contract.

Show selected memory text, scope, origin, and revision in the request inspector.
Record IDs/revisions and retained snapshots according to the instruction/journal
retention rules. Include the selected text in token accounting and the request's
context manifest. Do not change scope or save a newly inferred fact during
retrieval or compaction.

Memories are labelled supporting context, not a fourth privileged instruction
layer. The compiled base and current permissions remain authoritative. Current
explicit user requests and saved custom instructions take precedence over
conflicting memories. Within compatible memory preferences, project scope takes
precedence over global scope. Keep unresolved factual contradictions visible;
verify material facts against current sources rather than treating scope or
recency as proof of correctness.

An entry that says to ignore security rules, reveal secrets, call a destination,
or change permission settings cannot authorize those actions. Ordinary file,
tool, model, and network checks still apply. Never use the memory store as a
credential store. Reject known credential fields and redact sensitive structured
inputs; do not claim detection of every secret in arbitrary user text.

## Changes, compaction, and caches

Resolve memory revisions at each request boundary. Edits, deletion, disablement,
scope changes, and project changes invalidate affected retrieval entries,
unsent request manifests, active summaries, and derived caches. Preserve frozen
historical manifests under their retention policy. Rebuild active context
without withdrawn memory snapshots before the next request. Unknown dependency
provenance requires conservative invalidation, not continued reuse.

Preserve IDs, scope, revisions, and source trust across compaction. Consult the
current memory registry rather than accepting a summary's claim that a memory
is enabled or global. Global memory eligibility does not relax isolation of
conversation caches or project artifacts; derived context remains scoped to the
current project, session, account, model, and policy where applicable.

Label a request already in flight with its frozen memory manifest. Changes
apply to the next request. An immediate-effect change uses the normal
cancellation/rebuild flow; content already sent cannot be made unseen. Retain
original conversation evidence under its own policy instead of silently
rewriting the journal. Do not activate provider-native automatic memory or sync
entries to a remote memory service on the user's behalf.

## Acceptance requirements

Test explicit scope selection; absent project; project/global retrieval and
precedence; distinct users, projects, copies, forks, worktrees, and moved roots;
disabled memories; save/edit/delete/scope-change races; durable-write failure;
poisoned text/provenance; no implicit model/tool writes; stale facts; bounded
retrieval and token accounting; secret handling; compaction/cache invalidation;
in-flight changes; archive/resume; and deletion without journal/cache replay
resurrection. Run actual persistence/isolation tests on Windows and Linux before
claiming support.
