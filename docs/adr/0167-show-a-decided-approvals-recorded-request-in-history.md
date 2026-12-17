# 0167: Show a decided approval's recorded request in History

- Status: Accepted; amends ADR-0046, ADR-0065
- Date: 2026-12-17

## Context

The `approvals` window's **History** tab listed the 50 most recent decided
records as rows with a state chip and no control. An operator could see that
something was approved or denied, but not what. `approval_detail` answered
every non-pending record with `stale` and no fields, and read nothing.

The pending review cannot simply run again. Core's review
([ADR-0046](0046-decide-model-tool-approvals-in-an-isolated-desktop-window.md))
recomputes the approval digest from a recorded request and the live
workspace. Once an approved edit, multi-edit, rename, or delete has run, the
file the digest bound has changed, so no candidate reproduces it. A Git
write's digest binds the repository state its confined preparation found,
which has changed too. A command's digest binds the source control accounts
selected from the settings at the time, and every review is `stale` once
the settings revision changes. Running the live review for history would
also append a file audit record per read and could start the Git worker.

The approval record holds a digest and a summary, never arguments. Two
records written by core already link a decided approval to its request:

- The model action journal records, for every call that was refused because
  it needed (`approval_required`), was denied (`approval_denied`), or outlived
  (`approval_expired`) an approval, and every call that consumed one
  (`authorization.approval`), the approval identifier, the session, the
  workspace, and the call identifier. A consuming record also holds the
  request digest; a refusal does not.
- The session journal records each tool request's call identifier, tool, and
  exact argument text.

## Decision

`approval_detail` keeps the live review for a pending record. For a decided
one it calls core's new `review_recorded_approval`:

1. `ActionJournal::approval_calls` reads every retained journal file, as
   `actions list` does, and returns the calls that name the approval, at most
   64, each once.
2. A call counts only when it names the approval's own session and
   workspace, and, when its record holds a request digest, the approval's
   own digest.
3. The session journal's tool requests with one of those call identifiers
   and a tool of the approval's operation are parsed by the dispatcher's own
   strict parser. A request that fails to parse is skipped: the dispatcher
   refuses it before it asks.
4. One distinct request (tool, parsed arguments, and granted folder) is the
   new binding `recorded`. Requests that differ, for example because a model
   reused a call identifier in another turn, are `ambiguous` and nothing is
   shown. None is `not_found`. A Git push has no reviewable tool and is
   `not_found`.

A `recorded` detail carries the tool and the fields the pending review shows,
built by the same display-safe helpers, less every value that review read
from the live workspace or settings: an edit's or delete's size and digests,
a rename's source size and digest, the web host allowlist, a command's
network and source control accounts, and a Git write's parent, resolved
target, and per-path changes. A create keeps its size and SHA-256, which are
of the content it names. It never carries a review token, `waiting` is false,
and `allow_host` is null. Nothing in the workspace is read, no file audit
record is written, and no worker starts. The session journal is inspected
without the writer lock, as for a pending review, even while a turn runs.

In the window, a History row is a button like a pending row, with the state
chip where a pending row shows its countdown. Choosing it, by click or with
the arrow keys in the History list, loads its detail. The review shows a
**History** eyebrow, the state as its chip (for example **Approved**, or
**Approved and used** for a consumed record), a line that says the request is
shown from the session's records and which values are not repeated, the
**Request** card and change views as for a pending request, and no decision
bar. A chosen History record stays selected across polls and when a request
arrives; choosing the **Pending** tab selects the soonest-expiring pending
request again. Escape in the review returns to the selected row on whichever
tab lists it.

## Alternatives considered

- **Run the live review for decided records.** It fails for every changed
  file, every Git write, and every record after a settings change, and it
  reads workspace files and may start the worker for a display.
- **Snapshot the shown fields when the operator decides.** Faithful to what
  was on screen, but it needs new persistent storage for argument text, up
  to 32 KiB a request, with its own retention and privacy rules, and it
  covers neither CLI decisions nor records decided before the change.
- **Store arguments in the approval journal.** The approval record holds a
  digest and a summary on purpose; adding arguments changes that journal's
  contract for every reader.
- **Link by call identifier alone, newest match wins.** A model chooses its
  call identifiers and may reuse one in another turn. Showing a guess as what
  was approved is worse than showing nothing, so differing matches are
  `ambiguous`.

## Consequences

- An operator can read what each decided record in History asked for:
  edits as line differences, commands with their program and numbered
  arguments, fetches with the URL.
- The link depends on the action journal's retention (four archives and the
  active file). A record whose calls were rotated out is `not_found`.
- A turn cancelled while it waited records a `cancelled` refusal with no
  approval identifier, so an approval decided afterwards is `not_found`.
- A refusal record holds no request digest, so a denied or expired record is
  matched by approval identifier, session, and workspace, then by the one
  distinct request. Approval identifiers are random version 4 UUIDs that core
  creates.
- Right after a decision in the desktop, the waiting turn may not yet have
  written its record; selecting the row again shows it.
- The view grants nothing. `approval_decide` still refuses every non-pending
  record with `not_pending`.
- Verified with core unit tests for the journal lookup and the linking rules,
  and desktop service tests in which a consumed edit, a consumed command, and
  a denied edit show their recorded fields with no file read and no token,
  and a record whose turn was cancelled is `not_found`. The frontend tests
  were written but not run locally, because no Node.js is installed on the
  development machine; CI runs them. Not observed in the running desktop
  application.

## References

- [ADR-0046](0046-decide-model-tool-approvals-in-an-isolated-desktop-window.md)
- [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)
- [ADR-0065](0065-redesign-the-desktop-windows-with-one-dark-theme-and-split-layouts.md)
- [ADR-0137](0137-use-the-cards-design-in-the-main-and-approvals-windows.md)
- [Desktop interface](../desktop-interface.md)
