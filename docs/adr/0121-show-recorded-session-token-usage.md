# 0121: Show recorded session token usage

- Status: Accepted
- Date: 2026-11-29
- Extends [ADR-0087](0087-show-a-per-part-context-estimate-for-the-open-session.md)

## Decision

Store reported input and output counts on the terminal record of a version-3
session turn. A turn sums counts from each validated provider response,
including tool rounds and responses received before cancellation or failure.
When a turn ends without a terminal record, its pending counts are lost. Omit
a field when the provider reports no count for its direction.

Replay aggregates terminal records and saved compaction counts. The Context
tab displays the two recorded directions and their combined value at the
bottom. The combined value is available when both directions have counts. The
tab continues to display the next-request estimate above the usage values.

For Claude Code, read counts once from the successful process result. Include
cache reads and cache creation in the input count. The result covers the tool
rounds in that process. [Anthropic usage guidance](https://code.claude.com/docs/en/agent-sdk/cost-tracking#read-output-tokens-from-the-result-message)

## Alternatives considered

- Estimate historical usage from the transcript. The transcript lacks the full
  input of each request and the provider's tokenisation and accounting.
- Write a new event per provider response. Extra events would consume the
  journal's bounded capacity on tool-heavy turns. Terminal records already
  have reserved capacity and can hold the totals.

## Consequences

- The values cover recorded usage. Old turns and providers that omit counts
  can leave the totals incomplete. The app shows an unavailable count when
  a direction has no recorded value. Chat Completions streams contribute
  counts when the provider includes them. A Claude Code failure does not
  contribute usage.
- Terminal counts use canonical decimal strings. The native service also
  passes the totals as decimal strings so the webview preserves precision.
- The reader accepts older journals. An older reader rejects a version-3
  journal once a terminal record contains the new fields.
