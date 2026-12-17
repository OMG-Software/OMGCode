# 0166: Name the failed lockdown check

- Status: Accepted
- Date: 2026-12-17
- Amends: [ADR-0109](0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md)
  (decisions 5 and 9: a lockdown failure kept no text from the process)

## Context

Claude Code 2.1.345 loads a built-in plugin, `cc-plugin-verbs` ("Spinner
verbs"), that 2.1.325 did not. OMGCode's turn settings did not switch it
off, so the init report listed a plugin and every turn failed with
`claude_code_lockdown`. The failure said only that the process "started
with a tool, MCP server, plugin, skill, slash command, or API-key source
OMGCode did not choose, or named another tool". The check had found the
exact cause, a plugin and its name, but the launch code discarded it. The
first failure was seen in a new worktree session, so it looked like a
worktree fault. Finding the cause took a manual run of `claude` with the
turn's arguments.

ADR-0109 keeps no text from the process because its output is untrusted.
A failure's message is shown to the operator in the desktop and on the
CLI's standard error. The session journal keeps only the failure code, and
no failure text is sent to a model.

## Decision

1. `ClaudeCodeFailure::Lockdown` carries the rule that failed, one of a
   closed set: an unexpected tool, a missing tool, a repeated tool, the MCP
   server count, name, or status, a plugin, a skill, a slash command, the
   API-key source, or a tool call the model made to a tool that was not
   offered. The failure code stays `claude_code_lockdown`.
2. It may also carry one name from the init report: the first offending
   tool, server, plugin, skill, or command, the server status, the API-key
   source, or the server count. The name is kept only when it is 1 to 64
   bytes of ASCII letters, digits, `-`, `_`, `.`, `@`, and `:`. Anything
   else is dropped, and the rule is still named.
3. A tool name the model chose, in a tool block or an MCP call, is never
   kept. That failure names only its rule.
4. The message appends `Failed check: <rule>` and, when kept, `: <name>`
   to the fixed description, for example `Failed check: a plugin is loaded:
   cc-plugin-verbs`. The journal is unchanged.

## Alternatives considered

- **Name only the rule.** It keeps no process text at all, and the rule
  alone would have pointed at plugins. The name saves the next step, and
  the character set leaves no room for markup, control characters, or a
  sentence.
- **Keep the name bounded but unfiltered.** Init report names are bounded
  at 256 bytes, but could hold any text. The identifiers Claude Code
  reports fit the narrow set.
- **Switch off every built-in plugin that `claude plugin list --json`
  reports.** That would avoid most such failures, but costs another process
  start, trusts that list, and does not explain the failures it does not
  avoid. It is not decided here.

## Consequences

- A lockdown failure says which check failed, and usually what it found.
- The message can hold up to 64 bytes from Claude Code's init report. It
  is shown to the operator only, and is neither journaled nor sent to a
  model.
- `ProviderError` grows by the inline 64-byte name buffer and stays `Copy`.
- Unit tests cover the name filter, the message, and the rule and name of
  every violation; the fake `claude` test checks the message of an
  offered built-in tool.

## References

- [ADR-0109](0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md)
