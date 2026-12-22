import type {
  ChatBudgets,
  FolderFlags,
  NewConnectionKind,
  PermissionFlags,
  ProviderKind,
  ReviewHostKind,
  SettingsOverview,
  ToolchainDiscovery,
  ToolchainProposalView,
  WorkspaceSettingsView,
} from "../ipc/types";
import type { SetupStep } from "./setup_guide";

/** What one control asks the core to do, given the revision the window last read. */
export type Change = (revision: number) => Promise<SettingsOverview>;

/** Runs one change, or ignores it while another waits. */
export type Submit = (change: Change) => void;

/**
 * A toolchain discovery read or change (ADR-0103): it returns the proposals with the overview.
 * The read ignores the revision.
 */
export type DiscoveryChange = (revision: number) => Promise<ToolchainDiscovery>;

/**
 * The changes a control can ask for. Only the window shell reaches the command client; each
 * section names a change here and passes it to `submit`. Every one sends identifiers and the
 * revision, never a path.
 */
export interface Actions {
  chooseRoot(): Change;
  /** Chooses the folder for session worktrees; Rust opens the dialogs (ADR-0164). */
  chooseWorktreeRoot(): Change;
  /** Forgets the chosen worktree root, so the default applies again. */
  resetWorktreeRoot(): Change;
  registerWorkspace(): Change;
  setPermissions(workspaceId: string, permissions: PermissionFlags): Change;
  choosePackageCache(workspaceId: string): Change;
  clearPackageCache(workspaceId: string): Change;
  /** Removes one workspace's registration; Rust confirms and touches no file (ADR-0081). */
  unregisterWorkspace(workspaceId: string): Change;
  selectConnection(profile: string | null): Change;
  /**
   * `endpoint` is for a local kind or an OpenAI-compatible service; `apiKey` is for a hosted
   * kind. A field the kind does not take is `null`.
   */
  addConnection(
    name: string,
    kind: NewConnectionKind,
    endpoint: string | null,
    apiKey: string | null,
  ): Change;
  /** Replaces a hosted profile's stored API key. */
  setApiKey(name: string, apiKey: string): Change;
  removeConnection(name: string): Change;
  /** Records a Claude Code connection; Rust chooses its program and folder natively. */
  addClaudeCode(name: string): Change;
  /** Grants a Claude Code connection's sandbox its folders (Windows). */
  grantClaudeCode(name: string): Change;
  /** Revokes a Claude Code connection's folder grants. */
  revokeClaudeCode(name: string): Change;
  /**
   * Signs a connection in with ChatGPT, recording an `openai` subscription profile with this name
   * when none exists (ADR-0093). Rust confirms natively and opens the browser.
   */
  signInChatGpt(name: string): Change;
  /** Revokes and forgets a ChatGPT sign-in after a native confirmation. */
  signOutChatGpt(name: string): Change;
  /** Saves the chat budgets and the global custom instructions (ADR-0080). */
  saveChatDefaults(defaults: ChatBudgets): Change;
  /** Records the Git commit identity (ADR-0134). It grants nothing, so no confirmation. */
  setGitIdentity(name: string, email: string): Change;
  /** Removes the Git commit identity. */
  clearGitIdentity(): Change;
  /** Replaces one workspace's custom instructions; empty text removes them. */
  setWorkspaceInstructions(workspaceId: string, instructions: string): Change;
  /** Opens Rust's system folder dialog and imports the chosen skill folder, disabled (ADR-0082). */
  importSkill(): Change;
  /** As `importSkill`, with purpose `review`: Rust picks the folder and the purpose (ADR-0142). */
  importReviewSkill(): Change;
  /**
   * Sets a skill's application setting (`workspaceId` null) or one workspace's override. A review
   * skill has only the application setting.
   */
  setSkillState(name: string, workspaceId: string | null, state: SkillState): Change;
  /** Removes a skill and its stored copy after a system confirmation. */
  removeSkill(name: string): Change;
  /**
   * Opens Rust's system folder dialog and replaces the skill with a new copy of its folder, keeping
   * its purpose and settings (ADR-0168). Rust confirms first when the skill is enabled anywhere.
   */
  updateSkill(name: string): Change;
  /**
   * Records a source control account with a pasted token (ADR-0143, ADR-0149). `baseUrl` is for a
   * self-hosted kind and `organization` for `azure_devops`; a field the kind does not take is
   * `null`. `username` is what Git sends with the token, or `null` for the kind's usual one. Rust
   * confirms natively, naming where the token goes.
   */
  addReviewHost(
    name: string,
    kind: ReviewHostKind,
    baseUrl: string | null,
    organization: string | null,
    token: string,
    username: string | null,
  ): Change;
  /** Replaces an account's token. It goes where the account already sends it: no dialog. */
  setReviewHostToken(name: string, token: string, username: string | null): Change;
  /** Removes an account and its token; Rust confirms natively and says what closes. */
  removeReviewHost(name: string): Change;
  /**
   * Logs an account in through Git Credential Manager (ADR-0149), adding one of `kind` when
   * `name` names none. Rust confirms natively, then waits while GCM's own window is open.
   */
  logInSourceControl(
    name: string,
    kind: ReviewHostKind,
    baseUrl: string | null,
    organization: string | null,
    username: string | null,
  ): Change;
  /** Logs a recorded account in again through Git Credential Manager. */
  logInSourceControlAgain(name: string): Change;
  /**
   * Signs a review host in with GitHub through the OAuth app `clientId` (ADR-0148). Rust confirms
   * natively, opens GitHub's device page, and waits while the window shows the code.
   */
  signInGitHub(name: string, clientId: string): Change;
  /**
   * Records a toolchain profile (ADR-0088). Rust opens `rootCount` folder dialogs, then
   * `pathEntryCount` more, and confirms natively; the window sends no path.
   */
  addToolchainProfile(
    name: string,
    environment: Array<{ name: string; value: string }>,
    rootCount: number,
    pathEntryCount: number,
  ): Change;
  removeToolchainProfile(name: string): Change;
  /** Records a package-network profile, which is configuration only. */
  addPackageProfile(name: string, origins: string[]): Change;
  removePackageProfile(name: string): Change;
  /** Adds one host pattern to a workspace's `web_fetch` allowlist; Rust confirms natively. */
  addWebFetchHost(workspaceId: string, pattern: string): Change;
  /** Removes one host pattern from a workspace's allowlist; Rust confirms natively. */
  removeWebFetchHost(workspaceId: string, pattern: string): Change;
  /**
   * Grants the workspace a folder outside it (ADR-0118). Rust opens the folder dialog and a
   * native confirmation; the window sends the three flags only.
   */
  addGrantedFolder(workspaceId: string, flags: FolderFlags): Change;
  /** Replaces the operations a granted folder allows; Rust confirms a change that adds one. */
  setGrantedFolderAccess(grantId: string, flags: FolderFlags): Change;
  /** Removes a granted folder. The folder and its files are not touched. */
  removeGrantedFolder(grantId: string): Change;
  /** Windows only. Rust opens the folder dialog. */
  grantContainerFolder(workspaceId: string, access: ContainerAccess): Change;
  /** Windows only. Rust names the Git worker's folder and confirms natively (ADR-0139). */
  grantGitWorkerFolder(workspaceId: string): Change;
  repairAccess(): Change;
  revokeContainerGrant(grantId: string): Change;
  /**
   * Asks Rust to propose toolchain profiles from installed toolchains (ADR-0103). With a
   * workspace, on Windows, each root says what its container needs. Records nothing.
   */
  discoverToolchains(workspaceId: string | null): DiscoveryChange;
  /**
   * Records the proposals with these digests after one system confirmation. With a workspace,
   * the same confirmation names the folders its container is granted, and the profiles are
   * assigned to it (ADR-0107).
   */
  addDiscoveredProfiles(digests: string[], workspaceId: string | null): DiscoveryChange;
  /**
   * Assigns a toolchain profile to a workspace (ADR-0107). Rust names the folders it grants the
   * workspace's container in a system confirmation; the confirmation is the consent.
   */
  assignToolchainProfile(workspaceId: string, name: string): Change;
  /** Unassigns a toolchain profile and revokes the grants it alone needed; Rust confirms natively. */
  unassignToolchainProfile(workspaceId: string, name: string): Change;
  /**
   * Lets a workspace use a source control account (ADR-0149). Rust names the workspace, the
   * account, and where its token goes in a system confirmation; the confirmation is the consent.
   */
  selectSourceControlAccount(workspaceId: string, account: string): Change;
  /** Stops a workspace using an account. It narrows access, so Rust asks nothing. */
  deselectSourceControlAccount(workspaceId: string, account: string): Change;
}

/**
 * The workspace the window is scoped to (ADR-0071), or `null` when it shows every workspace: no
 * scope is set, or the scoped workspace is no longer registered. The scope is display state only.
 */
export function scopedWorkspace(overview: SettingsOverview): WorkspaceSettingsView | null {
  const scope = overview.scope;
  if (scope === null) {
    return null;
  }
  return overview.workspaces.find((w) => w.workspace_id === scope.workspace_id) ?? null;
}

/** A skill's setting at one scope. `inherit` applies only to a workspace. */
export type SkillState = "enabled" | "disabled" | "inherit";

/**
 * The window's pages, grouped in the navigation under Chat, Workspaces, System (ADR-0136), and
 * Reviews (ADR-0142, ADR-0143). `workspaces` is both the All workspaces page and, with
 * `workspacePage`, one workspace's page.
 */
export type SectionId =
  | "connections"
  | "chat"
  | "memories"
  | "workspaces"
  | "toolchains"
  | "skills"
  | "grants"
  | "source_control"
  | "updates"
  | "review_skills";

/** What the window remembers between renders. It lives in memory only; nothing is stored. */
export interface ViewState {
  section: SectionId;
  /**
   * The setup guide's step while the guide is shown (ADR-0152), or `null` for the pages. Display
   * state: only Finish and Skip setup record anything.
   */
  setupStep: SetupStep | null;
  /** The workspace chosen under Workspaces in the navigation, by identifier. */
  workspaceId: string | null;
  /** Whether the Workspaces section shows that workspace, not the overview. */
  workspacePage: boolean;
  /** Whether the navigation lists the workspaces under Workspaces. */
  workspacesExpanded: boolean;
  toolLimitsOpen: boolean;
  addConnectionOpen: boolean;
  /** What the operator has typed into the add-connection form, kept until an add succeeds. */
  connectionDraft: ConnectionDraft;
  /** Typed but unsaved chat defaults, or `null` to show the saved ones (ADR-0080). */
  chatDraft: ChatDraft | null;
  /** Typed but unsaved Git identity, or `null` to show the saved one (ADR-0134). */
  gitIdentityDraft: { name: string; email: string } | null;
  /** Typed but unsaved workspace instructions, by workspace identifier. */
  instructionDrafts: Map<string, string>;
  /** Typed but unadded web host patterns, by workspace identifier. */
  webHostDrafts: Map<string, string>;
  /** The operations ticked for the next granted folder, by workspace identifier. */
  folderDrafts: Map<string, FolderFlags>;
  /** The System pages' three add forms, kept until an add succeeds (ADR-0088). */
  executionForms: ExecutionForms;
  /** Whether the Source control page shows its add form (ADR-0149). */
  addAccountOpen: boolean;
  /** What the operator has typed into that form, kept until an add succeeds. */
  accountDraft: AccountDraft;
}

/** How a new account authenticates (ADR-0149). */
export type AccountMethod = "browser" | "token";

/** The add-account form's values. It never holds a token: that stays in its input. */
export interface AccountDraft {
  kind: ReviewHostKind;
  method: AccountMethod;
  name: string;
  baseUrl: string;
  organization: string;
  username: string;
}

/** The add-account form's starting values: GitHub, logged in through the browser. */
export function newAccountDraft(): AccountDraft {
  return {
    kind: "github",
    method: "browser",
    name: "",
    baseUrl: "",
    organization: "",
    username: "",
  };
}

/** The chat defaults form's values as typed; numbers stay text until a save checks them. */
export interface ChatDraft {
  context_tokens: string;
  max_output_tokens: string;
  max_tool_calls: string;
  turn_timeout_seconds: string;
  request_timeout_seconds: string;
  instructions: string;
}

/** The add-connection form's values. It never holds an API key: that stays in its input. */
export interface ConnectionDraft {
  kind: ProviderKind | "chatgpt";
  name: string;
  endpoint: string;
}

export interface SectionContext {
  overview: SettingsOverview;
  view: ViewState;
  submit: Submit;
  actions: Actions;
  /** Draws the current overview again, for a choice that sends nothing to the core. */
  rerender(): void;
  /**
   * Shows another page, as its navigation entry does: with `workspaceId`, that workspace's page.
   * It sends nothing to the core.
   */
  open(section: SectionId, workspaceId?: string): void;
}

/** What a container grant gives. */
export type ContainerAccess = "read_execute" | "read_write";

/**
 * The add-profile and grant forms' typed values and whether each is open. Counts and the
 * environment stay text until the operator clicks. Variable values are typed here and nowhere
 * else; they are plain configuration, never secrets.
 */
export interface ExecutionForms {
  toolchainOpen: boolean;
  toolchain: { name: string; roots: string; pathEntries: string; environment: string };
  packageOpen: boolean;
  package: { name: string; origins: string };
  grantOpen: boolean;
  grant: { workspaceId: string; access: ContainerAccess };
  discovery: DiscoveryState;
}

/**
 * The last toolchain proposals Rust returned and which the operator selected (ADR-0103). The
 * proposals are display text; a change sends only the selected digests.
 */
export interface DiscoveryState {
  /** `null` until the operator first generates the list. */
  proposals: ToolchainProposalView[] | null;
  /** The workspace the list reports container access for, or `null`. */
  workspaceId: string | null;
  workspaceGrantActive: boolean | null;
  /** Installations the list leaves out because a bound was reached. */
  omitted: number;
  /** The selected proposals, by digest. */
  selected: Set<string>;
  /** The workspace chosen for the next list and grants; `""` for none. */
  chosenWorkspace: string;
}

/** The forms' starting values. */
export function newExecutionForms(): ExecutionForms {
  return {
    toolchainOpen: false,
    toolchain: { name: "", roots: "1", pathEntries: "0", environment: "" },
    packageOpen: false,
    package: { name: "", origins: "" },
    grantOpen: false,
    grant: { workspaceId: "", access: "read_execute" },
    discovery: {
      proposals: null,
      workspaceId: null,
      workspaceGrantActive: null,
      omitted: 0,
      selected: new Set(),
      chosenWorkspace: "",
    },
  };
}
