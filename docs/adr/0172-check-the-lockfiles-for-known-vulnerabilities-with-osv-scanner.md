# 0172: Check the lockfiles for known vulnerabilities with OSV-Scanner

- Status: Accepted; amended by
  [ADR-0175](0175-move-the-linux-secret-service-store-to-zbus-6.md), which
  ends the `zvariant`, `zbus_names`, and `zvariant_derive` exceptions, and by
  [ADR-0182](0182-fail-a-pull-request-only-for-the-advisories-it-brings-in.md),
  which fails a pull request only for the advisories it brings in
- Date: 2026-12-21

## Context

CASA requirement 6.1.1 asks that only components without known exploitable
vulnerabilities are used. The first CASA assessment recorded gap G-1
([ADR-0171](0171-adopt-casa-as-the-security-minimum.md)): `Cargo.lock` and
`crates/omgcode-desktop/ui/package-lock.json` were locked, install scripts were
off, and actions were pinned, but nothing compared the locked versions with a
vulnerability database, and Dependabot alerts and security updates were off.

Running `cargo deny check advisories` locally on 2026-12-21 found published
vulnerabilities in the locked `url` 2.5.8 (RUSTSEC-2026-0592), `cookie` 0.18.2
(RUSTSEC-2026-0594), and `serde_json` 1.0.154 (RUSTSEC-2026-0649, -0650, and
-0659), and the unsound `glib` 0.18.5 (RUSTSEC-2024-0429). `npm audit` found
nothing in the frontend's tree. The gap was real, not only a missing
check.

A check needs a way to accept an advisory that cannot be fixed yet, such as
one in a crate that Tauri's GTK3 stack pins, without switching the check off
or hiding later advisories.

## Decision

- `.github/workflows/dependency-audit.yml` runs OSV-Scanner on both lockfiles
  for every pull request, whatever its base, daily on `main`, on manual
  dispatch, and from `testing-build.yml`, whose `publish` job needs a pass
  from the same run attempt, so a re-run of only a failed publish job cannot
  reuse an earlier pass. Any
  advisory the scanner reports that is not a listed exception fails the job.
  OSV aggregates the RustSec and GitHub advisory databases, so one tool covers
  both ecosystems.
- The job has only `contents: read`, uses no secret, and checks out without
  persisted credentials. It downloads a pinned OSV-Scanner release binary and
  runs it only after its SHA-256 matches the digest in the workflow, which
  was checked against the release's `osv-scanner_SHA256SUMS` and the asset
  digest GitHub reports. Checkout is pinned to a full commit. The scanner reads
  the lockfiles only, with call analysis off, so no build script, procedural
  macro, or package script runs. Version and digest are updated together.
- Reviewed exceptions live in the root `osv-scanner.toml`. Each names one
  advisory ID, never a package, so a new advisory for the same package still
  fails. Each has a reason that says why OMGCode is not exposed or what limits
  it and what ends the exception, and an `effectiveUntil` date at most six
  months after the review. From that date the advisory fails again and is
  reviewed afresh. An exception is allowed only when no fixed version can be
  used and the advisory is not exploitable in OMGCode: a notice that reports
  no vulnerability, or a vulnerability whose affected code OMGCode does not
  reach. Otherwise the dependency is updated. An advisory OMGCode is exposed
  to, with no usable fix, falls short of DASA-1.5.1. The owner first accepts it
  as an exception in the baseline, in a pull request of its own. After that
  merges, a second one records the row as FAIL and adds the entry, which names
  the exception (ADR-0179). A change to the file touches DASA-1.5.1, which
  replaced CASA 6.1.1, and names it in its pull request.
- A pull request runs its own copy of the workflow and of `osv-scanner.toml`,
  so its result is not independent evidence for a pull request that changes
  either file. When either differs from the base branch, the job writes the
  diff to its summary and a warning annotation on the file; the same pull
  request could remove that step, so it is a convenience and not a control.
  The reviewer checks the pull request's changes to both files directly, and
  review decides the exception under ADR-0171. The independent runs are the
  daily `main` scan and the Testing build's push runs on `main`, which use
  only merged files; a manual Testing build on another branch uses that
  branch's files and cannot publish.
- The scanner also reports RustSec's informational notices, such as an
  unmaintained crate. These are not vulnerabilities, but they fail the job
  like one and need the same reviewed exception. That is stricter than 6.1.1
  asks, and keeps a crate that will receive no fixes in front of a reviewer.
- This change updates `url` to 2.5.9, `cookie` to 0.18.4, and `serde_json`
  to 1.0.157 (with `form_urlencoded` 1.2.3), and lists six exceptions: the
  unsound `glib` 0.18 advisory, which Tauri's GTK3 stack pins and whose API
  no crate in the tree names; unmaintained notices for `proc-macro-error`
  (GTK3 build-time macro), `zvariant`, `zbus_names`, and `zvariant_derive`
  (zbus 5, which the Linux Secret Service store and `secret-service` 5.2 use);
  and `chrono`, which `Cargo.lock` lists but no target builds. ADR-0175
  moved the store to zbus 6 and `secret-service` 6 and removed the three
  zbus 5 exceptions (RUSTSEC-2026-0370, -0371, and -0372). Version 0.110.1
  moved to Tauri 2.13, `gtk` 0.19, and `glib` 0.22 and removed the last
  three (RUSTSEC-2024-0429, RUSTSEC-2024-0370, and RUSTSEC-2026-0543), whose
  crates left `Cargo.lock`; none remains.
- Dependabot **security** updates are the chosen update service, for
  `cargo`, `npm`, and `github-actions`. `.github/dependabot.yml` sets
  `open-pull-requests-limit: 0` for each, which turns version updates off and
  leaves security updates on. Turning on Dependabot alerts and security
  updates in the repository settings is an owner duty in
  [the security baseline](../security/baseline.md); on 2026-12-21 both
  were off. A Dependabot pull request is a proposal: a person takes it over,
  adds the changelog entry and the Security baseline section, and answers for
  it before it merges.

## Alternatives considered

- **`cargo deny check advisories` and `npm audit`.** cargo-deny understands
  RustSec's notice kinds and yanked crates, but its ignore entries have a
  reason and no expiry, and `npm audit` has no ignore list at all, so an
  exception would need a wrapper script or another package. Two tools would
  also need two exception processes. cargo-deny remains a good local
  cross-check, and its licence and source checks could be adopted later.
- **`cargo audit` and `npm audit`.** The same exception problems, and
  `cargo audit` would be built from source in each run or fetched as another
  unpinned binary.
- **The OSV-Scanner GitHub Action or reusable workflow.** The reusable
  workflow uploads SARIF and needs `security-events: write`; the action runs a
  container image by tag, which pinning the action's commit does not fix. A
  checksummed release binary gives an immutable tool with a read-only token.
- **Fail only on vulnerabilities and drop informational notices with a
  filter script.** Less churn, but it adds custom parsing that could drop a
  real advisory by mistake, and hides unmaintained crates from review.
- **Scan with the base branch's `osv-scanner.toml`.** It adds no trust under
  `pull_request`, because the same pull request can also change the workflow
  that loads it. Under `pull_request_target` the base workflow would run
  instead, but then a pull request that adds a needed exception, for an
  advisory already on `main`, could never pass. That event also gives a
  write token and repository secrets to a job that checks out pull request
  content, which the repository's rules avoid. Requiring code-owner review
  for these files was also rejected: the owner's account opens most pull
  requests and cannot approve its own. A separate report-only
  `pull_request_target` job that fetched only the two lockfiles from the
  pull request and scanned them with the base exceptions would give a signal
  the pull request cannot change. It is left for later, because it cannot
  run until it is on `main` and needs its own review of that event's risks.
- **Renovate.** It is a third-party app that would need an organization
  installation with write access to open pull requests, and its version
  updates would add a steady stream of bot pull requests that each still need
  a person to complete. Dependabot is built into GitHub and its security-only
  mode opens a pull request only when an advisory exists.
- **Dependabot version updates.** Rejected for the same churn, and because
  every update still needs a person to review the new release.
- **No update service.** The audit already fails on a new advisory, but a
  ready pull request shortens the fix, and alerts show advisories between
  runs.

## Consequences

- A newly published advisory fails the next daily scan of `main`, the next
  Testing build, so no later build is published while it is open, and each open
  pull request's next run. A pull request's earlier green result is not
  re-run when an advisory is published. The gate checks advisories known
  when the scan runs: one published during a Testing build, after its scan
  and before its publish job, does not stop that build. Under ADR-0171's
  rule 4 it is fixed, or given a reviewed exception, before other work.
- A retry after a failed publish needs a fresh pass too. The release swap
  deletes the old release before publishing and keeps no copy, so if the
  publish call fails and the next scan fails, no `latest` release exists until
  a scan passes. No bypass is provided: one would let packages with an open,
  unreviewed advisory be published.
- The `main` ruleset required no status check on 2026-12-21, so until the
  owner makes this check required, a failing audit blocks a merge only through
  review, like every other check. The publish gate does not depend on review.
  Requiring the check is an owner duty in the baseline.
- Each exception lapses after at most six months, so the job fails when one
  expires, unless the dependency has moved or the exception is reviewed
  again. The first six were to expire on 2027-06-21; all ended before then,
  the last three in version 0.110.1.
- Scanning sends package names and versions from the lockfiles to
  `api.osv.dev`. They are public in this repository already.
- The job checks lockfiles, not built programs. A dependency vendored or
  downloaded outside the lockfiles, such as a toolchain or a system library
  the Linux packages link against, is not covered.
- No local run of OSV-Scanner was possible here; its results come from the
  pull request's workflow runs. Moving `omgcode-platform` to zbus 6 and
  `secret-service` 6 ended three exceptions (ADR-0175).

## References

- [Security baseline](../security/baseline.md), DASA-1.5.1 (CASA 6.1.1 before
  ADR-0179)
- [Repository checks](../repository-checks.md#dependency-audit)
- [OSV-Scanner configuration](https://google.github.io/osv-scanner/configuration/)
- [Dependabot options](https://docs.github.com/en/code-security/dependabot/working-with-dependabot/dependabot-options-reference)
- [ADR-0171](0171-adopt-casa-as-the-security-minimum.md)
