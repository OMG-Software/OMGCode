# Contributing to OMGCode

OMGCode is an early prototype. [AGENTS.md](AGENTS.md) is the contributor
guidance for people and agents alike, and the
[documentation index](docs/README.md) names the guide that owns each rule.
Read the [coding rules](docs/coding-rules.md) before changing code or tests.

## Security baseline

Every change is checked against the
[security baseline](docs/security/baseline.md): the App Defense Alliance's
DASA 2.2.0 and this project's own `LOCAL-*` controls (ADR-0179). The project's
[security rules](docs/security-coding-rules.md) apply as well. In short:

1. The [gate](AGENTS.md#security-baseline-gate) applies to every contributor
   and every kind of change: features, fixes, refactors, dependency bumps,
   build, CI, and packaging changes, and documentation.
2. Whoever raises the pull request answers for it, including an agent
   preparing one for its human. Put the gate's report in the pull request. One
   without it is sent back.
3. A change is blocked if a PASS becomes FAIL or UNKNOWN, if a FAIL gets
   worse, or if new functionality does not meet an applicable requirement.
4. Do not remove or weaken named evidence, or add a way to turn a control off.
   Only the owner can approve an exception, so ask before raising the pull
   request.

## Pull requests

- Work on a feature or bug branch; `main` accepts pull requests only. Agents
  use the `dev/` branch prefix.
- Fill in the [pull request template](.github/pull_request_template.md),
  including **Security baseline** and the author's check.
- Update `CHANGELOG.md` and the owning guides in the same change, and record
  lasting decisions in the [ADR register](docs/adr/index.md).
- [Repository checks](docs/repository-checks.md) describes the review and
  analysis that run on each pull request.
