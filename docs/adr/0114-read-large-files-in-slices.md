# 0114: Read large files in slices

- Status: Accepted
- Date: 2026-11-29
- Implemented: version 0.79.0
- Amends: [ADR-0026](0026-offer-read-list-tools-through-a-workspace-preference.md)
  for the read tool's limits, and
  [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md)
  for the read approval digest

## Context

A model reported that two files, `SKILL.md` and `web-auth.md`, were over the read
limit and that it could not fully answer.

Facts established before the decision, on 2026-11-29:

- `workspace_read_file` took `path` and `max_bytes`. `max_bytes` was the
  largest *file* accepted, at most 15 KiB and 8 KiB by default, and a larger
  file was refused. The tool had no offset or range, so a file over 15 KiB could
  not be read at all.
- The core passed `min(max_bytes, max_result_bytes)` to the broker as the file
  bound, so the message limit also limited the file size, and a file between
  that and the cap was refused as `invalid_request`.
- A tool result is one source-labelled message of at most 16 KiB
  (`MAX_MESSAGE_BYTES`, the journal's bound for a message), 256 KiB across a
  turn. The result is JSON, so quotes, backslashes, newlines, and control
  characters are longer encoded than in the file. A file of 14,000 quotes is
  under 15 KiB and about 28,000 bytes encoded, and was refused as
  `output_too_large`. Raising the 15 KiB cap alone could not help.
- The broker already reads a regular file of up to 1 MiB
  ([file access](../file-access.md)) and returns its bytes and SHA-256.
- `web_fetch` already reads a long page in slices with `offset` and
  `max_bytes` and a `next offset`
  ([ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)).
  It moves an offset inside a character forward to the next boundary.

## Decision

1. **`workspace_read_file` takes an optional `offset`.** It is a byte position
   from 0 to 1 MiB. A larger value, a negative or non-integer value, and any
   other type are `invalid_arguments`, answered as a recoverable result
   ([ADR-0099](0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md)).
2. **`max_bytes` limits the slice, not the file.** It keeps its name, range
   (1 to 15 KiB), and default (8 KiB). The file bound is the broker's 1 MiB. A
   file over 1 MiB is still refused as a whole with `invalid_request`.
3. **The runtime returns the longest slice that fits.** The slice starts at
   `offset`, holds at most `max_bytes`, ends on a character boundary, and
   renders within the selected tool-message limit. The one exception to
   `max_bytes` is a first character wider than it: with `max_bytes` 1, a file
   that starts with a four-byte character returns that character whole, so a
   successful slice that holds text always advances. The encoded-message limit
   has no exception: a first character that cannot fit it is the recoverable
   `output_too_large`. It is found by binary search
   on the rendered size, which grows with the text, so text that encodes long
   comes back in shorter slices and is never refused for that. A slice that
   holds text holds at least one whole character, so following `next_offset`
   advances while text remains. A read that starts at the end of the file,
   which includes the first read of an empty file, holds no text, succeeds when
   its message fits, and carries no `next_offset`. When
   not even the first character fits the limit, the result is the recoverable
   `output_too_large`. When the selected result limit is too small for that
   error's standard label, which names the call, the result is its compact
   fixed form, `Tool error [source core_observed]: output_too_large`, so the
   turn continues; the same holds for every recoverable refusal. A turn accepts
   no result limit below 128 bytes, which that form always fits. Replay adds
   the recorded call ID to the compact label. The 16 KiB
   message bound, the 256 KiB turn bound, and the broker's bound are
   unchanged.
   Before any slice, chat checks the complete file for the configured server
   token. If a match is present, chat can return a fully redacted whole-file
   result when that result fits the selected limits. It refuses partial reads
   with `file_contains_protected_text`. This keeps a token that spans slice
   boundaries out of both the model request and the saved result.
4. **The result keeps its shape for a whole file.** A read from offset 0 that
   returns the whole file has `tool`, `path`, and `text`, as before. Any other
   read adds `offset`, `bytes`, `total_bytes`, `truncated`, `next_offset` while
   text remains, and `sha256`, the digest of the whole file's bytes.
5. **An offset is never moved.** An offset inside a multi-byte character is the
   recoverable `offset_not_boundary`, and one past the end of the file is
   `offset_out_of_range`. One equal to the file's size returns no text. The
   model gets offsets from `next_offset`, so a bad one is a mistake to report.
   This differs from `web_fetch`, which moves such an offset forward: a silent
   move skips bytes of a file the model may then edit, and the result of a
   skipped read looks complete.
6. **The broker and its audit are unchanged.** Each slice is one audited broker
   read of the whole file, so it needs the same `read` permission and, under
   `prompt`, its own approval. The runtime slices the bytes the broker returned
   after it checked that they are UTF-8.
7. **The read approval digest binds the offset.** The domain is
   `omgcode-file-read-v2`, and the digest covers the session, workspace, tool,
   path, limit, and offset. The approval summary adds `from byte N` and the
   review adds `Starting at byte`, both only when the offset is above 0. A
   request recorded before this change has the old digest and no longer
   matches, so it is stale and the next call records a new one.
8. **A change between slices is not detected by the runtime.** Each slice reads
   the file again. The `sha256` and `total_bytes` in every ranged result let a
   model see that the file changed. Concurrent writers are not detected for any
   read today; this decision does not add that.

## Alternatives considered

- **Raise `MAX_READ_BYTES` and the message bound.** The 16 KiB message bound is
  the journal's limit for a message and sets the prompt budget, so raising it
  affects every turn. It would also not fix a file whose encoding is larger than
  the bound. Rejected.
- **Line offsets and counts.** Models count lines more easily than bytes, but a
  byte bound is what limits a message, a slice could split a very long line, and
  the web tool already uses bytes. The model never counts: it passes
  `next_offset`. Rejected.
- **Keep refusing a result that does not fit.** This was the old behaviour and
  caused the failure for a file under 15 KiB. Rejected.
- **Move an offset to the nearest boundary, as `web_fetch` does.** Rejected for
  the reason in decision 5.
- **Read only the needed range in the broker.** A ranged broker read would
  change an audited, security-critical interface to save at most 1 MiB of I/O per
  call. Rejected for now; it can be added if reads of large files prove slow.
- **A separate tool for slices.** Two tools for one file read would split the
  permission, the digest, and the journal's tool name. Rejected.
- **Include the digest only on request.** A model that does not ask cannot detect
  a change. The 64 characters appear only in a ranged result. Rejected.

## Consequences

- A model can read any UTF-8 file up to 1 MiB, and a file under 15 KiB no longer
  fails because of JSON escaping. A read of a larger file than `max_bytes` now
  returns the first slice with `truncated`, where it was refused, so a model that
  ignores `truncated` can treat part of a file as the whole. The result says so
  in a named field and the tool description says to continue.
- Each call reads the file whole, up to 1 MiB, to return at most 15 KiB. The
  cost is bounded and was not measured.
- A file over 1 MiB is still refused with the unspecific `invalid_request`,
  which a later change can name.
- A model that reads a large file in slices spends more calls and more of the
  turn's tool budget.
- The advertised tool definitions grow by 293 bytes, from 10,576 to 10,869, in
  every request that offers tools. That is inside the app's 11 KiB allowance
  (11,264 bytes), which a unit test keeps above the measured size.
- Not observed: a real model reading `SKILL.md` or any file in slices. The
  behaviour is covered by tests with a scripted model and the real broker.

## References

- [Development](../development.md) and [session storage](../session-storage.md),
  read limits
- [Agent instructions](../agent-instructions.md), the read approval
- [ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md),
  [ADR-0099](0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md)
