# 0160: Read the Secret Service before opening a session

- Status: Accepted
- Date: 2026-12-15

## Context

On 2026-12-15 four pull request runs failed in the `Rust (ubuntu-24.04)` and
`Filesystem (tmpfs)` or `Filesystem (btrfs)` jobs, although none of the pull
requests touched credentials. In each run, the gnome-keyring 46.1 daemon that
`.github/scripts/start-secret-service.sh` had started logged
`gkd_secret_service_get_pkcs11_session: assertion 'client' failed`, then
`aes_negotiate: assertion 'session' failed`, then a `g_variant_new` error, and
died with `SIGTRAP`. D-Bus then activated the packaged daemon, whose login
collection is locked, and 36 to 85 credential tests failed with `NoReply` or
`Locked`. The daemon died 0.4 to 7 seconds after the `omgcode_core` or
`omgcode_platform` unit tests started (jobs 152194764036, 152194770594,
152214629149, 152237665554).

No client disconnected. gnome-keyring keeps a record for each D-Bus sender,
and a DH `OpenSession` needs the caller's record. A GDBus message filter, on
the daemon's worker thread, queues a `G_PRIORITY_HIGH` idle that creates the
record. The daemon expects that idle to run before the method call's
`G_PRIORITY_DEFAULT` idle. GLib does not guarantee that: while it checks
sources it releases the main context's lock around each source's `check`
function, so both idles can be attached after the scan has passed the high
priority list, and the method call is dispatched first. The handler then finds
no record and fails. The 46.1 and 51.1 sources have the same code
(`daemon/dbus/gkd-secret-service.c`).

Every OMGCode credential operation opened a new bus connection, and its first
call to the service was the crate's DH `OpenSession`. The credential tests run
many operations in parallel, which keeps the daemon's main loop busy enough to
lose the race.

The fault was reproduced locally with gnome-keyring 51.1 and GLib 2.90.2 in a
private `dbus-run-session` bus: the `omgcode_platform` `credentials::` and
`omgcode_core` `control::credential`, `control::subscription`, and
`control::review_host` unit tests, run together in a loop on four CPUs,
crashed the daemon with the same log in the first and the tenth round. A
`dbus-monitor` capture showed the crash while three connections waited for
replies to `OpenSession`, each their first call to the service, and no client
disconnecting.

## Decision

1. Before it opens the encrypted session, each Linux credential connection
   reads the Secret Service's `Collections` property and discards it. The
   daemon reads that property on its main thread through its own session,
   so the call needs no client record. After the reply, the idle queued for
   that call is attached before the next method call is, and a later scan
   reaches it first, so the record exists before `OpenSession` is handled.
   A failed read is `credential_unavailable`, as a failed session open was.
   The native tests open their connections through the same function.
2. CI starts the daemon through D-Bus activation. The start script writes a
   transient activation file to `$XDG_RUNTIME_DIR/dbus-1/services`, which
   takes precedence over the packaged file, and asks the bus to start the
   service. The file runs `.github/scripts/secret-service-daemon.sh`, which
   unlocks the login collection and logs each start and exit. If a daemon
   ends, the next Secret Service call starts an unlocked one, not the
   packaged daemon with a locked collection. Calls in flight still fail.
3. The start script kills its first daemon with `SIGKILL` and requires that
   the bus starts an unlocked replacement, so every Linux job exercises that
   path. Its own Secret Service calls go through one connection and read
   `Collections` first, so the check cannot trigger the crash it guards
   against.
4. The diagnostics step runs after every Linux job. After a success it warns
   when a daemon ended after the start script reported it ready.
5. `.github/scripts/stop-secret-service.sh` undoes the start script when its
   setup fails and as the last step of every Linux job. It puts back the
   activation file that was there before, or removes the job's file, unless
   another process changed it since, and reloads the bus in every case. It
   stops each daemon the job's file started, matched by PID and start time:
   `SIGTERM`, then `SIGKILL` after 5 seconds, then up to 2 more seconds.
   A reused runner therefore keeps no override pointing at a removed
   checkout and no daemon owning the name.

## Alternatives considered

- **Retry or serialise the credential tests.** It hides a fault that also
  affects the operator's own daemon, which OMGCode would crash.
- **Send `org.freedesktop.DBus.Peer.Ping` first.** GDBus answers it on the
  worker thread, without the main loop, so the reply does not order the
  record's idle before the next call.
- **Call `ReadAlias` first.** gnome-keyring looks up the caller's record to
  check the alias's collection, so it would meet the same missing record.
- **Share one bus connection per process.** Its first call would still be
  `OpenSession`, and connection lifetime would change for every caller.
- **Restart the daemon from a loop in the start script.** Between the crash
  and the restart, a call would activate the packaged locked daemon unless it
  were masked, and the loop would need its own stop protocol. The bus already
  starts a service on demand and queues callers until the name has an owner.
- **Report the bug to gnome-keyring only.** That is a follow-up; released
  daemons keep the fault.

## Consequences

- Each credential operation makes one more round trip to the service.
- A daemon from another implementation gets one extra standard property read.
- Another client of the same daemon can still trigger the crash. In CI the
  bus then starts an unlocked replacement, and the diagnostics report it.
- No CI run with these changes has observed a crash and its replacement;
  the replacement path is checked by the start script's own kill and by a
  local `SIGTRAP` run, in which only the calls in flight failed.

## References

- [ADR-0042](0042-store-provider-credentials-in-protected-os-storage.md)
- [Repository checks](../repository-checks.md#rust-and-frontend-workflows)
- gnome-keyring `daemon/dbus/gkd-secret-service.c`, `service_message_filter`
  and `gkd_secret_service_get_pkcs11_session`
- GLib `glib/gmain.c`, `g_main_context_check_unlocked`
