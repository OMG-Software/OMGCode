# 0154: Propose a Rust installed without rustup

- Status: Accepted
- Date: 2026-12-14

## Context

ADR-0103 generates toolchain profiles from installed toolchains. Its Rust
detector reads only rustup toolchains: each folder under the rustup home's
`toolchains` (`RUSTUP_HOME`, or `~/.rustup`) that holds `bin/rustc`. On a
Fedora 45 host whose Rust came from the distribution's `rust` package
(`rust-1.100.0-1.fc45`), with `rustc` and `cargo` in `/usr/bin`, the standard
library in `/usr/lib/rustlib`, and no rustup home, discovery proposed no Rust
profile. The operator asked for it to be found. The C and C++ detector already
proposes a GCC or Clang in `/usr/bin`, `/usr/local/bin`, or a `PATH` entry.

## Decision

1. **On Linux, the Rust detector also proposes a Rust installed outside
   rustup** (`toolchain_discovery/rust.rs`). It looks for `rustc` in
   `/usr/bin`, `/usr/local/bin`, and the operator's `PATH` entries. Each is
   followed to the real folder of the file it resolves to, through the helper
   the GitHub CLI detector used (ADR-0138), now shared by both: the runner
   resolves a program before it checks its folder against the roots. Folders
   are proposed once each.
2. **An installation is the parent of that folder, and it must hold
   `lib/rustlib`.** Every complete Rust installation keeps its standard
   library there, beside `bin`: rustup toolchains, distribution packages, and
   the standalone installer's `/usr/local`. This leaves out rustup's proxies,
   which are not toolchains: `~/.cargo/bin` has no `lib/rustlib` beside it.
3. **A `rustc` that resolves to a file of another name is skipped.** Arch's
   `rustup` package links `/usr/bin/rustc` to `rustup`.
4. **A folder inside the rustup home is left to the rustup detector**, so a
   toolchain's `bin` on `PATH` is proposed once, as a qualified rustup
   toolchain. The home is compared as named and as resolved, because the
   folder is resolved: a `~/.rustup` that links elsewhere still counts.
5. **Shape.** The root is the installation and the `PATH` entry its `bin`;
   the system part is added as for every proposal, so a Rust in `/usr` adds
   nothing to it. No variable is set. It is named `rust`, as the first Rust
   on the host, and otherwise `rust-` and the installation's folder name,
   such as `rust-usr` or `rust-local`, after every rustup toolchain whatever
   the versions: the shared ordering lists such a fallback candidate after
   every other one of its base name, so a rustup toolchain keeps its name.
   Nothing
   is run and Fedora's package writes no version file, so these proposals
   have no version. Each carries the offline-dependencies note.
6. **Not qualified.** The Rust acceptance case
   (`rust_projects_build_test_and_run_confined`) passed once with
   `OMGCODE_ACCEPT_RUST=/usr` on Fedora 45 with `rust-1.100.0-1.fc45`, in a
   delegated user cgroup: the profile this detector proposes there. No other
   distribution and not the standalone installer were run, so each proposal
   still says it is not qualified, as Clang's do.
7. **Windows is unchanged.** It has no distribution package, and its
   standalone installer and the MSVC roots and variables such a toolchain
   needs are not covered here.

## Alternatives considered

- **Leave Rust to rustup only, and have the operator install rustup or
  declare a profile by hand.** Rejected: a distribution Rust is an ordinary
  way to install Rust on Linux, and the detector for C and C++ already finds
  distribution compilers.
- **Take a `rustc` on `PATH` without checking for `lib/rustlib`.** Rejected:
  `~/.cargo/bin/rustc`, a rustup proxy, would be proposed. Its root would be
  the cargo home, which can hold `credentials.toml`, and running it starts
  rustup, which reads `rust-toolchain.toml` from the project. ADR-0103 rejected
  proposing the proxies for both reasons.
- **Recognise a proxy by a `rustup` file beside `rustc`.** Rejected as the
  main test: a proxy folder need not hold `rustup`, and a missing
  `lib/rustlib` already rules out every folder that is not an installation.
- **Read the version from `rustc --version`.** Rejected: discovery runs no
  program (ADR-0103).
- **Add the folders that versioned Debian packages use, such as
  `/usr/lib/rust-1.80`.** Not done: their `/usr/bin` names carry the version
  (`rustc-1.80`). Such an installation is found when its own `bin` is on
  `PATH`.

## Consequences

- A Linux host with a distribution Rust gets a Rust proposal. On a
  rustup-only host nothing changes.
- A Rust in `/usr` gives a profile equal to the system part alone. Every
  profile already exposes `/usr`, so the proposal grants nothing that another
  proposal on that host would not; it names the toolchain for the command
  tool's `profile` parameter.
- Cargo in a confined run uses the run's private `HOME` as its home, as with
  a rustup toolchain.
- A Rust installed this way passed one confined acceptance run, on one
  distribution. Marking it qualified needs runs on the other packaged
  distributions and the standalone installer.

## References

- [ADR-0103](0103-generate-toolchain-profiles-from-installed-toolchains.md)
- [ADR-0122](0122-add-git-to-the-generated-toolchain-profiles.md)
- [ADR-0138](0138-add-the-github-cli-to-the-generated-toolchain-profiles.md)
- [Execution contract: generated profiles](../execution.md)
