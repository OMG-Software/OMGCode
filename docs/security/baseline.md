# Security baseline

This is the security baseline that every change to OMGCode is checked
against. It has two parts:

- **DASA**: the 41 requirements of the App Defense Alliance's Desktop
  Application Security Assessment.
- **LOCAL**: this project's own controls. They cover the desktop webview, the
  client-side controls that the earlier CASA list protected and DASA does not
  name, and repository administration. They are not DASA requirements.

[ADR-0179](../adr/0179-use-dasa-and-local-controls-as-the-security-baseline.md)
records why DASA replaced CASA: OMGCode ships a desktop application and a
command-line program, and the project owns no web application, API, or
backend. The [CASA map](#casa-map) shows where each of the 48 CASA rows went.
The project's [security rules](../security-coding-rules.md) stay in force and
often ask for more.

A status is this project's own assessment of the code at the commit that last
changed this file. No assessor has reviewed OMGCode. Nothing here says that it
is DASA or CASA certified, or ready for release.

## Pinned source

| Item | Value |
| --- | --- |
| Repository | <https://github.com/appdefensealliance/ASA-WG> |
| Tag and commit | `v2.2.0`, `63be51be0977512225c0bedf69c5dd69b98eab90` |
| DASA | Version 2.2.0 of 2026-06-11: `DASA/DASA Specification.md`, `DASA/DASA Test Guide.md`; 41 requirements |
| CASA | Version 2.1.1 of 2026-06-03: `CASA/CASA Specification.md`, `CASA/CASA Test Guide.md`; 48 requirements, used only for the [CASA map](#casa-map) |
| Read in full | 2026-12-22, all four files |

Judge a requirement by the pinned Test Guide's **Verification** list, not by
the summary here. To adopt a newer version, change the pin, this file, and the
ID list in `.github/scripts/check-security-baseline.py` together.

## Scope

Shipped operating systems: Windows x86_64 and Linux x86_64. macOS is not
shipped.

| Component | Standard | What it is |
| --- | --- | --- |
| `desktop` | DASA | `omgcode-desktop`: the Tauri shell, its Rust commands, and three webview windows (`crates/omgcode-desktop`, `crates/omgcode-app`) |
| `cli` | DASA | `omgcode`: the trusted command line. It is also the local helper: the hidden `git-worker` and the Claude Code relay (`crates/omgcode-cli`) |
| `core` | DASA | The libraries both programs link: broker, runner, stores, network clients, credentials (`crates/omgcode-core`, `crates/omgcode-platform`) |
| `updater` | DASA | The update check and package download (`crates/omgcode-core/src/update_check.rs`). It never installs or opens a package |
| `release` | DASA | The archives and Linux packages, and the workflows that build them (`packaging`, `.github/workflows/testing-build.yml`). There is no Windows installer |

No component is CASA, and none is both.

- **Entry points.** Command-line arguments, standard input, Tauri commands,
  native dialogs, model replies and tool calls, fetched web pages, review
  hosts, package registries, workspace files and Git data, imported skills,
  and the ChatGPT sign-in callback on `127.0.0.1`.
- **Sensitive data.** Provider API keys, sign-in tokens, source control and
  registry credentials, session transcripts and their search index, memories,
  custom instructions, and workspace content.
- **IPC.** Tauri IPC inside the desktop process; the Claude Code relay (a
  named pipe on Windows, a Unix socket on Linux); inherited pipes to the Git
  worker and confined programs; D-Bus to the Secret Service; plain HTTP to a
  loopback model server; and the one-attempt sign-in callback listener.
- **Installers and updaters.** Linux packages, plain archives, and the
  `updater`. The operator installs every package.
- **Trust boundaries.** The webview and the Rust side; model output and the
  core; confined programs and the host; the workspace and application
  storage; other local accounts; and every remote service. Remote services
  belong to other companies, and OMGCode is only their client.

**When CASA returns.** Adding a web application, an API, a hosted service, a
listener that other machines can reach, or an OMGCode account brings CASA
back into scope for that component. A client-side check never satisfies a
server-side CASA requirement.

## Status values

| Status | Meaning |
| --- | --- |
| PASS | The evidence meets the Test Guide's criteria |
| FAIL | The evidence shows that it does not |
| UNKNOWN | Not verified. The row says what is missing |
| N/A | Does not apply. The row says why |

Evidence is a file and symbol, a test, or a command with its result. Source
code alone is not evidence of runtime, binary, deployment, or signing
behaviour. A row that covers both operating systems is only as good as the
weaker one.

### Counts

| Standard | PASS | FAIL | UNKNOWN | N/A | Total |
| --- | --- | --- | --- | --- | --- |
| DASA | 17 | 10 | 8 | 6 | 41 |
| LOCAL | 20 | 1 | 2 | 0 | 23 |

### Evidence runs

- **R-1.** The checks on
  [PR 149](https://github.com/OMG-Software/OMGCode/pull/149) passed, apart
  from CodeRabbit, which was skipped. They include `Rust (windows-2025)`, `Rust (ubuntu-24.04)`, both frontend jobs,
  CodeQL, and the dependency audit. That code is commit `6ccfe7f0`. The Rust
  jobs run the whole workspace test suite.
- **R-2.** A local release build of `6ccfe7f0` on Fedora 45 with rustc 1.100.1,
  not the pinned 1.99.1, inspected with `readelf` on 2026-12-22.
- **R-3.** Local tests on the same tree: `npm test` in
  `crates/omgcode-desktop/ui`, 1592 passed. `cargo test -p omgcode-desktop`,
  60 passed. Selected `omgcode-core` and `omgcode-platform` library tests, 320
  passed and 3 ignored.
- **R-4.** `omgcode` run as an ordinary user (uid 1000) with a new data folder
  and umask 022: the folder was created `0700` and its journal `0600`.

## DASA requirements

"Affected by" names path prefixes under the repository root and kinds of
change. It is a starting point; consider indirect effects as well.

### 1 Common baseline

| ID | Component | Summary | Status | Evidence | How to verify | Affected by |
| --- | --- | --- | --- | --- | --- | --- |
| DASA-1.1.1 | all | TLS for all network traffic | FAIL | External traffic is HTTPS only: `the_builder_sets_tls_1_2_as_the_minimum`, `plain_http_to_a_name_or_another_address_is_refused`, `an_earlier_localhost_http_origin_is_refused_before_any_request`. No registry credential goes over plain HTTP: `a_credential_on_a_plain_http_origin_is_refused_before_any_request`, `a_plain_http_origin_takes_no_credential_and_localhost_http_is_refused` (ADR-0178). The Test Guide allows plaintext on loopback only when the channel is otherwise secured. A loopback model connection is not: it can carry an API key, and nothing checks which process listens. Accepted as [E-1](#accepted-exceptions). | Review every client for `http://`; capture traffic while using each feature | `crates/omgcode-core/src/provider`, `web_fetch`, `packages`, `review_host`, `update_check`; any new endpoint |
| DASA-1.1.2 | all | Certificates are validated | PASS | Each client refuses an untrusted certificate, `the_chat_client_refuses_an_untrusted_certificate`, `the_list_client_refuses_an_untrusted_certificate`, `the_sign_in_client_refuses_an_untrusted_certificate`, `the_device_flow_client_refuses_an_untrusted_certificate`, `the_fetch_client_refuses_an_untrusted_certificate`, `the_update_client_refuses_an_untrusted_certificate`, `the_package_client_refuses_an_untrusted_certificate`, `every_review_host_client_refuses_an_untrusted_certificate`, `a_builder_client_refuses_a_self_signed_certificate`. `a_client_that_trusts_the_fixture_gets_its_reply` shows that trust alone causes the refusals. `clippy.toml` denies the methods that turn validation off (R-1). No test uses an expired certificate. | Run those tests and Clippy; route a build through a proxy with a bad certificate | `crates/omgcode-core/src/http_client.rs`, `clippy.toml`; any TLS or HTTP dependency |
| DASA-1.1.3 | all | Strong TLS versions and ciphers | UNKNOWN | TLS 1.2 is the floor, checked in each client's ClientHello by the DASA-1.1.2 tests (R-1). **Missing:** the cipher suites each client offers. They come from Schannel or the system OpenSSL, and nobody has captured them. | Capture a ClientHello on each OS; look for NULL, RC4, DES, 3DES, and export suites and for AES-GCM or ChaCha20-Poly1305 | `crates/omgcode-core/src/http_client.rs`; TLS dependencies |
| DASA-1.2.1 | all | No plaintext secrets in configuration or logs | PASS | `configured_credential_is_redacted_from_reply_journal_and_resumed_context`, `every_split_never_emits_the_token_and_matches_whole_text_redaction`, `secrets_are_bounded_non_empty_and_redacted` (R-1). A memory with a known credential format is refused: `invalid_text_and_credentials_are_refused`. Journals record digests and opaque identifiers ([session storage](../session-storage.md)). Text the operator types into a chat is DASA-1.2.2. | Run those tests; sign in, use a key, then search the data folder for it | `crates/omgcode-core/src/session.rs`, `action_journal`, `run_journal`, `control`; `crates/omgcode-app/src/secrets.rs`; any new log or store |
| DASA-1.2.2 | all | Sensitive local data uses platform secure storage | FAIL | Credentials pass: DPAPI or the Secret Service, no plaintext fallback (`stored_files_hold_no_plaintext_and_opening_creates_nothing`, `secret_service_store_meets_the_native_contract`). Transcripts, the SQLite search index, and memories do not: they hold user and workspace content unencrypted, protected by file permissions only ([session storage](../session-storage.md)). | Trace writes during a sign-in and a chat; open the journals and the index | `crates/omgcode-platform/src/credentials`; `crates/omgcode-core/src/session.rs`, `session_index`, `memory`; any new store |
| DASA-1.2.3 | all | Secrets do not linger in memory | UNKNOWN | Rust holds secrets in `Zeroizing` buffers (`crates/omgcode-platform/src/credentials.rs`, `crates/omgcode-app/src/credential_source.rs`). **Missing:** a memory dump after a sign-in and after typing a key. The webview's own copy of a typed key is not under Rust's control. | Dump each process after use and search for the secret | `crates/omgcode-platform/src/credentials`, `crates/omgcode-app/src/desktop/wire.rs`, `crates/omgcode-desktop/ui/src/settings` |
| DASA-1.2.4 | all | No hardcoded secrets | PASS | `gitleaks git` over the full history: 9 hits, all reviewed test values or a deleted test-only key, listed in `.gitleaksignore`. The extracted strings of both R-2 programs: 1 false hit each, from adjacent constants of the memory secret check. The `Secret scan` job repeats the first; the second is a manual check. | `gitleaks git`; `strings -n 8 PROGRAM`, piped to `gitleaks stdin` | Every change; `.gitleaksignore` |
| DASA-1.3.1 | desktop, cli | No administrator or root rights needed | UNKNOWN | Linux ran as an ordinary user (R-4), and nothing calls `sudo` or `pkexec`. The Windows manifest asks for no elevation. **Missing:** a run of the core workflows on Windows as a standard user; CI runs as an administrator. | Use both programs from a standard Windows account | `crates/omgcode-desktop/build.rs`, `packaging/linux`, `crates/omgcode-platform/src/container` |
| DASA-1.3.2 | all | Tokens and credentials are stored securely | PASS | Storage as DASA-1.2.2, credentials only. OMGCode stores no user password. Tokens expire and are refreshed under a lock: `a_fresh_token_is_used_and_an_expiring_one_is_refreshed_once_under_the_lock`, `a_token_near_expiry_is_refreshed_once_and_the_new_one_is_read` (R-1). Provider API keys expire only as the provider decides. | Run those tests; search the data folder after a sign-in | `crates/omgcode-core/src/provider/chatgpt`, `crates/omgcode-core/src/provider/github_device`, `source_control`; `crates/omgcode-platform/src/credentials` |
| DASA-1.3.3 | all | Local and offline authentication is safe | N/A | OMGCode authenticates nobody locally; the operating system signs the operator in. Applies if OMGCode adds a password, PIN, or unlock screen. | Confirm that no local login exists | Any login, lock screen, or account feature |
| DASA-1.4.1 | all | Untrusted input cannot cross a security boundary | PASS | Inputs and controls are listed in the [security rules](../security-coding-rules.md). Tests: `every_handler_authorizes_its_own_command_before_touching_the_service`, `model_paths_never_read_outside_the_session_workspace`, `a_run_outside_a_delegated_cgroup_is_refused_before_recording` (R-1). Nothing is fuzzed. | Review each input in [Scope](#scope); run the suites with hostile input | Every new input, parser, tool, or command |
| DASA-1.4.2 | all | No OS command injection | PASS | Programs start with structured arguments: `a_run_is_confined_and_recorded_without_its_arguments`, `a_path_with_shell_syntax_stays_one_literal_argument`, `an_entry_that_would_put_the_path_into_shell_code_is_not_offered`. Approval text cannot hide a command: `hostile_command_text_is_escaped_and_cannot_add_lines` (R-1). | Run those tests; try shell syntax in names and paths | `crates/omgcode-core/src/run`, `source_control`; `crates/omgcode-platform/src/process`, `open_with` |
| DASA-1.4.3 | all | No path traversal | PASS | `traversal_absolute_and_hard_link_paths_cannot_read_outside_data`, `a_package_name_that_would_leave_the_release_folder_is_not_fetched` (R-1). | Run those tests; try `../`, absolute paths, and links | `crates/omgcode-platform/src/broker`; `crates/omgcode-core/src/files`, `packages`, `skills` |
| DASA-1.4.4 | all | Untrusted files are parsed safely | PASS | Formats: JSON and JSONL into fixed types, YAML front matter as events, HTML to text, event streams, Git objects through `gix`, and XDG desktop entries. OMGCode parses no XML; `quick-xml` is in the tree only through Tauri's `plist`. `xhtml_is_converted_like_html`, `an_oversized_release_is_refused` (R-1). | Run the parser tests; add malformed and oversized cases for a new format | Any new format or parser dependency |
| DASA-1.5.1 | all | No components with known exploitable vulnerabilities | PASS | The dependency audit passed on `main` at `64e797c3`, in Testing build run 51033355930 on 2026-12-22, with three reviewed exceptions, none exploitable. Version 0.110.1 updated the dependencies and removed all three from `osv-scanner.toml`; on 2026-12-23 a query of the OSV API with every package in both lockfiles returned no advisory, and the audit has not yet run on `main` with them. The audit does not see bundled C code: SQLite is 3.55.0, and no fix version on SQLite's own CVE list on 2026-12-23 is newer than 3.54.0. There is no SBOM, which an AL1 submission needs. | Read the latest audit run on `main`, because a pull request passes with an advisory that `main` already has (ADR-0182); compare the bundled SQLite version with SQLite's CVE list | `Cargo.toml`, `Cargo.lock`, `osv-scanner.toml`, `crates/omgcode-desktop/ui/package-lock.json`, `.github/workflows/dependency-audit.yml`, `.github/scripts/check-new-advisories.py` |
| DASA-1.5.2 | desktop, cli | Safe library loading | UNKNOWN | Linux: no `RPATH` or `RUNPATH` (R-2). Windows: both programs, and each terminal start, limit a load by name to the system folder with `SetDefaultDllDirectories` (`restrict_to_system_folder` in `crates/omgcode-platform/src/library_search.rs`, ADR-0180). `a_planted_conpty_library_is_not_loaded` plants a library beside the program, in the current folder, and on `PATH`. **Missing:** a check of the libraries that the Windows programs import themselves, which load before that limit and may come from the program's folder. | Run that test on Windows; put a dummy copy of each library that `dumpbin /imports` names beside the program, and watch with Process Monitor; `readelf -d` on Linux | `Cargo.toml`, `crates/omgcode-platform/src/library_search.rs`, `crates/omgcode-app/src/desktop/terminal.rs`; any native dependency |
| DASA-1.6.1 | updater | Updates travel over TLS | PASS | `the_production_source_is_github_over_https`, `production_redirects_stay_on_github_over_https`, `a_redirect_to_another_host_is_refused` (R-1). | Run those tests | `crates/omgcode-core/src/update_check` |
| DASA-1.6.2 | updater | Updates are signed and verified | FAIL | The updater checks only a SHA-256 from `SHA256SUMS` in the same release, so whoever replaces the release replaces the digest too (`crates/omgcode-core/src/update_check.rs`). It never installs a package. | Publish an altered package with a matching digest to a test source and confirm that it is refused | `crates/omgcode-core/src/update_check`, `.github/workflows/testing-build.yml` |
| DASA-1.6.3 | release | Installers are signed and use least privilege | FAIL | The Linux packages are unsigned ([repository checks](../repository-checks.md#linux-packages)); openSUSE needs `--allow-unsigned-rpm`. There is no Windows installer. | `rpm -K` and the package manager's own check on each package | `packaging`, `.github/workflows/testing-build.yml` |
| DASA-1.7.1 | core, cli | IPC endpoints check who connects | PASS | Windows pipe: `a_client_in_another_container_cannot_open_the_pipe`, `a_same_user_client_outside_the_container_is_disconnected`. Linux socket: `only_the_current_users_id_is_allowed`, `bind_refuses_a_directory_whose_mode_is_not_exactly_0700`. The sign-in callback cannot identify a process; it needs the attempt's random `state` (LOCAL-AUTH-2) (R-1). | Run those tests on each OS; connect as another account | `crates/omgcode-platform/src/ipc`; any new endpoint |
| DASA-1.7.2 | core, cli | Sensitive IPC data is protected | PASS | The relay uses the same access-controlled pipe or `0700` socket folder, and other helpers use inherited pipes (`crates/omgcode-platform/src/ipc`, `crates/omgcode-core/src/git_worker`). The loopback model connection is DASA-1.1.1. | As DASA-1.7.1; list what each channel carries | `crates/omgcode-platform/src/ipc`; `crates/omgcode-core/src/git_worker`, `provider` |
| DASA-1.8.1 | desktop, cli | Errors reveal no internal detail | FAIL | The desktop passes: `internal_error_is_fixed_and_carries_no_detail`, `error_messages_hold_no_path`, `a_failed_step_is_named_without_its_path_or_the_operating_systems_text`. The command line does not meet the wording: an error can carry a refused path or the session's journal path, by decision, for the operator (`CliError` in `crates/omgcode-cli/src/main.rs`, ADR-0106). | Trigger a refused run and a failed chat; read the output | `crates/omgcode-cli`, `crates/omgcode-app/src/error.rs`, `crates/omgcode-desktop/src` |
| DASA-1.8.2 | desktop | No debug modes in production | UNKNOWN | Developer tools are off in release builds (`create_windows` in `crates/omgcode-desktop/src/windows.rs`). On 2026-11-16 the built Windows shell was driven through WebView2's remote-debugging port ([testing standards](../testing-standards.md)); the record does not say which build. **Missing:** proof that a release build refuses that port. | Start the release build with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222` and try to connect | `crates/omgcode-desktop/src/windows.rs`, `crates/omgcode-desktop/Cargo.toml` |
| DASA-1.9.1 | all | Data is isolated between local accounts | PASS | Linux: `0700` folders and `0600` files (R-4), `non_private_modes_and_symlinked_roots_or_children_are_refused`. Windows: `a_root_granting_another_principal_is_not_private`, `a_credential_file_with_a_broadened_dacl_is_refused` (R-1). No second account has tried to read the data. | Run those tests; try from a second standard account | `crates/omgcode-core/src/storage.rs`, `crates/omgcode-platform/src/private_store`; any new file or folder |
| DASA-1.10.1 | desktop, cli | Secrets are masked | PASS | Key and token fields are write-only password inputs (`crates/omgcode-desktop/ui/src/settings/model_section.ts`, `source_control_section.ts`; `crates/omgcode-desktop/ui/tests/settings_source_control.test.ts`) (R-3). The command line refuses a secret typed at a terminal (`read_secret` in `crates/omgcode-cli/src/credential_cli.rs`). | Run the frontend tests; look at every secret field | `crates/omgcode-desktop/ui/src/settings`, `crates/omgcode-cli/src/credential_cli.rs` |
| DASA-1.10.2 | desktop | No sensitive data in titles or notifications; hardware use is visible | PASS | Window titles are fixed text (`crates/omgcode-desktop/src/windows.rs`). OMGCode sends no notification and does not use the camera, microphone, location, or screen capture; no Tauri plugin is present (`no_dialog_plugin_or_other_tauri_plugin_is_a_dependency`). | Review titles and dialogs; search for notification and media APIs | `crates/omgcode-desktop/src/windows.rs`, `crates/omgcode-desktop/src/dialogs.rs`; any Tauri plugin |

### 2 Windows

| ID | Component | Summary | Status | Evidence | How to verify | Affected by |
| --- | --- | --- | --- | --- | --- | --- |
| DASA-2.1.1 | release | ASLR and DEP | UNKNOWN | **Missing:** an inspection of the Windows programs. The linker's defaults are not evidence. | `.github/scripts/check-binary-hardening.py`, run by the `Binary hardening (windows-2025)` job | `Cargo.toml`, `rust-toolchain.toml`, linker flags, `.github/workflows` |
| DASA-2.1.2 | release | Control Flow Guard | FAIL | No build passes `-C control-flow-guard` or `/guard:cf`: the repository has no Cargo configuration file, and `.github/workflows/testing-build.yml` sets no compiler flags. Rust supports the option for the MSVC target, so "not applicable" would not be honest. | As DASA-2.1.1 | As DASA-2.1.1 |
| DASA-2.1.3 | release | High-entropy ASLR | UNKNOWN | **Missing:** as DASA-2.1.1. | As DASA-2.1.1 | As DASA-2.1.1 |
| DASA-2.1.4 | release | SafeSEH, or 64-bit only | PASS | The only Windows build is x86_64 (`package-windows` in `.github/workflows/testing-build.yml`). | As DASA-2.1.1, which also checks the machine type | `.github/workflows/testing-build.yml`; any new Windows target |
| DASA-2.2.1 | release | Authenticode signatures | FAIL | No step in `.github/workflows/testing-build.yml` signs anything, and the [repository checks](../repository-checks.md#testing-build-workflow) guide says that nothing is signed. | `Get-AuthenticodeSignature` on both programs | `.github/workflows/testing-build.yml` |
| DASA-2.3.1 | core | Windows IPC has explicit access controls | PASS | The pipe's protected DACL names two principals, and remote clients are rejected (`security_descriptor` in `crates/omgcode-platform/src/ipc/windows.rs`); `a_client_in_another_container_cannot_open_the_pipe` ran on Windows (R-1). | Run the Windows IPC tests; inspect the pipe with AccessChk | `crates/omgcode-platform/src/ipc/windows.rs` |

### 3 macOS

| ID | Component | Summary | Status | Evidence | How to verify | Affected by |
| --- | --- | --- | --- | --- | --- | --- |
| DASA-3.1.1 | none | PIE and ARC | N/A | OMGCode ships no macOS build. Applies when it does. | Confirm that no workflow builds for macOS | Any macOS target |
| DASA-3.1.2 | none | Stack canaries | N/A | As DASA-3.1.1. | As DASA-3.1.1 | Any macOS target |
| DASA-3.2.1 | none | Developer ID and notarization | N/A | As DASA-3.1.1. | As DASA-3.1.1 | Any macOS target |
| DASA-3.3.1 | none | Hardened Runtime | N/A | As DASA-3.1.1. | As DASA-3.1.1 | Any macOS target |
| DASA-3.3.2 | none | Few dangerous entitlements | N/A | As DASA-3.1.1. | As DASA-3.1.1 | Any macOS target |

### 4 Linux

| ID | Component | Summary | Status | Evidence | How to verify | Affected by |
| --- | --- | --- | --- | --- | --- | --- |
| DASA-4.1.1 | release | PIE and NX | UNKNOWN | Both programs of the local build have PIE and a non-executable stack (R-2). **Missing:** the same inspection of the programs inside each published Linux archive and package, which nine other jobs make. Those jobs inspect the original programs in `target/release`, not the copies inside, which a packaging tool may strip. | Unpack each published Linux archive and package, and run `.github/scripts/check-binary-hardening.py` on the programs inside | `Cargo.toml`, `rust-toolchain.toml`, linker flags, `packaging/linux`, `.github/workflows` |
| DASA-4.1.2 | release | Full RELRO and stack canaries | FAIL | Full RELRO is on, but neither program refers to `__stack_chk_fail`, so there are no stack canaries (R-2). A distribution whose compiler adds them to bundled C code may differ. | As DASA-4.1.1 | As DASA-4.1.1 |
| DASA-4.1.3 | release | FORTIFY_SOURCE | FAIL | Neither program refers to a fortified `__*_chk` function (R-2), and no build sets `_FORTIFY_SOURCE`. Rust code does not use it; the bundled SQLite C code could. | As DASA-4.1.1 | As DASA-4.1.1 |
| DASA-4.2.1 | release | Integrity-verified distribution | FAIL | Downloads come with `SHA256SUMS`, but nothing signs that file or the packages, and there is no signed repository (`publish` in `.github/workflows/testing-build.yml`). | Verify a GPG signature on `SHA256SUMS` or on the repository | `packaging`, `.github/workflows/testing-build.yml` |

## LOCAL controls

These are this project's additions. `LOCAL-WEB` covers the Tauri webview.

| ID | Component | Summary | Status | Evidence | How to verify | Affected by |
| --- | --- | --- | --- | --- | --- | --- |
| LOCAL-WEB-1 | desktop | Renderer isolation: each window is separate and holds only its own commands | PASS | `capability_grants_equal_the_policy_for_each_window`, `each_capability_names_one_local_window_and_no_remote_url`, `decision_commands_are_granted_to_no_other_window` (R-1). | `cargo test -p omgcode-desktop` | `crates/omgcode-desktop/capabilities`, `crates/omgcode-desktop/src` |
| LOCAL-WEB-2 | desktop | Web content has no direct native access | PASS | `tauri_config_is_locked_down`, `no_dialog_plugin_or_other_tauri_plugin_is_a_dependency` (R-1): no `core:` permission, no global Tauri object, no asset protocol. | As LOCAL-WEB-1 | `crates/omgcode-desktop/tauri.conf.json`, `crates/omgcode-desktop/Cargo.toml` |
| LOCAL-WEB-3 | desktop | Restrictive content security policy | PASS | `tauri_config_is_locked_down` checks each directive and refuses `unsafe-inline`, `unsafe-eval`, and wildcards (R-1). | As LOCAL-WEB-1 | `crates/omgcode-desktop/tauri.conf.json`, `crates/omgcode-desktop/ui` |
| LOCAL-WEB-4 | desktop | Navigation and new windows are limited | PASS | `foreign_and_unusual_urls_are_denied`, `dev_server_is_allowed_only_in_debug` (R-1); every window denies new windows (`create_windows` in `crates/omgcode-desktop/src/windows.rs`). | As LOCAL-WEB-1 | `crates/omgcode-desktop/src/windows.rs` |
| LOCAL-WEB-5 | desktop | Native commands are allowlisted and validated | PASS | `generate_handler_registers_exactly_the_policy_commands`, `every_handler_authorizes_its_own_command_before_touching_the_service` (R-1). Access depends on the window's label, never on an `Origin` header. | As LOCAL-WEB-1 | `crates/omgcode-desktop/src`, `crates/omgcode-app/src/desktop` |
| LOCAL-WEB-6 | desktop | No XSS and no dynamic code | PASS | `crates/omgcode-desktop/ui/tests/security.test.ts` refuses `innerHTML`, `eval`, `new Function`, and inline script; `crates/omgcode-desktop/ui/tests/main_redesign.test.ts` renders hostile text as text (R-3). Recorded replies render as inert Markdown (ADR-0067). | `npm test` in `crates/omgcode-desktop/ui` | `crates/omgcode-desktop/ui` |
| LOCAL-WEB-7 | desktop | No browser storage | PASS | `crates/omgcode-desktop/ui/tests/security.test.ts` refuses `localStorage`, `sessionStorage`, `indexedDB`, and cookies; `uses no web storage` in `crates/omgcode-desktop/ui/tests/settings_sections.test.ts` (R-3). | As LOCAL-WEB-6 | `crates/omgcode-desktop/ui` |
| LOCAL-NET-1 | core | No tokens in URLs | PASS | `refresh_and_revoke_send_the_documented_forms`, `a_load_is_tied_to_the_matched_origin_and_never_falls_back` (R-1); the sign-in address holds no verifier or token (`authorize_address` in `crates/omgcode-core/src/provider/chatgpt.rs`). | Run those tests; review each new request | `crates/omgcode-core/src/provider`, `review_host`, `packages` |
| LOCAL-NET-2 | core | Redirects are refused or limited to checked hosts | PASS | `a_redirect_within_the_origin_is_refused_and_sends_nothing_more`, `a_cross_host_redirect_is_returned_and_not_followed`, `a_redirect_to_another_host_is_refused` (R-1). Every client turns off automatic redirects, and only bounded, destination-checked ones are followed (`allows_redirect` in `crates/omgcode-core/src/update_check.rs`; ADR-0177). | Run those tests | `crates/omgcode-core/src/web_fetch`, `review_host`, `update_check`, `packages`, `provider` |
| LOCAL-NET-3 | core | A model or host cannot steer requests to internal addresses (SSRF). A review host that the operator recorded as self-hosted may use private ranges, never loopback or link-local (ADR-0143) | PASS | Web fetch and the cloud review hosts accept only global unicast addresses: `the_global_scope_refuses_every_private_range`. A self-hosted review host also accepts the private ranges of `AddressScope::GlobalOrPrivate`: `pinning_under_the_private_scope_still_refuses_loopback_and_link_local`. `ipv6_forms_that_embed_an_ipv4_address_are_refused`, `rejects_destinations_outside_literal_loopback_http_before_connecting` (R-1); connections are pinned to the checked addresses. | Run those tests | `crates/omgcode-core/src/web_fetch`, `review_host`, `provider` |
| LOCAL-NET-4 | core | No weak or home-made cryptography; failures stop the operation | PASS | SHA-256, RS256, and the system's random source only; SHA-1 appears only as Git's object naming. `an_edited_or_truncated_blob_is_corrupt_not_absent` (R-1). | Review cryptographic dependencies and uses | `Cargo.toml`, `crates/omgcode-platform/src/credentials` |
| LOCAL-AUTH-1 | core | Only recommended OAuth flows | PASS | ChatGPT: authorization code with PKCE S256 (`authorize_address` in `crates/omgcode-core/src/provider/chatgpt.rs`). GitHub: the device flow (`crates/omgcode-core/src/provider/github_device.rs`). No implicit or password grant. | Review each sign-in flow | `crates/omgcode-core/src/provider` |
| LOCAL-AUTH-2 | core | The sign-in callback is local, single-use, and bound to its attempt | PASS | `a_callback_that_does_not_match_the_attempt_is_refused_before_any_exchange`, `another_path_is_not_found_and_the_wait_continues` (R-1): `127.0.0.1` only, for one attempt (`CallbackListener::bind`), random `state`, repeated or excess parameters refused (`check_callback` in `crates/omgcode-core/src/provider/chatgpt/callback.rs`). | Run those tests | `crates/omgcode-core/src/provider/chatgpt` |
| LOCAL-AUTH-3 | core | ID tokens are fully checked | PASS | `the_id_token_check_refuses_every_invalid_token` (R-1). | Run that test | `crates/omgcode-core/src/provider/chatgpt` |
| LOCAL-AUTH-4 | core | Sign-out revokes what the provider lets a client revoke | PASS | ChatGPT: `refresh_and_revoke_send_the_documented_forms` (R-1). GitHub offers no client revocation; the `settings` window links its page (ADR-0148). | Run that test | `crates/omgcode-core/src/provider` |
| LOCAL-ACC-1 | core | The Rust core authorizes every command and tool call with least privilege, and nothing untrusted can raise it | PASS | `every_handler_authorizes_its_own_command_before_touching_the_service`, `settings_window_is_granted_only_its_own_commands` (R-1). Model output and repository files cannot grant permissions ([security rules](../security-coding-rules.md#trust-and-permissions)). | Run those tests | `crates/omgcode-core/src/control`, `policy`, `turn`; `crates/omgcode-desktop/src/policy.rs` |
| LOCAL-ACC-2 | core | Access control fails closed | PASS | `a_run_outside_a_delegated_cgroup_is_refused_before_recording`, `refused_runs_record_nothing`, `a_load_is_tied_to_the_matched_origin_and_never_falls_back` (R-1). | Run those tests | `crates/omgcode-core/src/run`, `control`; `crates/omgcode-platform/src/process` |
| LOCAL-ACC-3 | core | References resolve only from trusted state, within the session's scope | PASS | `model_paths_never_read_outside_the_session_workspace`, `requests_carry_no_path_and_refuse_unknown_fields` (R-1). | Run those tests | `crates/omgcode-app/src/desktop`, `crates/omgcode-core/src/turn` |
| LOCAL-ACC-4 | desktop, core | Widening access needs a native confirmation or a single-use approval | PASS | `a_closed_folder_dialog_or_a_declined_confirmation_changes_nothing`, `a_denied_or_expired_approval_cannot_be_consumed` (R-1). On Linux a confirmation shows its text as given since `rfd` 0.18 (0.110.1); before, GTK read a `%` in it, such as one in a folder name, as a format code. Both were read in the source; no dialog was opened. A workspace's own preferences change without a dialog, by decision (ADR-0115). | Run those tests | `crates/omgcode-app/src/desktop`, `crates/omgcode-core/src/control` |
| LOCAL-DATA-1 | core | No injection through stored or fetched data; fetched content is never executed | PASS | `hostile_search_text_never_errors_and_is_matched_literally`, `sql_metacharacters_in_titles_and_messages_are_stored_and_found_literally`, `a_download_with_another_digest_is_not_saved` (R-1). There is no template engine, and no skill script runs. | Run those tests | `crates/omgcode-core/src/session_index`, `skills`, `memory`, `review`, `update_check` |
| LOCAL-OPS-1 | release | Security checks are required and alerts are on | FAIL | On 2026-12-22, `gh api` showed that the `main` ruleset requires no status check, and that Dependabot security updates, secret scanning, and push protection are off. The pull-request rule is active with no bypass actor. | `gh api repos/OMG-Software/OMGCode/rulesets/26780301`; `gh api repos/OMG-Software/OMGCode` | Repository settings, `.github` |
| LOCAL-OPS-2 | release | Administrators use MFA, and repository secrets have least scope and an expiry | UNKNOWN | **Missing:** the owner's confirmation for GitHub and SonarQube Cloud, including `SONAR_TOKEN`. | The owner checks the organization and token settings | Accounts, secrets, `.github/workflows/sonar.yml` |
| LOCAL-OPS-3 | release | No dangling DNS record for a project domain | UNKNOWN | OMGCode uses only `github.com` addresses. **Missing:** the owner's confirmation that the organization's domains have no dangling record. | The owner reviews the DNS zones | Any project domain |

## Gaps

Each FAIL, by risk. A recorded gap may stay open while other work goes on, but
no change may make one worse. When a change does close a gap, it updates the
row too. Record a newly found failure here.

CI refuses a row that stops being PASS or that becomes N/A, unless an
[accepted exception](#accepted-exceptions) that is already on the base branch
names it. Every other changed status, such as FAIL to UNKNOWN or UNKNOWN to
PASS, and all changed evidence is only a warning, so the reviewer must judge
it.

| Risk | ID | What would close it |
| --- | --- | --- |
| High | DASA-1.6.2 | Sign releases with a key that the release job's token cannot replace, and verify the signature in the updater against a pinned public key |
| High | DASA-4.2.1 | GPG-sign `SHA256SUMS`, or publish signed repositories |
| High | DASA-1.6.3 | Sign the RPM, DEB, and Arch packages, and publish the detached signature with each Arch package; sign any later Windows installer. The release job must verify each signature against the project's key, because the hardening check shows only that one is present |
| High | DASA-2.2.1 | Sign and timestamp both Windows programs with an Authenticode certificate, and verify both in the release job, as for DASA-1.6.3 |
| Medium | LOCAL-OPS-1 | The owner requires the checks named in [repository checks](../repository-checks.md#checks-to-require) and turns on the alerts |
| Medium | DASA-1.2.2 | Encrypt transcripts, the index, and memories with a key in OS secure storage, or the owner accepts file permissions as an exception |
| Medium | DASA-1.1.1 | Accepted as [E-1](#accepted-exceptions) until 2051-12-22 |
| Medium | DASA-4.1.2 | Build with stack protection where the toolchain supports it, or the owner accepts Rust's memory safety as the reason not to |
| Low | DASA-2.1.2 | Build the Windows programs with `-C control-flow-guard` and the C code with `/guard:cf` |
| Low | DASA-4.1.3 | Build the bundled C code with `_FORTIFY_SOURCE=2` or higher |
| Low | DASA-1.8.1 | Remove paths from command-line errors, or the owner accepts them for the operator's own tool |

## Unknowns

| ID | Evidence needed |
| --- | --- |
| DASA-1.8.2 | An attempt to attach to a Windows release build through WebView2's remote-debugging port. Check this one first: if it attaches, another program run by the same user can drive the approvals window |
| DASA-1.5.2 | Dummy copies of the Windows programs' own imports beside them, or a build with `/DEPENDENTLOADFLAG:0x800` and the same test |
| DASA-2.1.1 | The first run of `Binary hardening (windows-2025)` |
| DASA-2.1.3 | As DASA-2.1.1 |
| DASA-4.1.1 | An inspection of the programs unpacked from every published Linux archive and package. The Testing build's own check does not settle it, because it reads the original programs and not the packaged copies |
| DASA-1.1.3 | A captured ClientHello from Windows and from Linux |
| DASA-1.2.3 | Memory dumps of both programs after a sign-in |
| DASA-1.3.1 | A run of the core workflows as a standard Windows user |
| LOCAL-OPS-2 | The owner's confirmation |
| LOCAL-OPS-3 | The owner's confirmation |

## Accepted exceptions

Only the owner can approve or widen an exception, in a pull request of its own
that merges before any change relies on it. It names the ID, reason,
owner, and expiry date, and it does not change the row's status. After its
expiry date, the baseline check fails until the owner reviews it.

| Exception | ID | Reason | Owner | Expires | Bounds and remaining risk |
| --- | --- | --- | --- | --- | --- |
| E-1 | DASA-1.1.1 | `lm_studio` and `ollama_local` connections use plain HTTP to a literal loopback address, including an API key bound to an `lm_studio` profile. The local servers OMGCode supports serve plain HTTP by default, and the traffic never leaves the host. Accepted in [ADR-0171](../adr/0171-adopt-casa-as-the-security-minimum.md). | Project owner | 2051-12-22 | Literal loopback addresses only (`rejects_destinations_outside_literal_loopback_http_before_connecting`); hosted kinds stay HTTPS only. Another local process that takes the port first can read the requests. Plain HTTP anywhere else is a new gap |

The reviewed advisory exceptions in `osv-scanner.toml` are separate. They
follow the [dependency audit](../repository-checks.md#dependency-audit) rules
and expire on their own dates.

## Observations

These are not failures. They are recorded so that nothing is hidden.

- **O-1.** Removing a GitHub sign-in deletes its local tokens but cannot
  revoke the grant at GitHub (ADR-0148). A token typed for a review host stays
  valid there until the operator revokes it.
- **O-2.** A workspace's own preferences and tool limits change without a
  native confirmation (ADR-0115), unlike other changes that widen access.
- **O-3.** The model command tool runs programs the model chooses. That is
  the product's purpose; it runs them only confined and under the workspace's
  preferences and approvals ([execution](../execution.md)).
- **O-4.** Release programs keep their symbol tables. DASA-1.8.2's evidence
  list asks for stripped symbols, but its pass criteria do not.

## Owner duties

The owner confirms these, because code cannot show them. They are
LOCAL-OPS-1 to LOCAL-OPS-3: MFA for every administrator, narrow repository
secrets with an expiry, no dangling DNS record, Dependabot alerts and security
updates on, secret scanning on, and the
[required checks](../repository-checks.md#checks-to-require) set on `main`. The
`main` ruleset also stays pull-request-only with no bypass actor.

## CASA map

Code comments, tests, and older records name CASA rows such as "CASA 4.1.1".
This table shows which rows now hold each one. "Server only" means that the
requirement is about a service OMGCode does not have; it returns with CASA, as
[Scope](#scope) says.

| CASA ID | Status before | Now | Change in status |
| --- | --- | --- | --- |
| CASA-1.1.1 | Not applicable | Server only | |
| CASA-1.1.2 | Not applicable | Server only | |
| CASA-1.1.3 | Not applicable | DASA-1.3.3 | |
| CASA-1.2.1 | By design | LOCAL-AUTH-2 | |
| CASA-1.3.1 | Not applicable | Server only | |
| CASA-1.3.2 | Not applicable | Server only | |
| CASA-1.3.3 | Not applicable | Server only | |
| CASA-1.3.4 | Not applicable | Server only | |
| CASA-2.1.1 | Met | LOCAL-NET-1 | |
| CASA-2.2.1 | Not applicable | LOCAL-AUTH-4 | |
| CASA-2.2.2 | Not applicable | Server only | |
| CASA-2.2.3 | Not applicable | Server only | |
| CASA-2.3.1 | Not applicable | LOCAL-WEB-7 | |
| CASA-2.3.2 | Not applicable | LOCAL-WEB-7 | |
| CASA-2.3.3 | Not applicable | Server only | |
| CASA-2.3.4 | Not applicable | LOCAL-AUTH-3 | |
| CASA-2.4.1 | By design | LOCAL-ACC-4 | |
| CASA-3.1.1 | Met | LOCAL-ACC-1 | |
| CASA-3.1.2 | Met | LOCAL-ACC-1 | |
| CASA-3.1.3 | Met | LOCAL-ACC-2 | |
| CASA-3.1.4 | Met | LOCAL-ACC-3 | |
| CASA-3.1.5 | Met | LOCAL-WEB-3, LOCAL-AUTH-2 | |
| CASA-3.1.6 | By design | LOCAL-WEB-2, LOCAL-AUTH-2 | |
| CASA-3.2.1 | Met | LOCAL-AUTH-1 | |
| CASA-3.2.2 | Met | LOCAL-AUTH-2 | |
| CASA-3.3.1 | Not applicable | LOCAL-OPS-2 | |
| CASA-4.1.1 | Met | DASA-1.1.1, DASA-1.1.3 | FAIL under E-1, and UNKNOWN: CASA exempts justified plaintext, DASA wants a secured channel, and no one captured the ciphers |
| CASA-4.1.2 | Met | DASA-1.1.2 | |
| CASA-4.1.3 | Met | LOCAL-NET-4 | |
| CASA-4.1.4 | By design | LOCAL-NET-4 | |
| CASA-5.1.1 | Met | LOCAL-AUTH-2 | |
| CASA-5.1.2 | Met | LOCAL-NET-2 | |
| CASA-5.1.3 | Met | LOCAL-WEB-6, DASA-1.4.1 | |
| CASA-5.1.4 | By design | LOCAL-DATA-1 | |
| CASA-5.1.5 | Met | LOCAL-NET-3 | |
| CASA-5.1.6 | Not applicable | DASA-1.4.4 | |
| CASA-5.1.7 | Met | LOCAL-WEB-6 | |
| CASA-5.1.8 | Met | LOCAL-DATA-1 | |
| CASA-5.1.9 | Met | DASA-1.4.2 | |
| CASA-5.1.10 | Met | DASA-1.4.3, DASA-1.5.2 | UNKNOWN for library loading: the CASA row did not consider DLL search paths |
| CASA-5.2.1 | By design | LOCAL-DATA-1 | |
| CASA-6.1.1 | Met | DASA-1.5.1 | |
| CASA-6.2.1 | Met | DASA-1.8.2, LOCAL-WEB-4 | UNKNOWN for remote debugging: the CASA evidence was source code only |
| CASA-6.3.1 | Met | LOCAL-WEB-5 | |
| CASA-6.4.1 | Owner | LOCAL-OPS-3 | |
| CASA-6.5.1 | Met | DASA-1.2.1 | |
| CASA-6.6.1 | Met | LOCAL-WEB-7 | |
| CASA-6.7.1 | Met | DASA-1.3.2, DASA-1.2.2 | FAIL for transcripts, which CASA does not cover; credentials still pass |

## Source and licence

The summaries are this project's own words. They describe the
[DASA](https://github.com/appdefensealliance/ASA-WG/tree/v2.2.0/DASA) and
[CASA](https://github.com/appdefensealliance/ASA-WG/tree/v2.2.0/CASA)
specifications and test guides by the App Defense Alliance, licensed under
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). DASA is
adapted from AFINE's Desktop Application Security Verification Standard. Read
the pinned text before relying on a summary.
