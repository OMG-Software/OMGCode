# 0175: Move the Linux Secret Service store to zbus 6 on its default runtime

- Status: Accepted
- Date: 2026-12-21
- Amends: [ADR-0042](0042-store-provider-credentials-in-protected-os-storage.md)
  (the Linux store's crate versions and the runtime its blocking calls use)
  and [ADR-0172](0172-check-the-lockfiles-for-known-vulnerabilities-with-osv-scanner.md)
  (three of its six reviewed exceptions end)

## Context

The Linux credential store (ADR-0042) used `secret-service` 5.2 and a direct,
exactly pinned zbus 5.19.0, both with zbus's `tokio` feature. zbus 6 merged
`zvariant`, `zbus_names`, and `zvariant_derive` into the `zbus` crate, and
RustSec marked the standalone crates unmaintained (RUSTSEC-2026-0370, -0371,
and -0372). The dependency audit fails on those notices, so ADR-0172 listed
them as reviewed exceptions until the store moved to zbus 6 and
`secret-service` 6.

zbus 6 has no blocking API. `secret-service` 6.0.0 keeps its blocking API,
which runs each call with `zruntime::block_on`. zbus 6 chooses a
connection's runtime when it is built: Tokio when its `tokio` feature is on
and a Tokio runtime is current on that thread, otherwise zruntime when its
`default-rt` feature is on. A build with only `tokio`, called from a thread
with no Tokio runtime, fails with `Error::Unsupported`. The credential store
is synchronous and is called from threads with no runtime, as ADR-0042
requires. With the `tokio` feature, `zbus::block_on` would instead run every
caller on one static Tokio runtime, which the zbus documentation warns can
stop returning when a waiting thread holds it up.

`secret-service` 6.0.0's blocking `create_item` and `Item::delete` still run
a returned prompt and wait for it without a bound, and `set_secret`,
`set_attributes`, and `get_default_collection` still make plain calls that
return no prompt, so the store's direct prompt-refusing calls are still
needed and its three-step create is unchanged.

## Decision

1. `omgcode-platform` uses `secret-service` 6.0.0 with the features
   `rt-default` and `crypto-rust`, and zbus pinned to exactly 6.8.0, the
   version `secret-service` resolves, with only `default-rt`. The `tokio`
   feature is off for both.
2. The direct calls (`Get Collections`, the plain `OpenSession`, `CreateItem`,
   `Session.Close`, `Item.Delete`, and the `Prompt.Dismiss` send) run through
   `zbus::block_on` on zbus's default runtime, zruntime, the runtime the
   crate's blocking API uses. zruntime runs on the calling thread and keeps
   that thread's connections working between calls; work left while no
   thread is inside `block_on` runs on a helper thread of its own.
3. Nothing else changes: the item attributes and label, the pending marker,
   the encrypted DH session for every secret, the read of `Collections`
   before `OpenSession` (ADR-0161), the lock checks before any call that
   could prompt, the dismissal of every returned prompt, the error
   categories, and the absence of any plaintext fallback.
4. The test-only zbus features are `p2p` and `service`, because zbus 6 gates
   served interfaces behind `service`. The mock Secret Service runs both
   connections of its socket pair on the test thread's zruntime; the Tokio
   test dependency is removed.
5. `osv-scanner.toml` drops RUSTSEC-2026-0370, RUSTSEC-2026-0371, and
   RUSTSEC-2026-0372. Three reviewed exceptions remain.

## Alternatives considered

- **Keep `rt-tokio`.** Each synchronous call would need a current Tokio
  runtime, either one per call or one shared and kept alive by the store.
  Neither is needed: zbus and `secret-service` bring zruntime with any
  connection, and the crate's blocking API already uses it.
- **Use `secret-service`'s async API inside the store's own Tokio
  runtime.** It duplicates the blocking wrappers the crate ships and adds a
  runtime the store must own and shut down.
- **Keep zbus 5 and renew the exceptions.** The crates will receive no
  fixes, and the audit would keep three exceptions for no exposure that a
  version change cannot end.

## Consequences

- `Cargo.lock` loses `zvariant`, `zvariant_derive`, `zvariant_utils`,
  `zbus_names`, `async-broadcast`, `async-recursion`, `enumflags2`,
  `enumflags2_derive`, `event-listener`, `event-listener-strategy`,
  `futures-lite`, `parking`, `signal-hook-registry`, and `tracing-attributes`,
  and gains `zruntime` 0.2.5, `zocket` 0.2.1, and `zbus_utils` 6.2.0 (all
  MIT, from the zbus project, with no build script), plus `windows-sys` and
  `windows-link` 0.101, which are only reached on Windows, where zbus is not
  built.
- zruntime's `process` and `tcp` modules are compiled in through zbus's
  `default-rt`. zbus spawns a process only for the `unixexec`, `ibus`, and
  macOS `launchd` transports, none of which is enabled; a `tcp:` session bus
  address was already accepted by zbus 5.
- A credential call still blocks its thread and still must not be made from
  an async task. Under zbus 5 such a call panicked; under zruntime it blocks
  that task's thread instead, which can stall the task's runtime.
- The Linux credential tests ran against the local gnome-keyring and in CI
  against the real Secret Service.

## References

- [ADR-0042](0042-store-provider-credentials-in-protected-os-storage.md)
- [ADR-0161](0161-read-the-secret-service-before-opening-a-session.md)
- [ADR-0172](0172-check-the-lockfiles-for-known-vulnerabilities-with-osv-scanner.md)
- [zbus 6 runtime selection](https://docs.rs/zbus/6.8.0/zbus/runtime/index.html)
- [secret-service 6.0.0](https://docs.rs/secret-service/6.0.0/secret_service/)
