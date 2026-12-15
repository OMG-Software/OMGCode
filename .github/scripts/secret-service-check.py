#!/usr/bin/env python3
"""Check the Secret Service for start-secret-service.sh over one connection.

This is a readiness check, not a test of the credential code. Like that code
(ADR-0161), it first reads the service's `Collections` property, which
gnome-keyring answers without the caller's record. It then calls
`ReadAlias("default")` and reads the default collection's `Locked` property,
which need that record. busctl opens a new connection for every call, so each
of those calls would be a connection's first call, which can crash the daemon.

It opens no DH session. The credential code's own order, `Collections` and
then `OpenSession`, is tested by the mock-service test in
`crates/omgcode-platform/src/credentials/linux/tests.rs` and exercised by the
credential tests that run after this check.

On success it prints the default collection's path and exits 0. If there is no
default collection within 10 seconds, the collection is locked, or a call
fails, it prints an error for the workflow log and exits 1.
"""

import sys
import time

from gi.repository import Gio, GLib

NAME = "org.freedesktop.secrets"
SERVICE_PATH = "/org/freedesktop/secrets"
COLLECTION_PREFIX = SERVICE_PATH + "/collection/"
SERVICE = "org.freedesktop.Secret.Service"
COLLECTION = "org.freedesktop.Secret.Collection"
PROPERTIES = "org.freedesktop.DBus.Properties"
CALL_TIMEOUT_MS = 5000
ALIAS_WAIT_SECONDS = 10


def call(bus, path, interface, method, signature, args, reply):
    result = bus.call_sync(
        NAME,
        path,
        interface,
        method,
        GLib.Variant(signature, args),
        GLib.VariantType(reply),
        Gio.DBusCallFlags.NONE,
        CALL_TIMEOUT_MS,
        None,
    )
    return result.unpack()[0]


def check():
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    call(bus, SERVICE_PATH, PROPERTIES, "Get", "(ss)", (SERVICE, "Collections"), "(v)")
    # A new daemon creates its login collection shortly after it takes the
    # name, so the alias can be "/" or the call can fail for a moment.
    deadline = time.monotonic() + ALIAS_WAIT_SECONDS
    while True:
        try:
            collection = call(bus, SERVICE_PATH, SERVICE, "ReadAlias", "(s)", ("default",), "(o)")
        except GLib.Error:
            if time.monotonic() >= deadline:
                raise
            collection = None
        if collection is not None and collection.startswith(COLLECTION_PREFIX):
            break
        if time.monotonic() >= deadline:
            return f"The Secret Service has no default collection: {collection}"
        time.sleep(0.2)
    locked = call(bus, collection, PROPERTIES, "Get", "(ss)", (COLLECTION, "Locked"), "(v)")
    if locked:
        return f"The default collection {collection} is locked."
    print(collection)
    return None


def main():
    try:
        error = check()
    except GLib.Error as reason:
        error = f"A Secret Service call failed: {reason.message}"
    if error is not None:
        print(f"::error::{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
