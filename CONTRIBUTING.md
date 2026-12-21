# Contributing to OMGCode

OMGCode is an early prototype. [AGENTS.md](AGENTS.md) is the contributor
guidance for people and agents alike, and the
[documentation index](docs/README.md) names the guide that owns each rule.
Read the [coding rules](docs/coding-rules.md) before changing code or tests.

## Security minimum

All work meets or exceeds the App Defense Alliance's CASA 2.1.1, on OWASP
ASVS 4.0.3, and the project's own stricter
[security rules](docs/security-coding-rules.md).
[CASA requirements](docs/casa-requirements.md) holds the requirement list,
the evidence, the gaps, and the rules in full (ADR-0171). In short:

1. The minimum applies to every contributor and every kind of change:
   features, fixes, refactors, dependency bumps, build, CI, and packaging
   changes, and documentation.
2. Whoever raises the pull request answers for it, including an agent
   preparing one for its human. Check the change against the CASA guide
   before opening it, and name in the pull request each requirement it
   touches and how it still holds, or why it touches none. Review is a second
   line of defence; a pull request without this is sent back.
3. No erosion. Do not lower a requirement's status, remove or weaken its
   named evidence, widen a "Not applicable" reason or an accepted exception
   or make one untrue, add a switch, build feature, or environment variable
   that turns a control off or loosens it, or loosen a project security rule. If the work needs one of
   these, ask the owner before raising the pull request.
4. A CASA failure blocks the change, whatever its severity. A newly found gap
   goes into the guide's gap list and is fixed before further feature work.

## Pull requests

- Work on a feature or bug branch; `main` accepts pull requests only. Agents
  use the `dev/` branch prefix.
- Fill in the [pull request template](.github/pull_request_template.md),
  including **CASA requirements this touches** and the author's check.
- Update `CHANGELOG.md` and the owning guides in the same change, and record
  lasting decisions in the [ADR register](docs/adr/index.md).
- [Repository checks](docs/repository-checks.md) describes the review and
  analysis that run on each pull request.
