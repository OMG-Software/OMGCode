# Changelog

Changes are recorded here before a release version is assigned.

## Unreleased

### Added

- DASA 2.2.0 and the project's own LOCAL controls replace CASA as the
  security baseline
  ([ADR-0179](docs/adr/0179-use-dasa-and-local-controls-as-the-security-baseline.md),
  [security baseline](docs/security/baseline.md)). No application code changed.
  - **Baseline.** The CASA guide moved to `docs/security/baseline.md`. It has
    one row for each of the 41 DASA requirements and 23 LOCAL controls, with
    its status, evidence, and how to verify it, and a map of the 48 CASA rows.
    It starts with 12 failures and 9 unknowns, among them unsigned releases and
    a bare-name load of `conpty.dll` on Windows.
  - **Gate.** `AGENTS.md`, the contributing guide, and the pull request
    template use the new security baseline gate. A gap no longer stops all
    feature work; a change may not make one worse.
  - **Checks.** A Security baseline workflow checks the baseline, scans the
    history for secrets, and inspects release builds for hardening. The
    Testing build inspects each build's original programs, not the packaged
    copies. Both show whether a signature is present and verify none.
- The App Defense Alliance's CASA 2.1.1, on OWASP ASVS 4.0.3, is the
  security minimum for all work
  ([ADR-0171](docs/adr/0171-adopt-casa-as-the-security-minimum.md),
  [CASA requirements](docs/security/baseline.md)).
  - **Requirements guide.** Each of CASA's 48 requirements is summarised
    with its ASVS reference, a status (Met, By design, Not applicable,
    Owner, or Gap), and the code or test that shows it, with a map from
    code areas to requirements and a list of owner duties. The
    specification is credited under CC BY-SA 4.0 and summarised, not
    copied.
  - **Gaps.** Five are recorded: no dependency vulnerability check
    (6.1.1), no minimum TLS version set in code (4.1.1), no test that
    certificate verification stays on (4.1.2), plain HTTP with a bound
    credential to a `localhost` package registry origin (4.1.1), and review
    host redirects that conflict with a stricter project rule's wording.
    They are fixed before further feature work. Plain HTTP on loopback model connections (4.1.1) is an
    exception the owner accepted, limited to literal loopback addresses.
  - **Rules.** Every change of any kind meets or exceeds the minimum. The
    person or agent raising a pull request checks it against the guide
    first and names the requirements it touches; review is a second line of
    defence. No change may lower a status, weaken named evidence, widen a
    "Not applicable" reason, add a way to turn a control off, or loosen a
    project security rule without the owner's decision first. A CASA
    failure blocks the change whatever its severity. `AGENTS.md`, a new
    `CONTRIBUTING.md`, the repository-checks, coding, and security guides,
    and the CodeRabbit guidelines link to it.
  - **Pull request template.** A new `.github/pull_request_template.md`
    has the required headings, a **CASA requirements this touches**
    section, and the author's check.
  - Documentation only; no application version is bumped.

- Version 0.108.2: every pull request checks both lockfiles for known
  vulnerabilities, which closes CASA gap G-1; requirement 6.1.1 is now Met
  ([ADR-0172](docs/adr/0172-check-the-lockfiles-for-known-vulnerabilities-with-osv-scanner.md),
  [repository checks](docs/repository-checks.md#dependency-audit)).
  - **Dependency audit workflow.** `.github/workflows/dependency-audit.yml`
    runs OSV-Scanner on `Cargo.lock` and the desktop frontend's
    `package-lock.json` for every pull request whatever its base, daily on
    `main`, on manual dispatch, and from the Testing build, whose publish job
    now needs a pass from the same run attempt, so retrying only a failed
    publish cannot reuse an earlier pass. Any advisory that is not a reviewed exception fails it,
    including RustSec's unmaintained-crate notices. The job has read-only
    contents permission and no secret, checks out without persisted
    credentials, and runs a release binary pinned by version and SHA-256
    digest that reads the lockfiles only. When a pull request changes the
    exceptions or the workflow, the job shows the diff in its summary and a
    warning. That pull request's own copies decide its result, so the
    reviewer checks those files directly; only the daily `main` scan and
    the `main` Testing build runs use merged files alone.
  - **Reviewed exceptions.** `osv-scanner.toml` lists each accepted
    advisory by ID with a reason and an expiry at most six months away. An
    entry may only record that an advisory is not exploitable in OMGCode;
    an exploitable advisory with no fix is a CASA gap or an owner decision.
    Six are listed, all ending on 2027-06-21: the unsound `glib` 0.18 iterator
    (RUSTSEC-2024-0429), which Tauri's GTK3 stack pins and whose API no
    crate in the tree names, and unmaintained notices for
    `proc-macro-error`, `zvariant`, `zbus_names`, `zvariant_derive`, and
    `chrono`, which no target builds.
  - **Fixed dependencies.** `url` 2.5.9 (RUSTSEC-2026-0592), `cookie`
    0.18.4 (RUSTSEC-2026-0594), and `serde_json` 1.0.157
    (RUSTSEC-2026-0649, RUSTSEC-2026-0650, and RUSTSEC-2026-0659), with
    `form_urlencoded` 1.2.3.
  - **Dependabot.** `.github/dependabot.yml` asks for security updates only
    for Cargo, npm, and GitHub Actions. Turning on Dependabot alerts and
    security updates in the repository settings is a new owner duty; both
    were off on 2026-12-21. Making the audit a required status check on
    `main` is another; the ruleset required no check on that date.
  - The coding rules, `AGENTS.md`, the documentation index, and the CASA
    guide's owner duties and code map name the audit and its exception
    rules.

- Version 0.110.0: the `main` window's status bar shows a session worktree's
  path to the right of its workspace
  ([desktop interface](docs/desktop-interface.md)). **Workspace** now names the
  workspace the worktree was made from; before, it showed the worktree's own
  folder. A session outside a worktree shows no **Worktree** text. Both
  folders are display text that `session_context` reads from the settings
  store.
  In a narrow window a long path ends in an ellipsis, and the approvals
  segment keeps its **Review** button in view.

- Version 0.109.2: a refused **Fetch origin first** says which source control
  account it used and what to check
  ([ADR-0183](docs/adr/0183-choose-a-workspaces-source-control-account-only-in-its-settings.md)).
  - When Git ran and failed, the error names the accounts the fetch had. When
    Git's English text shows that the host refused access or hides the
    repository, it says to check that an account is for origin's host, and the
    token's expiry, repository access, permission to read contents, and
    organization approval, or to turn on another account in the workspace's
    settings.
  - The security rules allow the `main` window to receive those account names,
    in this error only.
  - The help of **Source control accounts** on a workspace's page now names the
    new-session fetch, and the new-session dialog's help names that setting.
  - No fetch against a real host was observed.

- Version 0.109.0: one button repairs the sandbox access of every workspace,
  and a worktree's fetch accepts the notes VS Code keeps in a repository
  ([ADR-0181](docs/adr/0181-repair-every-sandbox-grant-at-once.md)).
  - **Repair sandbox access… (Windows).** A grant belongs to a folder, so each
    newly extracted copy of OMGCode lost the Git worker's, and creating a
    session worktree failed with `git_worker_not_granted`. The button, on the
    **Sandbox grants** page and on a workspace's **Git worker** line, removes
    the grants that no longer work and makes the ones that every workspace,
    session worktree, and Claude Code connection needs now. One native
    confirmation names every folder. The worktree error now points to it.
  - **Moved and deleted folders.** Revoking a grant finds a moved folder by
    its identity and removes the entry there, and records the grant on a
    deleted folder as revoked, on NTFS. Before, it stayed `revoking` and
    refused every run of the workspace.
  - **Fetch origin first.** A credentialed `git` or `gh` run no longer refuses
    a repository whose configuration holds `branch.*.github-pr-owner-number`,
    `branch.*.github-pr-base-branch`, `branch.*.vscode-merge-base`,
    `branch.*.gh-merge-base`, or `remote.*.github-pr-remote`; a `git` run also
    accepts `remote.*.gh-resolved`. Git reads none of them.
  - The Windows code was type-checked on Linux; its tests run only in CI, and
    no native dialog was observed.

- Version 0.108.0: saved memories that work with every model connection,
  a **Memories** page in the `settings` window, and a tool for models to
  propose memories that the operator approves
  ([ADR-0169](docs/adr/0169-save-memories-the-operator-approves-and-send-the-relevant-ones-with-each-request.md),
  [memories](docs/memories.md)).
  - **Store.** Core keeps `memories-v1/memories.json` in the private data
    root, written under a lock through a synced stage file. A memory is
    global or belongs to one workspace (a worktree shares its parent's), and
    has a revision, text of at most 2,048 bytes, **Enabled**, **Always
    send**, and its source. Changes check the revision (`memory_conflict`),
    a damaged file (an empty one included) is reported and never
    rewritten, reads take the same lock as writes (on Windows the private
    store now reports another handle's sharing violation as the Win32
    `ERROR_SHARING_VIOLATION`, so a held lock file is waited for), the
    store holds at most
    500, and a text with a known credential marker is refused. A failure
    while a change is published is `memory_store_unconfirmed`, never
    reported as nothing saved; the page reads again and does not repeat an
    add. Memories are ordered by change time as instants.
  - **Memories page.** In the **Chat** group: **Send saved memories with
    chat requests** and **Let models propose memories** switches, both on by
    default; **Add memory**; search and a scope filter; and **Edit**,
    **Disable** or **Enable**, and **Delete** per memory. Choosing **Global**
    shows that every workspace can receive the text. Rows show core's
    escaped text, the editor locks while a change is saved, and an editor
    whose memory changed keeps the draft until the operator chooses to save
    it over the change. Beside **Save** the editor shows core's escape of
    the draft and waits for it. Six settings-window commands carry it.
  - **Retrieval.** Before each chat turn, a local word match chooses up to
    12 enabled global and workspace memories, 8 KiB of text at most, with
    **Always send** ones first; a review session gets global ones only. They are sent as one untrusted user-level
    message after `AGENTS.md`, labelled as context, not instructions, and
    counted in the turn's context. The manifest records each one's id,
    revision, scope, and SHA-256, never the text, in version-3 journals
    only. The **Context** tab counts the **Always send** memories as their
    own part of the next turn's estimate. The runtime checks them before every request and ends the turn
    with `memories_withdrawn` when one changed, was disabled or deleted, its
    workspace was unregistered, or sending was switched off.
  - **Proposals.** Tool-enabled turns outside a review offer
    `memory_propose`. Every call needs a single-use approval of the exact
    text and scope, whatever the workspace's preferences, and the approvals
    window shows both and a **Memory** tile. Only an approved call saves the
    memory, and only while proposals are still on when it is saved; a save
    whose outcome is uncertain ends the turn. The tool schema is now 0.13.0
    and a request may list 13 tools.
  - Tested with Rust unit and integration tests and the UI's mock tests;
    the desktop crate and Windows only in CI. Nothing ran in the desktop
    application or with a real model. An older build refuses the action,
    approval, and session journals once they hold memory records, so rolling
    back is not supported.

- Version 0.107.0: a registered skill can be updated or reinstalled from a
  new copy of its folder, keeping its settings, and a `SKILL.md` may be up
  to 128 KiB
  ([ADR-0168](docs/adr/0168-update-a-skill-in-place-and-allow-a-128-kib-skill-md.md)).
  - **Update.** `omgcode skills update <name> <folder> --revision N` and an
    **Update…** button on each skill of the `settings` window's **Skills**
    and **Review skills** pages copy the folder with every import check,
    then replace the skill in one `skill_replaced` journal record. It keeps
    its place, its purpose, and its application and workspace settings, and
    the previous stored copy is deleted. The folder's name must be the
    skill's (`skill_name_mismatch`). Removing and importing again had lost
    every setting.
  - **Consent.** In the window, Rust opens a native folder dialog, and when
    any scope enables the skill, a native confirmation names the skill, the
    folder, and where it is enabled, and says it stays enabled.
  - **Withdrawal.** The skill gets a new identifier, so a turn that loaded
    the previous text ends with `skill_withdrawn`, and a review session
    bound to it can no longer run a turn.
  - **Size.** A `SKILL.md` may be 128 KiB, body included; it was 64 KiB with
    a 32 KiB body. The separate body bound and its `body_too_large` code are
    gone. One request carries at most 256 KiB of skill bodies, up from
    64 KiB.
  - Replacing or removing a skill also drops the enablement-change count
    kept in memory for its previous identifier, which no recheck reads
    again; removal had kept it, and replay rebuilt it.
  - An earlier version refuses a control journal that records an update or
    a `SKILL.md` larger than 64 KiB.
  - Core, CLI, and desktop service tests cover the update, its refusals,
    replay, withdrawal, and the new bounds. The `omgcode-desktop` crate was
    not built locally, which lacks the WebKitGTK development packages; CI
    runs it. The frontend checks ran locally in a Node container. No update
    was made from the running desktop.

### Changed

- Version 0.110.1: dependency updates. All three remaining dependency audit
  exceptions end, and a native confirmation on Linux shows its text exactly.
  - **Fixed: `%` in a Linux confirmation.** `rfd` 0.17 gave a message to GTK as
    a format string, so a `%` in a folder name could garble the text the
    operator confirms, or crash the desktop. `rfd` 0.18 shows it as given.
    Windows was not affected.
  - **Desktop.** Tauri 2.12.6 to 2.13.1, `tauri-build` 2.7.5 to 2.8.1, `rfd`
    0.17.2 to 0.18.0, and `glib` 0.18.5 to 0.22.11. They move together,
    because Tauri 2.13 uses `gtk` 0.19. Linux still uses GTK 3 and WebKitGTK
    4.1.
  - **Core.** `rusqlite` 0.43.0 to 0.44.0, which bundles SQLite 3.55.0 instead
    of 3.54.1; `saphyr-parser` 0.3.4 to 0.4.1; and every other crate to its
    newest compatible version.
  - **Audit exceptions.** `osv-scanner.toml` drops RUSTSEC-2024-0429 (`glib`
    0.18), RUSTSEC-2024-0370 (`proc-macro-error`), and RUSTSEC-2026-0543
    (`chrono`), because the crates left `Cargo.lock`. None remains.
  - **Lockfile.** `Cargo.lock` goes from 622 to 577 packages. Six names join,
    none with a build script: `async-channel`, `concurrent-queue`,
    `event-listener`, `event-listener-strategy`, and `parking` through Tao,
    and `objc2-uniform-type-identifiers`, which only macOS would build.
  - **Frontend.** `@tauri-apps/api` 2.13.0, `@tauri-apps/cli` 2.13.1,
    TypeScript 7.1.2, Vite 8.4.5, Vitest and its coverage provider 5.1.2,
    jsdom 31.3.0, and Biome 2.6.12, which formats short union types on one
    line and adds seven warnings about the order of CSS rules.
  - **CI actions.** `setup-node` 7.2.0, `codeql-action` 4.39.7, which fixes
    GHSA-r4rr-x8p7-qv2x, and `sonarqube-scan-action` 9.0.0.
  - **Not updated.** `windows` and `windows-sys` stay at 0.62.2 and 0.61.2, the
    versions Tauri and `rfd` use.
  - **Observed.** On Fedora 45 the release desktop started in a headless
    Wayland session and drew its `main` and `settings` windows. No native
    dialog was opened, and nothing was run on Windows.
- A pull request fails the dependency audit only for an advisory it brings in.
  One that its base branch already has is a warning. The daily scan of `main`
  and the scan before a Testing build publishes still fail on every advisory
  without a reviewed exception
  ([ADR-0182](docs/adr/0182-fail-a-pull-request-only-for-the-advisories-it-brings-in.md)).
  No application code changed.
- Version 0.108.4: the Linux credential store moves from `secret-service`
  5.2 and zbus 5.19 to `secret-service` 6.0.0 and zbus 6.8.0, which ends
  three dependency audit exceptions
  ([ADR-0175](docs/adr/0175-move-the-linux-secret-service-store-to-zbus-6.md)).
  - **Runtime.** zbus 6 has no blocking API. The store's direct Secret
    Service calls now run through `zbus::block_on` on zbus's own runtime,
    zruntime, which `secret-service`'s blocking API also uses. The `tokio`
    feature is off for both crates: with it, a call from a thread with no
    Tokio runtime fails, and `zbus::block_on` would share one static Tokio
    runtime across callers.
  - **Unchanged guarantees.** Items keep the same attributes and label, the
    pending marker, and the three-step create; secrets cross the bus only in
    the encrypted DH session; `Collections` is read before `OpenSession`;
    a locked collection is reported, never unlocked; every returned prompt
    is dismissed, never run; and nothing falls back to plaintext.
    `secret-service` 6.0.0 still runs prompts in its own `create_item` and
    `Item::delete`, so those stay direct calls.
  - **Audit exceptions.** `osv-scanner.toml` drops RUSTSEC-2026-0370,
    RUSTSEC-2026-0371, and RUSTSEC-2026-0372 (the unmaintained standalone
    `zvariant`, `zbus_names`, and `zvariant_derive`, merged into zbus 6).
    Three exceptions remain.
  - **Lockfile.** Fourteen packages leave, including `zvariant`,
    `zbus_names`, `enumflags2`, and `async-broadcast`; `zruntime`, `zocket`,
    and `zbus_utils` (MIT, from the zbus project, no build script) join,
    with `windows-sys` and `windows-link` 0.101 that only Windows reaches.
  - **Tests.** The mock Secret Service for the prompt-refusal tests runs on
    the test thread's zruntime over a standard socket pair, so the Tokio test
    dependency is gone; zbus's test features are now `p2p` and `service`.
    The Linux credential tests passed against the local gnome-keyring and in
    CI against the real Secret Service.

### Fixed

- Version 0.109.1: **Repair sandbox access…** plans only what it can finish
  ([ADR-0181](docs/adr/0181-repair-every-sandbox-grant-at-once.md)).
  - A workspace's package cache root is granted too. Without it every run was
    refused while the repair said that all was in place.
  - Planning applies core's own grant rules, so an active grant that could not
    be made again, for example while a Claude Code sign-in folder is not where
    it was recorded, is named with the reason and no longer revoked.
  - The same holds while a workspace's folder is not where it was recorded, for
    example on a drive that is not connected.
  - The confirmation names an unfinished grant that is removed and cannot be
    made again, with the reason, instead of listing its folder as left alone.
  - A Claude Code connection keeps its grants while a workspace's grant that
    stays would refuse the new ones, or if two of its roles name one folder.
  - Near the limit of 32 grants, no grant is promised a place that another one
    keeps, and a folder that another planned grant reaches takes no place.
  - A missing `omgcode` program beside the desktop application is reported.
  - The planning was tested on Linux with scripted access checks. No native
    dialog was observed.
  - The frontend test that draws the longest comparison has a 30-second limit,
    because it took longer than the default five seconds in CI.

- Version 0.108.8: on Windows, a library loaded by name comes only from the
  system folder
  ([ADR-0180](docs/adr/0180-search-only-the-system-folder-for-libraries-loaded-by-name.md)).
  Starting a terminal could load a `conpty.dll` that someone had placed beside
  the program, in the current folder, or on `PATH`, and run it inside OMGCode.
  Both programs now set the limit before anything else, and each terminal start
  sets it again. DASA-1.5.2 moves from FAIL to UNKNOWN: the libraries that the
  programs import themselves have not been checked.
- Version 0.108.7: a registry credential is never sent over plain HTTP, and a
  package registry origin uses plain HTTP only to a literal loopback address
  ([ADR-0178](docs/adr/0178-send-no-registry-credential-over-plain-http.md)).
  This closes CASA gap G-5, the last open gap of 4.1.1, which is now Met.
  - **Credentials.** `workspace package-credential-set` refuses an origin
    that is not `https`, even `http://127.0.0.1`, before anything is stored
    or recorded. A binding on an `http` origin that an earlier version
    recorded still replays but is never read: `packages fetch` refuses
    before its start record and before it opens the credential store, sends
    nothing, and names the credential identifier and
    `package-credential-remove`, which still accepts the origin. A bound
    `http://localhost` origin gets this error, not only the generic `http`
    refusal.
  - **Origins.** A new `http` origin must name `127.0.0.1` or `[::1]`.
    `localhost`, any other name, another loopback address, and an
    IPv4-mapped address are refused. A profile recorded earlier with
    `http://localhost` still opens, cannot be declared again, and its fetch
    is refused before a name is resolved. `https` origins are unchanged, and
    exception E-1 for loopback model connections is not widened.
  - **Tests.** The core package tests that check the `Authorization` header
    on a plain-HTTP loopback fixture opt in through a `cfg(test)`-only,
    per-thread switch that a shipped build does not have; every other test
    sees the shipped rule. The CLI credential workflow now binds to `https`
    origins and checks the `http` and `localhost` refusals; it no longer
    checks the header on the wire.
  - Only the Linux core and CLI tests ran locally, against a real Secret
    Service. Windows and the desktop crate are left to CI.

- Version 0.108.6: the review host client follows no redirect, not even one
  within the host's recorded REST origin, which closes CASA gap G-6
  ([ADR-0177](docs/adr/0177-follow-no-review-host-redirect.md)).
  - Every `3xx` answer fails the request with `review_host_redirect` before
    a second request is sent and before its body is read, also one with no
    `Location`. The refusal still names another origin, a target with
    credentials, a target within the origin, or no usable target. Before, a
    redirect within the origin was followed at most twice, with the token,
    which the [security rules](docs/security-coding-rules.md#pull-request-reviews)
    forbid.
  - Bitbucket Cloud's changed files come from the repository diffstat of the
    head commit against the base commit, `topic=false`, asked in the source
    repository. The pull request's own `diffstat` is documented only as a
    redirect to a repository diffstat. The list is now read at the same
    commits as the versions. For a merged pull request it can differ from
    the host's own list; for an open one or a fork that is unverified. No
    adapter has run against a real host.
  - A repository that the host answers with a redirect, such as a renamed
    one, now fails with `review_host_redirect`; give its new address.
- Version 0.108.5: every HTTPS client in core negotiates TLS 1.2 or later,
  and a test shows each one refuses an untrusted certificate, closing CASA
  gaps G-2 and G-4
  ([ADR-0176](docs/adr/0176-start-every-http-client-from-one-builder-with-a-tls-1-2-floor.md),
  [CASA requirements](docs/security/baseline.md)).
  - **One builder.** The chat, model list, ChatGPT sign-in, GitHub device
    flow, web fetch, update check, package fetch, and review host clients
    all start from `omgcode_core::http_client::builder`, which sets TLS 1.2
    as the minimum. Five of the eight had no minimum before, so the
    system's TLS policy alone decided. With `native-tls` the floor reaches
    OpenSSL's minimum protocol version on Linux and SChannel's enabled
    protocols on Windows.
  - **A lint.** A workspace `clippy.toml` refuses `reqwest::Client::builder`,
    `Client::new`, `reqwest::get`, and the builder methods that change the
    TLS versions, turn off certificate or host name verification, or install
    a preconfigured TLS backend anywhere but the shared builder. The
    workspace manifest denies `clippy::disallowed_methods`, so the list
    fails any Clippy run, not only one with `-D warnings`.
  - **Tests.** A loopback TLS fixture with a self-signed certificate
    records each client's ClientHello and the handshake. Each client's test
    asserts that it refuses the certificate and offers TLS 1.2 or later
    only; the review host test covers every host kind. A control test that
    trusts the fixture gets its reply. The certificate and its RSA key are
    made in memory when the tests run, so no private key is committed.
    `native-tls` 0.2.18, already in the tree through reqwest, and `rcgen`
    0.14 with its `aws_lc_rs` backend are dev-dependencies of
    `omgcode-core`; `aws-lc-sys` compiles C code in the test build.
  - **Limits.** A test against a TLS 1.1-only server was not added: OpenSSL
    on the test systems and Windows Server 2025 refuse TLS 1.0 and 1.1
    whatever the client's minimum, so it would pass without the floor. The
    builder test and the lint hold the floor. CASA 4.1.2 is now Met. 4.1.1
    stays a gap only for plain-HTTP package origins on loopback (G-5), which
    this change does not fix; loopback model connections stay the owner's
    accepted exception E-1, unchanged. The tests ran on Linux; SChannel runs
    only in Windows CI.

- Version 0.108.1: a folder recorded on a Linux btrfs subvolume is no longer
  reported as changed after a reboot gives the subvolume another device
  number
  ([ADR-0170](docs/adr/0170-match-a-recorded-linux-folder-by-filesystem-id-across-a-reboot.md)).
  - On Fedora, whose `/home` and `/` are btrfs subvolumes, a Claude Code
    connection's sign-in folder came back from a reboot with device 52
    instead of 55, the same inode, and the same creation time. Creating a
    session then failed with `container grant refused: a Claude Code
    connection's sign-in folder changed since it was recorded`. Toolchain
    profiles, granted folders, and workspaces on btrfs were affected in the
    same way.
  - A folder record now also stores the filesystem's `statfs` `f_fsid`,
    which btrfs derives from the filesystem UUID and subvolume. When both
    records have it, different IDs are different volumes, and equal IDs
    accept a changed device number only at the same recorded path. Native
    handle checks take the live device number for such a record once its
    path, filesystem ID, file identifier, and creation time match, refuse a
    folder whose filesystem ID changed even under the same device number,
    and still require that device and file identifier of the opened handle.
    Binding a workspace's checkpoint folder compares it with the workspace
    as it is now, filesystem ID included.
  - Records written before 0.108.1 have no filesystem ID and still need an
    equal device number. A Claude Code connection whose sign-in folder is
    already refused has to be removed and added again once.
  - Checkpoint manifests still compare device numbers, so a checkpoint in a
    workspace on btrfs can still be refused after such a reboot.
  - **No rollback to 0.108.0 on Linux.** Once 0.108.1 records any folder on a
    filesystem that reports an ID, the control journal holds a
    `volume_key`, which 0.108.0 refuses as an unknown field, so 0.108.0
    cannot open that data folder. A run journal with a run that recorded a
    package cache root there, and a Claude Code turn record that names such
    a folder, are refused the same way, pending run cleanup included.
    Windows records never carry the field.
- Version 0.105.2: a Claude Code turn no longer fails with
  `claude_code_lockdown` under Claude Code 2.1.345
  ([ADR-0109](docs/adr/0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md)).
  - That version loads a fifth built-in plugin, `cc-plugin-verbs`, even with
    `--setting-sources ""`. Each turn's settings switched off only the four
    plugins of 2.1.325, so the init report listed a plugin and the lockdown
    check ended every turn, in a worktree session or not.
  - Each turn's settings now switch `cc-plugin-verbs` off too. The lockdown
    check is unchanged and still refuses any plugin the list misses.
  - Reproduced with the real `claude` 2.1.345, signed out, with the turn's
    arguments and a stand-in MCP server: the init report listed
    `cc-plugin-verbs@builtin` before the change and no plugin after it. A
    unit test checks the turn settings. No signed-in turn was run.
  - A `claude_code_lockdown` failure now names the check that failed and,
    when it is a short identifier, what the init report named, such as
    `Failed check: a plugin is loaded: cc-plugin-verbs`
    ([ADR-0166](docs/adr/0166-name-the-failed-lockdown-check.md)). The
    failure had discarded both, so this one first looked like a worktree
    fault. A tool name the model chose is never shown, and the journal
    still records only the code.

- Version 0.105.1: creating a session worktree no longer fails with
  `git_refused` in a repository whose `.git/objects/info/alternates` is an
  empty file
  ([ADR-0165](docs/adr/0165-accept-an-empty-alternates-file.md)).
  - Claude Code's sandbox leaves that empty file in a repository's `.git`.
    The layout checks refused any `alternates` file, so the worktree add,
    the model's Git reads and writes, and the Git tab refused the repository,
    and **Diff** answered `unavailable`.
  - An empty regular file names no other object store and is now accepted.
    A link, a hard link, or a file with any content is still refused.
  - Reproduced with a copy of the affected repository's `.git`: the confined
    session worktree creation failed before the change and succeeded after
    it. Unit tests cover the reader, the worktree add, and the diff.
  - In the `settings` window, the **Git commit identity** card moved from
    **Chat defaults** to **Source control**, after the account cards, and
    is no longer nested inside a second card in the setup guide.
  - In the **New session** dialog, **Create a worktree** and **Fetch origin
    first** each show the box at the left edge with the label on one line
    beside it. A dialog rule had stretched each box across the dialog and
    squeezed its label into a narrow wrapped column. The help text is
    smaller and indented under the labels.

- Version 0.103.1: on Linux the desktop windows show the OMGCode icon in the
  task bar and title bar
  ([ADR-0163](docs/adr/0163-name-the-gtk-program-after-the-application-identifier.md)).
  - On KDE Plasma under Wayland they showed a generic icon. The compositor
    finds a window's icon through the desktop entry named by its app_id,
    which GTK takes from the program name. That name was the executable's,
    `omgcode-desktop`. The packaged entry is
    `org.omg-software.omgcode.desktop`.
  - The shell now names the GTK program after the Tauri identifier,
    `org.omg-software.omgcode`, before GTK starts. The X11 `WM_CLASS`
    instance changes the same way. `glib` 0.18.5, which `gtk` already links,
    is now a direct Linux-only dependency; no crate is added.
  - A unit test requires the program name, the packaged entry's name and
    `Icon`, and the packaging scripts' `APP_ID` to equal the identifier.
  - On Fedora 45 with Plasma 6.8.4 under Wayland, KWin matched a release
    build's windows to `org.omg-software.omgcode`; the unfixed 0.103.0
    package's windows matched `omgcode-desktop`. X11 and other compositors
    were not tested.
  - A build run from a source tree has no installed entry and still shows a
    generic icon on Wayland. Windows is unchanged.

- Version 0.102.1: a Linux credential operation no longer makes
  gnome-keyring abort
  ([ADR-0161](docs/adr/0161-read-the-secret-service-before-opening-a-session.md)).
  The fault affected Linux only.
  - Each operation opened a new bus connection whose first call to the
    Secret Service was a DH `OpenSession`. gnome-keyring creates the
    caller's record from a high-priority idle and expects it to run before
    the call. GLib can run the call first. The daemon then failed
    `gkd_secret_service_get_pkcs11_session: assertion 'client' failed` and
    died with `SIGTRAP`. Parallel credential tests did this in four CI runs
    on 2026-12-15. After that, the packaged daemon with a locked collection
    took over, and 36 to 85 tests failed.
  - Now each connection first reads the service's `Collections` property,
    which needs no record, and opens the session after the reply.
  - CI starts the daemon through a transient D-Bus activation file. After a
    daemon ends, the next call starts an unlocked one, not the packaged
    locked one. The start script kills its first daemon and requires an
    unlocked replacement. Its own checks use one connection that reads
    `Collections` first, as the credential code does. The diagnostics step
    runs after every Linux job and warns, after a success, when a daemon
    ended during the tests. It counts the exits and the daemons the bus
    started, but not the start script's own kill.
  - A new stop script runs when that setup fails and as the last step of
    every Linux job. It puts back the activation file that was there before,
    or removes the job's own, unless another process changed it since. It
    reloads the bus in every case. It then stops each daemon the job started,
    matched by PID and start time: `SIGTERM`, then `SIGKILL` after 5
    seconds, then up to 2 more seconds to exit.
  - These scripts ran on a private test bus with a scratch keyring:
    - The stop script restored an earlier file and removed a new one.
    - After a failed setup, it stopped the daemon.
    - It left a file that another process had changed.
    - A daemon that ignored `SIGTERM` received `SIGKILL` after 5 seconds.
    - It left a process whose start time differed from the record.
    - A second run changed nothing.
    - A bus monitor showed that each check connection read `Collections`
      before `ReadAlias`.
    - The previous scripts failed the call-order, start-time, and diagnostics
      checks.
  - Sonar no longer counts `.github/scripts` as code to cover. Those scripts
    run only in CI jobs, with no coverage tool, and the Python check helper
    otherwise failed the 80% new-code coverage gate with 46 uncovered lines.
    Sonar still analyses them for issues and hotspots.
  - Tests:
    - A new mock-service test requires the property read before
      `OpenSession`. It failed on the unfixed code.
    - Locally, with gnome-keyring 51.1 and the credential unit tests of both
      crates run together in a loop, the unfixed code crashed the daemon in
      rounds 1 and 10. The fixed code ran three runs of 40 rounds without a
      crash.
    - A daemon killed with `SIGTRAP` during those tests was replaced 2.5 ms
      later; only the calls in flight failed.
    - No CI run has yet shown a crash and its replacement.
- Version 0.101.13: a closed review session runs no text-only turn, and the
  CLI's JSON output escapes C1 controls, DEL, and bidirectional or zero-width
  characters. A turn of a review whose control record was closed, but whose
  journal never recorded `review.closed` (host removed in the trusted CLI, a
  `HostChanged` close, a skipped desktop write), ran as a text-only turn,
  including pre-turn compaction and a provider request. It now fails with
  `review_closed` before either, on the desktop and CLI paths, which share
  `run_chat_turn_with_clients`. The check runs before the platform's
  tool-support test, so it also holds where model tools are unsupported, and
  again just before and after pre-turn compaction, since a review can close
  after the tool mode was chosen; closing then cancels and joins the turn.
  `print_json` and the CLI error path used plain
  `serde_json`, which escapes only U+0000 to U+001F, so U+009B and similar
  reached the terminal raw despite the documented guarantee; they now use a
  formatter that escapes every control and core's hidden-format characters.
  New tests: `a_review_closed_in_the_store_only_runs_no_turn_and_sends_no_request`
  (failed before the fix: the turn went on to `skill_withdrawn`),
  `the_check_before_the_first_request_sees_a_review_closed_meanwhile`, the CLI
  formatter unit test, and `skill_text_with_c1_del_bidi_and_zero_width_characters_is_escaped_in_stdout`
  (failed before the fix with a raw U+009B on stdout).
  The Windows path and a real provider were not run.
- Version 0.101.11: two stale limit texts are corrected.
  - The context and instruction contracts said prompt assembly allows 640
    history messages. The limit has been 2,384 since ADR-0129: 384 plus two
    for each of the 1,000 tool calls a turn may be allowed. A turn at the
    500-call default (ADR-0150) keeps 1,384 for history. They now say 2,384.
  - A provider response over its read's byte limit failed with "local model
    response exceeds 1 MiB". The same error also covers an 8 MiB stream, a
    4 MiB model list, a Claude Code reply, and hosted connections. It now
    says "model response exceeds its size limit". Error codes such as
    `response_too_large` are unchanged.
  - A unit test that the message names no fixed size failed on the unfixed
    code.
- Version 0.101.10: the web fetch text clean-up and host rules now match their
  documented contract ([ADR-0098](docs/adr/0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md)).
  - `sanitize_text` kept U+061C (Arabic letter mark) and other invisible
    format characters; it now removes every character `is_hidden_format`
    lists, the one predicate the model-text checks use, and keeps `\n` and
    `\t`. U+2028, U+2029, the soft hyphen, variation selectors and tag
    characters are therefore removed from fetched text too.
  - `https://localhost../`, `https://printer.local../`, `https://intranet../`
    and `https://127.0.0.1../` passed the URL policy, because only one
    trailing dot was removed and the URL parser keeps the empty label inside
    a domain. A name with any other empty label is now refused (`IpLiteral`
    when its last label is digits, otherwise `LocalName`). The resolver's
    global-address pin already blocked these.
  - The bare `home.arpa` (and `local`, `internal` and the other listed
    suffixes) passed because only `.suffix` endings were matched; it is now
    refused, as the host allowlist already did.
  - The new tests for the sanitiser, the `..` forms and `home.arpa` failed on
    the unfixed code. Not verified: a fetch against a live host.
- Version 0.101.9: three control-store faults. Two affect every platform and
  one is Windows behaviour whose selection logic is platform-neutral.
  - Unassigning or removing a toolchain profile selected a granted folder's
    own read-execute container grant when the folder equalled or held a
    profile root, and revoked it, so the folder's `execute` access lost its
    native grant (ADR-0118 says a folder change revokes only the grant it
    owns). Folder-owned grants are no longer selected. The new test
    `a_granted_folders_grant_is_not_released_with_a_profile` failed before
    the change on Linux, where grant records are made without ACL changes;
    no real Windows ACL revocation was run.
  - `ControlStore::evaluate` (the CLI `check`) audited the unscoped request
    workspace while deciding on the scope's owner, so a review scope or a
    granted-folder target returned `inconsistent enabled policy audit`
    instead of its decision. The audit now records the owning workspace or
    review, and replay accepts an open review as a target; existing journals
    replay unchanged. The new review and folder tests failed before the
    change. `an_open_review_keeps_a_closing_slot_in_a_full_journal` filled
    nothing because its first audit failed; it now asserts the first audit
    succeeds and that filling stops at `LimitReached`.
  - Approving a pending approval, with or without the writers-stopped
    acknowledgement, after a settings change was accepted although
    consuming it was refused, against `docs/workspace-permissions.md`. It is
    now refused with the consumption's error; a denial stays possible so a
    stale request can be cleared. The new test
    `approving_after_a_settings_change_is_refused` failed before the change.
  - Not verified: Windows, the desktop UI, and clippy beyond the commands
    listed in the pull request.

- Version 0.101.8: Linux binary trust refuses a group-writable object, and
  the browser launcher no longer receives a terminal Ctrl-C.
  - The Linux administrator-protection check accepted a root-owned file or
    folder with the group-write bit when its group was root (gid 0), so a
    `0775 root:root` Git, `gh`, install folder, ancestor, or `PATH` folder was
    trusted although the documented rule is root-owned and writable by no one
    else. Any group write is now refused. A new unit test of the owner and
    mode rule (`0o775` and `0o770` refused, `0o755` accepted) is new; it could
    not run against the unfixed code because the rule had no testable
    function. The check was not run against a real `0775 root:root` folder
    (tests cannot chown to root).
  - The Linux `xdg-open` launch did not start a process group of its own, so
    Ctrl-C during a CLI sign-in reached `xdg-open` and any browser it started
    in the terminal's foreground group. It now uses `process_group(0)`, and
    its reaper thread is started with a builder that tolerates a failed
    start instead of panicking; when no thread can start, the launch waits up
    to two seconds for the launcher, so one that exits is not left as a
    zombie, and leaves one still running alone rather than killing it (it may
    be the browser), holding it so that a later launch reaps it once it has
    exited and the next reaper thread that starts waits for it. At most four
    are held or reserved: a launch reserves its slot under the same lock as
    the check, so concurrent launches cannot exceed it, and past that a
    launch is refused with `Busy` before it starts anything. When no thread can start and no launch follows, an exited held
    launcher stays a zombie until OMGCode exits, an accepted cost. New tests check that a harmless program spawned through
    the same command builder leads its own group, that a launcher is reaped
    when the reaper thread cannot start (which failed without that wait), and
    that one that keeps running neither holds the launch nor is killed, and
    that a held launcher is reaped by a later sweep once it exits, that a full
    held list refuses the launch, that admission reserves its slot
    atomically, and that a later reaper thread adopts the
    held launchers. The
    real
    `xdg-open` and a real Ctrl-C were not exercised.

- Version 0.101.7: **Open with** no longer offers an installed application
  whose `Exec` line would put the file's path into shell code
  ([ADR-0159](docs/adr/0159-refuse-desktop-entries-that-put-the-file-path-into-shell-code.md)).
  `Exec=sh -c "editor %f"` expanded to a script holding the raw path, so a
  workspace file named like `a$(touch x).txt` ran code as the operator outside
  the sandbox once they confirmed that application. An entry is now left out
  when a file code is inside a quoted argument or follows a shell, interpreter,
  or launcher such as `env`; `editor --file=%f`, `editor %f`, and a quoted
  program path still work. The new test listing entries failed on the unfixed
  code (it offered all nine hostile entries). Only fixture entries on Linux
  were tested; no real application or Windows was.

- Version 0.101.6: a search hit beyond the first loaded transcript page no
  longer highlights an unrelated reply, and a session action, send, or cancel
  that finishes after the operator opened another session no longer redraws or
  reports into the open one. Opening a hit now reads pages until its entry is
  loaded, within the 50-page bound plus up to four pages that finish a stored
  reply, and the joined-reply fallback applies only to a reply whose loaded
  parts include the hit. A slow action of the earlier session now refreshes
  the tree and, if the operator has returned to that session, reads its pane
  again; its errors are not shown on the new session. Regression tests in
  `ui/tests/main_window.test.ts` failed on the unfixed code: the page-loading
  hit, the unloaded hit, and the four session-switch cases (action result,
  return before the action finished, action error, send error). Not run in
  the real desktop application; Vitest against the fake transport only.
- Version 0.101.4: A command that ran could be reported as failed
  `output_too_large` when JSON escaping of control bytes (4 KiB of NUL is
  24 KiB) pushed its result over the message limit; the command's outcome was
  then lost. The result now cuts the longer stream on a character boundary and
  sets its `*_truncated` flag until it fits. A cancelled turn also no longer
  consumes an approved command record before starting the run: it ends as
  `cancelled` and the record stays. A tool call identifier with a zero-width,
  bidirectional or other format character is now refused when the reply is
  parsed and when the session journal appends it, as the action journal already
  did (replay keeps the earlier rule, so a journal that already holds such an
  identifier still opens), so the
  turn ends as `invalid_tool_call` and not as `audit_unavailable` after an
  approval. The cancelled-approval unit test failed on the unfixed code
  (`command_failed` instead of `cancelled`); the other new tests were not run
  against the unfixed code. A real command with escaped output was not run.
- Version 0.101.3: a credentialed `git` or `gh` run checks the
  configuration of every repository Git could use, not only the nearest
  `.git`
  ([ADR-0158](docs/adr/0158-check-every-repository-git-could-use-for-a-credentialed-run.md)).
  The fault affected every platform.
  - The runner took the first `.git` entry above the working folder, even an
    empty one, and never treated the working folder as a bare repository.
    Git skips an invalid `.git` folder and uses a bare repository it finds.
    A model could therefore plant a configuration that the check never read,
    such as `protocol.ext.allow=always` with an `ext::` remote. A credentialed
    `git fetch` from that folder then started the remote's command, whose
    environment holds the account's `Authorization` header.
  - Now each `.git` folder is checked, along with each folder that holds
    `HEAD` and `objects`, `refs`, or `commondir`, and the folder a `.git`
    file names.
  - The command-scope hardening now also sets
    `protocol.<name>.allow=never` for `ext`, `fd`, `file`, `git`, `ssh`, and
    `http`, and sets `safe.bareRepository=explicit`.
  - Tests:
    - The new configuration-check and hardening tests failed on the unfixed
      code.
    - A Unix-only real-`git` test shows the planted remote running under the
      earlier hardening and not under the new one.
    - No Windows run or full credentialed run through the runner was
      repeated.
- Version 0.101.2: context compaction works after a long turn, and its
  summary request asks for a summary
  ([ADR-0157](docs/adr/0157-compact-the-latest-turn-before-a-turn-and-ask-for-the-summary-last.md)).
  Both faults affected every platform and connection.
  - Pre-turn compaction kept the previous turn whole, because the new
    request is recorded only after compaction. A session that filled its
    context through one long tool turn failed with `there is nothing to
    compact`. After a short exchange and then a long turn, compaction
    recorded a summary of the short exchange only, the turn failed with
    `Compaction did not reduce the context below the trigger and assembly
    limits`, and every later turn found nothing to compact. Now the latest
    exchange is kept only when the turn would then estimate under 60% of the
    trigger with the largest accepted summary, and otherwise everything is
    summarized. A session already stuck this way recovers on its next turn.
    `session compact` summarizes everything when only the latest exchange
    follows the prior summary.
  - Each summarizer request sent the compaction instructions first, as the
    operator's `Saved user preferences:`, followed by a history that usually
    ended with a reply. A Claude Code connection also told the model to
    answer the conversation's last user message. Now the instructions are the
    request's last user message and say not to continue the conversation.
  - Core adds `Cutoff`, `compaction_boundary`, `summary_request`, and
    `ContextBudget::compaction_target`. Summarizer chunks are 256 bytes
    smaller. The journal format is unchanged.
  - Tests cover both faults; the cutoff and request tests failed on the
    unfixed code. Two CLI auto-compaction tests whose triggers are too small
    to keep the latest exchange beside an 8 KiB summary now expect it
    summarized. No real model or Windows run was repeated, and the error
    from the operator's Windows test was not seen.
- Version 0.101.1: on an SELinux host, the model's edit, multi-edit, and
  delete tools, and trusted CLI apply and restore, can change a file again
  ([ADR-0156](docs/adr/0156-keep-a-files-selinux-label-through-checkpointed-apply.md)).
  Checkpoint capture refused any file with an extended attribute, and the
  kernel reports `security.selinux` for every file on a labelled mount, so
  every edit failed before any checkpoint work. Each desktop turn then ended
  with `native_error`, which gave no reason. This was seen on Fedora 45 with
  SELinux enforcing, where 15 Linux replacement tests also failed on `/tmp`.
  - A Linux file whose only extended attribute is its SELinux label is
    accepted. ACLs, capabilities, and every other attribute stay refused,
    alone or beside a label.
  - The stage gets the target's exact label inside the private operation
    directory and reads it back before it is prepared, so the edited file
    keeps its label. A label that cannot be set fails closed with no
    fallback.
  - Every recheck and the published check compare the label, so a target
    relabelled after capture is a changed target.
  - The checkpoint manifest, the journals, and Windows are unchanged, and
    the checkpoint does not record the label.
  - Two new label tests are ignored and need an SELinux host. They passed on
    Fedora 45 on tmpfs and ext4, with the Linux platform and core suites.
    Ubuntu CI has no SELinux labels, so it runs only the label helper's unit
    tests, not the labelled-file replacement paths. No desktop turn on a
    real model was rerun.
- Version 0.100.1: the desktop Terminal tab fills the right-hand panel's
  height and follows it when the window or the footer's divider is resized.
  Before, the tab asked for `height: 100%` of a pane whose height was its
  content's, so it fell back to its 260 px minimum, about twelve rows, however
  tall the panel was. A side panel tab can now set `fill`, which makes its
  pane a column that takes the scrolling area's height; the Terminal tab is
  the only one that does. Other tabs keep their content's height and scroll
  as before. No command, IPC shape, or permission changed. Tests check the
  pane's class and its computed flex styles in jsdom, which does no layout.
  In the browser mock (the in-app Chromium browser), the started terminal
  filled the area at 27, 41, and 14 rows for window heights of 768, 1000, and
  560 px, and the Files tab kept its content's height. It was not observed in
  the running desktop application's WebView2 or WebKitGTK.
- The desktop launch test for a profile with no settings store accepts the
  tree-limits warning that 0.99.1 prints first where the process has no
  delegated cgroup, as on a CI runner. It required the credential error to
  start the output, so the Linux Rust job failed from 0.99.1 on. The error
  must still end the output, and that warning is the only line allowed
  before it.
- Version 0.99.1 lets a Claude Code turn and a command tool call start from
  the Linux desktop. The desktop prepared its delegated cgroup v2 at the first
  run with tree limits, after Tauri had started the WebKit processes in the
  same cgroup. The kernel then refused to enable the `memory` and `pids`
  controllers, so every such run failed before its program started, and a
  Claude Code turn was journaled only as `model_error`
  ([ADR-0153](docs/adr/0153-prepare-the-linux-desktops-cgroup-before-it-starts-any-child.md)).
  - `omgcode-desktop` now prepares the cgroup before it starts any child
    process, so its helpers start in the `omgcode-supervisor` leaf. A failure
    is printed to stderr and the application still starts.
  - The Linux desktop entry starts the application in a delegated scope with
    `systemd-run --user --scope --quiet -p Delegate=yes`, so it needs
    `systemd-run` and a user service manager.
  - Two platform tests show that a process started before preparation blocks
    it and one started after does not. The desktop was not built or started
    on Linux for this change, and no Linux desktop turn of the real `claude`
    has run.
- Version 0.98.1 releases a store's file lock when the store closes, even
  while a child process that another thread just started shares the file.
  On Unix an `flock` belongs to the open file description, and a child
  shares every description of its parent from its clone until its `exec`.
  Before, closing a checkpoint store, settings store, journal, or run owner
  lock left the lock held for that window, so the next open in the same
  process could fail as busy with nothing open: `checkpoint_busy` from a
  checkpoint apply, restore, or inspection, a busy settings store, or a run
  owner read as still live. The Linux `tmpfs` CI job failed
  `deletion_frees_a_retained_slot_without_evicting_history` with
  `Checkpoint(Busy)` this way.
  - `storage::LockedFile` holds the lock and unlocks before the file closes,
    which releases it on the description whatever copies remain. The
    checkpoint anchor and every `open_locked_file` user (settings, session,
    action, approval, run, and file-operation journals, run owner locks, and
    Git read leases) now hold one. Locks that the Claude Code turn, ChatGPT
    sign-in, and review tool code take on a plain `File` are unchanged.
  - On this Linux host, with eight threads starting `/bin/true` in a loop,
    the unfixed store reported `checkpoint_busy` for 2,463, 2,686, and 2,663
    of 5,000 inspections in three runs, and the fixed store for none of
    15,000.
- Core unit tests no longer fail with `ETXTBSY` ("Text file busy") when they
  run a script they have just written. A child that another test thread
  started could still hold the script open for writing until its `exec`, and
  Linux refuses to run such a file. The Linux `zfs` CI job failed
  `a_git_older_than_2_31_is_refused` this way. The Git version and Git
  Credential Manager stand-ins are now written by
  `test_support::write_script`, which has a single-threaded `sh` write them,
  so the test process never holds them open. Under the same eight-thread
  load, the old fixture failed 115 and 109 of 1,000 version checks and the new
  one none of 3,000; no run is retried.

### Added

- Version 0.106.0: a decided approval in the `approvals` window's
  **History** tab can be selected to show what it asked for
  ([ADR-0167](docs/adr/0167-show-a-decided-approvals-recorded-request-in-history.md)).
  - A History row is now a button like a pending row, with its state where
    a pending row shows its countdown. Click it, or use the up and down
    arrow keys in the History list. It stays selected across polls and when
    a new request arrives; choosing **Pending** returns to the
    soonest-expiring request. Escape returns to the selected row.
  - The review shows a **History** eyebrow, the state (such as
    **Approved** or **Denied**), the **Request** card, and an edit's line
    differences, with no decision bar. `approval_detail` had answered every
    decided record with `stale` and no fields.
  - Core finds the request through records it already writes: the model
    action journal names the approval, session, and call of every call that
    asked for, was denied, outlived, or consumed it, and the session journal
    holds that call's arguments. The new `recorded` binding carries the
    pending review's fields less the values that review read live, such as
    a file's size and digests. Calls whose requests differ are `ambiguous`
    and show nothing. Nothing in the workspace is read and no token is
    issued.
  - Limits: a record whose turn was cancelled while it waited, or whose
    action records were rotated out, shows that its request is not in the
    records.
  - Rust tests cover the journal lookup, the linking rules, and consumed
    and denied records in the desktop service. The frontend tests were
    updated and added but not run locally (no Node.js on the development
    machine). Not observed in the running desktop application.

- Version 0.105.0: a desktop session can run in its own Git worktree
  ([ADR-0164](docs/adr/0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md)).
  - **Worktree root.** A **Worktree root** card beside **Development root**
    on the `settings` window's **All workspaces** page, and the trusted CLI
    `workspace set-worktree-root` and `reset-worktree-root`, choose where
    worktrees go, after a native folder dialog and confirmation. The default
    is `<development root>/.worktrees`, created and recorded with the first
    worktree. A root that overlaps application storage or a Claude Code
    sign-in folder, contains the development root, or is a drive root or
    the home folder or its ancestor is refused. The setup guide shows the
    card and says what **Fetch origin first** needs.
  - **New session.** **Create a worktree** (on by default, hidden for a
    worktree workspace) creates a folder `<workspace>-<slug>-<hex>` in the
    root and registers it as a worktree workspace of the session's
    workspace. The confined Git worker creates branch `omgcode/<slug>-<hex>`
    at the target of `origin/HEAD`, else `origin/main`, `origin/master`,
    `main`, or `master`, and checks it out in process with `gix`, with no
    program, hook, or filter. **Fetch origin first** (off by default) runs
    one confined `git fetch origin` in the workspace through the trusted
    runner, with the workspace's source control accounts. It needs the
    workspace's `execute`, `read`, `write`, and task networking preferences
    at Allow or Ask and an assigned profile with `git` on its `PATH`, and
    Git's message is shown escaped. A checkout that could not write every
    file is taken back with its branch
    (`git_worktree_checkout_incomplete`). Any other failure is taken back
    as a removal would, including, after a worker stopped, timed out,
    cancelled, or crashed after it started, the worktree its add left
    locked as `initializing` and the folder's own new branch when it has
    no commit of its own; a branch that has to stay is reported as
    `worktree_branch_kept`. When that cleanup fails, the worktree workspace
    stays registered, reported as `worktree_cleanup_incomplete` with its
    identifier, in the desktop's session creation too. A new
    worktree name skips a suffix whose branch exists. A session journal
    left by a failed creation, or one that could not be read, keeps its
    worktree. The desktop redeems the provider choice before the fetch and
    checkout, so an expired choice fails before anything is created.
  - **Worktree workspaces follow their parent.** Preferences, tool limits,
    web hosts, toolchain profiles, granted folders, source control accounts,
    skill overrides, and custom instructions come from the parent; changing
    them on the worktree is refused with `worktree_follows_parent`, and a
    parent with worktrees cannot be unregistered, which is refused before
    any grant is revoked. **Allow host** in a worktree session adds the host
    to the parent's list and its confirmation says so, and a worktree
    session uses the parent's granted folders as its own. On Linux a
    command run and a Git write in a worktree may change the parent's
    `.git`; on Windows the worktree runs in the parent's AppContainer with
    its own read-write grant, the only grant it may have, a folder is
    granted once per container, and a command run checks and measures the
    folders of the parent and every sibling worktree, which the shared
    container can write: worktrees are not isolated from each other there.
    A worktree whose grant is gone is left out of those folders, many large
    worktrees can pass the disk monitor's budget, the 32-grant limit is the
    container's, and revoking any grant in it waits for the runs of the
    parent and all its worktrees. A worktree session's results from the
    parent's granted folders are kept for later turns, and every use holds
    a worktree's root to the root rules. The Git status tab, the status bar's branch, the diff viewer,
    and the credentialed-run configuration check read a worktree through
    the parent's recorded `.git`.
  - **Removal.** After a session is archived, the `main` window offers to
    remove its worktree when no other active session uses it. After a
    native confirmation the desktop reserves the worktree, refusing a
    restore, a new session, or a turn in it (`worktree_removing`), and
    checks every session that records it from the journals. The worker
    removes a clean worktree (one with changes or untracked files is kept),
    core revokes its grant, removes the empty folder, and only then
    unregisters it, waiting on Windows for the runs that share its
    container. The worktree's own branch is deleted when no commit would be
    lost, its tip reachable from `HEAD` or the base, with or without a Git
    identity; any other branch only when merged into `HEAD`. A busy
    journal keeps the worktree. A removal that stopped part way is finished
    by the next one; a folder deleted while Git still lists it is refused
    until `git worktree prune` runs. The trusted CLI
    `workspace remove-worktree <id> [--keep-branch]` does the same, and
    refuses with `worktree_in_use` unless every session of the worktree is
    archived and none is in use. The `settings` window does not unregister a
    worktree (`worktree_remove_instead`) and says how to remove it. A
    worktree session opens with its worktree's folder in the status bar, and
    an archived one opened again offers removal. The Git status tab opens a
    worktree only after checking its pointer files stay within it and the
    parent's `.git`, and replay refuses a worktree registration outside its
    recorded root or parent. The worker's add and remove runs have a 16 GiB
    disk-growth limit.
  - The `omgcode` program now links with an 8 MiB main-thread stack on
    Windows, the size Linux gives: a debug build's command-line parser no
    longer fit the 1 MiB Windows default once these commands were added.
  - The Git worker's wire protocol is version 3. `gix` gains the
    `worktree-mutation` feature and seven packages (see the development
    guide), used for the checkout and the removal's status check. The
    worker writes the worktree's Git folder and link files and deletes a
    worktree's files itself, following no link, because `gix`'s own add
    and removal resolve paths with `std::fs::canonicalize`, which failed
    inside the Windows container on CI. On Windows a file with the read-only
    attribute has only that attribute cleared before it is deleted, through
    a new `omgcode-platform` call; no permission changes.
  - Four commands were added: `worktree_offer` and `worktree_remove` in
    `main`, and `settings_choose_worktree_root` and
    `settings_reset_worktree_root` in `settings`; `session_create` takes
    `worktree` and `fetch`. The shell now has 116 commands. None takes a
    folder or branch from the webview.
  - Tests:
    - Core tests add and remove worktrees against the `git` oracle (base
      order, an existing branch, a used folder, no identity, a dirty
      worktree, merged and unmerged branches) and read and write inside a
      worktree only with its recorded common folder; control-store tests
      cover the root, child registration, inheritance, replay, and scope.
    - A Linux CLI test creates, reads, stages, commits in, and removes a
      session worktree through the real confined worker in a delegated
      cgroup, and reads its branch, status, and diff. A CLI test covers the
      worktree root commands.
    - Vitest covers the new-session boxes, the worktree root card, a
      worktree's read-only page, the setup note, and the removal offer.
    - Core tests also cover a taken Git folder name, the links naming each
      other, a stopped add that leaves nothing behind, and a removal that
      deletes a link and not what it points at. A CLI test adds and removes
      a worktree through the confined worker on Linux and Windows.
    - Not run: Windows locally, a fetch against a real remote, a worktree created
      from the running desktop, and the `omgcode-desktop` crate's build,
      clippy, and tests, which need GTK development packages this host lacks.

- Version 0.104.0: the desktop `main` window shows a turn activity indicator
  just above the message box while the open session's turn runs. Three dots
  pulse in turn beside "Working…". After a cancel request the dots turn grey
  and the text is "Cancelling…" until the turn ends. The indicator replaces
  the "Running…" text in the composer's toolbar.
  - The reason **Send** is disabled, such as "A turn is running.", moves from
    under the toolbar into it, just before **Cancel** and **Send**. A long
    reason wraps.
  - The indicator is a `role="status"` live region, and its dots are hidden
    from assistive technology. The dots stay still when the system asks for
    reduced motion.
  - The dots use the text colour, not the orange accent, which means
    "waiting for you".
  - It shows only that the turn has not ended. It cannot tell a model
    request from a tool call or an approval wait, because the `main` window
    gets no such signal.
  - Vitest checks its text, its cancelling state, its place above the
    message box, that it hides when the turn ends, and the reason's place
    before **Cancel**. The animation was not
    observed in the running desktop application.
- Version 0.103.0: the desktop can check GitHub for a newer OMGCode and save
  its package for the operator to install
  ([ADR-0162](docs/adr/0162-check-github-for-a-newer-version-and-download-it-for-the-operator-to-install.md)).
  - **Check for updates** is a switch on a new **Updates** page under System
    in the `settings` window. It is off until the operator turns it on. The
    page also shows this version, the last result, and **Check now**. The
    switch and one dismissed version are kept in
    `desktop-v1/updates.json`; a missing or unusable file means off.
  - While it is on, Rust asks GitHub's REST API for the `latest` release at
    most once every six hours, from a constant address, with no credential,
    proxy, cookie, retry, or redirect, and reads at most 1 MiB. The version
    comes from the asset names, which must all name the same one.
  - A newer version shows a notice above the `main` window's status bar. It
    lists this platform's packages, the one named for this Windows or Linux
    release first, with **Download…** and **Dismiss**. Every package is
    x86-64, so another architecture is offered none. A release replaced with
    the same version and other packages redraws the list. A check that ends
    after the switch was turned off records nothing.
  - **Download…** sends only the package name. Rust opens a native save
    dialog and fetches `SHA256SUMS` and the package from the release's
    download folder, following HTTPS redirects only to GitHub's three
    release hosts. A hidden `.part` file, which only the operator can read on
    Linux, is renamed onto the chosen name only when its size and SHA-256
    match. Nothing is opened, unpacked, or installed.
  - The `main` window's title shows the running version after **OMGCode**,
    in smaller, muted text.
  - Every release asset is now named `omgcode-<version>-<platform>`, such as
    `omgcode-0.103.0-fedora45-x86_64.rpm`. The publish job refuses assets
    named otherwise or naming more than one version, and
    `packaging/linux/build.sh` refuses a name whose version differs from the
    built binary's. Both, and the archive jobs, accept only the update
    check's version grammar: no leading zero and at most 999999 a part. Links to the old fixed names no longer work.
  - Six commands were added: `settings_updates`, `settings_set_update_check`,
    and `settings_check_for_updates` in `settings`, and `update_check`,
    `update_download`, and `update_dismiss` in `main`. The shell now has 112
    commands. None takes a URL, host, or path.
  - Tests:
    - Core tests drive the check and the download against a loopback
      fixture: request headers, redirects followed and refused, a redirect
      loop, size and digest mismatches, a missing checksum, and an oversized
      body. They also cover the version, name, checksum, and `os-release`
      parsers and the package recommendation.
    - App tests drive the service with a replaced network backend: off by
      default, the interval, Check now, dismissal, busy, and downloads that
      are refused, cancelled, or fail.
    - Frontend tests cover the notice, the title's version, and the page.
    - The desktop crate was built and tested in a Fedora 45 container. No
      request reached GitHub, no native save dialog was opened, and the
      workflow changes have not run on GitHub.
- Version 0.102.0: the desktop's Git tab compares a changed file with its
  last commit, the file viewer wraps lines, and the right-hand panel can be
  widened as far as the window allows
  ([ADR-0160](docs/adr/0160-diff-a-changed-file-against-head-wrap-viewer-lines-and-widen-the-side-panel.md)).
  - A Git row's menu adds **Diff** after **View**. The new `main` command
    `workspace_file_diff` reads the working file through the broker, as
    **View** does, and its `HEAD` version in process with `gix` from the
    repository the Git tab opens, with no program, filter, or diff driver.
    The blob is read only from the workspace's own `.git/objects`: an
    alternate object store, or a linked or hard-linked object file or
    folder, makes the diff unavailable. Each side is at most 1 MiB. Lines
    are compared with `gix`'s histogram diff; CRLF in the working file is
    compared as LF when `HEAD` has no CR, and the view says so. A file not
    in `HEAD` shows every line added.
  - The diff view shows **Stacked** rows with both line numbers, or **Side by
    side**, `HEAD` on the left. A changed line has a bluish-green or
    vermilion-red tint, a `+` or `−` sign, a bar at its start, and a hidden
    "Added" or "Removed" for screen readers. A token test simulates
    deuteranopia and protanopia and keeps the two colours apart.
  - The viewer draws each line as its own numbered text node. **Wrap lines**
    in both views wraps long lines and puts a `↩` mark at the end of each
    visual row a line continues past. At most 20,000 rows are drawn.
  - The right-hand panel's 720-pixel maximum is gone; only the conversation's
    360-pixel minimum and the sessions panel bound it.
  - The shell has 106 commands, 47 in `main`.
  - Tests: core tests for the line runs and the `HEAD` read, app tests
    through `DesktopService` against repositories made with `gix`, and
    frontend tests for the menu, both layouts, the states, wrap marks, the
    panel width, the colours, and the mock. The desktop crate's tests were
    not run locally, and no diff was opened in the running desktop.
- Version 0.101.0: the Files and Git tabs of the desktop's right-hand panel
  open a file. A right-click, the context-menu key, or Shift+F10 on a file
  row shows **View** and **Open with**
  ([ADR-0155](docs/adr/0155-view-a-workspace-file-and-open-it-with-an-installed-application.md)).
  - **View** shows up to 1 MiB of the file's text, read once through the
    broker, read-only and as one text node in a dialog. A binary or larger
    file says so. Enter or a double-click on the row does the same.
  - **Open with** lists the installed applications for the file, the default
    first.
    - On Linux they come from the XDG desktop entries, `mimeapps.list`, and
      the shared-mime-info files, read in process with bounds. Each data
      folder gets a fair share of the 8,192 directory entries read, and a
      linked folder inside `applications` is not entered.
    - On Windows they are the shell's recommended handlers for the
      extension.
  - Choosing one shows a native confirmation that names the application, its
    program, and the file, and says it runs as the operator outside the
    sandbox and opens the file by its path, which can be replaced after
    OMGCode's last check. After the answer Rust looks both up again. It starts nothing
    when the file no longer passes the workspace-file checks or resolves to
    another path, or when the application's entry changed: its name, its
    program, or on Linux its arguments or working folder. It does not detect
    one ordinary file replaced by another at the same path, and the
    application opens the file by path after the check. On Linux the program
    starts with no shell, the file as one argument, or as a `file:` URI for
    `%u` and `%U`.
  - On Windows a shell that is busy or does not answer within 10 seconds is
    reported as such: the list is never shown as empty, and a launch is never
    reported as done before the shell answers. A list the shell fails to
    give, or one walked without a single readable handler because some
    could not be read or the walk reached its bound, is reported as
    unreadable, not as no application.
  - Three `main` commands were added: `workspace_file_view`,
    `workspace_file_handlers`, and `workspace_file_open_with`. The shell now
    has 105 commands, 46 of them in `main`. None takes a host path or a
    program.
  - A file entry from `workspace_entries` is now `openable`, and a Git
    changed path carries `openable`. That is false for a lossy, deleted, or
    unacceptable path, for an untracked folder, and for an entry Git or the
    disk records as a link or other non-file, or as a type change.
  - A review folder's file can be viewed but not opened elsewhere; a missing
    one is still `not_found`.
  - `omgcode-platform` uses the `windows` crate 0.62.2, already in the lock
    file, on Windows.
  - Rust tests on Linux launched a recording program from a fake desktop
    entry and covered a declined dialog and a file swapped for a link during
    the dialog. The desktop crate was not built locally, the Windows code was
    not compiled or run, and no application was opened from the running
    desktop.
- Version 0.100.0: toolchain discovery proposes a Rust installed without
  rustup on Linux, such as Fedora's `rust` package (ADR-0154). Before, the Rust
  detector read only the rustup home, so a host whose Rust was in `/usr/bin`
  with no `~/.rustup` got no Rust proposal.
  - A `rustc` in `/usr/bin`, `/usr/local/bin`, or an operator `PATH` entry is
    followed to its real folder. The folder's parent is proposed as the root
    when it holds `lib/rustlib`, with the folder on `PATH`. A Rust in `/usr`
    adds nothing to the system part.
  - rustup's proxies are not proposed: `~/.cargo/bin` has no `lib/rustlib`,
    and a `rustc` that links to `rustup`, as Arch's `rustup` package installs,
    has another name. A toolchain folder inside the rustup home is left to the
    rustup detector, whether the rustup home is named directly or reached
    through a link.
  - Such a proposal is listed after every rustup toolchain, whatever the
    version numbers, so a rustup toolchain keeps the name `rust`. It is named
    `rust` when it is the first Rust, otherwise `rust-` and its
    installation's folder name, has no version, and is marked not
    qualified. Windows is unchanged.
  - The GitHub CLI detector's link-following helper moved to the shared
    discovery module unchanged, and both detectors use it.
  - On this Fedora 45 host (`rust-1.100.0-1.fc45`, no rustup), discovery
    proposed `rust` with root `/usr` and `PATH` `/usr/bin`, and the confined
    Rust acceptance case passed with `OMGCODE_ACCEPT_RUST=/usr`. No other
    distribution or the standalone installer was run, so it stays not
    qualified.

- Version 0.99.0: the desktop shell guides a first run through setup
  (ADR-0152). On a data root with no configuration, the `settings` window
  opens in front of the main window on a five-step guide: the workspace
  (development) root, toolchain profiles generated from installed toolchains,
  source control accounts and the Git commit identity, model connections, and
  a first workspace with its permissions. A last screen sums up what was
  recorded and offers **Finish setup**.
  - Each step shows the cards of the matching settings page, so every control
    sends the same command and gets the same native dialogs and confirmations.
    Every step can be skipped, and **Skip setup** ends the guide from any step.
  - The new `settings_finish_setup` command records the finish in
    `desktop-v1/setup.json`. It grants nothing, so it takes no revision and
    opens no dialog. The overview reports `setup_finished`.
  - An installation whose settings store already has a configuration revision
    is treated as set up and never sees the guide. **Setup guide** in the
    settings navigation runs it again.

- The Testing build workflow publishes unsigned Linux packages in the rolling
  `latest` prerelease (ADR-0151): `.rpm` for Fedora 44 and 45 and openSUSE
  Leap 16.0, `.deb` for Ubuntu 24.04 and 26.04 and Debian 13, and
  `.pkg.tar.zst` for Arch Linux, all x86_64. Before, Linux operators got only
  `.tar.gz` archives to unpack and run in place, which no package manager
  could install, upgrade, or remove.
  - Each package is built in a digest-pinned container of its distribution
    with `docker run` and `packaging/linux/build.sh`, from that
    distribution's own build packages and `rustup`, with the distribution's
    own tool (`dpkg-deb`, `rpmbuild`, or `makepkg` as an unprivileged user).
    Runtime dependencies come from the binaries: `dpkg-shlibdeps`, rpm's
    automatic `Requires`, or the Arch packages that own each `DT_NEEDED`
    library.
  - `packaging/linux/verify.sh` then installs it in a fresh container of the
    same image without recommended packages, starts both programs from
    `/usr/bin`, removes it, and checks its files are gone. The workspace
    tests do not run on these distributions.
  - A package installs `omgcode` and `omgcode-desktop` in `/usr/bin`, the
    `org.omg-software.omgcode.desktop` entry, hicolor icons, the licence, the
    README, and `BUILD-INFO.txt`, and runs no install or removal script. Its
    release number is the workflow run number.
  - The frontend is built once for these jobs. The Ubuntu, Fedora 44, and
    Windows archives are unchanged, and the containers get no token.

### Changed

- Version 0.98.0 makes the chat completion timeout configurable and lowers the
  built-in tool-call budget to 500 (ADR-0150). Before, every request to an
  OpenAI-compatible connection ended after a fixed 30 seconds (120 on the
  ChatGPT plan route), so slow hosted replies failed long before the turn's
  own deadline.
  - **Settings > Chat defaults** adds **Chat completion timeout (seconds)**,
    1 to 3600 and 1800 by default. It is the total deadline of each Chat
    Completions or plan-route request, streamed or not, a turn's compaction
    requests included. A Claude Code connection keeps using the turn
    timeout. The CLI's `chat --request-timeout-seconds` sets it for one turn.
    `session compact` keeps its existing deadlines: 30 seconds on Chat
    Completions, 120 on the ChatGPT plan route, and 600 on Claude Code.
  - **Tool calls per turn** defaults to 500 (it was 1000); the limit stays 1
    to 1000. **Tool-enabled turn timeout** stays 1800 seconds. A value
    already saved is kept, and a saved file without the new field reads as
    1800.
  - The **Budgets** card shows each field on its own line, one below
    another, instead of a grid.
  - `settings_save_chat_defaults` requires `request_timeout_seconds`, and
    the overview's `chat` block reports `request_timeout_seconds_max`.
  - No hosted provider was observed with the new deadline.

- Version 0.94.0: a review that cannot reach its pull request says why, and
  the review host form shows how to create a token (ADR-0146). Before, a
  start with no review host recorded said only that the address was "not a
  pull request address of a recorded review host", a private repository the
  token cannot see said "the review host answered with status 404", and a
  token refused during the file fetch said "the host keeps refusing or
  failing requests".
  - With no review host recorded, the start says so, that nothing was sent,
    and to add the host and a token under **Settings > Reviews > Review
    hosts**. An address no recorded host owns says to check it or add its
    host.
  - A 401 says the token was refused and should be replaced, a 403 that it
    lacks a scope or the organization has not approved or authorized it, and
    a 404 that the pull request does not exist or the token cannot see its
    repository, which is how GitHub, GitLab, and Bitbucket answer a private
    repository. Other statuses keep their number.
  - `review_host_failing` names its cause: a refused token, a rate limit, or
    ten failed requests in a row. `review_fetch_file` tells the model what a
    401, 403, or 404 means in the same way.
  - The **Add host** form shows numbered steps for creating a token on the
    chosen kind's host under **Kind** and changes them with the kind; each
    host's **Set token…** shows its kind's steps. For GitHub they cover the
    repository's owner (the operator's own account or the organization) as
    resource owner, selected repositories, Pull requests and Contents read,
    an organization's approval, and a classic `repo` token for an outside
    collaborator. They are plain text,
    dated 2026-12-05; the GitHub and Bitbucket Cloud addresses in them were
    not confirmed on the documentation pages read.
  - No error code changes, no host text reaches a message, and no host was
    contacted: the statuses are tested against loopback fixtures.

- The `settings` window is redesigned as six pages of cards (ADR-0136). The
  sidebar groups **Connections** and **Chat defaults** under **Chat**, each
  workspace and **All workspaces** under **Workspaces**, and **Toolchains**,
  **Skills**, and **Sandbox grants** under **System**, replacing the
  **Model**, **Workspaces**, and **Advanced** sections. Each page opens with an
  eyebrow, a title, and one line of help, and **All workspaces** and **Skills**
  put their main button beside it. Opening a workspace from **All workspaces**
  moves keyboard focus to its page's title. A workspace's page
  puts the **Model tools** switch beside its folder, gives each preference an
  icon and a one-line summary in a **Permissions** card with its tool limits,
  profiles, and web hosts beneath it, and ends with **Remove workspace…** in a
  card with a dim red edge. Workspace on/off settings draw as the brand's
  outlined switch over the unchanged checkbox. The sidebar starts 220 pixels
  wide (it was 190). No control, request, confirmation, or draft rule changes,
  and no colour token is added. `advanced_section.ts` is renamed
  `system_section.ts`. The workspace **Git** preference (ADR-0134) is a
  seventh row of the **Permissions** card, and the Git commit identity,
  which ADR-0134 put under **Model**, is a **Git** card on **Chat
  defaults** after the global instructions.
- The `main` and `approvals` windows use the same "Cards" design (ADR-0137).
  In `main`, **Approvals** and **Settings** are navigation rows with icons, a
  workspace group shows a turning chevron instead of `+` or `-`, an orange
  **Session** eyebrow sits over the open session's title, **Auto-compact**
  and **Enter to send** draw as the outlined switch, the new-session dialog
  opens with a page header, and messages, replies, tool cards, and the
  right-hand panel's lists are rounder, with uppercase card titles and darker
  inset panels. In `approvals`, each queue row is led by its operation's icon
  tile; when a row's text would be narrower than 110 pixels, its countdown or
  state moves to a line of its own, so the operation and summary stay
  readable at the queue's 200-pixel minimum. The review opens with a **Review** eyebrow, the operation as its
  title, and the status chip, then a **Request** card, a card for each
  change, and a decision bar drawn as a card. The segmented control is a
  darker tray in every window. The shared builders move to
  `src/ui/cards.ts` and their rules to `src/styles/cards.css`, which every
  window stylesheet imports; the `settings` window looks the same. At its
  200-pixel minimum the sessions panel's **View** menu now stays inside the
  panel instead of reaching 47 pixels past it. A prompt's and a reply's three
  copy buttons move from under the text into the card's header, left of the
  time, and show only while the pointer is over the card or focus is inside
  it, except on a device that cannot hover, which always shows them; they
  stay in the tab order, and a tool call card keeps its buttons in its body. No control, command, request, confirmation, or keyboard behaviour
  changes, and no colour token is added.
- Version 0.89.0: approval records are kept in their own rotating journal,
  `approvals-v1.jsonl`, beside the settings log (ADR-0140). Before, core kept
  at most 256 approval records in the settings log and never removed one, so
  after 256 approval requests every `prompt` call failed with
  `approval_failed`, and each approval used up to three of the settings log's
  4,096 events. A journal file holds at most 2,048 lines and 1 MiB. A request
  that does not fit rotates it into `approvals-v1.<first sequence>.jsonl`, and
  four archives are kept; while an older one cannot be deleted, no new one is
  made. A failure of the archive's rename, of its directory sync, or of
  emptying the active file stops that writer until the journal is reopened,
  which completes the rotation if the archive is in place; a failed deletion
  of an old archive does not. Records in the active file and the newest
  archive can be listed, decided, and consumed; an older record is unknown, so
  the call asks again, and older archives are never read. Decisions and
  consumptions never rotate, because each request keeps room for them. The
  limit of 64 pending records stays and counts the live records. Every line
  names the settings store. A journal of another store, a missing active file
  beside archives, or a malformed line fails approval calls with `approval
  journal unavailable` until the operator moves the journal aside, and ends an
  in-turn wait with `approval_failed`. Opening completes an interrupted
  rotation only after both copies pass replay and the archive's name is
  durable. Approval events that earlier builds wrote to the settings log still
  replay there, as history that cannot be listed, decided, or consumed. In the
  new journal an approved `file_write` decision must carry the writers-stopped
  acknowledgement. `ControlStore::approval_status` and `approval_statuses` now
  return a `Result`, `ControlError` gains `ApprovalJournal`, and
  `MAX_APPROVALS` is removed. A build before 0.89.0 does not read the journal.
- Version 0.86.0: a Linux confined run grants a folder that its caller
  checked only while it is still that folder (ADR-0135). `Confinement` has a
  new `checked` list of listed paths with the identity (device and inode) and
  creation time the caller saw. Each must also be listed, and there are at
  most 64. Landlock adds the rule for such a path only when the folder it
  opens is a directory with that identity and creation time, read from the
  descriptor it compared; a creation time it cannot read is refused too, so a
  new folder that reuses a deleted folder's inode is not granted. Otherwise
  nothing starts, and the error is `Confinement` with `InvalidData`. `run`
  binds the workspace, toolchain-profile roots, granted folders with
  `execute`, and a configured package-cache root to their recorded identities
  and creation times. The Git worker binds the workspace, and a write run's
  Git and common folders, which it opens beneath the workspace's retained
  handle through the new Linux-only `Workspace::folder_identity_and_created`,
  so a Git folder on another mount is now
  refused. The Claude Code connection binds its program, sign-in, and relay
  folders; `ClaudeCodePaths` and `ClaudeCodeConfig` gain a `checked` field.
  Windows validates the list and otherwise ignores it. Before this, a folder
  renamed into a checked position between the check and the sandbox's open
  was granted. A Git folder that cannot be opened beneath the workspace is
  `git_refused` only for another mount, a link, or a non-folder; any other
  failure is `git_unreadable`. A Git worker whose sandbox folder was replaced
  reports "a sandbox folder is no longer the folder that was checked".
  Both refusals come before the worker starts, so a Git write they stop is
  recorded as `failed` and the turn continues, not `uncertain`.
- Version 0.85.0: chat offers a `workspace_git_write` tool (ADR-0134), and
  the tool schema version is `0.12.0` with a 14 KiB schema allowance (the
  largest set of 12 tools measures 12,749 bytes). Its `operation` is `stage`
  or `unstage` (1 to 64 workspace-relative `paths`), `commit` (a `message` of
  1 to 4,000 characters, on the current branch or as the first commit of an
  unborn one), `branch_create` (a `branch` and an optional `revision`), or
  `branch_delete` (a branch that is not checked out and is reachable from
  `HEAD`). There is no switch, checkout, reset, merge, rebase, tag, or stash.
  It is offered when `model_tools` is on, a new workspace preference `git`
  permits it, `read` and `write` permit it, and the Git worker is available.
  `git` is `deny`, `prompt`, or `allow`; new registrations start at `prompt`
  (**Ask**), an existing registration reads as `deny` and keeps its saved
  bytes, and replay still accepts the ADR-0129 defaults, frozen as
  `new_workspace_0129`. The trusted CLI sets it with
  `workspace permissions --git`, and the `settings` window shows a **Git**
  row. Each call runs the confined `omgcode git-worker` twice: `prepare` reads
  the state the operation depends on (blob ids and index entries, `HEAD` and
  the index tree, or a branch target), and `apply` writes only when that state
  is unchanged, otherwise a stale-state refusal such as `git_changed` (or
  `git_branch_exists` when another writer created the branch). The approval
  digest binds the arguments and that state; under `prompt` a single-use approval of the new
  operation `git_write` ("Git change", no writers-stopped acknowledgement) is
  needed, and its review runs `prepare` again in the confined worker, for at
  most four candidates. No settings lock is held while the worker runs, and a
  settings change stops it. The worker's wire version is 2 and its request
  limit 512 KiB; a write run makes only the repository's Git and common
  folders writable, the worktree stays read-only on Linux, and on Windows the
  workspace's read-write grant applies. Writes use `gix` lock files and
  renames (`git_locked`, no waiting), no hook, filter driver, or signing runs,
  and only `core.autocrlf`, `core.eol`, `core.filemode`, `core.symlinks`, and
  `core.ignorecase` are read from the repository's `config`, with no include;
  `extensions.worktreeConfig` is read there only to decide whether a linked
  or main worktree's `config.worktree` is read for those same five keys, and
  that file wins when it sets one.
  A path whose attributes name a `filter` or `working-tree-encoding` is
  refused with `git_filter_unsupported`, and a staged file is at most 32 MiB
  (128 MiB per call). Commits and branch changes use one application commit
  identity (a name of 1 to 128 and an email of 3 to 254 characters, no `<`,
  `>`, control character, or edge whitespace), set with
  `git-identity set|clear --revision` or under **Model > Git** in the
  `settings` window, without a confirmation; without one the call is answered
  `git_identity_missing` before any worker or approval. Each call is
  journaled as `git_write` with the operation (and branch) as its target; an
  apply stopped by a timeout, cancellation, or settings change is
  `uncertain`. Observed on Windows with the real confined worker: staging and
  a commit under `allow`, and the `prompt` approval, review, consumption, and
  stale-review paths. Not observed: a real model's write calls, or a write run
  stopped mid-run by a settings change.
- Version 0.85.0 review fixes (ADR-0134). An apply that may have changed the
  repository ends the turn with `tool_failed` (a cancelled turn stays
  cancelled), so no later call of the same
  model response runs before the model reads the repository. A cancelled turn
  no longer consumes a matching approval of any write tool. A branch can be
  deleted from a detached `HEAD`; a delete is refused with `git_too_large`
  when more than 256 linked worktrees exist and with `git_unreadable` when a
  linked worktree's `HEAD` cannot be checked. Two new names that differ only
  by case under `core.ignorecase` are refused together; a new path that sorts
  before an indexed one no longer duplicates that entry; a file and folder
  clash is refused beside an unmerged path (`git_path_refused`); an
  intent-to-add entry is left out of commits; an index path deeper than 256
  folders is `git_too_large`. A staged file is read only within the call's
  remaining 128 MiB, and its index stat is kept only when the file did not
  change during the read. A branch whose name holds a bidirectional character
  no longer makes every commit `git_changed`. The engine reports
  `git_identity_missing` for a commit or branch change without an identity.
  A repository `config` or `config.worktree` over 1 MiB is refused before
  `gix` reads it (`git_too_large` for a write, `git_refused` for a read), and
  a linked worktree whose Git folder is not `<common>/.git/worktrees/<id>` is
  refused before the worker's sandbox is built. The approval review counts
  Git-write candidates by their parsed request, not their JSON spelling.
- Version 0.85.0 review fixes (ADR-0134), limits and identity. The Git write
  tool accepts 32 KiB of argument JSON, as the file-write tools do, because
  its schema allows a 4,000-character message and 64 paths; its description
  says so, and the largest set of 12 tools now measures 12,749 bytes.
  A commit on a branch whose name holds a bidirectional character now matches
  its reviewed copy and is no longer refused on an unchanged repository. A
  commit name or email that starts or ends with U+FEFF is refused, as the
  settings window already did. An uncertain apply that the operator's
  cancellation stopped keeps the turn's cancellation rather than
  `tool_failed`; check the action journal after a cancellation too.
- Version 0.85.0 review fixes (ADR-0134), index and commit. An index write
  takes the lock before it compares the file with the one that was read, so
  no other writer can publish in between. A commit during a merge
  (`MERGE_HEAD`) is refused with `git_conflicted_index`, and apply refuses an
  index with nothing to commit after comparing the expectations. A branch
  being rebased in any worktree is refused for deletion, and a rebase folder
  whose branch cannot be read, or is not a valid reference name, refuses
  rather than allows. Unstaging a file
  where `HEAD` has a directory restores the directory's entries. Staging a
  link without `core.symlinks` keeps it a link. `core.autocrlf` follows the
  worktree file first and treats a bare key as true. A tree with more entries
  or folders than the worker reads back is `git_too_large` before anything is
  written. A Git configuration entry that is not a regular file, such as a
  FIFO, is refused before the repository is opened.
- Version 0.85.0 review fixes (ADR-0134), case, sparse checkouts, and
  failures. Under `core.ignorecase`, a branch whose name differs only by case
  from a loose or packed one, or clashes with one as a file and a folder, is
  `git_branch_exists`, a delete must name one stored branch exactly, and a
  new path whose folder differs only by case from an indexed one is refused.
  A branch name component ending in `.` is refused. A path outside a sparse
  checkout is not staged as deleted, and an unstage keeps the entry's
  skip-worktree and assume-valid flags. A commit is refused during an
  unfinished cherry-pick, revert, sequence, rebase, or `git am`, as during a
  merge. A staged path with control characters near the 512-byte review cut
  no longer fails every commit prepare, and the host checks that a commit
  review's parent is the head the approval binds. A failure before the worker
  starts, such as a missing delegated cgroup, is `failed` and the turn
  continues, rather than `uncertain`, and a cancellation set before the apply
  starts is seen before any worker starts. `git_locked` now says that a
  stopped write may have left the lock behind. A stage or unstage drops the
  index's resolve-undo data, which `gix` does not write; this is recorded,
  not refused. `workspace web-host-list` no longer prints the `git`
  preference, which `workspace permissions` reports.
- Version 0.84.0: chat offers a read-only `workspace_git_read` tool
  (ADR-0133), and the tool schema version is `0.11.0`. Its `operation` is `status`, `diff`, `log`,
  `show`, or `branches`, with an optional `revision` (at most 256 bytes, not
  starting with `-`), a repository-relative `path` filter that is never
  opened, `staged`, and a log `limit` of 1 to 100 (default 20). The work runs
  in the hidden `omgcode git-worker` subcommand, started through
  `spawn_confined_streaming` in the workspace's own sandbox: no network, the
  workspace read-only on Linux (on Windows the container's read-write
  workspace grant applies, and the worker never writes), tree limits of
  512 MiB, 16 processes, and 20 seconds of CPU, no disk limit (the spawn names
  no writable root), a 30-second wall
  deadline, and on Linux the system library folders and the program's folder
  read-only and a delegated cgroup v2, with no unconfined fallback. It does
  not run in the desktop process because a command can plant a junction or
  symbolic link at `.git/objects/<xx>` or `.git/refs/heads/<dir>`, or an
  `alternates` file, that an unconfined `gix` read would follow into another
  repository. Inside the worker the isolated `gix` open of ADR-0085 is shared
  with the Git status tab (now `git_open`), only a plain `.git` folder or a
  linked worktree whose Git and common folders lie in the workspace is read,
  alternates are refused, links at key Git entries are refused, a CRLF
  checkout of an LF blob is not a change, the index's stat data skips
  unchanged files before their paths are resolved, and control and
  bidirectional characters are replaced. The unstaged diff reads no
  `core.fileMode` or `core.symlinks`, so it reports no change of only the
  execute bit and treats a link checked out as a file holding its target
  text as unchanged.
  The worker resolves paths through the new platform `resolve_path`, which
  on Windows builds the drive-letter path from the handle's normalized name
  and checks its file identity, because `fs::canonicalize` failed inside the
  container on the Windows Server 2025 CI runner.
  A diff lists an unmerged path as `* Unmerged path <name>`, shows a staged or
  committed submodule pointer as `Subproject commit <id>` without opening the
  submodule, reports a worktree file it cannot read as not read with a
  reason, hashes a same-size file over 16 MiB instead of assuming it
  unchanged, and fails rather than skipping a tree past its depth limit. If
  the saved settings change while the worker runs, the worker is stopped and
  the call is answered with `settings_changed`, and a settings command that
  withdraws access waits for running reads and fails as not stopped while
  one is still live. The result is at most 15 KiB, labelled untrusted repository content, and
  marked when cut. A failed read is a recoverable result with a stable code
  (`git_worker_unavailable`, `git_worker_timed_out`, `git_not_repository`,
  `git_refused`, `git_invalid_argument`, `git_unknown_revision`, or
  `git_unreadable`) and no worker text. The tool is offered only while
  `model_tools` is on, `read` permits the file read tool, and a worker
  program is available: the `omgcode` executable beside the desktop
  application, or the CLI's own. On Windows the workspace container also needs
  an active read-execute grant that covers the program's folder, recorded
  with `workspace container-grant <id> <folder> --access read-execute`, as
  well as its read-write workspace grant. Under `prompt` a call needs one
  single-use `file_read` approval (digest domain `omgcode-git-read-v1`).
  The model action journal records the call as `git_read` with the target
  `<operation>` or `<operation>:<path>`. The provider and session-manifest
  tool limits rise from 10 to 12 and the schema allowance from 11 KiB to
  12 KiB. An older build cannot read an action journal that holds a `git_read`
  record or a session manifest of more than 10 tools. No `git` preference
  exists yet, and no write, worktree, or network Git operation exists.
  Observed: on Windows and on Linux (WSL, Ubuntu 24.04), with a junction or
  symbolic link planted at `.git/objects/<xx>` and `.git/refs/heads/<dir>`
  that led to another repository, an in-process read returned the other
  repository's commit and the confined worker did not; a CLI `chat` turn
  against a fake model server called the tool and received the commit text on
  Windows. No real model has used the tool, and the worker's mid-run cancel,
  deadline, and resource-limit kill paths are untested.
- Compaction no longer fails with "compaction made no useful progress" when a
  summary goes over its 8 KiB limit (ADR-0132). A summary request reserves
  2048 output tokens, which can be more than 8 KiB of text, and one long reply
  failed the whole run. This was seen in a long Claude Code session. The
  instructions now ask for a summary under 900 words, and a reply over the
  limit is sent back once for a shorter version. A second over-long reply,
  or a reply too large to send back as one summarizer chunk (`TooLarge`),
  still fails and records nothing, and the usage of a failed compaction's
  requests is still not recorded. Each refusal now says why: an empty
  summary, a NUL character, the size of a summary still too long, too many
  combining rounds, or the summary and history sizes when it would not shrink
  the context. Tested with fake summarizers only.
- An assistant reply longer than 16 KiB is recorded whole, as consecutive
  assistant messages of at most 16 KiB, instead of failing the turn with
  `response_too_large` and losing the reply (ADR-0131). It matters now that the
  default output reserve is 256,000 tokens. A reply may hold 2 MiB in all (up to
  129 messages, because a part of three-byte characters ends before 16 KiB) and
  needs room in the journal for every part. A longer reply, or one that does not
  fit the journal, still fails the turn and records none of it. The journal format, the
  prompt, and compaction are unchanged, and an earlier build opens such a journal.
  The `main` window shows the parts as one reply. No real model produced a long
  reply.
- Returning to a session whose turn is running shows the transcript from
  before the turn and the live preview, with a notice, instead of the
  "Another process is writing this session" panel. Opening a session now
  reads its pages to the end, up to 50, and joins it at its most recent
  message, following the end until the operator scrolls up. The running turn's
  own prompt and tool calls still appear only when it ends (ADR-0130).
- Version 0.83.0 raises the chat budget defaults and starts new workspaces with
  model tools on (ADR-0129). With no saved preferences the context size is
  1,100,000 tokens (it was 0, which a connection refuses), the output reserve
  256,000 (it was 1,024), the tool calls per turn 1000 (it was 128, and the most
  a turn may be given rises from 256 to 1000), and the tool-enabled turn timeout
  1800 seconds (it was 300; the maximum stays 3600). The trusted CLI's
  `--max-tool-calls` and `--turn-timeout-seconds` share the last two; its
  `--max-output-tokens` and required `--context-tokens` are unchanged. A newly
  registered workspace starts with model tools on and execution and web fetch at
  `allow` (they were off and `prompt`); host services and task networking stay at
  `prompt`. The active history limit becomes 2,384 messages (384 plus two per
  call the maximum allows; it was 640) and a compaction round may send 24
  summarizer chunks (it was 16), so a full history still compacts. A model
  command still needs an assigned toolchain profile, and a
  fetch to a host off the allowlist still asks. Saved preferences and existing
  workspaces keep their values, and replay accepts the registrations of this
  build, ADR-0119, and the conservative default. An earlier build refuses a
  journal with a new registration. No 1000-call turn ran against a real model.
- Version 0.82.0 caps the **Context tokens** chat default at 2,000,000
  (ADR-0126). It had no ceiling. The `settings` window's save refuses a value
  outside 1 to 2,000,000, the preferences file check refuses a larger saved
  value on load, and the overview reports the ceiling as `context_tokens_max` so
  the field's `max` and its message use it. A preferences file saved with a
  larger size is shown as unreadable, with the built-in values, until the
  operator saves again; the built-in size of 0 is refused by a connection, so a
  send fails until then. The compaction slider still runs from 128,000 to
  1,000,000, so a 1,000,000-token threshold fits with its reserve and headroom.
- Version 0.82.0 shows a private data folder failure in a red banner (ADR-0128).
  A data folder that grants another account access, reported as
  `credential_storage_not_private` (or, from a ChatGPT sign-in, as a
  `credential` error whose message begins with that code), now leads the
  `settings` window with a solid red, sticky alert banner that names the problem,
  shows the error text, and offers **Correct permissions…** (the existing repair,
  which asks natively) and an information button, "Correcting the permissions by
  hand", with the File Explorer steps and `icacls` commands. Before, a ChatGPT
  sign-in showed the error as one line of small text with no repair offered. The
  steps name the default data folder; no path reaches the window.
- Version 0.81.0 changes a provider's refusal of a request that outgrew the
  context size, "local model request exceeds the configured context budget", so
  that it keeps its `provider` code and
  message and now adds the input limit, the context size, the output reserve,
  and, when the context size is below what the threshold needs, the size it
  needs (ADR-0123). The compaction rule is unchanged: the trigger is still the
  smaller of the threshold and the safe input budget, and nothing raises the
  saved context size. A turn can still outgrow its context after preflight, and
  mid-turn compaction is not built.
- The **Chat defaults** help text says that the context size must leave room
  for the composer's compaction threshold (ADR-0123).
- New workspace registrations allow reads, writes, and all file-write tool
  limits. Execution, host services, task networking, and web fetch start at
  **Ask**. Model tools start off. Existing workspaces retain their saved
  preferences (ADR-0119).
- Workspace settings use consistent rows and expandable help, with one
  toolchain root per line. **Host services** precedes **Task network**. The
  permissions controls label `prompt` as **Ask**.
- Tool-call groups use narrower, darker cards. Chat dividers are subtler.
- The development mock backend re-checks a named provider profile when a
  session is created or a setup is refreshed, as core's `take_session_setup`
  does. A profile removed, added again under the same name, or no longer
  selectable since the setup is refused with `stale_revision`, and creating
  consumes the setup. Mock-only; no shipped behaviour changes. New tests cover
  the mock's session setup and creation, the **New session** dialog's refresh,
  failure, and cancel paths, and the Context tab's totals.

- Version 0.77.0 applies a workspace's preference changes in the `settings`
  window without a native confirmation (ADR-0115, amending ADR-0060 and
  ADR-0090). Raising a preference or a file-write tool limit used to show an
  **Allow more access** box naming each widened preference; **Set all** showed
  it once for the six limits. `DesktopService::settings_set_permissions` now
  takes no prompt, so no dialog can open on that path, and the Rust code that
  composed the text is removed. This is a minor version because the public
  method's signature changes. The confirmations that remain are those for the
  development root, registering and unregistering a workspace, a package cache
  root, a workspace's web host allowlist, toolchain and package-network
  profiles, container grants, turning a skill on and removing one, Claude
  Code connections, the model
  connection, ChatGPT sign-in and sign-out, the data folder repair, and
  **Allow host**. A model call at `prompt` still needs its own approval. The
  trade-off is recorded in the ADR: script running in the `settings` window can
  now raise a workspace's preferences without a box; no injection test was run.

### Added

- Version 0.97.0 replaces the **Review hosts** page with a **Source control**
  page under **System** in the `settings` window, and lets the model's `git`
  and `gh` use its accounts (ADR-0149).
  - **Add account…** offers a provider list (GitHub, GitHub Enterprise
    Server, GitLab, self-managed GitLab, Azure DevOps Services and Server,
    Bitbucket Cloud and Data Center) and two ways in. **Log in with your
    browser**, the default, runs Git Credential Manager (GCM), which ships
    with Git for Windows and opens its own sign-in window; no OAuth app is
    registered. **Paste a token** works as before, with an optional username
    for Git. OMGCode stores no copy of a GCM account's token: GCM keeps and
    refreshes it, and core reads it just before each use with no lock held.
    Each account card has **Log in again** (or **Log in with your browser**),
    **Set token…**, and **Remove…**, and names the workspaces that use it.
    Several accounts of one host can be recorded.
  - A workspace's page shows one switch per account under **Task network**.
    Turning one on needs a native confirmation, and a second account of the
    same host replaces the first. ADR-0147's per-profile **GitHub token**
    select is removed; its bindings are dropped when the journal replays, so
    select the account instead.
  - With an account selected and **Task network** permitting it, the model's
    `git push`, `fetch`, `pull`, `clone`, and `ls-remote` send the account's
    token as a command-scope HTTPS header, and `gh` gets a GitHub account's
    token as `GH_TOKEN`. First the runner checks that `git`, its HTTPS
    transport, `gh`, and every folder on the run's `PATH` sit in folders only
    an administrator can change, and on Windows that each program carries its
    pinned publisher's signature, and that `git` is 2.31 or later. It turns
    off hooks, credential helpers, `fsmonitor`, transports other than HTTPS,
    submodule recursion, and maintenance; refuses repository configuration
    keys outside an allowlist and arguments that could start a program or
    name another host, taking only each `git` subcommand's listed options
    spelled in full; and runs
    the command alone in its workspace. The token is redacted from output and
    never reaches the model, a journal, or the window. Every other `git`
    command still runs offline and without a token. A call that **Task network**
    refuses is answered with `source_control_network_disabled`, which
    replaces `github_network_disabled`.
  - An approval review names the accounts, and the approval digest covers
    them. Reviews use the same accounts. An address that two accounts of one
    host match is refused, because **New Review** has no account choice yet.
    Review texts now point to **Settings > System > Source control**.
  - The desktop commands `settings_bind_gh_token` and
    `settings_unbind_gh_token` become
    `settings_select_source_control_account` and
    `settings_deselect_source_control_account`, and
    `settings_log_in_source_control`, `settings_log_in_source_control_again`,
    and `settings_cancel_source_control_log_in` are added: 101 commands, 55
    in `settings`. The trusted CLI replaces `workspace gh-token-bind`,
    `gh-token-unbind`, and `gh-token-list` with `workspace account-select`,
    `account-deselect`, and `account-list`, adds `review-host log-in`, and
    gives `review-host add` and `set-token` a `--username`.
  - The page no longer offers a new **Sign in with GitHub** (ADR-0148),
    because it needs an OAuth app the operator registers; an account that
    signed in that way keeps working and keeps **Sign in with GitHub again**.
  - No GCM login, credentialed push, or `gh` run against a real host was
    observed. The tests use a stand-in GCM script. The binary checks pass for
    the Git for Windows, `gh`, and GCM installed on the Windows machine where
    this was written, and Linux was not run locally.

- Version 0.96.0 adds **Sign in with GitHub** for a `github` review host
  (ADR-0148), so a GitHub token no longer has to be created and pasted by
  hand. The Review hosts page of the `settings` window has a card that takes
  a host name and the client ID of an OAuth app the operator registers once
  with **Enable Device Flow** ticked (its steps are on the card); the trusted
  CLI has `omgcode review-host sign-in-github <name> --client-id <id>
  --revision <n>`. After a native confirmation that names GitHub, the `repo`
  scope (read and write access to every repository the account can reach,
  private ones included), what then acts with the token, and the page that
  ends the app's access, Rust asks GitHub for a code, opens
  `https://github.com/login/device`, and waits while the window shows the
  code with **Copy code** and **Cancel sign-in**. The token is stored in
  protected storage as the host's token, so reviews and a `gh` bound to the
  host (ADR-0147) use it at once. A name no host has adds a `github` host; a
  pasted token or an earlier sign-in is replaced and deleted, and pasting a
  token later ends the sign-in. Expiring tokens are kept in two rotating
  slots and refreshed when less than an hour is left, never while the
  settings lock is held: a review start refreshes only the addressed host,
  and a tool-enabled chat turn only the hosts its workspace can load, a
  `gh` binding's host only while the workspace can run `gh`. A token
  without the `repo` scope is not recorded (`github_scope_missing`), and a
  cancel or failure after GitHub issued the token names the revoke page, as
  does a token poll whose answer was lost or unusable
  (`github_token_uncertain`). A
  sign-in whose lock or signed-out marker fails keeps its slots and reports
  them, and a refresh whose new tokens cannot be stored ends the sign-in. A
  refresh writes a durable marker before its request. When the refresh's
  outcome is uncertain (no answer, a status with no OAuth answer, an OAuth
  error OMGCode does not name, or a refused retry of such a refresh) the
  token is refused as `github_refresh_unfinished` until a later refresh
  stores a new pair. A `bad_refresh_token` or `invalid_grant` answer, or a
  refresh token past its recorded expiry, ends the sign-in instead, and the
  token is refused as `signin_required` until the host signs in again. A
  load refuses a token whose refresh token is past its recorded expiry the
  same way, even if no refresh recorded the end and even while a refresh
  marker remains. A
  refresh answer that names scopes without `repo` is not stored. A cancel
  after GitHub issued the token is shown with the revoke page in the
  `settings` window rather than as "No change was made." A
  browser that does not open leaves the code on the window to enter by hand.
  The desktop now names every orphaned slot when a review host's token is
  replaced or removed, as the CLI does, with any review folders a removal
  left. Host
  cards show the login, scopes, client ID, the revoke page as text, and
  **Sign in again**. No token, device code, or client secret is journaled,
  shown, or logged; OMGCode uses no client secret, so it cannot revoke a
  token on GitHub. Three `settings` commands were added (98 in all). No real
  GitHub sign-in, refresh, or account read was run: the flow was tested
  against a loopback server, a fake flow, and a fake backend.
  `review-host set-token` and `remove` also report a sign-in's second slot
  that could not be deleted as `slot_warning`.

- Version 0.95.0 lets a workspace give its `gh` profile a GitHub review host's
  token (ADR-0147). `omgcode workspace gh-token-bind <workspace> <profile>
  <host>`, `gh-token-unbind`, and `gh-token-list`, or the **GitHub token**
  select beside each assigned profile on a workspace's page of the `settings`
  window (a native confirmation binds; unbinding needs none), bind a profile
  to a review host of kind `github`. A model command whose program is that
  profile's `gh` then gets the token as `GH_TOKEN` and network access. The
  workspace's `task_network` preference must permit it, and the call runs
  without an approval only when the command state and `task_network` are both
  `allow`; the approval shows **Network** on and the host's name, and the
  digest includes the host. Commands are limited to `pr`, `issue`, `repo`,
  `api`, `run`, `workflow`, `release`, `search`, `label`, and `status`
  (without `repo clone` and `pr checkout`, and with the subcommand directly
  after the command); a URL, `--hostname`, a `ghe.com`
  or `github.localhost` name, a repository qualified by any host other than
  `github.com` (a `--repo` value such as `intranet/owner/repo` too), the
  Git-starting flags `--clone`, `--remote`, and `--checkout`, `--web` or
  `-w`, a jq filter (`--jq` or `-q`), which could read the token from the
  environment, and editor mode (`--editor`, or `-e`
  where it means that) are refused before an
  approval (`gh_arguments_refused`), as is a call while `task_network` is off
  (`github_network_disabled`). The run gets an empty, read-only `gh`
  configuration folder, the profile cannot override the `GH_*` variables or
  proxies, a profile whose `PATH` holds `git` is refused, the token's bytes
  are replaced in the output (with any trailing prefix when it was
  truncated), the run journal records the host's name and identifier only,
  and the run stops when the binding ends or names another host, even one
  added again under the same name; the runner also refuses a run whose bound
  host identifier changed after the turn admitted it. Each binding keeps room
  for its unbind in the settings journal. A file argument such as
  `--body-file` can name any file the run can read; Linux Landlock grants no
  `/proc`, so `/proc/self/environ` stays out of reach, which a new
  confinement probe checks directly and through a link. On Windows a `gh`
  that the workspace's container could change, or that sits in a folder it
  could change, is refused; `-R=owner/repo` is read as pflag reads it; and
  the value of a text flag such as `--description` is not taken for a
  repository. GitHub Enterprise hosts are refused. The security rules record this as the one credential allowed in a
  task environment. **No `gh` run with a token was made against GitHub**, and
  `gh` has passed no confined acceptance run.
- Version 0.93.0 implements increment 4b of the pull request review contract,
  the GitLab, Azure DevOps, and Bitbucket fetch adapters (ADR-0145). Every host
  kind now has an adapter. **No adapter has run against a real host**: each was
  written from the host's documentation and runs against loopback fixtures
  only, and nothing here posts to a host.
  - GitLab and GitLab self-managed read a merge request, its `diffs`, the head
    tree, and raw files, with the base and head from `diff_refs` (all three are
    recorded for posting). Azure DevOps Services and Server read the pull
    request, its latest iteration and that iteration's changes, the head tree,
    and items, with the base from `commonRefCommit`. Bitbucket Cloud reads the
    pull request, the merge base, `diffstat`, the head tree, and each file with
    its `format=meta`; Bitbucket Data Center reads the pull request, the merge
    base, `changes`, the head tree, and raw files.
  - An adapter never requests a URL that a response names. A page token or
    number is read from a link and the request is built from the adapter's own
    segments; a link to another host leads to no request, and a repeated token
    ends the list.
  - Two refusals are new: `review_host_merge_base_unavailable` (Bitbucket Data
    Center before 8.16.0, or no common ancestor; there is no fallback to the
    target branch's tip) and `review_host_lfs_unsupported` (a Git LFS file on
    Bitbucket Cloud, recorded as the outcome `lfs`).
  - Fixed after an audit of the adapters: a Git LFS file on Bitbucket Cloud is
    the outcome `lfs`, not `fetch_failed`, so ten of them in a row no longer end
    the fetch; a request that the client itself refused counts neither toward
    those ten nor as a success that resets the count; a file 30 components deep
    is requested on Bitbucket Cloud (the client allows 48 segments, after the
    fix to 4a below). Limits the audit found and this change does not fix are in
    `docs/reviews.md`.
  - A repository name is checked by one rule every host shares, so a GitLab
    group path, an Azure DevOps name with a space, and a Bitbucket Data Center
    personal repository are admitted.
  - Not built: GitLab's pacing of raw-file requests, a telling of links and
    submodules apart in an on-demand fetch for GitLab, Azure DevOps and Data
    Center, and any use of a limit header that a `200` carries. The contract's
    list of unverified facts gains each adapter's assumptions.
- Version 0.92.0 implements increment 4a of the pull request review contract,
  review folders and review sessions for GitHub and GitHub Enterprise Server
  (ADR-0144). No adapter has run against a real host: the GitHub adapter is
  tested against loopback fixtures only, and nothing here posts to a host.
  - Core fetches a pull request through a recorded review host into an
    isolated review folder, `reviews-v1/<id>/`, with `pr/description.md`,
    `pr/files.txt`, `pr/tree.txt`, the base and head version of each changed
    file, one diff per file, and `review.json`. Each file version has one
    recorded outcome, and every host path is parsed as a portable relative path
    before anything is written. The fetch is sequential and bounded (1,000
    changed files, 1 MiB a version, 128 MiB, 6,000 requests) and honours the
    host's rate-limit signals. Host kinds without an adapter are refused with
    `review_host_kind_unsupported` before anything is created.
  - A review is a workspace of its own kind with fixed preferences: read and
    write allowed, execution, Git, web fetch, host services, and task
    networking denied. The file layer admits a write only under `scratch/`.
    A review never loads the folder's `AGENTS.md`.
  - A review session offers ten tools: read, list, the six file-write tools,
    `review_fetch_file`, and `review_draft_comment`. The fetch tool downloads one
    listed path from the host into `fetched/` with core building the request,
    within 500 calls and 64 MiB. The draft tool adds, replaces, or deletes a
    draft in the session journal; an inline draft must name a line of the
    file's stored diff. Neither posts anything, and no posting call exists.
  - A review closes when the operator removes it, when its host is removed,
    or when its host record changes. The closing record stops every later turn
    start and tool dispatch (`review_closed`); then the review's turns end and the
    folder is deleted, or the review stays closed with
    `review_removal_incomplete` and a retry. Removing a review host closes its
    reviews first.
  - Session journals record `review.started`, `review.context`,
    `review.draft_set`, `review.draft_deleted`, and `review.closed`.
    `actions list --review <id>` lists one review's model actions.
  - The desktop adds **New Review** beside **New session**, a **Reviews**
    section in the session sidebar, and six `main` commands (`review_skills`,
    `review_start`, `review_progress`, `review_cancel`, `review_info`, and
    `review_remove`). A review session's right-hand panel offers **Files**,
    **Context**, and **PR context**; its terminal is refused.
  - Review paths and limits. A host path is compared after a case fold (each
    character's simple uppercase form, then lowercase, as a volume that folds
    case folds it), so two paths that fold alike are an `unportable_path`
    collision, as are a `.git` or `.OMGCode` component and a device name
    (`COM0` to `COM9`, `LPT0` to `LPT9`) whatever its case. A path over 256
    bytes is unportable, including one asked of the fetch tool. An entry the
    volume already holds under a name that differs only in a way the check
    cannot see makes that version unportable and the fetch goes on; a failed
    create leaves no folder behind. At most 32 reviews are open and 1,024 are
    recorded (`review_limit_reached`).
  - Removing a review host closes its reviews, cancels every review start in
    flight (a start holds the token in memory), and reports, in the CLI and the
    desktop, each review whose folder was left (`review_removal_incomplete`);
    replacing a token cancels the starts too. Closing the application cancels
    starts and reports one that stays as `review_starts_still_running`. The
    review header reads the title, author, and state of an open review from
    `review.json`, once its digest matches the one `review.started` recorded.
    A review session refuses `workspace_git_read` (`git_read_disabled`).
    `omgcode-platform` gains `CreateError::is_name_conflict`.
  - Not done in this increment: the other four adapters (increment 4b), the
    **Drafts** tab, and posting (increment 5). A pull request or file-list
    answer that does not match the documented shape ends the start with
    `review_host_response_invalid`.
  - Fixed after a review of this increment, each with a test (ADR-0144):
    - The review header says "Partial: N of M changed files" and "Incomplete: K
      changed files without stored content" with the counts by outcome, as the
      contract says, and no longer shows an error while the journal is busy: the
      header and the **PR context** tab show the loading line and ask again every
      second, at most 30 times.
    - A start whose progress read answers `busy` after the fetch finished no
      longer ends the dialog's wait and re-enables **Start review**, which could
      fetch the same review twice. The dialog asks again, and after 30 busy
      answers in a row says that the review may have been created.
    - The PR context fences the description: each line starts with `| ` and a
      line says where it ends, so a description cannot forge a field, its own
      end, or a file of the list.
    - `review.json` and `pr/files.txt` stay inside their 1 MiB limits. The fetch
      counts the largest record of a file before it downloads the file, drops
      the notes of a record that no longer fits, and ends the list, marked
      partial, when even that does not fit. About 900 changed links with
      250-byte paths could fail the whole fetch after the downloads. `review.json`
      is written compactly.
    - Registering a workspace or granting a folder fails closed when the review
      folder root cannot be found, and, while the first review has not created
      the root yet, refuses a directory that holds the folder it will be created
      in.
    - `review_fetch_file`: one call at a time changes a review's ledger
      (`<id>.ledger.lock`; a second call is refused with `review_busy` and sends
      nothing), so its 500-call and 64 MiB budgets cannot be overrun. A file
      stored before a failed ledger save is counted by the retry when its bytes
      are the host's, instead of `review_unavailable` for good, and a failed save
      removes its temporary file. Removing a review removes its ledger, temporary
      file, and lock, and stays incomplete while one is left; a start sweeps
      them for a closed review whose folder is gone.
    - A review folder counts as deleted only when nothing is at its place, not
      when the deletion fails with a not-found error that can name an entry inside
      it.
    - A path that the review text shows as an escape can no longer be stored:
      `ReviewPath` also refuses U+061C, U+200E, U+200F, and U+FEFF, and a test
      keeps the two character sets equal, so the path in the context is the path a
      draft names.
    - A request may have 48 path segments (it was 32), so the contents request
      for a path of 30 components (34 segments) is no longer refused.
    - A draft body with a bidirectional embedding, override, or isolate is
      refused, and a carriage return and line feed pair is accepted as a line
      feed.
    - The review starts in flight end once a host's removal or a token's
      replacement is recorded, or may be (an uncertain journal write), and never
      for a change that core refuses, however late (a stale revision, an unknown
      host, settings that changed during the dialog or while the call waited for
      the store). The shared removal tells the desktop's `ReviewTurns`
      (`host_unbound`); the cancel is still cooperative, and the contract says
      what a start that passed its last check does.
    - **Remove review…** takes the settings-change flag after its confirmation,
      for the closing record only; held across the dialog it made a start that had
      finished downloading fail with `settings_change_running`.
    - Two different versions of more than 50,000 lines are not compared (the diff
      outcome is `too_large`, and both versions are stored): in a debug build the
      comparison took 1.2 to 3.3 seconds at 40,000 lines and over a minute on 1 MiB
      of lines drawn from a few values, and cannot be cancelled. Release timings
      were not measured.
    - `pr/` keeps 1 MiB free of its 128 MiB for `pr/files.txt`, which is written
      after the versions; a start looks at a cancel once more before it records
      the review; a rate-limit reset time from a host cannot overflow the wait;
      the host help text no longer says that removing a host always deletes the
      folders; and the contract says that the PR context is recorded when the
      review starts and that four adapters (for six kinds) remain.
    - A start also deletes the folder of a closed review once it is a day old and
      still the recorded one. A start that failed before it had a session, and
      could not delete its folder, left a closed review that no session could
      retry, and the sweep skipped it because a record named it.
    - A test pins that a rename, a delete, and an edit of a fetched file in
      `pr/` are refused (the source of a rename was already checked).
    - The trusted CLI's `review-host remove` closes the host's reviews but
      deletes no folder, because it cannot see a turn in the desktop application;
      every review is reported as `review_removal_incomplete` and removing it in
      the desktop finishes it.
    - Fixed after a second review of this increment, each with a test:
      - The review header drops the pull request's title the moment an open
        review is shown as closed; a failed read of the closed review kept the
        old title.
      - A request with too many path segments is refused with a message that
        says 48, not 32.
      - The contract says that `review-host set-token` closes no review.
      - A host removal that closes several reviews judges the turns of each on
        its own (`ReviewTurns::stop` returns the reviews whose turns ended):
        one turn that does not end within 60 seconds left every review's folder
        in place, against the contract that one review that cannot be finished
        does not stop the others.
      - The documents no longer say that a removal or a replacement ends a
        review start or revokes the old token: the start is asked to stop, a
        request already sent completes with the token it loaded, and the old
        token stays valid at the host until the operator revokes it there. They
        also say that a replacement whose journal write is uncertain cancels
        the starts and still reports the error.
      - The contract says that a start writes nothing into the review folder
        after its review is recorded, so a removal that deletes the folder then
        meets no writer.
      - The contract says that a cancel is looked at for the last time just
        before the review is recorded and ends no start after it (a test cancels
        from inside the session's preparation), that a start that fails deletes
        the folder it created by name without the record check, and that a
        summary read begun just before a closing may return once more.
    - Pinned by a test, as the second review questioned them and they were
      right: a path of control characters counts at its escaped size in the
      room budget, and a second distinct file replaces the ledger that the first
      wrote.
    - Questioned by the third review and found to be as designed. A new test
      pins that a start writes nothing into the review folder after the review
      is recorded: a folder that a removal deleted stays gone, and one that it
      could not delete (on Windows the start's own handle keeps it open) is
      left as the removal found it. An existing test
      already pins that a directory that holds the folder a first review will
      create the root in, or any ancestor of it, is refused while a sibling is
      allowed.
- Version 0.91.0 implements increment 3 of the pull request review contract,
  review hosts (ADR-0143).
  - The operator can record a review host: a name, one of eight kinds
    (`github`, `github_enterprise`, `gitlab`, `gitlab_self_managed`,
    `azure_devops`, `azure_devops_server`, `bitbucket_cloud`,
    `bitbucket_data_center`), the base URL a self-hosted kind needs, the
    organization an Azure DevOps host needs, and one token. A host gets an
    immutable identifier. At most 16 exist, and a name is 1 to 32 characters
    of `a-z`, `0-9`, and `-`. Core refuses, and never rewrites, a self-hosted
    base URL that is not `https` or that has a trailing slash, an IP literal,
    `localhost`, a `.local` name, user information, a query, or a fragment.
    The control journal gains `review_host_added`, `review_host_token_bound`,
    and `review_host_removed`, none of which holds a token, so an older build
    refuses a data folder that has one.
  - The token is kept in protected OS storage (DPAPI on Windows, the Secret
    Service on Linux), stored before the journal binds it and deleted only
    after the removal or replacement is recorded. Core accepts 1 to 4,096
    bytes of visible ASCII with no space. A credential identifier bound to a
    review host cannot also be bound to a provider profile, package origin, or
    ChatGPT sign-in. Only core's checked load reads a token.
  - Core has the HTTPS client that the later fetch adapters will send
    through. A caller gives path segments and query pairs, never a URL, and
    the token goes only to the host's REST origin. A redirect to another
    origin or scheme, or to a target with a user name or a password, is never
    followed (`review_host_redirect`); one within the origin is followed twice
    at most. Cloud kinds need global unicast addresses, as
    web fetch does. A self-hosted kind may also resolve to `10.0.0.0/8`,
    `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10`, and `fc00::/7`, never
    to loopback or link-local. The connection is pinned to the checked
    addresses. Only `GET` is sent, JSON stops at 8 MiB, a file at 1 MiB and
    one byte, connecting times out at 10 seconds and a request at 60, and an
    error carries a fixed code and no server text, URL, or token. A request
    that waits for one of the four slots ends at its deadline or when it is
    cancelled, and a deadline that has passed is a timeout even when a slot
    is free, the process allows four name lookups at once, shared by every
    client and counted until the system call returns, a redirect keeps a
    fixed `api-version` and the
    16 KiB URL limit, a file read ends at its one extra byte, which
    `exceeds_file_limit()` reports and an adapter must check (the read itself
    is not an error), and a `Link` header sent as several lines is joined.
  - Removing a host records the removal first, then runs one hook, then
    deletes the token. The hook closes the host's reviews and is empty until
    review folders exist, so a later increment changes one place for the CLI
    and the desktop. An item that cannot be deleted is `credential_orphaned`.
    A removal record whose write failed after it began may be on disk, so
    the item may no longer be listed: that is `credential_removal_uncertain`,
    which names the kept item and deletes nothing.
  - The trusted CLI gains `omgcode review-host add`, `list`, `set-token`, and
    `remove`. A token is read from standard input only. `set-token` replaces
    a host's token and is an intentional addition to the contract, because
    rotating a token would otherwise mean removing the host. `capabilities`
    reports `review_hosts` and `review_fetch: false`.
  - The `settings` window gains a **Review hosts** page, first under
    **Reviews**, with three commands (`settings_add_review_host`,
    `settings_set_review_host_token`, and `settings_remove_review_host`),
    which makes 87 commands and 47 in `settings`. **Add host…** takes the
    token once in a write-only field and shows the scopes each kind's
    documentation recommends. Rust checks every field before any dialog, and a
    native confirmation names the kind and the one REST origin the token is
    sent to. **Remove…** is confirmed natively and names how many reviews it
    closes. **Set token…** shows no dialog, and a token typed but not sent
    stays only in the field of the same name, kind, and REST address, so a
    host removed and added again at another address starts empty.
  - Not yet available: no fetch or posting adapter, review folder, review
    session, or **New Review** button exists, so nothing sends a request to a
    recorded host and no host has been shown to work. The client is tested
    against local fixtures only. No native dialog of the new commands was
    observed, and no Linux check ran locally.
- Version 0.90.0 implements increment 2 of the pull request review contract,
  review skills (ADR-0142).
  - A skill now records a `purpose`, `general` or `review`. The operator
    chooses it at import with `skills add --purpose review` or the new
    **Review skills** page, and it is never read from the package. `skills
    list`, `show`, and every other skill output name it. The control
    journal's `skill_added` record carries it only for a review skill, so an
    older build refuses a data folder that has one.
  - A review skill has only the application setting; a workspace setting is
    refused with `review_skill_application_only`. The per-turn selection
    (`chat --skill` and the `main` window) offers and loads only general
    skills and refuses a review skill with `review_skill_not_selectable`.
  - Core can bind one enabled review skill to a session when it is created.
    The binding records the skill's identifier, name, and `SKILL.md` digest
    as `review_skill` in `session.started`. Every turn loads the skill as a
    labelled untrusted message that is never journaled, rechecks it before
    each request and tool dispatch, and fails with `skill_withdrawn` when it
    was disabled, removed, or replaced; after a re-enable the next turn runs.
    A well-formed per-turn selection is
    refused with `skill_selection_not_offered`, after the shape checks every
    session gets. The session index (now version 2) records the bound
    skill's name, and `session_skills` lists no skill for a bound session,
    so the composer offers none. Migration 2 keeps every row
    and re-inspects only those an older build marked `invalid`, and a version
    2 index that lacks an expected column is rebuilt.
  - The `settings` window gains a fourth sidebar group, **Reviews**, with a
    **Review skills** page. **Import review skill…** is a new command,
    `settings_import_review_skill`, that sends only the revision. Each review
    skill has the application select, natively confirmed before it enables,
    and **Remove**. No workspace is listed. The **Skills** page lists only
    general skills.
  - Not yet available: no review session can be created, so the binding is
    exercised by core and app tests only. No real model and no native dialog
    were observed with this change.
- Pull request reviews are defined as a contract only, in `docs/reviews.md`
  and ADR-0141. A **New Review** button will open a session that reviews one
  pull request on a registered GitHub, GitHub Enterprise Server, GitLab, Azure
  DevOps, or Bitbucket host. Core, not the model, will fetch the whole base and
  head versions of up to 1,000 changed files into an isolated review folder in
  application storage. The model will read and list them, write only in
  `scratch/`, fetch other listed files of the head, and draft comments that the
  operator posts after a native confirmation. Review hosts and review skills
  get their own pages in the `settings` window, and review sessions a
  collapsible **Reviews** sidebar section. The security rules gain a **Pull
  request reviews** section for the implementing changes. Nothing is
  implemented. Documentation only; no application version is bumped.

- Version 0.88.0 shows on each workspace's page in the `settings` window
  whether the model's Git tools are offered, and on Windows grants the Git
  worker's folder from there (ADR-0139). A **Git worker** line under the
  **Git** row says **Ready** or **Not offered** and why: no `omgcode`
  executable beside the desktop application, a workspace folder that cannot
  be used, a grant of the workspace that is pending or being revoked (named
  first, since it refuses every run; revoking it is the fix), a worker's
  folder that cannot be opened now, a sandbox that cannot read the worker's
  folder (named), or one without its read-write grant on the workspace
  folder. Before this, both Git tools were withheld
  without a word when the worker's folder had no grant, including after a
  release folder was deleted and extracted again. **Grant the
  Git worker's folder…** calls the new `settings_grant_git_worker_folder`
  command with the revision and the workspace only. Rust finds the folder
  from the `omgcode` executable, refuses it unless it is the missing piece or
  when it is a drive root or the home folder or one of its ancestors, and
  grants read and execute after one native confirmation that names the
  workspace and the folder and says everything in it becomes readable. The
  folder's identity is captured before the confirmation, and the grant is
  refused when another folder was put at the same path meanwhile. A grant on
  a deleted folder cannot be revoked, and a failed revocation refuses every
  run of the workspace, so the confirmation and the line say to leave that
  grant listed; a copy extracted over the kept folder's files keeps its grant.
  Core adds `git_worker::worker_state`, `too_broad_to_grant`, `WorkerFolder`,
  and `grant_worker_folder`; `worker_offerable` keeps its result. The
  worker's folder is captured first and named by its own canonical path, so a
  link put at its path is checked and named as the folder it leads to.
  Granted folders, Claude Code folders, and the worker's folder now share one
  root and home check, which compares both paths in the drive-letter form on
  Windows and, where it allowed them before, refuses every folder but a root
  when `USERPROFILE` or `HOME` is unset or cannot be opened. The run check,
  profile assignment, and the worker state share one rule for an unsettled
  grant, which refuses what it did before. The
  desktop has 83 commands, 43 in `settings`. No native dialog was observed and
  the running application was not driven.
- Version 0.87.0 has toolchain discovery propose a **GitHub CLI** profile,
  `gh` (ADR-0138). On Windows it finds the installer's `Program Files\GitHub
  CLI` and any `PATH` folder that holds `gh.exe`; on Linux, `/usr/bin`,
  `/usr/local/bin`, and a `gh` on `PATH`. A folder named `shims`, such as
  Scoop's or asdf's, is skipped, even when its `gh` is a link. The detector
  adds one root and `PATH` entry: the folder that holds `gh`, or the folder
  of the file that a linked `gh` points to. Windows folders are
  compared ignoring case, so one installation gives one proposal. Like every
  proposal, it also gets the system roots,
  `System32` on Windows and `/usr` on Linux, so a `gh` in `/usr/bin` adds no
  root of its own. A link to a file of another name, or into a `shims`
  folder, is not proposed. Each proposal sets `GH_PROMPT_DISABLED=1` and
  `GH_NO_UPDATE_NOTIFIER=1`, records no token, and is marked not qualified,
  since no confined run was made with it. Model runs have no network, so
  commands that call GitHub, such as `gh pr view`, fail; a new note says so.
- Each workspace row in the sessions panel has a **New session** icon button
  before its session count. It opens the dialog with that workspace selected,
  or says that the folder is not a registered workspace (ADR-0130).
- Version 0.82.0 sends the workspace's `AGENTS.md` to the model as project
  instructions (ADR-0125). A tool-enabled turn whose workspace has `model_tools`
  on and an effective `read` state of `allow` reads `AGENTS.md` from the
  workspace root through the file broker, after an unaudited check that it
  exists, and sends up to 32 KiB of it as one labelled, untrusted user-level
  message after the saved preferences and before any skill and the history,
  with every request of the turn. Before, the model had to read it as a tool
  call: in the operator's session `cd2030e3` it read the first 23,552 of 29,993
  bytes in two slices and never saw `## Required reading`, the working
  practices, the delegation rules, or the pull request format. The text is not
  history: it is never recorded, replayed, or summarized, and the next turn reads
  the file again. The request manifest records its SHA-256, size, and whether it
  was cut, never the text, and shows what the request was prepared with, not that
  a provider received it (a version-3 journal only; a turn in an older session
  sends none, and 0.81.0 and earlier refuse a journal that has the field). The
  pre-turn trigger counts the message. The runtime rechecks `read` before every
  request, the first included, and ends the turn as
  `project_instructions_withdrawn` when it no longer allows the read. A missing,
  empty, non-UTF-8, unauthorized, or nested file loads nothing. The Context tab
  does not count it, as it does not count skills. The text is repository-controlled
  and sits at user level ahead of the task; setting `read` to `prompt` stops it
  being sent. Tested with a scripted provider only; no real model, ChatGPT plan,
  or Claude Code turn, and no prompt-injection test.
- Version 0.82.0 shows the ChatGPT sign-in address in the `settings` window
  (ADR-0127), amending the part of ADR-0093 that kept it from the window. A new
  `settings`-only command, `settings_chatgpt_sign_in_address`, returns the
  running sign-in's address, or `null`, which brings the policy to 80 commands
  (40 in `settings`). While a sign-in waits, the window asks every half second
  until Rust has it, then shows it in the wait bar in a read-only field with a
  **Copy address** button, so an operator whose browser did not open can paste it
  into one. Rust keeps the address only while the browser step runs, and only an
  OpenAI sign-in address. It holds `state`, `nonce`, and the PKCE challenge,
  never the verifier. Claude's sign-in runs in its own console window and is not
  covered. The clipboard helpers moved to `ui/clipboard`, which the settings
  window may import; the main window's import path still works.
- The **New session** dialog accepts a provider, model, and reasoning effort
  with the title. Provider dropdowns use **Local**, **Subscription**, and
  **Cloud API** groups, sorted by name within each group (ADR-0120).
- The **Context** tab shows recorded session totals for input tokens, output
  tokens, and both combined (ADR-0121).
- Version 0.81.0 makes the Terminal tab the operator's own shell (ADR-0124,
  superseding decision 5 of ADR-0072). **Start terminal** shows a native confirmation that
  names the program and the workspace folder, then runs Windows PowerShell on
  Windows, or `$SHELL`, `bash`, or `sh` on Linux, in the open session's
  workspace folder through a pseudoterminal. It runs as the operator, outside
  the sandbox that model commands get; no model tool can type into it, and its
  output is never journaled or sent to a model. Five new `main` commands,
  `terminal_open`, `terminal_input`, `terminal_resize`, `terminal_ack`, and
  `terminal_close`, bring the policy to 79 commands (37 in `main`). At most four
  terminals are open; the tab offers one per session, which keeps running while
  its tab is hidden. Output is queued in a bounded queue, throttled, and held to
  1 MiB sent and not acknowledged by the screen, so a screen that falls behind
  stops the shell instead of growing a queue. Input is sent in order; a longer
  paste goes in pieces that never split a bracketed paste's end marker, and a
  refused later piece is followed by that marker so the shell is not left inside
  the paste, wherever in the queued input a marker falls; a refused marker is
  offered again, other input is refused until it is accepted, and a terminal that
  never takes it is closed with a reason.
  Closing hangs the terminal up (SIGHUP to
  the shell's process group on Unix) and then ends the shell and its process
  group; closing the application does this to every terminal, refuses new ones,
  and waits, through a lock with no deadline, for a start under way, so its shell
  is closed too; a start that fails after its shell started waits, for at most a
  second, until that shell is confirmed gone, and so does one that cannot get a
  thread to wait for the shell; a shell that is still unconfirmed then is reaped
  by a thread and counted, and shutdown waits for the count and reports what
  remains, including a shell whose end could not be confirmed, as
  `shells_still_running`. A closing terminal keeps counting and stays where
  shutdown looks until its shell has ended; on Unix a shell is signalled only
  while it has not been reaped; a folder that goes away during the confirmation
  starts nothing; shutdown asks every chat turn to stop before it closes
  terminals; a failed start ends its terminal without dropping the master side,
  and a shell it could not confirm gone still holds one of the four places; a
  timeout on waiting for the screen ends only a wait for room; every close waits
  for the shell to be seen to end after the
  kill; shutdown leaves terminals listed while it closes them and forgets only
  those whose shells are known to be gone; a terminal whose output has ended but
  whose shell lives still holds its place; and a screen that has not acknowledged
  anything for five seconds after the shell has ended, or output that is still
  arriving ten seconds after it, no longer holds the terminal's place. A webview that goes away ends its shell, and a terminal whose
  shell has ended, either way, closes its input so its writer thread ends and
  takes no more input. The webview
  draws the screen from `@xterm/headless` (the parser and buffer only) and its
  own inert rows, because the full `@xterm/xterm` needs inline styles that the
  content security policy refuses. Titles, links, clipboard writes, and mouse
  modes in the output are ignored; there is no mouse reporting. New
  dependencies: `portable-pty` 0.9.0 and `@xterm/headless` 6.0.0. Tested against
  a real PowerShell through ConPTY on Windows and a real shell on Ubuntu 24.04
  under WSL, and in jsdom and the browser mock. Not observed: a terminal in the
  running desktop application, and a Linux desktop session.
- Version 0.81.0 also has toolchain discovery propose a **Git** profile
  (ADR-0122). On Windows it finds
  Git for Windows, a per-user installation, and any folder with `cmd\git.exe`
  that `PATH` leads to; on Linux, `/usr`, `/usr/local`, and a `git` on `PATH`.
  It roots the installation, puts `cmd` on `PATH` on Windows, sets
  `GIT_TERMINAL_PROMPT=0`, and is marked not qualified, since no confined run was
  made with it. Runs are offline, so `clone`, `fetch`, `pull`, and `push` fail.
- Version 0.81.0 also has the **Context** tab show the saved compaction
  threshold and, when the saved context size is what holds the trigger below
  it, a note with the trigger, the
  threshold, and the context size that would let the threshold apply
  (ADR-0123). With a 256,000-token context, a 10,240-token output reserve, and
  a 400,000-token threshold the trigger is 245,248 and the threshold needs
  410,752. `session_context_breakdown` gains `compact_threshold` and
  `context_needed_for_threshold`.

- Version 0.80.0 lets an operator grant a workspace folders outside it
  (ADR-0118, amending ADR-0063, ADR-0070, and ADR-0107). A granted folder
  records one existing directory, a name, and independent `read`, `write`, and
  `execute` flags; a workspace holds 16 at most. The workspace's own `read`,
  `write`, and `execute` preferences still decide whether a call is denied,
  asks, or runs, and a flag the folder lacks denies the operation. The folder
  must not be a drive root, the home folder or an ancestor of it, application
  storage, the workspace or anything containing or inside it, or overlap
  another folder of the workspace. The trusted CLI gains `workspace
  folder-add`, `folder-set`, `folder-remove`, and `folder-list`. The
  `settings` window gains a Granted folders block on each workspace page with
  Read, Write, and Execute tick boxes (ticking Write ticks Read, because every
  write tool reads first, and clearing Read or Execute clears Write when both
  are off; a folder with Execute shows Apply again where the sandbox has
  permissions to set, to finish a change that failed halfway); Rust opens the
  native folder dialog and
  a native confirmation, a request carries no path, adding or ticking
  confirms, and narrowing or removing does not. Three settings-only commands
  are added (73 commands, 39 in `settings`). A granted folder is a file-layer
  scope: the broker, file audit, approvals, action journal, and checkpoint
  store address it by its own identifier, opened through its parent and
  checked against its recorded identity and creation time. The model's eight
  file tools take an optional `folder` name, advertised with its allowed names
  only when the workspace holds a folder that carries what the tool needs (the
  read and list tools need `read`, the write tools need `write` and `read`), so
  a workspace with none sends the same definitions as before. An unknown name
  or a missing flag is the recoverable `folder_not_granted` or
  `folder_access_denied`, recorded as refused. Approval digests bind the
  folder, summaries and the review name it, and the action journal records
  `@<name>/<path>`. An edit or delete keeps its checkpoint in the folder's own
  `.OMGCode`. A folder with `execute` joins the command sandbox, read-only or,
  with `write`, read-write; on Windows it gets a recorded container grant,
  applied after the folder is recorded and revoked before it changes or goes,
  and a run refused for lack of it names the folder. Losing `execute`, losing
  `write` while `execute` stays, and removal count as a container revocation
  and stop a running command, which the CLI and the desktop wait for even when
  the change then fails. Widening is recorded before its container grant and
  narrowing revokes first, only an `active` grant of the wanted level counts as
  matching, and a failed add revokes the grant it made. On Windows, new folder
  entries record their owning grant ID, and either add path refuses a directory
  already used by the other for that workspace. Claude Code sign-in folders
  and workspace folder grants cannot overlap in either registration order.
  Saved tool results and summaries that include them replay only while every
  original folder grant still has `read`. Reusing a folder name does not
  authorize old results. Command results record the external folder grants
  available when the sandbox started. Saved command output also requires
  those grants to retain `execute`. Each model request rechecks its folder
  access. Only core workspace results supply folder IDs for these checks.
  File reads check the whole file for the configured server token
  before any slice. A protected file can return a redacted whole-file result
  if it fits. Replay restores the call ID on compact errors. The
  request estimate for tool definitions stays 11 KiB and adds exactly the bytes
  of the workspace's folder names (`folder_schema_bytes`; 6,002 for 16 names of
  32 characters). Three new events (`granted_folder_added`,
  `granted_folder_access_changed`, `granted_folder_removed`) mean a build before
  0.80.0 cannot open a settings journal that holds a folder. On Windows an edit
  or delete in a folder whose permissions name an untrusted principal is
  refused by the broker, as for a workspace; create, rename, directory
  creation, read, and list work. Removing a folder whose directory was deleted
  needs the directory again to revoke its container grant. Checked on Windows
  with the core, CLI, app, desktop, and doc tests (2,378 passed; the run
  `an_ungranted_package_cache_root_fails_the_run` failed once with `Access is
  denied` while starting the CLI and passed in two reruns), Clippy, rustfmt,
  the UI type check, Biome, and 1,007 Vitest tests, with the real broker and
  real access-control changes on temporary folders. No real model addressed a
  granted folder and no native dialog was observed. The register now lists
  ADR-0114.
- Version 0.79.0 lets the model read a file larger than one tool message in
  slices (ADR-0114, amending ADR-0026 and ADR-0063). `workspace_read_file`
  takes an optional `offset`, a byte position from 0 to 1 MiB. `max_bytes`
  (1 to 15 KiB, default 8 KiB) now limits the text one call returns, not the
  file; a file over 15 KiB used to be refused and could not be read at all. The
  core reads the file whole through the unchanged broker, which still refuses
  one over 1 MiB, and returns the longest slice that starts at `offset`, holds
  at most `max_bytes`, ends on a character boundary, and fits the 16 KiB tool
  message once encoded as JSON. The one exception to `max_bytes` is a first
  character wider than it, which is returned whole so a successful slice that
  holds text advances; the message limit has no exception, and a first
  character that cannot fit it is `output_too_large`. A turn now accepts no
  tool message limit below 128 bytes, and a recoverable refusal whose standard
  label does not fit the selected limit is sent in a compact fixed form, so a
  small limit no longer ends the turn. This also fixes a file under 15 KiB that was
  refused as `output_too_large` because quotes and newlines are longer once
  escaped. A read of a whole file from its start keeps its result. Any other
  read adds `offset`, `bytes`, `total_bytes`, `truncated`, `next_offset` while
  text remains, and the file's `sha256`; the model continues by passing
  `next_offset` as `offset`. An offset inside a multi-byte character is
  `offset_not_boundary` and one past the end is `offset_out_of_range`; neither
  is moved. The runtime does not detect a file that changes between slices; a
  changed `sha256` shows it to the model. The read approval digest now binds the
  offset (domain `omgcode-file-read-v2`), so a read approval recorded before this
  version is stale and the next call records a new one; the approval summary
  and review show the starting byte when it is above 0. The advertised tool
  definitions grow by 293 bytes to 10,869, inside the 11 KiB allowance. The
  `ToolArguments::ReadFile` variant gains `offset`, so it is a minor version.
  `MAX_FILE_BYTES`, the 16 KiB message bound, and the 256 KiB turn bound are
  unchanged. One behaviour changes: a read of a file larger than `max_bytes`
  returns its first slice with `truncated` instead of being refused. Checked with the core, app, and CLI tests and Clippy on Windows,
  against a scripted model and the real broker; a real model was not run.
- Version 0.78.0 puts the three copy buttons of a reply, **Copy Markdown**,
  **Copy text**, and **Copy image**, on your prompt and on each tool call card
  (ADR-0117, amending ADR-0068). A prompt has them under its text, in a group
  named **Prompt actions**; it is shown as typed, so its first two buttons copy
  the same text. A tool call card has them at the end of its body, in a group
  named **Tool call actions**, so they show while the card is open and a click
  on the summary still only opens or closes it. **Copy Markdown** writes a
  heading with the tool, then the arguments and the output each in a code fence
  longer than any run of backticks inside it, then the result. **Copy text**
  writes the tool and arguments, the output, and the result row without Markdown
  symbols. **Copy image** paints the open card without its buttons, within the
  bounds a reply's image has, so a long output that scrolls in its block is cut
  at the block. A part a call does not have is left out. Both texts are built
  from the recorded entries, not read back from the page, so they do not depend
  on whether a card is open, and bidirectional overrides become the same visible
  markers as in a reply. The clipboard is still written only on a click and read
  by nothing. Checked with the frontend type check, Biome, and Vitest with a
  stubbed clipboard, canvas, and layout; a copy to the real clipboard in the
  desktop app was not observed.
- Version 0.76.0 adds working rules to the compiled base prompt, which is now
  version 0.1.5 (ADR-0113, amending ADR-0008). The model is told to be
  critical and not agreeable by default, to say when a better approach exists
  or the user's reasoning is wrong, not to invent facts, to verify material
  claims when its tools allow it, to flag likely bugs, edge cases, unsafe
  assumptions, missing evidence, and missing tests in code, and not to call
  code or tests correct unless it verified them. It reasons thoroughly but
  explains briefly, writes technical descriptions, explanations, and
  procedures in ASD-STE100 Simplified Technical English, and ends each final
  answer to the user with a 0% to 100% confidence score that reflects the
  evidence. The rules are merged into the prompt's existing sections, not
  appended, and grant no permission; the authority sections are unchanged. It
  is a minor version because the public `BASE_PROMPT_VERSION` and the prompt
  digest change. The prompt grows by 1,011 bytes per request. The core test
  pins the new version and digest. How well a real model follows the rules was
  not observed.
- Version 0.75.0 groups the tool calls of a turn into one card that is closed
  until the operator opens it, and raises the built-in tool-enabled turn
  timeout from 120 to 300 seconds (ADR-0112, amending ADR-0077 and ADR-0065).
  The `main` window's transcript used to show every tool request and result
  as a row of its own, which put a long list between the operator's prompt and
  the model's reply. A run of tool activity now starts at a tool request or
  result and continues through further ones and the request manifests between
  them; any other entry ends it, and a manifest after the last call stays
  outside. Entries are never reordered, so a model that speaks between calls
  gives one card on each side of its message. The summary shows the number of
  calls, up to four tool names, and how many calls failed or were denied, so a
  closed card hides no problem; inside, each call keeps its own row. A search
  hit inside a closed card opens it. No card state is stored, so a reload
  closes every card, and the journals, approvals, and the **Processes** and
  **Web** tabs are unchanged. The turn timeout was already a saved setting
  (**Tool-enabled turn timeout (seconds)**, 1 to 3600, and `chat
  --turn-timeout-seconds`); only the default changed, for a preferences file
  or request that omits it. A value already saved, including 120, is kept, so
  change it in the `settings` window to use the new length. It is a minor
  version because the public `DEFAULT_TURN_TIMEOUT_SECONDS` changes value.
  Checked with the frontend type check, Biome, and Vitest (994 tests, with
  the bundle checks after a rebuild) and the `omgcode-app` tests; the card was
  not observed in a running application with a real model.
- Version 0.74.0 lets a desktop session choose a Claude Code connection and
  run its turns through the operator's signed-in `claude` program, and adds,
  grants, and revokes the connection in the `settings` window, where Add
  finds the program, creates the sign-in folder, grants it, and starts
  Claude's own sign-in (ADR-0111, amending ADR-0109 decisions 2 and 10). It
  is a minor version because the public `DesktopConfig` gains `claude_code`
  (a `ClaudeCodeHost` with the relay, the program search, and the sign-in
  parent), `ProviderProfileView` gains `claude_code`, and the new
  `FilePurpose`, `ClaudeCodeHost`, `ClaudeCodeSignIn`,
  `start_claude_code_sign_in`, `ClaudeCodeAddRequest`,
  `ClaudeCodeConnectionRequest`, `ClaudeCodeView`, and
  `ClaudeCodeGrantView` are exported; `SettingsPrompt::pick_file` has a
  default that cancels and the new `SettingsPrompt::start_claude_code_sign_in`
  one that refuses. Core exports `claude_code_program_candidates` and
  `CLAUDE_CODE_PROGRAM_NAME`, and the platform crate
  `process::start_in_new_console`. The `main`
  window's model box lists every recorded `claude_code` connection as
  Claude Code. Choosing one needs the native confirmation, whose text names
  the `claude` program and the sign-in folder and says that each turn's
  messages, instructions, selected skills, and tool results go to that
  program and through it to Anthropic. The session record keeps the label
  `claude-code:<profile>`, the one the CLI writes into request manifests,
  and the profile's identifier in a new optional `profile_id` field that
  only a Claude Code choice writes; a build before 0.74.0 finds a file with
  one unreadable and treats it as empty. Every turn opens the settings store
  again: a removed profile, another kind, another label, or another profile
  added under the same name refuses the turn with
  `session_connection_stale`, and status and reselection apply the same
  rule, so such a replacement needs the session's confirmation again. Core's
  `resolve_claude_code` checks the program, the sign-in folder, and on
  Windows every grant before any process starts, failing with
  `claude_code_unusable`, and the profile it resolved must carry the
  identifier the session confirmed. The desktop passes the `omgcode` executable in the
  folder of its own canonical executable as the MCP relay, when that file
  exists; without one a turn starts nothing. The model box offers the
  aliases `sonnet`, `opus`, `haiku`, `fable`, `sonnet[1m]`, and `opus[1m]`
  without asking a server, and the **Effort** box `low`, `medium`, `high`,
  `xhigh`, and `max` (core's new `CLAUDE_CODE_EFFORTS`). Shutdown waits at
  least core's 30-second `CLAUDE_CODE_TURN_STOP_WAIT` while a Claude Code
  turn runs. The desktop's `--provider-profile` launch argument and
  `omgcode models` still refuse the kind with `claude_code_cli_only`, whose
  message now also names a desktop session's own choice, and core's
  selectable check still keeps it from being the global selection. The `settings` window offers Claude Code last in its add
  dropdown, hides the endpoint and key fields for it, and says what Add
  does. The new `settings_add_claude_code` takes the revision and a name.
  Rust takes the first `claude` (`claude.exe` on Windows) in at most 128
  folders of the operator's `PATH`, then in the native installer's
  `~/.local/bin`, that core accepts. Core's new
  `claude_code_program_discoverable` skips one whose folder is, or lies
  inside, application storage, the development root, or a workspace, where
  a model could have written it. Rust opens a native file dialog (filtered
  to `.exe` on Windows) only when no other file exists; it creates a new, empty sign-in folder with a random
  name under `omgcode-claude-code` in the per-user local data folder and
  removes it again when the add is cancelled or refused. Core's checks run
  before the confirmation, and one confirmation names the program, the
  folder, and on Windows the four folders to grant, before core records the
  connection. On Windows the same Add grants them, refusing first when no
  relay sits beside the application, and then starts Claude's own `claude
  auth login` in a console window of its own, outside the sandbox, with the
  folder as `CLAUDE_CONFIG_DIR` and working folder and an environment built
  from nothing that sets `CLAUDE_CODE_SAFE_MODE`; OMGCode waits for nothing
  and never reads the folder. Elsewhere the confirmation names the terminal
  command. A grant that fails, or a sign-in that does not start, leaves the
  connection recorded and names that command. A failed write of the
  settings journal, which may still have recorded the connection, keeps the
  folder and fails with the new `connection_uncertain`, naming the folder
  and that command. The sign-in starts only for that new folder, so signing
  in again is removing and adding the connection, after revoking its
  folders on Windows; the row says which. On Windows `settings_grant_claude_code` grants the
  connection's AppContainer its program, sign-in, runtime, and relay
  folders again after a confirmation that names all four, and
  `settings_revoke_claude_code` revokes them after a confirmation and waits
  up to 30 seconds, with the settings store released, for the connection's
  turns to end; a revocation that stopped after recording its withdrawal
  says whether they ended. A connection's row shows **Per session**, its
  program, its sign-in folder, how to sign in again, and on Windows its
  grants with **Grant folders** and **Revoke folders**.
  `settings_add_connection` still refuses the kind, now naming the new Add. The desktop policy table grows to 70
  commands, and the `settings` capability allows the three. Tests cover the
  desktop service with a scripted prompt that records each sign-in and an
  empty program file (adding a program found on the search path, skipping
  one in a workspace and one in a folder below it, with one confirmation, a new empty folder, and on
  Windows four active grants and one recorded sign-in with its environment,
  revoked again; the file dialog when nothing is found; a cancelled dialog,
  a declined confirmation, and core's refusals, which record nothing and
  leave no folder; on Windows, Add refused without a relay and a sign-in
  that does not start naming the terminal command; a session's
  choice, dialog, label, aliases, and efforts; a declined choice; the global
  refusal; a removed connection going stale; a connection added again under
  the same name going stale until it is chosen again; a revocation with nothing
  granted; a turn refused without a relay; on Windows, the grant's refusal
  without a relay, its four-folder confirmation, and a turn refused for a
  missing grant; elsewhere, the grant's platform refusal), the revocation
  error text, the session record's `profile_id` shape, the add
  confirmation, the sign-in environment built from nothing, the terminal
  command's quoting, the new folder's removal, the uncertain add's message,
  core's program search order, its bound that keeps the installer's
  folders, and discovery skipping storage, the root, a workspace, and a
  folder below one, the console start on Windows of a fixture that waits
  for a release sent only after the start returned,
  core's effort list, the policy and layer tests, and the
  windows against a fake transport and the mock backend. `claude auth
  status --json` of `claude` 2.1.325 with the sign-in's environment and a
  new folder reported that folder and not signed in. No Claude sign-in was
  completed through OMGCode, no desktop turn of the real or the fake
  `claude` ran, and the Linux desktop turn, which needs a delegated cgroup
  v2, is not verified.
- Version 0.73.0 adds **Allow host** to a web fetch review in the desktop
  approvals window and raises each workspace's host allowlist from 32 to 100
  patterns (ADR-0110, amending ADR-0098). It is a minor version because the
  public enums `WebHostRefusal` and the desktop `Decision` gain variants, and
  `ReviewedRequest` gains a field. The button sits between **Deny** and
  **Approve** and waits the same second as **Approve**. It is offered only
  for an exact, pending `network` review whose workspace's `web_fetch` is
  `allow`, whose host is not listed, and whose list has room; the approval
  detail reports this as `allow_host` (`offered` with the host, `not_allow`,
  `full`, or `unavailable`), and the window explains `not_allow` and `full`.
  Core's review builds the exact host of the reviewed URL as a
  `ReviewedHost`, never a wildcard, and the desktop keeps it with the
  single-use review token. `approval_decide` takes the new decision
  `allow_host` with that token and no host; a request with a host field is
  refused. Rust spends the token, shows a native confirmation modal to the
  approvals window that names the host and the workspace folder, and then
  calls the new `ControlStore::approve_and_allow_web_host`, which appends the
  approval at the current revision and then the host, in one hold of the
  settings store. The waiting turn dispatches the fetch again, and it runs
  under the standing allow of the listed host; the approved record is never
  consumed, and other pending approvals become stale. A declined dialog
  changes nothing and the window reviews again. New error codes are
  `allow_host_unavailable` and `web_host_fetch_not_allow`. The CLI keeps
  `approvals approve` and `workspace web-host-add` as separate steps; its
  `web-host-add` help now says 100. A build before 0.73.0 refuses a settings
  log in which a workspace lists more than 32 hosts. Tests cover core's
  offer, decision, and replay, a waiting fetch that runs under the standing
  allow, the desktop service with a scripted dialog (approve and list,
  declined, refused before any dialog, a concurrent settings change, a full
  list), the wire contract, and the window against a mocked backend,
  including the notice that names the host after the window moves on. The
  desktop layer test now allows exactly one dialog-opening handler in the
  approvals commands, `approval_decide`. The native dialog in a running
  desktop shell was not exercised.
- Version 0.72.0 adds a `claude_code` connection that drives the operator's
  own signed-in, unmodified Claude Code CLI (`claude`) from the trusted CLI
  (ADR-0109). The operator signs `claude` in with `claude auth login` and a
  `CLAUDE_CONFIG_DIR` kept for this connection; OMGCode offers no Claude
  sign-in and never reads, copies, stores, or passes the Claude credential.
  `workspace claude-code-add` records the canonical program and the sign-in
  folder's identity, `workspace claude-code-grant` grants the connection's own
  AppContainer (`OMGCode.ClaudeCode.<profile id>`, with `internetClient`)
  read-execute on the program's folder, the running `omgcode` executable's
  folder, and a runtime folder in storage, and read-write on the sign-in
  folder, and `workspace claude-code-revoke` revokes them and deletes the
  container profile; a profile with grants cannot be removed. `chat
  --provider-profile` and `session compact --provider-profile` start one
  confined `claude -p` per model request, with an environment built from
  nothing, `--tools ""`, `--strict-mcp-config`, `--setting-sources ""`, the
  built-in plugins disabled, slash commands, session persistence,
  auto-memory, auto-update, and telemetry off, and stream-json output read
  through bounded parsers. Its `system/init` report must list exactly the
  offered tools, one connected `omgcode` MCP server, no plugin, skill, or
  slash command, and `apiKeySource` `none`, and every tool block must name an
  offered tool, or the tree is ended with `claude_code_lockdown`. OMGCode's
  tools reach `claude` only through the hidden `omgcode mcp-relay`
  subcommand, which copies MCP bytes after a per-turn nonce over a named pipe
  that admits only the connection's container (on Linux a socket in a
  random `0700` folder under `XDG_RUNTIME_DIR` or `/tmp`, so its path fits
  in `sun_path`); the
  trusted process serves MCP and holds each `tools/call` open while the turn
  runtime checks, approves, dispatches, and journals it as for every other
  provider. Failures are `claude_code_not_signed_in`, `claude_code_protocol`,
  `claude_code_failed`, `claude_code_withdrawn`, and
  `claude_code_turn_records_full`, in chat and in
  compaction; a request manifest records the endpoint label
  `claude-code:<profile>`. Each process holds a shared turn lock beside the
  runtime folder, checks every settings state since its turn resolved the
  connection before it starts, and is ended by a watcher when a later state
  revokes one of its grants, removes it, or records another connection's
  sign-in folder in its program or relay folder. The watcher checks once more as
  it stops, a watcher that panicked fails the turn, and the turn lock of a
  process whose end was not confirmed, also of a tree the launch could not
  stop, stays held until OMGCode exits; a relay worker still running after
  the tree ended keeps it until that worker ends. Each turn writes and syncs
  a record, `claude-code/<profile id>.<turn id>.unconfirmed`, before its
  settings check and launch, so a removal that the check misses finds it,
  and removes it only after its whole tree was observed ended. A
  record left behind outlives OMGCode, makes every later revocation and
  removal of the connection fail, and keeps its sign-in folder reserved, and
  its program and relay folders free of other connections' sign-in folders,
  also once the connection is removed, until `workspace claude-code-acknowledge
  <profile id>` removes the connection's records. The operator first checks
  the entire `claude` process tree, including its MCP relays and their
  descendants, and keeps the record while that cannot be confirmed; the
  command records nothing about that check and is refused with a lock error
  while a turn holds the lock. A revocation that stopped on such a record
  names the acknowledgement before advising a retry. At most 256 turn
  records are kept, counted and written under one exclusive lock across
  every connection, so concurrent turns cannot pass the limit together: a
  turn that finds that many starts nothing and fails with
  `claude_code_turn_records_full`, whose message names the acknowledgement
  and the process-tree check before it, a sign-in
  folder check that finds more is refused with a `control` error that names
  the acknowledgement, and the acknowledgement still clears a connection's
  records while the inventory is full. A record is written whole under a
  `.staging` name that no reader lists and renamed into place under that
  lock, so a sign-in folder check, which reads the records without it, sees
  a whole record or none; a record removed after the check listed it
  reserves nothing, and one that exists but cannot be read is refused.
  `workspace claude-code-revoke`, `workspace provider-profile-remove`, and
  the `settings` window's removal wait up to 30 seconds for those processes
  to end, or fail with a `control` error that says the change is recorded;
  a revocation that fails after it recorded, or may have recorded, a
  withdrawal also waits and reports both outcomes. On Linux no grant
  exists, so `claude-code-revoke` changes nothing there and
  `provider-profile-remove` withdraws a connection. The sign-in folder stays
  apart from every workspace container grant, every other connection's
  sign-in folder, and every other
  connection's program and relay grants, and every other connection's
  program folder, and a program or relay folder stays apart from every
  other connection's sign-in folder, which each turn checks again, on Linux
  too. A grant or
  sign-in record whose folder changed proves no separation, so it is
  refused until that grant is revoked or that connection removed; on
  Windows a moved, granted sign-in folder is restored to its recorded path,
  revoked, and then removed, and one that cannot be restored has no
  verified safe recovery. A grant
  checks its whole plan before it records anything, and revoking retries a
  container profile deletion that was interrupted. At most eight output
  events queue for the turn, and calls are handed off at the end of each
  batch of queued events, so a steady stream cannot hold one back. Every
  relay write has a deadline at which the channel is shut and the process
  tree ended, and a write that finished first is never reported as
  stopped. A write counts as finished only once its writer recorded it, so
  one stopped first fails the turn even if its bytes went out; the writer
  samples the cancellation and deadline once, just before the record, and
  that sample decides, so either one that came first fails the write and
  neither one after it fails a write recorded in time. Calls are not handed
  to the turn runtime while queued output that the turn would refuse waits
  behind them: a malformed line, the end of the output, input that never
  fully arrived, a second init report, a tool or message naming a refused
  tool, a failed sign-in, a result while the calls would be held, or text
  past the budget; status output and accepted text do not hold them back.
  The main agent's streamed text and its final text, which repeats it, each
  have an 8 MiB budget, a sub-agent's text
  delta is checked before it is ignored, a reused MCP request identifier is
  refused, the rendered prompt's size is checked before it is copied, a
  call whose cancellation is already queued is retired before any call is
  handed to the turn runtime, and a cancellation queued while the runtime
  runs a call withholds its answer. On Linux a runtime folder that is not
  UTF-8 falls back to `/tmp`, since the relay configuration is JSON.
  The desktop shell, the active selection, and `models` refuse the profile
  with `claude_code_cli_only`; the `settings` window names a recorded one
  **Claude Code**, marks it CLI only with no key field, can remove it, and
  refuses to add one. The platform crate
  gains a confined spawn with streamed standard input and output and a
  container-only local pipe and private Unix socket, and
  `ProcessError::CleanupUnconfirmed` now carries an `UnconfirmedCleanup`
  with the native cause: a failed termination or emptiness check no longer
  counts as a confirmed cleanup, so the tree's fallback kill still runs. A
  streaming child's `has_ended` turns true once its tree is observed empty,
  also when the accounting after that fails. Two harnessless test
  binaries use a fake `claude`, on Windows inside the real AppContainer with
  real grants, through the core runtime and the CLI commands. The core one
  runs its tests in a supervised copy of itself; when a test ends that copy
  with a turn still running, the supervisor stops what it left, observes
  the ends of the fake, its relay, and a descendant that ignores its closed
  pipes, on Windows revokes the connection, which deletes its container
  profile, and removes the fixtures, which its own test checks. A failed
  scope stop, an end not observed, an alive file that names no holder, or a
  failed revocation keeps and names the folder instead, which three more of
  its tests check. A copy still running after 20 minutes is ended and
  reaped before that cleanup and fails the run, which a fifth test checks,
  and one that has not exited 30 seconds after it was killed keeps its
  folder; each `systemctl` command of the scope's stop is bounded, its reap
  too, and on Windows a
  scene whose drop cannot revoke its connection keeps its folders for the
  supervisor. It is a minor
  version because the public `ProviderError` and `ProviderKind` enums gain
  variants. Both binaries also passed on Linux under WSL 2 in a delegated
  cgroup. No signed-in turn of the real `claude` ran on either platform,
  and it is personal use, not evidence of Anthropic approval: the Claude
  subscription requirement stays open.
- Version 0.68.0 adds **Generate toolchain profiles from local packages** to
  the **Toolchain profiles** group of the desktop `settings` window. The
  local packages are the toolchains installed on this computer, and it
  generates toolchain profiles from those installed toolchains (ADR-0103).
  A new
  core service, `toolchain_discovery`, holds one detector
  per family: Rust (rustup toolchains), C and C++ (MSVC with the Windows SDK,
  Clang, and MinGW GCC on Windows; GCC and Clang on Linux), Java, Python,
  Perl, Go, Node.js, .NET, and Ruby. It reads the standard install folders,
  the operator's `PATH`, `JAVA_HOME`, `GOROOT`, and `RUSTUP_HOME`, and small
  installer-written files, each checked to be a regular file before it is
  opened; it runs no program, reads no registry key, and never reads
  repository configuration such as `rust-toolchain.toml`. A folder that
  `PATH` or one of those variables names is read like any install folder,
  even inside the development root, and core refuses it as a root before
  any confirmation. Each
  proposal lists its roots, `PATH` entries, and derived non-secret variables
  (such as `JAVA_HOME`, `GOROOT`, `DOTNET_ROOT`, and MSVC's `INCLUDE` and
  `LIB`), plus the system part every profile needs, and notes when its family
  has not passed the confined acceptance runs. No root is a filesystem or
  drive root, the home folder or its ancestor, or itself a link (core
  records a root's resolved location), and no reserved variable is
  proposed. Past 32 proposals every base name keeps its first installation
  first, and the list says how many installations it left out; a folder
  listing keeps the first 512 directories by name. A Rust proposal is one
  toolchain directory, without the rustup proxies or `~/.cargo`. Three
  `settings`-only commands
  (`settings_discover_toolchains`, `settings_add_discovered_profiles`, and
  `settings_grant_discovered_roots`) carry only the revision, a workspace
  identifier, and the digests of 1 to 8 selected proposals. Rust discovers
  again and refuses a list that no longer matches as `discovery_changed`,
  shows one native confirmation per batch that lists every root, `PATH` entry,
  and variable with its value, and records each profile with `add_profile`
  or, on Windows, grants read-execute access with `grant_container_access`,
  from the confirmed revision. On Windows each root says whether the selected
  workspace's container can read it, needs a grant, needs an
  administrator, or could not have its access-control list read, read while
  the settings store is closed, and choosing
  another workspace generates the list again. Only folders this account can
  change are granted; folders whose access-control list could not be read
  are named and skipped. Core gains `ControlStore::check_profile`, which
  applies every `add_profile` rule and records nothing, so each proposal
  shows why core would refuse it, and `add_profile` now refuses a 33rd
  profile with its own reason. `ControlStore::check_container_grants` does
  the same for a batch of grants, counting the batch against the grant
  limits, and the grant command runs it before its dialog;
  `grant_container_access` uses the same checks and names both limits. A
  workspace named in an add is checked before its dialog. Model runs
  keep no network, a 20-second deadline, and 1 GiB of memory, so a `cargo`
  build that needs crates.io dependencies still fails offline.

- Version 0.67.0 adds a per-session reasoning effort (ADR-0102). The desktop
  model box has an **Effort** dropdown under **Model** with "Default", which
  sends nothing, and None, Minimal, Low, Medium, High, Extra high, and Max. It
  is recorded per session by the new `main` command `session_effort_select`,
  without a dialog but as one settings change (`settings_change_running`
  while another runs), as an optional `reasoning_effort` in
  `session-connections.json` (still version 1); a provider choice clears it
  and a model choice keeps it. The desktop shell has 63 commands: 31 in
  `main`, 3 in `approvals`, and 29 in `settings`. `connection_status`
  reports the session's effort and `reasoning_efforts`, the values its
  connection takes, and
  `chat_send` takes `reasoning_effort` in its settings. The CLI adds
  `chat --reasoning-effort`. Chat Completions requests carry it as
  `reasoning_effort`, and the ChatGPT plan route as
  `"reasoning": {"effort": ...}`; the field's bytes count in the client's
  checks, the pre-turn compaction trigger, and the **Context** tab's framing
  part, and compaction summary requests send none. Core allows it only for
  loopback endpoints, a typed `openai_compatible` address, and the fixed
  Ollama Cloud, OpenAI, Google, Moonshot, MiniMax, OpenRouter, Z.ai, and xAI
  endpoints; Anthropic, DeepSeek, Tencent, Meta, and Thinking Machines Lab
  refuse it before any request, and the dropdown is disabled there with a
  note. The endpoint decides, not the profile kind, so a typed address that
  is exactly one of those refusing endpoints refuses it too. A version-3
  `request.manifest` records the effort that was sent as an optional
  `reasoning_effort`; 0.66.0 and earlier refuse a journal that has
  it, and a version 1 or 2 session refuses an effort before anything is
  recorded. Values are not adjusted per model, so a model that refuses one
  answers with its provider's HTTP error. No request with an effort was made
  to a real provider.
- Version 0.66.0 makes every section divider in the desktop windows movable
  (ADR-0101). The `approvals` queue, 300 pixels wide, now widens or narrows
  from 200 to 640 beside the review pane, and below 720 pixels wide, where
  the panes stack, its height moves from 96 to 640. The `settings` section
  list moves from 150 to 420 pixels. In the `main` window the composer's top
  line sets the message box's height, from 64 pixels to whatever leaves the
  transcript 120, replacing the box's own resize grip and its 40% cap, and
  the line above the right-hand panel's footer sets the footer's height from
  48 to 720 pixels, scrolling its contents when shorter. Each divider is a
  focusable window splitter built by `ui/src/ui/splitter.ts`: drag it, or use
  the arrow keys (16 pixels, 64 with Shift), Home, and End; a double click
  restores its starting size. None collapses, the neighbour never goes below
  its least size, and sizes last until the window closes. The main window's
  column separators are unchanged. `ui/src/ui/size_property.ts` is now the
  frontend's only style write: a listed size custom property set to a whole
  number of pixels, or removed. No command, IPC shape, permission, or Rust
  code changed.
- Version 0.64.0 adds the `web_fetch` model tool (ADR-0098), so a model on
  any provider can read public documentation. The OMGCode process sends one
  HTTPS `GET` and returns one slice of the page text (`offset`, and
  `max_bytes` of at most 15 KiB, default 12 KiB); a longer page is read with
  further calls. A new workspace preference, `web_fetch`, is `deny` by
  default and needs `model_tools`; `workspace permissions --web-fetch` sets
  it. Each workspace has a host allowlist of at most 32 patterns, an exact
  DNS name or `*.` and a name for its proper subdomains, changed with
  `workspace web-host-add` and `web-host-remove` and printed by
  `web-host-list`, or in the desktop `settings` window after a native
  confirmation (`settings_add_web_fetch_host` and
  `settings_remove_web_fetch_host`). Under `prompt` every fetch needs a
  `network` approval for the exact URL, offset, and size; under `allow` only
  an allowlisted host runs without one. The URL must be `https` on port 443
  with a DNS host and no user information; IP literals, `localhost`, and local
  names are answered with `url_refused` before any approval. Every resolved
  address must be global unicast and the connection is pinned to the checked
  addresses. Same-host redirects are re-checked, at most five; a cross-host
  redirect is reported, not followed. No proxy, cookies, credentials, or
  `Referer` are used, only identity encoding is accepted, TLS 1.2 is the
  minimum, and the fetch has 10 seconds to connect and 30 in all. At most
  2 MiB of a text response is read, HTML is converted to text in process
  without scripts, styles, or attribute- or inline-style-hidden elements,
  and control, zero-width, and bidirectional characters are removed. The
  settings lock is released before the request. A result is labelled
  `untrusted web content from <host>`. The model action journal records each
  call as `network` with its URL (a refused URL as `invalid_request`, its
  target withheld by digest), and marks every later action of the same
  session `after_web_content`, found again from the session journal at each
  turn start, so it survives restarts and compaction. A cancelled fetch ends
  the turn as cancelled and records the action as `failed`; another tool's
  call that ends the turn is still `uncertain`. `actions list` gains
  `--session <id>` and `--after-web-content`, prints `after_web_content` on
  every record, and its help now says newest first, which it always was. A
  filtered listing searches the 1,000 newest records and prints `truncated`,
  true when that window was full or more calls matched than `--limit`. The
  desktop `main` window's right-hand panel gains a
  read-only **Web** tab, through the new `session_web_audit` command, that
  lists the open session's fetches and every action marked
  `after_web_content`, newest first, at most 100, with a command's program
  and arguments from the session journal; it never polls. The approvals
  window labels a `network` approval **Web fetch**, shows its URL, host,
  whether the host is allowlisted now, offset, and size, warns that approving
  sends the exact URL to that host, and asks for no writers-stopped
  acknowledgement. The desktop shell has 62 commands: 30 in `main`, 3 in
  `approvals`, and 29 in `settings`. The tool schema version is 0.8.0, a request and a
  session journal may carry ten tool definitions, and the context estimate's
  tool allowance rises from 8 KiB to 9 KiB (the ten definitions measure
  8,322 bytes). A build before 0.64.0 refuses a
  settings log that holds a `web_fetch` state or a host pattern, an action
  journal that holds `after_web_content`, and a session journal that
  advertised ten tools. No new dependency. Tests use a loopback server under
  a test-only policy; no real site was fetched, and no test makes a TLS
  handshake fail.

- Version 0.60.0 adds Sign in with ChatGPT (ADR-0093). An `openai` profile
  with authentication `subscription` and OpenAI's fixed endpoint signs in
  through `omgcode workspace provider-signin <name> --revision <n>` or **Sign
  in with ChatGPT** in the desktop `settings` window, which records the
  profile first when the name has none. Rust opens the system browser on
  OpenAI's authorization page with PKCE S256, a random `state` and `nonce`,
  and a per-host `urn:uuid:` identifier, waits at most five minutes for a
  `127.0.0.1` loopback callback, checks the state and issued client, and
  validates the ID token's RS256 signature, issuer, audience, expiry, nonce,
  and subject. The granted scopes must include `chatgpt.tokens.use.direct`.
  The access and refresh tokens are kept in protected OS storage as one
  record in two immutable slots and are refreshed, with rotation, under a
  per-session OS file lock; a refused refresh asks for a new sign-in. A new
  control-journal event, `provider_subscription_bound`, records the client,
  subject, account label, host identifier, and binding; a journal that holds
  it cannot be read by 0.59.0 or earlier. `provider-signout` and **Sign out**
  revoke the refresh token once and delete the tokens, naming every token slot
  that could not be deleted; a signed-in profile
  cannot be removed, and `provider-credential-remove` refuses subscription
  profiles. Chat, compaction, and tool turns of a ChatGPT connection use the
  Responses API with `store:false` and streaming, the model list reads the
  plan route's `models` array, and plan failures, including a model list
  without a usable access token, keep a stable error code
  (`signin_required`, `usage_limit_exceeded`, and others) with no fallback to
  API billing.
  API-key profiles keep the Chat Completions path. The desktop shell gains
  `settings_sign_in_chatgpt`, `settings_cancel_chatgpt_sign_in`, and
  `settings_sign_out_chatgpt` (59 commands, 27 in `settings`). New
  dependencies: `rsa` (with `pkcs1v15`), `base64`, `getrandom`, and `bytes`
  (the last three already in the tree through reqwest, `uuid`, and `hyper`).
  Every test
  uses loopback mock servers; no real sign-in, refresh, revocation, or
  plan-backed request was made, and plan usage is not verified. A token slot
  that exists but cannot be read or decoded fails with
  `token_store_unavailable` instead
  of falling back to an older, possibly rotated record. The model list always
  goes to OpenAI's fixed endpoint. The stream reader joins an event's `data`
  lines at its blank line, keeping the LF after an empty first line, and
  refuses a completed response whose listed output does not match the
  finished items in index, type, identifier, and reply content. Sign-out
  reports both token slots when the binding names another backend, and the
  desktop's `credential_orphaned` sign-out error says whether OpenAI
  confirmed the revocation. A sign-in refused after the exchange (key fetch,
  ID-token, or account check) revokes the issued refresh token, best effort.
  A refresh that lost the plan scope is `signin_required` rather than
  `access_token_unavailable`, and a token answer's tokens are zeroed even
  when a later check refuses it. A ChatGPT connection that is not signed in
  is refused as `not_signed_in`, whose message names `provider-signin`,
  instead of the API-key `not_bound`. A failed random source is
  `random_unavailable` rather than `transport`, and the settings window hides
  **Remove** on a signed-in ChatGPT row, which core refuses to remove. A
  cancel that arrives after the token exchange but before recording revokes
  the new tokens and records nothing, and the plan model list skips hidden
  and non-object entries and caps only the listed ones. The host identifier
  is made from the same random source, so its failure is also
  `random_unavailable` rather than a panic, and `signin_not_recorded` is
  reserved for a token item that could not be deleted; a settings change
  during the browser step is the `control` conflict or refusal. The desktop
  checks a new connection name before its sign-in confirmation, and a
  sign-out shows the wait bar with **Cancel sign-out**, which ends the wait
  for the session lock or for OpenAI. A token answer is read straight into
  zeroing storage, so a refused answer leaves no unzeroed copy of a token
  without an escape (`serde_json` unescapes through a scratch buffer that is
  not zeroed, and that OpenAI's tokens need no escaping is an assumption,
  not a check);
  `signin_binding_uncertain` also says to disconnect OMGCode in ChatGPT
  settings when the item is deleted by hand; and removing a signed-in
  ChatGPT profile's credential with a stale revision is the conflict. A
  sign-out that finds the profile signed in to a new session is a conflict
  rather than a success, and every other sign-out failure after the
  revocation that records nothing says whether OpenAI revoked the refresh
  token, that the sign-out was not recorded, and to sign out again. A
  sign-out whose journal write may have been recorded still deletes the
  token slots and is `signout_uncertain`, which claims neither outcome and
  names any slot that remains in its message rather than in
  `orphaned_credential_ids` or `credential_orphaned`. A
  sign-out first
  writes a marker under the session lock, which every token request checks
  under that lock, so a running session gives no token and writes no
  record after a sign-out even when a slot could not be deleted; a
  ChatGPT profile recorded with `https://api.openai.com/v1/` (one trailing
  `/`, which recording accepts) can sign in, and its connection reports that
  recorded spelling so a desktop session using it is not stale. A marker
  that cannot be written is removed again; a sign-out that cannot take the
  session lock is `session_lock_unavailable` or a cancelled sign-out, not a
  sign-in or token-store error. The key set is read
  within 1 MiB instead of the
  64 KiB error-body bound; a poisoned sign-in lock is `internal`; and a
  recorded desktop sign-in or sign-out whose settings cannot be read again
  is `signed_in_unread` or `signed_out_unread`, not a failed change. The
  docs state that a plan request can take the whole default turn timeout.
  The settings window's sign-in bar covers the confirmation as well as the
  browser step. A cancel sent during the desktop
  confirmation is kept; sign-out checks the revision and session again after
  taking the session lock; a sign-in whose binding write is uncertain keeps its tokens unrevoked
  and reports `signin_binding_uncertain` with advice that names
  `provider-signout`.
- Version 0.59.0 adds hosted model providers and an OpenAI-compatible
  connection (ADR-0092). New provider kinds `google`, `meta`, `moonshot`,
  `tencent`, `thinking_machines`, `minimax`, `z_ai`, `deepseek`, `xai`, and
  `openai_compatible` join `anthropic`, `openai`, and `open_router`, which can
  now be used. Each named kind accepts only its provider's one documented
  OpenAI-compatible endpoint, which Rust supplies; an `openai_compatible`
  profile records an `https://` base URL the operator types, refused rather
  than rewritten when it is not in the form the URL parser writes. A hosted
  connection runs only with a stored API key (`openai` and `anthropic` still
  record `subscription` so older journals replay, and no adapter read one
  until 0.60.0 added ChatGPT sign-in for `openai`)
  and is used through the existing Chat
  Completions client, which sends `max_completion_tokens` to OpenAI, Moonshot,
  Thinking Machines Lab, MiniMax, and xAI and `max_tokens` elsewhere, appends request paths to the
  endpoint's base path, and switches DeepSeek's default thinking mode off,
  because DeepSeek refuses a tool request without earlier reasoning text,
  which the client does not keep. The desktop **Add connection** form lists every
  kind, and the native confirmation before choosing a hosted connection names
  the host and any non-default port that receives prompts, and for a typed
  address says it was typed. A typed endpoint with port 0, or with a host on
  this computer (loopback, unspecified, or `localhost`), is refused. A named
  hosted kind's API-key profile added on the CLI without `--endpoint` records
  its documented endpoint, and an `openai_compatible` one is refused, instead
  of recording a profile that could never be used. A model list may now hold 2048 models in 4 MiB. `capabilities` lists every
  kind but `ollama_local` as a stored-credential adapter. No request was made
  to any of these providers with a real key. Subscription sign-in is not
  added. A control journal that records a new kind, or an endpoint on an
  `openai`, `anthropic`, or `open_router` profile, cannot be read by 0.58.0 or
  earlier.
- Version 0.57.0 adds **Set all** beside **File-write tool limits** in the
  desktop `settings` window (ADR-0090). One Deny, Prompt, or Allow choice sets
  all six file-write tool limits in one `settings_set_permissions` request and
  leaves Write unchanged, so a widening change shows one native confirmation
  that names each widened limit. The control works while the disclosure is
  closed, and it marks a state only while all six limits share it. Core, the
  stored settings, and the CLI are unchanged.

- Version 0.56.0 lets the operator remove a workspace (ADR-0081).
  `omgcode workspace unregister <workspace-id> --revision <n>` and
  **Remove workspace…** in the desktop settings window record one
  `workspace_unregistered` event. It drops the registration with its
  preferences, package cache selection, skill overrides, and checkpoint-folder
  record, and deletes the saved workspace instructions file. A file that
  cannot be deleted is reported as `instructions_orphaned` only after the
  withdrawn runs are stopped and waited for, and is never sent. The folder, its
  `.OMGCode` folder, and its sessions are not touched; the sessions chat
  without tools. A container grant refuses the removal until it is revoked,
  and the desktop also refuses while a turn runs in the workspace.
  Registering the folder again gives a new identifier. A control journal that
  records the event cannot be read by 0.55.0 or earlier. `chat_send` and the
  Context tab now count workspace instructions only for a registered
  workspace, checked under the same lock as the file read.
- The desktop `settings` window imports a skill from a native folder dialog,
  enables or disables it for the application and per workspace, and removes
  it, each after a native confirmation where access widens or data is
  deleted (ADR-0082). It also adds and removes toolchain profiles,
  package-network profiles, and, on Windows, container grants, through the
  same core calls as the trusted CLI (ADR-0088). None of the three can be
  edited; remove and add again. Registry credentials, package fetch, and runs
  stay CLI-only. The settings overview gains `container_grants_supported`.
- The `main` window's right-hand panel has tabs: **Terminal** (the existing
  note), **Files**, **Git**, **Processes**, and **Context**, each with a rail
  icon. A tab reads only while it is visible, and a visible tab reads again
  when a turn settles.
  - **Files** lists names and kinds in one folder of the open session's
    workspace at a time through `workspace_entries`: at most 512 per folder,
    no content, `.OMGCode` hidden, not journaled (ADR-0083). Rust flags which
    folders it would list next, and the tab opens no other. The listing
    releases the settings lock before it touches the file system.
  - **Git** shows the branch and up to 1,000 changed paths through
    `workspace_git_status`, read in process with the pure-Rust `gix` 0.91.0
    crate (`status` and `sha1` features only). The repository's own
    configuration is not applied, so no filter, diff driver, hook, or
    fsmonitor program runs, not even from an included file, and nothing is
    written. A run stops after 10 seconds and holds no settings lock, so it
    never makes a send or a settings change busy (ADR-0085). A `.git` it
    cannot read is named as a pointer file, a folder without `HEAD`, or a
    link, without following it. The dependency adds 81 lockfile packages.
  - **Processes** lists the session's model command-tool calls, newest first,
    through `session_processes`, joined from the model action, run, and
    session journals. It never starts, stops, or re-runs anything, returns no
    output or environment value, and reads the run journal without creating
    it or waiting for its lock (ADR-0086). A full record window is shown as
    "Older calls may not be shown.", never as a session that ran nothing.
  - **Context** estimates by part what the next turn would send (system
    prompt, instructions, tool definitions, compaction summary, history,
    framing) through `session_context_breakdown`, with the pre-turn trigger's
    arithmetic and no model request (ADR-0087).
- The desktop shell has 56 commands: 29 in `main`, 3 in `approvals`, and 24
  in `settings`.
- The frontend's DOM builder neutralises the attributes a person reads or
  hears (`title`, `aria-label`, `placeholder`, and the like) as it does text,
  and so do the icon-button and popover helpers. Recorded text such as a
  workspace folder can no longer put a raw bidirectional override into a
  tooltip or an accessible name.

- Version 0.55.0 adds the model tool `workspace_create_directory`, which
  creates one directory beneath the workspace (ADR-0079). A model could create
  `Cargo.toml` but not `src/main.rs` in an empty workspace, because a new
  file's parent had to exist and no model tool could make one. The tool is
  offered under the same preferences as the file-write tools. It has its own
  `create_directory` limit (`workspace permissions --create-directory-tool`,
  **Create directory tool** in desktop settings); a store without one takes
  its `create` limit. It never replaces an entry or creates missing parents.
  Approvals use the digest domain `omgcode-directory-create-v1`, and the model
  action journal records `create_directory`. The tool schema version is
  `0.6.0`, and up to nine tool definitions can be sent.

### Fixed

- Version 0.78.0 puts a tool call's output in the tool card and gives each call
  its own closed card inside the one closed card (ADR-0116, amending ADR-0112
  decisions 1 and 2). Version 0.75.0 ended a card at any message, and the output
  a tool returns is a message whose role is `tool`, so every output showed as a
  `Tool` bubble between two cards. A run now continues through the output, and
  the entries of one call are found by call identifier, wherever they sit, and
  shown as one card at the place of the call's first entry. A call card's summary
  shows the tool, a one-line preview of its arguments, and the outcome, in red
  for a failed or denied call; opening it shows the arguments, the output in a
  block that scrolls, and the result. The outer summary counts calls, not
  entries. A search hit opens the outer card, the call card around it, and the
  hit when it is a call. This is presentation only: the journals, approvals, and
  every string's handling are unchanged. Checked with the frontend type check,
  Biome, and Vitest, and seen in the browser pane with the mock backend; a real
  model's turn in the desktop app was not observed.
- A third-party apt repository on a Linux CI runner can no longer fail a job.
  Every apt step in `rust.yml` and `testing-build.yml` now runs
  `.github/scripts/apt-install-ubuntu.sh`, which reads only the image's
  Ubuntu source file. Any Ubuntu archive error, a transient one included,
  fails the step. On
  2026-11-27 `packages.microsoft.com` returned `403` and failed PR 79's zfs
  job before its tests (run 46051772270). A Secret Service failure in CI now
  leaves evidence: `.github/scripts/start-secret-service.sh` keeps the
  gnome-keyring daemon's output and exit status, requires the default
  collection to be unlocked, and checks that the daemon it started owns
  `org.freedesktop.secrets` both before and after its last Secret Service
  call. After a failed Linux step,
  `.github/scripts/secret-service-diagnostics.sh` prints that record, the
  journal for gnome-keyring and the session bus, the daemon's core dumps, and
  kernel OOM and crash lines. In that run's second attempt the daemon left the session bus and 28
  credential tests failed with `Locked`. The cause is still unknown; this
  change adds diagnostics only and retries or serialises no test. No
  application behaviour or version changed.
- Version 0.71.0 names a reasoning effort that the server refused; it is a
  minor version because the public `ProviderError` enum gains the variant
  `EffortRefused`, which breaks an exhaustive `match` on it. A chat
  turn with the effort **Max** against LM Studio 0.4.28 failed at once with
  only "local model server returned HTTP status 400": LM Studio accepts
  `none` through `xhigh` and refuses `max`, and the Chat Completions client
  never read a failed response's body. Now a client-error response to a
  request that sent an effort is read, keeping at most 64 KiB, and when its
  `error.param` is `reasoning_effort` the turn fails with the code
  `effort_refused` and "the model server refused the reasoning effort
  `max`; choose another effort or the default". Only that field is read and
  no server text is shown or kept; every other Chat Completions failure
  keeps its HTTP status, and a request without an effort reads no error
  body, as before. The ChatGPT plan route is unchanged.
  The journal still records `model_error` (ADR-0108, amending ADR-0102).
- Four CodeQL alerts in the desktop UI are resolved. The text-append helper
  (`append` in `dom.ts`) now handles a string child and a node child in
  separate branches (alert 21). Two security-test script end-tag patterns
  now accept whitespace or attributes before `>` (alerts 12 and 13), and one
  test's key prefix strip is anchored to a single leading `../` (alert 11).
  No shipped behaviour or version changed.
- The guides now match the code at version 0.69.0. PRs #69 to #76 merged
  in parallel, so statements one change made were left stale by another.
  No behaviour or version changed; the only code changes are help text and
  comments.
  - CLI help: `chat`, `models`, and `session compact` no longer say they
    reach only a local LM Studio or Ollama model, each `--provider-profile`
    names the full `omgcode workspace provider-credential-set NAME --revision
    N` command and says an `openai` subscription profile needs `omgcode
    workspace provider-signin NAME --revision N` first, `provider-credential-set`
    says hosted `api_key` profiles read its credential too, and
    `--model-tools` no longer says "local model". Two `omgcode-app` doc
    comments drop "local" the same way. `--endpoint` stays loopback-only
    help, because a hosted address there is refused as `cloud_needs_profile`.
  - Model tools: guides that said no model network tool exists, that every
    write or command needs an approval, or that only read, list, edit, and
    command tools exist now name the directory tool (ADR-0079), `web_fetch`
    (ADR-0098), the `allow` state (ADR-0063), read and list approvals under
    `prompt`, the recorded-profile condition and `profile_not_recorded`
    answer of the command tool (ADR-0100), the 32 KiB argument limit of the
    edit and multi-edit tools, and recoverable refused calls (ADR-0099).
    Chat advertises at most ten tool names, not eight. The development
    guide's tool summaries name the directory tool and `web_fetch` and say
    the command tool needs a toolchain profile recorded for the running
    platform.
  - Providers: statements that no cloud adapter or login exists and that
    only the local LM Studio adapter reads a stored credential now cover
    hosted connections (ADR-0092) and ChatGPT sign-in (ADR-0093). The
    desktop guide gives the 120-second plan-route timeout and the 2,048-model,
    4 MiB model-list limits. The settings guide and the security rules say
    which endpoint each kind's profile records, instead of loopback only or
    none.
  - The file-access guide limits "deletion only through the delete tool" to
    the broker: a program started by `run` or the model command tool can
    still delete workspace files without a checkpoint.
  - Desktop: the guide counts 66 commands and 32 `settings` commands, lists
    the create-directory review field and the six three-state preferences,
    and no longer says the CI desktop build has not run. The frontend README
    lists the Git, Processes, Web, and Context tabs, the footer's
    provider, model, and effort choice, and the per-session endpoint, and the
    root and documentation READMEs describe the `settings` window as
    changing settings rather than read-only.
  - CLI: the development guide describes the three-state `workspace
    permissions` flags, their defaults and legacy `true`, the `web-host-*`
    commands, `actions list`, and the current dependencies; the README lists
    `models`, `approvals`, `actions`, `skills`, and `chat --reasoning-effort`.
  - Journals: the control-journal action table lists all 36 actions, and
    the session and context guides record `web_fetch`, `context.compacted`,
    and the reasoning effort's place in the context estimate (ADR-0102).
  - `IMPLEMENTATION_PLAN.md` marks Phases F1 and S2 and version 0.43.0 as
    merged and records PRs #69 to #76. `AGENTS.md` names the `dev/` branch
    prefix used since PR #72, links ADR-0068 under its own number, and
    summarizes ADR-0104. A link to the checkpoint-folder section now uses
    its ADR-0070 anchor.

- The CLI test `a_filtered_listing_is_truncated_when_newer_calls_fill_the_search_window`
  no longer fails now and then on Linux with `action journal: Busy`. It
  dropped the seeded action journal's writer and opened it again, and a
  sibling test's CLI child, between fork and exec, could still share the
  descriptor and its `flock`. The test now appends with the seeding writer.
  Tests only; no application code changed.
- Version 0.61.0 opens the ChatGPT sign-in page in the default browser on
  Windows (ADR-0094). Sign-in ran `explorer.exe` with the authorization
  address, which opened a File Explorer window instead of a browser. A new
  `omgcode-platform::browser` module now calls `ShellExecuteExW` with the
  handler's default verb on a dedicated COM thread, without a shell or
  Explorer command line. The sign-in waits at most five seconds for that
  hand-off and stops waiting as soon as it is cancelled, and its five-minute
  deadline now starts before the browser step, so a hung URL handler can
  neither block a cancel nor stretch the sign-in. Only one hand-off thread
  runs at a time; while a hung one remains, a new sign-in reports
  `browser_unavailable`. `omgcode-platform::browser` accepts only an
  `https://` address of at most 8 KiB made of RFC 3986 URI characters; Linux
  still runs `/usr/bin/xdg-open`. The real browser launch was not exercised
  by an automated test.

- Version 0.62.0: a ChatGPT connection no longer fails every turn with
  `model_error` (ADR-0096). OpenAI's plan route streams its Responses reply with no
  `Content-Type` header, and the shared streaming head check refused anything
  but `text/event-stream`, so the reply was rejected as an invalid response
  before it was read. The plan route now accepts an absent header and still
  refuses one that names another media type; the strict event reader is
  unchanged, and Chat Completions streams still require the header. A real
  sign-in, model list, and text turn with `gpt-6.1-sol` were observed.
  Refresh, sign-out, and plan failure codes were not observed.

- Version 0.62.0: a tool turn on a ChatGPT connection no longer repeats the
  same call until the turn limit (ADR-0097). The model received each tool result as user
  text without its own call. A tool result in the live turn now carries the
  exact call the core parsed, recorded, and dispatched. A plan-route request
  with tools sends it as a `function_call` item in the `omgcode` namespace
  followed by a `function_call_output` item holding the same source-labelled,
  untrusted text. The plan route's context estimate counts the repeated call.
  Chat Completions requests, replay, and compaction are unchanged, so a
  replayed earlier result is still user text. A non-streamed one-call turn
  and a streamed two-call turn with `gpt-6.1-sol` were observed to finish
  with correct answers; write and command tools on the plan were not.

- On Windows, a settings command that waits for a withdrawn run, such as
  `workspace profile-remove`, no longer fails with "run journal I/O failed"
  (`os error 32`) when the run ends at that moment. The run's supervisor
  removes its released owner lock file, and the removal opens that file for
  deletion. A probe of the lock made at the same moment failed with a sharing
  violation instead of seeing the run end. The probe now retries that
  violation for up to the 10-second control wait. `runs acknowledge` probes
  the same lock and benefits too.

- A missing parent directory is reported as `parent_not_found` instead of
  `not_found` by `workspace_create_file`, by the destination check of
  `workspace_rename_file`, and by `workspace_create_directory` (ADR-0079).
  Their descriptions say to create the parent first, with
  `workspace_create_directory` when it is offered. A model had read
  `not_found` as "the tool is unavailable" and stopped.

- On Windows, a tool-enabled chat turn no longer fails with `model_error` when
  its next model request is handed a local port whose previous connection to
  the same server is still in TIME_WAIT (ADR-0078). Windows chose that port
  again, and the connect was refused with `WSAEADDRINUSE` before any request
  was sent. This happens whether or not the socket was bound before the
  connect, as `hyper-util` does. A request refused that way now holds the port with a bound,
  unconnected socket and retries, skipping at most 64 ports. The reservation
  is best effort. Every attempt shares the request's original deadline, so a
  retry never extends the model or model-list time limit. A model-list
  request to a loopback server sends `Connection: close`, so a server that
  closes promptly holds its TIME_WAIT; that order was not observed with LM
  Studio. The HTTPS Ollama Cloud request does not send it.
- When a `create_directory` limit withholds `workspace_create_directory`,
  the create and rename tool descriptions no longer tell the model to call
  it. They say that no offered tool creates a directory, so a missing parent
  no longer leads the model into a refused call that ends the turn.
- On Windows, a trusted `packages fetch` to the same registry no longer fails
  with a transport error for the same reason. It uses the same reused-port
  skip, which acts before any request byte or credential is sent (ADR-0078).
- The Windows loopback test fixtures fail far less often. A mock that serves
  the model client now waits for the client to close, so a large request no
  longer leaves a server-side TIME_WAIT that stalls the next connect. Scripted
  mocks keep their port bound until their test ends, and an endpoint that must
  fail is a listener that closes each connection, so a released port can no
  longer route one test's request to another test's mock. The core provider
  tests' one-shot fixtures keep every port bound until the test binary exits,
  so a later fixture never reuses an earlier one's port. On the development
  host the core `local_provider` target still failed 1 of 30 back-to-back
  runs with a connect stall; its cause was not confirmed (ADR-0078).
- The Windows confinement test's unconfined TCP probe no longer fails at
  random with `os-10048`. The host listener now accepts and closes each
  connection, and the probe waits briefly for that close and skips a refused
  local port. A successful connect is reported as `ok` even when that wait
  fails. The confined tests now also stop the host listener and check its
  final count, including queued connections, so no connection reached the
  host.
- An approval review no longer offers a file or directory creation whose
  parent directory has been removed. Dispatch refuses that call with
  `parent_not_found` before consuming the approval, so the review now reports
  it as stale.
- Version 0.63.0: a model can write a file larger than about 4 KiB, and one
  bad tool call no longer ends the turn (ADR-0099). Argument JSON for
  `workspace_create_file`, `workspace_edit_file`, and
  `workspace_multi_edit_file` may now be 32 KiB; every other tool keeps 4 KiB.
  Before, a create call of 4,066 bytes succeeded and the next, larger call
  ended the turn with `invalid_tool_call`, left no `tool.requested` event and
  no model action record, and gave the model nothing to recover from. A call
  that has the supported shape and a usable, unique identifier but names an
  unknown tool, or has arguments that are too large, not strict JSON of the
  tool's shape, or name an invalid path, is now answered with a recoverable
  result (`unsupported_tool`, `arguments_too_large`, `invalid_arguments`, or
  `invalid_path`) and the turn continues. The `arguments_too_large` result
  gives the tool's limit and the received byte count. For the create, edit,
  and multi-edit tools it advises creating a large file first and extending it
  with edits; any other tool is told to shorten its arguments. The call counts
  toward the tool-call and tool-byte budgets. It is stored in the session
  journal with `{}` as its arguments, never the received text, and its result
  carries the received text's byte length and SHA-256. It is recorded in the
  model action journal as refused with a new reason, and a call to a tool the
  runtime does not have is recorded with the new tool `unrecognized` and no
  name. A response element with no supported shape or identifier, and a
  duplicate call identifier, still end the turn. An `arguments` value that is
  not a string is an unsupported shape on every provider adapter. A call to a
  known tool that the workspace does not offer is still denied and ends the
  turn. The session journal's event bound rises from 64 KiB to 80 KiB, because
  the worst-case `tool.requested` event with 32 KiB of arguments is 66,153
  bytes, and its argument bound rises to 32 KiB. A streamed Chat Completions
  reply may now hold 8 MiB, as a Responses stream already could, because a 32
  KiB argument streamed in small pieces is several mebibytes. A build before
  0.63.0 refuses to open a session journal that holds a call over 4 KiB or an
  event over 64 KiB, and reports a model action journal that holds the new
  reasons or tool as corrupt, which stops every model tool call with
  `audit_unavailable` until the operator moves that file and every
  `model-actions-v1.<20-digit sequence>.jsonl` archive aside. Nothing repairs
  either journal, and neither behaviour was tested with an older build. The
  plan route echoes each call of the live turn, so large creates would soon
  have reached the previous 256 KiB request limit; the next entry raises it to
  4 MiB. Tests drive 5, 30, and 40 KiB calls, an exact-boundary parse of each
  limit, malformed, unknown-field, empty, unknown-tool, hostile-name, and
  bad-path calls, mixed rounds, both budgets, a small result limit, the shape
  errors (including non-string arguments on both adapters) and duplicate
  identifier that still end the turn, replay after reopening the journal, the
  paired call and output items, the worst-case event, and an exact approval
  review of a 30 KiB create. Before the change, the 5 KiB create test ended
  the turn with `InvalidToolCall(InvalidArguments)`. No real model or
  plan-route call of this size was made.

- Version 0.63.0: the encoded request cap and the assembled prompt cap rise
  from 256 KiB to 4 MiB (ADR-0099), so the configured context budget, not a
  byte cap, bounds a request. The plan route echoes each answered call, so
  with 32 KiB write arguments about seven large creates in one turn would have
  ended it with `request_too_large`. Auto-compaction is still decided only
  before a turn; a long tool turn meets the per-request context-limit check,
  which estimates one token per byte and so still stops a 256K-token window
  at about 256 KiB of estimated text.
  The create, edit, and multi-edit tool descriptions now state the 32 KiB
  argument limit and advise a create followed by edits, so the tool schema
  version is 0.7.0 (the nine definitions serialize to 7,425 bytes, inside the
  8 KiB estimate). A scripted turn of ten 30 KiB creates finishes with every
  file present, and a plan-route request echoing them and a Chat Completions
  request over 256 KiB are sent to mock servers; no real route was tried.

- Version 0.65.0: the model no longer has to guess a toolchain profile name,
  and the operator is no longer asked to approve a command that cannot start
  (ADR-0100). In the session from ADR-0099, `workspace_run_command` named the
  profile `rust`, which nobody had recorded. The operator approved it, and the
  run then failed with `toolchain profile is not recorded`. The `profile`
  parameter now lists, as an `enum`, the profiles recorded for the running
  platform, read from the snapshot that selects the tools. The command tool is
  withheld while none is recorded. A call that names any other profile is
  answered with `profile_not_recorded` and the recorded names before an
  approval is requested or consumed; with none recorded for the platform, the
  result says no command can run. It is recorded as refused
  (`invalid_request`), and the turn continues. The runner still checks the
  profile under its own lock. The tool schema version is 0.9.0. The desktop
  tool-schema estimate rises from 9 KiB to 11 KiB: the ten definitions, with
  32 profiles of 64-character names, serialize to 10,543 bytes. Before the
  change, the new regression test got `approval_required` for the unrecorded
  profile. No real model call was made.

### Changed

- Version 0.70.0 also assigns toolchain profiles to workspaces and grants a
  profile's folders when it is assigned (ADR-0107). A workspace now runs only
  the profiles assigned to it: the runner refuses any other recorded profile
  before anything starts, the run watcher withdraws a run whose profile is
  unassigned, and the model command tool is offered only while a profile of
  this platform is assigned, listing only those (tool schema 0.10.0; the
  `profile_not_recorded` code is kept). Two control events,
  `profile_assigned` and `profile_unassigned`, record the change, and an older
  build refuses them. On Windows assigning is the consent to grant: core plans
  read-execute grants for the profile's roots that the workspace's
  AppContainer cannot read yet, the operator confirms the plan, and core
  refuses the assignment if the plan changed, including the folders it
  leaves out and why, then applies the grants and
  records the assignment last, granting only a folder that is still the
  confirmed directory. An assignment whose grant fails, or that cannot be
  recorded, revokes the grants it made that no assigned profile needs,
  waits for the runs those revocations withdrew, and reports each grant it
  could not revoke and each grant it kept because a profile already
  assigned to the workspace needs it; when it revoked every grant it made,
  the `settings` window says so instead of pointing to a pending grant. A
  revocation report counts each kind of failure under its own reason, so a
  grant left `revoking` is named beside grants that failed otherwise. A
  workspace with a pending or revoking grant is refused a plan. Folders that
  need an administrator, or whose access could not be read, are listed and
  not granted. Registering a
  workspace grants its container read-write on its folder, and registering an
  existing folder again grants it if that grant is missing. A grant of the
  workspace already on the folder that is not an active read-write grant,
  such as a read-execute grant or one left `pending`, refuses the grant and
  is named to revoke before registering again. A folder only an
  administrator can grant, or whose access could not be read, is not
  granted and is reported with its reason: `register` prints it under
  `not_granted`, and the `settings` window returns `workspace_grant_skipped`.
  The read-write folder grant's confirmation no longer says registering gave
  the sandbox no access; it says registering normally grants it. Unassigning or
  removing a profile revokes the workspace's read-execute grants on its roots,
  or on a folder that holds one, that no other assigned profile and not the
  package cache root needs, never the workspace folder's grant; a grant on a
  folder that holds a still-assigned profile's root, which got no grant of
  its own, is kept until that profile is unassigned too, while no other
  active grant covers that root. A moved or removed root is matched by its
  recorded path, so it neither releases the grant early nor keeps it after
  its profile goes. Every grant is
  attempted, and each one not revoked is named. Unregistering revokes every
  grant of the workspace first and leaves it registered if a revocation
  fails or its removal cannot be recorded. Each caller waits for the runs
  the settings change itself withdrew, such as a run of an unassigned
  profile even when nothing is revoked, as on Linux, and beyond those only
  for the runs of the workspaces whose grants it revoked. When the run journal cannot
  be read after every revocation succeeded, `profile-unassign`,
  `profile-remove`, and `unregister` fail with code `run` and name each
  grant they revoked, since their JSON is not printed. The
  trusted CLI adds `workspace profile-assign` and `workspace
  profile-unassign`, and `register`, `unregister`, and `profile-remove` report
  what they granted or revoked. The desktop `settings` window shows one
  switch per profile on each workspace page, through
  `settings_assign_toolchain_profile` and
  `settings_unassign_toolchain_profile`, each after a native confirmation that
  names the folders it grants or the grants it revokes. Adding discovered
  profiles with a workspace chosen also assigns them in the same
  confirmation, the workspace choice is shown on every platform, and
  `settings_grant_discovered_roots` is removed, so the `settings` window has
  33 commands and the shell 67. Existing profiles start assigned to no
  workspace: assign each workspace's profiles once. On Windows a profile whose
  folders are already granted grants nothing new. Granting at run time was
  drafted and dropped before it was committed. Windows CLI and desktop
  service tests apply and revoke real grants on temporary folders; the
  desktop shell's native dialogs were not driven.

- Version 0.70.0 makes a Windows run refused for a missing container grant
  say which grant is missing (ADR-0106). The refusal used to be one fixed
  sentence, "a confinement path is not granted to the container at its
  listed level", for every path, so neither the operator nor a model relaying
  the command tool's result could tell which folder to grant. An operator's
  `rust` profile had four roots; the rustup toolchain under their own folder
  had no grant, and the other three are readable by every application
  package. Finding it took reading each root's access-control list by hand.
  The Windows runner now returns `ProcessError::Ungranted` with the refused
  entry, its path, the access it needs, and the access the container has.
  Core matches the path against the paths it listed, using a refused
  read-only entry's position when that holds a profile root with the path,
  so a package cache root that is also a profile root is named by the entry
  Windows refused, and returns
  `RunError::NotGranted`, whose text names the role: root N of toolchain
  profile `NAME` (numbered from 1 as `profile-show` and the `settings`
  window list them), the workspace's package cache root, the workspace
  folder, or the program file. The text gives the needed and held access and
  says where to grant it, but never includes the path. The command tool sends
  that text to the model, and a path under the user's folder can name the
  account. The trusted CLI's `run` error keeps the same message and adds
  `refused_path` with the role, `needed`, `granted`, and the path as `path`,
  `path_display`, and `path_native`. The checked paths, their order, the
  levels, the `not_started` record, and the tool's `command_failed` code are
  unchanged. Windows platform and CLI tests apply real grants to temporary
  folders; the desktop shell was not driven.

- Version 0.69.0 makes the read-write container grant say what it does
  (ADR-0104). In the desktop `settings` window, **Grant a folder** with read
  and write no longer opens a folder dialog: core accepts that access only on
  the workspace's own directory, so Rust uses the recorded one, and core
  still checks that the directory there is the recorded directory. The
  button reads **Grant the workspace folder…**, the access options read
  **Read and execute a folder you choose** and **Read and write the
  workspace's own folder**, and a hint under the selects says what each
  does. A read-execute grant still opens the dialog. The grant, revoke, and
  toolchain-discovery confirmations, the folder dialog's title, and the
  group's help now say that the access goes to the workspace's AppContainer,
  the Windows sandbox its commands run in, and that registering a folder
  gives it none; the read-write confirmation names the folder once instead
  of as both the workspace and the folder. A run refused for a missing grant
  now says the workspace's sandbox has no read-write grant on the workspace
  folder, and where to grant it. The command's request is unchanged and
  carries no path. An operator had read the old confirmation as giving a
  folder access to itself. No test applies a real grant, and the native
  dialogs were not driven by automation.

- Version 0.69.0 also shows the desktop approvals window as soon as a chat
  turn starts waiting for an approval (ADR-0105), instead of only counting
  it in the `main` window. Core's `ApprovalWaitSlot` can carry a `WaitObserver`
  that the turn calls on its own thread, with no lock held, each time it
  publishes the call it waits on; the observer receives nothing and decides
  nothing. `DesktopService::set_approval_wait_observer` holds one, each turn
  copies it when it starts, the turn table keeps only an
  `ApprovalWaitSlot::reader` without it, and `DesktopService::shutdown`
  drops it. The shell registers an observer at startup that posts one
  closure to the event loop, which checks the foreground and acts in the
  same callback. When OMGCode owns the foreground window, read on Windows
  with `GetForegroundWindow` and `GetWindowThreadProcessId` in a new
  `omgcode-platform` function (`foreground::this_process_owns_foreground`),
  the approvals window is unminimized, shown, and activated with
  `SetForegroundWindow` alone (`foreground::activate_if_foreground_owner`),
  never tao's `set_focus`. Otherwise, or if Windows refuses, it is shown
  and its taskbar button flashes, and the foreground is not taken, because
  on Windows that sends the other application a simulated key press. No
  command, event, or capability is added, and the approvals window still
  never focuses **Approve**, decides on no key, and arms **Approve** one
  second after a review renders. The approvals window also lists again
  when it gains focus, so a request that brought it forward appears without
  waiting up to 3 seconds for the next poll; a new request still never
  replaces the one under review. An approval recorded by a CLI turn still
  shows only in the count. The `settings` and `approvals` show commands now share one helper
  and behave as before; the operator saw the settings window open in front
  every time in their latest testing, and no cause of an earlier, occasional
  open behind `main` was found. `omgcode-desktop` now depends on the
  workspace crate `omgcode-platform`. Tests cover the observer and its
  reader, a real desktop turn telling it once while still waiting for a
  decision, shutdown dropping it with and without a finished turn, the
  activation refusing a handle that is not this process's window, and the
  focus refresh keeping the review; which window ends
  up in front, the taskbar flash, and whether WebView2 delivers the focus
  event were not driven by automation. The approvals tests now dispose a
  window before starting another in the same test.

- Version 0.61.0 restyles the desktop windows in the OMG Software
  outlined-toggle palette (ADR-0095). The theme uses neutral greys around
  charcoal `#151515`, switch orange `#ff761f` as the accent, and charcoal
  text on it; the Rust window background follows, and a test keeps it equal
  to `--bg`. The sessions panel, the `settings` navigation, and the
  `approvals` header lead their heading with the OMGCode knob, and the app
  icons are the OMGCode project icons. **New session** no longer wraps at the
  panel's default width.

- Version 0.58.0 turns desktop auto-compaction on by default and sets the
  default compaction threshold to 400K tokens (ADR-0091). The new values
  apply only when no chat preferences are saved; a saved preferences file
  keeps its own values. Compaction still triggers earlier when the model's
  safe input is smaller. The CLI keeps a 200,000-token default and an opt-in
  `--auto-compact`. `chat_defaults` now also reports the slider's step as
  `compact_threshold_step`, and the composer uses it, so Rust owns the range
  and the step its default is checked against.

- The provider and model choice moves from under the message box to a box in
  the right-hand panel's fixed footer, with a **Model** rail icon when the
  panel is collapsed (ADR-0089). The status bar no longer offers a connection
  choice (ADR-0084).
- The settings window lists registered workspaces as a collapsible group
  under **Workspaces** in its navigation instead of a dropdown. The package
  cache row now says what the folder is for: the trusted CLI's
  `packages fetch` stores downloads there, and a trusted run sees it
  read-only; the desktop itself never fetches.
- The conversation header drops the **Details** disclosure, which repeated
  the title and folder; their full text is now a tooltip. **Archive**,
  **Restore**, and the composer's **Chat settings** are icon buttons named in
  their tooltips.
- Session rows in the sessions panel are one line, with a compact time since
  the last update (now, 5m, 3h, 2d, 4w, or a short date) that refreshes every
  30 seconds. The row tooltip has the full title and update time.
- The composer's **Skills** menu is now a puzzle-piece icon button whose
  tooltip and accessible name give the selected count, with a small count
  badge. It and **Chat settings** move to the right, beside **Workspace
  settings** and before **Send**; their panels end at the toolbar's right edge.

- Version 0.54.0 moves the desktop chat budgets into the `settings` window
  and adds per-workspace custom instructions (ADR-0080).
  - **Settings window:** the **Model** section has **Chat defaults** beside
    the connection: context tokens, max output tokens, tool calls per turn,
    the tool-enabled turn timeout, and **Global custom instructions**, saved
    by the new `settings_save_chat_defaults`. Each workspace has **Custom
    instructions**, saved by the new `settings_set_workspace_instructions`
    for a registered workspace in
    `desktop-v1/workspace-instructions/<id>.json`; empty text removes them,
    and on Unix a removal syncs the directory as a write does.
    Neither shows a dialog or changes the settings revision. Each save keeps
    the global and every workspace text sendable together within 16 KiB,
    headings included, and the window's counters show the room left.
    `chat_send` reads a workspace's text under the same lock as its saves.
    An instruction save of non-empty text refuses with `preferences` when the
    other text it must fit beside exists but cannot be read; saving empty
    text needs no room and always proceeds. The overview reports such an
    unknown room as a `null` `instructions_max_bytes`, by the same rule as
    the saves, and the counter says the room is unknown. The composer shows a failed
    `chat_defaults` read, retries it on **Send**, and never sends without a
    successful read. When the saved defaults file cannot be read, its reason
    beside **Send** says so, instead of only asking for a context size.
    The window refuses an output reserve over the 32-bit maximum before
    sending it.
  - **Turns:** `chat_send` adds the session workspace's instructions after
    the global ones, under `Global instructions:` and `Workspace
    instructions:` headings, and sends the global text unchanged when the
    workspace has none. A composition over 16 KiB is refused with
    `invalid_request`; an unreadable workspace file with
    `instructions_unreadable`.
  - **Composer:** **Chat settings** keeps the endpoint, **Auto-compact**,
    **Enter to send**, and **Save as defaults**, and replaces the compaction
    threshold field with a slider from 128K to 1M tokens in steps of 8,000.
    `chat_preferences_save` now takes only the threshold, auto-compact, and
    the send key (a request without the send key reads it as on), refuses a
    threshold outside 128,000 to 1,000,000, and keeps the other saved fields;
    both windows' saves merge under one lock. A save that finds the file but
    cannot read it, such as while another program holds it, changes nothing
    and fails with `preferences`; a damaged file is still replaced.
    The composer reads the budgets and the global instructions from
    `chat_defaults` at start, on window focus, and before each send. A saved
    threshold outside the range is shown and sent at its nearest end. After a
    send it removes only the sent text and skills, keeping anything typed or
    changed while the send was awaited.
  - **Icons:** **Copy Markdown**, **Copy text**, **Copy image**, and
    **Workspace settings** are icon buttons named in their tooltips;
    **Workspace settings** moved beside **Send**.

- Desktop chat centres every message bubble at 96% of the transcript's
  available width and left-aligns its text (ADR-0074).

- Version 0.52.0 reports a Windows data folder that grants another account
  access as `credential_storage_not_private`, not `credential_unavailable`,
  and lets the operator remove those grants from the desktop `settings`
  window after a native confirmation (ADR-0073, accepted). Adding an Ollama
  Cloud key failed with "No protected credential store is available on this
  computer." because the data folder had inherited a read grant for another
  tool's sandbox group. The store refused the folder, and the desktop hid
  the cause.
  - **Platform:** `CredentialError::StorageNotPrivate` covers a data folder
    that fails the private-root checks. `inspect_root_access` lists the
    folder's allow entries for principals other than the current user,
    SYSTEM, and Administrators. `remove_extra_root_grants` reopens the folder
    without following a link and removes every allow entry for the confirmed
    accounts. It refuses if the set of accounts (SIDs) changed; a changed
    access mask for a confirmed account does not stop the removal, since the
    operator confirmed removing that account. The new DACL is protected and keeps every
    trusted and deny entry, explicit and with denies first. The owner is not
    changed. A link, an untrusted owner, or an unknown entry type is
    refused. So is a new DACL that would not grant the rights the store asks
    for on its root, both through the user's own entries and under Windows'
    `AccessCheck` for the process token. A direct entry with too few rights
    or a kept deny for one of the user's groups therefore cannot lock the
    store out, even when the repair runs elevated.
  - **Core and CLI:** `credential_storage_not_private` is a new stable code.
    The CLI keeps the native reason in its message and has no repair
    command.
  - **Desktop:** that error shows **Remove extra permissions…**, which calls
    the new `settings`-only command `settings_repair_data_folder` with no
    arguments. Rust shows the folder and each account, by name and SID, in a
    native Yes/No dialog and changes nothing on No. After No,
    `data_folder_changed`, `data_folder_unreadable`, or
    `settings_change_running` the button stays on offer. A repair that
    succeeds but whose settings re-read fails is `data_folder_repaired`: the
    window still says the folder was fixed, and only the error gives the
    next step, so it does not also ask the operator to try the change again.
    New codes: `data_folder_unreadable`, `data_folder_not_repairable`,
    `data_folder_changed`, `data_folder_repaired`, and
    `data_folder_repair_failed`.
  - **Tests:** a regression test, first run against the unfixed store,
    shows that a root granting Users was `Unavailable`. Windows repair tests
    cover a confirmed repair, which keeps a deny entry and the user's access,
    clears an inheriting child, and leaves a protected store child alone. They
    also cover a grant list that changed after confirmation, a private root,
    a user entry that only children inherit, a user entry with only
    `READ_CONTROL`, a kept deny for the Users group, and relative and
    junction paths. The two lockout fixtures write their exact DACL, because
    `icacls /inheritance:r` keeps the explicit full-control entry an elevated
    runner's default DACL gives the user. A resolved account name holds no
    NUL, which would end the native dialog's text. A cross-platform test pins what each repair error says
    about the folder. A desktop service test covers the new code, a declined
    repair, a confirmed repair followed by storing a key, and a second repair
    with no dialog. Vitest covers the button, its empty request, a visible
    success notice, the button staying after a declined repair,
    `data_folder_changed`, or `settings_change_running` and not after
    `data_folder_not_repairable`, no retry step beside `data_folder_repaired`, and no
    button for other credential errors.

- Version 0.51.0 lets the operator resize and collapse the desktop `main`
  window's panels, widens and centres chat, and keeps the transcript at its
  end after a send (ADR-0072, accepted). No command, IPC shape, permission,
  or Rust check changed.
  - **Desktop:** the window is a grid of the sessions panel, the
    conversation, and a new terminal panel, with a focusable window-splitter
    separator between each pair (drag, arrow keys, Home, End, Enter, double
    click). The sessions panel is 200 to 480 pixels; the terminal panel is
    240 to 720 and starts collapsed; neither takes the conversation below
    360 pixels: the terminal panel gives way first when the window narrows,
    a panel dragged wider grows into the other down to its minimum, a panel
    expanding from its rail takes the free room first, and when both
    minimums do not fit (an 800-pixel window) the other panel collapses. A collapsed panel is a rail of icon buttons: the sessions rail
    holds Expand, New session, Search, Sessions, Approvals with its count,
    and Settings. The terminal panel only says that no terminal is
    available; it starts no shell and calls no command. Widths are not kept
    between launches. The shell's two width properties are the frontend's
    only inline style.
  - **Chat:** every transcript entry is centred at 90% of the transcript's
    width instead of at most about 72 characters, and the operator's bubble
    is centred too. Sending scrolls to the end and follows new content until
    the operator scrolls up; scrolling back to the end follows again. A
    turn's end no longer jumps to the end after the operator scrolled up.
    **Load more** keeps the place, and a send made while it loads still
    follows the end.
  - **Tests:** `ui/tests/transcript_layout.test.ts` (new) checks the
    centred column's cascade. `ui/tests/layout.test.ts` (new) covers the columns, rails,
    keyboard and pointer resizing, limits, narrowing, and disposal.
    `live_preview.test.ts` adds four following tests, which failed against
    the previous `conversation.ts`, and its earlier scroll test now fires the
    scroll event a real scroll fires. The security scan allows inline style
    only for the two widths. Two main-window assertions were narrowed: no
    tooltip in the session tree (icon buttons have fixed tooltips) and no
    inline style other than the shell's widths.

- Version 0.49.0 keeps new checkpoints in a protected `.OMGCode` folder in
  each workspace instead of the data directory (ADR-0070, accepted), so
  model edit, multi-edit, and delete calls work when the workspace is on
  another volume or mount than the data directory, such as a Dev Drive.
  - **Core:** the first checkpoint creates the folder with the owner-only
    DACL or mode 0700, writes a `.gitignore` containing `*`, and records
    `workspace_store_bound` in the control journal. An empty folder with
    exactly that owner-only shape is adopted; anything else at that name,
    including a folder with an inherited DACL, is refused. A head record in
    `<data-dir>/checkpoint-heads-v1/` is announced before and committed
    after each ledger change. A missing folder is
    `checkpoint_store_missing`; a replaced folder or a rewritten,
    rolled-back, or extended ledger is `checkpoint_store_changed`. Either
    blocks the workspace's broker operations until the operator acts.
    Admission still checks the legacy data-directory store, and restore
    reads a legacy checkpoint when the workspace store lacks its ID.
  - **Platform:** the broker refuses `.OMGCode` at any depth and in any
    letter case, lists it as blocked, and on Windows refuses a short-name
    alias of it. `PrivateDirectory::create_in` creates one private
    directory under a registered parent.
  - **CLI:** `file checkpoints`, `acknowledge-checkpoint`,
    `delete-checkpoint`, and `compact-checkpoints` take `--workspace`; without
    it they use the legacy store. New `file forget-checkpoint-store
    --workspace ID --abandon` unbinds a folder and leaves it in place.
  - **Tests:** reserved-name, listing, and 8.3-alias refusal; folder
    creation, adoption, deletion, replacement, ledger rollback, missing
    head, forget, legacy admission and restore; `create_in` on both
    systems; a CLI forget flow and a `git status` check. Existing
    checkpoint tests now use the workspace store. A bound folder whose
    access changed, a head announced before an interrupted append, an
    append synced before its head committed, and stray or partial head
    records are covered; every open rechecks the exact owner-only folder.
- Version 0.48.0 accepts ReFS, including a Dev Drive, on Windows and btrfs,
  XFS, tmpfs, and ZFS on Linux for trusted apply, checkpoint storage, and
  Windows container grants (ADR-0069, accepted). Model edit, multi-edit, and
  delete calls no longer fail with `native_error` on those volumes when the
  data directory shares the volume or mount. No power-loss claim is made.
  - **Platform (Windows):** one volume check replaces the NTFS name check for
    the private store, the replacement target, and grant directories. It
    accepts `NTFS` or `ReFS` only when the volume reports persistent ACLs,
    POSIX unlink and rename, case-preserved Unicode names, and extended
    attributes. A refusal names the role and filesystem, for example
    `workspace volume uses exFAT; file writes require NTFS or ReFS`, instead
    of `private storage requires NTFS on Windows`. Files carrying the ReFS
    integrity-stream or no-scrub attribute are refused with their own message.
  - **Platform (Linux):** apply accepts the `ext4`, `btrfs`, `xfs`, `tmpfs`,
    and `zfs` mount types and refuses others as
    `workspace mount uses nfs4; file writes require ext4, btrfs, XFS, tmpfs, or ZFS`.
    The inode-attribute policy follows the open file's `statfs` magic: only
    ext4 may carry the extents flag, `FSGETXATTR` may report no settable
    flag or project (XFS's read-only attribute-fork bit and unflagged default
    size hints are ignored), and only tmpfs may lack the attribute ioctls.
    A missing ioctl elsewhere is now an `Unsupported` refusal rather than a
    raw `ENOTTY` error.
  - **CI:** a `filesystems` job mounts ReFS on Windows Server 2025 and
    btrfs, XFS, tmpfs, and ZFS on Ubuntu 24.04, checks the temporary directory
    is there through the opt-in `OMGCODE_TEST_EXPECT_FS` test, and reruns the
    platform, core, and CLI file-access suites.
  - **Tests:** volume and mount classification, per-filesystem attribute
    policy, a supported-temporary-volume check on both systems, and a
    cross-mount test that no longer assumes tmpfs is refused. The
    package-fetch deadline test times the connection from its fixture
    server and requires a timed-out error, so the synced control records
    around the request, slow on a CI XFS loop mount, no longer count
    against the one-second deadline.

### Added

- Version 0.50.0 chooses the provider and model per session, adds Ollama Cloud
  as a hosted provider, and adds a **Workspace settings** button (ADR-0071,
  accepted).
  - **Core:** `OLLAMA_CLOUD_ENDPOINT` (`https://ollama.com/v1`) and
    `ModelEndpoint`, which is either the unchanged loopback rule or exactly
    that endpoint. An `ollama_cloud` profile accepts only that endpoint. A
    cloud request needs a token and is refused without one before any
    connection. It uses HTTPS only, with no proxy, redirect, or retry.
    `check_provider_selectable` admits a local profile with an endpoint or an
    `ollama_cloud` profile with a bound credential. Replay checks the
    endpoint rule only.
  - **CLI:** `--provider-profile` accepts an `ollama_cloud` profile for
    `chat`, `session compact`, and `models`. `--endpoint
    https://ollama.com/v1` is refused, so `OMGCODE_LM_TOKEN` never reaches the
    hosted service. `capabilities` lists `ollama_cloud` as a stored-credential,
    streaming, and cancellable adapter. Streaming and cancellation are assumed
    from the shared client, because no real key was available to check them.
  - **Desktop, per session:** `desktop-v1/session-connections.json` records
    each session's connection, with the endpoint shown in the confirmation,
    and its model. It is written only by Rust and limited to 4096 sessions and
    1 MiB. A damaged file is treated as empty. A launch argument still fixes
    the connection for every session. Otherwise the session's own choice
    applies, and a session without one follows the global selection. Each
    turn re-resolves the session's profile and refuses with
    `session_connection_stale` when the profile is gone, can no longer be
    chosen, or has another endpoint. `connection_select`,
    `connection_status`, and `chat_models` take a session id.
    `connection_select` shows the native Yes/No, which for Ollama Cloud says
    that prompts, workspace text, and command output leave this computer, and
    clears the session's model. The new `session_model_select` records a
    model without a dialog.
  - **Desktop, composer:** **Provider** and **Model** dropdowns sit beside
    **Chat settings**. Opening a session switches both without a dialog. The
    model list is filled for the chosen provider and belongs to a session.
  - **Desktop, settings:** `settings_add_local_connection` is now
    `settings_add_connection` and also adds Ollama Cloud. Its API key is typed
    into a write-only password field, sent once, and cleared at once. Rust
    wraps the key in a zeroing type with redacted `Debug` and stores and binds
    it as the CLI does. If storing the key fails, Rust removes the profile it
    had just recorded. The new `settings_set_api_key` replaces a key.
    Removing a profile that has a stored key is now allowed after a native
    Yes/No and deletes the key.
  - **Desktop, workspace settings:** the new **Workspace settings** button
    calls `settings_show_workspace` with the open session's id. Rust resolves
    the workspace and shows the `settings` window scoped to it. **All
    settings** (`settings_clear_scope`) and the sidebar **Settings** row clear
    the scope. The scope is display state only.
  - The policy has 39 commands: 25 for `main`, 3 for `approvals`, and 11 for
    `settings`.

- Version 0.47.0 renders recorded assistant replies as Markdown in the
  desktop `main` window (ADR-0067, accepted).
  - **Desktop:** a reply sits in a response block one shade lighter than the
    transcript. `src/main/markdown.ts` parses a subset (paragraphs, headings,
    rules, block quotes, nested lists, tables, inline code, strong, emphasis,
    strikethrough, escapes) into elements and text nodes through `src/dom.ts`;
    no dependency is added. A fenced code block is a darker monospace block
    with its language label and a **Copy** button that writes the block's
    shown text, with visible markers in place of bidirectional overrides,
    through `navigator.clipboard.writeText`. Raw HTML stays literal text.
    Links and images are inert: each shows its destination, and no element
    gets an `href` or `src`. A reply over 100,000 UTF-16 code units, the
    operator's messages, tool messages, summaries, and the live preview stay
    plain text. Nesting is limited to six block levels and eight inline
    levels, tables to 32 columns, and delimiter searches are cached so
    unmatched delimiters parse in close to linear time.
  - **Tests:** Vitest tests for the reply from the request, each block and
    inline form, copy success, refusal, and absence, copying a bidirectional
    override as its marker, hostile HTML in every position, inert links and
    images, the size and depth bounds, eight pathological replies under a
    time bound, and plain text for other roles. The mock transcript holds a
    Markdown reply for the dev server.
  - **Reply label and copy actions (ADR-0068, accepted):** a reply is
    labelled with the model id from its turn's request manifest instead of
    "Assistant", which remains the fallback; the live entry uses the model
    the send asked for. Each recorded reply has **Copy Markdown** (the
    recorded text, overrides as visible markers), **Copy text** (the rendered
    reply without Markdown symbols: "•" bullets, kept numbers, tab-separated
    table cells, code without fences), and **Copy image** (a PNG of the whole
    entry without its buttons, written through `ClipboardItem`).
    `src/main/capture.ts` repaints the entry on a canvas from the computed
    layout, with list markers drawn from the list, bounded at 8,192 pixels on
    a side, 4096 × 4096 in area, and 50,000 text runs. No dependency or Rust
    command is added. The mock backend records a manifest for each mock turn,
    and its fixture now starts a turn before its manifest, as core does.
  - **Review fixes:** an escaped marker or one inside inline code no longer
    closes emphasis, and an escaped or code-span bracket or parenthesis no
    longer ends a link; a linear pre-pass marks those positions as literal,
    and link destinations drop their backslash escapes. Fence and list-item
    lines are split by a scan instead of patterns that could backtrack. An
    inline element's image background is painted per line fragment. Plain
    text leaves blank lines inside a list item unindented. A copy action's
    synchronous throw becomes a rejection through a promise executor, still
    inside the click.
  - **Second review fixes:** inline content is scanned once from the left, so
    a backtick in a link destination no longer pairs with a later one, and
    HTML-like tags are kept whole as text; code-span closers use a binary
    search over backtick runs and destination ends a lookup table. A link's
    destination is hidden only when its rendered label matches it. A closing
    fence allows only trailing spaces and tabs, a list item's content indent
    is counted in columns after a tab, an open fence in an item takes no lazy
    line, and a reply holds at most 10,000 table cells. The image strikes
    through text nested in a deletion, places wrapped words by grapheme, pads
    with the colour behind the entry, and wraps wide code while captured.
    Plain text separates blocks inside a list item with a blank line. A lazy
    line continues only an item's open paragraph, so an item that starts
    empty, as in `-` then ` foo`, ends before an under-indented line.
    Without `Intl.Segmenter`, the image paints each line's part of a wrapped
    word whole, with a line-through across all of it, so no grapheme
    cluster is split in any script, and padding
    with nothing behind it stays transparent rather than black. A `>`
    inside a quoted attribute value no longer ends an HTML-like tag.
  - **Tests (reply actions):** model labels from manifests and their reset
    at a turn start, a hostile model id, the live entry label, the label in
    the window, each copy action, refusal and label reset, plain-text
    conversion, the painter's backgrounds, text positions, list markers,
    skipped controls, run budget, and scale bounds, and an image copy through
    a stubbed canvas and `ClipboardItem`. The live preview test now expects
    the sent model's name.
  - **Not verified:** a successful copy of text or an image in the WebView2
    or WebKitGTK shell. A Chromium browser pane refused every clipboard
    write and showed "Copy failed". The painted image was compared with the
    screen in that pane against the mock backend.

### Fixed

- Version 0.52.1 budgets a model request for every tool call plus the final
  reply. The four-request limit could stop a turn after creating the program
  and before creating its tests. The tool-call budget defaults to 128 and can
  be set from 1 to 256 in Chat settings or with `chat --max-tool-calls`. When a
  response exceeds it, the error reports the cap and the number of calls used
  and requested. The tool-enabled turn timeout defaults to 120 seconds and can
  be set from 1 to 3600 in Chat settings or with `chat --turn-timeout-seconds`.
  The history limit rises from 128 to 640 messages. Chat reserves space for the
  tool budget before starting a turn, and summarizer chunks stay at 128 messages.
  The exact-edit and multi-edit tools ask the model to read the file when the
  current text is unknown or an edit misses (ADR-0075, ADR-0076, ADR-0077).
  The eight tool definitions now serialize to 6,174 bytes, so chat reserves
  7 KiB for them instead of 6 KiB.
- CLI compaction tests seed their large history fixtures in one batch so
  unrelated CLI tests can start within their subprocess deadlines.
  The 128-call budget test sets its own 120-second deadline. It checks the
  round budget, and on a busy Windows runner its journal syncs outlasted the
  30-second core default.
- The Testing build's publish job no longer fails when a lookup just after
  deleting the `latest` tag still lists it. Run 44796356985 for `64adb84`
  deleted the old release and tag with `gh release delete --cleanup-tag`. A
  lookup then still found the tag, and the second delete failed with HTTP 422
  "Reference does not exist". The exit trap removed the draft, which left no
  `latest` release. The job now deletes the release without `--cleanup-tag`.
  It then deletes the tag until an exact `matching-refs` lookup no longer
  finds it, and treats a failed delete as a reason to look again. The job
  fails after five delete attempts or on a failed lookup. A stub `gh` that
  reports a deleted tag for one more read reproduced the failure with the old
  step. With the new step, stubs that report it for one, two, or three more
  reads publish. A stub that reports it for ten reads, and one whose delete
  always returns HTTP 403, fail the job. The new step has not run on GitHub.
- Choosing a session's provider records nothing when the profile changed
  during the native confirmation in any detail the dialog named, not only its
  name or endpoint: a profile replaced under the same name and endpoint by
  another provider kind, or one whose key was bound or removed meanwhile, is
  refused with `stale_revision` (ADR-0071).
- When adding an Ollama Cloud connection fails after its key was stored and
  removing the new profile fails as well, the error still names the stored
  item's identifier, so the operator can find and delete it.
- The composer no longer shows a **Workspace settings** failure for a session
  the operator has since left.
- The `settings` window keeps an API key typed but not sent when another
  setting changes and the window is drawn again: the key moves to the new
  field of the same form and is never copied into view state. It is dropped
  when its form closes or its connection is removed.
- The development mock opens **Workspace settings** for the workspace a new
  session belongs to, applies the 256-byte model limit in UTF-8 bytes, and
  marks no connection active for a session whose choice is stale.
- The desktop approvals tests read the approval list again while a running
  turn holds the settings store, which is the list's documented `busy`
  answer, instead of failing on the first one.
- The guide's list of features that are not implemented no longer says that
  Ollama Cloud and its write-only key field are CLI-only.
- The composer no longer discards the whole model list when the endpoint it
  cached differs from the one `chat_models` resolved. That happened after the
  connection changed in the `settings` window, or when `chat_defaults` fell
  back to the launch endpoint, and it left only the saved model on offer for
  LM Studio and Ollama. The list is now tied to the session and request it was
  asked for (ADR-0071).
- A desktop launch with `--provider-profile` for an Ollama Cloud profile no
  longer exits before a window opens. The launch check now keeps the profile's
  token while it validates the endpoint; `--endpoint` and the default endpoint
  still refuse a cloud endpoint without a token.
- The scoped settings view and the Ollama Cloud add form no longer show
  elements marked `hidden`; the settings stylesheet now has the generic
  `[hidden]` rule the other windows have.
- Model and provider choices for a session are sent one at a time, in order. A
  quick second model choice can no longer be overtaken by the first, and a
  provider change waits for a pending model save, so a late model reply cannot
  attach an old server's model to the new provider.
- Per-session choices are written under an exclusive cross-process lock on
  `desktop-v1/session-connections.lock` (bounded wait, then `busy`), so two
  desktop processes on one data folder no longer drop each other's choices.
- A status read that started before a model choice, or answered while its save
  was pending, no longer puts the old model back in the composer. A model
  choice now invalidates earlier reads, and a read for a session with a pending
  model save is dropped, so a quick send cannot go to the old model. A dropped
  read is made again once the session's last save settles, even when that
  save's answer is discarded, so a session reopened during the save never
  stays loading.
- The composer now warns while `connection_status` reports the saved
  per-session choices as unreadable. The session then follows the default
  connection, and the next choice replaces every session's saved choice.
- An Ollama Cloud key whose binding write failed but may have been recorded is
  no longer deleted with its profile. The desktop keeps both and reports
  `credential_binding_uncertain` with the kept item's identifier, and any item
  it replaced, as the CLI does. An item that could not be cleaned up is named
  in `credential_orphaned`. No message shows the key or native error text.
- When an Ollama Cloud key is replaced, or a connection is removed, but the old
  stored item cannot be deleted, `credential_orphaned` now names that item's
  identifier and says the replacement or removal took effect. No connection
  names the item any more, so `provider-profile-show` cannot find it.
- A desktop API key over 16 KiB is refused before it is scanned or copied.
- The global connection's endpoint, token, and kind come from one read of the
  settings store, so `chat_models` cannot pair one profile's models with
  another profile's kind.
- `ModelEndpoint` is a struct with a private representation, so only
  `ModelEndpoint::parse` makes one.
- **Workspace settings** sends the newly opened session at once instead of
  the previous one until the transcript loads.
- The settings window reads the overview again when a read is asked for while
  another read or change runs, so a scope set meanwhile is not lost. A read
  that returns the overview already shown no longer redraws the window, so an
  API key typed but not sent survives the window regaining focus. A change's
  error and a failed read now have separate messages: a change's error, such
  as credential cleanup instructions, stays until the next change starts,
  even when a read queued during the change (as when a native dialog returns
  focus) follows it, and a read's failure stays until a read succeeds, even
  when it follows a failed change.
- The settings window's `[hidden]` rule is `!important`. It came first in the
  stylesheet, so `.settings-nav { display: flex }` won and the sidebar stayed
  visible in the scoped view; the test now checks the computed style.
- The mock backend refuses an API key with a control character or over 16 KiB
  on both key routes, and reports a session whose chosen profile was removed
  or changed as stale, refusing its turns and model list until a provider is
  chosen again.

### Added

- Version 0.46.0 lists the models the local LM Studio or Ollama server
  reports, so the operator chooses a model instead of typing its id
  (ADR-0066, accepted).
  - **Core:** `provider::list_local_models` sends one `GET /v1/models` to the
    loopback endpoint, after the same endpoint rule and with the same optional
    bearer token as a chat request: no proxy, redirect, or retry, a
    ten-second deadline, and a 1 MiB body. The list is parsed strictly and
    refused whole when it holds more than 512 entries, a repeated id, or an id
    that is empty, over 256 bytes, or holds a control or bidirectional
    formatting character. Ids are sorted. An id whose last tag is `cloud` or
    ends in `-cloud` is reported with `cloud_tag`, by Ollama's naming
    convention only. `bearer_header` now builds the token header for both
    requests.
  - **CLI:** `omgcode models [--endpoint URL | --provider-profile NAME]`
    prints `{endpoint, models: [{id, cloud_tag}]}` for the connection `chat`
    would use. `capabilities` reports `local_model_listing: true`.
    `chat --model` is unchanged.
  - **Desktop:** a new `main`-only command, `chat_models`, lists the models
    of the connection `chat_send` would use, resolved the same way, stored
    credential included. The policy has 35 commands, 23 for `main`. The
    composer's **Model** field is now a choice with a **Refresh** button,
    listed when the defaults load, after the connection changes, and on
    Refresh. A list for another endpoint is discarded. A saved or chosen
    model the server did not report stays chosen and is marked. A model with
    the cloud tag is labelled "(Ollama cloud)", and while it is chosen a
    warning says prompts leave this computer. Nothing is chosen
    automatically. Choosing grants nothing; `chat_send` validates the model
    as before.
  - **Tests:** core parser, endpoint, token, status, redirect, and deadline
    tests with captured LM Studio and Ollama lists; CLI `models` tests; app
    tests for the default and chosen Ollama connection and the stored LM
    Studio credential; Vitest tests for the choice. The shared app test server
    now accepts a GET without a body length.

### Changed

- Version 0.45.0 redesigns the three desktop windows with one dark theme
  (ADR-0065, accepted). No command, IPC shape, permission, or Rust authority
  check changed.
  - **Theme:** one dark palette of near-black greys with an orange accent
    replaces the light and dark sets, and `color-scheme` is `dark`. Orange
    marks actions, focus, selection, and "waiting for you"; a permission at
    Allow is solid neutral and Prompt is outlined in orange. A new token test
    checks WCAG AA contrast for every text colour on every surface, and 3:1
    for control borders and focus. Rust opens each window on the same
    background colour, and the `approvals` and `settings` windows open at 960
    by 720 (minimum 600 by 480).
  - **Shared components:** `ui/src/ui/` adds a segmented control, a tab
    strip, and a `<details>` popover, with no IPC imports.
  - **Approvals window:** a queue sits beside the review pane, so decided
    records no longer push **Approve** and **Deny** down. **Pending (n)** and
    **History (n)** are separate tabs. The window selects the
    soonest-expiring pending request on opening and the next one after each
    decision; a poll that only adds a request keeps the selection. Every newly
    shown review starts with writers-stopped unticked and its own one-second
    Approve delay, and focus goes to the review heading, never to Approve. No
    key approves or denies; the up and down arrows move through the pending
    list and Escape returns to it. Edits are drawn as a bounded line
    difference (2,000 lines a side, edit distance 2,000), with a fallback to
    the old and new blocks. The effect, the checkbox, and the buttons stay in
    a bar at the bottom of the pane, and the digest, tool, and binding move
    into **Technical details**. Only the newest detail answer is shown, so a
    late answer cannot display a review token that a newer request replaced.
    Because the window now opens a review by itself, a file-write review's
    audited broker read also happens on opening and after a decision, still
    one detail request per shown review (two reads for a rename). A failed
    review load stays on screen until another request is selected and is
    never retried by a poll.
  - **Settings window:** a sidebar chooses Model, Workspaces (the default),
    or a read-only Advanced section. Each workspace preference is one row
    with a description and a Deny, Prompt, or Allow segmented control, and
    the file-write tool limits sit in a disclosure under Write, with a
    "Limited by Write" note on a tool wider than `write`. With two or more
    workspaces a field chooses which one is shown. The model connection,
    its profiles, and **Add connection** share one section. The window
    sends the same requests as before.
  - **Main window:** search and a **View** menu (active or archived, sort,
    direction) replace the crowded sidebar header, and Approvals and
    Settings move to the bottom of the sidebar. The approval banner becomes a
    status-bar segment, "N approvals waiting" with **Review**. Tool requests
    are collapsed rows with a one-line argument preview, tool results compact
    rows, and turn notes thin dividers. Skills and chat settings move into
    composer menus, and the byte counter appears only above 80% of the limit.
- Vitest now processes CSS (`css: true`). It previously replaced every CSS
  module with an empty string, so the stylesheet remote-resource scan read
  empty text; the scan now also asserts that each stylesheet is non-empty.

### Added

- Version 0.44.0 adds Ollama Local, a model-provider dropdown in the
  desktop `settings` window, and a status bar in the `main` window
  (ADR-0064, accepted; the connection part of ADR-0059 phase S3).
  - **Ollama Local:** an `ollama_local` profile can record a loopback
    endpoint, such as `http://127.0.0.1:11434/v1`, under the same rule as
    `lm_studio`. The existing local Chat Completions client serves it; a
    probe of Ollama 0.40.16 on Windows returned the same reply, tool-call,
    and stream shapes, now kept as core test fixtures. The profile has
    authentication `none`, so no `Authorization` header is sent. The
    buffered (non-streaming) adapter drops the numeric `index` member that
    Ollama adds to each tool call, so its calls pass the strict runtime
    parser, as streamed calls already did. CLI `chat
    --provider-profile` and desktop `--provider-profile` accept it.
    `capabilities` reports `streaming_adapters` and `cancellable_adapters` as
    `["lm_studio", "ollama_local"]`. The endpoint refusal now reads "a local
    provider endpoint must be ...". Ollama's context length must be set in
    Ollama; the OpenAI-compatible API cannot change it.
  - **Active connection in core:** the control journal records
    `ActiveProviderSelected`. Only a local profile with an endpoint can be
    selected; an unchanged selection is refused; replay checks each one
    again; removing the selected profile clears it. The snapshot writes
    `active_provider` only when set, so older journals keep their bytes; a
    journal that records a selection cannot be read by 0.43.0. The
    new trusted CLI command `workspace provider-profile-select <name>` (or
    `--default`) records it. CLI `chat` does not read it.
  - **Settings window dropdown:** **Model provider** lists the default LM
    Studio endpoint and every selectable profile. Choosing one calls
    `settings_select_connection` with the profile name only, and Rust records
    it after a native Yes/No dialog that names the provider and endpoint.
    **Add a local connection** (`settings_add_local_connection`) records an
    Ollama or LM Studio profile with a typed loopback endpoint, prefilled
    with the provider's usual address. **Remove**
    (`settings_remove_connection`) removes a profile without a credential;
    removing the active one asks a native Yes/No first, because new turns
    then go to the default endpoint with `OMGCODE_LM_TOKEN`. One with a
    credential is refused with `credential_bound`.
  - **Launch arguments still win:** with `--endpoint` or `--provider-profile`
    the dropdown is disabled and selection is refused with
    `connection_fixed`. Without either, each turn resolves the active
    connection when it starts, and the default endpoint and
    `OMGCODE_LM_TOKEN` apply while none is chosen.
  - **Main window:** `chat_defaults` returns the endpoint the next turn uses.
    A send whose endpoint is stale is refused with `connection_changed`; the
    composer then shows the new endpoint and keeps the draft and model name.
    The endpoint note now reads "Chosen in the Settings window, or fixed when
    OMGCode starts."
  - **Status bar:** a footer along the bottom of the `main` window shows the
    open session's workspace, its Git branch, and a **Model provider**
    dropdown. `connection_status` lists the default and the local profiles
    with an endpoint. Choosing one calls `connection_select` with the profile
    name only; Rust shows the same native Yes/No dialog as the settings
    window before switching, and the composer then shows the new endpoint.
    `session_context` reads the branch from `HEAD` through the anchored
    broker, with no Git process, and follows a linked worktree's `gitdir`
    only inside the development root. The footer reads both again on focus,
    on session open, and after a turn.
  - The shell now has 34 commands: 22 for `main`, 3 for `approvals`, and 9 for
    `settings`. API-key entry in the window, execution setup, and skills
    still change only through the CLI.

- Version 0.43.0 lets the operator deny, prompt for, or allow each workspace
  preference, waits for approvals inside the desktop turn, and records every
  model action (ADR-0063).
  - **Three states:** `read`, `write`, `execute`, `task_network`, and
    `host_services` are each `deny`, `prompt`, or `allow`. `prompt` and
    `allow` both permit a trusted operator command. For a model tool call,
    `prompt` needs a single-use approval and `allow` runs it without one.
    `model_tools` stays on or off.
  - **Per-tool write limits:** `write_tools` holds a limit for each of the
    edit, multi-edit, create, rename, and delete tools. Each defaults to
    `allow` and can only narrow `write`; a `deny` limit removes the tool. The
    command tool uses the most restrictive of `execute`, `read`, and `write`,
    and the limits do not reach it.
  - **Prompted reads:** under `read` prompt, the read and list tools record a
    `file_read` approval for the exact path and limit and read nothing until
    it is approved. A read approval needs no writers-stopped acknowledgement.
  - **CLI:** `workspace permissions` takes `deny`, `prompt`, or `allow` for
    `--read`, `--write`, `--execute`, `--task-network`, and
    `--host-services`, and the new `--edit-tool`, `--multi-edit-tool`,
    `--create-tool`, `--rename-tool`, and `--delete-tool`. The earlier `true`
    and `false` still work and keep their meaning. `workspace status` reports
    states as strings and adds `write_tools`.
  - **Settings window:** each preference and each tool limit has a Deny,
    Prompt, or Allow selector; `model_tools` stays a checkbox. A change
    towards Allow asks for a native confirmation that names the old and new
    states.
  - **In-turn approvals:** a desktop turn now waits while the operator
    decides. An approved call is dispatched again, so every live check is
    repeated, and then completes in the same turn. A denial ends the call with
    `approval_denied`, expiry with `approval_expired`, and cancelling the turn
    ends the wait. Waiting does not count against the turn deadline. The CLI
    `chat` command does not wait. The approvals window says whether approving
    runs the request now or only lets a later identical request run, and the
    approval detail reports `waiting`.
  - **Standing-allow commands:** a model command run without an approval
    records `standing_allow`. The runner rechecks that the command state is
    still `allow` under its own settings lock, and the watcher withdraws the
    run once it is not, so a change to `prompt` cannot start or keep an
    unapproved command.
  - **Model action journal:** `<data-dir>/model-actions-v1.jsonl` records each
    executed call before it acts, with how it was authorised (a standing
    `allow` and its settings revision, or the consumed approval), and its
    outcome afterwards. A refused call is recorded with the reason. A call
    whose start cannot be recorded does not run and ends the turn with
    `audit_unavailable`. A target that fails validation is stored only as its
    digest and length. The journal rotates at 4 MiB or 16,384 events into
    four archives. `omgcode actions list [--limit N]` lists recent calls.

- Version 0.42.0 makes Enter send the desktop composer's message and
  Shift+Enter add a newline (ADR-0062, accepted). Before this, only
  Ctrl+Enter sent.
  - **Enter to send:** a check box in the composer's settings panel, on by
    default. Turning it off makes Enter add a newline again. Ctrl+Enter
    (Cmd+Enter) sends in both modes. An Enter that confirms an input-method
    composition never sends. The message box hint names the current send key.
    A change made before the saved defaults load is kept.
  - **Saved with the chat preferences:** **Save as defaults** stores the choice
    as `enter_to_send` in `chat-preferences.json`, and `chat_defaults` returns
    it beside the turn settings. A file or request without the field reads it
    as on, so files saved by version 0.41.0 keep working. An older build
    reports a file with the field as unreadable and uses its built-in values.
  - The panel is renamed from **Model settings** to **Chat settings**.
  - No command, permission, or capability changed. The choice grants nothing
    and never reaches a turn.
- Version 0.41.0 lets the desktop `settings` window change workspace settings
  (Phase S2 of ADR-0059; ADR-0060, accepted). Before this, the window was
  read-only and asked the operator to run `omgcode workspace status` first.
  - **No setup command:** `settings_overview` creates an empty settings store
    when none exists, as the CLI's `workspace status` does. The store records
    no root, workspace, or permission. The settings window loads at launch, so
    the store exists from the first launch. The `store_initialized` field and
    the "No settings store exists yet" message are removed.
  - **Five new `settings` commands:**
    - `settings_choose_root` sets the development root.
    - `settings_register_workspace` registers a folder beneath the root.
    - `settings_set_permissions` sets a workspace's complete set of
      `model_tools`, `read`, `write`, `execute`, `task_network`, and
      `host_services`.
    - `settings_choose_package_cache` and `settings_clear_package_cache` set
      and clear a workspace's package cache root.

    Each calls the same core function as the matching CLI command, with the
    same revision check, validation, and audit event, and returns the new
    overview. None takes a path.
  - **Native dialogs:** Rust opens the operating system's folder picker for
    every folder. It shows a native Yes/No confirmation before each change
    that widens access: the root, a registration, a preference turned on,
    and a cache root. The service writes the confirmation text and names
    each preference turned on with what it allows. Turning preferences off
    and clearing a cache root show no dialog. The dialogs come from the new
    dependency `rfd` 0.17.2 (MIT; `gtk3` backend on Linux, `windows-sys` on
    Windows), called from Rust. No Tauri plugin and no dialog command
    exists. `rfd` is the only new package in `Cargo.lock`.
  - **Safe ordering:** no settings lock is held while a dialog is open. A
    change made meanwhile makes the request fail with the new code
    `stale_revision`, so the change the operator confirmed is the one
    applied. Runs that lost access are stopped and observed
    (`runs_not_stopped` otherwise). One change runs at a time
    (`settings_change_running`). A closed dialog or a No answer returns
    `cancelled`. A missing root returns `no_development_root`.
  - **Settings window controls:** the development root has **Choose
    folder…** or **Change…**. Each workspace has a checkbox per preference
    and package cache **Choose…** and **Clear**. **Register workspace…** is
    disabled until a root is set. Controls are disabled while a change waits
    for the operator. After a failure or a declined dialog, the window reads
    the configuration again.
  - **Main window:** when no workspace is registered, the new-session dialog
    offers **Open settings** instead of CLI commands.
  - The shell now has 28 commands: 19 for `main`, 3 for `approvals`, and 6 for
    `settings`. Layer tests check the new commands across the policy,
    capability file, build list, handlers, and frontend keys. A new test
    keeps every Tauri plugin out of the shell. Bundle tests keep every
    settings command out of the main and approvals bundles. Language-model
    connections, credentials, execution setup, and skills still change only
    through the CLI (phases S3 to S5).
- Version 0.40.0 adds the first desktop settings increment (Phase S1 of
  ADR-0059, accepted). ADR-0059 records the design for configuring every CLI
  setting in the desktop application, delivered in phases S1 to S5. Only S1
  is implemented; the desktop still changes no trusted setting.
  - **Settings window:** a third webview window, `settings`, with its own
    capability file, bundle, and HTML page. It starts hidden and opens from
    **Settings** in the session sidebar through `settings_show_window`. Its one
    command, `settings_overview`, returns a read-only view of the trusted
    configuration: the settings revision, development root, workspaces and
    their preferences and package cache roots, the connection this process
    uses, provider, toolchain, and package-network profiles, container
    grants, and skill enablement. Paths and recorded names are display-safe
    text. No secret, environment value, skill description, or skill body is
    returned. The window has no input field and names the CLI commands that
    change each setting.
  - **Saved chat preferences:** `chat_preferences_save` stores the model name,
    context size, output reserve, custom instructions, compaction threshold,
    and automatic compaction switch in
    `<data_root>/desktop-v1/chat-preferences.json`, at most 512 KiB, written
    through a synced temporary file and a rename. No endpoint can be saved,
    and streaming stays a launch argument.
    `chat_defaults` now returns the settings with a `preferences` source of
    `defaults`, `saved`, or `unreadable`; an unreadable file falls back to the
    built-in values and the composer shows a note. A failed write returns the
    new error code `preferences`.
  - **Skills for one turn:** `session_skills` lists the names of the skills
    enabled for a session's registered workspace, and `chat_send` takes a
    required `skills` list of at most four names. Core loads each as for
    `chat --skill` (ADR-0057), so a skill that is no longer enabled fails the
    turn before any model request.
  - The shell now has three windows and 23 commands. The `settings` capability
    grants only `settings_overview`, which `main` cannot call; bundle tests
    keep the settings command out of the main and approvals bundles and the
    decision and chat-event commands out of the settings bundle.
  - The security coding rules add the S1 rules for the configuration view,
    saved preferences, and skill selection. Phases S2 to S5 (the native folder
    dialog, native confirmations, the write-only API key field, and choosing
    the active connection) are not implemented.

- Version 0.39.0 adds the first skills increment (Phase F1): trusted import of
  a skill folder into private storage, a registry with application and
  workspace enablement, and loading of an enabled skill into one chat turn on
  explicit selection. See ADR-0057 and the
  [implemented subset](docs/skills.md#implemented-subset-phase-f1). It adds
  one dependency, `saphyr-parser` 0.3.4 (MIT OR Apache-2.0), which brings
  `arraydeque` 0.5.1; it is used only for YAML events.
  - **Import:** `omgcode skills add <folder> --revision N` reads the folder
    through the native broker with a pinned identity and copies every regular
    file, create-only, into `<data_root>/skills-v1/packages/<skill_id>/`.
    Links, junctions, reparse points, special and multi-link files, hidden or
    non-portable names, and case-insensitive collisions refuse the whole import.
    Bounds: 128 files, 64 directories, depth 4, 128 entries per directory,
    1 MiB per file, 4 MiB in total, 64 KiB for `SKILL.md`, 8 KiB of
    frontmatter, and 32 KiB of body. The package digest is SHA-256 over a
    sorted list of file digests, sizes, and paths. Nothing is executed and the
    source folder is never changed.
  - **Format:** one YAML document with the Agent Skills fields as scalars and a
    flat scalar `metadata` mapping. Aliases, anchors, tags, sequences, flow
    collections, nesting, extra documents, duplicate keys, unknown keys, YAML
    directives, a byte order mark anywhere before the body, and NUL are
    refused. A plain `null`, `Null`, `NULL`, `~`, or empty value means the
    optional field is absent; quoted text stays literal. `allowed-tools` is
    advisory text only, at most 1,024 bytes (`allowed_tools_too_long`).
  - **Registry:** the control journal gains `skill_added`, `skill_removed`, and
    `skill_enablement_set`, each revisioned and revalidated on replay. At most
    64 skills, one per name. A new skill is disabled; a workspace override beats
    the application setting. `skills list`, `show`, `enable`, `disable`,
    `inherit`, and `remove` print JSON; `show` prints the body as a JSON string.
    `remove` records the removal before deleting the copy and reports a copy it
    cannot delete as a `package_orphaned` warning. Each registered skill
    reserves journal room for its removal, so `skills remove` succeeds when
    other changes have filled the journal. File reads and writes are refused
    once a permission withdrawal would no longer fit beside the grant and
    skill reserves, so the operator can always narrow file access. A registration write whose outcome
    is uncertain keeps the copied package and reports `registration_uncertain`
    with its identifier; an import never deletes a package directory it did
    not create. Replay refuses a package size that its file count cannot hold.
    `skills list` and `show` refuse an unregistered `--workspace`
    (`skill_workspace_unknown`). A control journal with skill records is
    refused by 0.38.0 and earlier.
  - **Loading:** `omgcode chat --skill <name>` (up to four) loads each skill
    only when it is registered and effectively enabled for the session's
    workspace and its stored `SKILL.md` matches the recorded size and digest
    (`skill_unavailable`, `package_tampered`, `skills_too_large`). Each body is
    sent as one labelled, untrusted user-level message after the base prompt and
    saved preferences and before the history, on both the text-only and
    tool-enabled paths, and is counted in the context estimate. The request
    manifest gains an optional `skills` list of identifier, name, and digest,
    written only when present; a session journal with it is refused by 0.38.0
    and earlier, and no schema version changed. A version 1 or 2 session
    refuses a skill selection (`skill_session_version`). The skill message is
    never written to the session, replayed, or sent to the compaction
    summarizer; the validated model reply is, and it can repeat skill text.
    Every turn rechecks the selection after compaction and before its first
    request. A tool-enabled turn also rechecks before each later model request
    and, under the settings lock that admits it, before each tool dispatch. A
    turn ends as `skill_withdrawn` when a selected skill's registry record was
    removed or replaced, its recorded digest changed, or it was disabled, even
    if it was enabled again. The recheck reads the registry, not the stored
    copy, so a deleted or edited stored `SKILL.md` affects later loads only.
    The context estimate counts each skill message's per-message overhead.
    `chat` JSON lists the loaded skills.
  - **Capabilities:** `capabilities` reports `skills` with `import`,
    `registry`, `chat_loading: ["cli"]`, and `scripts: false`.
  - **Not implemented:** Git sources, versioned updates, session overrides,
    agent selection, resource loading, script execution, desktop controls, and
    the desktop transcript does not show a request's skills. A command that is
    already running is not stopped when a skill selected for its turn is
    withdrawn, and the runner's own admission does not recheck skills. A
    withdrawal after a recheck passes applies to the next request or dispatch.

- Version 0.38.0 adds two approval-gated model file tools, rename and delete
  (Phase C19). See ADR-0055 and the
  [rename and delete routes](docs/file-access.md#model-rename-and-delete-routes-adr-0055).
  Until now the model could neither move nor remove a file. It was developed
  on branch `codex/model-file-tools` and merged to `main` in PR #40. It adds no
  dependency.
  - **Tools:** `workspace_rename_file` moves one regular file to a name that
    does not exist and never replaces an entry. `workspace_delete_file` removes
    one regular file after a durable checkpoint of its bytes. Both are advertised
    and dispatched only under live `model_tools`, `read`, and `write`, with the
    edit tool's per-call recheck and `edit_disabled` denial, in the order read,
    list, edit, multi-edit, create, rename, delete, command. Tool schema 0.5.0;
    0.2.0 to 0.4.0 sessions still replay. Eight of eight tool-name slots are used,
    and no cap rose.
  - **Approvals:** both reuse the `file_write` operation, so the
    writers-stopped acknowledgement is required and no enum, wire type, or
    TypeScript union changed. Each has its own digest domain tag
    (`omgcode-file-rename-v1`, `omgcode-file-delete-v1`), so an approval for any
    of the five file-write tools is never consumed by another. Before an
    approval is recorded, a live audited read supplies the source's exact size
    and SHA-256; a source over 1 MiB is the recoverable `edit_too_large`, and
    non-UTF-8 content is accepted. A rename also needs an absent destination
    (`file_exists`) and an existing parent (`not_found`).
  - **Rename:** a new `FileBroker::rename_file` records a `rename_file`
    file-operation intent that names both the source and the destination, then
    calls the platform's `rename_no_replace`. The source is pinned, its bytes
    are verified through the pinned handle, and directories, links, junctions,
    hard-linked files, and other filesystems are refused. Linux uses
    `renameat2` with `RENAME_NOREPLACE` and compares the name with the pinned
    inode before and after. Windows holds a DELETE handle that denies other
    writers and deleters and renames with POSIX semantics and no replace flag.
    An error after the native call is uncertain, leaves the audit record pending,
    and is never retried. Rename is not checkpointed.
  - **Delete:** a new `FileBroker::apply_removal` follows the checkpointed
    apply without a stage: the same binding, permission, admission, and
    qualified-filesystem gates, a durable checkpoint, a recheck, commit intent,
    one native removal, and the same uncertain-outcome recovery. Linux unlinks by
    name and reports a swapped name as uncertain from the pinned inode's link
    count; Windows deletes through the verified handle. Neither is power-loss
    qualified.
  - **Ledger:** operation records gain an optional `kind` of `replace` or
    `remove`, omitted for `replace` so every earlier ledger, carried record, and
    manifest stays byte-identical. A `remove` proposes exactly the empty artifact,
    has no stage, and goes from `checkpoint_prepared` to `commit_intended`.
    Replay refuses a `remove` that proposes bytes, has a stage record, or carries
    a stage identity; compaction carries `kind`. Older binaries refuse a ledger
    that holds a `remove` record. A `remove` entry's original need not be UTF-8.
  - **Restore:** trusted `file restore --removed` (and
    `FileBroker::restore_removed_file`) recreates a deleted file through the
    audited exclusive create when its name is free, records no new operation, and
    does not restore its mode, owner, access list, or timestamps. A replacement
    checkpoint and a removal checkpoint each refuse the other route.
  - **Review:** the desktop approvals window reproduces the digest from any of the
    five file-write tools (at most eight distinct candidates) and shows `From`,
    `To`, `Size`, and `SHA-256` for a rename and `File`, `Size`, and `SHA-256`
    for a delete. A rename review is stale once its source changed or its
    destination exists; a delete review is stale once the file changed or is gone.
  - **Limits:** neither tool detects a concurrent writer, and neither is
    power-loss qualified. The context estimate for tool definitions rises from
    5 KiB to 6 KiB (the eight definitions serialize to 5,968 bytes). The Linux
    paths are not qualified on a Linux host. A bounded read that exceeds its
    limit now carries a typed marker, `is_oversize_entry`, so a source over
    1 MiB is told from other invalid objects; the error kind is unchanged.
  - **Tests:** new platform tests cover the no-replace rename (existing target,
    directories, junctions, hard links, changed source, a swap the sharing mode
    prevents, and faults before and after the call) and the verified-handle
    removal (swapped name refused, single attempt, faults). New core tests cover
    the `remove` ledger rules and refusals, removal and restore through the
    broker, the audit record, strict parsing, the approval flow, cross-tool
    non-consumption, refusals, live-permission gating, output-fit refusal, schema
    0.4.0 replay, the eight-tool list, and review fields and staleness. New app,
    CLI, and frontend tests drive both tools through the desktop service, the
    operator flow, and `file restore --removed`.

- Version 0.37.0 adds registry credentials for the trusted `packages fetch`
  (Phase C20). See ADR-0056 and
  [registry credentials](docs/execution.md#registry-credentials). Until now
  fetch sent no credentials, so a private registry could not be used. It was
  developed on branch `codex/model-file-tools` and merged to `main` in PR #40.
  It adds no dependency.
  - **Binding:** `workspace package-credential-set <profile> --origin <origin>
    --auth bearer|basic --revision <n>` reads one secret from piped input only
    and binds it to one declared origin of a package-network profile.
    `package-credential-remove` unbinds and deletes it, and removing the
    profile unbinds every credential in the same event. Secrets are stored
    through the existing DPAPI or Secret Service store; the control journal
    records only the opaque ID and backend. Bearer secrets are visible ASCII
    without spaces; Basic secrets need a non-empty user before the first `:`.
  - **Fetch:** the request carries a sensitive `Authorization` header only when
    the matched origin, chosen by the longest path prefix, has a binding.
    Redirects stay refused, so the header cannot follow one. A bound secret
    that cannot be read refuses the fetch before a start record, and nothing is
    sent. The start record and report carry an optional `credential_id`.
  - **Limits:** the secret still crosses the network to the declared origin,
    which may log it. A journal with the new events cannot be read by an older
    version. Only loopback HTTP is tested; live HTTPS registries are not.
  - **Tests:** header shape for both schemes, no header on an unbound origin,
    no request when the secret is missing, no credential on a refused
    redirect, journal replay and refusals, store ordering, base64 vectors, and
    a CLI workflow that scans every data file and output for the secret.
- Version 0.36.0 adds two approval-gated model file tools, multi-edit and create
  (Phase C18). See ADR-0054 and the
  [multi-edit and create routes](docs/file-access.md#model-multi-edit-and-create-routes-adr-0054).
  Until now the model could change a file only one exact replacement at a time,
  each needing its own approval and checkpoint, and could not create a file.
  It was developed on branch `codex/model-file-tools` and merged to `main` in
  PR #40. It adds no dependency.
  - **Tools:** `workspace_multi_edit_file` applies one to 16 exact replacements
    to one existing file under one approval and one checkpointed apply.
    `workspace_create_file` creates one new UTF-8 file through the broker's
    exclusive create. Both are advertised and dispatched only under live
    `model_tools`, `read`, and `write`, with the edit tool's per-call recheck
    and `edit_disabled` denial. Tool schema 0.4.0; 0.2.0 and 0.3.0 sessions
    still replay. Six of the eight tool-name slots are used, and no cap rose.
  - **Approvals:** both reuse the `file_write` operation, so the
    writers-stopped acknowledgement is required and no enum, wire type, or
    TypeScript union changed. Each has its own digest domain tag
    (`omgcode-file-multi-edit-v1`, `omgcode-file-create-v1`), so an approval for
    `workspace_edit_file`, multi-edit, or create is never consumed by another
    tool. The approval flow itself is one shared gate; the edit tool's digest,
    codes, and messages are unchanged.
  - **Multi-edit rules:** every `old_text` must occur exactly once in the
    original live bytes and the matches may not overlap (`edit_overlap`);
    touching matches are allowed. The messages name the 1-based edit index and
    never file text. The result must differ and fit 1 MiB.
  - **Create rules:** before an approval is recorded, a live audited read must
    find the path absent (`file_exists`) and a listing must find the parent
    (`not_found`). A file that another writer creates after approval is never
    replaced; the call returns `file_exists` and the approval stays spent.
    Creation is not checkpointed. An uncertain creation is a terminal failure
    that leaves the pending file-operation record for the trusted
    acknowledgement.
  - **Review:** the desktop approvals window reproduces the digest from any of
    the three tools (at most eight distinct candidates in total) and shows
    numbered `Old text N` and `New text N` fields for a multi-edit and
    `File`, `Size`, `SHA-256`, and `Content` for a create. A create review is
    stale once its path exists. The approvals label reads "File change".
  - **Limits:** the 4 KiB argument cap bounds create content and multi-edit
    size. There is no multi-file atomicity and no concurrent-writer detection,
    and neither tool is power-loss qualified. No model delete or rename tool
    exists. The schema estimate for context accounting rises from 4 KiB to
    5 KiB (the six definitions serialize to 4,546 bytes).
  - **Windows missing paths:** the platform now exports `is_missing_entry`,
    which recognises the native not-found status Windows keeps inside an
    `ErrorKind::Other` error. A missing path in a read, list, edit, or create
    call is now the recoverable `not_found` on Windows, as it already was on
    Linux, instead of a terminal `native_error`.
  - **Tests:** new core tests cover strict argument parsing, the approval flow,
    cross-tool non-consumption, refusals, live-permission gating, output-fit
    refusal, summaries, and schema 0.3.0 replay. New review tests cover exact
    fields, staleness, the shared candidate bound, and hostile text. New app
    and CLI tests drive both tools through the desktop service and the operator
    flow. New frontend tests cover the review fields and the mock detail.

- Version 0.35.0 compacts the checkpoint ledger in place and raises its bounds
  (Phase A5). See ADR-0053 and
  [ledger compaction](docs/file-access.md#implemented-ledger-compaction-phase-a5).
  Until now the ledger held at most 4,096 records and 8 MiB for an
  installation's lifetime, so about 580 applies with deletion exhausted it.
  It was developed on branch `codex/checkpoint-ledger-compaction` and merged
  to `main` in PR #40. It adds no dependency.
  - **Bounds:** the ledger may hold 65,536 records and 64 MiB, and the store's
    aggregate quota grows from 64 MiB to 128 MiB. The 64-entry bound and the
    64 KiB record bound are unchanged.
  - **Format:** a compacted ledger is the original `created` record, one
    `compacted` record with the replaced ledger's size, SHA-256, record count,
    and revision floor, and one `checkpoint_carried` record per retained entry.
    Replay rebuilds each carried entry through the ordinary transitions and
    requires it to be resolved. `file checkpoints` reports `compacted_from`.
    Readers older than 0.35.0 refuse both new record types.
  - **Triggers:** the trusted `file compact-checkpoints --discard-history`
    command, and apply, restore, and deletion when the ledger lacks room for
    their records. Both refuse while an operation is unresolved or a deletion
    is unfinished, and write nothing when nothing would be dropped.
  - **Publication:** the store replays the candidate, writes and syncs
    `ledger.compact`, reads it back, checks the live ledger is unchanged, and
    replaces `ledger.jsonl` with one handle-relative rename: `renameat` on
    Linux and a POSIX-semantics replace-if-exists `NtSetInformationFile`
    rename on Windows. It flushes the directory and reopens and compares the
    ledger. A failure after the candidate exists is uncertain, poisons the
    writer, and is not retried. The new `PrivateDirectory::replace_file`
    performs the rename and checks that the name then refers to the source.
    Neither the rename nor the flush is power-loss qualified.
  - **Replay:** an append validates only its own record, and operation IDs are
    indexed, so a full replay is linear in its records.
  - **Deleted history:** compaction discards every record of deleted entries.
    Only the replaced ledger's digest, size, and record count remain.
  - **Tests:** new core tests cover carried state, refusal of unresolved work,
    each compaction fault, and compaction at the record cap before apply and
    before deletion. New replay tests cover the record positions, carried
    state reachability, and claim bounds. New CLI tests cover the command, and
    new platform tests cover the native rename on both platforms. The replay
    cap tests and the aggregate quota test use the new bounds.
- A [filesystem and power-loss qualification plan](docs/filesystem-qualification.md)
  defines the release filesystem matrix and the block-level and physical
  power-cut campaigns for the checkpoint store and trusted publication. None of
  it has run, and it changes no support claim.
- A Testing build workflow (`.github/workflows/testing-build.yml`) runs on every
  push to `main`. It calls the Rust and Frontend workflows, builds release
  binaries of `omgcode` and `omgcode-desktop`, and packages them without an
  installer for Windows x86_64 (`.zip`), Ubuntu x86_64 on `ubuntu-latest`
  (`.tar.gz`), and Fedora 44 x86_64 in a digest-pinned container (`.tar.gz`).
  Each package job checks that both binaries start. After every job passes, a
  publish job, the only one with `contents: write`, replaces the rolling
  `latest` prerelease and tag with the archives and a `SHA256SUMS` file. It
  refuses a commit behind the published one, so a re-run of an older run cannot
  roll the release back, and runs queue per ref, so a manual run on another
  branch cannot displace a waiting main run. The workspace tests do not run on
  Fedora. Assets are named `omgcode-<platform>.<zip|tar.gz>`. The Rust and Frontend workflows no
  longer trigger on a push to `main`, gain `workflow_call`, and use
  caller-scoped concurrency groups; the Rust workflow takes a `linux-runner`
  input. There is no application change, so the version stays 0.34.0. This
  workflow has not run on GitHub. See ADR-0052 and
  [the testing build](docs/repository-checks.md#testing-build-workflow).
- Version 0.34.0 lets a cancel request stop every model request, streamed or
  not, and the compaction requests, and lets an interrupt cancel a CLI turn
  (Phase D6). See ADR-0051 and
  [cancelling every request](docs/provider-authentication.md#cancelling-every-request-0340).
  Until now a non-streamed request and every compaction request ran to their
  end or to the thirty-second deadline, a non-streamed text-only turn had no
  cancel token, and Ctrl-C ended the CLI and left an open turn. It was
  developed on branch `codex/request-cancellation` (PR #34), stacked on
  `codex/desktop-interface`, and reached `main` with PR #33 in merge commit
  `9c9f606` on 2026-11-17. It adds no dependency and
  removes reqwest's `blocking` feature, which drops `futures-channel` and
  `futures-sink` from two dependency lists in `Cargo.lock`.
  - **Adapter:** `complete` and `complete_with_tools` take a `CancelToken`, like
    the streamed methods. All four methods share one transport: an async client
    built inside a single-thread runtime created for the request, with the
    settings and the thirty-second deadline of ADR-0050. The token is checked
    before the request is sent, while the response head is awaited, and before
    and while each piece of the body is awaited, every 25 ms. A set token drops
    the request and returns `ProviderError::Cancelled`; a non-streamed body
    read in part is discarded. The 1 MiB response bound is applied as pieces
    arrive. The blocking client is removed. The wire request is unchanged.
  - **Turn:** every chat turn creates one token after the session checks and
    before the compaction check, and `ChatHooks::on_cancel_token` receives it
    on every path, streamed or not. The new `ChatHooks::cancel` lets a front
    end supply the token, and the new `TurnRuntime::with_cancel_token` hands it
    to the runtime. A token already set when the turn would start ends it as
    `cancelled` before the turn marker, recording nothing; the text-only path
    now matches the runtime here.
  - **Compaction:** `compact_journal` takes a token. A cancelled compaction
    fails with the error kind `cancelled` and the message "Compaction was
    cancelled; nothing was recorded", and the journal is unchanged.
  - **CLI:** `omgcode chat` and `session compact` install the interrupt handler
    of the trusted `run` command once the journal is open. Ctrl-C or
    Ctrl-Break on Windows and `SIGINT` or `SIGTERM` on Linux set the token. The
    command fails with the code `cancelled`; a chat turn that had started is
    recorded as cancelled and the error carries the session locator. A handler
    that cannot be installed fails the command with the new code `interrupt`.
    `omgcode-platform` gains `watch_interrupt`, which runs a closure once on an
    interrupt; `cancel_on_interrupt` wraps it. `capabilities` reports
    `cancellable_adapters: ["lm_studio"]`.
  - **Desktop:** no command or wire type changes. `chat_cancel` and exit now
    stop a non-streamed request (`--stream off`) and a pre-turn compaction. A
    turn cancelled before it handed over its token ends before it is recorded.
  - **Tests:** core fixtures for a cancel of a non-streamed text and tool
    request before sending and before the head, a unit test that cancels
    while the rest of a held body is awaited once the head has arrived, and a
    slow non-streamed reply under a live token; the runtime's caller token; app
    tests for cancelled non-streamed text and tool turns, a cancelled pre-turn
    compaction, a cancelled `compact_journal`, and a token set before the turn;
    desktop tests for cancelling a non-streamed turn and for the shutdown grace
    with a turn held in an event sink; Linux CLI tests that deliver `SIGINT`
    during `chat` and `session compact`; and `watch_interrupt` in the platform
    interrupt test. Two tests that asserted the old behaviour were rewritten:
    `a_text_only_turn_..._calls_the_cancel_hook_once` (it skipped the hook) and
    the desktop `cancelling_a_non_streamed_text_turn_stops_its_request` (it
    asserted that cancelling changed nothing). Two others were replaced:
    `a_non_streamed_text_turn_never_calls_the_cancel_hook_and_cannot_be_cancelled`
    and the desktop shutdown-grace test's use of a held non-streamed reply,
    which can now be cancelled.
  - **Still not interruptible:** a read, list, or edit tool call in progress.
    Not verified: a live LM Studio server, and an interrupt delivered to the
    CLI on Windows.
- Version 0.33.0 interrupts a streamed model request when a turn is cancelled
  (Phase D5). See ADR-0050 and
  [cancellation](docs/provider-authentication.md#cancellation-0330). Until now
  cancellation was checked only between model rounds and tool calls, a request
  in flight ran to its end or to the thirty-second deadline, a text-only turn
  had no cancellation point, and on exit the desktop abandoned a turn still
  waiting on the model, leaving an open turn. It was developed on branch
  `codex/desktop-interface` and merged by PR #33 on 2026-11-17. It adds no dependency and no
  cargo feature.
  - **Adapter:** `complete_streaming` and `complete_with_tools_streaming` take a
    `CancelToken`. The streamed request runs on an async HTTP client inside a
    single-thread runtime created for that one request. The client is built
    inside that runtime and is not reused. Its settings equal the blocking
    client's: no proxy, no redirect, no retry, the same connect timeout, and
    the same thirty-second deadline for the whole response. The token is
    checked before the request is sent, so an already cancelled turn makes no
    connection, while waiting for the response head, and while waiting for each
    piece of the body, every 25 ms, and also before each piece. When it is set
    the request is dropped, which closes the connection, and the method returns
    the new error `ProviderError::Cancelled` (`local model request was
    cancelled`). Text already delivered stays delivered and is still
    provisional. The event-stream rules of ADR-0049 are unchanged; the reader
    is now a parser fed bytes in any chunking. The non-streaming methods keep
    the blocking client and cannot be interrupted.
  - **Runtime and recorded outcome:** `ToolModelRequest` carries the turn's
    cancel token and `ModelError` gains `Cancelled`. When a model returns it
    and the token is set, the turn ends as it does for a cancellation between
    rounds: failure reason `cancelled`, error `TurnError::Cancelled`. A model
    that returns it while the token is not set is recorded as a model error. A
    streamed text-only turn now creates a cancel token and hands it to the
    front end through the existing `on_cancel_token` hook. A cancelled request,
    or a cancellation seen after the reply arrived and before it is recorded,
    ends the turn with the failure reason `cancelled`. A non-streamed text-only
    turn creates no token and cannot be cancelled. A cancelled turn has a
    turn-failed record with the reason `cancelled`, no assistant message, and
    no open turn. The partial text is never recorded.
  - **Error kind:** the application layer reports a cancelled turn with the new
    kind `cancelled` and the message `turn was cancelled`. The tool path
    reported it with the general kind `turn` before.
  - **Desktop and frontend:** `chat_cancel` now stops a streamed request. The
    turn ends as `failed` with the error code `cancelled`, `finished` is
    pushed, and the main window shows the plain notice "Turn cancelled." with
    no error styling, decided by the error code only. Exit cancels every
    running turn, so a streamed turn ends within the five-second grace period
    and leaves no open turn. No command, argument, event, or wire type
    changes; the shell still has 19 commands. The content security policy, the
    windows, and the navigation guard are unchanged.
  - **Compatibility:** no journal record changes shape, and sessions stay at
    schema version 3.
  - **Limits:** these are not interrupted: a non-streamed request
    (`omgcode-desktop --stream off`, or the CLI without `--stream`), the
    compaction request before a turn, and a tool call in progress. The CLI has
    no cancel source, so stopping its process still leaves an open turn. A
    long generation still fails at the thirty-second deadline. No live LM
    Studio server was used, and no window has been opened on Linux. The
    Windows shell was driven end to end against a mock that holds a stream
    open, which does not qualify a live server. The CI workflows have still
    never run.
- Version 0.32.0 streams the local model's reply and pushes chat events to the
  desktop window (Phases D4 and E6). See ADR-0049 and
  [streamed replies](docs/provider-authentication.md#streamed-replies-0320).
  Until now the adapter sent one non-streaming request, and the desktop
  learned that a turn had ended by calling `chat_status` every 750 ms. It was
  developed on branch `codex/desktop-interface` and merged by PR #33. It adds no
  dependency.
  - **Adapter:** `LocalModelClient::complete_streaming` and
    `complete_with_tools_streaming` send the same body as the non-streaming
    methods with `stream: true` and `Accept: text/event-stream`.
    `stream_options` is never sent. The non-streaming methods are unchanged
    and remain the default. The response is read as server-sent events under
    strict rules: a success status and the `text/event-stream` content type;
    the 1 MiB response limit and the thirty-second request deadline cover the
    whole stream; LF or CRLF lines; empty lines, comment lines, and the
    `event`, `id`, and `retry` fields are ignored and any other non-`data`
    line is refused; `[DONE]` ends the stream; end of input without `[DONE]`
    is the new error `IncompleteStream` (`local model stream ended before
    completion`); every payload goes through the parser that refuses duplicate
    keys; a non-null `error` member is refused and never reported; zero or one
    choice and one finish reason, with the same accepted finish reasons as
    before. The text method refuses any tool call. Tool calls are assembled by
    `index` (in order from 0, below 64, only `index`, `id`, `type`, and
    `function` with `name` and `arguments`, `id` set once, pieces
    concatenated, a null member treated as absent). The assembled value holds
    only the members received, so the existing tool-call validation applies
    unchanged. Usage counters are present only when the server sends them.
  - **Provisional text and redaction:** text goes to the caller as each payload
    passes validation. It is provisional: a later failure fails the request and
    the delivered text is not a reply. `ChatHooks::on_stream` receives
    `ChatStreamEvent::RequestStarted` before each model request of a turn and
    `ChatStreamEvent::Text` for each piece. A turn sends streamed requests only
    when the hook is set, and compaction requests are never streamed.
    `StreamRedactor` removes the known server token across piece boundaries by
    withholding any tail that could be the start of the token. If its output
    would itself contain the token, it emits nothing further for that request.
    The final reply is still redacted as a whole before it is recorded.
    Streaming changes no journal record, and the journal does not say whether a
    reply was streamed. Sessions stay at schema version 3.
  - **CLI:** `omgcode chat --stream` writes the provisional text to standard
    error as it arrives, escaped by `DisplaySafeStream`, the streaming form of
    core's display-safe escaping, so model output cannot send control sequences
    to a terminal. It writes one line per model request that produced text.
    Standard output still carries the one JSON result. A failed write to
    standard error stops further writes and does not fail the turn. Without the
    flag the request is not streamed. `session compact` has no such flag.
    `capabilities` reports `"streaming_adapters": ["lm_studio"]`.
  - **Desktop:** a new command, `chat_subscribe`, is allowed for `main` only,
    so the shell has 19 commands (16 for `main`, 3 for `approvals`). Its
    argument `on_event` is a Tauri IPC channel created by the caller. The
    service keeps at most one subscriber; a new subscription replaces the old
    one and first replays the preview of every running turn. Events are tagged
    by `kind`: `request_started`, `delta` (text of at most 1,024 bytes),
    `preview_truncated` (the 16 KiB preview bound for one request was reached),
    and `finished` (the turn left `running`; the caller reads `chat_status`).
    The service keeps each running turn's preview for the current request
    only. Preview text is returned as received after token redaction, like
    transcript text. A guard sends `finished` after the result is recorded and
    records a panicked turn as failed first, so `chat_status` read after
    `finished` never reports `running`. Events are sent while the hub lock is
    held, and the `turns` and `events` locks are never held together. A channel
    needs no capability beyond the command's own permission; Tauri events would
    need a `core:event` permission, and both windows still have no `core:`
    permission. The launch argument `omgcode-desktop --stream <on|off>`
    defaults to `on`; `off` sends non-streaming requests, and `finished` is
    still pushed. Any other value is a usage error with exit status 2. It
    exists because the stream rules have not met a live LM Studio server.
  - **Frontend:** the main window subscribes once, on the first send or watch.
    It no longer polls `chat_status` every 750 ms. It reads `chat_status` once
    on `finished`, keeps a five-second reconcile check while a turn runs in
    case an event is lost, and falls back to the 750 ms poll if subscribing
    fails. While a turn generates, the open session shows one live entry
    labelled "Assistant (generating, not saved yet)", updated at most once per
    animation frame and replaced by the recorded transcript when the turn
    settles. A note appears when the preview is cut off. The frontend keeps
    previews for up to 4 sessions it is not tracking and bounds each at 64 KiB
    of UTF-16 code units. It renders preview text as text and marks
    bidirectional overrides. The command name lives in `src/ipc/chat_events.ts`,
    which only the main bundle imports, and a bundle test checks that no
    approvals asset contains `chat_subscribe`. The approvals polls (3 seconds)
    are unchanged.
  - **Compatibility:** the non-streaming adapter methods, the journal records,
    schema version 3, the content security policy, the windows, and the
    navigation guard are unchanged. Cancellation is still cooperative, between
    rounds and tool calls; a request in flight is not interrupted.
  - **Limits:** the stream rules were checked against local fixtures only, and
    no live LM Studio server was used. The Windows shell was driven end to end
    against a paced event-stream mock, which does not qualify a live server.
    No window has been opened on Linux, so the channel is unverified there. A streamed text reply has no usage
    counters unless the server sends them. Preview text can differ from the
    recorded reply: a later failure discards it, and a reply over the 16 KiB
    session message limit is shown in part and then fails as before. The
    request deadline is still thirty seconds for the whole response, so a long
    generation fails as before. The approvals polls and the session tree still
    do not use push. The CI workflows have still never run.
- Version 0.31.0 binds a stored credential to its profile's endpoint (Phase
  D3). See ADR-0048 and
  [endpoint binding](docs/provider-authentication.md#endpoint-binding-0310).
  In 0.30.0 a stored token went to whichever literal loopback endpoint the
  operator named with `--endpoint`. It was developed on branch
  `codex/desktop-interface` and merged by PR #33. It tightens the 0.30.0
  behaviour, which reached `main` only in the same merge and was never
  released, and adds no dependency.
  - **Profile endpoint:** `workspace provider-profile-add <name> ... --endpoint
    <url>` records one endpoint on a profile. `provider-profile-show` and
    `status` print `"endpoint"` only when one is recorded; a profile without
    one prints as before. An endpoint is not a secret. It is fixed for the
    profile's life: no command changes it. To use another endpoint, remove the
    profile and add a new one. Removing a profile already records the unbinding
    and deletes its credential, so a stored credential cannot be moved to
    another endpoint.
  - **Validation:** only an `lm_studio` profile accepts an endpoint. It must be
    `http://<literal loopback IP>:<non-zero port>/v1` (or `/v1/`), with no user
    information, query, or fragment, and at most 256 bytes. This is the rule
    the local adapter enforces on every request. Core has one implementation
    (`validate_base_url`), used by the provider client and the profile record,
    and journal replay applies it again. Every other provider kind refuses an
    endpoint for now. The text is stored exactly as given. The refusals are
    `provider profile refused: an lm_studio endpoint must be
    http://<loopback IP>:<port>/v1 with no user information, query, or
    fragment`, `... the provider endpoint is longer than 256 bytes`, and `...
    this provider kind does not accept an endpoint yet`.
  - **Selection:** a selected profile supplies the endpoint and the token.
    `ControlStore::provider_credential_binding` returns the recorded endpoint
    with the credential decision, so the two cannot come from different
    places. It still takes no credential store. It checks the settings store,
    the profile, the provider kind, the endpoint, and then the authentication
    mode. A selected profile with no recorded endpoint is refused in every
    authentication mode with a `credential` error that starts
    `endpoint_not_recorded:`, before any native store access or request.
    `--endpoint` and `--provider-profile` together are a usage error with exit
    status 2 in `omgcode chat`, `omgcode session compact`, and
    `omgcode-desktop`. The default value of `--endpoint` does not trigger it.
    Without a profile, `--endpoint`, its default, and `OMGCODE_LM_TOKEN` behave
    as before.
  - **Desktop:** with a profile, the shell resolves the endpoint once at
    launch, and a failure exits with status 1 before any window opens. That
    value is the process's fixed endpoint: the webview is shown it and each chat
    request is compared with it. Each turn resolves the profile again. If the
    recorded endpoint no longer equals the launch value, because the profile
    was removed and added again, `chat_send` fails at once with a `credential`
    error that starts `endpoint_changed:` and no turn starts. A replaced
    profile with the same endpoint and a new credential is accepted. The wire
    contract is unchanged.
  - **Compatibility:** the profile record's `endpoint` field is written only
    when present, so a control journal without endpoints replays and serializes
    with its exact bytes. A journal that contains an endpoint cannot be read by
    0.30.0 or earlier, which reject the unknown field. Replay rejects an
    invalid endpoint, an endpoint on a kind that does not accept one, and any
    unknown field. A profile recorded before 0.31.0 has no endpoint and cannot
    be selected until it is removed and added again with `--endpoint`; the
    credential must then be stored again.
  - **Capabilities:** `capabilities` adds `"provider_profile_endpoints": true`.
  - **Limits:** only `lm_studio` profiles accept an endpoint. No endpoint rule
    exists for a non-loopback provider, HTTPS, or certificates, and no cloud
    adapter exists. Any process running as the same user can still read a stored
    credential. A hand-edited control journal is checked only by replay
    validation and is not tamper-evident. The frontend shows nothing about the
    credential source beyond the endpoint text it already displayed.
- Version 0.30.0 adds stored credential use for the local LM Studio adapter
  (Phase D2). See ADR-0047 and
  [stored credential use](docs/provider-authentication.md#stored-credential-use-0300).
  Until now nothing read a stored credential, and the adapter took its optional
  server token only from `OMGCODE_LM_TOKEN`. It was developed on branch
  `codex/desktop-interface` and merged by PR #33. It adds no dependency outside
  the existing workspace set (`omgcode-app` now uses `zeroize`).
  - **Selection:** `omgcode chat --provider-profile <name>` and `omgcode
    session compact --provider-profile <name>` read the token from the
    credential bound to that recorded `lm_studio` profile. `omgcode-desktop
    --provider-profile <name>` does the same for the whole process, fixed at
    launch; the webview cannot choose or see it and the wire contract is
    unchanged. With a profile selected, `OMGCODE_LM_TOKEN` is not read.
    Without one, behaviour is unchanged and the variable remains the
    prototype input, which still does not meet the credential-service
    requirement.
  - **Core checks:** `ControlStore::provider_credential_binding(name,
    adapter_kind)` takes no credential store, so it cannot touch native
    storage. It refuses an unknown profile, a profile of another provider
    kind, a `subscription` profile, and an `api_key` profile with no bound
    credential, and it yields no token for a `none` profile. The native store
    is opened only when it returns a binding.
    `ControlStore::load_provider_credential` then refuses a binding stored by
    another backend before it reads any secret. The adapter passes
    `lm_studio`, so a key recorded for another provider is never sent to it.
  - **Failure:** any failure on the profile path ends the turn with a
    `credential` error before a model request is built. The message is `<cause
    code>: <text>`, with the codes `unknown_profile`, `wrong_provider`,
    `subscription_unsupported`, `not_bound`, `other_backend`,
    `settings_unusable`, `credential_not_found`, `credential_locked`,
    `credential_unavailable`, `credential_corrupt`,
    `credential_prompt_required`, `credential_io`, `credential_refused`, and
    `credential_invalid`. A missing or busy settings store is also a
    `credential` error, with no cause code, and a busy store is not retried.
    There is no fallback to no token or to another token. A locked Secret
    Service is an error; OMGCode still never runs a prompt. In the CLI the
    credential is resolved before the endpoint check and before any session or
    journal exists, so the error JSON has no session locator.
  - **Rotation and lifetime:** the secret is loaded while the settings store is
    held, so a rotation cannot delete the item between the binding lookup and
    the load. The store is released before any network request. A read records
    nothing: no control-journal entry and no revision change, and the session
    journal does not name the profile or the credential. The token is held in
    a zeroing buffer with a redacted `Debug` and no serialization for one
    turn, and the existing redaction of the token from recorded and returned
    text applies. The provider clients' request-header copies and transport
    buffers are not zeroed.
  - **Desktop:** the service resolves the token again for every turn and caches
    nothing, so a rotated credential applies to the next turn. An unreadable
    credential is a synchronous `credential` error and no turn thread starts.
    With a profile selected, the shell also resolves once at launch and exits
    with status 1 and `omgcode-desktop: credential: <cause>: <text>` before any
    window opens. The frontend shows nothing about the credential source.
  - **Capabilities:** `capabilities` adds `"stored_credential_adapters":
    ["lm_studio"]`. `provider_adapters` stays `false`: no adapter exists for
    any provider other than the local LM Studio route.
  - **Limits:** the credential is bound to a provider kind, not to an endpoint,
    so a stored LM Studio token is sent to whichever literal loopback endpoint
    the operator selects. Any process running as the same user can still read
    the stored credential. A memory-only session credential is not
    implemented, and no cloud adapter, subscription sign-in, token refresh, or
    account lifecycle exists.
- Version 0.29.0 adds the desktop interface and session tree (Phase E). See
  ADR-0044, ADR-0045, and ADR-0046, and the
  [desktop interface guide](docs/desktop-interface.md). It is a prototype,
  merged from branch `codex/desktop-interface` by PR #33; it has no installer and has run only on
  Windows. No CLI command changed behaviour: every existing CLI test suite
  passes unmodified, and `model_tools.rs` and `context_cli.rs` moved from
  `omgcode-cli` into the new `omgcode-app` crate.
  - **Journal inspection:** `SessionInspection::inspect` reads one journal
    without any lock call, without following links, and with the writer's
    validator, so a viewer never makes a writer report `Busy`. On Windows a
    lock or sharing violation becomes `Busy` with no retry. Bytes after the last
    line feed are ignored and reported as `incomplete_tail`; the file is never
    changed, and `SessionJournal::open` still rejects such a file. The result
    adds `created_at`, `updated_at`, and an ordered list of transcript entries;
    a request manifest entry carries the model, prompt version, and tool names
    only. `MessageSource` is now public.
  - **Discovery:** `session::discover` and `session::locate` walk only the dated
    `sessions` layout with a strict file-name parser, never open a journal or
    follow a link or reparse point, and stop with `LimitReached` after 50,000
    journals or 500,000 directory entries.
  - **Session index:** `session_index::SessionIndex` keeps a derived SQLite
    index with FTS5 in `<data_root>/session-index-v1/index.sqlite3`. It is a
    cache that is deleted and rebuilt when it is foreign or corrupt at open.
    Refresh is incremental and bounded to 1,000 journals per call; a busy
    journal keeps its last metadata, and an invalid journal is listed with a
    code. Search quotes every term and binds the expression as a parameter; it
    refuses more than 16 terms or 256 characters. Titles and the user,
    assistant, tool, and summary text are indexed; tool arguments, manifests,
    and instructions are not. New dependency: `rusqlite` 0.43.0 with the
    bundled SQLite 3.54.1 (MIT), which compiles C source at build time, so a C
    compiler is required. The lockfile gains `rusqlite`, `libsqlite3-sys`,
    `fallible-iterator`, and `fallible-streaming-iterator`.
  - **Application library:** `omgcode-app` holds the chat turn, compaction,
    session creation, the data-root resolver, token redaction, and
    `DesktopService`. The CLI and the desktop shell both call it. It grants no
    authority. Chat gains a cooperative cancellation hook; the CLI does not use
    it, and it cannot interrupt a provider request in flight.
  - **Approval review:** core adds `review_approval` and display-safe text. It
    recomputes an approval's digest from the recorded tool request with the
    tool handler's own function and returns `exact`, `stale`, or `not_found`.
    It decides, consumes, and applies nothing. `ControlStore` gains
    `workspaces()`, `directory_path()`, and `directory_display()`.
  - **Desktop shell:** the new `omgcode-desktop` crate is a Tauri 2 shell with
    two windows, 18 commands, a capability file per window and no `core:`
    permission, a Rust window check as the first statement of every handler, a
    content security policy, a navigation guard, and a five second bounded
    shutdown. It takes `--data-dir` and `--endpoint` and reads no other
    configuration. The webview receives no host path, journal path, or token.
    Chat tools follow the workspace settings as in the CLI. New dependencies:
    `tauri` 2.12.6 (`wry` and `x11` features only) and `tauri-build` 2.7.5,
    Apache-2.0 OR MIT, with no plugin, tray, updater, asset protocol, or
    devtools feature. The lockfile grows by about 283 entries. A Linux build
    needs the WebKitGTK development packages.
  - **Approvals window:** a separate `approvals` window holds the only decision
    controls. Approving needs an `exact` review binding and a single-use review
    token that lives 120 seconds; a file edit also needs the writers-stopped
    checkbox. The CLI `approvals` commands are unchanged. The window is still
    web content and is not a trusted computing base.
  - **Frontend:** `crates/omgcode-desktop/ui` is strict TypeScript with Vite,
    Vitest (jsdom), and Biome, with one runtime dependency, `@tauri-apps/api`
    2.12.5. Versions are exact, the lockfile is committed, and `.npmrc` sets
    `ignore-scripts=true`. The interface builds its document from text nodes
    only; tests scan for markup injection, inline script, remote resources, and
    browser storage. It polls for chat status and approvals; there is no push
    channel.
  - **Continuous integration:** the Rust workflow installs the Tauri Linux
    packages, sets up Node 24, builds the frontend before Clippy, and has a 40
    minute timeout (was 20). A new Frontend workflow runs the type check, Biome,
    Vitest, and the bundle checks on Ubuntu 24.04 and Windows Server 2025.
    `.gitattributes` checks the frontend out with LF. The root `.gitignore`
    gains `node_modules/` and `dist/`.
  - **Limits:** on Linux the shell builds and the workspace tests pass (WSL
    6.6, Ubuntu 24.04), but no window has been opened there, so its webview,
    IPC, and capability enforcement are unverified on Linux. The workflow
    changes have not run on GitHub, and CodeQL's JavaScript/TypeScript
    selection is unverified. Two link tests are skipped on a host without
    symlink privilege; they ran on Linux. The shell has no packaging, streaming, settings
    interface, development panels, or recovery interface. Corruption inside an
    index table behind a valid header is not rebuilt automatically, and two
    versions sharing a data root rebuild each other's index.
- Version 0.28.0 adds the approval-gated model edit tool (Phase C17). See
  ADR-0043.
  - **Tool:** `workspace_edit_file { path, old_text, new_text }` replaces
    exactly one occurrence of a non-empty `old_text` in an existing UTF-8
    regular file. The current and proposed bytes must each fit 1 MiB, and the
    arguments stay within the existing 4 KiB limit. Unknown fields, missing
    fields, an empty `old_text`, and absolute, rooted, or parent paths are
    refused before dispatch. The tool cannot create, delete, or rename files,
    and it has no multi-edit form.
  - **Offer and dispatch:** chat offers the tool, and the runtime dispatches
    it, only while the workspace's live `model_tools`, `read`, and `write` are
    all enabled. Because `read` and `write` default to enabled, enabling
    `model_tools` now offers the edit tool; disable `write` to remove it. A
    call without live `read` or `write` is denied with `edit_disabled`. The
    tool schema version is 0.3.0; sessions that recorded 0.2.0 still replay.
  - **Approval:** each call reads the live file through the audited broker and
    binds a `file_write` approval to a digest under the domain tag
    `omgcode-file-edit-v1`. The digest covers length-prefixed fields for the
    session, workspace, normalized path, and the size and SHA-256 of both the
    current and the proposed bytes, so the expected value comes from the live
    read and a changed file needs a new approval. The summary holds the path,
    sizes, and 12-character digest prefixes, never file text, with control
    and hidden formatting characters replaced. The first call returns
    `approval_required` and writes nothing; a pending record returns
    `approval_required` and a denied one `approval_denied`.
  - **Writers-stopped acknowledgement:** `approvals approve <id>
    --writers-stopped` is required for a `file_write` record and refused for
    every other operation. The decision records `writers_stopped`, which
    `approvals show` and `list` report. Core `consume_approval` refuses a
    `file_write` record without it; such a record from an earlier journal
    still replays. A control journal holding the acknowledgement cannot be
    read by 0.27.0; journals without it keep their exact bytes.
  - **Apply:** an approved identical call consumes the record and then calls
    the existing `apply_replacement` with the captured size and SHA-256 as
    the expected value. `edit_no_match`, `edit_ambiguous`, `edit_unchanged`,
    `edit_too_large`, `non_utf8`, and the checkpoint admission and conflict
    codes, such as `checkpoint_conflict`, `checkpoint_pending`,
    `checkpoint_busy`, and `checkpoint_unsupported`, are recoverable results
    that let the turn continue. Corrupt or uncertain checkpoint evidence,
    storage I/O failures, and denials end the turn. A consumed approval stays
    spent when the apply fails. A success returns the path, new size and
    SHA-256, and the checkpoint operation ID, never file contents. Neither
    apply route detects a concurrent writer.
  - **Review:** `session inspect` now lists every recorded tool request as
    `tool_requests`, with its turn, call ID, tool, and exact arguments, so the
    operator can review `old_text` and `new_text` before approving.
  - **Capabilities:** `model_write_tools` is `approval_required`, and
    `tool_policy` is
    `read_list_when_workspace_model_tools_enabled_edit_and_command_require_approval`
    on Linux and Windows. `workspace_file_tools` stays `false`.
- Version 0.27.0 adds the provider credential service (Phase D1). See
  ADR-0042. No provider adapter reads a stored credential yet.
  - **Native stores:** `omgcode-platform` stores each credential under a fresh
    random identifier and never overwrites one. Windows writes a DPAPI blob
    (current user, UI forbidden, entropy bound to the store label and
    identifier) create-only into `credentials-v1` of the verified-ACL private
    store, and rechecks the file's exact private DACL before decrypting.
    Linux stores one Secret Service item in the default collection, with
    `application` and `omgcode_credential` attributes. It creates an empty
    placeholder marked `omgcode_state=pending`, sends the secret only through
    the encrypted session, and then removes the marker; a placeholder loads as
    corrupt. A locked collection is reported, never unlocked, and a Secret
    Service prompt is dismissed and refused, never run. Other platforms,
    a missing bus or service, or no default collection are unavailable;
    nothing falls back to plaintext.
  - **Errors:** edited, truncated, or identifier-swapped Windows blobs, a
    broadened DACL, and duplicate Linux items are corrupt, never absent.
  - **Secrets in memory:** an owned buffer, bounded to 16 KiB, zeroed on drop
    and redacted from `Debug`.
  - **Journal:** `provider_credential_bound` and `provider_credential_removed`
    record a profile, an opaque identifier, and the backend under the
    revision rule. `provider_profile_removed` names a bound credential. Only
    `api_key` profiles accept one; subscription and `none` profiles are
    refused. Profile status reports `credential` as none or bound. A control
    journal written by 0.27.0 cannot be read by 0.26.0.
  - **CLI:** `workspace provider-credential-set <profile> --revision <n>`
    reads the secret from piped standard input only, removes one trailing
    newline, stores, binds, and then deletes a replaced credential.
    `provider-credential-remove` and `provider-profile-remove` unbind before
    deleting. An undeletable unbound item is a `credential_orphaned` warning.
    The secret is read before the control store is opened. Credential
    failures have stable `credential_*` error codes, including
    `credential_prompt_required` and `credential_binding_uncertain`, and
    `capabilities` reports `credential_store` and `provider_credentials`.
  - **CI:** the Linux job installs gnome-keyring and unlocks a login
    collection on the user session bus before the tests.
  - **Dependencies:** `zeroize` 1.9 (`alloc`), `secret-service` 5.2
    (Linux, `rt-tokio-crypto-rust`), zbus pinned to 5.19.0 as a direct Linux
    dependency with the features `secret-service` already enables, and the
    `windows-sys` `Win32_Security_Cryptography` feature. No crate was added
    to the lockfile for zbus.
- Version 0.26.0 adds readable context compaction and accounting. See
  ADR-0041.
  - **Manual:** `session compact` summarizes older active messages with the
    selected local model and records a schema-v3 `context.compacted` event.
    Original journal messages are retained.
  - **Automatic:** `chat --auto-compact --compact-threshold <tokens>` compacts
    before a turn when the conservative estimate reaches
    `min(threshold, safe input budget)`. Without auto-compaction, an oversized
    request is refused with a manual-compaction hint.
  - **Active context:** the labelled, untrusted summary replaces messages
    before the recorded boundary. The latest user message and all later
    assistant/tool messages stay verbatim, preserving the current turn and its
    tool pairs.
  - **Tool-result authority:** saved tool results reach the summarizer only
    under live `model_tools` and `read`, the same rule that replays them in a
    turn. The record states whether its summary used tool results; such a
    summary is withheld, and counted as withheld, when a later turn lacks that
    authority. Text-only chat and tool-enabled turns share one replay path for
    the active context.
  - **Validation:** the recorded digest must match the summary, and the first
    retained message must be a user message. A summary that would not shrink
    the active context is refused and records nothing.
  - **Accounting:** the pre-turn estimate counts input only, so the output
    reserve is not counted twice against the safe input budget. Compaction is
    also due at the 128-message and 256 KiB prompt-assembly limits. Summary
    chunks are sized from the summary request's output reserve and its full
    fixed prompt.
  - **Revocation:** live `model_tools` and `read` are rechecked before each
    summarizer request that carries tool-derived content.
  - **Schema 2:** existing schema-version-2 journals keep accepting tool
    manifests; the first draft of this change rejected them.
  - **Meter:** chat reports the conservative input estimate, context and
    output budgets, effective trigger, auto-compaction state, and compaction
    boundary and summary digest.
  - **Limits:** summarizer input is split into bounded chunks with hard chunk
    and depth limits; summaries are at most 8 KiB; a failure, empty result, or
    no reduction fails closed. The configured local token is redacted from
    summarizer input and output.
  - **Not implemented:** mid-turn compaction after tool results, persisted
    auto-compaction settings, provider-native compaction, and caches.
- Version 0.25.0 adds an approval-gated model command tool. See ADR-0040.
  - **Offering:** `workspace_run_command` is advertised only when the
    workspace's live `model_tools`, `execute`, `read`, and `write`
    preferences are enabled. Every call rechecks them; the trusted run checks
    them again.
  - **Arguments:** a recorded toolchain profile, program, at most 64
    arguments, and an optional workspace-relative `cwd`. The tool has no shell
    mode and never re-parses a command line; the model may name an interpreter
    the approved profile exposes.
  - **Approval:** the first call records a pending approval and returns
    `approval_required`; it starts nothing. After `approvals approve <id>`, a
    second identical call consumes the approval and calls the trusted runner.
    The model cannot approve, select limits, or select network/host services.
  - **Limits:** 20-second deadline, 4 KiB per output stream, 1 GiB memory,
    64 processes, 20 seconds of CPU, and 256 MiB of disk growth.
  - **Records:** the session journal records the tool intent/result; the run
    journal records the run. A failed run consumes the approval; no replay
    executes a recorded call.
  - **Qualified:** a successful approved command through the real chat CLI on
    both hosts. A mock provider requests the platform shell's `echo`; the first
    turn records `approval_required`, the operator approves, and the second
    identical turn consumes the record and runs the command through the trusted
    runner. The test asserts an `exited` result with code 0, the bounded output,
    the session tool result, and the consumed approval. On Linux the CLI starts
    in a delegated cgroup; on Windows the scene grants the workspace.
- Version 0.24.0 records provider profiles and trusted per-call approvals.
  See ADR-0038 and ADR-0039.
  - **Provider profiles:** `workspace provider-profile-add/show/remove` record
    a name, provider kind, and authentication mode (`subscription`,
    `api_key`, or `none`). Subscription is limited to OpenAI and Anthropic;
    local providers use `none`. No endpoint, account, token, or credential is
    stored, and no adapter or login uses a profile. `capabilities` reports
    `provider_profiles: true` and `provider_adapters: false`.
  - **Approvals:** `approvals request/list/show/approve/deny/consume` manage
    trusted, single-use records bound to a session, workspace, operation,
    exact request digest, and settings revision. Records expire in 60 to 3600
    seconds; a settings change invalidates them; no argument text is stored.
    The CLI consume command executes nothing, and no model tool consumes an
    approval yet.
  - **Records:** `provider_profile_added`, `provider_profile_removed`,
    `approval_requested`, `approval_decided`, and `approval_consumed` in the
    control journal. A 0.24.0 journal cannot be read by 0.23.0.
- Version 0.23.0 adds a per-workspace package cache root and scoped Windows
  access. See ADR-0037.
  - **Commands:** `workspace set-package-cache <workspace-id> <dir>
    --revision <n>` and `workspace clear-package-cache <workspace-id>
    --revision <n>`. `status` lists roots under `package_cache_roots`.
  - **Rules:** the root must exist, must not overlap application storage or
    the development root, and must not overlap another workspace's root.
  - **Fetch:** `packages fetch` writes into the selected root. Without one,
    Linux keeps the application-storage fallback and Windows has none.
  - **Runs:** a selected root is exposed read-only and named by
    `OMGCODE_PACKAGE_CACHE` on both platforms. Windows requires a read-execute
    container grant on that root and traversable ancestors; without the grant
    the run fails before the program starts. `run_started` records
    `package_cache` when true.
  - **Records:** `package_cache_root_set` and `package_cache_root_cleared` in
    the control journal. A 0.23.0 control journal cannot be read by 0.22.0.
  - **Limits:** no invalidation, eviction, or freshness check; changing the
    root leaves old files and old grants for the operator to manage.
- Version 0.22.0 exposes the fetched-package cache to Linux runs read-only.
  See ADR-0036.
  - **Linux:** when `<data-dir>/package-cache/<workspace-id>` exists as a
    plain directory, the run gets it read-only and `OMGCODE_PACKAGE_CACHE`.
    The parent, journals, settings, and other workspaces stay denied; the run
    cannot write the cache.
  - **Windows:** the cache is not exposed. The AppContainer cannot read
    application storage without an ACL grant, and container grants refuse
    that storage.
  - **Records:** `run_started` records `package_cache` only when true. A 0.22
    journal that records it cannot be read by 0.21.0.
  - **Reserved:** `OMGCODE_PACKAGE_CACHE` cannot be declared in a toolchain
    profile.
  - **Limits:** no invalidation, eviction, or freshness check; configuring a
    toolchain to use the directory is operator work.
- Version 0.21.0 adds the trusted operator command `omgcode packages fetch`
  and a private allowlisted package cache. See ADR-0035.
  - **Command:** `packages fetch <workspace-id> --profile <name> --url <url>
    --name <cache-file> [--max-bytes <n>] [--timeout-secs <n>]`.
  - **Gating:** trusted CLI only; never a model tool. The workspace must be
    registered and enable `task_network`.
  - **Destination:** the URL must match a recorded origin's scheme, host,
    port, and path prefix. Normal use is `https`; `http` is accepted only for
    loopback tests. Credentials, queries, fragments, and redirects are
    refused. Proxy environment variables are ignored.
  - **Transport:** system TLS trust through `reqwest`'s `native-tls` feature;
    certificate validation is never disabled.
  - **Bounds:** one GET, 1 byte to 1 GiB, 1 to 600 seconds. The body is
    streamed, hashed with SHA-256, and stopped at the limit.
  - **Cache:** `<data-dir>/package-cache/<workspace-id>/<cache-file>`, private
    directories and files, exclusive name, temporary file then rename. No
    power-loss claim. The run does not yet read the cache.
  - **Audit:** `package_fetch_started` and `package_fetch_finished` in the
    control journal preserve the settings revision and omit the URL text. A
    control journal written by 0.21.0 cannot be read by 0.20.0.
- Version 0.20.0 records operator-declared package-network profiles as
  configuration only. See ADR-0034.
  - **Commands:** `workspace package-profile-add`, `package-profile-show`, and
    `package-profile-remove` use the expected settings revision. `status`
    lists recorded profiles.
  - **Contents:** a name and 1 to 8 registry origins. An origin is `https`
    with a host, optional port, and optional path prefix; `http` is accepted
    only for `localhost`, `127.0.0.1`, or `::1`. Credentials, queries,
    fragments, wildcards, and path traversal are refused.
  - **Not enforcement:** no run accepts a profile, `--network` remains
    all-or-nothing, and no destination filter exists. A profile never
    authorizes network access or a run.
  - **Records:** `package_profile_added` and `package_profile_removed` events
    in the control journal. A control journal written by 0.20.0 cannot be read
    by 0.19.0; 0.20.0 reads earlier journals.
- Version 0.19.0 bounds each trusted run's net disk growth. See ADR-0033.
  - **Flag:** `--max-disk-mib` (16 to 1048576, default 8192) is required for
    every trusted run. A run without a disk limit is refused before anything
    is recorded.
  - **Enforcement:** the supervisor measures allocated bytes and file lengths
    under the confinement's writable roots before the program starts and once
    a second on a separate thread. Each total has its own budget; passing
    either ends the whole tree and records `limit_exceeded` with `disk`. A
    final measurement runs after the tree is empty. The limit is sampled; it
    is not a filesystem quota.
  - **Fail closed:** a baseline that cannot be measured records `not_started`.
    An unreadable root, or more than 4,000,000 entries, while the run lives
    ends it as `supervision_failed`. Links and reparse points are not
    followed. Other writers to the roots count as the run's growth.
  - **Records:** `run_started` records `max_disk_bytes`, and the `usage` field
    of `run_finished` records `peak_disk_bytes`. A run journal written by
    0.19.0 cannot be read by 0.18.0; 0.19.0 reads 0.18.0 journals.
  - **Not counted:** directory entries, inode or MFT use, and filesystem
    metadata. A hard-linked file is counted once per name. Tested on Windows
    11 build 26300 and WSL 6.6 only.
- Version 0.18.0 adds outbound network access for trusted runs. See ADR-0032.
  - **Gating:** `omgcode run ... --network` needs the workspace
    `task_network` preference. Without both, a run has no IP networking, as
    before. Turning the preference off stops networked runs, recorded as
    `revoked`.
  - **Linux:** the socket filter allows `AF_INET` and `AF_INET6` sockets.
    Every destination is reachable, including loopback and the local
    network. On Landlock ABI 4 and later, an explicit TCP bind stays denied,
    but `listen` on an unbound socket can still accept connections. The run
    can read a fixed list of resolver files and public certificate stores,
    never the private-key directories under `/etc/ssl` and `/etc/pki`.
  - **Windows:** the AppContainer gets the `internetClient` capability only.
    Loopback and private networks stay blocked.
  - **Records:** `run_started` records `network` with the support paths.
    Records written by 0.17.0 still replay.
- Version 0.17.0 limits every trusted run as a whole tree. See ADR-0031.
  - **Limits:** `--max-memory-mib` (default 8192), `--max-processes`
    (default 1024), and `--max-cpu-secs` (default 7200). Values out of range
    are refused before anything is recorded.
  - **Windows:** the run's job object gets a job memory limit and an active
    process limit; CPU time comes from the job's accounting.
  - **Linux:** OMGCode must run in a delegated cgroup v2, for example under
    `systemd-run --user --scope -p Delegate=yes`. Each run gets its own child
    cgroup with `memory.max`, no swap, group OOM kill, and `pids.max`. A run
    outside a delegated cgroup is refused before it is recorded.
  - **Result:** reaching a limit ends the whole tree and records
    `limit_exceeded` with the limit. `run_started` records the limits;
    `run_finished` records CPU time and, where available, peak memory.
    Records written by 0.16.0 still replay.
- Version 0.16.0 adds the trusted CLI command `omgcode run <workspace-id>
  --profile <name> -- <program> [arguments]`. It runs one program in a
  workspace whose `execute` preference is enabled.
  - **Confinement:** always through `run_confined`. Linux uses Landlock and the
    socket filter, with a private per-run scratch directory as `HOME` and
    `TMPDIR`. Windows uses the workspace AppContainer and needs an active
    read-write grant on the workspace.
  - **Program and environment:** the program is found through the profile's
    `PATH` entries, in the workspace, or inside a profile root. The run
    receives only the profile's `PATH`, runner-owned home and temporary
    variables, and the profile's variables.
  - **Options:** `--cwd`, `--timeout-secs` (default 600), and
    `--max-output-bytes` (default 1 MiB). Ctrl+C or `SIGTERM` cancels the
    whole tree.
  - **Preferences:** a run needs `execute`, `read`, and `write`.
  - **Revocation:** while a program runs, a watcher rereads the settings after
    each change. When they no longer allow the run, it stops the whole tree
    and records `revoked`. `workspace permissions`, `profile-remove`,
    `container-revoke`, and `set-root` wait up to 60 seconds for the runs they
    affect to stop, and fail if one does not.
  - **Output:** printed, never stored.
- New trusted commands `workspace profile-add`, `profile-show`, and
  `profile-remove` manage operator-declared toolchain profiles.
  - **Contents:** a name, read-only roots, `PATH` entries inside them, and
    extra variables.
  - **Recording:** each change needs the expected revision and is recorded in
    the control journal by directory identity.
  - **Refused:** roots that overlap the development root or application
    storage; reserved variable names.
  - **Stale profiles:** a moved or replaced directory makes the profile stale,
    and runs refuse it. Remove it and add it again.
- A separate run journal, `runs-v1.jsonl`, records each run's intent before it
  starts and its outcome afterwards.
  - **Recorded:** the profile and its revision, the program, an argument count
    and SHA-256 digest, the working directory, the socket mode, the result,
    the confinement, and byte counts. Argument text and output are not
    recorded.
  - **Pending runs:** a run with a missing outcome or unconfirmed cleanup
    stays pending until `runs acknowledge`. A run whose supervising process is
    still live cannot be acknowledged. `runs audit` lists records, and
    `runs archive` moves a journal with no pending runs.
- A `host_services` workspace preference, off by default, lets a Linux run
  select host Unix-socket access when the run also passes `--host-services`.
  Windows refuses it. Settings logs that record a profile or enable
  `host_services` cannot be read by 0.15.0.
- `capabilities` reports `process_execution: "trusted_cli_only"`,
  `toolchain_profiles`, and the sandbox backend. Settings diagnostics still
  report `execution_allowed: false`, and no model tool starts a process. See
  ADR-0030 and `docs/execution.md`.
- Toolchain acceptance tests, ignored by default, run real Rust, Python, Node,
  C/C++, Go, and Java workflows through `omgcode run`. Each covers builds,
  tests, formatting where available, subprocesses, denied host data, writes
  outside the workspace, loopback connections, and missing dependencies. All
  but Java passed on Windows 11 build 26300 and WSL 6.6; Java has not run
  because no JDK was installed.
  - **Node on Windows** needs `NODE_OPTIONS=--preserve-symlinks
    --preserve-symlinks-main` in its profile. Child processes with piped stdio
    hang in the container, so `node --test` needs `--test-isolation=none`.
  - **Ubuntu's Node** needs `/etc/ssl` as a profile root.
- Version 0.15.0 adds Windows AppContainer confinement to
  `process::run_confined`, for tests only. Each workspace has one container,
  `OMGCode.Workspace.<id>`, with no capabilities, so it has no network access,
  including loopback. It reaches only directories granted to it and paths that
  every application package can read, such as the Windows directory. Before
  anything starts, Windows checks that the container profile exists, that
  `LOCALAPPDATA` is in the environment, that each listed path and the program
  are granted at their level, and refuses `HostServices` with `Unsupported`.
  New trusted CLI commands, `workspace container-grant` and
  `workspace container-revoke`, give and remove persistent ACL grants:
  read-write only on the workspace directory, read-execute on the workspace,
  inside it, or outside the development root. The control journal records each
  intent before the ACL change and each outcome after it, keeps unconfirmed
  grants visible and revocable, and keeps room to revoke every outstanding
  grant when it is otherwise full. The first grant creates the container
  profile and revoking the last one deletes it. `workspace status` lists
  outstanding grants and `capabilities` reports `workspace_container_grants`.
  Settings logs that record a grant cannot be read by 0.14.0. A grant also
  reaches hard-linked files under their other names. Nothing runs in the
  container from the CLI yet. See ADR-0029 and `docs/execution.md`.
- Version 0.14.0 adds `process::run_confined` to the platform crate, for tests
  only. On Linux it applies a Landlock filesystem allowlist of read-only and
  read-write paths and a seccomp filter that refuses IP and other non-Unix
  sockets and `io_uring`. Landlock-handled filesystem operations are denied
  outside the listed paths; metadata changes such as `chmod` and `chown`, and
  device `ioctl` before ABI 5, are not restricted. Descendants inherit the
  rules. It needs Landlock ABI 3 or later and starts nothing
  otherwise, or when a path is missing, is a symbolic link, or has an
  unsupported type. A per-run `UnixSocketAccess` mode defaults to `PairsOnly`,
  which allows only stream and sequenced-packet `socketpair`; `HostServices`
  also allows connecting to host Unix sockets such as the Docker daemon and is
  for explicit operator use. The outcome records the Landlock ABI and the mode.
  Windows returns `Unsupported` until AppContainer confinement exists. No CLI
  command or model tool calls it. See ADR-0028 and `docs/execution.md`.
- Version 0.13.0 adds a process-tree runner core to the platform crate, for
  tests only. It starts one absolute-path program with an exact environment,
  null input, and bounded output. It ends the whole tree on exit, deadline, or
  cancellation and reports success only after observing the tree empty.
  Windows assigns a Job Object at creation and inherits only the standard
  handles. Linux uses a process group, a seccomp filter that denies `setsid` and
  `setpgid`, a parent-death signal, and close-on-exec descriptors. It applies no
  filesystem or network confinement, and no CLI command or model tool can call
  it. The accepted confinement is Landlock and seccomp on Linux and
  AppContainer on Windows; see ADR-0027 and `docs/execution.md`.
- Version 0.12.0 lets chat offer the local LM Studio model two tools,
  `workspace_read_file` and `workspace_list_directory`, for a workspace whose
  new `model_tools` preference is enabled. The preference is off by default and
  is set with `workspace permissions --model-tools true`. Settings logs that
  never enable it stay readable by 0.11.0. Each call rechecks the live
  `model_tools` and read preferences and stays inside the registered workspace;
  parent, absolute, rooted, and link paths are refused. There is no per-call
  approval prompt. A turn makes at most four model requests within 120 seconds.
  Tool results are source-labelled user messages, and the configured server
  token is removed from them before they are recorded or sent. `workspace
  status` reports `model_tools`, and `capabilities` reports
  `model_read_list_tools` and a new `tool_policy` value. Live LM Studio
  tool-call compatibility is not qualified. One opt-in Windows spot-check with
  LM Studio 0.4.28 and `google/gemma-4-e4b` passed; see ADR-0026. Saved tool
  results are sent again only while the live `model_tools` and `read`
  preferences allow it; otherwise, and in every text-only turn, each is replaced
  by a withheld notice and counted in `withheld_tool_results`. A tool call that
  contains the server token is refused before it is recorded. Tool-enabled
  output reports the final `finish_reason`, and platforms other than Linux and
  Windows stay text only with `platform_unsupported`.
- Version 0.11.0 adds trusted `file restore` and
  `file delete-checkpoint --permanent` on Linux ext4 and Windows NTFS. Restore
  writes a retained checkpoint's original bytes back through the normal apply
  path. It requires the current file's digest and size and a stopped-writers
  acknowledgement, and it records the replaced bytes in a new checkpoint.
  Deletion removes one resolved checkpoint's fixed files without recursion. It
  keeps the operation's history and frees its retained slot. An interrupted
  deletion blocks other file work until the same request finishes it. Version
  0.10.0 refuses a ledger that contains deletion records. `capabilities` reports
  `checkpoint_restore` and `checkpoint_deletion`. Neither command is power-loss
  qualified; see ADR-0025.
- Version 0.10.0 enables checkpoint storage and trusted `file apply` on Windows
  NTFS. Apply preserves the owner, group, DACL, and content-indexing opt-out, and
  refuses metadata it cannot reproduce. The stage stays owner-only until the
  commit attempt, and a failure before the rename tries to restore that DACL.
  The opt-out changes only while the stage is private, so a crash between the
  two metadata writes leaves a stage that recovery accepts.
  A crash or failed restore in that window can leave a retained stage with the
  source DACL, which may expose unpublished bytes to principals it admits.
  Windows makes no power-loss claim and is not qualified for release; see
  ADR-0024.
- Add a Windows NTFS private-store backend with exact protected per-user DACLs,
  handle-relative access, and a failing directory flush. Microsoft documents no
  durability contract for the flush; see ADR-0023.

### Changed

- The Testing build's publish job now uploads the archives to a draft
  prerelease under a run-specific `testing-build-staging-` tag name, checks
  each asset's name and size, and only then deletes the previous `latest`
  release and publishes the draft as `latest`. The `latest` downloads used to
  fail for the whole upload; now they fail only during that final swap. If the
  publish call fails after the old release is deleted, the exit trap removes
  the draft and no `latest` release exists until a re-run of the publish job
  or a later successful run publishes one. An exit trap deletes an unpublished
  draft, and each run first removes drafts that a stopped run left behind. See ADR-0058, which amends ADR-0052. The new flow
  was tested locally against a stub `gh` (normal swap, first publish, orphan
  tag, refused rollback, failed upload, asset mismatch, failed publish call,
  failed draft listing); it has not run on GitHub. The repository-checks guide
  and coding rules no longer say that the workflows have not run: Testing build
  run 44405313895 at `3208b03` passed on Ubuntu and Windows and published the
  first `latest` release.

- The implementation plan's baseline now records PRs #33, #34, #36, and #37
  as merged. It had still listed the desktop interface and Phases D2 to D6 as
  unmerged branches with no pull request, and it did not mention the Testing
  build workflow. The plan now notes that the workflow's first runs were still
  queued on 2026-11-17 and that no `latest` release existed yet. The older
  unreleased entries for versions 0.29.0 to 0.34.0 no longer call that work
  unmerged. The plan, the contributor guide, and the platform support table
  no longer say that every push or merge to `main` is tested and published:
  while a Testing build run is active, GitHub keeps only the newest waiting
  run, so an intermediate push can be superseded. Documentation only.
- Package-network destination enforcement is defined as a contract only in
  ADR-0034. No run accepts a package-network profile, and `--network` remains
  all-or-nothing. An advisory proxy or proxy environment variables are
  explicitly rejected because a confined tree can bypass them. This is a
  documentation change; no application version is bumped.
- The SonarQube Cloud project key is now `OMG-Software_OMGCode`, matching the
  key a Sonar administrator set on the server. `sonar-project.properties` and
  the repository-checks guide use the new key.
- `workspace` settings commands wait up to 10 seconds for another command's
  control lock instead of failing at once. Run watchers hold that lock briefly
  while they reread the settings.
- `cancel_on_interrupt` returns an `InterruptWatch` that stops and joins its
  watcher thread, instead of leaving a detached thread for the life of the
  process.
- Rename the project and GitHub repository to OMGCode. Version 0.7.0 uses
  `omgcode-*` Rust crates, the `omgcode` command, `OMGCODE_LM_TOKEN`, the OMGCode
  application-data identity, and `omgcode-` session filenames. Prompt version
  0.1.4 carries the new identity. Old names have no runtime aliases. Existing
  private data stays in place; explicit transition instructions are in the
  development guide. Keep the existing Sonar project key to retain its history.

### Fixed

- Approving a request in the desktop approvals window now completes the call.
  Before, the call ended when it recorded the approval, and only an identical
  call in a later turn could use it, so approving appeared to do nothing
  (ADR-0063).
- The approvals window can review a request while its turn waits for the
  decision. The waiting turn shares the exact call it waits on, and core
  still checks it against the approval digest. Before, any running turn made
  the review `busy`.
- The chat and dispatch paths wait up to 2 seconds for another holder of the
  settings store instead of failing. A turn polling for its approval, another
  turn, or the approvals window could make a call fail with `control journal
  is already open`.

- A run whose access a settings change withdrew kept running if another
  change restored that access before the run's watcher read the settings (it
  polls every 50 ms). This applied to `execute`, `read`, `write`,
  `host_services`, `task_network`, the package cache root, and the
  development root, from the CLI and, in 0.41.0, from the desktop.
  The command that withdrew the access could then report success. A run's
  watcher now checks the state after every settings event recorded since it
  last read them, not only the latest, so the change's own event stops the
  run even after access is restored. Settings commands list the runs they
  withdraw while they still hold the settings lock, through the core
  function `run::withdrawn_runs`, and wait for them after releasing it
  (ADR-0061). Nothing new is written to the settings journal. If the run
  journal cannot be read, the change stays recorded, the watchers still stop
  the runs, and the command fails after waiting for what it can find.
- Every Testing build run on `main` failed in the Ubuntu Rust job:
  `an_abandoned_run_is_pending_until_acknowledged` panicked parsing its start
  marker. `ubuntu-latest` is now Ubuntu 26.04 with systemd 259, and since
  systemd 258 `systemd-run --scope` expands `$` in the command's arguments by
  default. The test's `sh -c '... echo $$ > started.txt ...'` reached the
  shell as `echo $`, so the marker held `$`. Ubuntu 24.04 (systemd 255), used
  by the pull-request workflow and the WSL checks, does not expand scope
  arguments, so it passed there. Forcing `--expand-environment=yes` on
  systemd 255 reproduced the failure with marker `"$\n"`.
  - The CLI test helper and the platform tree-limit re-run now pass
    `--expand-environment=no`, so every argument reaches the CLI literally.
  - New Linux test `dollar_signs_reach_the_program_verbatim` runs
    `printf` with `$$`, `$HOME`, `${HOME}`, and `$` and checks the run's
    stdout. It failed with forced expansion and passes with the fix.
  - The start-marker parse failure now prints the marker text.
  - The operator command lines in the [execution](docs/execution.md#linux-delegated-cgroup)
    and [development](docs/development.md) guides, and the runner's
    "not delegated" error, now include `--expand-environment=no`. Without it,
    on systemd 258 and later, a run starts and journals a different command
    line than the operator typed. The switch needs systemd 254 or later.
- The six cancellation tests in `crates/omgcode-app/tests/chat_turn.rs` now
  time the interval from the moment the token is cancelled until the turn or
  compaction returns, as the desktop cancellation tests already did. They
  timed the whole turn, which also covers reading settings and the synced
  journal appends made before the request. On a slow Windows runner,
  `a_streamed_text_turn_cancelled_mid_stream_is_recorded_as_cancelled`
  failed with "cancellation took 5.9s". In the same job, two `omgcode-app`
  unit tests that only open a service on a temporary directory took 4 to 5
  seconds each, against milliseconds on other runs. Local timing probes put
  the cancel-to-return step under 1 ms, also under full CPU load and under
  disk-flush contention. A 6-second delay before the response head
  reproduced the failure with the old timing and passes with the new one. A
  slowed-down cancellation (a 6-second poll) still fails the new check. The
  5-second bound and the adapter are unchanged.
- Findings from the first Sonar analysis of the desktop frontend:
  - Both workflows now install the frontend's dependencies with
    `npm ci --ignore-scripts`. `ui/.npmrc` already set this; the flag makes
    it hold even if that file changes.
  - Four lines of frontend source and tests held raw bidirectional control
    characters, inside the pattern and the test strings that deal with those
    characters. They are now written as `\u` escapes, which denote the same
    characters, and a frontend test fails if a raw one is added.
  - `sonar-project.properties` declares test code as test code. Every
    duplicated line Sonar reported, and about half the lines it counted as
    code to cover, were in test files analysed as production code.
  - Sonar's condition on coverage of new code failed because no coverage
    report existed for the frontend's TypeScript sources. `npm run coverage`
    now writes one with `@vitest/coverage-v8` 5.1.0, a new development
    dependency pinned to the Vitest version. The Sonar workflow runs it in a
    separate job that never references the Sonar credential and passes only
    the report to the analysis job. Nothing is excluded from the measure. It
    stood at 85.7% of lines and 76.0% of branches on 2026-11-17, about 82%
    by Sonar's combined measure against a required 80%. Rust is still not
    measured for coverage.
- The CLI test `concurrent_runs_complete_and_are_recorded` no longer depends
  on host speed. On Windows each run spun a fixed loop of 30,000 `cd .`
  iterations before writing its file, and the test allowed 60 seconds for
  both. On a host held near 100% CPU by an unrelated build, one such loop took
  22 to 24 seconds in a plain shell, and the test failed three times in a row,
  on this change and on the commit before it. Each run now writes its own file
  and waits until it sees the other run's file. Exit code 0 from both proves
  the runs were alive at the same time, which the old scripts did not: two
  runs made one after the other would also have passed. A run that never sees
  the other's file exits non-zero. The Linux scripts use the same rendezvous
  in place of `sleep 1`. The assertions are unchanged, and no limit was
  raised. No production code changed.
- PR #32 review follow-up:
  - Compaction splits summarizer input at the 128-message prompt-assembly
    limit as well as the byte limit, in history chunks and combination
    rounds. 130 short older messages used to form one chunk that prompt
    assembly refused.
  - Summarizer chunks are sized by each message's JSON-escaped length, so
    content with quotes, backslashes, or control characters no longer makes
    a chunk exceed the serialized request bound and fail compaction.
  - An approved `workspace_edit_file` call is refused with `output_too_large`
    before its approval is consumed when the widest success report cannot
    fit the result limit, so an apply never runs without a reportable result.
  - The chat preflight estimate replays saved tool results only under live
    `model_tools` and `read`, matching the request the turn will send, so a
    withheld result no longer triggers a needless compaction refusal. The
    authority is read again after auto-compaction, so a `read` revoked during
    the summarizer request is reflected in the post-compaction estimate.
  - A Secret Service `CreateItem` reply that carries both an item and a prompt
    is refused with `credential_prompt_required` like a prompt alone; the
    prompt is never run and the placeholder is deleted.
  - Windows credential tests inject a directory-sync failure after the file
    is written, with a successful and with a failed cleanup.
  - `provider-credential-set` reads the secret before it opens the control
    store, so the store's lock is not held while standard input is awaited.
  - A failed credential store that may have left an item, such as a Windows
    directory sync failure after a complete write, deletes it. The Windows
    store now removes its file on that failure too. If cleanup fails, the
    command reports `credential_orphaned` with the identifier.
  - A binding append refused before any write still deletes the new item. A
    binding whose journal write or sync failed may be recorded, so the new
    item is now kept and reported as `credential_binding_uncertain` with its
    identifier and any replaced identifier. A recorded binding no longer
    names an item that OMGCode deleted.
  - Linux no longer lets `secret-service` run a prompt returned by
    `CreateItem` or `Item.Delete`, which waited without a bound. Those calls
    go through zbus directly; a returned prompt is dismissed, never run, and
    reported as `credential_prompt_required`. Mock-service tests prove that
    `Prompt` is never called.
  - Credential tests keep their temporary directory until the stores close,
    and the history-limit CLI tests seed journals inside the spawn gate. The
    credential command example pipes the key on standard input.

- PR #30 review follow-up:
  - Expired, undecided approvals no longer occupy the 64 pending slots during
    requests or replay. Only records unexpired at the request's event time
    count.
  - A legacy toolchain profile that declares `OMGCODE_PACKAGE_CACHE` still
    replays. New declarations are refused; the runner skips a legacy value so
    its own cache path wins.
  - Windows package fetch now requires a selected cache root, matching the
    runner's lack of an application-storage fallback.
  - Package fetch checks its overall deadline before each body read, and the
    send and every chunk read are bounded by the remaining time. A body that
    completes after the deadline is rejected.
  - A stale foreign cache-grant record refuses a cache-root selection, and a
    stale owner grant is revoked fail-closed instead of being treated as
    unrelated.
  - A `model_tools` true-to-false change records a durable per-workspace
    count. A model-origin run stops even if the preference is re-enabled
    before its watcher reads the setting.
  - Disk sampling preserves a real measurement error that races with
    shutdown; only its own cancellation is ignored.
  - Package cache publication uses an atomic no-replace hard link. Two
    concurrent fetches cannot overwrite each other, and a synchronized
    collision test covers the winner.
  - A run records its configured package cache root and whether it came from a
    model tool. Clearing or replacing the root, or disabling `model_tools`,
    withdraws the live run. The cache-root CLI commands wait for affected runs.
  - Changing or clearing a cache root revokes read-execute container grants
    that covered it, and selecting a root another workspace can already read is
    refused.
  - The model command summary finds a UTF-8 boundary before truncation; a long
    multibyte program name no longer panics.
  - Disk sampling observes cancellation during traversal, and directory
    enumeration checks the entry budget before queuing each path.
  - Documents that `workspace_run_command` has no shell mode but may name an
    interpreter under the exact-request approval. Corrects stale plan, guide,
    and AGENTS descriptions of approval records and model tools.
  - Strengthens the ungranted-cache refusal test to prove the program did not
    start, and the cache-root replay test to compare the exact workspace and
    directory identity.
- Tree limits, after the PR #27 review:
  - **Range checks before recording:** the core checks every run limit before
    it records a run, so a direct caller with an out-of-range tree limit gets
    `InvalidLimits` and nothing is recorded.
  - **Nested Windows jobs:** a job nested in the run's job, such as a tool's
    own stricter job, can send its limit messages to the run's port. The
    runner now counts a message only when the run's own job confirms it. Each
    poll takes at most 256 messages. Once the program has exited, the runner
    takes up to 64 batches before it stops the tree, so a limit queued behind
    other messages still decides the result. If messages remain after that,
    the run is recorded as `supervision_failed`, not as a normal exit. A
    nested job's memory message
    can still end a run already within a sixteenth of its own memory limit,
    because Windows does not identify the sending job.
  - **Linux termination:** a failed `cgroup.kill` no longer skips the process
    group kill; both are tried and the first failure is reported.
  - **Cleanup:** the run's cgroup or job limit state is released even when its
    usage cannot be read.
  - **Grant revocation:** an unreadable run journal no longer blocks
    `container-revoke`. The grant is revoked, then the command fails and says
    so.
- Settings changes now confirm that withdrawn runs stopped, as the PR #26
  review asked:
  - **Unconfirmed cleanup:** a pending run whose cleanup was unconfirmed may
    still have processes. A settings change that withdraws it now fails and
    lists it, instead of reporting success.
  - **Acknowledged runs:** a run counts as stopped only when an outcome other
    than `cleanup_unconfirmed` is recorded. A run acknowledged without an
    outcome while the command waited no longer counts.
  - **Windows grants:** revoking any container grant of a workspace now stops
    that workspace's runs, not only revoking its read-write grant. The run's
    watcher compares a per-workspace revocation count, so it cannot miss a
    revocation between two polls. `container-revoke` waits for each run of the
    workspace that started before the revocation.
- Run workflow tests now allow settings commands their full 60-second wait,
  keep grants whose revocation failed so the fallback can retry them, and on
  Linux end the process group of the abandoned run before the test finishes.
- The Windows runner test for escaping descendants now allows up to five
  seconds for a killed grandchild's process object to become signaled. Windows
  can report the job empty before that object is signaled; the instant check
  failed intermittently on loaded CI runners, including `main` at `6b1ebe4`. A
  grandchild that survives still fails the test.
- Stop parallel CLI integration tests from failing with `Busy` on Linux. A child
  spawned while a test held a store open could inherit that store's `flock` until
  `exec`, so the lock outlived the test's close. A test-only gate now keeps child
  spawns and in-process store sections apart. Production locking is unchanged.

- Use a typed checkpoint inspection state while preserving its JSON values.
  Clarify that checkpoint admission cannot detect complete erasure of both
  checkpoint paths. Document persistence helper contracts and the acceptance
  scenarios for checkpoint storage and recovery.

- Harden the core turn/tool runtime: reserve assembled-prompt capacity and
  enforce the selected tool-message limit before recording results, retain
  interim assistant text in follow-up history, preserve original policy
  binding errors, and cover failed-turn call-identifier reuse in replay.

- Keep operational file checks out of the settings journal so file traffic and
  audit-cap refusals cannot exhaust capacity needed for permission changes.
- Add explicit, no-replace operation-journal exports and read-only archive
  inspection; preserve raw bytes and refuse unresolved logs.
- Reject unusable workspace scopes during registration/binding, classify invalid
  target paths as request errors, and report unchecked broker availability honestly.
- Continue Linux listings when entries disappear and distinguish definite mkdir
  permission refusals from uncertain mutations. Add synchronized pinned-read,
  bounded-consumption, archive-fault, CLI recovery, and capacity regressions.
- Clarify recovery prerequisites, export/privacy limits, and credentials in names.

- Reject stale saved workspace paths before reusing registrations, and reject
  moved application storage before interpreting overlap checks.
- Open Unix workspace selections as directories so named pipes cannot hold the
  control-store lock indefinitely; test unsupported creation-time metadata.
- Bound workspace CLI test processes, check the exact policy-audit event count,
  and document registry status and internal policy contracts.

- Reject indeterminate ancestor walks and invalid control-file links before
  accepting workspace configuration or selecting legacy session behavior.

- Reserve terminal journal capacity, recover full legacy active turns with one
  bounded terminal tail, and test write-success/sync-failure handling.
- Preflight encoded request events before starting turns, mark deterministic
  reply-size failures as failed turns, and retain locators on chat errors.
- Return lossless native journal locators and support reopening paths that are
  not Unicode; prevent renaming open Windows journals with delete sharing denied.
- Redact the configured local server token from retained/displayed chat text
  and resumed context, and apply a total deadline to each model request.
- Apply title redaction to direct session creation as well as chat, and verify
  redaction of credentials seeded in historical conversation text.
- Add review regression tests and clarify smoke-check, coverage, and CLI examples.

### Added

- Rust 0.9.0 Phase A2c: add trusted `file apply` on Linux ext4 with an exact
  SHA-256/size precondition and an explicit stop-writers acknowledgement. Preserve
  supported owner/group/mode metadata, verify a synced private stage, persist
  commit intent, then attempt one handle-relative rename. Sync the published
  file and both parents before success. Keep unresolved evidence on failure;
  never retry, restore, or delete it. Windows apply remains unavailable.
  Add native publication, fault/reopen, and CLI tests. ADR-0022 records the
  filesystem and metadata limits. Dependency versions are unchanged.

- Rust 0.8.0 Phase A2b: protected Linux checkpoint preparation through the
  authorized core file broker, exact payload/manifest validation, bounded private
  storage, durable initialization and journal appends, and failure/reopen handling.
  Add `file checkpoints` and `file acknowledge-checkpoint` for existing-only
  recovery. Unresolved or invalid state blocks new broker work without growing
  the old operation log. Preserve unused legacy stores and permission changes.
  Windows refuses checkpoint storage before mutation; apply/restore/deletion
  remain disabled. Add native, public-API, CLI, quota, and injected-failure tests.
  Enable the existing Rustix dependency's safe UID-query feature; no dependency
  versions change. ADR-0021 records the storage boundary and remaining gates.

- Rust 0.6.0 read-only replacement-record validation for library callers:
  strict initialization/ledger replay, bounded records and descriptors, native
  path validation, exact manifest references, ordered lifecycle transitions,
  unresolved-state retention, and acknowledgement without replay or success
  synthesis. Add public-API boundary tests and an executable documentation example.
  No filesystem writer, checkpoint store, CLI apply, or broker-admission change
  is enabled. ADR-0019 records the remaining implementation increments.

- Record merged PR #10 as acceptance of ADR-0018 and update the resume baseline.

- Phase A1 replacement/checkpoint/recovery proposal and ADR-0018. Define exact
  preconditions, private same-filesystem staging, bounded checkpoint retention,
  versioned audit, uncertain-outcome handling, and native backend/test gates.
  Update the plan for merged PR #9 and split contract review from Phase A2
  implementation. This documentation enables no overwrite or recovery command.
  Define first-use ledger provisioning and the limit on detecting reverted edits.

- Root implementation plan recording the verified baseline, phase order,
  acceptance criteria, verification commands, and known cautions for resuming.

- Rust 0.5.0 read-only edit preview: `file diff` compares a broker-read
  workspace file with trusted proposed UTF-8 content, returns exact digests and
  a bounded single-hunk diff, and never writes to the workspace or creates a
  checkpoint. Existing-file replacement remains disabled.

- Rust 0.4.0 session-owned turn/tool runtime for library callers and tests:
  strict read/list tool admission, a fresh workspace binding per operation,
  control-store release before model I/O, round/call/byte/deadline limits,
  cooperative cancellation, model-addressable Unicode listing names,
  source-labelled untrusted tool messages, and durable tool intents/results.
  No CLI command or real provider adapter dispatches these tools.
- JSONL session schema version 2 with `tool.requested`, `tool.completed`, tool
  messages, and exact tool schema/name manifest fields. Replay verifies that
  each tool message matches its recorded size and SHA-256. Version 1 journals
  remain readable and writable with their text-only subset. New sessions use
  version 2; mixed versions and version-1 tool events are rejected.

- User-provided pull-request-review skill source package, preserved instructions,
  provenance/digest catalog, and documentation links. Runtime skill loading and
  enablement remain planned.

- OrangeCode application namespace across Rust crates, CLI, token environment
  variable, default data directory, session filenames, repository links, and
  Sonar project configuration. Existing private data is not moved automatically.
- Compiled prompt version 0.1.3 with the renamed identity and an updated digest
  regression check; explicit prototype data-transition instructions.

- Rust 0.3.0 native workspace file broker with bounded reads/listings, exclusive
  new-file/directory creation, current binding checks, and handle-relative
  Linux/Windows enforcement. Existing entries cannot be replaced or deleted.
- Separate bounded operation intent/outcome journal, read withholding on audit
  failure, explicit uncertainty acknowledgement, and no action replay.
- Trusted file CLI commands, native traversal/link/mount and collision tests,
  audit failure/recovery coverage, and an ADR for native file-access boundaries.
  Model tool dispatch and command execution remain disabled. Windows directory
  flag compatibility is an explicit release qualification requirement.

- Rust 0.2.0 workspace settings core: explicit development root, persistent
  directory-backed workspace IDs, permission preferences, revision checks, and
  short-lived process-local session bindings. No file or command tools enabled.
- Bounded single-writer settings/audit JSONL with strict replay, synced
  acknowledgement, poisoned-writer handling, and configuration-only decisions.
- Workspace CLI commands and stable IDs in new sessions when configured, with
  legacy text-only session compatibility and Windows/Linux boundary tests.

- First Rust 0.1.0 CLI prototype, with a pinned toolchain, locked dependencies,
  and native Windows/Linux formatting, lint, and test workflow.
- Compiled base prompt inspection, lower-priority per-request user instructions,
  bounded LM Studio chat, and refusal of all model-requested tools.
- Typed JSONL session creation, request manifests, exclusive writer ownership,
  strict replay validation, archive/restore, and explicit abandoned-turn recovery.
- Native journal-handle checks, prompt/provider/journal/CLI tests, a development
  guide, and an ADR separating this prototype from future controlled execution.
- User-selected project/global memories with review, edit, delete, disable,
  scoped retrieval, provenance, and context/cache invalidation requirements.
- A memory-scope ADR and memory guidance in draft system prompt version 0.1.2.
- A compiled, read-only base prompt contract with separate lower-priority user
  customization and current-task input; draft prompt version 0.1.1.
- MCP client requirements for stdio and Streamable HTTP, scoped server/tool
  permissions, authentication, untrusted context, and supervised execution.
- Session archive/restore and versioned JSONL journals in a UTC date tree, with
  stable filenames, a rebuildable index, crash recovery, and no action replay.
- LM Studio as a separate model connection with explicit endpoint, model,
  authentication, and capability qualification.
- MCP/session acceptance requirements and supporting architecture decisions.
- Product priorities for secure operation, prompt injection defence, and efficiency.
- A visible, versioned SYSTEM prompt draft and scoped custom-instruction design.
- Configurable token-based auto-compaction, safe context budgets, provenance,
  bounded summaries, and recovery requirements.
- Scoped artifact and provider prompt caching, invalidation, clear controls,
  and usage measurements without replaying side effects.
- Skills settings for import, removal, enablement, and disablement, with validated
  packages and the existing controlled execution boundary.
- Acceptance requirements and an ADR for instruction/context trust boundaries.
- Initial project overview, provider plans, and Windows/Linux development roadmap.
- Rust coding rules adapted from Merovingian, with security and testing guidance.
- Required contributor guidance, a documentation index, and platform targets.
- An architecture decision register that records the Rust rule adaptations.
- Required ChatGPT and Claude subscription authentication profiles, with provider
  evidence, explicit billing modes, credential lifecycle, and readiness gates.
- General development-tool access through installed or managed toolchain
  profiles, including scoped runtimes, SDKs, outputs, caches, and subprocesses.
- Authentication and toolchain acceptance requirements and supporting ADRs.
- CodeRabbit automatic reviews using project guidelines, CodeQL language-aware
  analysis, and SonarQube Cloud CI configuration.
- PR-only main protection with no bypass actors and blocks on force-pushes
  and branch deletion.
- Repository-wide CodeRabbit guideline scopes, vendor-aware CodeQL selection,
  and precise analysis coverage and Sonar credential setup guidance.
