# 0128: Show a private data folder failure in a red banner with a repair button

- Status: Accepted
- Date: 2026-11-30

## Context

When OMGCode's data folder grants another account access, the protected
credential store refuses to open and nothing that stores an API key or a
sign-in token can work (ADR-0023). ADR-0073 added **Remove extra permissions…**
to the `settings` window for that failure: Rust lists the accounts, the operator
confirms in a native dialog, and Rust removes them.

An operator saw this line after a ChatGPT sign-in:

`credential_storage_not_private: application storage is not private: private root grants an untrusted principal`

It was one line of small red text at the top of the content, with no button and
no way to correct the cause. The repair offer is made only when the error's
code is `credential_storage_not_private`. The settings that store a key report
that code. The ChatGPT sign-in opens the credential store itself, in the
application layer, and reports every credential failure under the generic
`credential` code with the stable code as the first words of its message. So
the window treated this one as any other credential failure. This cause was
read from `reportChange` in `settings/app.ts` and from the application's
`credential_error` wrapper. It was not reproduced with a real data folder that
grants another account.

The operator asked for a red banner that cannot be missed, a button to correct
the permissions, and a way to correct them by hand if that does not work,
explained behind an info button like the ones in settings.

## Decision

1. **Both forms count.** `isStorageNotPrivate` in `ipc/errors.ts` is true for the
   code `credential_storage_not_private` and for any error whose message begins
   `credential_storage_not_private:`. Every flow that reports the cause, whatever
   its code, now offers the repair.
2. **A banner, not a line.** The window leads its content with a solid red
   banner that sticks to the top while the content scrolls, has an alert role,
   names the problem, shows the error text, and says that credentials cannot be
   kept until the folder allows only the operator's account, SYSTEM, and
   Administrators. A repair that changes nothing (declined, the folder changed,
   its permissions could not be read, another change was running) keeps the
   banner with the reason. A repair Rust cannot make removes it, and the error
   shows as before.
3. **A button.** **Correct permissions…** sends the same argument-free
   `settings_repair_data_folder` command as before. Rust still lists the
   accounts and asks in a native dialog. The webview names nothing.
4. **The manual steps behind an info button.** The banner holds the info button
   of the settings window. It opens the steps for File Explorer and the three
   `icacls` commands for the default data folder, `%LOCALAPPDATA%\OMG-Software\OMGCode\data`,
   and says to use the operator's own folder if they started OMGCode with one.
   The steps are fixed text in the window, not read from Rust: they name the
   default folder, not the path in use, because no path reaches the webview.
5. **Colour.** Two new tokens, `--alert` and `--alert-text`, give white on a deep
   red at a contrast above 6:1. The token test checks both directions.

## Alternatives considered

- **Give the sign-in error its own code in Rust.** It would make the exact
  match work. Rejected for now: `credential` is the code scripts and the CLI
  match for these failures, and the message prefix is the stable code by the
  convention that the wrapper already follows.
- **Show the banner in the `main` window too.** Not built. The repair command
  is a `settings` window command by design, so a banner there would need
  another command or a button that opens the settings window. A failure that
  appears in a chat turn is not covered.
- **Show the real data folder in the steps.** Rejected. It would send a path to
  the webview, which ADR-0073 keeps out.
- **Repair automatically.** Rejected in ADR-0023 and ADR-0073.

## Consequences

- A ChatGPT sign-in that meets a shared data folder offers the repair. The
  other credential flows that report the stable code in a message do too.
- The manual steps are written for Windows. They were not run on a host with
  another account in the folder's permissions. `icacls` `/inheritance:d` and
  `/remove` are used as Microsoft documents them.
- The banner shows the error text as the application gave it, including the
  words "private root grants an untrusted principal", which do not name the
  account. Rust's native dialog does.
- The red banner and the info toggle were checked with the window's tests, not
  yet by looking at the running window.

## References

- [Desktop interface](../desktop-interface.md)
- [Provider authentication](../provider-authentication.md)
- [ADR-0023](0023-store-windows-checkpoints-with-verified-acls.md)
- [ADR-0073](0073-remove-extra-data-folder-grants-after-operator-confirmation.md)
