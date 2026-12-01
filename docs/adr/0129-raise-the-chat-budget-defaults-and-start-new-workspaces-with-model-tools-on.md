# 0129: Raise the chat budget defaults and start new workspaces with model tools on

- Status: Accepted
- Date: 2026-12-01
- Amends [ADR-0112](0112-group-tool-calls-in-a-closed-card-and-default-the-turn-timeout-to-300-seconds.md), [ADR-0119](0119-set-default-permissions-for-new-workspaces.md), and [ADR-0126](0126-cap-the-context-size-at-2-million-tokens.md)

## Context

The operator wants the built-in chat budgets sized for a long, tool-heavy turn
on a large-context hosted model, and a new workspace usable without first
enabling model tools and execution. The built-in context size of 0 made the
first send fail until the operator set one. A turn was limited to 256 tool
calls, with 128 by default.

## Decision

The `settings` window's **Chat defaults** and the composer start from these
built-in values when no preferences are saved:

- Context tokens: 1,100,000 (it was 0, "not set").
- Max output tokens: 256,000 (it was 1,024).
- Tool calls per turn: 1000 (it was 128). The most a turn may be given rises
  from 256 to 1000, because a default above the maximum would be refused.
- Tool-enabled turn timeout: 1800 seconds (it was 300). The maximum stays 3600.

The tool-call and timeout defaults are shared constants, so the trusted CLI's
`chat --max-tool-calls` and `--turn-timeout-seconds` change with them.
`--max-tool-calls` accepts 1 to 1000, and `--turn-timeout-seconds` still accepts
1 to 3600. The CLI's `--max-output-tokens` stays 1,024, and
`--context-tokens` stays required. A saved preferences file keeps its values.
A file saved without the tool-call or timeout field reads the new defaults, as
it read the earlier ones.

Two bounds that derive from the call maximum move with it, so a default turn
keeps working:

- The active history limit is 384 messages plus two for each call the maximum
  allows, 2,384 in all. The slack was 128, which left a turn at the old default
  (128 of 256 calls) 384 messages of history. With the default at the maximum a
  slack of 128 would leave 128, and a session would compact before almost every
  tool turn. At 384 a default turn leaves the same 384 as before.
- The compaction chunk limit per round is 24 (it was 16). A chunk holds at most
  128 messages, so a full history of 2,384 needs 19. With 16 a session whose
  turn used most of its 1000 calls could not be compacted, and so could not
  continue. A compile-time assertion ties the two.

`PermissionSet::new_workspace()` starts a newly registered workspace with
`model_tools` on, and `execute` and `web_fetch` at `allow`. `read`, `write`, and
each file-write tool limit stay at `allow`, and `host_services` and
`task_network` stay at `prompt`. The ADR-0119 set moves to
`PermissionSet::new_workspace_0119()`, which only replay uses. Replay accepts
the registration of this build, of ADR-0119, and of the conservative default.
Registering an already registered directory still returns its saved
preferences, and no existing workspace changes.

Compile-time assertions keep the built-in context size inside its maximum and
at least the built-in compaction threshold plus the output reserve and the
512-token template headroom, so the context size does not lower the trigger
(ADR-0123). With a 400,000-token threshold the requirement is 656,512.

## Alternatives considered

- Keep the tool-call maximum at 256 and cap the default there. That does not
  give the requested 1000 calls.
- Change only the desktop and leave the CLI's tool-call and timeout defaults.
  The two would differ for the same turn, and ADR-0112 already shares the
  timeout constant.
- Migrate existing workspaces and saved preferences. That would widen access
  on workspaces with recorded restrictions and replace values the operator
  chose.
- Start execution at `allow` but model tools off. A new workspace would still
  need a switch before the model sees any tool.

## Consequences

- In a newly registered workspace the model's read, list, and six file-write
  tools are offered at once, and its command tool is offered as soon as a
  toolchain profile is assigned to the workspace. A model command then runs
  in the trusted runner without a per-call approval. Assigning the profile is
  still the operator's consent, and the command stays inside the sandbox
  (AppContainer on Windows, Landlock and a socket filter on Linux). Commands
  that the operator wants to approve need `execute` set to **Ask**.
- `web_fetch` at `allow` still asks for every host that is not on the
  workspace's allowlist, and a new workspace's allowlist is empty, so every
  first fetch asks. **Allow host** adds one exact host. Every action after the
  first fetched web content stays marked `after_web_content`.
- The default context size and output reserve suit a model that holds a
  million tokens and may be asked for 256,000 output tokens. A local model
  loaded with a smaller window, or a hosted model with a smaller output limit,
  refuses or overflows the request. The operator sets both for that model. The
  built-in context is a number to adjust, not a measurement of the loaded model.
- A recorded assistant message holds at most 16 KiB, which a reply can exceed
  at 256,000 output tokens. [ADR-0131](0131-record-a-long-assistant-reply-as-consecutive-messages.md)
  records a longer reply, up to 2 MiB, as consecutive assistant messages, so the
  larger output reserve does not lose a reply, provided the journal has room for
  every part.
- The aggregate tool text of a turn stays at 256 KiB, so it, not the call count,
  ends a turn whose tools return much text. It allows about 2 KiB for each of
  128 calls and about 262 bytes for each of 1000. A turn of many small results
  can use the whole call budget; a turn that reads files ends on the text limit
  with a limit failure. That bound caps how much untrusted tool text one turn
  puts in the prompt and the journal, so this record does not raise it. Raising
  it is a separate decision.
- A turn of 1000 calls makes up to 1001 model requests. Its events are
  bounded by the session journal's 8 MiB and 10,000-event limits, and the turn
  ends with a limit failure when one is reached. The call maximum also raises
  the bounds derived from it: the history message count, the request count, and
  the token-total check. A compaction of a full history now sends up to 19
  summarizer requests and one combination request before the turn. No such turn
  ran against a real model.
- An earlier build refuses a journal that holds a registration with the new
  initial preference set. This build replays a journal that mixes all three.
- The CLI help and the documentation state the new ranges and defaults.

## References

[Workspace settings](../workspace-permissions.md),
[desktop interface](../desktop-interface.md), [development](../development.md),
[ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md),
[ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md),
[ADR-0123](0123-explain-a-compaction-trigger-that-the-context-size-holds-down.md).
