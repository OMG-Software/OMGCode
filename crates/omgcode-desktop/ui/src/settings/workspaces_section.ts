import { button, el } from "../dom";
import type {
  Access,
  PermissionFlags,
  SettingsOverview,
  WorkspaceSettingsView,
  WriteToolAccess,
} from "../ipc/types";
import { card, pageHead, tile } from "../ui/cards";
import { type IconName, icon } from "../ui/icons";
import { segmented } from "../ui/segmented";
import { workspaceInstructionsBlock } from "./chat_section";
import { type SectionContext, scopedWorkspace } from "./context";
import { gitWorkerBlock } from "./git_worker";
import { grantedFoldersBlock } from "./granted_folders";
import { emptyLine, facts, settingInfo } from "./parts";
import { webHostsBlock } from "./web_hosts";
import { workspaceAccountsBlock } from "./workspace_accounts";
import { workspaceProfilesBlock } from "./workspace_profiles";

export const WORKSPACES_HELP =
  "Workspaces are folders inside the development root. Tools reach only registered workspaces.";

/** The three-state preferences, keyed by their wire names. */
type AccessKey = Exclude<keyof PermissionFlags, "model_tools" | "write_tools">;

/** The three-state preferences in the order they are shown, with their labels. */
export const PERMISSION_LABELS: ReadonlyArray<[AccessKey, string]> = [
  ["read", "Read"],
  ["write", "Write"],
  ["execute", "Execute"],
  ["host_services", "Host services"],
  ["task_network", "Task network"],
  ["web_fetch", "Web fetch"],
  ["git", "Git"],
];

/** The one line each permission row shows under its label, and its icon (ADR-0136). */
const PERMISSION_SUMMARY: Readonly<Record<AccessKey, readonly [summary: string, icon: IconName]>> =
  {
    read: ["Read and list files in the workspace.", "eye"],
    write: ["Edit, create, rename, and delete files.", "pencil"],
    execute: ["Run commands with an assigned toolchain.", "terminal"],
    host_services: ["Let trusted Linux runs reach host sockets.", "server"],
    task_network: ["Let trusted runs and package fetches use the network.", "network"],
    web_fetch: ["Fetch public HTTPS pages as untrusted text.", "web"],
    git: ["Stage, commit, and create or delete branches.", "gitStatus"],
  };

const PERMISSION_HELP: Readonly<Record<AccessKey, string>> = {
  read: "Read and list files in the workspace. File-write tools also need Read set to Ask or Allow.",
  write:
    "Create, change, rename, or delete files, and create directories. File-write tools also need Read and follow their individual limits.",
  execute:
    "Run commands in the workspace sandbox with an assigned toolchain profile. The model command tool follows the most restrictive of Read, Write, and Execute. A permitted command can change files even when a file-write tool has a stricter limit.",
  task_network:
    "Permit outbound networking for a trusted run with --network and permit trusted package fetches. Ask and Allow both permit these operator actions today. Only trusted operator commands use this setting.",
  host_services:
    "Permit a trusted Linux run with --host-services to access host Unix sockets the account can reach. Ask and Allow both permit this today. Only trusted operator commands use this setting.",
  web_fetch:
    "Fetch public HTTPS pages for the model. Under Allow, hosts on the list below skip approval; other hosts still ask.",
  git: "Lets the model stage, commit, and create or delete branches with the Git tool. Reading Git history follows Read.",
};

/** The per-tool write limits in the order they are shown, with their labels. */
export const WRITE_TOOL_LABELS: ReadonlyArray<[keyof WriteToolAccess, string]> = [
  ["edit", "Edit tool"],
  ["multi_edit", "Multi-edit tool"],
  ["create", "Create tool"],
  ["rename", "Rename tool"],
  ["delete", "Delete tool"],
  ["create_directory", "Create directory tool"],
];

const TOOL_HELP: Readonly<Record<keyof WriteToolAccess, string>> = {
  edit: "Replace one exact text in a file.",
  multi_edit: "Replace several exact texts in one file.",
  create: "Make one new file.",
  rename: "Move a file to a name that does not exist.",
  delete: "Remove a file after saving a checkpoint.",
  create_directory: "Make one new directory in a folder that exists.",
};

/** The states in the order a control offers them, with their labels. */
export const ACCESS_LABELS: ReadonlyArray<[Access, string]> = [
  ["deny", "Deny"],
  ["prompt", "Ask"],
  ["allow", "Allow"],
];

/** What the three states mean for model tools, shown once at the top of the section. */
export const ACCESS_HELP =
  "For model tools, Deny stops the call, Ask waits for your decision, and Allow runs without " +
  "asking. Web fetch also checks the allowed hosts. Every model action is recorded in the action journal.";

/** The accessible name of the control that sets every file-write tool limit at once. */
export const ALL_TOOLS_LABEL = "All file-write tools";

const WIDTH: Readonly<Record<Access, number>> = { deny: 0, prompt: 1, allow: 2 };

function accessLabel(state: Access): string {
  return ACCESS_LABELS.find(([value]) => value === state)?.[1] ?? state;
}

function flagsOf(workspace: WorkspaceSettingsView): PermissionFlags {
  return {
    model_tools: workspace.model_tools,
    read: workspace.read,
    write: workspace.write,
    execute: workspace.execute,
    task_network: workspace.task_network,
    host_services: workspace.host_services,
    web_fetch: workspace.web_fetch,
    git: workspace.git,
    write_tools: { ...workspace.write_tools },
  };
}

/** Ask the core for the workspace's whole preference set with one change applied. */
function submitWith(
  workspace: WorkspaceSettingsView,
  { submit, actions }: SectionContext,
  change: (flags: PermissionFlags) => void,
): void {
  const wanted = flagsOf(workspace);
  change(wanted);
  submit(actions.setPermissions(workspace.workspace_id, wanted));
}

/**
 * One labelled row with a Deny, Ask, or Allow control and expandable help. A permission row also
 * has an icon and a one-line summary; a tool limit row has neither.
 */
function accessRow(
  label: string,
  help: string,
  current: Access,
  choose: (state: Access) => void,
  note: string | null,
  summary: readonly [string, IconName] | null = null,
): HTMLElement {
  return el(
    "div",
    { class: summary === null ? "perm-row" : "perm-row permission" },
    summary === null ? null : tile(summary[1]),
    el(
      "div",
      { class: "perm-text" },
      settingInfo(label, help),
      summary === null ? null : el("span", { class: "perm-summary", text: summary[0] }),
      note === null ? null : el("span", { class: "perm-note", text: note }),
    ),
    segmented<Access>({
      label,
      choices: ACCESS_LABELS,
      value: current,
      class: "access",
      onChoose: choose,
    }),
  );
}

function permissionRow(
  workspace: WorkspaceSettingsView,
  key: AccessKey,
  label: string,
  ctx: SectionContext,
): HTMLElement {
  return accessRow(
    label,
    PERMISSION_HELP[key],
    workspace[key],
    (state) =>
      submitWith(workspace, ctx, (flags) => {
        flags[key] = state;
      }),
    null,
    PERMISSION_SUMMARY[key],
  );
}

function toolRow(
  workspace: WorkspaceSettingsView,
  key: keyof WriteToolAccess,
  label: string,
  ctx: SectionContext,
): HTMLElement {
  const own = workspace.write_tools[key];
  // A tool limit can only narrow Write, so a wider one is not what the tool gets.
  const note =
    WIDTH[own] > WIDTH[workspace.write]
      ? `Limited by Write: ${accessLabel(workspace.write)}`
      : null;
  return accessRow(
    label,
    TOOL_HELP[key],
    own,
    (state) =>
      submitWith(workspace, ctx, (flags) => {
        flags.write_tools[key] = state;
      }),
    note,
  );
}

/** The state every file-write tool limit shares, or `null` when they differ. */
function sharedToolState(tools: WriteToolAccess): Access | null {
  const [first, ...rest] = Object.values(tools);
  return first !== undefined && rest.every((state) => state === first) ? first : null;
}

/**
 * One control that sets every file-write tool limit to the same state. It sends the whole
 * preference set once, with no confirmation (ADR-0115). It shows no state as chosen while the
 * limits differ. Like each tool's own limit, it only narrows Write and never changes Write itself.
 */
function allToolLimits(workspace: WorkspaceSettingsView, ctx: SectionContext): HTMLElement {
  return el(
    "div",
    { class: "perm-row" },
    settingInfo(
      "Set all file-write tools",
      "Set the same limit for every file-write tool. A tool limit can only narrow Write.",
    ),
    segmented<Access>({
      label: ALL_TOOLS_LABEL,
      choices: ACCESS_LABELS,
      value: sharedToolState(workspace.write_tools),
      class: "access",
      onChoose: (state) =>
        submitWith(workspace, ctx, (flags) => {
          // Every key is named, so a new tool cannot be left out without a type error.
          flags.write_tools = {
            edit: state,
            multi_edit: state,
            create: state,
            rename: state,
            delete: state,
            create_directory: state,
          };
        }),
    }),
  );
}

/**
 * The disclosure of per-tool limits. Set all stays available while the disclosure is closed.
 */
function toolLimits(workspace: WorkspaceSettingsView, ctx: SectionContext): HTMLElement {
  const details = el(
    "details",
    { class: "disclosure tool-limits" },
    el("summary", { text: "File-write tool limits" }),
    ...WRITE_TOOL_LABELS.map(([key, label]) => toolRow(workspace, key, label, ctx)),
  );
  details.open = ctx.view.toolLimitsOpen;
  details.addEventListener("toggle", () => {
    ctx.view.toolLimitsOpen = details.open;
  });
  return el("div", { class: "tool-limits-group inset" }, allToolLimits(workspace, ctx), details);
}

/** The model-tools preference as a switch, with its state in words beside it. */
function modelToolsToggle(workspace: WorkspaceSettingsView, ctx: SectionContext): HTMLElement {
  const box = el("input", {
    class: "switch",
    attrs: { type: "checkbox", id: "workspace-model-tools", "aria-label": "model tools" },
  });
  box.checked = workspace.model_tools;
  box.addEventListener("change", () => {
    submitWith(workspace, ctx, (flags) => {
      flags.model_tools = box.checked;
    });
  });
  return el(
    "div",
    { class: "toggle model-tools" },
    settingInfo(
      "Model tools",
      "Offer tools to the model in chat. Each tool still follows the permissions below.",
      el("label", { class: "perm-label", text: "Model tools", attrs: { for: box.id } }),
    ),
    el("span", { class: "switch-state", text: workspace.model_tools ? "On" : "Off" }),
    box,
  );
}

/** What the package cache root is for; the desktop itself never fetches a package. */
export const PACKAGE_CACHE_HELP =
  "Where the trusted CLI command omgcode packages fetch stores downloads for this workspace. " +
  "A trusted run exposes it read-only. This app never fetches packages.";

function packageCache(workspace: WorkspaceSettingsView, { submit, actions }: SectionContext) {
  const id = workspace.workspace_id;
  const buttons = [button("Choose…", () => submit(actions.choosePackageCache(id)))];
  if (workspace.package_cache_root !== null) {
    buttons.push(button("Clear", () => submit(actions.clearPackageCache(id))));
  }
  return el(
    "div",
    { class: "package-cache" },
    settingInfo("Package cache", PACKAGE_CACHE_HELP),
    el(
      "div",
      { class: "row-actions" },
      el("span", { class: "root", text: workspace.package_cache_root ?? "not set" }),
      ...buttons,
    ),
  );
}

/**
 * The button that unregisters the workspace (ADR-0081), set apart in a red-edged card at the end
 * of the page. Rust names the folder and what is removed in a native confirmation; the window
 * sends the identifier and revision only.
 */
function removeWorkspace(workspace: WorkspaceSettingsView, { submit, actions }: SectionContext) {
  const remove = button(
    "Remove workspace…",
    () => submit(actions.unregisterWorkspace(workspace.workspace_id)),
    { class: "danger" },
  );
  return el(
    "section",
    { class: "danger-zone" },
    settingInfo(
      "Remove workspace",
      "Remove this registration and its settings. The folder and its files stay on disk.",
    ),
    remove,
  );
}

/**
 * The page's header: the folder, then the model-tools switch on the right. A session worktree's
 * header shows the state as text instead, because its settings follow its parent (ADR-0164).
 */
function workspaceHead(workspace: WorkspaceSettingsView, ctx: SectionContext): HTMLElement {
  const worktree = workspace.parent_workspace_id !== null;
  return el(
    "header",
    { class: "page-head workspace-head" },
    tile("folder", "large"),
    el(
      "div",
      { class: "page-head-text" },
      el("p", { class: "eyebrow", text: worktree ? "Session worktree" : "Workspace" }),
      el("h2", {
        class: "page-title workspace-title",
        text: workspace.folder_display,
        attrs: { tabindex: "-1" },
      }),
    ),
    worktree
      ? el("span", {
          class: "switch-state",
          text: workspace.model_tools ? "Model tools on" : "Model tools off",
        })
      : modelToolsToggle(workspace, ctx),
  );
}

/** Says that a session worktree's settings are its parent's (ADR-0164). */
export const WORKTREE_FOLLOWS_PARENT =
  "This is a session worktree. It follows the settings of the workspace it came from: change them there.";

/** The folder of a worktree's parent, or a line saying it is not registered here. */
function parentFolder(workspace: WorkspaceSettingsView, ctx: SectionContext): string {
  const parent = ctx.overview.workspaces.find(
    (w) => w.workspace_id === workspace.parent_workspace_id,
  );
  return parent?.folder_display ?? "not registered";
}

/**
 * A session worktree's page (ADR-0164): which workspace it came from and its branch, its
 * preferences read-only, and no control that changes them, since core refuses every change with
 * `worktree_follows_parent`. It is removed from the main window or the trusted CLI, never
 * unregistered here, which would leave its Git worktree and branch behind.
 */
function worktreeBlock(
  workspace: WorkspaceSettingsView,
  ctx: SectionContext,
  removable: boolean,
): HTMLElement {
  const parentId = workspace.parent_workspace_id;
  const parentShown =
    removable &&
    parentId !== null &&
    ctx.overview.workspaces.some((w) => w.workspace_id === parentId);
  return el(
    "div",
    { class: "workspace-block" },
    workspaceHead(workspace, ctx),
    el(
      "p",
      { class: "access-help" },
      icon("shield"),
      el("span", { text: WORKTREE_FOLLOWS_PARENT }),
    ),
    card(
      "Worktree",
      facts([
        ["Worktree of", parentFolder(workspace, ctx)],
        ["Branch", workspace.worktree_branch ?? "unknown"],
        ["Identifier", workspace.workspace_id],
      ]),
      parentShown && parentId !== null
        ? el(
            "div",
            { class: "row-actions" },
            button("Open its workspace", () => ctx.open("workspaces", parentId)),
          )
        : null,
    ),
    card(
      "Permissions (from its workspace)",
      facts(PERMISSION_LABELS.map(([key, label]) => [label, accessLabel(workspace[key])])),
    ),
    removable
      ? card("Remove this worktree", el("p", { class: "help", text: WORKTREE_REMOVAL_HELP }))
      : null,
  );
}

/** How a session worktree is removed, since this page does not unregister one (ADR-0164). */
export const WORKTREE_REMOVAL_HELP =
  "Archive its sessions, then choose Remove worktree in the main window, or run omgcode workspace remove-worktree with its identifier. Either removes the Git worktree with it.";

/** Every permission row, each followed by the controls that narrow or extend it. */
function permissionsCard(workspace: WorkspaceSettingsView, ctx: SectionContext): HTMLElement {
  return card(
    "Permissions",
    ...PERMISSION_LABELS.flatMap(([key, label]) => {
      const row = permissionRow(workspace, key, label, ctx);
      if (key === "write") {
        return [row, toolLimits(workspace, ctx)];
      }
      if (key === "execute") {
        return [row, workspaceProfilesBlock(workspace, ctx)];
      }
      if (key === "task_network") {
        return [row, workspaceAccountsBlock(workspace, ctx)];
      }
      if (key === "git") {
        return [row, gitWorkerBlock(workspace, ctx)];
      }
      return key === "web_fetch" ? [row, webHostsBlock(workspace, ctx)] : [row];
    }),
  );
}

/**
 * One workspace's page (ADR-0136). `removable` adds the removal card, which only the full window
 * offers; a scoped window shows the same page without it.
 */
export function workspaceBlock(
  workspace: WorkspaceSettingsView,
  ctx: SectionContext,
  removable: boolean,
): HTMLElement {
  if (workspace.parent_workspace_id !== null) {
    return worktreeBlock(workspace, ctx, removable);
  }
  return el(
    "div",
    { class: "workspace-block" },
    workspaceHead(workspace, ctx),
    el("p", { class: "access-help" }, icon("shield"), el("span", { text: ACCESS_HELP })),
    permissionsCard(workspace, ctx),
    el(
      "div",
      { class: "card-grid" },
      el("section", { class: "block" }, grantedFoldersBlock(workspace, ctx)),
      card(
        "Details",
        el(
          "div",
          { class: "workspace-details" },
          facts([["Identifier", workspace.workspace_id]]),
          packageCache(workspace, ctx),
        ),
      ),
    ),
    el("section", { class: "block" }, workspaceInstructionsBlock(workspace, ctx)),
    removable ? removeWorkspace(workspace, ctx) : null,
  );
}

/** The development root and the button that changes it. The setup guide's first step shows it. */
export function developmentRoot(overview: SettingsOverview, { submit, actions }: SectionContext) {
  const rootSet = overview.development_root !== null;
  return el(
    "section",
    { class: "block root-card" },
    el(
      "div",
      { class: "root-card-text" },
      settingInfo(
        "Development root",
        "Workspaces must be folders inside the development root.",
        el("h3", { text: "Development root" }),
      ),
      el("span", { class: "root", text: overview.development_root ?? "not set" }),
      rootSet ? null : el("span", { class: "muted", text: "Choose a development root first." }),
    ),
    button(rootSet ? "Change…" : "Choose folder…", () => submit(actions.chooseRoot())),
  );
}

/** What the worktree root card says (ADR-0164). */
export const WORKTREE_ROOT_HELP =
  "Session worktrees are created here. Each worktree's sessions get the same access as the workspace they came from.";

/**
 * The folder that holds session worktrees (ADR-0164): the chosen one, or the default under the
 * development root. **Use default** shows only while one is recorded. Rust opens the folder dialog
 * and the confirmation; the window sends the revision only.
 */
export function worktreeRoot(overview: SettingsOverview, { submit, actions }: SectionContext) {
  const chosen = overview.worktree_root;
  const shown =
    chosen ??
    (overview.worktree_root_default === null
      ? "not set"
      : `${overview.worktree_root_default} (default)`);
  const choose = button("Choose…", () => submit(actions.chooseWorktreeRoot()));
  choose.disabled = overview.development_root === null && chosen === null;
  return el(
    "section",
    { class: "block root-card worktree-root" },
    el(
      "div",
      { class: "root-card-text" },
      settingInfo(
        "Worktree root",
        "A session started with Create a worktree gets its own Git worktree in a new folder here. Changing the root moves nothing: existing worktrees stay where they are. Use default returns to the .worktrees folder in the development root.",
        el("h3", { text: "Worktree root" }),
      ),
      el("span", { class: "root", text: shown }),
      el("span", { class: "muted", text: WORKTREE_ROOT_HELP }),
    ),
    el(
      "div",
      { class: "row-actions" },
      choose,
      chosen === null ? null : button("Use default", () => submit(actions.resetWorktreeRoot())),
    ),
  );
}

/** One registered workspace on the All workspaces page; choosing it opens its page. */
function workspaceLink(workspace: WorkspaceSettingsView, ctx: SectionContext): HTMLElement {
  const tools = workspace.model_tools ? "Model tools on" : "Model tools off";
  const state =
    workspace.parent_workspace_id === null
      ? tools
      : `Worktree, branch ${workspace.worktree_branch ?? "unknown"}`;
  // The name repeats the visible text, folder first, so a screen reader hears the state too.
  const open = button("", () => ctx.open("workspaces", workspace.workspace_id), {
    class: "workspace-link",
    attrs: { "aria-label": `${workspace.folder_display}, ${state}` },
  });
  open.append(
    icon("folder"),
    el("span", { class: "workspace-link-name", text: workspace.folder_display }),
    el("span", { class: "muted", text: state }),
    icon("chevronRight"),
  );
  return el("li", {}, open);
}

/** The registered workspaces, or a line saying there are none. */
function workspaceList(ctx: SectionContext): HTMLElement {
  const { workspaces } = ctx.overview;
  return card(
    "Registered workspaces",
    workspaces.length === 0
      ? emptyLine("No workspace is registered.")
      : el(
          "ul",
          { class: "workspace-links" },
          ...workspaces.map((workspace) => workspaceLink(workspace, ctx)),
        ),
  );
}

/** The workspace to show: the remembered one, or the first when it is gone. */
function shownWorkspace(ctx: SectionContext): WorkspaceSettingsView | null {
  const { workspaces } = ctx.overview;
  const shown = workspaces.find((w) => w.workspace_id === ctx.view.workspaceId) ?? workspaces[0];
  ctx.view.workspaceId = shown?.workspace_id ?? null;
  return shown ?? null;
}

export const SCOPED_HELP = "Settings for the open session's workspace only.";

/** Shown with the full view when the scoped workspace is no longer registered. */
export const SCOPE_GONE =
  "The workspace you opened is no longer registered. All workspaces are shown.";

/**
 * The Workspaces pages: one workspace, or All workspaces with the development root and the
 * registered list. A scoped window shows only its workspace (ADR-0071); the window's scope bar
 * says so.
 */
export function renderWorkspaces(ctx: SectionContext): HTMLElement[] {
  const scoped = scopedWorkspace(ctx.overview);
  if (scoped !== null) {
    // One workspace: no root, no registration, and no navigation group (ADR-0071).
    ctx.view.workspaceId = scoped.workspace_id;
    return [workspaceBlock(scoped, ctx, false)];
  }
  const gone = ctx.overview.scope === null ? null : el("p", { class: "notice", text: SCOPE_GONE });
  const shown = ctx.view.workspacePage ? shownWorkspace(ctx) : null;
  ctx.view.workspacePage = shown !== null;
  if (shown !== null) {
    return [gone, workspaceBlock(shown, ctx, true)].filter(
      (node): node is HTMLElement => node !== null,
    );
  }
  const { submit, actions } = ctx;
  const register = button("Register workspace…", () => submit(actions.registerWorkspace()), {
    class: "primary",
  });
  register.disabled = ctx.overview.development_root === null;
  return [
    pageHead("Workspaces", "All workspaces", WORKSPACES_HELP, register),
    gone,
    developmentRoot(ctx.overview, ctx),
    worktreeRoot(ctx.overview, ctx),
    workspaceList(ctx),
  ].filter((node): node is HTMLElement => node !== null);
}
