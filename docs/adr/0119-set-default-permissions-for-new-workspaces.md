# 0119: Set default permissions for new workspaces

- Status: Accepted, amended by [ADR-0129](0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md), which changes the defaults of new workspaces
- Date: 2026-11-29
- Amends [ADR-0063](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md) and [ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)

## Decision

Start newly registered workspaces at `allow` for read, write, and each
file-write tool limit. Start execution, host services, task networking, and web
fetch at `prompt`. Model tools remain a separate switch that starts off. The
settings window calls `prompt` **Ask**. CLI values and journal spelling retain
`prompt`.

Replay accepts both the earlier initial preference set and the new initial
preference set. Registering an already registered directory returns its saved
preferences. The CLI and desktop use the same registration path.

## Alternatives considered

- Change only the labels and defaults shown in the desktop. That would show
  values that differ from the trusted settings and the CLI.
- Migrate existing workspaces. That could widen access on workspaces with
  recorded restrictions.

## Consequences

- After the operator enables model tools, model file writes in a newly
  registered workspace can run under the default settings without a per-call
  approval. **Ask** still requires approval for each model command or fetch.
- Trusted CLI runs still require an assigned toolchain profile. A trusted run
  must explicitly request task networking or Linux host services, which their
  `prompt` state permits.
- An earlier build rejects a journal that contains a registration with the
  new initial preference set. This build can replay a mixed journal.
