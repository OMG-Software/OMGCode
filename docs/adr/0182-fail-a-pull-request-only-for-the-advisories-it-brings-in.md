# 0182: Fail a pull request only for the advisories it brings in

- Status: Accepted; amends
  [ADR-0172](0172-check-the-lockfiles-for-known-vulnerabilities-with-osv-scanner.md)
- Date: 2026-12-22

## Context

The dependency audit failed every pull request while an advisory without a
reviewed exception was open, whether or not the pull request caused it. An
advisory can be published at any time against an unchanged lockfile.

That becomes a deadlock once the owner requires the check on `main`. For an
advisory OMGCode is exposed to, with no usable fix, the owner's exception
merges first and the `osv-scanner.toml` entry follows in a second pull request
(ADR-0179). The first one would fail the audit, so neither could merge, and
nor could any other pull request.

## Decision

The owner decided on 2026-12-22 that the audit does not fail a pull request
for a condition that already exists.

- On a pull request, `.github/scripts/check-new-advisories.py` scans both
  lockfiles of the merge commit, then those of its first parent, the base
  branch, with the same scanner and the same `osv-scanner.toml`. An advisory
  that only the pull request has fails the job. One that the base branch also
  has is a warning.
- An advisory is known by its lockfile, package, and ID. The version is left
  out, so an update to a version that is still affected is not new.
- Every other run stays as it was. The daily scan of `main` and the Testing
  build's scan before it publishes fail on any advisory without an exception.
- A scan that ends with an error, or whose result cannot be read, fails.
- The two-step rule for an exposed advisory stays. Its first pull request now
  passes the audit.

## Alternatives considered

- **Let the exception and the scanner entry merge together.** It ends that
  deadlock, but every other pull request would still wait for the decision.
- **Stop requiring the check for one merge.** `main` is unprotected meanwhile,
  and someone must remember to require it again.
- **Compare the lockfiles' text and skip the scan when they are unchanged.** A
  pull request that changes one dependency would still fail for another.
- **Relax the scans of `main` too.** Builds would then be published with an
  open, unreviewed advisory.

## Consequences

- An unreviewed advisory no longer stops work on pull requests. The daily scan
  keeps failing and no Testing build is published until it is fixed or given a
  reviewed exception, so someone must watch those runs.
- A passing pull request no longer shows that its lockfiles are free of
  unreviewed advisories. The evidence for DASA-1.5.1 is a run on `main`.
- A pull request that adds a second copy of a package, affected by an advisory
  the base branch already has for that package, gets only the warning.
- An exception that expires fails the daily scan, and not pull requests.
- A stacked pull request is compared with the branch it targets.
- A pull request runs its own copy of the script, as it does of the workflow,
  so the reviewer reads a change to either.

## References

- [Repository checks](../repository-checks.md#dependency-audit)
- [Security baseline](../security/baseline.md), DASA-1.5.1
- [OSV-Scanner output and return codes](https://google.github.io/osv-scanner/output/)
