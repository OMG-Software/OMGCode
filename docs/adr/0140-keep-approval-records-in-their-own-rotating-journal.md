# 0140: Keep approval records in their own rotating journal

- Status: Accepted
- Date: 2026-12-02

## Context

Approval records (ADR-0039, ADR-0063) were events in the settings log,
`control-v1.jsonl`. That log has no rotation. It holds at most 4,096 events
and 8 MiB, and when it is full no setting can change. Core kept at most 256
approval records and never removed one, so once a data folder had recorded 256
approval requests, every later `prompt` call failed with `approval_failed`.
No command cleared it. Each approval also used up to three events of the
settings log, so frequent **Ask** calls used up the room needed to change a
permission. ADR-0015 found the same problem for operation logs and moved them
out of the settings log.

The planned fan-out tool would let several worker turns request approvals at
once, which makes both limits easier to reach.

## Decision

1. **Own journal.** New approval events are written to
   `<data-dir>/approvals-v1.jsonl`, never to the settings log. The events are
   `approval_requested`, `approval_decided`, and `approval_consumed`, with the
   same fields as before. Each line also holds `schema_version` 1, the
   settings store's `store_id`, a consecutive `sequence`, and a UTC `time`.
   A journal whose `store_id` is not the settings store's is refused. A new
   settings store starts its revisions at 0 again, so an old record bound to
   revision 5 must never match the new store's revision 5.
2. **Locking.** Only a holder of the settings store opens the journal, at the
   first approval call of that hold, and keeps it until the store is dropped.
   The lock order is settings store, then approval journal. The journal also
   takes its own exclusive writer lock.
3. **Rotation.** One file holds at most 2,048 events and 1 MiB, and one record
   at most 4 KiB. When a new request does not fit with the reserve in decision
   5, the active file is copied to
   `approvals-v1.<first sequence, 20 digits>.jsonl` through a temporary file
   and a rename that never replaces, and then emptied. At most four archives
   are kept, and the oldest is deleted. While an archive beyond the bound
   cannot be deleted, a request that needs a rotation fails and no archive is
   made, so at most five exist. A failure of the rename, of its directory
   sync, or of emptying the active file poisons the writer, because the
   archive may already be in place; a failed deletion of an old archive does
   not. Opening completes a rotation whose archive is in place, only after
   both copies pass replay and the archive's name is made durable, and removes
   a stale temporary file, as the model action journal does (ADR-0063); after
   a rename that made no archive, the active file is unchanged and the next
   request that needs room rotates again. Each open makes the active file's
   directory entry durable before its first write.
4. **Live window.** A record can be listed, decided, or consumed only while it
   is in the active file or the newest archive. A record in an older archive
   is unknown, so it fails closed: a desktop turn waiting on it stops waiting
   with the approval unavailable, and a CLI call records a new request.
5. **Reserve.** Only a request rotates the journal. A decision or consumption
   uses room that each request keeps free: two events for each pending,
   unexpired record in the window, and one for each approved, unconsumed,
   unexpired record. Each approved record in the newest archive used two of
   its events, so after a rotation the reserve is at most 1,024 + 130 events
   and about 580 KiB, and a request fits. A decision that still does not fit,
   for example after the clock moved back, is refused.
6. **Replay.** Opening reads the newest archive and the active file. The
   active file is checked strictly. In the newest archive, a decision or
   consumption whose request is in an older archive is ignored, because its
   request left the window when the archive rotated. An approved `file_write`
   decision must carry the writers-stopped acknowledgement; the new journal
   has no earlier record shape. Opening never reads older archives: no call
   reads them, so a damaged, foreign, or missing older archive is not
   detected, and it grants nothing.
7. **Limits.** The 256-record limit is removed. The 64 pending records limit
   stays and counts the window. A pending record that leaves the window can
   never be decided, so it no longer counts. Lifetimes, bindings, and the
   settings-revision check are unchanged.
8. **Earlier records.** Approval events already in `control-v1.jsonl` still
   replay with their earlier checks. They are history only: they are not
   listed and cannot be decided or consumed. A call still waiting on one asks
   again.
9. **Interface.** `ControlStore::approval_status` and `approval_statuses` now
   return a `Result`, because reading the journal can fail. A turn waiting on
   a decision ends the call with `approval_failed` and the error, and the CLI
   and desktop report it. **Allow host** (ADR-0110) writes its decision to the
   approval journal and then its host to the settings log, in the same hold of
   the settings store. If the host cannot be added, the approval stands as an
   ordinary one-time approval and no host is allowed; before, a full settings
   log refused the approval itself.

## Alternatives considered

- **Remove decided and expired records from the settings log's list.** The
  list would stay bounded, but each approval would still use up to three
  settings events, so **Ask** traffic would still use up the room for
  permission changes.
- **Rotate the settings log.** All settings depend on its replay and recovery
  rules, so this is a much larger change than approvals need.
- **Copy live records into the new active file at rotation.** The active file
  would then be the only live state, but the copy has to be written after the
  file is emptied. A crash in between would leave an incomplete file that
  needs its own recovery. The live window reuses the action journal's rotation
  and recovery, which tests already cover.
- **Manual export, as ADR-0015 chose for operation logs.** A full approval
  journal would stop every **Ask** call until the operator acted, which is the
  failure this record fixes.
- **Keep every archive.** The journal would grow without bound. Four archives
  match the model action journal, which also records every consumed approval
  identifier.
- **Validate every archive when opening.** It would detect a damaged older
  archive, but no call reads one, and it would add up to 3 MiB to every
  open. A waiting desktop turn opens the journal every 250 ms.
- **Count pending records in older archives against the limit of 64.** Those
  records can never be decided, so counting them would only refuse new
  requests until they expired.

## Consequences

- **Ask** calls keep working after any number of approvals, and approvals no
  longer use settings capacity.
- A record leaves the live window when the journal rotates for the second
  time after it was written. A live record lost this way fails closed.
- Approval history older than four archives, about 4 MiB of records, is
  deleted. The model action journal keeps each consumed approval identifier.
- A changed active file, a missing active file beside archives, or a journal
  from another settings store fails every approval call until the operator
  moves `approvals-v1.jsonl` and its archives aside. Nothing repairs it
  automatically.
- A build before 0.88.0 does not read the new journal. After a downgrade, an
  approval recorded by 0.88.0 is unknown and the call asks again.

## References

- [Workspace settings, approval records](../workspace-permissions.md#approval-records)
- [Agent instructions, approval records](../agent-instructions.md#approval-records)
- [ADR-0015: Archive operation logs without consuming settings capacity](0015-archive-operation-logs-without-consuming-settings-capacity.md)
- [ADR-0039: Gate future model tools with bound single-use approval records](0039-gate-future-model-tools-with-bound-single-use-approval-records.md)
- [ADR-0063: Deny, prompt, or allow each preference](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)
- [ADR-0110: Allow a web host from a fetch approval](0110-allow-a-web-host-from-a-fetch-approval-and-list-100-hosts.md)
