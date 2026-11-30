# 0123: Explain a compaction trigger that the context size holds down

- Status: Accepted
- Date: 2026-11-30

## Context

The compaction trigger is the smaller of the operator's threshold and the safe
input budget, which is the context size less the output reserve and 512 tokens
of template headroom ([context management](../context-management.md)). The
context contract says the interface must show a lower effective trigger with its
reason. The Context tab showed the trigger and the capacity and gave no reason.

An operator who had saved a context size of 256,000 tokens, an output reserve of
10,240, and a compaction threshold of 400,000 saw a trigger of 245,248 and a
refused request, "local model request exceeds the configured context budget".
Both were correct under the contract, and neither said why. The threshold could
never be reached because the context size left only 245,248 tokens for input.
The refusal came during a tool turn: preflight compacts at the trigger, and tool
results then join the history before the next model request, with nothing
compacting between. A turn that starts just under a trigger set by the context
size has no room left to grow.

The operator asked for the capacity to be higher and the trigger to match the
threshold they had set.

## Decision

1. **The trigger stays `min(threshold, safe input)`.** The contract is
   unchanged, and nothing raises the saved context size on the operator's
   behalf. The context size is a bound the operator declares: the application
   does not read the context length a server loaded the model with (ADR-0064
   records that the OpenAI-compatible API cannot even set it for Ollama). What
   a server does with a prompt larger than its window is the server's choice,
   and the declared size is what stops the application from sending one.
   Raising it silently would hide a misconfiguration and move that risk to the
   operator unseen.
2. **Core names the arithmetic once.** `ContextBudget` gains
   `limited_by_context` and `required_context_tokens` (the threshold plus the
   output reserve plus the headroom), and the headroom is a named constant,
   `TEMPLATE_HEADROOM_TOKENS`, which the provider's own request check already
   used as a bare 512. Every surface reports the same numbers.
3. **The Context tab explains the trigger.** `session_context_breakdown` also
   returns `compact_threshold` and `context_needed_for_threshold`, the latter
   set only when a saved context size is what keeps the trigger below the
   threshold. The tab shows a **Compaction threshold** row and, when that value
   is set, a note that states the trigger, the threshold, and the context size
   that would let the threshold apply. The webview computes none of these
   numbers.
4. **A refusal names the limit.** When a provider refuses a request for
   outgrowing the context size, the `provider` error keeps its code and message
   and gains a note: the input limit, the context size, the output reserve, the
   headroom, and, when the context size is below what the threshold needs, the
   size it needs. The note holds only saved budgets, never turn content.
5. **The settings window's help text** for the chat defaults says that the
   context size must leave room for the composer's threshold.

## Alternatives considered

- **Raise the context size to fit the threshold automatically.** Rejected for
  the reason in decision 1.
- **Refuse to save a threshold above the safe input budget.** Rejected. Two
  windows own the two values, so a save of one could be refused for a value in
  the other window, and files saved before this record would block unrelated
  saves.
- **Lower the trigger further to leave room for a turn to grow.** Rejected. It
  contradicts the request that the trigger match the threshold. The room a turn
  needs is a context size matter: a larger context size leaves it.
- **Compact in the middle of a tool turn.** Not built. It is the right remedy
  for a turn that outgrows its context and needs its own record. The contract
  already lists it as not implemented.
- **Read the loaded context length from LM Studio's own API.** Not built. It is
  provider specific, and no real server was available to check it.

## Consequences

- An operator with a 256,000-token context size and a 400,000-token threshold
  still compacts at 245,248 until they raise **Context tokens** under **Chat
  defaults** to at least 410,752. The tab now says so, with the numbers.
- The estimate counts one UTF-8 byte as one token, so it runs higher than a
  model's own count for ordinary text. A declared context size is in those
  units. How far above a model's real window the operator can safely declare it
  depends on their text and was not measured.
- A turn can still outgrow its context after preflight. It is refused with the
  explanatory note, and mid-turn compaction remains to be built.
- No real model server was used. The tests cover the arithmetic, the wire
  fields, the tab, and the note's text.

## References

- [Context management](../context-management.md)
- [ADR-0087](0087-show-a-per-part-context-estimate-for-the-open-session.md)
- [ADR-0091](0091-compact-automatically-at-400k-by-default-in-the-desktop.md)
