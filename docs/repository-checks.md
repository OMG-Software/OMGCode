# Repository checks and branch protection

## Main branch

The active repository ruleset requires every update to `main` to arrive through
a pull request. It also blocks force-pushes and branch deletion.

- Ruleset: `main: pull requests only` (ID `26780301`).
- Target: `refs/heads/main`.
- Bypass actors: none, including no administrator bypass entry.
- Required approving reviews: zero.
- Required named status checks: none in this initial PR-only rule.

A pull request is required even for maintainers and administrators while the
rule is active. Repository administrators can still edit repository rules;
this setting does not remove their administrative authority.

Reviews and analysis results are visible on pull requests. Adding mandatory
approvals or named checks is a separate policy change that the owner makes. On
2026-12-22 the ruleset required no status check, so a failing check blocks a
merge only through review. Do not add an unverified or unavailable external
check that would block every merge.

### Checks to require

These run on every pull request to `main` and need no secret. Requiring them
is an [owner duty](security/baseline.md#owner-duties):

- `Baseline is complete`, `Secret scan`, `Binary hardening (ubuntu-24.04)`,
  and `Binary hardening (windows-2025)`, after their first passing run;
- `Known vulnerabilities in the lockfiles`;
- `Rust (ubuntu-24.04)` and `Rust (windows-2025)`;
- `Desktop frontend (ubuntu-24.04)` and `Desktop frontend (windows-2025)`;
- `Analyze (rust)`, `Analyze (javascript-typescript)`, and
  `Analyze (actions)`.

Use feature branches and merge through GitHub. Do not temporarily disable this
rule to publish workflow or documentation changes.

## Pull request review and the security baseline

Every pull request is checked against the
[security baseline](security/baseline.md) (ADR-0179). The author answers for
that, whether a person or an agent preparing the pull request for its human:
they follow the [gate](../AGENTS.md#security-baseline-gate) before opening the
pull request, and fill in the template's **Security baseline** report and
author's check (`.github/pull_request_template.md`).

A reviewer, human or automated, is the second line of defence. Review checks
that:

- the report names each affected DASA and LOCAL ID with its evidence, or says
  why there is none;
- no PASS became FAIL or UNKNOWN, unless an
  [accepted exception](security/baseline.md#accepted-exceptions) that is
  already on `main` covers it, and no FAIL got worse;
- no named evidence, test, or CI check is weakened, no N/A reason is made
  untrue, no exception is widened, no switch, build feature, or environment
  variable turns a control off, and no project security rule is loosened;
- the baseline is updated in the same pull request.

Send back a pull request that leaves the report empty or fails any of these,
whatever the size of the change. The
[Security baseline workflow](#security-baseline) checks the baseline's form,
refuses a row that stops being PASS or becomes N/A, and warns about other
changed statuses and evidence. It cannot tell whether a status is true,
so a passing run is not evidence that a change keeps the baseline.

## Security baseline

`.github/workflows/security-baseline.yml` runs for every pull request, on each
push to `main`, daily, and on manual dispatch. It has read-only contents
permission and no secret
([ADR-0179](adr/0179-use-dasa-and-local-controls-as-the-security-baseline.md)).

| Job | Work |
| --- | --- |
| `Baseline is complete` | Runs `.github/scripts/test_security_checks.py`, then `.github/scripts/check-security-baseline.py` |
| `Secret scan` | Runs gitleaks, pinned by version and SHA-256, over the branch's whole history |
| `Binary hardening (<system>)` | Builds the release binaries as the Testing build does and runs `.github/scripts/check-binary-hardening.py`; on Windows, also starts the desktop and requires a WebView2 page process with `.github/scripts/check-desktop-opens.ps1`, as the Testing build does before it publishes (ADR-0180) |

The baseline check fails when one of the 41 DASA or 23 LOCAL IDs is missing,
repeated, or has an invalid status; when the counts, gap list, or unknown list
disagree with the rows; when a file or Rust function named as evidence does not exist; or when an
exception has expired or has no expiry date.

It also compares the rows with the base branch. A status that is no longer
PASS, or that becomes N/A, fails, unless an accepted exception names the ID.
Only the owner can approve one, so it must already be on the base branch: a
pull request that adds or edits an exception cannot use it, and gets a
warning. The check cannot tell who approved the earlier pull request, or
whether the exception's bounds cover the change. It names the exception in a
warning, and the reviewer checks the bounds. A removed exception is a warning
too, because a row that relied on it keeps its status.

Any other changed status, such as FAIL to UNKNOWN after a fix that is not
fully verified, is a warning. So is changed evidence. The reviewer judges
those, because the check cannot.

The hardening check reads the files and runs nothing. A missing property that
the baseline records as FAIL is reported and passes; any other missing
property fails. The [Testing build](#testing-build-workflow) runs the same
check on the original programs of every build, in `target/release`, and on each
Linux distribution package for its signature. It does not unpack an archive or
a package, so it does not inspect the copies inside, which a packaging tool may
strip.

For a signature it shows only that something is in its place. It verifies
neither the signature nor the signer, so its result is never evidence for
DASA-1.6.3 or DASA-2.2.1. No signing key exists yet. The change that adds one
must also add a step that verifies each signature against it.

`.gitleaksignore` lists each reviewed finding by commit. Add an entry only for
a value that is not a real credential, with the reason. Revoke a real one.

A pull request runs its own copy of these scripts and lists, so its result is
not independent evidence when it changes them. The reviewer reads those files
directly.

Run the checks locally with:

```bash
python3 .github/scripts/test_security_checks.py
python3 .github/scripts/check-security-baseline.py
python3 .github/scripts/check-binary-hardening.py target/release/omgcode target/release/omgcode-desktop
```

Run locally, the baseline check does not compare the rows with the base
branch. CI does that with `--base-parent`, which reads the first parent of the
pull request's merge commit. A local pass therefore does not show that CI will
accept a changed status.

This workflow had not run on GitHub when it was added.

## CodeRabbit

The organization installation already covers this repository. The root
`.coderabbit.yaml` enables automatic and incremental reviews without the
default pause after a fixed number of reviewed commits. Its guideline list
includes contributor, coding, security, and testing rules and the security
baseline.
The guides stored under docs are explicitly mapped to all repository paths;
their directory location must not limit application-code reviews.

A valid file or installed app is not proof of a review. Verify a real review on
the current pull-request head. CodeRabbit feedback needs human or coordinator
judgment; its presence does not establish that a change is correct.

## CodeQL

`.github/workflows/codeql.yml` runs for pull requests to main, pushes to main,
manual dispatch, and a weekly schedule.

The workflow always analyzes GitHub Actions. It adds Rust when tracked Rust
source and a Cargo manifest or rust-project.json exist, and JavaScript/TypeScript
when matching tracked source files exist. Rust source without an analysis
manifest fails language selection rather than being silently omitted.

Manifest discovery is repository-wide, not proof that every Rust file belongs
to a Cargo target. Inspect extraction diagnostics when source is introduced.
A successful selection or scan does not prove a full Cargo build or complete
semantic coverage of snippets outside the application project.

JavaScript detection excludes the extractor's default node_modules and
bower_components directories. The supported standalone extensions are .js,
.jsx, .ts, .tsx, .mjs, .cjs, .mts, and .cts. HTML-only inline scripts do not
activate this language in the current detector. Revisit that scope if the
frontend uses inline JavaScript; do not infer coverage from a green Actions scan.

Each selected language uses the no-build mode and security-extended queries.
No application build is claimed. CodeQL's Rust processing can still execute
build scripts or procedural macros; the analysis job has no Sonar or provider
secrets. Keep its permissions restricted.

The repository now contains Rust source in the core, CLI, platform, application,
and desktop crates.
CodeQL selects Rust when tracked Rust files and a Cargo manifest are present.
Its no-build scan is separate from the locked Cargo checks in
`.github/workflows/rust.yml`; it is not a full application build or proof of
application security. The desktop frontend adds tracked `.ts` files under
`crates/omgcode-desktop/ui`, so the selection rule above now adds
JavaScript/TypeScript. That is expected from the rule and is unverified until a
CodeQL run completes on a pull request. `node_modules` and the generated `dist`
directory are ignored by Git and the extractor. Add other source languages
deliberately when the implementation needs them.

## Rust and Frontend workflows

`.github/workflows/rust.yml` runs on Ubuntu 24.04 and Windows Server 2025 with a
40 minute timeout (it was 20). Before Clippy it installs the Tauri build
packages on Ubuntu (`libwebkit2gtk-4.1-dev`, `build-essential`, `curl`, `wget`,
`file`, `libxdo-dev`, `libssl-dev`, `libayatana-appindicator3-dev`, and
`librsvg2-dev`), sets up Node 24 with `actions/setup-node` pinned to a full
commit (v7.2.0), and runs `npm ci` and `npm run build` in
`crates/omgcode-desktop/ui`. The desktop crate embeds `ui/dist` at compile time,
so every workspace-wide Cargo step needs that build first.

Both workflows run on pull requests to main and manual dispatch. They no longer
trigger on a push to main; the [Testing build workflow](#testing-build-workflow)
calls them as reusable workflows instead, so each merge runs them once. The Rust
workflow takes a `linux-runner` input (default `ubuntu-24.04`) for its Linux
leg. Their concurrency groups start with `github.workflow`, which names the
caller in a called workflow, so a direct run cannot cancel a Testing build run.

`.github/workflows/frontend.yml` runs on Ubuntu 24.04 and Windows Server 2025. It
runs `npm ci`, `npm run check`, `npm run lint`, `npm test`, and
`npm run test:dist`. `.npmrc` sets `ignore-scripts=true`, so no dependency
install script runs.

`.gitattributes` sets `crates/omgcode-desktop/ui/** text=auto eol=lf` so a CRLF
checkout on Windows does not fail Biome's format check.

Both workflows have run on GitHub. In Testing build run 44405313895 (commit
`3208b03`, 2026-11-18), the Rust and Frontend legs passed on Ubuntu and
Windows Server 2025. A passing run shows that the exercised checks passed on
those images, not that the workflows cover every platform behaviour.

On Ubuntu, the Rust workflow enables lingering for the runner user and waits
for its user service manager before the tests. The run and tree-limit tests
start delegated `systemd-run --user` scopes and fail without one.

Every apt step in `rust.yml` and `testing-build.yml` runs
`.github/scripts/apt-install-ubuntu.sh`, which points apt at the image's
`/etc/apt/sources.list.d/ubuntu.sources` and no other source file. A
third-party repository that the runner image adds, such as
`packages.microsoft.com`, cannot fail the step; it returned `403` and failed
a zfs job before its tests on 2026-11-27 (run 46051772270). Any error from
the Ubuntu archive fails the step, including a transient index fetch failure
that `apt-get update` would otherwise only warn about (`--error-on=any`), and
so does a missing source file.

The Linux credential tests need an unlocked Secret Service.
`.github/scripts/start-secret-service.sh` installs gnome-keyring and writes a
transient D-Bus activation file for `org.freedesktop.secrets` to
`$XDG_RUNTIME_DIR/dbus-1/services`, which takes precedence over the packaged
file. Its `Exec` runs `.github/scripts/secret-service-daemon.sh`, which runs
`gnome-keyring-daemon --foreground --unlock --components=secrets` with one
empty password line and appends each start and exit to
`$RUNNER_TEMP/secret-service/daemon.log`. The start script fails if any
process owns the name before the first start. It starts the service through
the bus driver, requires that the owner is a child of that script and that
the default collection's `Locked` property is false, and checks the owner
again after its last Secret Service call. It makes those Secret Service calls
through `.github/scripts/secret-service-check.py` (with `python3-gi`) on one
connection, reading the service's `Collections` property first, as the
credential code does; `busctl` would open a new connection for each call. It then kills that daemon with
`SIGKILL` and requires the same of the replacement the bus starts. During the
tests, a call made after a daemon ends starts an unlocked replacement rather
than the packaged daemon, whose login collection is locked; calls in flight
still fail
([ADR-0161](adr/0161-read-the-secret-service-before-opening-a-session.md)).
The start script keeps any activation file that was there before.
`.github/scripts/stop-secret-service.sh` runs when that setup fails and as the
last step of every Linux job. It puts the earlier file back, or removes the
job's file, but leaves a file that another process changed or removed since,
with a warning. In every case it then reloads the bus, so the bus forgets the
job's entry. It stops each daemon the job's file started, identified by its
recorded PID and start time so that a reused PID is never signalled:
`SIGTERM`, then `SIGKILL` after 5 seconds, then up to 2 more seconds for it to
exit.
`.github/scripts/secret-service-diagnostics.sh` runs after every Linux job.
After a success it prints one line, or a warning and the evidence below when a
daemon ended after the start script reported it ready. The warning counts
those exits, apart from a late exit record of the daemon that the start
script killed, and the daemons the bus started after that point. It does not
claim that each exit was followed by an unlocked replacement. After a failure it
prints that log, whether the ready daemon still runs, the activation file, the
current name owner, journal entries for gnome-keyring, the session bus, and
systemd-oomd, the daemon's core dumps through `coredumpctl` (the runner's
`core_pattern` is systemd-coredump), and kernel OOM and crash lines.

That evidence identified a crash in four pull request runs on 2026-12-15
(jobs 152194764036, 152194770594, 152214629149, and 152237665554). The
gnome-keyring 46.1 daemon logged
`gkd_secret_service_get_pkcs11_session: assertion 'client' failed` and died
with `SIGTRAP` 0.4 to 7 seconds into the core or platform unit tests. D-Bus
then activated the packaged daemon, and 36 to 85 credential tests failed with
`NoReply` or `Locked`. The cause was a race in gnome-keyring that a connection
whose first call is `OpenSession` can lose; OMGCode now reads a property
first (ADR-0161). In the second attempt of run 46051772270, before the
daemon's output was kept, the daemon left the bus partway through the core
tests and 28 credential tests failed with `Locked`; that cause was not
recorded. No test is retried or serialised.

## Testing build workflow

`.github/workflows/testing-build.yml` runs on every push to main and on manual
dispatch. It replaces the rolling `latest` prerelease with archives of the
newest tested commit ([ADR-0052](adr/0052-publish-rolling-testing-builds-from-main.md)).

| Job | Runner | Work |
| --- | --- | --- |
| Rust tests | `ubuntu-latest`, Windows Server 2025 | `rust.yml`, called with `linux-runner: ubuntu-latest` |
| Frontend tests | Ubuntu 24.04, Windows Server 2025 | `frontend.yml` |
| Dependency audit | Ubuntu 24.04 | `dependency-audit.yml` ([Dependency audit](#dependency-audit)) |
| Package (windows-x86_64) | Windows Server 2025 | Release build, start-up check, `.zip` |
| Package (ubuntu-x86_64) | `ubuntu-latest` | Release build, start-up check, `.tar.gz` |
| Package (fedora44-x86_64) | Fedora 44 container on Ubuntu 24.04 | Release build, start-up check, `.tar.gz` |
| Build the frontend for the Linux packages | Ubuntu 24.04 | `npm ci` and `npm run build`, shared as the `linux-ui-dist` artifact |
| Package (`<distribution>`, `<format>`) | Seven distribution containers on Ubuntu 24.04 | Release build, start-up check, package, install check ([Linux packages](#linux-packages)) |
| Publish the latest release | Ubuntu 24.04 | Checksums, staged draft, and release swap |

Each package job builds the frontend, then runs
`cargo build --release --locked -p omgcode-cli -p omgcode-desktop` with the
pinned toolchain. The start-up check runs `omgcode --version` and requires
`omgcode-desktop --unknown-option` to exit with the usage code 2, which happens
before any window opens. On Linux this also shows that the dynamic loader found
WebKitGTK. Each archive holds both binaries, `LICENSE`, `README.md`, and a
`BUILD-INFO.txt` with the version, commit, run URL, build OS, and toolchain.
Nothing is signed, and there is no Windows installer. The workflow artifacts
are kept for seven days; the release holds the lasting copies.

The Fedora job uses `registry.fedoraproject.org/fedora:44` pinned by its image
index digest, recorded on 2026-11-17. It installs Git, the archive tools, GCC,
Fedora's `rustup` package, and the Tauri prerequisites for Fedora with `dnf`,
then installs the pinned toolchain through `rustup-init`. Update the digest
deliberately to take newer Fedora packages. The workspace tests do not run on
Fedora: the container has no user service manager for delegated cgroups and no
Secret Service. The release notes and `BUILD-INFO.txt` state this.

The publish job needs every test and package job and the dependency audit,
and runs only for `refs/heads/main`, so a manual run on another branch builds
but publishes nothing. It is the only job with `contents: write`. It never checks out or runs
repository or dependency code. It downloads the archives and writes
`SHA256SUMS`. It then stages and swaps the release
([ADR-0058](adr/0058-stage-the-latest-release-as-a-draft-before-the-swap.md)):

1. It deletes any draft whose tag name starts with `testing-build-staging-`.
   Such a draft is left by a run that stopped before its cleanup ran. The
   prefix is reserved for these drafts.
2. It runs `gh release create testing-build-staging-<run id>-<attempt> --draft
   --target <commit> --prerelease --latest=false` with the assets. A draft
   creates no tag, and only users with write access see it. The published
   `latest` release keeps serving its archives during the upload.
3. It requires exactly one such draft whose uploaded assets match the local
   files by name and size.
4. It deletes the previous `latest` release, then deletes the `latest` tag
   until an exact lookup no longer finds it. A lookup just after the delete
   can still list the tag, and a second delete then fails with HTTP 422
   "Reference does not exist", so a failed delete is followed by another
   lookup. After five delete attempts, about 30 seconds of waits, the job
   fails. A failed lookup also fails it. The job then publishes the draft
   through the release API with `tag_name: latest`, `draft: false`,
   `prerelease: true`, and `make_latest: "false"`. Publishing creates the tag
   at the built commit.
5. It checks that `latest` resolves to the built commit and prints the
   published assets.

Nobody sees a mix of old and new archives. Downloads fail only between the
delete and the publish call in step 4, not for the whole upload. An exit trap
deletes the run's draft if the job fails before the publish call succeeds. If
the publish call itself fails, no `latest` release exists until a re-run of the
publish job, which stages again from the same artifacts. The publish job first
checks that the [dependency audit](#dependency-audit) passed in the same run
attempt, so re-running only the failed publish job fails. Re-run the
dependency-audit job instead: GitHub re-runs the jobs that depend on a re-run
job and keeps the other jobs' outputs from the earlier attempt
([re-running workflows and jobs](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)),
so the publish job runs again after a fresh scan without rebuilding the
packages. If that does not start the publish job, re-run all jobs. No re-run
of a Testing build has tried either yet. The swap deletes the old release
before it publishes the new one and keeps no copy, so a failed publish followed
by a failing audit leaves no `latest` release. That is deliberate: no bypass
republishes without a passing scan. Downloads return once the advisory is fixed
or given a reviewed exception, or, when the scanner download itself failed, on
a later re-run.

Runs use the concurrency group `testing-build-<ref>` with `cancel-in-progress:
false`. A publish is never cancelled part way. GitHub keeps only the newest
waiting run in a group, so the tag ends at the newest main commit whose tests
passed. Because the group includes the ref, a manual run on another branch
cannot replace a waiting main run.

Before deleting anything, the publish job resolves the commit that `latest`
points to and compares it with the run's commit through the compare API. It
continues only when the two are the same commit or the run's commit is ahead.
A re-run of an older main run keeps its original commit, so without this check
it could roll the release back; with it, the job fails and leaves the newer
release in place. The check fails closed: it looks the tag up with
`git/matching-refs`, which returns an empty list when the tag is absent, so only
a confirmed missing tag skips the comparison. Any API error stops the job
before anything is deleted.

Every asset except `SHA256SUMS` is named `omgcode-<version>-<platform>`,
so the desktop update check can read the version
([ADR-0162](adr/0162-check-github-for-a-newer-version-and-download-it-for-the-operator-to-install.md)):
`https://github.com/OMG-Software/OMGCode/releases/download/latest/omgcode-<version>-windows-x86_64.zip`,
`.../omgcode-<version>-ubuntu-x86_64.tar.gz`,
`.../omgcode-<version>-fedora44-x86_64.tar.gz`, the
[Linux packages](#linux-packages), and `.../SHA256SUMS`. The links change
with each version. The archive jobs take the version from
`omgcode --version`, and the Linux package jobs from the `[workspace.package]`
version in `Cargo.toml`, which `packaging/linux/build.sh` compares with the
built binary's. Every one of them, and the publish job, accepts only the
update check's version grammar: three numbers of at most 999999 with no
leading zero. The publish job refuses assets that are not named that way
or that name more than one version, and puts the version in the notes.

The tag is named `latest`, but GitHub's own `/releases/latest` route and the
release list's "Latest" badge select the newest release that is not a
prerelease. This release is a prerelease created with `--latest=false`, so
those do not point to it. Link to `releases/tag/latest` or
`releases/download/latest/<asset>` instead.

Limits:

- The delete-then-create publish first succeeded in run 44405313895 at
  `3208b03` on 2026-11-18; earlier main runs failed in the Ubuntu tests. The
  staged-draft swap has run only against a stub `gh` in local tests. Inspect
  the first main run after it merges: the release, its assets, the tag target,
  and that no `testing-build-staging-` draft remains.
- The swap is not atomic. GitHub cannot replace a published release in one
  call, so downloads fail briefly between the delete and the publish.
- `ubuntu-latest` moves when GitHub changes its default image, and the Ubuntu
  archive's glibc and WebKitGTK requirements move with it.
- Enabling immutable releases would block reusing the `latest` tag. Revisit
  ADR-0052 first.
- A start-up check is not a platform qualification. The
  [platform support guide](platform-support.md) remains the support statement.

### Linux packages

The `package-linux` matrix builds one unsigned package per distribution
([ADR-0151](adr/0151-publish-linux-distribution-packages-in-the-latest-release.md)).
Each image is pinned by its image index digest in the workflow; update a
digest deliberately.

| Distribution | Image | Asset |
| --- | --- | --- |
| Fedora 44 | `registry.fedoraproject.org/fedora:44` (the archive job's digest) | `omgcode-<version>-fedora44-x86_64.rpm` |
| Fedora 45 | `registry.fedoraproject.org/fedora:45` | `omgcode-<version>-fedora45-x86_64.rpm` |
| openSUSE Leap 16.0 | `registry.opensuse.org/opensuse/leap:16.0` | `omgcode-<version>-opensuse-leap16.0-x86_64.rpm` |
| Ubuntu 24.04 | `docker.io/library/ubuntu:24.04` | `omgcode-<version>-ubuntu24.04-amd64.deb` |
| Ubuntu 26.04 | `docker.io/library/ubuntu:26.04` | `omgcode-<version>-ubuntu26.04-amd64.deb` |
| Debian 13 | `docker.io/library/debian:13` | `omgcode-<version>-debian13-amd64.deb` |
| Arch Linux | `docker.io/library/archlinux:latest` | `omgcode-<version>-arch-x86_64.pkg.tar.zst` |

A separate job builds the frontend once on the runner and uploads it as
`linux-ui-dist`, kept for one day. Each matrix job downloads it into
`crates/omgcode-desktop/ui/dist` and runs two containers with `docker run`:

1. `packaging/linux/build.sh <distribution> dist/<asset>` in the checkout. It
   requires `/etc/os-release` to name the expected distribution, installs the
   build packages from the distribution's own repositories (WebKitGTK 4.1 and
   OpenSSL development files, a C compiler, the package tool, and
   `desktop-file-utils`) and the toolchain that `rust-toolchain.toml` pins
   through the distribution's `rustup` package. It then runs
   `cargo build --release --locked -p omgcode-cli -p omgcode-desktop` and the
   start-up check, validates the desktop entry, and builds the package:
   `dpkg-deb` with `Depends` from `dpkg-shlibdeps`, `rpmbuild` with
   `packaging/linux/rpm/omgcode.spec` and rpm's automatic `Requires`, or
   `makepkg` as an unprivileged user with `depends` from the packages that
   own each `DT_NEEDED` library. The build fails unless the dependencies
   include WebKitGTK 4.1. The Arch build upgrades the pinned image with
   `pacman -Syu` first.
2. `packaging/linux/verify.sh <distribution> /dist/<asset>` in a fresh
   container of the same image, with the checkout's `packaging` folder and the
   package mounted read-only. It installs the package with `apt-get`, `dnf`,
   `zypper`, or `pacman -U` without recommended packages, so the package
   manager must resolve every runtime dependency from the distribution's
   repositories. It requires `omgcode` and `omgcode-desktop` in `/usr/bin`,
   runs the start-up check against them, checks for the desktop entry and an
   icon, removes the package, and checks that those files are gone.

The build container gets the checkout and `GITHUB_SHA`, `GITHUB_RUN_ID`,
`GITHUB_SERVER_URL`, and `GITHUB_REPOSITORY` for `BUILD-INFO.txt`, and no
token. `PACKAGE_RELEASE` is the workflow run number. A package installs:

- `/usr/bin/omgcode` and `/usr/bin/omgcode-desktop`;
- `/usr/share/applications/org.omg-software.omgcode.desktop`;
- `org.omg-software.omgcode.png` icons under
  `/usr/share/icons/hicolor/{32x32,128x128,256x256,512x512}/apps`;
- the licence in `/usr/share/licenses/omgcode/LICENSE`, or as
  `/usr/share/doc/omgcode/copyright` in a `.deb`;
- `README.md` and `BUILD-INFO.txt` in `/usr/share/doc/omgcode`.

No package has an install or removal script. The version is the workspace
version, and the release (`-N` in a `.deb`, `Release: N` with the
distribution's `%{?dist}` suffix in an `.rpm`, `pkgrel=N` on Arch) is the run
number.

The same scripts run under Podman on a developer's machine. From the
repository root, with the frontend built:

```bash
podman run --rm -v "$PWD:/src" -w /src -e PACKAGE_RELEASE=1 \
  registry.fedoraproject.org/fedora:45 \
  bash packaging/linux/build.sh fedora45 dist/omgcode-0.108.0-fedora45-x86_64.rpm
```

On an SELinux host add `--security-opt label=disable` or a `:z` volume
option, and set `CARGO_TARGET_DIR` per distribution so builds for different
distributions do not share `target/release`.

Limits:

- Only the start-up checks run on these distributions, in containers without
  a display. The workspace tests do not, and no window has been opened from
  an installed package in CI. The desktop entry's association with the
  running window was observed only on Fedora 45 under KDE Plasma 6.8.4 on
  Wayland (ADR-0163).
- The packages are unsigned. openSUSE's `zypper` needs `--allow-unsigned-rpm`.
- No package was checked with `lintian` or `rpmlint`, and the `.deb` names no
  maintainer email.
- Leap 16.0's package was not installed on Tumbleweed, and Debian 13's not on
  any other Debian release.
- The `package-linux` jobs have not run on GitHub before this change merges.
  Inspect the first main run: each job's install check and the release's
  package assets.
- On 2026-12-14 all seven packages were built with these scripts under Podman
  on a Fedora 45 host, from the pinned images, and each passed `verify.sh` in
  a fresh container. Some packages were built before the last script edits:
  Ubuntu 26.04 and Debian 13 before the `rustup` workaround below, whose
  toolchain steps were then rerun alone on both. Two distribution quirks are
  handled in the family scripts: Ubuntu 24.04's `rustup` 1.26 package needs
  `~/.cargo/bin/rustup` to exist and self-updates unless told not to, and on
  openSUSE Leap 16.0 `pkgconfig(openssl)` resolves to LibreSSL, so the build
  names `libopenssl-3-devel`. Arch's image reports a build date as
  `VERSION_ID`, which `common.sh` ignores.

## Dependency audit

`.github/workflows/dependency-audit.yml` checks `Cargo.lock` and
`crates/omgcode-desktop/ui/package-lock.json` against the OSV vulnerability
database, which includes the RustSec and GitHub advisory databases
([ADR-0172](adr/0172-check-the-lockfiles-for-known-vulnerabilities-with-osv-scanner.md)).
It is the evidence for baseline requirement DASA-1.5.1
([security baseline](security/baseline.md)). It runs for every pull request
whatever its base, daily on `main`, on manual dispatch, and from the
[Testing build workflow](#testing-build-workflow), whose `publish` job needs
a pass from the same run attempt, so no build is published while an
unreviewed advisory known at scan time is open. An advisory published after
the scan but before the publish job finishes does not stop that build; the
next run fails on it. Until the
owner makes the check a required status check on `main`
([Main branch](#main-branch)), a failing audit blocks a merge only through
review, as every other check does.

The one job, `Known vulnerabilities in the lockfiles`, runs on Ubuntu 24.04
with `contents: read`, no secret, and a checkout without persisted
credentials. It downloads the OSV-Scanner release binary named by
`OSV_SCANNER_VERSION` and runs it only after its SHA-256 matches
`OSV_SCANNER_SHA256`. To update the scanner, take the new digest from the
release's `osv-scanner_SHA256SUMS`, confirm that it matches the digest GitHub
shows for the asset, and change both values together. The scanner reads the
lockfiles only, with call analysis off, so no build script, procedural macro,
or package script runs. It sends the lockfiles' package names and versions to
`api.osv.dev`.

On `main`, in the daily scan and before a Testing build publishes, any advisory
the scanner reports fails the job unless `osv-scanner.toml` lists it as a
reviewed exception. RustSec's informational notices, such as an unmaintained
crate, fail it too.

On a pull request, `.github/scripts/check-new-advisories.py` also scans the
lockfiles of the base branch. Only an advisory that the base branch does not
have fails the job. One that it has is a warning, because the pull request did
not cause it
([ADR-0182](adr/0182-fail-a-pull-request-only-for-the-advisories-it-brings-in.md)).
A passing pull request therefore does not show that `main` is clear; the daily
scan does. An advisory is matched by lockfile, package, and ID, whatever the
version. A scan that cannot be read fails the job.

To clear a failure, or an advisory already on `main`:

1. Update the dependency to a fixed version when one can be used, through
   Cargo or npm, and review the lockfile change.
2. Only when no fixed version can be used and the advisory is not
   exploitable in OMGCode, add an `[[IgnoredVulns]]` entry to
   `osv-scanner.toml` with the advisory's `id`, a `reason`, and an
   `effectiveUntil` date at most six months after the review. Not exploitable
   means a notice that reports no vulnerability, such as an unmaintained
   crate, or a vulnerability whose affected code OMGCode does not reach. Name
   one advisory, never a package. The reason gives the evidence that OMGCode
   is not exposed, the review date, and what ends the exception.
   An advisory OMGCode is exposed to, with no usable fix, falls short of
   DASA-1.5.1. Do not bring one in. For one already on `main`, stop for the
   owner to accept it as an
   [exception](security/baseline.md#accepted-exceptions) through an ADR, in a
   pull request of its own. After that merges, a second pull request records
   the row as a failure in the [baseline](security/baseline.md#gaps) and adds
   the `osv-scanner.toml` entry, which names the exception. The baseline check
   refuses a row that stops being PASS in the pull request that adds its
   exception. It does not read `osv-scanner.toml`, so the reviewer checks that
   the exception an entry names is already on `main`. The audit does not block
   either pull request, because the advisory is already on `main`.
3. Name DASA-1.5.1 in the pull request's security baseline report
   and say what the exception accepts. A reviewer checks the reason,
   not only that the job passes.

A pull request runs its own copy of the workflow, its comparison script, and
`osv-scanner.toml`, so its audit result is not independent evidence for a pull
request that changes any of them: that pull request decides both the exceptions
and how they are applied. When one differs from the base branch, the job's
`Show changed exceptions for review` step writes the diff to the job summary
and adds a warning annotation on the file. That is a convenience, not a
control, because the same pull request could remove the step. The reviewer
therefore checks the pull request's changed files for
`osv-scanner.toml`, `.github/workflows/dependency-audit.yml`, and
`.github/scripts/check-new-advisories.py` directly, and
checks each added or changed entry against these rules (ADR-0179 makes
review the control at merge).

The independent runs are the daily scan of `main` and the Testing build's
push runs on `main`, which use only merged exceptions and the merged
workflow. A manual Testing build run on another branch uses that branch's
files and cannot publish. A newly published advisory that affects `main` fails
the daily scan and the next `main` Testing build. On its next run, a pull
request shows it as a warning if its own base branch is affected too. A stacked
pull request that brings it in fails, even when `main` has it.

From an entry's `effectiveUntil` date its advisory fails those runs again.
Renew it only after a new review, with a new reason and date. Remove an entry
as soon as its advisory no longer applies. The scanner warns about the
deprecated `ignoreUntil` key; use `effectiveUntil`.

Dependabot is configured for security updates only, for `cargo`, `npm`, and
`github-actions` (`.github/dependabot.yml`, with
`open-pull-requests-limit: 0` to turn version updates off). Its pull requests
appear only after the owner turns on Dependabot alerts and security updates
in the repository settings, an [owner duty](security/baseline.md#owner-duties).
On 2026-12-21 both were off. A Dependabot pull request still needs a person
to take it over, add the changelog entry and the security baseline report,
and answer for it, and its Sonar analysis needs the Dependabot secret
described under [SonarQube Cloud](#sonarqube-cloud).

The job checks lockfiles, not built programs. A toolchain, a system library
that the Linux packages link against, or anything else outside the two
lockfiles is not covered. A passing run on `main` means that no advisory in the OSV
database matched a locked version at that time, apart from the reviewed
exceptions in `osv-scanner.toml`, not that the dependencies are free of
vulnerabilities. A passing run on a pull request can also leave advisories of
its base branch open, each shown as a warning. An excepted advisory still
matches; the scanner reports it as ignored and passes.

The workflow ran on its pull request on 2026-12-21. Run 50803859154 failed
on five RustSec unmaintained notices before they had exceptions, and showed
the `glib` exception applied. Run 50804235007 (commit `4745c62`, before a
rebase onto the updated base branch) passed with all six exceptions applied:
611 Cargo and 153 npm packages, no other advisory. Run 50805207477 restored
the earlier `Cargo.lock` on purpose and failed on the five vulnerabilities in
`url` 2.5.8, `cookie` 0.18.2, and `serde_json` 1.0.154, which shows that the
job fails on a real advisory. After the Linux credential store moved to zbus
6 (ADR-0175), runs 50814052793 and 50815556530 on its pull request passed with
the three remaining exceptions: 602 Cargo and 153 npm packages, no other
advisory. The audit also passed on `main` at `64e797c3` in Testing build run
51033355930 on 2026-12-22. No scheduled run has happened yet.

Since version 0.110.1 `osv-scanner.toml` lists no exception. On 2026-12-23 a
local query of the OSV API with every name and version in both lockfiles, 572
Cargo and 150 npm packages, returned no advisory. That is not a run of the
scanner.

The comparison with the base branch ran on its own pull request on 2026-12-22.
Run 51050172093 passed with no advisory. Run 51050443775 restored an old
`Cargo.lock` and dropped the `glib` exception on purpose: the `glib` advisory,
which `main` also has, was a warning, and nine advisory IDs that only the pull
request had failed the job. That a run with warnings alone passes is shown by
a test, not by a run.

## SonarQube Cloud

Project: [OMGCode](https://sonarcloud.io/project/overview?id=OMG-Software_OMGCode)
in the `omg-software` organization.

The analysis project key is `OMG-Software_OMGCode`. A Sonar administrator
changed it from `OMG-Software_OrangeCode` on 2026-11-11. The key identifies the
analysis history; it is not an application namespace. A GitHub repository
rename does not migrate a Sonar project key, so change the key on the server
before changing `sonar-project.properties`. The workflow requires a completed
analysis on the current pull-request head.

`.github/workflows/sonar.yml` uses CI-based analysis and
`sonar-project.properties`. Keep Sonar Automatic Analysis disabled to avoid
conflicting analysis methods.

Configure the `SONAR_TOKEN` repository secret with the intended project's
analysis credential. Never commit or print the token. The job fails explicitly
if the credential is missing. It waits for the server's quality-gate result.

To set up a personal analysis token:

1. Sign in to SonarQube Cloud using the GitHub account with analysis permission.
2. Open My account > Access Tokens > Personal Tokens.
3. Generate a token named omgcode-github-actions with an explicit expiry.
4. Copy it directly to GitHub Settings > Secrets and variables > Actions >
   New repository secret, with the name SONAR_TOKEN.

The token is created in Sonar, not GitHub. Do not paste it into a chat or commit
it. If the organization plan provides scoped organization tokens, prefer a
token restricted to this project's analysis and required read access.

Dependabot-triggered workflows use Dependabot secrets, not Actions secrets.
If Dependabot is enabled, configure SONAR_TOKEN in GitHub's Dependabot secret
store too. Without it, the credential check intentionally fails for those runs.

Fork pull requests do not receive the configured Sonar secret and skip this job.
Their other actions can still access a limited GITHUB_TOKEN. Do not use
`pull_request_target` to run fork code with the Sonar credential.
Use a trusted, separately reviewed path when a fork requires a Sonar analysis.

The source root is the repository, including Rust crates, workflow, and tooling
files. The explicit exclusions cover .git, target, node_modules, dist, and
coverage directories at any depth. They do not cover every generated directory;
review exclusions as the repository grows. Use the Rust workflow for compilation
and Clippy checks. The Rust workflow reports no coverage.

Test code is declared to Sonar as test code: every `tests` directory, every
`tests.rs` module, and every `*.test.ts` file. The same patterns are excluded
from the sources, because a file cannot be both. Sonar then applies its test
rules to those files and does not count them as code to cover or measure them
for duplication. Rust unit tests written inside a source file in a
`#[cfg(test)]` module cannot be separated this way and are still analysed as
source.

Sonar counts the frontend's TypeScript sources as code to cover, so the Sonar
workflow gives it a coverage report. A first job, `Frontend coverage`, installs
the locked dependencies, runs `npm run coverage`, and uploads `lcov.info` as an
artifact kept for one day. The analysis job waits for it and downloads the
report to `crates/omgcode-desktop/ui/coverage`, where
`sonar.javascript.lcov.reportPaths` points. The report's paths are relative to
the repository root. The tests run dependency code, so they run in a job that
never references the Sonar credential; the analysis job receives only the
report. Keep it that way.

The coverage provider is `@vitest/coverage-v8`, pinned to the Vitest version.
The report covers every file under `ui/src`, including the development mock,
with no exclusion. On 2026-11-17 it measured 85.7% of lines and 76.0% of
branches, which is about 82% by Sonar's combined measure against a required
80%. That margin is thin: new frontend code needs tests, or the gate fails.
Rust is not measured for coverage at all. Do not read a passing gate as
evidence of Rust test coverage. Nor are the CI scripts in `.github/scripts`:
`sonar.coverage.exclusions` leaves them out of the code to cover, because
they run only in the workflow jobs that use them, with no coverage tool. Sonar
still analyses them for issues and hotspots.

Both workflows install the frontend's dependencies with
`npm ci --ignore-scripts`. The flag repeats what `ui/.npmrc` sets, so no
package install script runs even if that file changes. Source and tests name
bidirectional control characters with `\u` escapes, never as raw characters; a
frontend test scans for raw ones.

Check the current Sonar result and quality gate for each pull request. Do not
present a missing, empty, or failed analysis as proof that application code
passed.

## Maintenance and verification

- Third-party actions use verified full commit pins with release comments.
  Review vendor releases before updating them. A tool downloaded by a
  workflow, such as OSV-Scanner, is pinned by version and SHA-256 digest.
- Check YAML, the CodeRabbit schema, workflow syntax, and changed documentation.
  Run the frontend gates locally when `crates/omgcode-desktop/ui` changes.
  Verify CodeQL language selection for absent and newly introduced source.
- After publishing through a pull request, inspect the actual review and
  completed workflow results. Check the head commit and final exit statuses.
- Confirm the effective main rules through the GitHub API. Do not test direct
  push rejection by attempting to land an unreviewed commit on main.
- Keep the [testing standards](testing-standards.md) and this guide accurate as
  application checks change. These integrations do not replace runtime,
  sandbox, credential, or platform verification.

## References

- [CodeRabbit configuration](https://docs.coderabbit.ai/reference/configuration)
- [OSV-Scanner configuration](https://google.github.io/osv-scanner/configuration/)
- [Dependabot options](https://docs.github.com/en/code-security/dependabot/working-with-dependabot/dependabot-options-reference)
- [CodeQL workflow options](https://docs.github.com/en/code-security/reference/code-scanning/workflow-configuration-options)
- [Sonar GitHub setup](https://docs.sonarsource.com/sonarqube-cloud/getting-started/github)
- [Sonar analysis methods](https://docs.sonarsource.com/sonarqube-cloud/analyzing-source-code/automatic-analysis)
- [Sonar personal tokens](https://docs.sonarsource.com/sonarqube-cloud/managing-your-account/managing-tokens)
- [Dependabot workflow credentials](https://docs.github.com/en/code-security/reference/supply-chain-security/dependabot-on-actions)
- [Branch rules](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/available-rules-for-rulesets)
