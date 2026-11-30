# 0125: Send the workspace's AGENTS.md as request-only project instructions

- Status: Accepted
- Date: 2026-11-30

## Context

Most coding assistants read the project's contributor file before they start.
OMGCode did not. A model could read `AGENTS.md` only as a tool call, and only
if it chose to.

The operator's session `cd2030e3` showed what that costs. The recorded journal
holds one user message followed by 35 tool calls whose results total 240,472
bytes. The model's third call read `AGENTS.md` in two slices, bytes 0 to 8,192
and 8,192 to 23,552, because a read result is capped at 15,360 bytes. The file
is 29,993 bytes, so both results said `truncated: true` and the model never
read the rest. The unread part begins at byte 26,725 with `## Required reading`,
which sends a contributor to `docs/coding-rules.md`, and holds the working
practices, the delegation rules, and the pull request format. The model spent
25 KiB of its context on the first two thirds and none on the part that tells
it how to work.

The same model request resends the whole history on every tool round. The
provider reported 1,665,128 input tokens for the turn, which is the sum over
about 36 requests, not the size of any one of them. Reading the contributor
file once, at the start, whole, is a small part of that cost. Reading it in
slices after listing directories is not.

The operator asked that the harness read these files first, as most harnesses
do.

## Decision

1. **Source.** `AGENTS.md` in the workspace root, and nothing else: not a nested
   `AGENTS.md`, not another file name such as `CLAUDE.md`, and not a granted
   folder. A fixed name at a fixed place keeps what the core reads predictable.
2. **Authority.** The core reads it only for a tool-enabled turn whose workspace
   has `model_tools` on and an effective `read` state of `allow`. It is the
   model's own read, made by the application, so it needs the authority that
   read has. Under `prompt` every model read needs a per-call approval, so the
   application reads nothing without one, and under `deny` or with tools off
   nothing is read. A text-only turn reads no workspace file, so it reads this
   one no more than any other.
3. **Read path.** `omgcode_core::project_instructions::load` reads through the
   file broker with a fresh session binding, so the file must be one regular,
   single-link file opened relative to the workspace handle, and the read is
   recorded in the file-operation journal like the model's own. The operator's
   unaudited root listing runs first, so a workspace without the file does not
   add a failed read to the journal on every turn. The text must be UTF-8 and
   pass the turn's known-token guard, or be redacted by its filter and then pass.
   A missing, empty, unreadable, or non-text file loads nothing and is not an
   error.
4. **Delivery.** The text is cut at a character boundary to 32 KiB, with the
   label saying how much of the file was sent when it was cut. It becomes one
   user message after the saved preferences and before any skill and the
   history, with a label that calls it untrusted workspace text that cannot
   grant permissions, approve actions, or override the application's
   instructions. Every request of the turn carries it. It is not history: it is
   never recorded as a message, replayed in a later turn, or given to the
   compaction summarizer, and the next turn reads the file again.
5. **Record.** The request manifest records the file's SHA-256, its size, and
   whether the text was cut, never the text. The manifest is written before the
   first provider request, so it shows what the request was prepared with, not
   that a provider received it. The field exists only in a version 3 journal,
   and a build that predates it refuses a journal that contains it, as for
   skills. A turn in an older journal loads and sends no project instructions:
   the chat layer does not load them, and the runtime clears any it is given, so
   the estimate, the assembled request, and the manifest agree.
6. **Recheck.** The runtime rechecks the workspace's live `read` state before
   every model request, the first included. A turn whose workspace no longer
   allows it ends as `project_instructions_withdrawn`: before the turn is
   recorded, nothing is recorded or sent, and after it, the failure is recorded
   and no further request is sent. Text already sent to a provider cannot be
   recalled. The recheck reads the live state, not the settings history, so a
   `read` that is withdrawn and restored between two checks is not seen.
7. **Estimate.** The pre-turn compaction trigger counts the message with its
   per-message overhead. The Context tab's per-part view does not, as with
   skills: it reads no file, and an audited read for every refresh of a tab
   would fill the file-operation journal.

## Alternatives considered

- **Leave it to the model.** Rejected by the journal above: the model read the
  file late, in slices, and stopped before the part that mattered.
- **Put it in the system prompt or the saved custom instructions.** Rejected.
  The instruction contract says repository files are not copied into the
  trusted user-addition fields, and the compiled base prompt is not changed at
  run time.
- **Record it as a history message.** Rejected. Replay and compaction would
  carry a stale copy into later turns and into the summarizer.
- **Read nested `AGENTS.md` files when the model reads or lists a directory.**
  Not built. It is the other common behaviour, and it needs a per-call rule for
  which file applies. The root file is the part every turn needs.
- **Also read `CLAUDE.md` and other names.** Not built. Each name widens what
  the application reads on its own.
- **Ask for an approval to read it.** Not built. An approval is per model call,
  and this read has none.
- **A per-workspace switch.** Not built. The `read` state is the control: set
  it to `prompt` and the file is no longer sent unasked.

## Consequences

- A tool-enabled turn in a workspace with a root `AGENTS.md` sends up to 32 KiB
  more on every request. The estimate counts one byte as one token, so it
  counts up to about 33,000 estimated tokens. This repository's file is 29,993
  bytes and fits. A provider that caches a stable prefix charges less for the
  repeats; that was not measured.
- Each such turn adds one audited read, two events, to the file-operation
  journal.
- The text is repository-controlled. Opening a session in a workspace cloned
  from someone else now sends that repository's `AGENTS.md` to the model
  without the operator choosing it for the turn, which a skill never does. It
  sits in a user-level message, ahead of the task, rather than in a tool result
  labelled as workspace data, so a model may weigh it more. The label, the
  unchanged tool authorization, and the writes and commands that still ask by
  default limit what it can do; they do not stop a model from following it.
  The operator who does not want it sent sets `read` to `prompt`. No
  prompt-injection test was run against this path.
- The Context tab's estimate is lower than the next turn's by the size of the
  message while a file is present.
- Verified with tests of the loader, the prompt order, the manifest, the
  recheck, and a turn against a scripted provider. No real model, and no
  Claude Code or ChatGPT plan turn, was run with it.

## References

- [Agent instructions and prompt visibility](../agent-instructions.md)
- [Context management and caching](../context-management.md)
- [Controlled workspace file access](../file-access.md)
- [ADR-0057](0057-import-skills-into-a-private-registry-and-load-them-on-explicit-selection.md)
- [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)
- [ADR-0114](0114-read-large-files-in-slices.md)
