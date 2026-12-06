# 0147: Give a bound gh profile a GitHub review host's token

- Status: Accepted
- Date: 2026-12-05

## Context

The operator asked that, when a session works with GitHub, OMGCode use their
authenticated account: the built-in tools first, then `gh`, then Git. `gh`
and Git are signed in outside the sandbox but not inside it. ADR-0138 added
`gh` as a generated toolchain profile with no token, and model runs never had
a network, so every `gh` command that calls GitHub failed. ADR-0143 records
review hosts with one token each in protected OS storage. The operator chose
to reuse a `github` review host's token for `gh` inside the sandbox rather
than store a second one.

The security rules kept every credential out of task environments. `gh` has
features that make a token in its environment more than a header: it sends
`GH_TOKEN` to `github.com`, `*.ghe.com`, and `github.localhost`, and
`GH_ENTERPRISE_TOKEN` to any other host a command names; extensions, `!`
aliases, the pager, the editor, and the browser start other programs; and its
configuration folder can redirect requests. A model command under `allow`
runs without the operator seeing it.

## Decision

1. **A binding names a workspace, one of its profiles, and a `github` host.**
   Two control events: `gh_token_bound` records or replaces the binding of one
   workspace and profile, and `gh_token_unbound` ends it. A binding needs a
   registered workspace, a profile assigned to it, and a host of kind
   `github`. It ends without an event of its own when its workspace is
   unregistered, its profile is unassigned or removed, or its host is removed:
   every replayed event is followed by a prune. Each event advances the
   settings revision, so pending command approvals go stale. The trusted CLI
   has `workspace gh-token-bind`, `gh-token-unbind`, and `gh-token-list`; the
   `settings` window has a **GitHub token** select beside each assigned profile,
   which needs a native confirmation to bind and none to unbind. Each binding
   keeps room for its `gh_token_unbound` event in the settings journal, so a
   full journal can still end it.
2. **github.com only.** A GitHub Enterprise host is refused, because
   `GH_ENTERPRISE_TOKEN` goes to whatever host a command names and cannot be
   pinned. Every argument containing `://`, `ghe.com`, or `github.localhost`,
   in any case, and `--hostname` are refused, and so is a host-qualified
   repository unless its host is `github.com`. A repository operand, the
   value of `--repo`, `-R`, `--source`, `--template`, or `--branch-repo` or
   an operand of `repo`, `label clone`, or `issue transfer` that is not the
   value of a long flag known to take text, such as `--description`, is
   checked by
   `gh`'s own grammar, where any first of three segments is the host
   (`intranet/owner/repo` too); any other argument is refused when it looks
   like `example.com/owner/repo`, unless it starts with `.` or is the value
   of such a text flag in those commands. The value of
   `--body-file`, `--notes-file`, `--input`, or `-F`, which `gh` reads as a
   local file or field, is not a host: it skips that check and the `ghe.com`
   and `github.localhost` name checks, but a URL is refused in it. Every other
   argument, a `.` path included, still gets the name checks.
   `gh` already sends `GH_TOKEN` to its own hosts only; these rules keep it on
   `github.com`. The runner sets `GH_HOST=github.com`.
3. **Only the profile's own `gh`, only from a model command.** The program must
   be `gh` by its bare name (`gh.exe` too on Windows), found on the profile's
   `PATH`. Any other program of the profile runs as before, without a token
   or a network. The trusted CLI `run` passes no token.
4. **Allowed commands.** The first argument must be `pr`, `issue`, `repo`,
   `api`, `run`, `workflow`, `release`, `search`, `label`, or `status`, and
   every one but `api` and `status` must name its subcommand next, so a flag
   placed before it cannot hide it from these rules; `repo
   clone` and `pr checkout`, and the flags `--clone`, `--remote`, and
   `--checkout`, and `-c` in `repo create` and `issue develop`, which start
   Git, are refused, and so are `--web`
   and a short-flag group that contains `w`, which open a browser; `--jq`
   and a short-flag group that contains `q`, because `gh` runs a jq filter
   with the process environment and so could print the token in a form the
   redaction does not match; and `--editor`, and in `issue create`, `issue
   comment`, `pr create`, and `pr comment` a short-flag group that contains
   `e`, which start a text editor that would inherit the token. Everything
   else, including `auth`, `alias`, `extension`, `config`, `codespace`,
   `browse`, `gist`, and `copilot`, is refused. The turn checks this before
   any approval and answers `gh_arguments_refused`; the runner checks it again.
5. **An empty, read-only configuration folder.** `GH_CONFIG_DIR` is the folder
   that holds the resolved `gh`. The runner requires it to lie in a read-only
   profile root, outside the workspace and every granted folder the run may
   write, and to hold no `config.yml`, `hosts.yml`, or `state.yml`, so no run
   can place an alias, extension setting, or Unix-socket redirect there. On
   Windows the workspace's container must not be able to change the resolved
   `gh` or any folder above it, by any write, add, delete, attribute, or
   security right. The entries for its own SID, all (and all restricted)
   application packages, and `internetClient` are read in stored order, as
   Windows reads them; `Everyone` and `Users` cannot pass a container's
   package check; and an entry of another type, such as a conditional
   allow, counts as a change. So a `gh` beneath the container's own profile
   folder is refused. It
   also refuses a profile whose `PATH` holds `git`, which would let `gh`
   choose a host from a repository's remotes.
6. **The environment.** After the profile's variables the runner adds
   `GH_TOKEN`, `GH_HOST`, `GH_CONFIG_DIR`, `GH_PROMPT_DISABLED`,
   `GH_NO_UPDATE_NOTIFIER`, `GH_NO_EXTENSION_UPDATE_NOTIFIER`,
   `GH_SPINNER_DISABLED`, `GH_TELEMETRY=false`, `DO_NOT_TRACK`, `GH_PAGER=cat`,
   and `NO_COLOR`, and leaves out every profile variable named `GH_*`,
   `GITHUB_*`, `*_PROXY`, `PAGER`, `BROWSER`, `EDITOR`, `VISUAL`, `DEBUG`,
   `DO_NOT_TRACK`, `NO_COLOR`, `SSL_CERT_FILE`, or `SSL_CERT_DIR`.
7. **Network and approval.** A bound `gh` selects network access. The
   workspace's `task_network` preference must permit it, or the call is
   answered `github_network_disabled` before any approval. The call's
   effective state is the most restrictive of the model command state and
   `task_network`, so it runs without an approval only when both are `allow`;
   the runner refuses such a run, and its watcher withdraws it, once either
   leaves `allow`.
   The command digest appends the host's name and identifier, and only for a
   bound `gh`, so every other digest is unchanged. The turn passes the
   identifier it read under the lock that admitted the call to the runner,
   which refuses the run unless the live binding names that identifier, so a
   host replaced under the same name between admission and the run lends no
   token. The approval review shows **Network** on
   and a **GitHub token** field that names the host, never the token.
8. **The token.** The runner reads it under its settings lock through
   `load_review_host`, the review host's checked load, and only a `github`
   host's token converts to text for `GH_TOKEN`. A token that cannot be read
   refuses the run; there is no fallback to no token.
9. **Output and records.** Every occurrence of the token's bytes in the
   retained output is replaced with `[redacted GitHub token]`, and, when the
   output was truncated, any prefix of the token that ends it, whatever its
   length. The run journal records the host's name as `github_host` and its
   identifier as `github_host_id`, never the token, and the run's watcher
   withdraws the run when the workspace no longer binds its profile to that
   host identifier, so a host removed and added again under the same name
   does not keep the run. A rebind waits for the runs it withdraws.
10. **The security rules name this as the one exception** to keeping
    credentials out of task environments.

## Alternatives considered

- **Use the operator's own `gh` sign-in.** It needs no setup, but core would
  read a credential it did not store, from `gh`'s files or the OS keyring, and
  that sign-in usually has full `repo` scope. Rejected.
- **A separate token for `gh`.** A second store and a second set of steps for
  the same host. The operator chose to reuse the review host's token.
- **GitHub Enterprise through `GH_ENTERPRISE_TOKEN`.** It goes to any host a
  command names, so a model could send it anywhere `--repo` reaches. Rejected
  until `gh` can pin it.
- **No argument rules, relying on the approval.** Under `allow` for both
  preferences nothing is shown before the run. The rules keep the token on
  `github.com` and stop `gh` starting other programs in either case.
- **A per-run configuration folder in the container's home.** Every run of the
  workspace shares that container and can write there, so another run could
  place a configuration file between creation and start. The folder that
  holds `gh` is read-only to every run.
- **A built-in GitHub model tool.** It would keep the token out of any
  process, but it is a new network tool with its own shapes and rules. It
  needs its own decision.

## Consequences

- With a binding and `task_network`, a model can read pull requests, issues,
  Actions runs, and releases on `github.com` with `gh`, as far as the token
  allows. The review host token the steps recommend reads pull requests and
  contents only, so a write such as `gh pr comment` fails at GitHub unless the
  operator gives the token more.
- The token is in the run's environment block and in the runner's memory for
  the run's life. A process `gh` started could read it. The argument rules
  refuse every command and flag known to ask for the browser, the editor, or
  Git. `gh` can also look for Git on its own, for example to find the
  current branch, and that is stopped only by the runner's refusal of a
  profile whose `PATH` holds `git`: nothing else is on the run's `PATH` but
  the profile's entries.
- A file argument such as `--body-file`, `--input`, or `-F @path` uploads
  any file the run can read, which includes granted folders with `execute`
  and the workspace's package cache; the argument rules do not limit the
  path. The sandbox keeps the token itself out of reach: Linux Landlock grants no `/proc`,
  so `/proc/self/environ` is refused directly and through a link, which a
  confinement test checks, and on Windows no file exposes a process's
  environment.
- Redaction matches the token's exact bytes. An encoded form, such as base64
  or a jq `explode`, is not replaced; with jq filters refused, no allowed
  command is known to print one.
- A profile whose `gh` sits beside other tools in a writable folder, or whose
  `PATH` holds Git, cannot be bound usefully: the runner refuses it.
- No `gh` run with a token was made against GitHub, and no confined
  acceptance run was made with `gh` on either platform. The rules are tested
  with fixtures, the binding against the real control journal, the approval
  review through real turns with a scripted model, and the CLI through the
  real process.

## References

- [Execution contract](../execution.md#github-token-for-gh)
- [Pull request reviews](../reviews.md)
- [Security coding rules](../security-coding-rules.md)
- ADR-0032, ADR-0063, ADR-0107, ADR-0138, ADR-0143
