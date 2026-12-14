# 0151: Publish Linux distribution packages in the latest release

- Status: Accepted; extends
  [ADR-0052](0052-publish-rolling-testing-builds-from-main.md)
- Date: 2026-12-14

## Context

The rolling `latest` prerelease holds archives only: a Windows `.zip` and
Ubuntu and Fedora 44 `.tar.gz` files that the operator unpacks and runs in
place. Linux operators asked for packages their package manager can install,
upgrade, and remove for Fedora 44 and 45, Ubuntu 24.04 and 26.04, Debian,
Arch Linux, and openSUSE.

Each distribution ships its own glibc, WebKitGTK 4.1, and OpenSSL. A binary
built on one release can need a newer glibc than an older release has, and
library package names differ between distributions, so one set of binaries
with hand-written dependency lists would install on some systems and fail to
start on others. GitHub-hosted runners provide Ubuntu only. ADR-0052 ruled
Tauri's own bundles out of scope, and Tauri's `bundle` stays inactive.

## Decision

`.github/workflows/testing-build.yml` gains a `package-linux` matrix, and the
publish job waits for it. The
[repository-checks guide](../repository-checks.md#linux-packages) owns the
details.

- **Targets.** Fedora 44 and 45 and openSUSE Leap 16.0 get an `.rpm`; Ubuntu
  24.04 and 26.04 and Debian 13 a `.deb`; Arch Linux a `.pkg.tar.zst`. All are
  x86_64. Debian 13 is the current stable release. For openSUSE, Leap 16.0
  is the stable release; a package built there links an older glibc than
  Tumbleweed has, but no Tumbleweed install was tried.
- **Native builds.** Each package is built in a container of its own
  distribution, pinned by image index digest, on an Ubuntu runner, with
  `docker run` and the scripts in `packaging/linux/`. The container installs
  the build packages from the distribution's own repositories and the pinned
  toolchain through the distribution's `rustup` package, then builds both
  binaries with `--locked` and runs the start-up checks of ADR-0052. The
  frontend is built once on the runner and shared as an artifact, because
  Tauri embeds it at compile time and it does not depend on the distribution.
- **Native tools.** `dpkg-deb`, `rpmbuild`, and `makepkg` build the packages,
  each from its distribution's own repositories. Runtime dependencies are
  derived from the binaries: `dpkg-shlibdeps` for `.deb`, rpm's automatic
  dependency generator for `.rpm`, and, on Arch, the packages that own each
  library the binaries name directly (`DT_NEEDED`). A build fails unless the
  dependencies include WebKitGTK 4.1. `makepkg` runs as an unprivileged user.
- **Layout.** `omgcode` and `omgcode-desktop` go to `/usr/bin`, so the desktop
  shell still finds its relay beside itself (ADR-0111); a desktop entry named
  after the application identifier, `org.omg-software.omgcode.desktop`, and
  hicolor icons; the licence; and the README and `BUILD-INFO.txt` in the
  documentation folder. Nothing runs at install or removal: no maintainer
  scripts, services, users, or repository configuration.
- **Versions.** The package version is the workspace version that
  `omgcode --version` reports, and the release (`-N`, `Release: N`, or
  `pkgrel=N`) is the workflow run number, so each rolling build upgrades the
  one before it.
- **Install check.** The same job installs the package in a fresh container of
  the same image with the distribution's package manager, without recommended
  packages, so a missing runtime dependency fails the job; runs the start-up
  checks against `/usr/bin`; removes the package; and checks that its files
  are gone.
- **No secrets.** The containers get the checkout and the run's identifiers,
  never a token. Publication is unchanged: the publish job remains the only
  one with `contents: write`, and the packages join the staged draft and
  `SHA256SUMS` like the archives.

The existing Ubuntu and Fedora 44 archives stay. The packages are unsigned,
as the archives are.

## Alternatives considered

- **One build repackaged with nFPM or a similar tool.** Rejected. It would
  link every package against the build host's glibc and needs hand-written
  dependency names per distribution, and it adds a downloaded tool. The
  distributions' own tools are already in their repositories.
- **Tauri bundles.** Rejected again. Tauri bundles `.deb`, `.rpm`, and
  AppImage but not Arch packages, builds on the runner rather than on each
  distribution, and would turn `bundle.active` on for the Windows build too.
- **Job containers (`container:`) as the Fedora archive job uses.** Rejected
  for the packages. The install check needs a second, clean container of the
  same image, which a job container cannot start, and `docker run` lets the
  same scripts run unchanged under Podman on a developer's machine.
- **AppImage or Flatpak.** Not requested. Both bundle WebKitGTK and need a
  separate design for the sandbox and the relay executable.
- **openSUSE Tumbleweed or Debian 12.** Not chosen: the request named the
  distributions without versions, and Leap 16.0 and Debian 13 are their current
  stable releases. A matrix entry adds another.
- **Signed packages and a package repository.** Deferred. There is no signing
  key or key management design, and a repository would need hosting and
  metadata signing.

## Consequences

- Stable asset names: `omgcode-<distribution><version>-<arch>.<rpm|deb>` and
  `omgcode-arch-x86_64.pkg.tar.zst`.
- Seven more release builds per merge to `main`, in parallel, each up to
  60 minutes.
- The workspace tests do not run on these distributions; only the start-up
  checks run, in a container without a display. No window has been opened
  from an installed package, and the desktop entry's association with the
  running window is unverified.
- Pinned images go stale. Arch is rolling, so its build and install check
  upgrade the pinned image first, and the result depends on the Arch
  repositories on the day of the run. Digests must be updated deliberately.
- Unsigned packages need `--allow-unsigned-rpm` on openSUSE; `dnf`, `apt`,
  and `pacman -U` install local unsigned files by default.
- The `.deb` names no maintainer email, and no package was checked with
  `lintian` or `rpmlint`.
- Packages are not a support claim. The
  [platform support guide](../platform-support.md) remains the support
  statement.

## References

- [ADR-0052](0052-publish-rolling-testing-builds-from-main.md) and
  [ADR-0058](0058-stage-the-latest-release-as-a-draft-before-the-swap.md)
- [Testing build workflow](../repository-checks.md#testing-build-workflow)
- [Debian `dpkg-shlibdeps`](https://manpages.debian.org/dpkg-shlibdeps)
- [RPM automatic dependency generation](https://rpm-software-management.github.io/rpm/manual/dependency_generators.html)
- [Arch `PKGBUILD`](https://man.archlinux.org/man/PKGBUILD.5) and
  [`makepkg`](https://man.archlinux.org/man/makepkg.8)
- [Desktop Entry Specification](https://specifications.freedesktop.org/desktop-entry-spec/latest/)
