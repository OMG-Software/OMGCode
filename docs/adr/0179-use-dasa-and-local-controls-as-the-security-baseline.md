# 0179: Use DASA and LOCAL controls as the security baseline

- Status: Accepted
- Date: 2026-12-22
- Supersedes: [ADR-0171](0171-adopt-casa-as-the-security-minimum.md)

## Context

ADR-0171 made the App Defense Alliance's CASA 2.1.1 the security minimum.
CASA is written for web applications, APIs, and their backends. OMGCode is a
desktop application and a command-line program. The project owns no server, so
16 of the 48 CASA rows were not applicable, and most of the others rested on
client-side code, which never satisfies a server-side requirement.

The same organization publishes DASA, the Desktop Application Security
Assessment. It covers what CASA does not ask of OMGCode: binary hardening,
code signing, update signatures, library loading, IPC, and data at rest.

On 2026-12-22 the owner was offered DASA with the project's own controls, or
both standards in full, and chose the first.

## Decision

1. [The security baseline](../security/baseline.md) holds the 41 requirements
   of DASA 2.2.0, pinned to tag `v2.2.0` of the ASA-WG repository, and 23
   `LOCAL-*` controls. It replaces `docs/casa-requirements.md`.
2. The LOCAL controls are the project's own. They cover the Tauri webview,
   and each client-side control that a CASA row protected and DASA does not
   name. The baseline maps all 48 CASA rows to their new place.
3. The statuses are PASS, FAIL, UNKNOWN, and N/A. Source code alone is not
   evidence of runtime, binary, deployment, or signing behaviour.
4. The gate in `AGENTS.md` applies to every change. A change is blocked when a
   PASS becomes FAIL or UNKNOWN, a FAIL gets worse, or new functionality does
   not meet an applicable requirement. Only the owner approves an exception,
   with a reason, an owner, and an expiry date.
5. CASA returns for any component that is a web application, API, backend, or
   listener that other machines can reach.
6. CI checks the baseline's form, refuses a row that stops being PASS or
   becomes N/A without an accepted exception that is already on the base
   branch, scans the history for secrets, and inspects release builds
   ([repository checks](../repository-checks.md#security-baseline)).
   The binary check reports a gap that the baseline records and fails on any
   other missing property.

ADR-0171 also required each gap to be fixed before further feature work. That
rule ends here. The new baseline starts with 12 failures, and some need a
signing certificate or an owner's decision, so the rule would stop all other
work. The gate's rule that a failure may not get worse replaces it.

## Alternatives considered

- **Both standards in full.** All 89 rows would exist, but many CASA rows
  would only say that OMGCode has no server.
- **Keep CASA alone.** It gives no reason to sign a release or to look at a
  DLL search path.
- **DASA alone.** OAuth, redirect, SSRF, and webview controls would lose
  their named evidence, and a change could weaken them unnoticed.
- **Fail CI on every known failure.** Every pull request would fail until the
  project has a signing certificate, and people would learn to ignore it.

## Consequences

- The baseline shows failures that the CASA guide could not: unsigned
  releases, no signature on updates, and a DLL search-path weakness.
- Code comments and older records keep their CASA numbers. The CASA map
  explains them.
- Nothing is enforced at merge until the owner requires the checks on `main`.
- Each pull request builds release binaries on two systems, which adds
  runner time.
- The checks prove form and binary flags. They do not prove that a status is
  right; the author and the reviewer do that against the Test Guide.
- Exception E-1 carries over. The owner set its expiry date to 2051-12-22, 25
  years after this record.

## References

- [DASA and CASA, tag v2.2.0](https://github.com/appdefensealliance/ASA-WG/tree/v2.2.0)
- [ADR-0172](0172-check-the-lockfiles-for-known-vulnerabilities-with-osv-scanner.md),
  [ADR-0176](0176-start-every-http-client-from-one-builder-with-a-tls-1-2-floor.md),
  [ADR-0177](0177-follow-no-review-host-redirect.md), and
  [ADR-0178](0178-send-no-registry-credential-over-plain-http.md), which closed
  the CASA gaps
