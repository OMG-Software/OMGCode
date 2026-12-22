# 0178: Send no registry credential over plain HTTP, and allow plain HTTP only to a literal loopback address

- Status: Accepted
- Date: 2026-12-21
- Amends: [ADR-0034](0034-gate-package-networking-behind-enforceable-destination-control.md)
  (`http` for a loopback test fixture, which allowed `localhost`) and
  [ADR-0056](0056-send-registry-credentials-to-one-declared-origin.md)
  (a credential bound to any declared origin, `http` included)

## Context

CASA requirement 4.1.1 (ASVS 9.1.2) asks for TLS on every connection.
[ADR-0171](0171-adopt-casa-as-the-security-minimum.md) recorded gap G-5 in
[the CASA requirements guide](../security/baseline.md): `parse_origin` in
`crates/omgcode-core/src/control/package.rs` accepted a plain `http` registry
origin for `localhost`, `127.0.0.1`, or `::1`. The code called this a loopback
test fixture, but any operator profile could declare it. `packages fetch`
(`crates/omgcode-core/src/packages.rs`) then sent a credential bound under
[ADR-0056](0056-send-registry-credentials-to-one-declared-origin.md) to that
origin in plain HTTP.

Two facts made this a gap rather than a variant of exception E-1:

- `localhost` is a name, not an address. The system resolver decides where it
  goes, through `/etc/hosts`, NSS, or the Windows hosts file, and OMGCode does
  not check the result. A changed resolver can send the request elsewhere.
- E-1 covers only `lm_studio` and `ollama_local` model connections to a
  literal loopback address. The owner did not extend it to packages, and this
  change must not widen it.

The existing tests depend on plain HTTP. The core package tests and the CLI
package workflows start a loopback HTTP server on `127.0.0.1` to check what a
fetch sends, including the `Authorization` header of a bound credential. There
is no loopback TLS fixture whose certificate the package client trusts.

Recorded journals may already hold an `http://localhost` origin or a binding on
an `http` origin. Replay and append preflight share one validation function,
so tightening replay would stop an existing settings store from opening.

## Decision

Close G-5 with both of the gap's proposed fixes (option (c) of the review):

1. **No credential over plain HTTP.** `package-credential-set` refuses an
   origin whose scheme is not `https`, before any native write or journal
   record: "a registry credential needs an https origin; it is never sent over
   http". `load_package_credential`, the only reader of a bound secret,
   refuses a binding on an `http` origin with the new
   `PackageCredentialUseError::PlainHttp` before it asks the native store, so
   `packages fetch` refuses the fetch before its start record and sends
   nothing. `packages fetch` makes the same check first, through
   `check_package_credential_transport`, before the generic `http` refusal
   and before it opens the native store, so neither a locked store nor that
   refusal hides it. The error names the credential identifier, never the
   secret, and says to remove it with `package-credential-remove`.
2. **Plain HTTP only to a literal loopback address.** A new origin may use
   `http` only for the literal addresses `127.0.0.1` and `[::1]`. A name,
   `localhost` included, another loopback address such as `127.0.0.2`, and an
   IPv4-mapped address are refused. The URL parser serializes every spelling
   of the two addresses (`127.1`, `[0:0:0:0:0:0:0:1]`) to that exact text.
   `packages fetch` refuses an `http` origin whose host is not one of them
   before it resolves a name or sends a byte. `https` origins are unchanged.
3. **Earlier records stay readable and removable, never usable.** Replay
   still accepts an `http` origin recorded for `localhost` and a binding on an
   `http` origin, so a settings store from an earlier version opens. Such an
   origin cannot be declared again, its credential cannot be rebound or read,
   and a fetch under it is refused. `package-credential-remove` and
   `package-profile-remove` still accept it, so the operator can clear it.
4. **A test-only opt-in for the plain-HTTP fixture.** In `cfg(test)` builds
   of `omgcode-core` only, `allow_plain_http_credentials_on_this_thread`
   returns a guard that lets the calling test thread bind and read a credential
   on a literal loopback `http` origin until it drops. It is off by default, so
   every test that does not opt in, including the refusal tests, sees the
   shipped rule. The function does not exist outside `cfg(test)`, and the
   shipped `plain_http_credentials_allowed` is a `const fn` that returns
   `false`. This follows the test-only loopback policy of the web fetch client
   ([ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)).
   The CLI integration tests run the shipped binary, which has no opt-in: they
   now bind credentials to `https` origins and check the refusal for `http`.

E-1 is unchanged. Plain HTTP without a credential to a literal loopback
registry stays allowed; it carries no secret, and the confined run cannot reach
the network either way.

## Alternatives considered

- **(a) Refuse credentials over `http` only.** This removes the secret from
  plain HTTP, but keeps `localhost`, a name OMGCode does not resolve itself.
  Rejected as looser than needed: no test or documented use needs the name.
- **(b) Literal loopback addresses only.** This removes name resolution but
  still sends a credential in plain HTTP to a port another local process may
  hold, which is the E-1 risk without the owner's acceptance. Rejected: it
  would widen E-1 in effect.
- **(d) Plain HTTP only in test builds.** `cfg(test)` does not reach the CLI
  integration tests, which run the shipped binary, and a Cargo feature that
  the CLI's dev-dependencies enable would be unified into any build that also
  compiles tests, so a shipped binary could carry it. It also refuses plain
  HTTP without a credential, which carries no secret. Rejected. The narrower
  test-only opt-in in point 4 covers only credentials and only the core unit
  tests.
- **A loopback TLS fixture with a test trust root.** This would test the
  credential header over TLS end to end. It needs a certificate the package
  client trusts, through a test-only root injection. The loopback TLS fixture
  of [ADR-0176](0176-start-every-http-client-from-one-builder-with-a-tls-1-2-floor.md)
  could carry it. Left for later; the core header tests keep using the
  opt-in.
- **Refuse earlier records on replay.** This would stop an existing settings
  store from opening because of a package profile, blocking every command.
  Rejected; the fetch-time and load-time refusals give the same protection.
- **Ask the owner to extend E-1 to packages.** The owner declined to extend
  it, and a registry credential can be a long-lived publishing token.

## Consequences

- No shipped build binds, reads, or sends a registry credential over plain
  HTTP, and no plain-HTTP fetch depends on name resolution. G-5 is closed.
  [ADR-0176](0176-start-every-http-client-from-one-builder-with-a-tls-1-2-floor.md)
  closed G-2 (a TLS 1.2 floor on every client), so 4.1.1 has no open gap and
  is Met. Exception E-1 stays recorded and unchanged.
- An operator with an earlier `http://localhost` profile or a binding on an
  `http` origin gets a refusal on the next fetch that names the fix: declare
  `http://127.0.0.1` or `https`, and remove the binding.
- The CLI tests no longer check the `Authorization` header on the wire; the
  core package tests do, through the opt-in, against the real native
  credential store. No test sends a credential over TLS.
- The opt-in is a test-only branch in security code. It is thread-scoped and
  off by default, and each test that uses it says why.

## References

- [CASA requirements guide](../security/baseline.md), row 4.1.1 and E-1
- [Execution contract: package-network profiles and registry credentials](../execution.md)
- [ADR-0034](0034-gate-package-networking-behind-enforceable-destination-control.md),
  [ADR-0056](0056-send-registry-credentials-to-one-declared-origin.md),
  [ADR-0098](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md),
  [ADR-0171](0171-adopt-casa-as-the-security-minimum.md)
- Tests: `plain_http_to_a_name_or_another_address_is_refused` and
  `an_earlier_localhost_http_origin_replays_but_cannot_be_declared` in
  `crates/omgcode-core/src/control/package/tests.rs`;
  `a_credential_is_never_bound_to_a_plain_http_origin`,
  `an_earlier_plain_http_binding_is_never_read_and_can_be_removed`, and
  `a_literal_loopback_http_binding_is_not_read_without_the_test_opt_in` in
  `crates/omgcode-core/src/control/package/credential/tests.rs`;
  `a_credential_on_a_plain_http_origin_is_refused_before_any_request`,
  `a_credential_cannot_be_bound_to_a_plain_http_origin`,
  `an_earlier_localhost_http_origin_is_refused_before_any_request`, and
  `an_earlier_bound_localhost_http_origin_names_its_credential_before_any_request`
  in `crates/omgcode-core/src/packages/tests.rs`;
  `a_plain_http_origin_takes_no_credential_and_localhost_http_is_refused` in
  `crates/omgcode-cli/tests/package_credential_workflow.rs`
