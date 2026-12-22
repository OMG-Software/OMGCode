import { invokeCommand } from "./client";
import type {
  ChatBudgets,
  ChatGptSignInAddress,
  ChatGptSignOutResult,
  FolderFlags,
  GitHubSignInCode,
  MemoriesView,
  MemoryDraft,
  MemoryPreview,
  MemorySwitch,
  NewConnectionKind,
  PermissionFlags,
  ReviewHostKind,
  SettingsOverview,
  ToolchainDiscovery,
  UpdateView,
} from "./types";

/**
 * Commands that only the settings window may call (ADR-0059, ADR-0060, ADR-0064). Imported by
 * that entry alone. No command takes a path: Rust opens a native folder dialog where one is
 * needed, and asks for a native confirmation before any change that widens access (except a
 * workspace's own preferences, ADR-0115) or chooses where chat turns are sent. Every change
 * returns the new overview.
 */
export const settingsApi = {
  overview: () => invokeCommand<SettingsOverview>("settings_overview", {}),
  /** The update check's switch and last result (ADR-0162). Contacts nothing. */
  updates: () => invokeCommand<UpdateView>("settings_updates", {}),
  /** Turns Check for updates on or off. It grants nothing, so no dialog asks. */
  setUpdateCheck: (enabled: boolean) =>
    invokeCommand<UpdateView>("settings_set_update_check", { enabled }),
  /** The Memories page: every saved memory and the two switches (ADR-0169). */
  memories: () => invokeCommand<MemoriesView>("settings_memories", {}),
  /** Saves a memory the operator typed. Memories are not permissions, so no dialog asks. */
  addMemory: (draft: MemoryDraft) =>
    invokeCommand<MemoriesView>("settings_memory_add", {
      scope: draft.scope,
      workspace_id: draft.workspace_id,
      text: draft.text,
      enabled: draft.enabled,
      always: draft.always,
    }),
  /** Changes one memory; Rust refuses it as `memory_conflict` when it changed since `revision`. */
  updateMemory: (id: string, revision: number, draft: MemoryDraft) =>
    invokeCommand<MemoriesView>("settings_memory_update", {
      id,
      revision,
      scope: draft.scope,
      workspace_id: draft.workspace_id,
      text: draft.text,
      enabled: draft.enabled,
      always: draft.always,
    }),
  /** The editor's draft as the list would show it, escaped by core; reads and writes nothing. */
  previewMemory: (text: string) =>
    invokeCommand<MemoryPreview>("settings_memory_preview", { text }),
  /** Deletes one memory against the revision the page showed. */
  deleteMemory: (id: string, revision: number) =>
    invokeCommand<MemoriesView>("settings_memory_delete", { id, revision }),
  /**
   * Sets one switch: whether chat uses memories or whether models may propose them. Only that
   * switch is sent, so a stale view never writes back the other.
   */
  setMemorySwitch: (name: MemorySwitch, on: boolean) =>
    invokeCommand<MemoriesView>("settings_set_memory_switches", {
      use_memories: name === "use_memories" ? on : null,
      proposals: name === "proposals" ? on : null,
    }),
  /** Check now: Rust asks GitHub at once and shows a dismissed notice again. */
  checkForUpdates: () => invokeCommand<UpdateView>("settings_check_for_updates", {}),
  chooseRoot: (revision: number) =>
    invokeCommand<SettingsOverview>("settings_choose_root", { revision }),
  /** Opens a native folder dialog and confirmation for the session worktree root (ADR-0164). */
  chooseWorktreeRoot: (revision: number) =>
    invokeCommand<SettingsOverview>("settings_choose_worktree_root", { revision }),
  /** Forgets the chosen worktree root, so `<development root>/.worktrees` applies; no dialog. */
  resetWorktreeRoot: (revision: number) =>
    invokeCommand<SettingsOverview>("settings_reset_worktree_root", { revision }),
  registerWorkspace: (revision: number) =>
    invokeCommand<SettingsOverview>("settings_register_workspace", { revision }),
  setPermissions: (workspaceId: string, revision: number, permissions: PermissionFlags) =>
    invokeCommand<SettingsOverview>("settings_set_permissions", {
      workspace_id: workspaceId,
      revision,
      permissions,
    }),
  choosePackageCache: (workspaceId: string, revision: number) =>
    invokeCommand<SettingsOverview>("settings_choose_package_cache", {
      workspace_id: workspaceId,
      revision,
    }),
  clearPackageCache: (workspaceId: string, revision: number) =>
    invokeCommand<SettingsOverview>("settings_clear_package_cache", {
      workspace_id: workspaceId,
      revision,
    }),
  /**
   * Removes one workspace's registration after a native confirmation Rust shows (ADR-0081). The
   * folder and its files are not touched. Sends the identifier and revision, never a path.
   */
  unregisterWorkspace: (workspaceId: string, revision: number) =>
    invokeCommand<SettingsOverview>("settings_unregister_workspace", {
      workspace_id: workspaceId,
      revision,
    }),
  /** Chooses the active model connection: a recorded profile, or `null` for the default. */
  selectConnection: (revision: number, profile: string | null) =>
    invokeCommand<SettingsOverview>("settings_select_connection", { revision, profile }),
  /**
   * Records a connection. A local kind sends `endpoint` and a `null` key; a named hosted
   * provider sends a `null` endpoint (Rust uses its fixed one) and the API key; an
   * OpenAI-compatible service sends both. The key is write-only: this is the one place it is
   * sent, and nothing here keeps it.
   */
  addConnection: (
    revision: number,
    name: string,
    kind: NewConnectionKind,
    endpoint: string | null,
    apiKey: string | null,
  ) =>
    invokeCommand<SettingsOverview>("settings_add_connection", {
      revision,
      name,
      kind,
      endpoint,
      api_key: apiKey,
    }),
  /** Replaces a hosted profile's stored API key. Write-only, like the add command. */
  setApiKey: (revision: number, name: string, apiKey: string) =>
    invokeCommand<SettingsOverview>("settings_set_api_key", {
      revision,
      name,
      api_key: apiKey,
    }),
  /**
   * Asks Rust to remove the extra grants on the application data folder (ADR-0073). It sends
   * nothing: Rust reads the folder, names each account in a native confirmation, and removes
   * exactly those grants on Yes.
   */
  repairDataFolder: () => invokeCommand<SettingsOverview>("settings_repair_data_folder", {}),
  /** Clears the window's workspace scope and returns the unscoped overview (ADR-0071). */
  clearScope: () => invokeCommand<SettingsOverview>("settings_clear_scope", {}),
  removeConnection: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_remove_connection", { revision, name }),
  /**
   * Records a Claude Code connection (ADR-0111). Rust opens a native file dialog for the claude
   * program and a native folder dialog for its sign-in folder, then confirms natively; this
   * window sends only the name.
   */
  addClaudeCode: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_add_claude_code", { revision, name }),
  /** Grants a Claude Code connection's sandbox its folders, Windows only, after a native Yes. */
  grantClaudeCode: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_grant_claude_code", { revision, name }),
  /** Revokes a Claude Code connection's folder grants after a native Yes; ends its turns. */
  revokeClaudeCode: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_revoke_claude_code", { revision, name }),
  /**
   * Signs a connection in with ChatGPT (ADR-0093). Rust confirms natively, opens the system
   * browser, and waits for OpenAI's answer; this window never sees the address or a token.
   */
  signInChatGpt: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_sign_in_chatgpt", { revision, name }),
  /** Ends the running ChatGPT sign-in's wait, if any. */
  cancelChatGptSignIn: () => invokeCommand<null>("settings_cancel_chatgpt_sign_in", {}),
  /**
   * The address of the running ChatGPT sign-in, or `null` before its browser step begins or when
   * none runs (ADR-0127). It is shown only so the operator can paste it into a browser; the
   * window never sends it anywhere.
   */
  chatGptSignInAddress: () =>
    invokeCommand<ChatGptSignInAddress>("settings_chatgpt_sign_in_address", {}),
  /** Revokes and forgets a ChatGPT sign-in after a native confirmation. */
  signOutChatGpt: (revision: number, name: string) =>
    invokeCommand<ChatGptSignOutResult>("settings_sign_out_chatgpt", { revision, name }),
  /** Saves the chat budgets and the global custom instructions (ADR-0080). Grants nothing. */
  saveChatDefaults: (defaults: ChatBudgets) =>
    invokeCommand<SettingsOverview>("settings_save_chat_defaults", { defaults }),
  /**
   * Records that the first-run setup guide is finished (ADR-0152), from its Finish or Skip setup.
   * It grants nothing, so it names no revision and opens no dialog. The window then shows its pages.
   */
  finishSetup: () => invokeCommand<SettingsOverview>("settings_finish_setup", {}),
  /** Records the Git commit identity (ADR-0134). Rust validates it; it grants nothing. */
  setGitIdentity: (revision: number, name: string, email: string) =>
    invokeCommand<SettingsOverview>("settings_set_git_identity", { revision, name, email }),
  /** Removes the Git commit identity. */
  clearGitIdentity: (revision: number) =>
    invokeCommand<SettingsOverview>("settings_clear_git_identity", { revision }),
  /** Replaces one workspace's custom instructions; empty text removes them (ADR-0080). */
  setWorkspaceInstructions: (workspaceId: string, instructions: string) =>
    invokeCommand<SettingsOverview>("settings_set_workspace_instructions", {
      workspace_id: workspaceId,
      instructions,
    }),
  /**
   * Asks Rust to open its system folder dialog and import the chosen skill folder through core,
   * disabled (ADR-0082). It sends only the revision: the window never names a path.
   */
  importSkill: (revision: number) =>
    invokeCommand<SettingsOverview>("settings_import_skill", { revision }),
  /**
   * As `importSkill`, but Rust records the skill with purpose `review` (ADR-0142). The purpose is
   * the command's, not an argument: the window sends only the revision.
   */
  importReviewSkill: (revision: number) =>
    invokeCommand<SettingsOverview>("settings_import_review_skill", { revision }),
  /**
   * Sets a skill's application setting (`workspaceId` null) or one workspace's override. Rust
   * confirms in a system dialog, naming the skill, before any change that leaves it enabled.
   */
  setSkillState: (
    revision: number,
    name: string,
    workspaceId: string | null,
    state: "enabled" | "disabled" | "inherit",
  ) =>
    invokeCommand<SettingsOverview>("settings_set_skill_state", {
      revision,
      name,
      workspace_id: workspaceId,
      skill_state: state,
    }),
  /** Removes a skill and its stored copy after a system confirmation that names it. */
  removeSkill: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_remove_skill", { revision, name }),
  /**
   * Asks Rust to open its system folder dialog and replace the named skill with a new copy of the
   * chosen folder, keeping its purpose and settings (ADR-0168). Rust confirms in a system dialog,
   * naming the skill and the folder, when the skill is enabled anywhere. The window never names a
   * path.
   */
  updateSkill: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_update_skill", { revision, name }),
  /**
   * Records a source control account with a pasted token (ADR-0143, ADR-0149). Rust confirms
   * natively first, naming the kind and where the token goes. `baseUrl` is for a self-hosted kind
   * and `organization` for `azure_devops`; a field the kind does not take is `null`. `username`
   * is what Git sends with the token, or `null` for the kind's usual one. The token is
   * write-only: this is the one place it is sent, and nothing here keeps it.
   */
  addReviewHost: (
    revision: number,
    name: string,
    kind: ReviewHostKind,
    baseUrl: string | null,
    organization: string | null,
    token: string,
    username: string | null,
  ) =>
    invokeCommand<SettingsOverview>("settings_add_review_host", {
      revision,
      name,
      kind,
      base_url: baseUrl,
      organization,
      token,
      username,
    }),
  /** Replaces an account's stored token. Write-only, like the add command; no dialog. */
  setReviewHostToken: (revision: number, name: string, token: string, username: string | null) =>
    invokeCommand<SettingsOverview>("settings_set_review_host_token", {
      revision,
      name,
      token,
      username,
    }),
  /**
   * Logs an account in through Git Credential Manager (ADR-0149), adding one of `kind` when
   * `name` names none. Rust confirms natively, then GCM opens its own sign-in window, usually the
   * browser, and Rust waits. OMGCode records only the username; no token reaches this window.
   */
  logInSourceControl: (
    revision: number,
    name: string,
    kind: ReviewHostKind,
    baseUrl: string | null,
    organization: string | null,
    username: string | null,
  ) =>
    invokeCommand<SettingsOverview>("settings_log_in_source_control", {
      revision,
      name,
      kind,
      base_url: baseUrl,
      organization,
      username,
    }),
  /** Logs a recorded account in again through Git Credential Manager, after a confirmation. */
  logInSourceControlAgain: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_log_in_source_control_again", { revision, name }),
  /** Ends the running Git Credential Manager login, if any. */
  cancelSourceControlLogIn: () => invokeCommand<null>("settings_cancel_source_control_log_in", {}),
  /** Removes a review host and its token after a native confirmation that says so. */
  removeReviewHost: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_remove_review_host", { revision, name }),
  /**
   * Signs a review host in with GitHub through the operator's OAuth app (ADR-0148), adding a
   * `github` host when `name` names none. Rust confirms natively, asks GitHub for a code, opens
   * GitHub's device page, and waits; this window never sees the device code or a token.
   */
  signInGitHub: (revision: number, name: string, clientId: string) =>
    invokeCommand<SettingsOverview>("settings_sign_in_github", {
      revision,
      name,
      client_id: clientId,
    }),
  /** Ends the running GitHub sign-in's wait, if any. */
  cancelGitHubSignIn: () => invokeCommand<null>("settings_cancel_github_sign_in", {}),
  /** The running GitHub sign-in's user code and page, or `null`s (ADR-0148). */
  gitHubSignInCode: () => invokeCommand<GitHubSignInCode>("settings_github_sign_in_code", {}),
  /**
   * Asks Rust to open a system folder dialog for each read-only root and each `PATH` entry
   * (`rootCount`, `pathEntryCount`), then confirm natively, and record a toolchain profile
   * (ADR-0088). No path is sent. Variable values are plain text by design and never shown in a
   * dialog.
   */
  addToolchainProfile: (
    revision: number,
    name: string,
    environment: Array<{ name: string; value: string }>,
    rootCount: number,
    pathEntryCount: number,
  ) =>
    invokeCommand<SettingsOverview>("settings_add_toolchain_profile", {
      revision,
      name,
      environment,
      root_count: rootCount,
      path_entry_count: pathEntryCount,
    }),
  /** Removes a toolchain profile after a system confirmation. */
  removeToolchainProfile: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_remove_toolchain_profile", { revision, name }),
  /** Records a package-network profile (configuration only) after a system confirmation. */
  addPackageProfile: (revision: number, name: string, origins: string[]) =>
    invokeCommand<SettingsOverview>("settings_add_package_profile", { revision, name, origins }),
  /** Removes a package-network profile, and unbinds its credentials, after a confirmation. */
  removePackageProfile: (revision: number, name: string) =>
    invokeCommand<SettingsOverview>("settings_remove_package_profile", { revision, name }),
  /**
   * Adds one host pattern to a workspace's `web_fetch` allowlist. Rust parses the pattern first
   * (an invalid one is refused with its `web_host_*` code and no dialog), then confirms natively.
   */
  addWebFetchHost: (revision: number, workspaceId: string, pattern: string) =>
    invokeCommand<SettingsOverview>("settings_add_web_fetch_host", {
      revision,
      workspace_id: workspaceId,
      pattern,
    }),
  /** Removes one host pattern from a workspace's allowlist after a system confirmation. */
  removeWebFetchHost: (revision: number, workspaceId: string, pattern: string) =>
    invokeCommand<SettingsOverview>("settings_remove_web_fetch_host", {
      revision,
      workspace_id: workspaceId,
      pattern,
    }),
  /**
   * Grants the workspace a folder outside it (ADR-0118). Rust opens the system folder dialog and
   * then a confirmation that names the folder and the operations. Only the flags are sent: no
   * path and no name.
   */
  addGrantedFolder: (revision: number, workspaceId: string, flags: FolderFlags) =>
    invokeCommand<SettingsOverview>("settings_add_granted_folder", {
      revision,
      workspace_id: workspaceId,
      read: flags.read,
      write: flags.write,
      execute: flags.execute,
    }),
  /**
   * Replaces the operations one granted folder allows. Rust confirms a change that ticks an
   * operation and applies one that only clears operations.
   */
  setGrantedFolderAccess: (revision: number, grantId: string, flags: FolderFlags) =>
    invokeCommand<SettingsOverview>("settings_set_granted_folder_access", {
      revision,
      grant_id: grantId,
      read: flags.read,
      write: flags.write,
      execute: flags.execute,
    }),
  /** Removes one granted folder. The folder and its files are not touched. */
  removeGrantedFolder: (revision: number, grantId: string) =>
    invokeCommand<SettingsOverview>("settings_remove_granted_folder", {
      revision,
      grant_id: grantId,
    }),
  /**
   * Windows only. Asks Rust for a folder in a system dialog, confirms natively, and grants it to
   * the workspace's container. No path is sent.
   */
  grantContainerFolder: (
    revision: number,
    workspaceId: string,
    access: "read_execute" | "read_write",
  ) =>
    invokeCommand<SettingsOverview>("settings_grant_container_folder", {
      revision,
      workspace_id: workspaceId,
      access,
    }),
  /**
   * Windows only. Grants the workspace's container read and execute on the folder that holds the
   * Git worker program, after a system confirmation (ADR-0139). Rust names the folder; no path is
   * sent.
   */
  grantGitWorkerFolder: (revision: number, workspaceId: string) =>
    invokeCommand<SettingsOverview>("settings_grant_git_worker_folder", {
      revision,
      workspace_id: workspaceId,
    }),
  /**
   * Windows only. Revokes the grants that no longer work and makes the ones OMGCode needs now, for
   * every workspace, worktree, and Claude Code connection, after one system confirmation that names
   * each folder (ADR-0181). Only the revision is sent.
   */
  repairAccess: (revision: number) =>
    invokeCommand<SettingsOverview>("settings_repair_access", { revision }),
  /** Windows only. Revokes one container grant after a system confirmation. */
  revokeContainerGrant: (revision: number, grantId: string) =>
    invokeCommand<SettingsOverview>("settings_revoke_container_grant", {
      revision,
      grant_id: grantId,
    }),
  /**
   * Asks Rust to read this computer's install folders and `PATH` and propose toolchain profiles
   * (ADR-0103). Nothing runs and nothing is recorded. With a workspace, on Windows, each root
   * says what that workspace's container needs to read it.
   */
  discoverToolchains: (workspaceId: string | null) =>
    invokeCommand<ToolchainDiscovery>("settings_discover_toolchains", {
      workspace_id: workspaceId,
    }),
  /**
   * Records the selected proposals after one system confirmation that lists everything they
   * hold. Sends their digests, never a path; Rust discovers again and refuses a selection that
   * no longer matches.
   */
  addDiscoveredProfiles: (revision: number, digests: string[], workspaceId: string | null) =>
    invokeCommand<ToolchainDiscovery>("settings_add_discovered_profiles", {
      revision,
      digests,
      workspace_id: workspaceId,
    }),
  /**
   * Assigns a recorded toolchain profile to a workspace after a system confirmation that names,
   * on Windows, each folder its container is granted read and execute (ADR-0107).
   */
  assignToolchainProfile: (revision: number, workspaceId: string, name: string) =>
    invokeCommand<SettingsOverview>("settings_assign_toolchain_profile", {
      revision,
      workspace_id: workspaceId,
      name,
    }),
  /**
   * Unassigns a toolchain profile from a workspace after a system confirmation; Rust revokes the
   * grants no other assigned profile needs and stops the runs that withdraws.
   */
  unassignToolchainProfile: (revision: number, workspaceId: string, name: string) =>
    invokeCommand<SettingsOverview>("settings_unassign_toolchain_profile", {
      revision,
      workspace_id: workspaceId,
      name,
    }),
  /**
   * Lets a workspace use a source control account (ADR-0149) after a system confirmation that
   * names the workspace, the account, and where its token goes. Sends names only; the token never
   * reaches the window.
   */
  selectSourceControlAccount: (revision: number, workspaceId: string, account: string) =>
    invokeCommand<SettingsOverview>("settings_select_source_control_account", {
      revision,
      workspace_id: workspaceId,
      account,
    }),
  /** Stops a workspace using an account. It narrows access, so no dialog; Rust stops its runs. */
  deselectSourceControlAccount: (revision: number, workspaceId: string, account: string) =>
    invokeCommand<SettingsOverview>("settings_deselect_source_control_account", {
      revision,
      workspace_id: workspaceId,
      account,
    }),
};
