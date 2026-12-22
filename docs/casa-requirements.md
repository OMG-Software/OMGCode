# CASA security minimum

The App Defense Alliance's Cloud Application Security Assessment (CASA),
version 2.1.1 of 2026-06-03, is the security minimum for all work on OMGCode.
Its test guide maps each requirement to OWASP ASVS 4.0.3. Every change must
meet or exceed it. This guide owns that rule, the requirement list, the
evidence for each requirement, and the gap list
([ADR-0171](adr/0171-adopt-casa-as-the-security-minimum.md)).

CASA is written for cloud web applications and APIs. OMGCode is a local CLI
and desktop prototype with no server, no accounts of its own, and no cookies,
so several requirements do not apply. Each such requirement says why, and
what would make it apply. The project's own
[security rules](security-coding-rules.md) go well beyond CASA in places, such
as prompt injection defence, sandboxing, and approvals. Those rules are part
of the minimum too.

A status here is a claim about the code at the commit that last changed this
guide. Meeting CASA is not a release qualification, and nothing here says that
an assessor has reviewed OMGCode.

## Rules for every change

These rules apply to every agent and contributor and to every kind of change:
features, fixes, refactors, dependency bumps, build, CI, and packaging
changes, and documentation. A change does not need a "security" label to
weaken a control.

1. **All work meets or exceeds CASA.** No change may leave a requirement
   below the status recorded here.
2. **Whoever raises the pull request answers for it.** That includes an agent
   that prepares a pull request for its human. Before opening it, the author
   checks the change against this guide. The pull request's **CASA
   requirements** section names each requirement the change touches and says
   how it still holds, or says why the change touches none. A reviewer's check
   is a second line of defence, not a substitute. A pull request that does not
   name its requirements is sent back.
3. **No erosion.** A change may not:
   - lower a requirement's status, for example from Met or By design to Gap;
   - remove or weaken code or a test named below as evidence;
   - widen a "Not applicable" reason, or add a surface that makes one untrue;
   - widen an [accepted exception](#accepted-exceptions), or add a surface
     that falls outside its stated bounds;
   - add a switch, build feature, launch argument, or environment variable
     that turns a control off or loosens it;
   - loosen any of the project's own security rules that go beyond CASA.

   If the work cannot be done without one of these, stop and ask the owner
   before raising the pull request. Do not raise it and leave the decision
   to review.
4. **A failure against CASA blocks the change, whatever its severity.** A
   newly found gap goes into the [gap list](#gaps) in the same change that
   finds it, and is fixed before further feature work.

When a change moves evidence, for example renames a test or moves a module,
update the row here in the same change. When a change adds a surface that a
requirement covers, such as a network listener, a cookie, a login, or a file
upload, re-check every row the [code map](#code-map) names for that area.

## Status values

| Status | Meaning |
| --- | --- |
| Met | The code meets the requirement, and the named code or test shows it. |
| By design | The requirement's risk cannot arise because of how OMGCode is built; the named code keeps it that way. |
| Not applicable | OMGCode has no feature the requirement is about. The reason says which feature, and what would make the requirement apply. |
| Owner | Met by how the project's accounts and infrastructure are run, not by code in this repository. |
| Gap | Not met, or not shown. Listed under [Gaps](#gaps) with what is missing. |

## Requirements

Each entry summarises the requirement in this project's words. The ASVS
column gives the ASVS 4.0.3 reference from the CASA test guide; "none" means
the guide gives no reference. Paths are relative to the repository root, and
a test is named by its function and file.

### 1 Authentication

OMGCode has no login, password, or account of its own. The operator is the
signed-in operating-system user. Provider sign-ins happen at the provider:
ChatGPT through OpenAI's browser flow (ADR-0093), GitHub through its device
flow (ADR-0148), Git Credential Manager through its own flows (ADR-0149), and
Claude Code through the operator's own `claude` CLI (ADR-0109).

| ID | ASVS | Requirement (summary) | Status | How OMGCode meets it, and evidence |
| --- | --- | --- | --- | --- |
| 1.1.1 | 2.2.1 | Login resists brute force. | Not applicable | No OMGCode login exists. Applies if OMGCode adds a login or password of its own. |
| 1.1.2 | 2.3.1 | Generated initial passwords or activation codes are random and short-lived. | Not applicable | OMGCode issues no passwords or activation codes. Applies if it starts issuing them. |
| 1.1.3 | 2.4.1 | Stored passwords resist offline attack. | Not applicable | OMGCode stores no passwords. Provider API keys and tokens are secrets covered by 6.7.1. Applies if OMGCode stores a password it verifies. |
| 1.2.1 | 2.5.4 | No default credentials on exposed interfaces. | By design | OMGCode ships no account or credential. A new data root starts with an empty settings store (ADR-0060), and every credential is one the operator stores. The only listener, the ChatGPT sign-in callback, binds `127.0.0.1` for one attempt (`CallbackListener::bind` in `crates/omgcode-core/src/provider/chatgpt/callback.rs`). |
| 1.3.1 | 2.7.2 | Out-of-band verifiers expire in reasonable time. | Not applicable | OMGCode sends no out-of-band code. GitHub's device flow user code is issued and checked by GitHub. Applies if OMGCode sends an e-mail, SMS, or similar code. |
| 1.3.2 | 2.7.3 | Out-of-band verifiers are single-use. | Not applicable | As 1.3.1. |
| 1.3.3 | 2.7.6 | Out-of-band verifiers are securely random. | Not applicable | As 1.3.1. |
| 1.3.4 | 2.7.6 | Out-of-band verifiers resist brute force. | Not applicable | As 1.3.1. |

### 2 Session management

OMGCode issues no session tokens and sets no cookies. The webview reaches the
Rust side only through Tauri IPC, which authorizes each command by window
label (3.1.1). OMGCode is a client of provider tokens; their storage is 6.7.1.

| ID | ASVS | Requirement (summary) | Status | How OMGCode meets it, and evidence |
| --- | --- | --- | --- | --- |
| 2.1.1 | 3.1.1 | Passwords and session tokens never appear in URLs. | Met | Tokens and keys travel only in headers or form bodies. The ChatGPT authorize address carries `state`, `nonce`, and the PKCE challenge, never the verifier or a token (`authorize_address` in `crates/omgcode-core/src/provider/chatgpt.rs`; `refresh_and_revoke_send_the_documented_forms` in `crates/omgcode-core/src/provider/chatgpt/tests.rs`). A package registry credential is one `Authorization` header for its origin (`a_load_is_tied_to_the_matched_origin_and_never_falls_back` in `crates/omgcode-core/src/control/package/credential/tests.rs`). Review host requests are built from path segments and query pairs, never from a URL (`crates/omgcode-core/src/review_host/client.rs`). |
| 2.2.1 | 3.3.1 | Logout or expiry invalidates all stateful session tokens. | Not applicable | OMGCode issues no session tokens. Applies if it does. Client side, a ChatGPT sign-out revokes the refresh token at OpenAI (`refresh_and_revoke_send_the_documented_forms`); see [observation O-1](#observations-outside-casa) for GitHub. |
| 2.2.2 | 3.3.3 | Other sessions end after a password change. | Not applicable | No OMGCode passwords or sessions exist. Applies with either. |
| 2.2.3 | 3.3.4 | Non-revocable stateless tokens expire within 24 hours. | Not applicable | OMGCode issues no stateless tokens. Applies if it does. |
| 2.3.1 | 3.4.1 | Cookie session tokens set `Secure`. | Not applicable | No cookies. The webview loads only embedded assets, and `web_fetch` sends no cookies (ADR-0098). Applies if OMGCode sets a cookie. |
| 2.3.2 | 3.4.2 | Cookie session tokens set `HttpOnly`. | Not applicable | As 2.3.1. |
| 2.3.3 | 3.5.2 | Session tokens rather than static API secrets. | Not applicable | OMGCode exposes no API. It holds static API keys only where a provider requires them, under 6.7.1. Applies if OMGCode exposes an API. |
| 2.3.4 | 3.5.3 | Stateless tokens resist tampering, replay, and key substitution. | Not applicable | OMGCode issues none. As a consumer it checks the ChatGPT ID token's signature, issuer, audience, expiry, and nonce (`the_id_token_check_refuses_every_invalid_token` in `crates/omgcode-core/src/provider/chatgpt/tests.rs`). Applies if OMGCode issues tokens. |
| 2.4.1 | 3.7.1 | Sensitive changes need a full session or re-verification. | By design | Every desktop settings change that widens access needs a native confirmation that Rust composes, and the webview cannot supply a folder (ADR-0060; `a_closed_folder_dialog_or_a_declined_confirmation_changes_nothing` in `crates/omgcode-app/tests/desktop_settings_changes.rs`). An approval needs a single-use review token that core issued (`a_denied_or_expired_approval_cannot_be_consumed` in `crates/omgcode-core/src/control/approval/tests.rs`). A workspace's own preferences change without a dialog by decision (ADR-0115); see [observation O-2](#observations-outside-casa). |

### 3 Access control

| ID | ASVS | Requirement (summary) | Status | How OMGCode meets it, and evidence |
| --- | --- | --- | --- | --- |
| 3.1.1 | 4.1.1 | Least-privilege access rules are enforced on a trusted layer. | Met | The Rust core authorizes every webview command by calling window as its first statement, and checks live workspace preferences for every model tool call (`authorize` in `crates/omgcode-desktop/src/policy.rs`; `every_handler_authorizes_its_own_command_before_touching_the_service` and `capability_grants_equal_the_policy_for_each_window` in `crates/omgcode-desktop/tests/layers.rs`). |
| 3.1.2 | 4.1.2 | Users cannot change the attributes access control relies on unless authorized. | Met | No `main` or `approvals` window command accepts a host path, endpoint, credential, or permission. The `settings` window, which renders no transcript content, is the operator's trusted configuration view. It can set a workspace's preferences, and it can supply a new connection's endpoint and write-only API key (`settings_add_connection`). Rust authorizes the calling window first and core validates the endpoint (ADR-0059, ADR-0092, ADR-0115). Folders come only from native dialogs that Rust opens. Settings commands are granted to the `settings` window only, and decisions to the `approvals` window only (`settings_window_is_granted_only_its_own_commands` and `decision_commands_are_granted_to_no_other_window` in `crates/omgcode-desktop/tests/layers.rs`). Model output and repository files cannot grant permissions ([security rules](security-coding-rules.md#trust-and-permissions)). |
| 3.1.3 | 4.1.5 | Access control fails securely, including on errors. | Met | A run never falls back to an unconfined or unlimited start (`a_run_outside_a_delegated_cgroup_is_refused_before_recording` and `refused_runs_record_nothing` in `crates/omgcode-cli/tests/run_workflow.rs`). An unreadable credential stops the request rather than using another or none (`a_load_is_tied_to_the_matched_origin_and_never_falls_back`). Internal errors reach the webview as fixed text (`internal_error_is_fixed_and_carries_no_detail` in `crates/omgcode-desktop/tests/layers.rs`). |
| 3.1.4 | 4.2.1 | Records are protected against insecure direct object references. | Met | Sessions, workspaces, and approvals are addressed by UUID or registered identifier and resolved from trusted state; no path is taken from a webview. Model paths stay inside the session's workspace (`model_paths_never_read_outside_the_session_workspace` in `crates/omgcode-core/tests/turn_runtime.rs`), and the broker refuses traversal, absolute, and hard-link escapes (`traversal_absolute_and_hard_link_paths_cannot_read_outside_data` in `crates/omgcode-core/tests/file_broker.rs`). |
| 3.1.5 | 4.2.2 | Strong anti-CSRF or anti-automation on functions. | Met | There is no HTTP API. The content security policy limits connections to Tauri IPC and forbids forms and framing (`tauri_config_is_locked_down` in `crates/omgcode-desktop/tests/layers.rs`). The one listener, the ChatGPT callback, needs this attempt's random `state` and ends on the first callback request (`a_callback_that_does_not_match_the_attempt_is_refused_before_any_exchange` in `crates/omgcode-core/src/provider/chatgpt/tests.rs`). |
| 3.1.6 | 4.3.2 | Directory browsing is off unless intended. | By design | No web server. Tauri's asset protocol is disabled (`tauri_config_is_locked_down`), and the sign-in callback serves one fixed page and answers 404 elsewhere (`another_path_is_not_found_and_the_wait_continues`). The Files tab shows names and kinds by intent (ADR-0083). |
| 3.2.1 | none | OAuth uses only recommended flows, not implicit or password grants. | Met | ChatGPT sign-in uses the authorization code flow with PKCE S256 (`authorize_address` in `crates/omgcode-core/src/provider/chatgpt.rs`). GitHub sign-in uses the device authorization grant (RFC 8628, `crates/omgcode-core/src/provider/github_device.rs`), which is neither implicit nor a password grant; an assessor reading CASA's examples strictly may ask about it. No implicit or password grant exists. |
| 3.2.2 | none | OAuth `redirect_uri` and `state` are validated. | Met | The redirect URI is the attempt's own `127.0.0.1` listener; `state` is random per attempt and checked, and a repeated parameter is refused before any exchange (`a_callback_that_does_not_match_the_attempt_is_refused_before_any_exchange`). GitHub sign-in opens only `https://github.com/login/device` (ADR-0148). |
| 3.3.1 | 4.3.1 | Exposed administrative interfaces use MFA. | Not applicable | OMGCode exposes no administrative interface over a network. The `settings` window is local to the operator's own desktop session. Applies if OMGCode exposes administration remotely. The project's own GitHub and SonarQube administration is an [owner duty](#owner-duties). |

### 4 Communications

| ID | ASVS | Requirement (summary) | Status | How OMGCode meets it, and evidence |
| --- | --- | --- | --- | --- |
| 4.1.1 | 9.1.2 | TLS for all connections, TLS 1.2 or later by default, no vulnerable ciphers. | Met | Every hosted provider, sign-in, review host, web fetch, package, and update request uses a `reqwest` client with `native-tls`, HTTPS-only wherever the endpoint is not loopback. Every client starts from `builder` in `crates/omgcode-core/src/http_client.rs`, which sets TLS 1.2 as the minimum, and the workspace `clippy.toml` refuses any other way to start a client or change its TLS versions (ADR-0176). Evidence: `the_builder_sets_tls_1_2_as_the_minimum` in `crates/omgcode-core/src/http_client/tests.rs`, and each client's untrusted-certificate test (4.1.2), which also asserts that its ClientHello offers TLS 1.2 or later only. Ciphers are the platform's (4.1.4). Loopback model connections use plain HTTP by the owner's decision ([E-1](#accepted-exceptions)). A package registry origin may use plain HTTP only to the literal addresses `127.0.0.1` and `[::1]`, never to a name such as `localhost`, and never with a registry credential: binding one to an `http` origin is refused, and a binding recorded earlier is never read, so the fetch sends nothing ([ADR-0178](adr/0178-send-no-registry-credential-over-plain-http.md); `plain_http_to_a_name_or_another_address_is_refused` in `crates/omgcode-core/src/control/package/tests.rs`, `a_credential_on_a_plain_http_origin_is_refused_before_any_request` and `an_earlier_localhost_http_origin_is_refused_before_any_request` in `crates/omgcode-core/src/packages/tests.rs`, `a_plain_http_origin_takes_no_credential_and_localhost_http_is_refused` in `crates/omgcode-cli/tests/package_credential_workflow.rs`). That loopback traffic carries no credential and never leaves the host, and E-1 does not cover it. |
| 4.1.2 | 9.2.1 | Connections use trusted certificates; self-signed ones only when pinned. | Met | Clients keep `native-tls` certificate and host name verification against the system trust store. `clippy.toml` refuses the methods that turn either off, and the [security rules](security-coding-rules.md#git-and-credentials) forbid that (ADR-0176). Each client refuses a self-signed loopback fixture: `the_chat_client_refuses_an_untrusted_certificate` (`crates/omgcode-core/src/provider.rs`), `the_list_client_refuses_an_untrusted_certificate` (`provider/models.rs`), `the_sign_in_client_refuses_an_untrusted_certificate` (`provider/chatgpt/tests.rs`), `the_device_flow_client_refuses_an_untrusted_certificate` (`provider/github_device/tests.rs`), `the_fetch_client_refuses_an_untrusted_certificate` (`web_fetch/tests.rs`), `the_update_client_refuses_an_untrusted_certificate` (`update_check/tests.rs`), `the_package_client_refuses_an_untrusted_certificate` (`packages/tests.rs`), `every_review_host_client_refuses_an_untrusted_certificate` (`review_host/client/tests.rs`), and `a_builder_client_refuses_a_self_signed_certificate` (`http_client/tests.rs`). `a_client_that_trusts_the_fixture_gets_its_reply` shows that the refusals come from trust alone. |
| 4.1.3 | none | No weak cryptography that affects confidentiality or integrity. | Met | Digests use SHA-256 (`sha2`), secrets use DPAPI or the Secret Service (6.7.1), ID tokens are checked with RS256 (`rsa`), and sign-in values come from the operating system's random source (`getrandom`). SHA-1 appears only as Git's object naming through `gix`, a format identity that no security decision rests on. |
| 4.1.4 | 6.2.1 | Cryptographic modules fail securely, with no padding oracle. | By design | OMGCode implements no cipher and offers no decryption endpoint. TLS is the platform's; DPAPI and Secret Service failures stop the operation (6.7.1). |

### 5 Data validation and sanitization

| ID | ASVS | Requirement (summary) | Status | How OMGCode meets it, and evidence |
| --- | --- | --- | --- | --- |
| 5.1.1 | 5.1.1 | Protection against HTTP parameter pollution. | Met | The only HTTP listener refuses a repeated parameter and more than 16 parameters (`check_callback` in `crates/omgcode-core/src/provider/chatgpt/callback.rs`; `a_callback_that_does_not_match_the_attempt_is_refused_before_any_exchange`). Provider tool calls with duplicate keys are refused ([security rules](security-coding-rules.md#filesystem-boundary)). |
| 5.1.2 | 5.1.5 | Redirects are limited to an allowlist. | Met | Every client turns off `reqwest`'s automatic redirects (`Policy::none()`). Clients that need a redirect follow it themselves under a bounded, destination-checked rule: `web_fetch` follows at most five same-host redirects (`a_cross_host_redirect_is_returned_and_not_followed` in `crates/omgcode-core/src/web_fetch/tests.rs`), and the update check follows only redirects inside its source (`allows_redirect` in `crates/omgcode-core/src/update_check.rs`). The review host client is not one of them: it follows no redirects, not even within its recorded origin, and refuses every `3xx` answer with `review_host_redirect` before a second request (ADR-0177; `a_redirect_within_the_origin_is_refused_and_sends_nothing_more` in `crates/omgcode-core/src/review_host/client/tests.rs`). Other clients follow none. |
| 5.1.3 | 5.2.4 | No `eval` or dynamic code execution of input. | Met | The frontend uses no `eval`, `new Function`, inline script, or `innerHTML`, and a test scans every source file (`crates/omgcode-desktop/ui/tests/security.test.ts`); the content security policy allows only the application's own scripts. Rust evaluates no input as code. The model command tool runs programs by purpose, only through the confined runner after the workspace's `execute` preference and an approval or `allow` ([execution](execution.md)). |
| 5.1.4 | 5.2.5 | Protection against template injection. | By design | No template engine is a dependency. Untrusted text is sent to models as labelled messages and is never expanded as a template ([agent instructions](agent-instructions.md)). |
| 5.1.5 | 5.2.6 | Server-side request forgery is prevented. | Met | `web_fetch` refuses IP literals, local names, and non-global addresses and pins the connection to the checked addresses (`ipv6_forms_that_embed_an_ipv4_address_are_refused` in `crates/omgcode-core/src/web_fetch/address/tests.rs`; `crates/omgcode-core/tests/web_fetch_tool.rs`). Review hosts refuse loopback, link-local, and similar addresses and pin connections (`crates/omgcode-core/src/review_host/client.rs`). Local model endpoints accept only literal loopback HTTP (`rejects_destinations_outside_literal_loopback_http_before_connecting` in `crates/omgcode-core/tests/local_provider.rs`). |
| 5.1.6 | 5.3.10 | Protection against XPath and XML injection. | Not applicable | OMGCode has no XML parser or XPath dependency. `web_fetch` reads XHTML with its HTML text converter (`xhtml_is_converted_like_html` in `crates/omgcode-core/src/web_fetch/tests.rs`). Applies if an XML parser is added. |
| 5.1.7 | 5.3.3 | Context-aware output encoding prevents XSS. | Met | The desktop interface is built only from elements and text nodes, recorded replies render as inert Markdown (ADR-0067), and hostile text renders as text (`renders hostile arguments, tool names, and bidirectional marks as text` in `crates/omgcode-desktop/ui/tests/main_redesign.test.ts`; `security.test.ts`; `tauri_config_is_locked_down`). |
| 5.1.8 | 5.3.4 | Protection against database injection. | Met | The session index binds every value and quotes search terms (`hostile_search_text_never_errors_and_is_matched_literally` and `sql_metacharacters_in_titles_and_messages_are_stored_and_found_literally` in `crates/omgcode-core/tests/session_index.rs`). |
| 5.1.9 | 5.3.8 | Protection against OS command injection. | Met | Programs start with explicit paths and structured arguments, never a shell line (`a_run_is_confined_and_recorded_without_its_arguments` in `crates/omgcode-cli/tests/run_workflow.rs`). **Open with** refuses desktop entries that would put the path into shell code (`an_entry_that_would_put_the_path_into_shell_code_is_not_offered` and `a_path_with_shell_syntax_stays_one_literal_argument` in `crates/omgcode-platform/src/open_with/xdg/tests.rs`). Approval text escapes hostile command text (`hostile_command_text_is_escaped_and_cannot_add_lines` in `crates/omgcode-core/tests/approval_review.rs`). |
| 5.1.10 | 5.3.9 | Protection against local and remote file inclusion. | Met | OMGCode loads no code from paths or URLs at run time. File access goes through the anchored broker (`traversal_absolute_and_hard_link_paths_cannot_read_outside_data`), and skills grant nothing and run no script ([skills](skills.md)). |
| 5.2.1 | 12.2.1 | Uploads are limited to expected types and cannot be executed directly. | By design | OMGCode accepts no uploads over a network. Content that arrives as files (imported skills, fetched review files, web pages, update packages) is stored as data and never executed by OMGCode; an update package is saved only after its `SHA256SUMS` digest matches and is never opened (`a_download_with_another_digest_is_not_saved` in `crates/omgcode-core/src/update_check/tests.rs`). |

### 6 Configuration

| ID | ASVS | Requirement (summary) | Status | How OMGCode meets it, and evidence |
| --- | --- | --- | --- | --- |
| 6.1.1 | none | Only components without known exploitable vulnerabilities are used. | Met | The `Dependency audit` workflow (`.github/workflows/dependency-audit.yml`) checks `Cargo.lock` and `crates/omgcode-desktop/ui/package-lock.json` against the OSV database (RustSec and GitHub advisories) on every pull request, daily on `main`, and before every Testing build publishes, and fails on any advisory that is not a reviewed exception in `osv-scanner.toml`. Each exception names one advisory, gives the evidence that it is not exploitable in OMGCode, and expires within six months; an exploitable advisory with no fix is a gap or an owner-accepted exception here, never only a scanner entry ([repository checks](repository-checks.md#dependency-audit), ADR-0172). Dependencies are locked, install scripts are off (`.npmrc`), actions and the scanner are pinned, and CodeQL runs. A failing audit stops the Testing build from publishing; at merge it is enforced by review until the owner makes it a required check. Dependabot security updates are configured (`.github/dependabot.yml`). Making the audit a required check and turning on Dependabot are [owner duties](#owner-duties). |
| 6.2.1 | 14.3.2 | Debug modes are off in production. | Met | Tauri is built without its `devtools` feature (`crates/omgcode-desktop/Cargo.toml`), and a release build refuses navigation to the development server (`navigation_allowed` in `crates/omgcode-desktop/src/windows.rs` and its tests). Published builds are release builds ([repository checks](repository-checks.md#testing-build-workflow)). |
| 6.3.1 | 14.5.2 | The `Origin` header is not used for access decisions. | Met | Commands are authorized by the calling window's label, never by an `Origin` header (`authorize` in `crates/omgcode-desktop/src/policy.rs`). OMGCode serves no HTTP API. |
| 6.4.1 | 10.3.3 | Not susceptible to subdomain takeover. | Owner | OMGCode serves no domain. Downloads and the update check use fixed `github.com` addresses. Any DNS record for the project is an [owner duty](#owner-duties). |
| 6.5.1 | 7.1.1 | Credentials are never logged; session tokens only as irreversible hashes. | Met | Journals record digests, sizes, and opaque identifiers, never argument text, tokens, or keys ([session storage](session-storage.md)). Known tokens are redacted before recording or sending (`every_split_never_emits_the_token_and_matches_whole_text_redaction` in `crates/omgcode-app/src/secrets.rs`; `configured_credential_is_redacted_from_reply_journal_and_resumed_context` in `crates/omgcode-cli/tests/cli_workflow.rs`). `Secret` is redacted from `Debug` (`secrets_are_bounded_non_empty_and_redacted` in `crates/omgcode-platform/src/credentials/tests.rs`). A memory holding a known credential format is refused (`invalid_text_and_credentials_are_refused` in `crates/omgcode-core/src/memory/tests.rs`). |
| 6.6.1 | 8.2.3 | Browser storage is cleared at logout. | Met | The frontend uses no browser storage at all, and tests scan for it (`security.test.ts`; `uses no web storage` in `crates/omgcode-desktop/ui/tests/settings_sections.test.ts`). Sign-in tokens live only in protected OS storage (6.7.1). |
| 6.7.1 | 6.4.1 | Access tokens, API keys, and other secrets are stored securely. | Met | Secrets are stored only through `omgcode_platform::credentials`: DPAPI files with verified private DACLs on Windows and Secret Service items on Linux, with no plaintext fallback (`stored_files_hold_no_plaintext_and_opening_creates_nothing` and `a_credential_file_with_a_broadened_dacl_is_refused` in `crates/omgcode-platform/src/credentials/windows/tests.rs`; ADR-0042). Repository secrets such as `SONAR_TOKEN` are an [owner duty](#owner-duties). |

## Gaps

**No gap is open.** That is this project's own assessment, not an assessor's.

A newly found gap is listed here, with its requirement, what is missing, and
the fix that would close it. It stays open until a change fixes it and moves
its requirement's status. Under rule 4, it is fixed before further feature
work. Gap numbers are never reused, so the next one is G-7.

| Closed gap | Requirement | What was missing | Closed by |
| --- | --- | --- | --- |
| G-1 | 6.1.1 | No check of the lockfiles against a vulnerability database. | [ADR-0172](adr/0172-check-the-lockfiles-for-known-vulnerabilities-with-osv-scanner.md) |
| G-2 | 4.1.1 | No minimum TLS version on five clients. | [ADR-0176](adr/0176-start-every-http-client-from-one-builder-with-a-tls-1-2-floor.md) |
| G-3 | 4.1.1 | Plain HTTP on loopback model connections. | Not fixed: accepted by the owner as [E-1](#accepted-exceptions) |
| G-4 | 4.1.2 | No test that certificate verification stays on. | [ADR-0176](adr/0176-start-every-http-client-from-one-builder-with-a-tls-1-2-floor.md) |
| G-5 | 4.1.1 | A registry credential could cross plain HTTP, and a plain-HTTP package origin could be the name `localhost`. | [ADR-0178](adr/0178-send-no-registry-credential-over-plain-http.md) |
| G-6 | 5.1.2 (project rule) | The review host client followed redirects within its origin, with the token. | [ADR-0177](adr/0177-follow-no-review-host-redirect.md) |

Evidence limits that are not CASA gaps: the desktop crate's tests run only in
CI, several Windows paths have not run on a real Windows host, and no hosted
provider was exercised with a real key. The owning guides record each limit.

## Accepted exceptions

An accepted exception is a place where OMGCode knowingly falls short of a
requirement's wording because the owner decided so, with the reason and the
remaining risk recorded. Only the owner can add or widen one, through an ADR.
An exception does not raise its requirement's status.

| Exception | Requirement | What is accepted | Reason | Remaining risk | Bounds |
| --- | --- | --- | --- | --- | --- |
| E-1 | 4.1.1 | `lm_studio` and `ollama_local` connections use plain HTTP to a literal loopback address, including an API key bound to an `lm_studio` profile (ADR-0047). Recorded as gap G-3 until the owner accepted it ([ADR-0171](adr/0171-adopt-casa-as-the-security-minimum.md)). | Loopback traffic never leaves the host, and the local model servers OMGCode supports serve plain HTTP by default. Requiring TLS would stop those connections without protecting traffic on a network. | Another local process that binds the port before the model server can read the requests, including the key and workspace content. A process running as the operator can already read the operator's files. | Literal loopback addresses only (`rejects_destinations_outside_literal_loopback_http_before_connecting` in `crates/omgcode-core/tests/local_provider.rs`), and every hosted kind stays HTTPS-only (`https_only` in `crates/omgcode-core/src/provider.rs`). Plain HTTP to any other address, a name that resolves elsewhere, or a hosted kind is a new gap, not part of this exception. |

## Observations outside CASA

These are not CASA failures. They are recorded so that nothing is hidden.

- **O-1.** Removing a GitHub sign-in deletes its local tokens but cannot
  revoke the grant at GitHub; the `settings` window links GitHub's revocation
  page (ADR-0148). A token typed for a review host stays valid at the host
  until the operator revokes it there.
- **O-2.** A workspace's own preferences and tool limits change without a
  native confirmation (ADR-0115), unlike other changes that widen access.
- **O-3.** The model command tool runs programs the model chooses. That is
  the product's purpose; it runs only confined and under the workspace's
  preferences and approvals ([execution](execution.md)).

## Owner duties

These are met by how the project's accounts are run, not by code. The owner
confirms them; this repository cannot show them.

- Multi-factor authentication for every GitHub organization and SonarQube
  Cloud administrator (relates to 3.3.1).
- Repository secrets such as `SONAR_TOKEN` stay in GitHub's secret stores
  with an expiry and least scope ([repository checks](repository-checks.md#sonarqube-cloud))
  (relates to 6.7.1).
- No dangling DNS record for any project domain (6.4.1).
- Dependabot alerts and Dependabot security updates are on for the
  repository, so a known advisory raises an alert and a fix pull request
  between audit runs ([repository checks](repository-checks.md#dependency-audit))
  (relates to 6.1.1). Both were off on 2026-12-21.
- The dependency audit's `Known vulnerabilities in the lockfiles` check is a
  required status check in the `main` ruleset, so a pull request whose
  audit fails cannot merge ([repository checks](repository-checks.md#main-branch))
  (relates to 6.1.1). On 2026-12-21 the ruleset required no status check.
- The `main` ruleset stays pull-request-only with no bypass actor
  ([repository checks](repository-checks.md#main-branch)).

## Code map

The areas below touch the listed requirements. A change in an area must
re-check those rows. Paths are prefixes.

| Area | Requirements |
| --- | --- |
| `crates/omgcode-desktop/src`, `capabilities`, `tauri.conf.json`, `Cargo.toml` | 2.4.1, 3.1.1, 3.1.2, 3.1.3, 3.1.5, 3.1.6, 5.1.3, 5.1.7, 6.2.1, 6.3.1 |
| `crates/omgcode-desktop/ui` | 3.1.2, 5.1.3, 5.1.7, 6.6.1 |
| `crates/omgcode-app/src/desktop` | 2.4.1, 3.1.1, 3.1.2, 3.1.3, 3.1.4 |
| `crates/omgcode-core/src/provider` | 1.2.1, 2.1.1, 2.2.1, 2.3.4, 3.1.5, 3.2.1, 3.2.2, 4.1.1, 4.1.2, 4.1.3, 5.1.1, 5.1.2, 5.1.5, 6.7.1 |
| `crates/omgcode-core/src/web_fetch` | 4.1.1, 4.1.2, 5.1.2, 5.1.5, 5.1.6 |
| `crates/omgcode-core/src/review_host`, `review` | 2.1.1, 4.1.1, 4.1.2, 5.1.2, 5.1.5, 5.2.1, 6.7.1 |
| `crates/omgcode-core/src/packages`, `control/package` | 2.1.1, 3.1.3, 4.1.1, 4.1.2, 5.1.2 |
| `crates/omgcode-core/src/update_check` | 4.1.1, 4.1.2, 5.1.2, 5.2.1 |
| `crates/omgcode-core/src/http_client`, `test_support/untrusted_tls`, `clippy.toml` | 4.1.1, 4.1.2 |
| `crates/omgcode-core/src/control`, `policy` | 2.4.1, 3.1.1, 3.1.2, 3.1.3 |
| `crates/omgcode-core/src/turn`, `files`, `workspace*`, `crates/omgcode-platform/src/broker` | 3.1.4, 5.1.10 |
| `crates/omgcode-core/src/run`, `crates/omgcode-platform/src/process`, `open_with` | 3.1.3, 5.1.3, 5.1.9 |
| `crates/omgcode-core/src/git_*`, `session_worktree`, `source_control` | 5.1.9, 5.1.10, 6.5.1, 6.7.1 |
| `crates/omgcode-core/src/session_index` | 5.1.8 |
| `crates/omgcode-core/src/session`, `action_journal`, `run_journal`, `crates/omgcode-app/src/secrets.rs` | 6.5.1 |
| `crates/omgcode-cli` | 2.1.1, 3.1.3, 3.2.1, 3.2.2, 4.1.1, 4.1.2, 5.1.2, 5.1.5, 5.1.9, 6.5.1, 6.7.1 |
| `crates/omgcode-core/src/memory`, `skills`, `prompt.rs`, `project_instructions.rs` | 5.1.4, 5.1.10, 5.2.1, 6.5.1 |
| `crates/omgcode-platform/src/credentials`, `private_store` | 6.5.1, 6.7.1 |
| `Cargo.toml`, `Cargo.lock`, `package.json`, `package-lock.json`, `.npmrc`, `osv-scanner.toml` | 4.1.1, 4.1.2, 4.1.3, 6.1.1, 6.2.1 |
| `.github`, `packaging` | 6.1.1, 6.2.1, owner duties |
| `docs`, `AGENTS.md`, `prompts` | Any requirement whose evidence or rule they describe |

A new area, or a new surface in an existing one, gets a row in the same
change.

## Checking a change

Before raising a pull request:

1. Find the change's areas in the [code map](#code-map) and list the
   requirements they touch.
2. For each one, confirm that the change keeps its status and its evidence,
   and that no rule in [Rules for every change](#rules-for-every-change) is
   broken. Run the named tests where the change touches them.
3. Update this guide in the same change when evidence moves, a status
   improves, a gap is found, or a new area or surface needs a code-map row.
4. Fill in the pull request's **CASA requirements** section: each requirement
   and how it still holds, or why the change touches none.

## Source and licence

This guide summarises the
[App Defense Alliance CASA Specification](https://github.com/appdefensealliance/ASA-WG/blob/main/CASA/CASA%20Specification.md)
and the
[CASA Testing Guide](https://github.com/appdefensealliance/ASA-WG/blob/main/CASA/CASA%20Test%20Guide.md),
version 2.1.1 of 2026-06-03, by the App Defense Alliance, licensed under
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The summaries
are this project's own words, not the specification's text. The
specification's requirements derive from the
[OWASP Application Security Verification Standard](https://github.com/OWASP/ASVS)
4.0.3. Check the specification itself before relying on a summary, and record
a newer CASA version here, with its changes, before adopting it.
