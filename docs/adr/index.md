# Architecture decision register

Record decisions whose rationale could otherwise be lost: a constraint,
a rejected plausible alternative, or a convention future code must follow.

Use the [template](template.md). Each record must include status and date.
Choose the next number above every existing record; never reuse a number,
renumber a record, or delete one to conceal a changed decision. Add each record
to this register in the same change.

Mark a changed decision superseded and link the replacing record. Update its
owning guide in the same change. A short-lived implementation detail with no
meaningful alternative does not need an ADR.

| Record | Status | Date |
| --- | --- | --- |
| [0000: Record architecture decisions](0000-record-architecture-decisions.md) | Accepted | 2026-11-08 |
| [0001: Adapt contributor rules to Rust](0001-adapt-contributor-rules-to-rust.md) | Accepted | 2026-11-08 |
| [0002: Require subscription authentication](0002-require-subscription-authentication.md) | Accepted | 2026-11-08 |
| [0003: Use scoped development toolchain profiles](0003-use-scoped-development-toolchain-profiles.md) | Accepted | 2026-11-08 |
| [0004: Require pull requests and repository analysis](0004-require-pull-requests-and-repository-analysis.md) | Accepted | 2026-11-08 |
| [0005: Keep agent context subordinate to runtime policy](0005-keep-agent-context-subordinate-to-runtime-policy.md) | Accepted | 2026-11-08 |
| [0006: Mediate MCP through core-owned clients](0006-mediate-mcp-through-core-owned-clients.md) | Accepted | 2026-11-08 |
| [0007: Store session journals as dated JSONL](0007-store-session-journals-as-dated-jsonl.md) | Accepted | 2026-11-08 |
| [0008: Compile the base prompt and separate user preferences](0008-compile-the-base-prompt-and-separate-user-preferences.md) | Accepted | 2026-11-08 |
| [0009: Require user-selected project and global memories](0009-require-user-selected-project-and-global-memories.md) | Accepted | 2026-11-08 |
| [0010: Build a local chat core before execution](0010-build-a-local-chat-core-before-execution.md) | Accepted | 2026-11-08 |
| [0011: Reserve terminal journal capacity](0011-reserve-terminal-journal-capacity.md) | Accepted | 2026-11-08 |
| [0012: Separate workspace settings from execution authority](0012-separate-workspace-settings-from-execution-authority.md) | Accepted | 2026-11-08 |
| [0013: Enforce file access with native handles and exclusive creation](0013-enforce-file-access-with-native-handles-and-exclusive-creation.md) | Accepted | 2026-11-08 |
| [0014: Use the renamed application namespace without automatic migration](0014-use-the-renamed-application-namespace-without-automatic-migration.md) | Superseded by ADR-0020 | 2026-11-09 |
| [0015: Archive operation logs without consuming settings capacity](0015-archive-operation-logs-without-consuming-settings-capacity.md) | Accepted | 2026-11-09 |
| [0016: Add a session-owned tool runtime with session schema v2](0016-add-a-session-owned-tool-runtime-with-schema-v2.md) | Accepted | 2026-11-09 |
| [0017: Preview edits before enabling replacement](0017-preview-edits-before-enabling-replacement.md) | Accepted | 2026-11-09 |
| [0018: Define checkpointed replacement before enabling overwrites](0018-define-checkpointed-replacement-before-enabling-overwrites.md) | Accepted | 2026-11-09 |
| [0019: Validate replacement records before native storage](0019-validate-replacement-records-before-native-storage.md) | Accepted | 2026-11-09 |
| [0020: Rename the project to OMGCode](0020-rename-the-project-to-omgcode.md) | Accepted | 2026-11-10 |
| [0021: Store checkpoints with native private handles](0021-store-checkpoints-with-native-private-handles.md) | Accepted | 2026-11-10 |
| [0022: Publish one verified stage on Linux ext4](0022-publish-one-verified-stage-on-linux-ext4.md) | Accepted; amended by ADR-0069 and ADR-0156 | 2026-11-10 |
| [0023: Store Windows checkpoints with verified ACLs](0023-store-windows-checkpoints-with-verified-acls.md) | Accepted; amended by ADR-0069 and ADR-0070 | 2026-11-11 |
| [0024: Publish one verified stage on Windows NTFS](0024-publish-one-verified-stage-on-windows-ntfs.md) | Accepted; amended by ADR-0069 | 2026-11-11 |
| [0025: Restore and delete checkpoints explicitly](0025-restore-and-delete-checkpoints-explicitly.md) | Accepted | 2026-11-11 |
| [0026: Offer read/list tools through a workspace preference](0026-offer-read-list-tools-through-a-workspace-preference.md) | Accepted | 2026-11-11 |
| [0027: Confine execution with native primitives, starting with a process-tree core](0027-confine-execution-with-native-primitives-starting-with-a-process-tree-core.md) | Accepted | 2026-11-11 |
| [0028: Confine Linux runs with Landlock and a socket filter](0028-confine-linux-runs-with-landlock-and-a-socket-filter.md) | Accepted | 2026-11-11 |
| [0029: Confine Windows runs in a workspace AppContainer with recorded grants](0029-confine-windows-runs-in-a-workspace-appcontainer-with-recorded-grants.md) | Accepted; amended by ADR-0069 | 2026-11-11 |
| [0030: Run trusted commands through recorded toolchain profiles](0030-run-trusted-commands-through-recorded-toolchain-profiles.md) | Accepted | 2026-11-11 |
| [0031: Limit whole run trees with job objects and delegated cgroups](0031-limit-whole-run-trees-with-job-objects-and-delegated-cgroups.md) | Accepted | 2026-11-12 |
| [0032: Allow outbound network for trusted runs through task_network](0032-allow-outbound-network-for-trusted-runs-through-task-network.md) | Accepted | 2026-11-13 |
| [0033: Bound run disk growth by sampling writable roots](0033-bound-run-disk-growth-by-sampling-writable-roots.md) | Accepted | 2026-11-13 |
| [0034: Gate package networking behind enforceable destination control](0034-gate-package-networking-behind-enforceable-destination-control.md) | Accepted | 2026-11-13 |
| [0035: Fetch packages through a trusted allowlisted cache](0035-fetch-packages-through-a-trusted-allowlisted-cache.md) | Accepted | 2026-11-13 |
| [0036: Expose the package fetch cache read-only to Linux runs](0036-expose-the-package-fetch-cache-read-only-to-linux-runs.md) | Superseded by ADR-0037 | 2026-11-14 |
| [0037: Use a per-workspace cache root and a scoped Windows grant](0037-use-a-per-workspace-cache-root-and-a-scoped-windows-grant.md) | Accepted | 2026-11-14 |
| [0038: Record provider profiles without credentials](0038-record-provider-profiles-without-credentials.md) | Accepted | 2026-11-14 |
| [0039: Gate future model tools with bound, single-use approval records](0039-gate-future-model-tools-with-bound-single-use-approval-records.md) | Accepted; amended by ADR-0140 | 2026-11-14 |
| [0040: Gate the model command tool with approvals and the trusted runner](0040-gate-the-model-command-tool-with-approvals-and-the-trusted-runner.md) | Accepted | 2026-11-14 |
| [0041: Compact active context with readable summaries](0041-compact-active-context-with-readable-summaries.md) | Accepted; amended by ADR-0157 | 2026-11-15 |
| [0042: Store provider credentials in protected OS storage](0042-store-provider-credentials-in-protected-os-storage.md) | Accepted; amended by ADR-0175 | 2026-11-15 |
| [0043: Gate the model file edit tool with approvals and checkpointed apply](0043-gate-the-model-file-edit-tool-with-approvals-and-checkpointed-apply.md) | Accepted; amended by ADR-0099 | 2026-11-16 |
| [0044: Observe journals without the writer lock and index them in SQLite](0044-observe-journals-without-the-writer-lock-and-index-them-in-sqlite.md) | Accepted | 2026-11-16 |
| [0045: Build the desktop shell on Tauri with a narrow command surface](0045-build-the-desktop-shell-on-tauri-with-a-narrow-command-surface.md) | Accepted | 2026-11-16 |
| [0046: Decide model tool approvals in an isolated desktop window](0046-decide-model-tool-approvals-in-an-isolated-desktop-window.md) | Accepted | 2026-11-16 |
| [0047: Read the local provider token from the credential store](0047-read-the-local-provider-token-from-the-credential-store.md) | Accepted; amended by ADR-0048 | 2026-11-16 |
| [0048: Bind a stored credential to its profile's endpoint](0048-bind-a-stored-credential-to-its-profile-endpoint.md) | Accepted | 2026-11-16 |
| [0049: Stream local model replies and push chat events to the main window](0049-stream-local-model-replies-and-push-chat-events.md) | Accepted | 2026-11-16 |
| [0050: Interrupt a streamed model request when a turn is cancelled](0050-interrupt-a-streamed-model-request-on-cancellation.md) | Accepted; amended by ADR-0051 | 2026-11-16 |
| [0051: Cancel every model request and let an interrupt cancel a CLI turn](0051-cancel-every-model-request-and-interrupt-cli-turns.md) | Accepted | 2026-11-17 |
| [0052: Publish rolling testing builds from main](0052-publish-rolling-testing-builds-from-main.md) | Accepted; amended by ADR-0058; extended by ADR-0151 | 2026-11-17 |
| [0053: Compact the checkpoint ledger in place](0053-compact-the-checkpoint-ledger-in-place.md) | Accepted; amended by ADR-0070 | 2026-11-17 |
| [0054: Add multi-edit and create model file tools](0054-add-multi-edit-and-create-model-file-tools.md) | Accepted, amended by ADR-0079 and ADR-0099 | 2026-11-17 |
| [0055: Add checkpointed delete and no-replace rename model tools](0055-add-checkpointed-delete-and-no-replace-rename-model-tools.md) | Accepted | 2026-11-17 |
| [0056: Send registry credentials to one declared origin](0056-send-registry-credentials-to-one-declared-origin.md) | Accepted | 2026-11-17 |
| [0057: Import skills into a private registry and load them on explicit selection](0057-import-skills-into-a-private-registry-and-load-them-on-explicit-selection.md) | Accepted, amended by ADR-0082 | 2026-11-18 |
| [0058: Stage the latest release as a draft before the swap](0058-stage-the-latest-release-as-a-draft-before-the-swap.md) | Accepted | 2026-11-18 |
| [0059: Configure trusted settings in an isolated desktop settings window](0059-configure-trusted-settings-in-an-isolated-desktop-settings-window.md) | Accepted, amended by ADR-0080, ADR-0082, ADR-0088, and ADR-0183 | 2026-11-18 |
| [0060: Change workspace settings from the desktop with native dialogs](0060-change-workspace-settings-from-the-desktop-with-native-dialogs.md) | Accepted, amended by ADR-0081 and ADR-0088 | 2026-11-19 |
| [0061: Check every recorded settings state in run watchers](0061-check-every-recorded-settings-state-in-run-watchers.md) | Accepted | 2026-11-19 |
| [0062: Send the desktop message on Enter as a saved chat preference](0062-send-the-desktop-message-on-enter-as-a-saved-chat-preference.md) | Accepted | 2026-11-19 |
| [0063: Deny, prompt, or allow each preference, wait for approvals in the turn, and journal model actions](0063-deny-prompt-or-allow-each-preference-wait-for-approvals-in-the-turn-and-journal-model-actions.md) | Accepted; amended by ADR-0098 and ADR-0099 | 2026-11-19 |
| [0064: Choose the model connection in settings and add Ollama Local](0064-choose-the-model-connection-in-settings-and-add-ollama-local.md) | Accepted, amended by ADR-0084 | 2026-11-19 |
| [0065: Redesign the desktop windows with one dark theme and split layouts](0065-redesign-the-desktop-windows-with-one-dark-theme-and-split-layouts.md) | Accepted; amended by ADR-0095, ADR-0112, ADR-0136, and ADR-0137 | 2026-11-19 |
| [0066: Choose the chat model from the local server's model list](0066-choose-the-chat-model-from-the-local-servers-model-list.md) | Accepted | 2026-11-19 |
| [0067: Render recorded replies as inert Markdown](0067-render-recorded-replies-as-inert-markdown.md) | Accepted | 2026-11-20 |
| [0068: Name replies by model and copy them as Markdown, text, or an image](0068-name-replies-by-model-and-copy-them-as-markdown-text-or-image.md) | Accepted, amended by ADR-0080, ADR-0117, and ADR-0137 | 2026-11-20 |
| [0069: Allow ReFS, btrfs, XFS, tmpfs, and ZFS for trusted apply](0069-allow-refs-btrfs-xfs-tmpfs-and-zfs-for-trusted-apply.md) | Accepted; amended by ADR-0156 | 2026-11-20 |
| [0070: Keep checkpoints in a protected per-workspace `.OMGCode` folder](0070-keep-checkpoints-in-a-protected-per-workspace-omgcode-folder.md) | Accepted | 2026-11-20 |
| [0071: Choose the provider and model per session and add Ollama Cloud](0071-choose-the-provider-and-model-per-session-and-add-ollama-cloud.md) | Accepted, amended by ADR-0080, ADR-0084, ADR-0089, and ADR-0092 | 2026-11-20 |
| [0072: Resize and collapse the main window panels and follow the transcript end](0072-resize-and-collapse-the-main-window-panels-and-follow-the-transcript-end.md) | Accepted, amended by ADR-0083, ADR-0101, and ADR-0160 | 2026-11-20 |
| [0073: Remove extra data folder grants after operator confirmation](0073-remove-extra-data-folder-grants-after-operator-confirmation.md) | Accepted | 2026-11-20 |
| [0074: Give chat bubbles a shared width](0074-give-chat-bubbles-a-shared-width.md) | Accepted | 2026-11-23 |
| [0075: Budget model requests for sequential tool calls](0075-budget-model-requests-for-sequential-tool-calls.md) | Accepted, amended by ADR-0076 and ADR-0077 | 2026-11-23 |
| [0076: Configure the tool-call budget per turn](0076-configure-the-tool-call-budget-per-turn.md) | Accepted, amended by ADR-0080 | 2026-11-23 |
| [0077: Configure the tool-enabled turn timeout](0077-configure-the-tool-enabled-turn-timeout.md) | Accepted, amended by ADR-0080 and ADR-0112 | 2026-11-23 |
| [0078: Skip Windows local ports held in TIME_WAIT](0078-skip-windows-local-ports-held-in-time-wait.md) | Accepted | 2026-11-23 |
| [0079: Add a model tool that creates one directory](0079-add-a-model-tool-that-creates-one-directory.md) | Accepted | 2026-11-23 |
| [0080: Move chat budgets to settings and add workspace instructions](0080-move-chat-budgets-to-settings-and-add-workspace-instructions.md) | Accepted, amended by ADR-0081 and ADR-0136 | 2026-11-23 |
| [0081: Unregister a workspace](0081-unregister-a-workspace.md) | Accepted | 2026-11-24 |
| [0082: Manage skills in the settings window](0082-manage-skills-in-the-settings-window.md) | Accepted, amended by ADR-0088 | 2026-11-23 |
| [0083: Show a names-only workspace file tree in the right-hand panel](0083-show-a-names-only-workspace-file-tree-in-the-right-panel.md) | Accepted | 2026-11-23 |
| [0084: Drop the status bar connection choice](0084-drop-the-status-bar-connection-choice.md) | Accepted, amended by ADR-0089 | 2026-11-23 |
| [0085: Read Git status with gix without running programs](0085-read-git-status-with-gix-without-running-programs.md) | Accepted | 2026-11-24 |
| [0086: Show the session's subprocesses in the main window](0086-show-the-sessions-subprocesses-in-the-main-window.md) | Accepted | 2026-11-24 |
| [0087: Show a per-part context estimate for the open session](0087-show-a-per-part-context-estimate-for-the-open-session.md) | Accepted; amended by ADR-0102 | 2026-11-24 |
| [0088: Change execution settings in the settings window](0088-change-execution-settings-in-the-settings-window.md) | Accepted, amended by ADR-0104 | 2026-11-24 |
| [0089: Choose the provider and model in the side panel footer](0089-choose-the-provider-and-model-in-the-side-panel-footer.md) | Accepted; amended by ADR-0102 | 2026-11-24 |
| [0090: Set every file-write tool limit at once](0090-set-every-file-write-tool-limit-at-once.md) | Accepted | 2026-11-24 |
| [0091: Compact automatically at 400K by default in the desktop](0091-compact-automatically-at-400k-by-default-in-the-desktop.md) | Accepted | 2026-11-24 |
| [0092: Add hosted providers and an OpenAI-compatible connection](0092-add-hosted-providers-and-an-openai-compatible-connection.md) | Accepted | 2026-11-24 |
| [0093: Sign in with ChatGPT and use the plan through the Responses API](0093-sign-in-with-chatgpt-and-use-the-plan-through-the-responses-api.md) | Accepted; amended by ADR-0094, ADR-0096, and ADR-0097 | 2026-11-24 |
| [0094: Open the sign-in page through the shell URL association](0094-open-the-sign-in-page-through-the-shell-url-association.md) | Accepted | 2026-11-24 |
| [0095: Use the OMG Software palette and OMGCode icons in the desktop](0095-use-the-omg-software-palette-and-omgcode-icons-in-the-desktop.md) | Accepted | 2026-11-24 |
| [0096: Accept a plan-route stream without a Content-Type](0096-accept-a-plan-route-stream-without-a-content-type.md) | Accepted; amended by ADR-0097 | 2026-11-24 |
| [0097: Send a tool result as its call and output on the plan route](0097-send-a-tool-result-as-its-call-and-output-on-the-plan-route.md) | Accepted; amended by ADR-0099 | 2026-11-24 |
| [0098: Add a model web fetch tool behind a host allowlist](0098-add-a-model-web-fetch-tool-behind-a-host-allowlist.md) | Accepted; amended by ADR-0110 | 2026-11-25 |
| [0099: Recover from rejected tool calls and raise write-tool argument limits](0099-recover-from-rejected-tool-calls-and-raise-write-tool-argument-limits.md) | Accepted | 2026-11-25 |
| [0100: List the recorded toolchain profiles in the command tool](0100-list-the-recorded-toolchain-profiles-in-the-command-tool.md) | Accepted | 2026-11-26 |
| [0101: Make every section divider movable](0101-make-every-section-divider-movable.md) | Accepted | 2026-11-26 |
| [0102: Choose a reasoning effort per session](0102-choose-a-reasoning-effort-per-session.md) | Accepted, amended by ADR-0108 | 2026-11-26 |
| [0103: Generate toolchain profiles from installed toolchains](0103-generate-toolchain-profiles-from-installed-toolchains.md) | Accepted | 2026-11-26 |
| [0104: Grant the workspace folder read-write without a folder dialog](0104-grant-the-workspace-folder-read-write-without-a-folder-dialog.md) | Accepted | 2026-11-26 |
| [0105: Show the approvals window when a turn starts waiting](0105-show-the-approvals-window-when-a-turn-starts-waiting.md) | Accepted | 2026-11-26 |
| [0106: Name the ungranted run path by its role](0106-name-the-ungranted-run-path-by-its-role.md) | Accepted | 2026-11-26 |
| [0107: Assign toolchain profiles to workspaces and grant on assignment](0107-assign-toolchain-profiles-to-workspaces-and-grant-on-assignment.md) | Accepted | 2026-11-27 |
| [0108: Report a refused reasoning effort by name](0108-report-a-refused-reasoning-effort-by-name.md) | Accepted | 2026-11-27 |
| [0109: Drive the signed-in Claude Code CLI as a model connection](0109-drive-the-signed-in-claude-code-cli-as-a-model-connection.md) | Accepted | 2026-11-28 |
| [0110: Allow a web host from a fetch approval and list 100 hosts](0110-allow-a-web-host-from-a-fetch-approval-and-list-100-hosts.md) | Accepted | 2026-11-28 |
| [0111: Choose and chat through a Claude Code connection in the desktop](0111-choose-and-chat-through-a-claude-code-connection-in-the-desktop.md) | Accepted | 2026-11-28 |
| [0112: Group tool calls in a closed card and default the turn timeout to 300 seconds](0112-group-tool-calls-in-a-closed-card-and-default-the-turn-timeout-to-300-seconds.md) | Accepted, amended by ADR-0116 and ADR-0129 | 2026-11-29 |
| [0113: Add critical review, code, and reporting rules to the base prompt](0113-add-critical-review-code-and-reporting-rules-to-the-base-prompt.md) | Accepted | 2026-11-29 |
| [0114: Read large files in slices](0114-read-large-files-in-slices.md) | Accepted | 2026-11-29 |
| [0115: Apply workspace preference changes without a confirmation](0115-apply-workspace-preference-changes-without-a-confirmation.md) | Accepted | 2026-11-29 |
| [0116: Put each tool call and its output in its own card inside the tool card](0116-put-each-tool-call-and-its-output-in-its-own-card-inside-the-tool-card.md) | Accepted | 2026-11-29 |
| [0117: Copy a prompt or a tool call as Markdown, text, or an image](0117-copy-a-prompt-or-a-tool-call-as-markdown-text-or-an-image.md) | Accepted; amended by ADR-0137 | 2026-11-29 |
| [0118: Grant a workspace access to folders outside it](0118-grant-a-workspace-access-to-folders-outside-it.md) | Accepted | 2026-11-29 |
| [0119: Set default permissions for new workspaces](0119-set-default-permissions-for-new-workspaces.md) | Accepted, amended by ADR-0129 | 2026-11-29 |
| [0120: Choose the model connection when creating a desktop session](0120-choose-the-model-connection-when-creating-a-desktop-session.md) | Accepted | 2026-11-29 |
| [0121: Show recorded session token usage](0121-show-recorded-session-token-usage.md) | Accepted | 2026-11-29 |
| [0122: Add Git to the generated toolchain profiles](0122-add-git-to-the-generated-toolchain-profiles.md) | Accepted | 2026-11-30 |
| [0123: Explain a compaction trigger that the context size holds down](0123-explain-a-compaction-trigger-that-the-context-size-holds-down.md) | Accepted | 2026-11-30 |
| [0124: Add an operator terminal to the desktop Terminal tab](0124-add-an-operator-terminal-to-the-desktop-terminal-tab.md) | Accepted | 2026-11-30 |
| [0125: Send the workspace's AGENTS.md as request-only project instructions](0125-send-the-workspaces-agents-md-as-request-only-project-instructions.md) | Accepted | 2026-11-30 |
| [0126: Cap the context size at 2,000,000 tokens](0126-cap-the-context-size-at-2-million-tokens.md) | Accepted | 2026-11-30 |
| [0127: Show the ChatGPT sign-in address so it can be pasted into a browser](0127-show-the-chatgpt-sign-in-address-so-it-can-be-pasted-into-a-browser.md) | Accepted | 2026-11-30 |
| [0128: Show a private data folder failure in a red banner with a repair button](0128-show-a-private-data-folder-failure-in-a-red-banner-with-a-repair-button.md) | Accepted | 2026-11-30 |
| [0129: Raise the chat budget defaults and start new workspaces with model tools on](0129-raise-the-chat-budget-defaults-and-start-new-workspaces-with-model-tools-on.md) | Accepted | 2026-12-01 |
| [0130: Return to a running session and start a session from a workspace row](0130-return-to-a-running-session-and-start-a-session-from-a-workspace-row.md) | Accepted | 2026-12-01 |
| [0131: Record a long assistant reply as consecutive messages](0131-record-a-long-assistant-reply-as-consecutive-messages.md) | Accepted | 2026-12-01 |
| [0132: Shorten an over-long compaction summary once and name each compaction failure](0132-shorten-an-over-long-compaction-summary-once-and-name-each-compaction-failure.md) | Accepted | 2026-12-01 |
| [0133: Read Git history for the model in a confined worker](0133-read-git-history-for-the-model-in-a-confined-worker.md) | Accepted; amended by ADR-0139 | 2026-12-01 |
| [0134: Write Git changes for the model behind a Git preference](0134-write-git-changes-for-the-model-behind-a-git-preference.md) | Accepted | 2026-12-02 |
| [0135: Bind Linux Landlock rules to the checked folders](0135-bind-linux-landlock-rules-to-the-checked-folders.md) | Accepted | 2026-12-02 |
| [0136: Group the settings window into six pages of cards](0136-group-the-settings-window-into-six-pages-of-cards.md) | Accepted; extended by ADR-0137 | 2026-12-02 |
| [0137: Use the Cards design in the main and approvals windows](0137-use-the-cards-design-in-the-main-and-approvals-windows.md) | Accepted | 2026-12-02 |
| [0138: Add the GitHub CLI to the generated toolchain profiles](0138-add-the-github-cli-to-the-generated-toolchain-profiles.md) | Accepted | 2026-12-02 |
| [0139: Show why the Git tools are not offered and grant the worker's folder](0139-show-why-the-git-tools-are-not-offered-and-grant-the-worker-folder.md) | Accepted; amended by ADR-0181 | 2026-12-02 |
| [0140: Keep approval records in their own rotating journal](0140-keep-approval-records-in-their-own-rotating-journal.md) | Accepted | 2026-12-02 |
| [0141: Review pull requests from registered hosts in an isolated review folder](0141-review-pull-requests-from-registered-hosts-in-an-isolated-review-folder.md) | Accepted | 2026-12-03 |
| [0142: Record a skill's purpose and bind one review skill to a session](0142-record-a-skills-purpose-and-bind-one-review-skill-to-a-session.md) | Accepted | 2026-12-03 |
| [0143: Record review hosts with a token each and an HTTPS client for their REST origin](0143-record-review-hosts-with-a-token-each-and-an-https-client-for-their-rest-origin.md) | Accepted; amended by ADR-0177 | 2026-12-03 |
| [0144: Fetch reviews from GitHub into isolated review folders and run review sessions](0144-fetch-reviews-from-github-into-isolated-review-folders-and-run-review-sessions.md) | Accepted | 2026-12-04 |
| [0145: Fetch reviews from GitLab, Azure DevOps, and Bitbucket](0145-fetch-reviews-from-gitlab-azure-devops-and-bitbucket.md) | Accepted; amended by ADR-0177 | 2026-12-04 |
| [0146: Say why a review could not reach its pull request, and show how to create a token](0146-say-why-a-review-could-not-reach-its-pull-request-and-show-how-to-create-a-token.md) | Accepted | 2026-12-05 |
| [0147: Give a bound gh profile a GitHub review host's token](0147-give-a-bound-gh-profile-a-github-review-hosts-token.md) | Accepted | 2026-12-05 |
| [0148: Sign a GitHub review host in through the OAuth device flow](0148-sign-a-github-review-host-in-through-the-oauth-device-flow.md) | Accepted | 2026-12-07 |
| [0149: Sign source control accounts in through Git Credential Manager and give validated git and gh runs a workspace's accounts](0149-sign-source-control-accounts-in-through-git-credential-manager-and-give-validated-git-and-gh-runs-a-workspaces-accounts.md) | Accepted; amended by ADR-0181, ADR-0183 | 2026-12-09 |
| [0150: Configure the chat completion timeout and default tool calls to 500](0150-configure-the-chat-completion-timeout-and-default-tool-calls-to-500.md) | Accepted | 2026-12-14 |
| [0151: Publish Linux distribution packages in the latest release](0151-publish-linux-distribution-packages-in-the-latest-release.md) | Accepted | 2026-12-14 |
| [0152: Guide a first run through setup in the settings window](0152-guide-a-first-run-through-setup-in-the-settings-window.md) | Accepted | 2026-12-14 |
| [0153: Prepare the Linux desktop's cgroup before it starts any child](0153-prepare-the-linux-desktops-cgroup-before-it-starts-any-child.md) | Accepted | 2026-12-14 |
| [0154: Propose a Rust installed without rustup](0154-propose-a-rust-installed-without-rustup.md) | Accepted | 2026-12-14 |
| [0155: View a workspace file and open it with an installed application](0155-view-a-workspace-file-and-open-it-with-an-installed-application.md) | Accepted; amended by ADR-0159, extended by ADR-0160 | 2026-12-14 |
| [0156: Keep a file's SELinux label through checkpointed apply](0156-keep-a-files-selinux-label-through-checkpointed-apply.md) | Accepted | 2026-12-14 |
| [0157: Compact the latest turn before a turn and ask for the summary last](0157-compact-the-latest-turn-before-a-turn-and-ask-for-the-summary-last.md) | Accepted | 2026-12-15 |
| [0158: Check every repository Git could use for a credentialed run](0158-check-every-repository-git-could-use-for-a-credentialed-run.md) | Accepted | 2026-12-15 |
| [0159: Refuse desktop entries that put the file path into shell code](0159-refuse-desktop-entries-that-put-the-file-path-into-shell-code.md) | Accepted | 2026-12-15 |
| [0160: Diff a changed file against HEAD, wrap viewer lines, and widen the side panel](0160-diff-a-changed-file-against-head-wrap-viewer-lines-and-widen-the-side-panel.md) | Accepted | 2026-12-15 |
| [0161: Read the Secret Service before opening a session](0161-read-the-secret-service-before-opening-a-session.md) | Accepted | 2026-12-15 |
| [0162: Check GitHub for a newer version and download it for the operator to install](0162-check-github-for-a-newer-version-and-download-it-for-the-operator-to-install.md) | Accepted | 2026-12-15 |
| [0163: Name the GTK program after the application identifier](0163-name-the-gtk-program-after-the-application-identifier.md) | Accepted | 2026-12-15 |
| [0164: Create a Git worktree for each session under a worktree root](0164-create-a-git-worktree-for-each-session-under-a-worktree-root.md) | Accepted; amends ADR-0149; amended by ADR-0183 | 2026-12-15 |
| [0165: Accept an empty alternates file](0165-accept-an-empty-alternates-file.md) | Accepted; amends ADR-0133, ADR-0160 | 2026-12-16 |
| [0166: Name the failed lockdown check](0166-name-the-failed-lockdown-check.md) | Accepted; amends ADR-0109 | 2026-12-17 |
| [0167: Show a decided approval's recorded request in History](0167-show-a-decided-approvals-recorded-request-in-history.md) | Accepted; amends ADR-0046, ADR-0065 | 2026-12-17 |
| [0168: Update a skill in place and allow a 128 KiB SKILL.md](0168-update-a-skill-in-place-and-allow-a-128-kib-skill-md.md) | Accepted; amends ADR-0057, ADR-0082, ADR-0142 | 2026-12-17 |
| [0169: Save memories the operator approves and send the relevant ones with each request](0169-save-memories-the-operator-approves-and-send-the-relevant-ones-with-each-request.md) | Accepted | 2026-12-17 |
| [0170: Match a recorded Linux folder by filesystem ID across a reboot](0170-match-a-recorded-linux-folder-by-filesystem-id-across-a-reboot.md) | Accepted; amends ADR-0012, ADR-0135 | 2026-12-19 |
| [0171: Adopt CASA as the security minimum and make the pull request author answer for it](0171-adopt-casa-as-the-security-minimum.md) | Superseded by ADR-0179 | 2026-12-21 |
| [0172: Check the lockfiles for known vulnerabilities with OSV-Scanner](0172-check-the-lockfiles-for-known-vulnerabilities-with-osv-scanner.md) | Accepted; amended by ADR-0175 | 2026-12-21 |
| [0175: Move the Linux Secret Service store to zbus 6 on its default runtime](0175-move-the-linux-secret-service-store-to-zbus-6.md) | Accepted; amends ADR-0042, ADR-0172 | 2026-12-21 |
| [0176: Start every HTTP client from one builder with a TLS 1.2 floor](0176-start-every-http-client-from-one-builder-with-a-tls-1-2-floor.md) | Accepted | 2026-12-21 |
| [0177: Follow no review host redirect, and ask Bitbucket Cloud's repository diffstat directly](0177-follow-no-review-host-redirect.md) | Accepted; amends ADR-0143, ADR-0145 | 2026-12-21 |
| [0178: Send no registry credential over plain HTTP, and allow plain HTTP only to a literal loopback address](0178-send-no-registry-credential-over-plain-http.md) | Accepted; amends ADR-0034, ADR-0056 | 2026-12-21 |
| [0179: Use DASA and LOCAL controls as the security baseline](0179-use-dasa-and-local-controls-as-the-security-baseline.md) | Accepted; supersedes ADR-0171 | 2026-12-22 |
| [0180: Search only the system folder for libraries loaded by name](0180-search-only-the-system-folder-for-libraries-loaded-by-name.md) | Accepted; amends ADR-0124 | 2026-12-22 |
| [0181: Repair every sandbox grant at once, and allow editor notes in a fetch's repository configuration](0181-repair-every-sandbox-grant-at-once.md) | Accepted; amends ADR-0139, ADR-0149 | 2026-12-22 |
| [0182: Fail a pull request only for the advisories it brings in](0182-fail-a-pull-request-only-for-the-advisories-it-brings-in.md) | Accepted; amends ADR-0172 | 2026-12-22 |
| [0183: Choose the source control account of a new session's fetch in its dialog](0183-choose-the-fetch-account-in-the-new-session-dialog.md) | Accepted; amends ADR-0059, ADR-0149, ADR-0164 | 2026-12-23 |
