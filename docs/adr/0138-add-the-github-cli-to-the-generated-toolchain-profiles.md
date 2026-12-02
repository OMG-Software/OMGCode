# 0138: Add the GitHub CLI to the generated toolchain profiles

- Status: Accepted
- Date: 2026-12-02

## Context

ADR-0103 and ADR-0122 generate toolchain profiles for Rust, C and C++, Java,
Python, Perl, Go, Node.js, .NET, Ruby, and Git. A model asked to address the
review comments on a private GitHub pull request fetched the page, which
answered 404 without a sign-in, and then called the command tool with
`program: "gh"` under the `git` profile. The runner answered `program refused:
no profile PATH entry contains this program`, because no generated profile
carries `gh`. The operator asked for the GitHub CLI to be added to the
generated list.

## Decision

1. **The GitHub CLI is an eleventh family**, one detector in the registry of
   ADR-0103 (`toolchain_discovery/github_cli.rs`) and one table entry, listed
   after Git. The profile is named `gh`, and `gh-2` and so on for a second
   installation, as for every family. The family's wire name is `github_cli`
   and its label `GitHub CLI`.
2. **Where it looks.** On Windows, the installer's `Program Files\GitHub CLI`
   and any `PATH` folder that holds `gh.exe`, compared ignoring case, as
   Windows paths are, so one installation gives one proposal. On Linux,
   `/usr/bin`, `/usr/local/bin`, and any `PATH` folder that holds `gh`. A
   folder named `shims`, such as Scoop's or asdf's, is skipped on both, as
   the folder is named and before any link is followed: its `gh` only starts
   a program elsewhere, which the profile would not hold.
3. **One root beside the system part.** `gh` is one self-contained program
   that needs nothing beside it, so the folder that holds it is both the only
   root and the only `PATH` entry the detector adds. Every proposal also gets
   the system part of ADR-0103, `System32` on Windows and `/usr` on Linux, so
   a `gh` in `/usr/bin` or `/usr/local/bin` adds no root of its own.
4. **A linked `gh` is followed.** The runner resolves the program before it
   checks that its folder lies in a root, on both platforms, so every `gh`
   found on Linux, in a standard folder or on `PATH`, is proposed at the
   folder of the file it resolves to: `/usr/local/bin/gh` linked to
   `/opt/gh/bin/gh` gives `/opt/gh/bin`. On Windows only a `gh.exe` that is
   a symbolic link, such as one in winget's `Links` folder, is resolved, to
   its drive-letter form; other Windows folders are kept as found, as every
   detector keeps them. A link to a file of another name, or into a `shims`
   folder, is not proposed: the target's folder would hold no `gh` that the
   profile can start.
5. **No version.** Nothing is run, so there is no `gh --version` probe, and no
   installer writes a version file that discovery could read.
6. **Two variables.** Each proposal sets `GH_PROMPT_DISABLED=1`, because a
   confined run has no terminal to answer a prompt, and
   `GH_NO_UPDATE_NOTIFIER=1`, because the daily update check is a request to
   GitHub that an offline run cannot make. `gh help environment` documents both
   as taking any value.
7. **No token.** The profile records no `GH_TOKEN` or `GITHUB_TOKEN`, and
   discovery reads none of `gh`'s own configuration or sign-in. A profile
   holds setup values, never a secret.
8. **A new note, `GithubOffline`,** says that runs are offline unless the
   trusted CLI passes `--network`, that model runs never are, that commands
   that call GitHub, such as `gh pr view`, therefore fail, and that the profile
   records no GitHub token.
9. **Not qualified.** No confined acceptance run was made with `gh`, so every
   proposal also carries the existing `NotQualified` note.

## Alternatives considered

- **Root the installation's prefix, as Git does.** Rejected. Git finds its
  helpers and templates under its prefix; `gh` needs no file beside itself, so
  the narrower root is enough.
- **Run `gh --version` for the version.** Rejected. Discovery starts no
  program, confined or not (ADR-0103).
- **Pass the operator's token, or grant the folder that holds `gh`'s sign-in.**
  Rejected. It would put a GitHub credential, which can usually write to every
  repository the operator can, in reach of any command the model runs, and a
  profile is recorded as configuration, not as a secret.
- **Give model runs a network so that `gh` can reach GitHub.** Not part of this
  decision. Model runs are offline by design; changing that, or adding an
  authenticated read-only GitHub tool, needs its own decision.
- **Mark `gh` qualified.** Not done. It would claim an acceptance run that has
  not been made.

## Consequences

- The **Toolchain profiles** list gains a GitHub CLI entry where `gh` is
  installed. `Program Files\GitHub CLI` needs no container grant on Windows; a
  `gh` in a folder this account can change asks for the grant that ADR-0107
  describes when its profile is assigned.
- A model can now name `gh` in a command, but under the current execution
  contract that only helps with commands that do not call GitHub. Reading a
  pull request's review comments still fails: the run has no network and no
  sign-in. That outcome, observed in the session above, is unchanged.
- `gh` in a confined run is unverified. Discovery was tested on fixture trees
  for both layouts, and run once on a Windows computer with GitHub CLI 2.92.0
  installed by its MSI, whose folder is also on `PATH`. It proposed one `gh`,
  with no version, whose own root and `PATH` entry was `C:\Program Files\GitHub
  CLI` beside the system part, and the proposal met core's shape rules. A
  linked `gh` was tested on fixture trees only: Linux layouts, and a Windows
  layout with a Unix link, since the Windows test computer could not create
  a symbolic link.

## References

- [ADR-0103](0103-generate-toolchain-profiles-from-installed-toolchains.md)
- [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)
- [ADR-0122](0122-add-git-to-the-generated-toolchain-profiles.md)
- [Command execution](../execution.md#generated-profiles)
- `gh help environment` (GitHub CLI 2.92.0)
