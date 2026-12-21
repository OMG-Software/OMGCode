# 0176: Start every HTTP client from one builder with a TLS 1.2 floor

- Status: Accepted
- Date: 2026-12-21
- Closes: CASA gaps G-2 and G-4 recorded under
  [ADR-0171](0171-adopt-casa-as-the-security-minimum.md); keeps exception
  E-1 (loopback HTTP) as it is

## Context

CASA 4.1.1 (ASVS 9.1.2) requires TLS 1.2 or later for every connection, and
CASA 4.1.2 (ASVS 9.2.1) requires trusted certificates. The first assessment
under ADR-0171 recorded two gaps against them:

- **G-2.** Eight places in `omgcode-core` built a `reqwest` client with
  `Client::builder`: the chat client (`provider.rs`), the model list
  (`provider/models.rs`), ChatGPT sign-in (`provider/chatgpt.rs`), the GitHub
  device flow (`provider/github_device.rs`), the web fetch
  (`web_fetch/client.rs`), the update check (`update_check.rs`), package
  fetches (`packages.rs`), and review hosts (`review_host/client.rs`). Three
  of them (web fetch, update check, review host) set
  `tls_version_min(TLS_1_2)`. The other five did not, so their floor was
  whatever SChannel or OpenSSL allowed on the machine.
- **G-4.** Certificate verification rested on the library default and code
  review. No test would fail if a client accepted an untrusted certificate.

reqwest 0.13.5 uses `native-tls` 0.2.18 here. Its source shows how the floor
is applied: on Linux, `supported_protocols` calls OpenSSL's
`SSL_CTX_set_min_proto_version`; on Windows, `convert_protocols` limits
SChannel to TLS 1.2 and 1.3 and passes them as the enabled protocols, and as
`grbitDisabledProtocols` through `SCH_CREDENTIALS` on Windows 10 build 17763
and later. With no minimum set, native-tls passes no minimum to OpenSSL and
none to SChannel, so the system policy alone decides.

## Decision

1. **One builder.** A new crate-private module,
   `omgcode_core::http_client`, has the only function permitted to call
   `reqwest::Client::builder`. `http_client::builder()` returns a builder
   with `tls_version_min(TLS_1_2)` and the backend's certificate and host
   name verification against the system trust store. All eight clients
   start from it and add their own proxy, redirect, retry, timeout, and
   resolver settings. The model list, device flow, and package fetch
   clients move into named functions (`list_client`, `device_client`,
   `fetch_client`) so tests can build them.
2. **A lint, not a convention.** A workspace `clippy.toml` lists
   `disallowed-methods`: `reqwest::get`, `Client::new`, `Client::builder`,
   `ClientBuilder::new`, both names of each method that sets the minimum or
   maximum TLS version, both names of each method that turns off
   certificate or host name verification, and both names of the method that
   installs a preconfigured TLS backend. The workspace manifest sets
   `clippy::disallowed_methods` to `deny` (the lint warns by default), and
   CI runs Clippy on every crate, so a new client that does not start from
   the builder, or that loosens TLS, fails the check. The builder carries the one
   `#[expect(clippy::disallowed_methods)]`.
3. **A test for each client.** A test fixture,
   `test_support::untrusted_tls`, serves one TLS connection on `127.0.0.1`
   with a self-signed RSA certificate for `IP:127.0.0.1` and
   `DNS:localhost` that no trust store holds. `rcgen` makes the certificate
   and its key once per test process, in memory, so no private key is
   committed. The fixture records the bytes the client sends and the server
   side of the handshake.
   `assert_refuses_untrusted_certificate` runs a module's own client
   constructor, sends one GET, and asserts that the client failed to
   connect, that the server saw the handshake fail, and that the
   ClientHello's `supported_versions` lists TLS 1.2 or later only. Each of
   the eight modules has a test that applies it to its production
   configuration, and the review host test covers every host kind.
4. **Proof that the tests can fail.** A control test trusts the fixture's
   certificate and gets its reply, so the refusals come from trust alone, not
   from a broken fixture or a host name mismatch. A builder test asserts
   that the builder's settings carry the TLS 1.2 minimum and no `danger`
   setting. A parser test asserts that the version check fails for a
   ClientHello that offers TLS 1.1.

## Alternatives considered

- **Set `tls_version_min` in each of the eight builders.** Rejected: it
  fixes today's clients but a ninth client could leave it out, which is how
  five of the eight came to lack it.
- **A source-scanning test instead of Clippy.** Rejected: Clippy resolves the
  method, so it is not fooled by an alias or an import, and it already runs
  in CI with warnings denied.
- **A test against a TLS 1.1-only server.** Not adopted as the evidence for
  the floor. OpenSSL 3 and later on the CI and development systems refuses
  TLS 1.0 and 1.1 at its default security level whatever the client's
  minimum, and native-tls offers no way to lower it; Windows Server 2025
  turns TLS 1.0 and 1.1 off by default. Such a test passes with or without
  the floor. It was checked locally: under an `OPENSSL_CONF` that sets
  `MinProtocol = TLSv1` and `SECLEVEL=0`, the OpenSSL command-line client
  negotiated TLS 1.1, yet a reqwest client with the floor removed still
  offered only TLS 1.2 and 1.3. The builder test and the lint hold the floor
  on every system; the per-client ClientHello check is a second line that
  catches an offer below TLS 1.2 wherever the system would allow one.
- **Commit the fixture certificate and key.** Rejected after it was first
  adopted. SonarQube Cloud's rule for disclosed private keys failed the
  quality gate on the committed key. The key protected nothing, but marking
  the finding safe or excluding the file from the rule would leave a
  private key in the repository that every later secret scan has to be
  told to ignore. Generating it costs a test-only dependency instead.
- **Generate the key with `ring` or the existing `rsa` crate.** Rejected:
  `ring` cannot generate an RSA key, and the Windows `native-tls` import
  accepts only an RSA key (it imports into an RSA-full CryptoAPI provider).
  The `rsa` crate can generate one, but writing the certificate would still
  need `rcgen`, through a signer written for this project.
- **Switch to rustls.** Out of scope. It would change the trust store and
  certificate handling on both platforms and needs its own decision.

## Consequences

- Every HTTPS request from core negotiates TLS 1.2 or later even where the
  system policy would allow less. The system policy can still raise the
  floor.
- CASA 4.1.2 becomes Met. CASA 4.1.1 stays a gap only for G-5: a package
  registry origin on `localhost`, `127.0.0.1`, or `::1` may be plain HTTP
  and carry a bound credential, and the floor does not apply to a request
  without TLS. This decision does not fix G-5.
- A plain-HTTP loopback model connection uses no TLS either; that is the
  owner's accepted exception E-1 (ADR-0171), which this decision leaves
  unchanged.
- `native-tls` becomes a dev-dependency of `omgcode-core`. It is already in
  the tree through reqwest at the same version and enables no feature.
- `rcgen` 0.14 becomes a dev-dependency of `omgcode-core`, with only its
  `aws_lc_rs` and `pem` features, because `aws-lc-rs` is the backend that
  can generate an RSA key. It is maintained by the rustls project and
  licensed MIT or Apache-2.0. It brings `aws-lc-rs` and `aws-lc-sys`
  (ISC, Apache-2.0, MIT, and BSD-3-Clause terms), whose build script
  compiles AWS-LC's C code with the system C compiler, using prebuilt
  assembler objects on Windows. None of it is linked into a shipped
  program; it lengthens the first test build.
- On Windows, `native_tls::Identity::from_pkcs8` imports the fixture key
  into a CryptoAPI key container that outlives the test process. The fixture
  imports once per process and shares that acceptor across its servers, so
  one container, `native-tls-0`, stays on a developer's Windows account.
  native-tls numbers its container names from zero in each process, so the
  next run imports into the same container rather than adding one. CI
  runners are discarded.
- The per-client tests ran on Fedora 45 with OpenSSL 4.0.4. The SChannel
  path runs only in Windows CI.

## References

- [CASA requirements](../casa-requirements.md), 4.1.1 and 4.1.2
- [OWASP ASVS 4.0.3](https://github.com/OWASP/ASVS/tree/v4.0.3), 9.1.2 and 9.2.1
- [RFC 8446, section 4.2.1](https://www.rfc-editor.org/rfc/rfc8446#section-4.2.1),
  `supported_versions`
- [RFC 8701](https://www.rfc-editor.org/rfc/rfc8701), GREASE
- [Clippy `disallowed_methods`](https://rust-lang.github.io/rust-clippy/master/index.html#disallowed_methods)
- reqwest 0.13.5 `src/async_impl/client.rs`; native-tls 0.2.18
  `src/imp/openssl.rs` and `src/imp/schannel.rs`; schannel 0.1.30
  `src/schannel_cred.rs`
