# 0126: Cap the context size at 2,000,000 tokens

- Status: Accepted
- Date: 2026-11-30

## Context

The **Context tokens** chat default is the context size the operator declares
for the model, in the units of the conservative estimate (one UTF-8 byte is one
token). The trigger for compaction is the smaller of the compaction threshold
and the safe input budget, which is that size less the output reserve and 512
tokens of template headroom (ADR-0123).

The composer's compaction slider runs from 128,000 to 1,000,000 tokens. The
context size had no ceiling: Rust checked only that a saved value was positive,
and the settings window knew no maximum for it. An operator who wants the
largest threshold needs a context size of at least 1,000,000 plus the output
reserve plus 512, and with no stated ceiling had no way to know what the
application supports.

The operator asked for a ceiling of about 2,000,000 tokens, because a 1,000,000
token threshold needs a window well above that.

## Decision

1. **The ceiling is 2,000,000 tokens**, twice the slider's largest threshold.
   A 1,000,000-token threshold, an output reserve, and the headroom fit with
   about 999,000 tokens to spare. A compile-time assertion keeps the ceiling
   above the largest threshold plus the headroom.
2. **It is checked where the value is saved and where it is read.** The
   `settings` window's save refuses a value outside 1 to 2,000,000 as
   `invalid_request`, naming the range. The preferences file check, which runs
   on load too, refuses a context size over 2,000,000. Zero stays valid in the
   file because the built-in preferences hold it for "not saved".
3. **The window learns the ceiling from Rust.** `chat_defaults` in the
   `settings` overview reports `context_tokens_max`, as it reports the other
   bounds, and the field's `max` and its message use it. The window computes
   nothing.
4. **Nothing else changes.** The prompt assembly limit of 4 MiB, the summary
   chunk size, and the compaction slider's range stay as they were. The
   estimate counts a byte as a token, so a trigger of at most 1,000,000 keeps an
   assembled prompt near 1 MB, inside 4 MiB, before compaction runs.

## Alternatives considered

- **No ceiling.** What existed. It gives no figure to plan a threshold around
  and lets a typing error such as an extra digit reach a provider.
- **Clamp a saved larger value silently.** Rejected. It changes a budget the
  operator declared without telling them.
- **Raise the compaction slider instead.** Not asked for, and the 4 MiB prompt
  limit already bounds what a trigger can assemble.
- **A ceiling per provider.** Not built. The application does not read a
  model's context length (ADR-0123), so it has no per-provider figure to use.

## Consequences

- A preferences file saved before this record that holds a context size over
  2,000,000 fails the file check on load. The `settings` window then shows the
  built-in values with its "could not be read" notice, which has a context size
  of 0, until the operator saves again. A connection refuses a context size of
  0 (the provider configuration check), so a send fails until a size is saved.
  The notice says saving replaces the file. This follows from the file check, the
  provider check and the notice text. The sequence was not run in the desktop.
- No real model was used with a context size near 2,000,000. The tests cover
  the bound, the file check, the reported field, and the window's refusal.
- A declared size above a model's real window is still the operator's risk
  (ADR-0123).

## References

- [Context management and caching](../context-management.md)
- [Desktop interface](../desktop-interface.md)
- [ADR-0080](0080-move-chat-budgets-to-settings-and-add-workspace-instructions.md)
- [ADR-0091](0091-compact-automatically-at-400k-by-default-in-the-desktop.md)
- [ADR-0099](0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md)
- [ADR-0123](0123-explain-a-compaction-trigger-that-the-context-size-holds-down.md)
