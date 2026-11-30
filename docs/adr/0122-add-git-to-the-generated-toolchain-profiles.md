# 0122: Add Git to the generated toolchain profiles

- Status: Accepted
- Date: 2026-11-30

## Context

ADR-0103 generates toolchain profiles from installed Rust, C and C++, Java,
Python, Perl, Go, Node.js, .NET, and Ruby toolchains. Git is not one of them.
The command tool runs a program only through a recorded profile, and a profile
holds only the roots and `PATH` entries it lists. A model that wanted to run
`git` in a confined run therefore had no profile that carried it, and the
operator had to declare one by hand. The operator asked for Git to be added to
the generated list.

## Decision

1. **Git is a tenth family**, one detector in the registry of ADR-0103
   (`toolchain_discovery/git.rs`) and one table entry. The profile is named
   `git`, and `git-2` and so on for a second installation, as for every
   family.
2. **Windows.** An installation is a folder whose `cmd\git.exe` is Git's
   launcher: `Program Files\Git`, the per-user `AppData\Local\Programs\Git`,
   and any folder of that layout that a `PATH` entry leads to. A `PATH`
   directory that holds `git.exe` is traced back up to two levels to such a
   folder, so the `cmd`, `bin`, and `mingw64\bin` folders of Git for Windows,
   Scoop, MinGit, and GitHub Desktop all find their installation. The whole
   installation is the one read-only root, because `git.exe` finds its helpers,
   templates, and `etc\gitconfig` relative to itself. Only `cmd` goes on
   `PATH`, as Git's installer does by default; the Unix tools in `usr\bin` do
   not, because they would shadow `System32`'s `find` and `sort`.
3. **Linux.** An installation is the parent of the folder that holds `git`:
   `/usr`, `/usr/local`, and the real folder of a `git` on the operator's
   `PATH`. The `PATH` entry is the folder where `git` was found, which need not
   be called `bin`, and its parent is the root. Git's helpers and templates live
   under that prefix, and `/usr` is already part of every profile.
4. **Version, Windows only,** is the first `Git for Windows vX.Y.Z` heading in
   the installer's `ReleaseNotes.html`, read as a bounded text file and cut to
   digits and dots. Nothing is run, so there is no `git --version` probe.
5. **One variable.** Each proposal sets `GIT_TERMINAL_PROMPT=0`. A confined run
   has no terminal, so Git's own prompt for a credential there could only wait
   for an answer that nothing can give. The variable turns off that prompt and
   no more. It does not turn off a credential helper or an askpass program that
   Git is configured with; Git consults an askpass program before it checks this
   variable.
6. **A new note, `GitRemotes`,** says that runs are offline unless the trusted
   CLI passes `--network`, that `clone`, `fetch`, `pull`, and `push` fail, and
   that a configured credential helper or askpass program can still run.
7. **Not qualified.** No confined acceptance run was made with Git, so every
   proposal also carries the existing `NotQualified` note.

## Alternatives considered

- **Add Git to every other family's profile.** Rejected. It would widen every
  profile with a program most runs do not need, and the roots would differ by
  platform. A separate profile is assigned only where the operator wants it.
- **Put `usr\bin` on `PATH` on Windows.** Rejected for the reason in decision 2.
- **Run `git --version` for the version.** Rejected. Discovery starts no
  program, confined or not (ADR-0103).
- **Read `.gitconfig` or the repository to set `safe.directory`.** Rejected.
  Discovery reads no repository configuration.
- **Mark Git qualified.** Not done. It would claim an acceptance run that has
  not been made.

## Consequences

- The **Toolchain profiles** list gains a Git entry where Git is installed. On
  Windows, a per-user installation is a folder this account can change, so
  assigning its profile to a workspace asks for the container grant that
  ADR-0107 describes; `Program Files\Git` needs none.
- Git in a confined run is unverified. In particular, Git for Windows'
  `cmd\git.exe` launcher inside an AppContainer, and Git's ownership check of a
  repository under the container's token, were not run. Discovery itself was
  tested on fixture trees for both layouts, and run once on a Windows computer
  with Git for Windows 2.52.0, where it proposed `git` 2.52.0 rooted at
  `C:\Program Files\Git` with its `cmd` folder on `PATH`. On Ubuntu 24.04 under
  WSL the discovery tests passed, including the Unix-only case of a `git` found
  through `PATH`; discovery was not run against that machine's own folders.
- Git for Windows' `etc\gitconfig` names a credential helper. A run with no
  network usually does not reach it, because Git asks for a credential only after
  a remote answers, but `git credential fill` run directly can invoke it, and
  `GIT_TERMINAL_PROMPT=0` does not stop that.

## References

- [ADR-0103](0103-generate-toolchain-profiles-from-installed-toolchains.md)
- [ADR-0107](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md)
- [Command execution](../execution.md#generated-profiles)
