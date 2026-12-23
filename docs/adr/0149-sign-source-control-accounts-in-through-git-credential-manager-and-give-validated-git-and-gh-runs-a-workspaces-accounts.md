# 0149: Sign source control accounts in through Git Credential Manager and give validated git and gh runs a workspace's accounts

- Status: Accepted; amended by [ADR-0181](0181-repair-every-sandbox-grant-at-once.md)
  and [ADR-0183](0183-choose-the-fetch-account-in-the-new-session-dialog.md)
- Date: 2026-12-09

## Context

The operator reported that the Review hosts page did not work and asked for
one place to add source control accounts that every Git operation uses:
model commands in a session, `gh`, and reviews. They asked to log in through
the browser instead of creating tokens by hand, and for the credential to work
inside the sandbox.

The code before this change had three gaps:

- A model command never had a network, except a `gh` bound to a `github`
  review host (ADR-0147). `git push`, `fetch`, `pull`, and `clone` could not
  reach any remote, whatever token was stored.
- Browser sign-in (ADR-0148) needed an OAuth app that each operator registered
  on GitHub, and it covered GitHub only.
- A token reached only one workspace profile's `gh`, through a per-profile
  binding, and a profile whose `PATH` held `git` was refused, which every
  generated Linux profile does.

The operator chose, when asked:

1. **Git Credential Manager (GCM)** for browser login. It ships with Git for
   Windows and already signs in to GitHub, GitLab.com, Bitbucket, and Azure
   DevOps through its own registered OAuth apps. No OMGCode app is
   registered.
2. **The token goes to git and gh runs in the sandbox**, accepting that a
   program in that sandbox could read it. The operator also asked that the
   token reach only genuine `git` and `gh` binaries, never a stand-in that
   could steal it.
3. **Several accounts per host, chosen per workspace.**

Other agent tools were compared. Local ones run `git` as the user with the
user's own login. GitHub's Copilot cloud agent puts a narrow, short-lived token
in its sandbox. Claude Code on the web keeps the token outside the sandbox
behind a Git proxy. A proxy was not chosen: on Windows an AppContainer cannot
reach a loopback listener without an administrator's exemption.

## Decision

### Accounts

1. **A source control account is a review host record** (ADR-0143). The
   journal events, the eight kinds, the endpoint rules, and the 16-record
   limit stay. The **Review hosts** page is removed. A **Source control** page
   in the `settings` window's **System** group replaces it, and the **Reviews**
   group keeps **Review skills** only.
2. **Several accounts may share a kind and endpoint.** Names stay unique. A
   GCM login is unique per kind, endpoint, and username. A review whose
   address matches more than one account is refused with
   `review_address_ambiguous`, because **New Review** has no account choice
   yet; the text says to remove the extra account.
3. **Two ways to add an account**, after choosing the provider from a list:
   - **Paste a token**: a token pasted once into a write-only field, as
     before, with an optional username for Git's HTTPS sign-in. Without a
     username, each kind has a default that its hosts document for tokens:
     `x-access-token` for GitHub, `oauth2` for GitLab, `x-token-auth` for
     Bitbucket, and an empty one for Azure DevOps.
   - **Log in with your browser** (the default): OMGCode runs GCM outside the
     sandbox, as the operator, after a native confirmation. GCM shows its own
     window, which offers the browser, a device code, or a token. An optional
     username asks GCM for a second account of a host it already holds a
     login for. OMGCode records the username GCM returns and **stores no copy
     of the token**: GCM keeps it, and refreshes it when it expires. The
     journal records `credential_manager: { username }` in place of a
     credential binding. The login waits up to 10 minutes, and **Cancel
     login** stops GCM. **Log in again** has GCM forget its saved credential
     for that username first, and stops if GCM reports that it could not
     (GCM reports success when it holds nothing to forget); on an account
     that held a pasted token it changes the account to a GCM login and
     deletes the token. **Set token** does the reverse and leaves GCM's
     credential alone, because the operator's own Git uses GCM's store too.
     A login with no username takes a login GCM already holds for the host
     without a window, and its confirmation says so. When core refuses to
     record a login that GCM finished, the error says that GCM kept it.
   - An account added by ADR-0148's GitHub sign-in keeps working and keeps
     **Sign in with GitHub again**. The page no longer offers a new GitHub
     sign-in, because it needs an OAuth app that the operator registers.
4. **A GCM account's token is read from GCM when it is used**: before a
   credentialed run, a review start, and a review turn. The request is
   non-interactive (`GCM_INTERACTIVE=never`), bounded to 30 seconds and 64
   KiB, and made without any OMGCode lock held. The operation then checks
   that the settings revision did not change while GCM was asked. A GCM
   failure stops the operation with its own code, such as `signin_required`
   or `credential_manager_unavailable`, and the model is told to ask the
   operator to log in again. There is no fallback to another token or to no
   token.

### Workspace selection

5. **A workspace selects accounts**, at most one per kind and endpoint:
   selecting a second account of the same host replaces the first, and the
   runs that used the first are withdrawn. Two control events, `source_control_account_selected` and
   `source_control_account_deselected`, record the choice. A selection ends
   without an event when its workspace is unregistered or its account
   removed. Selecting needs a native confirmation, because it gives the
   workspace's sandbox a credential; deselecting needs none. Each event
   advances the settings revision.
6. **ADR-0147's per-profile `gh` bindings end.** Their events still replay
   but change nothing, so an existing binding is dropped and the operator
   selects the account instead.

### Credentialed runs

7. **Only a model command whose program is `git` or `gh` by its bare name gets
   credentials**, and only when its workspace selects an account for the host
   it reaches. Every other program, and the trusted CLI `run`, gets none.
   - `git` gets them only for `push`, `fetch`, `pull`, `clone`, and
     `ls-remote`. Any other `git` command runs as before, offline and without
     a credential.
   - `gh` keeps ADR-0147's command rules and gets `GH_TOKEN` from the
     workspace's selected `github` account. The rule that refused a `PATH`
     holding `git` is replaced by item 8.
8. **Binary validation.** Before a credential is passed, the runner checks
   every program that can handle it:
   - **The program.** On Windows, `git` must be Git for Windows'
     `cmd\git.exe` launcher, and its `bin\git.exe` and
     `libexec\git-core\git-remote-https.exe` are checked too, in every one of
     `ucrt64` (x64 since Git for Windows 2.56), `mingw64` (x64 before it),
     and `clangarm64` (Arm64) that holds a `git.exe`, so whichever the
     launcher starts was checked. The HTTPS transport is the program that
     sends the token. On Linux, `git-remote-https` is followed through a
     link, as Debian ships it, and the folder that holds the link is checked
     too. `gh` is `gh.exe`.
     Each must carry a valid Authenticode signature that chains to a trusted
     root, from a pinned publisher: `Johannes Schindelin` for Git for
     Windows, `GitHub, Inc.` for `gh`, and `GitHub` or `Microsoft
     Corporation` for GCM, whose 2.7.0 release notes made Microsoft
     responsible for its releases.
   - **The folders.** The installation's folders and every folder on the
     run's `PATH` must be ones only administrators can change: owned by
     `SYSTEM`, `Administrators`, or `TrustedInstaller`, with no write,
     delete, or permission right for any other account, group, or package.
     Many of Git for Windows' DLLs are unsigned (35 of 83 in `mingw64\bin`
     on the machine where this was written), so the folder check is what
     protects them. A per-user installation, such as one in `AppData` or
     Scoop, is refused.
   - **On Linux** there is no signature check. The files, their folders, and
     every folder on the run's `PATH` must be owned by `root` and writable by
     no one else.
   - **GCM** is checked the same way before it is started, at sign-in and at
     each use.
   - **Git's version.** A `git` that passed, including the one `gh` would
     start, must report 2.31 or later. Older Git ignores the
     `GIT_CONFIG_COUNT` variables that carry item 9's settings without a
     word, so it would run the repository's hooks with the token in its
     environment. The runner reads the version by starting the checked
     program with `--version`, an empty environment, and a 10-second
     deadline, and only after every other check passed.
   - A failure refuses the run with `source_control_refused` and names the
     program's role and the check that failed, never a path. It never falls
     back to an unchecked binary.
9. **Git is told what it may run.** A credentialed `git` run's environment
   replaces every profile variable named `GIT_*`, `GCM_*`, `*_PROXY`,
   `CURL_*`, `SSL_*`, `LD_*`, or `HOME`-level Git configuration. It then adds
   command-scope configuration (`GIT_CONFIG_COUNT`), which overrides the
   repository:
   - an empty `credential.helper`, so no helper runs;
   - `core.hooksPath` naming a folder that cannot exist, so no hook runs;
   - `core.fsmonitor=false`;
   - `protocol.allow=never` with `protocol.https.allow=always`;
   - submodule recursion off for fetch, push, and pull;
   - automatic maintenance off;
   - for each selected account and each of its web roots,
     `http.<root>/.extraHeader` holding
     `Authorization: Basic base64(username:token)`, which is what Git itself
     sends for a credential. Git matches the header against the final URL,
     so a rewritten remote URL never receives it.

   `GIT_CONFIG_GLOBAL` names a file that cannot exist, so no global
   configuration is read; the sandbox's home folder is writable by every run.
   The installation's own system configuration is read, because only an
   administrator can change it.
10. **The repository's configuration is checked before the run.** The
    repository's `config` and `config.worktree` (and the common folder's,
    for a linked worktree) are parsed. The run is refused with
    `source_control_refused`, naming the key, when any key falls outside an
    allowlist: the `core` keys that set file handling, and `remote.*`,
    `branch.*`, `user.*`, `init.*`, `push.*`, `pull.*`, `fetch.*`,
    `extensions.*`, `color.*`, and `advice.*` keys that start no program and
    change no transport. `include`, `includeIf`, `http`, `credential`, `url`,
    `protocol`, `filter`, `alias`, `core.sshCommand`, `remote.*.proxy`,
    `remote.*.vcs`, and anything unknown are refused. A file that does not
    parse refuses the run. ADR-0158 extends the check to every repository
    Git could use for the run, not only the nearest `.git`.
11. **Git arguments.** The first argument must be the subcommand, so no global
    option such as `-c`, `--config-env`, `--exec-path`, or `--git-dir`
    reaches Git. A command that starts with an option and names a credentialed
    subcommand later is refused with `git_arguments_refused`, not run
    offline. Each subcommand then takes only the options listed for it,
    spelled in full, and every other option is refused, abbreviations
    included: Git accepts any unambiguous abbreviation of a long option, so
    `git clone --con=http.proxy=…` sets configuration, and `--recursive` is
    a synonym of `--recurse-submodules`. No listed option names a program
    for either side to run (`--upload-pack`, `--receive-pack`, `--exec`, or
    a `pull` merge strategy), signs, or names a template, configuration,
    another repository (`--reference`, `--bundle-uri`, `push --repo`), or a
    submodule to recurse into. The list records which options take a value,
    so the argument after `--branch` or `-o` is skipped as Git skips it,
    even when it is `--`. A remote given as a URL must use `https`, and no
    operand may use a `::` transport. A `host:path` operand is refused only in
    the repository position, so a refspec such as `HEAD:main` is accepted.
    `gh` keeps ADR-0147's rules, refused with `gh_arguments_refused`.
12. **Network and approval.** A credentialed run selects network access. The
    workspace's `task_network` preference must permit it, or the call is
    answered `source_control_network_disabled` before any approval. Its
    effective state is the most restrictive of the command state and
    `task_network`. The approval digest appends the accounts' names and
    identifiers, only for a credentialed run, so every other digest is
    unchanged. The approval review shows **Network** on and the account names,
    never a token.
13. **Runs alone.** A credentialed run starts only when no other run of its
    workspace is live, and no run of the workspace starts while one is live.
    Another run in the same container therefore cannot read a credentialed
    process's memory or environment while it runs. Both checks are made under
    the control lock that records the run's start, against the run journal.
    The Git worker (ADR-0133) does not record runs there, so it is not
    covered; it runs no program the model chooses.
14. **Output and records.** The token and each header value are replaced in the
    run's retained output, as ADR-0147 replaces a `gh` token, including a
    prefix that a truncation leaves. The run journal records the account names
    and identifiers, never a token. The run's watcher withdraws the run when
    the workspace no longer selects one of its accounts.

### Reviews

15. **Reviews use accounts.** **New Review** keeps matching the address to an
    account (item 2). A GCM account's REST requests send
    `Authorization: Bearer` for GitHub, GitLab, Bitbucket, and their
    self-hosted kinds, and Basic with the GCM username for the Azure DevOps
    kinds. A pasted token keeps its kind's scheme. The review texts that named
    **Settings > Reviews > Review hosts** now name **Settings > System >
    Source control**.

### Surfaces

16. **Desktop.** The `settings` window's commands
    `settings_bind_gh_token` and `settings_unbind_gh_token` become
    `settings_select_source_control_account` and
    `settings_deselect_source_control_account`, and
    `settings_log_in_source_control`, `settings_log_in_source_control_again`,
    and `settings_cancel_source_control_log_in` are added: 101 commands, 55
    of them in `settings`. `settings_add_review_host` and
    `settings_set_review_host_token` take an optional `username`. A
    workspace's page shows one switch per account under **Task network**, and
    the per-profile `gh` token select is removed.
17. **Trusted CLI.** `workspace gh-token-bind`, `gh-token-unbind`, and
    `gh-token-list` become `workspace account-select`, `account-deselect`,
    and `account-list`. `review-host log-in` logs an account in through GCM,
    and `review-host add` and `set-token` take `--username`.

## Alternatives considered

- **A credential proxy outside the sandbox.** The token would never enter the
  sandbox. On Windows an AppContainer cannot connect to a loopback listener
  unless an administrator exempts it, and a named-pipe Git transport would
  need its own protocol work. Rejected for now. It remains the stronger
  design.
- **OMGCode's own OAuth apps.** These need a registration with each provider,
  and Bitbucket and Azure DevOps need a secret or a Microsoft Entra app. The
  operator chose GCM.
- **Store a copy of a GCM account's token.** GitLab, Bitbucket, and Azure
  DevOps tokens from GCM expire within hours. A copy would need its own
  rotation, and GCM already refreshes them.
- **Give every program in the run the token.** This is wider than `git` and
  `gh` need. Rejected by the operator.
- **Trust a binary by its path alone.** A per-user installation can be
  replaced by any program running as the operator. The signature and folder
  checks make a swap need an administrator.
- **A list of refused `git` options.** Git accepts any unambiguous
  abbreviation of a long option and keeps synonyms such as `--recursive`, so
  a review found `--con=` and `--recursive` past the first list. Each
  subcommand now lists the options it takes instead.
- **Ignore the repository's configuration.** Git has no switch for that, and
  a URL-specific `http` key in the repository outranks a less specific
  command-scope key. An allowlist refuses those keys instead.

## Consequences

- With an account selected and `task_network` on, a model can push to,
  fetch from, pull from, and clone any repository the account reaches, and
  `gh` works as ADR-0147 allows. Under **Ask** each such command needs an
  approval.
- **The token is in the sandbox for those runs.** A program in that run, such
  as a filter that the operator's system configuration names, can read it. The
  hook, configuration, argument, and run-alone rules close the routes that
  were found; the list is reviewed, not proven complete.
- Malware running as the operator can read OMGCode's stored tokens and
  GCM's, as with any desktop program.
- GCM's GitHub token reaches every repository the account can. Revoke it on
  the provider's application settings page.
- A Git or `gh` release signed by a new publisher is refused until the pinned
  name changes. The error names the publisher found.
- Git DLLs found through the working folder are not checked. Git for Windows
  loads its own DLLs from its protected folder.
- Linux has no GCM in its usual packages, so browser login needs GCM to be
  installed in a root-owned folder. Token accounts work without it.
- No GCM sign-in, credentialed push, or `gh` run against a real host was
  observed when this was written. GCM's handling of two accounts of one host
  was not observed either. The binary checks pass for the Git for Windows,
  `gh`, and GCM installed in Program Files on the machine where this was
  written; the login and token tests use a stand-in GCM script, and no test
  gave a real program a token.
- Two accounts of one host cannot both be used for reviews (item 2).

## References

- [Pull request reviews](../reviews.md)
- [Execution contract](../execution.md)
- [Security coding rules](../security-coding-rules.md)
- [Desktop interface](../desktop-interface.md)
- ADR-0032, ADR-0063, ADR-0122, ADR-0138, ADR-0143, ADR-0147, ADR-0148
- Git documentation: `git-config` (`http.<url>.*`, `GIT_CONFIG_COUNT`,
  `GIT_CONFIG_GLOBAL`), `git-credential`, read December 2026.
- Git Credential Manager documentation: `GCM_INTERACTIVE`, read December 2026.
