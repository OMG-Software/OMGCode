# 0171: Adopt CASA as the security minimum and make the pull request author answer for it

- Status: Superseded by [ADR-0179](0179-use-dasa-and-local-controls-as-the-security-baseline.md)
- Date: 2026-12-21

## Context

OMGCode's security rules are detailed but grew one boundary at a time. They
had no external baseline to measure against, and nothing required a change
that was not labelled as security work to show that it kept the existing
controls. A refactor, a dependency bump, a CI edit, or a documentation change
can each weaken a control without anyone looking for it.

The owner chose the App Defense Alliance's Cloud Application Security
Assessment (CASA), version 2.1.1, whose test guide maps its 48 requirements
to OWASP ASVS 4.0.3, as the minimum every change must meet. CASA is written
for cloud web applications. OMGCode is a local CLI and desktop prototype, so
many of its requirements do not apply as written.

## Decision

- [CASA requirements](../security/baseline.md) owns the minimum: each CASA
  requirement summarised in this project's words with its ASVS reference, a
  status (Met, By design, Not applicable, Owner, or Gap), the code or test
  that shows it, a gap list, a list of owner duties, and a map from code areas
  to requirements.
- Every change, by any agent or contributor and of any kind, meets or
  exceeds CASA and the project's own stricter rules.
- Whoever raises a pull request answers for it, including an agent preparing
  one for its human. The author checks the change against the guide before
  opening it, and the pull request names the requirements it touches and how
  each still holds, or why it touches none. Review is a second line of
  defence. A pull request that names no requirements is sent back.
- No change may lower a status, remove or weaken named evidence, widen a
  "Not applicable" reason or an accepted exception or make one untrue, add
  a switch, feature, or variable that turns a control off or loosens it, or
  loosen a project rule that goes beyond CASA. Work that cannot avoid one of these stops for the
  owner's decision before a pull request is raised.
- A CASA failure blocks the change, whatever its severity. A newly found gap
  is recorded in the guide's gap list and fixed before further feature work.
- `AGENTS.md`, `CONTRIBUTING.md`, the repository-checks guide, and the pull
  request template state these rules briefly and link to the guide, which
  holds them in full.

The first assessment records three gaps: no dependency vulnerability check
(6.1.1), no minimum TLS version in code (4.1.1), and no test that certificate
verification stays on (4.1.2). Review of this change found two more: package
registry origins may use plain HTTP to `localhost` with a bound credential
(4.1.1, G-5), and the review host client's same-origin redirects conflict
with the wording of a stricter project rule (G-6), which needs the owner's
decision.

A fourth finding, plain HTTP on loopback model connections (4.1.1), was
recorded as gap G-3. The owner accepted it as exception E-1: loopback traffic
never leaves the host, and the supported local model servers serve plain HTTP
by default. The remaining risk is a local process that takes the port first.
The exception covers literal loopback addresses only; plain HTTP anywhere
else is a gap. The guide gains an **Accepted exceptions** section, and only
the owner, through an ADR, can add or widen an exception.

## Alternatives considered

- **Full ASVS 4.0.3 Level 2.** Broader, but most of its several hundred
  requirements are about web servers OMGCode does not have, and the owner
  asked for CASA. The project's own rules already go further where OMGCode's
  real boundaries are.
- **Keep the existing security rules alone.** They have no external
  baseline, and nothing makes a non-security change answer for them.
- **Rely on review to catch erosion.** CodeRabbit, CodeQL, and Sonar are
  useful, but a reviewer sees only the diff. The author knows what the change
  is for and is best placed to check it first.
- **Require HTTPS for loopback model connections (G-3).** Rejected by the
  owner: it would stop the supported local servers, which serve plain HTTP,
  without protecting traffic on a network.
- **Mark requirements that do not fit a local application as Met.** That
  would hide gaps. Each one is Not applicable with a reason that says what
  would make it apply, so a later feature that adds the surface is caught.
- **Copy the specification's text.** It is CC BY-SA 4.0; the guide credits
  it and summarises instead, so the project's documentation does not take on
  the share-alike terms.

## Consequences

- Every pull request gains a **CASA requirements** section and an author
  checkbox, and reviewers send back one that leaves it empty.
- The recorded gaps block further feature work until they are fixed.
- Requirement 4.1.1 stays a gap while any of its gaps (G-2, G-5) is open.
  E-1 does not raise it, and a loopback credential remains readable by a
  local process that holds the port.
- The guide's evidence names tests and functions, so a change that renames
  or moves them must update the guide in the same change.
- The statuses are this project's own assessment. No assessor has reviewed
  OMGCode, and the guide does not claim release readiness.
- A newer CASA version needs a change that records its differences before it
  is adopted.

## References

- [CASA requirements](../security/baseline.md)
- [Security coding rules](../security-coding-rules.md)
- [Repository checks](../repository-checks.md)
- [App Defense Alliance CASA Specification](https://github.com/appdefensealliance/ASA-WG/blob/main/CASA/CASA%20Specification.md),
  version 2.1.1, CC BY-SA 4.0
- [OWASP ASVS](https://github.com/OWASP/ASVS)
