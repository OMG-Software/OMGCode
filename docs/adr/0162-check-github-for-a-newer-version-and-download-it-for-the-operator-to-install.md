# 0162: Check GitHub for a newer version and download it for the operator to install

- Status: Accepted
- Date: 2026-12-15

## Context

The operator asked for a **Check for updates** setting, off by default. While
it is on, OMGCode should ask GitHub whether a newer client exists and, if so,
prompt the operator to save the file to disk. The operator installs it.

They also asked for two supporting changes:

- the `main` window shows the running version after **OMGCode** in its
  top-left title, in smaller, softer text;
- every downloadable package carries its version in its name.

Releases are published as the rolling `latest` prerelease (ADR-0052,
ADR-0151). Its assets had stable names without a version, such as
`omgcode-windows-x86_64.zip`, so nothing in the release said which version
it held except the archives' `BUILD-INFO.txt` and the release notes.

OMGCode's priorities are secure operation, prompt injection defence, and
efficiency. A webview has no authority (ADR-0044, ADR-0046), so it must not
choose a host, a URL, or a path. The packages are unsigned.

## Decision

1. **Version in every asset name.** Each asset of the `latest` release is
   named `omgcode-<version>-<platform>`, such as
   `omgcode-0.103.0-windows-x86_64.zip` and
   `omgcode-0.103.0-fedora45-x86_64.rpm`. The archive's top folder carries the
   same name.
   - The archive jobs read the version from `omgcode --version` after the
     build and refuse output other than `omgcode MAJOR.MINOR.PATCH`. Every
     job, `packaging/linux/build.sh`, and the publish job accept only the
     update check's version grammar below, so CI never publishes a version
     the check would call unreadable.
   - The Linux package jobs read the `[workspace.package]` version from
     `Cargo.toml` before the build. `packaging/linux/build.sh` refuses an
     output name whose version differs from what the built `omgcode`
     reports.
   - The publish job refuses a set of assets that is not named
     `omgcode-<MAJOR.MINOR.PATCH>-<suffix>` or that names more than one
     version. It puts the version in the release notes.
2. **The check, in core.** `omgcode_core::update_check`:
   - `check_latest` sends one `GET` to the constant
     `https://api.github.com/repos/OMG-Software/OMGCode/releases/tags/latest`
     with a fixed `User-Agent`, `Accept`, and `X-GitHub-Api-Version`, no
     credential or cookie, no proxy, and no retry. It refuses any redirect
     and reads at most 1 MiB within 30 seconds.
   - It reads `assets[].name`, `size`, and `state` only. Every `omgcode-…`
     asset must follow the name grammar (at most 128 bytes; a suffix of
     lowercase letters, digits, `.`, `_`, and `-`, with no `..`), name the
     same version, be fully uploaded, and be between 1 byte and 512 MiB.
     `SHA256SUMS` must be present and at most 64 KiB. Anything else makes the
     release unreadable. A package of an unknown kind is left out; other
     assets are ignored.
   - A version is plain `MAJOR.MINOR.PATCH` with no leading zero and
     components up to 999,999, compared numerically. A release is newer only
     when its version is greater than this build's.
   - `download_package` takes a package name from that release only, and
     checks it again against the name grammar, since any caller can build a
     release value; the joined address must sit directly in the download
     folder on an allowed host before the first request. It
     fetches `SHA256SUMS`, then the package, from the constant
     `https://github.com/OMG-Software/OMGCode/releases/download/latest/`,
     following at most five redirects, each to HTTPS on the default port of
     `github.com`, `objects.githubusercontent.com`, or
     `release-assets.githubusercontent.com`, within 15 minutes.
   - It writes to a new hidden `.omgcode-update-<uuid>.part` file beside the
     destination, readable and writable by the operator only on Linux (mode
     `0600`; on Windows the folder's permissions apply), flushes it, and
     renames it onto the destination only when
     its size equals the size the release reported and its SHA-256 equals the
     line `SHA256SUMS` gives. Every failure it sees removes the file. The
     download is never opened, unpacked, or run.
   - Which packages suit the host comes from the build's platform and
     architecture and, on Linux, `ID` and `VERSION_ID` from
     `/etc/os-release` (or `/usr/lib/os-release`), read up to 64 KiB. The
     recommended package is the Windows archive on Windows, and on Linux the
     package manager's package named for the release (such as `fedora45-`),
     else that release's archive. Without a match nothing is recommended and
     the operator chooses. Every package is built for x86-64, named by an
     exact `x86_64` or `amd64` part, so a build on another architecture is
     offered none, and none can be downloaded.
3. **The service.** `omgcode_app::desktop::updates`:
   - The switch and one dismissed version are kept in
     `<data_root>/desktop-v1/updates.json`, beside the chat preferences,
     through the bounded, strict, atomic file helpers. A missing or unusable
     file means off. They grant nothing, so they take no settings revision,
     audit event, or confirmation.
   - The automatic check contacts GitHub at most once every six hours,
     counted from the start of the last attempt, failed or not, including an
     attempt made before the check was turned off and on again. **Check
     now** asks at once and clears the dismissed version; a request refused as
     `busy` or with the check off clears nothing. One check or
     download runs at a time; a second is refused with `busy`, and the
     automatic check answers with the last result instead.
   - The last result is kept in memory only. Turning the check off forgets
     it. A check already running then is not cancelled, but its result is
     dropped, so turning the check off and on again before it ends shows no
     result from it.
   - A download needs the check on and a name that the last check offered
     for this platform from a newer release, both read before the save
     dialog and again after it closes. A transfer already running is not
     stopped by turning the check off. The save dialog offers the
     release's file name in the operator's Downloads folder.
4. **Six commands.**

   | Command | Window | Purpose |
   | --- | --- | --- |
   | `settings_updates` | settings | The switch and the last result; contacts nothing |
   | `settings_set_update_check` | settings | Turn the check on or off |
   | `settings_check_for_updates` | settings | **Check now** |
   | `update_check` | main | The result, after a check when one is due |
   | `update_download` | main | Save one package where a native save dialog says |
   | `update_dismiss` | main | Hide the notice for the version found |

   No command takes a URL, host, or path. `update_download` takes the
   package name; Rust builds the address and opens the dialog through `rfd`,
   as every other dialog (ADR-0060). Its answer gives the saved file's name
   and digest, never its folder. Errors carry core's `update_*` codes and
   messages without a path.
5. **The interface.**
   - The `main` window's sidebar title shows `app_info`'s version after
     **OMGCode** in a `brand-version` span: 11 pixels, normal weight, the
     muted text colour. It stays empty if `app_info` fails.
   - An update notice above the status bar names the newer version and this
     one, lists this platform's packages with the recommended one chosen,
     and offers **Download…** and **Dismiss**. After a download it says the
     file was saved and that the operator installs it. The window asks
     `update_check` when it opens and every five minutes while visible.
   - The `settings` window has an **Updates** page under System with the
     switch (off by default), this version, the last result, and **Check
     now**.

## Alternatives considered

- **Install or replace the binary in place.** Rejected: the operator asked
  to install the update themselves, the packages are unsigned, and an
  installer needs privileges and platform-specific rollback that OMGCode does
  not have.
- **Read the version from the release title, notes, or `BUILD-INFO.txt`.**
  Rejected: the operator asked for versioned file names, and the asset names
  are the one field the API returns that the download also depends on, so a
  mismatch is detected by the name grammar and the checksum lookup.
- **Use GitHub's `browser_download_url` from the API.** Rejected: the URL
  would come from a response. Rust builds it from a constant and a checked
  name instead.
- **Follow every redirect, or none.** None would fail: GitHub serves assets
  through a redirect to its storage host. Every redirect would let a response
  send the client anywhere. The download follows HTTPS redirects to three
  GitHub hosts only; the API request follows none.
- **Pin addresses to global unicast, as the web fetch does (ADR-0098).**
  Not done: the hosts are fixed public names, TLS authenticates them, and no
  model or webview chooses them.
- **A background thread in Rust that checks on a timer.** Rejected for a
  supervised thread and shutdown sequence that a five-minute poll from the
  `main` window, rate-limited in Rust, makes unnecessary.
- **Put the switch in the settings store's journal.** Rejected as for the
  setup marker (ADR-0152): it grants nothing, and a new journal action would
  make the journal unreadable to an older build.
- **Sign the packages.** Out of scope; no signing key exists. Recorded as a
  limit.

## Consequences

- The release assets' links change with every version. Links that named a
  stable file, such as `.../download/latest/omgcode-windows-x86_64.zip`, no
  longer work.
- A merge that does not change the workspace version (documentation-only
  work) publishes the same version, which the check reports as up to date.
- `SHA256SUMS` comes from the same release over the same TLS trust, so the
  check finds a damaged, truncated, or swapped download, not a release that
  was itself replaced. The packages remain unsigned.
- The client uses no proxy, as the package fetch and the review client do,
  so a network that requires one cannot check.
- A process that ends during a download leaves its `.part` file in the
  chosen folder.
- The `.part` file is renamed by name after it is checked. Another account
  that can write the chosen folder could swap it in between; such an account
  can as well replace the finished file afterwards, so OMGCode does not use
  an unnamed temporary file or directory handles, which would need platform
  code, and the operator should save to a folder only they can write.
- A DNS lookup still running at the deadline is left to end by itself: each
  request's runtime shuts down without waiting for it, so neither a check
  nor a download, nor the one-at-a-time flag, outlasts its deadline. Names
  resolve through the review-host client's bounded, pinning resolver: at
  most two update-check lookups run in the process, counting those that
  outlived their check, and connections go only to the global unicast
  addresses found.
- The six-hour interval and one-at-a-time flag bound OMGCode's own requests
  far below GitHub's unauthenticated limit of 60 an hour.
- Verification: core tests drive the check and download against a loopback
  fixture (headers, redirects allowed and refused, a loop, size and digest
  mismatches, a missing checksum, oversize bodies) and check the parsers; app
  tests drive the service with a replaced backend; frontend tests cover the
  notice, the version label, and the page. No request reached GitHub, no
  versioned release has been published, and no native save dialog was opened
  on either platform. The workflow changes run only on GitHub.

## References

- [ADR-0052](0052-publish-rolling-testing-builds-from-main.md): the rolling
  `latest` release.
- [ADR-0151](0151-publish-linux-distribution-packages-in-the-latest-release.md):
  the Linux packages.
- [ADR-0060](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md):
  native dialogs from Rust.
- [ADR-0152](0152-guide-a-first-run-through-setup-in-the-settings-window.md):
  a desktop file that grants nothing.
- [Desktop interface](../desktop-interface.md#updates)
- [Repository checks](../repository-checks.md#testing-build-workflow)
- [GitHub REST API: get a release by tag name](https://docs.github.com/en/rest/releases/releases#get-a-release-by-tag-name)
