import { button, el } from "../dom";
import type { SettingsOverview } from "../ipc/types";
import { card, pageHead } from "../ui/cards";
import { icon } from "../ui/icons";
import type { Change, SectionContext } from "./context";
import { toolchainGroup } from "./execution_forms";
import { gitIdentityBlock } from "./git_identity";
import { connectionCards } from "./model_section";
import { emptyLine, facts } from "./parts";
import { ADD_ACCOUNT_LABEL, accountCards } from "./source_control_section";
import { developmentRoot, workspaceBlock, worktreeRoot } from "./workspaces_section";

/*
 * The first-run setup guide (ADR-0152). It is a way through pages the settings window already
 * has: every control it shows is one of theirs, sending the same identifiers and revision to the
 * same Rust command, which opens the same native dialogs and confirmations. The guide itself
 * changes one thing: Finish and Skip setup record that setup is finished, which grants nothing.
 */

/** The guide's steps, in order; `done` is the summary after the five. */
export type SetupStep =
  | "root"
  | "toolchains"
  | "source_control"
  | "connections"
  | "workspace"
  | "done";

/** One step: its label in the step list, its page title, and its help line. */
interface StepInfo {
  readonly id: SetupStep;
  readonly label: string;
  readonly title: string;
  readonly help: string;
}

/** The steps in the order the guide shows them. */
const SETUP_ORDER: ReadonlyArray<SetupStep> = [
  "root",
  "toolchains",
  "source_control",
  "connections",
  "workspace",
  "done",
];

/*
 * Each part of a step is its own table keyed by the step, so the compiler checks every step has
 * each part.
 */
const STEP_LABELS: Readonly<Record<SetupStep, string>> = {
  root: "Workspace root",
  toolchains: "Toolchains",
  source_control: "Source control",
  connections: "Model connections",
  workspace: "First workspace",
  done: "Done",
};

const STEP_TITLES: Readonly<Record<SetupStep, string>> = {
  root: "Choose your workspace root",
  toolchains: "Find your toolchains",
  source_control: "Add source control accounts",
  connections: "Connect a model",
  workspace: "Register your first workspace",
  done: "You are set up",
};

const STEP_HELP: Readonly<Record<SetupStep, string>> = {
  root: "Every workspace is a folder inside this one. OMGCode opens a folder dialog, then asks you to confirm.",
  toolchains:
    "OMGCode reads install folders and your PATH, runs nothing, and proposes profiles. Commands run only with a profile assigned to their workspace.",
  source_control:
    "Accounts let Git, gh, and reviews reach a host. Each token stays in protected storage, and a workspace uses only the accounts you give it.",
  connections:
    "Add a local server, a subscription, or a hosted API, then choose the one the next turn uses.",
  workspace:
    "Choose a project folder inside the workspace root, then set what the model may do there.",
  done: "Everything here can be changed later in Settings, and Setup guide runs this again.",
};

export const SETUP_STEPS: ReadonlyArray<StepInfo> = SETUP_ORDER.map((id) => ({
  id,
  label: STEP_LABELS[id],
  title: STEP_TITLES[id],
  help: STEP_HELP[id],
}));

/**
 * The first step's note on session worktrees (ADR-0163): where they go, and what **Fetch origin
 * first** in the New session dialog needs, since a fetch reaches the network.
 */
export const WORKTREE_NOTE =
  "Each new session can get its own Git worktree on a new branch, in the worktree root: by default the .worktrees folder in the workspace root. The branch starts from the branch that origin/HEAD points to, or else the first of origin/main, origin/master, main, and master that exists. Fetch origin first, in the New session dialog, runs git fetch origin through the trusted runner before the worktree is created. It needs the workspace's execute, read, write, and task networking preferences set to Allow or Ask, a Git toolchain profile assigned to the workspace, and a source control account for a private remote. A worktree without a fetch needs none of these. Without a fetch, origin's branches are as last fetched.";

/** The help line for a step whose page needs the root first. */
export const ROOT_FIRST = "Choose a workspace root first: a workspace must be a folder inside it.";
export const FINISH_LABEL = "Finish setup";
export const SKIP_SETUP_LABEL = "Skip setup";
export const REGISTER_LABEL = "Register workspace…";

/** Whether a step has what it asks for recorded, so it shows a check and offers Next, not Skip. */
export function stepComplete(step: SetupStep, overview: SettingsOverview): boolean {
  switch (step) {
    case "root":
      return overview.development_root !== null;
    case "toolchains":
      return overview.toolchain_profiles.length > 0;
    case "source_control":
      return overview.review_hosts.length > 0;
    case "connections":
      return overview.provider_profiles.length > 0;
    case "workspace":
      return overview.workspaces.length > 0;
    case "done":
      return false;
  }
}

/** The step's position in `SETUP_STEPS`, and its entry there. Every `SetupStep` is listed. */
function find(step: SetupStep): { index: number; info: StepInfo | undefined } {
  const index = SETUP_STEPS.findIndex((info) => info.id === step);
  return { index, info: SETUP_STEPS[index] };
}

/** How the guide moves between steps and ends; the window owns the state and the change. */
export interface SetupHandlers {
  /** Shows another step. Display state only. */
  go(step: SetupStep): void;
  /** Records that setup is finished: Finish on the last step, or Skip setup on any. */
  finish(): void;
}

/** The step list across the top: one button per step, the current one marked, completed ones checked. */
function stepList(current: SetupStep, overview: SettingsOverview, handlers: SetupHandlers) {
  return el(
    "ol",
    { class: "setup-steps", attrs: { "aria-label": "Setup steps" } },
    ...SETUP_STEPS.map((info, index) => {
      const complete = stepComplete(info.id, overview);
      const choice = button("", () => handlers.go(info.id), { class: "setup-step" });
      choice.append(
        el("span", { class: "setup-step-mark" }, complete ? icon("check") : String(index + 1)),
        el("span", { class: "setup-step-label", text: info.label }),
      );
      if (info.id === current) {
        choice.setAttribute("aria-current", "step");
      }
      if (complete) {
        choice.classList.add("complete");
        // The check is decorative; the name says it in words.
        choice.setAttribute("aria-label", `${info.label}, done`);
      }
      return el("li", {}, choice);
    }),
  );
}

/**
 * The fifth step's registration: the same change as **Register workspace…**, after which the
 * guide shows the workspace Rust says was registered, whether it was added or the chosen folder
 * was already a workspace, not whichever was shown before.
 */
function registerAndShow(ctx: SectionContext): Change {
  return async (revision) => {
    const overview = await ctx.actions.registerWorkspace()(revision);
    const registered = overview.registered_workspace_id;
    if (registered !== undefined) {
      ctx.view.workspaceId = registered;
    }
    return overview;
  };
}

/**
 * The first step: the development root card, which the guide calls the workspace root, then the
 * worktree root card and what session worktrees need (ADR-0163).
 */
function rootStep(ctx: SectionContext): HTMLElement[] {
  return [
    developmentRoot(ctx.overview, ctx),
    worktreeRoot(ctx.overview, ctx),
    card("Session worktrees", el("p", { class: "muted", text: WORKTREE_NOTE })),
  ];
}

/** The second step: the Toolchains page's profile card, with its discovery panel first. */
function toolchainStep(ctx: SectionContext): HTMLElement[] {
  return [toolchainGroup(ctx)];
}

/** The third step: the Source control page's accounts and the Git commit identity. */
function sourceControlStep(ctx: SectionContext): HTMLElement[] {
  const { view, rerender } = ctx;
  const open = button(
    ADD_ACCOUNT_LABEL,
    () => {
      view.addAccountOpen = true;
      rerender();
    },
    { class: "primary" },
  );
  open.hidden = view.addAccountOpen;
  return [
    el("div", { class: "row-actions" }, open),
    ...accountCards(ctx),
    el("section", { class: "block" }, gitIdentityBlock(ctx)),
  ];
}

/** The fourth step: the Connections page's cards. */
function connectionStep(ctx: SectionContext): HTMLElement[] {
  return connectionCards(ctx);
}

/**
 * The fifth step: **Register workspace…** and, once one is registered, its page: permissions,
 * toolchain profiles, accounts, folders, and instructions. Removal stays on the full page.
 */
function workspaceStep(ctx: SectionContext): HTMLElement[] {
  const { overview, view } = ctx;
  const register = button(REGISTER_LABEL, () => ctx.submit(registerAndShow(ctx)), {
    class: overview.workspaces.length === 0 ? "primary" : "",
  });
  register.disabled = overview.development_root === null;
  const shown =
    overview.workspaces.find((w) => w.workspace_id === view.workspaceId) ??
    overview.workspaces[0] ??
    null;
  view.workspaceId = shown?.workspace_id ?? null;
  return [
    overview.development_root === null ? el("p", { class: "notice", text: ROOT_FIRST }) : null,
    el("div", { class: "row-actions" }, register),
    shown === null
      ? card("Workspace", emptyLine("No workspace is registered yet."))
      : workspaceBlock(shown, ctx, false),
  ].filter((node): node is HTMLElement => node !== null);
}

/** What a count of recorded things reads as in the summary. */
function counted(count: number, one: string, many: string): string {
  return count === 0 ? "None yet" : `${count} ${count === 1 ? one : many}`;
}

/** The summary: what each step recorded, from the overview. */
function doneStep(ctx: SectionContext): HTMLElement[] {
  const { overview } = ctx;
  return [
    card(
      "Summary",
      facts([
        ["Workspace root", overview.development_root ?? "Not set"],
        [
          "Worktree root",
          overview.worktree_root ??
            (overview.worktree_root_default === null
              ? "Not set"
              : `${overview.worktree_root_default} (default)`),
        ],
        ["Toolchain profiles", counted(overview.toolchain_profiles.length, "profile", "profiles")],
        ["Source control accounts", counted(overview.review_hosts.length, "account", "accounts")],
        [
          "Model connections",
          counted(overview.provider_profiles.length, "connection", "connections"),
        ],
        ["Workspaces", counted(overview.workspaces.length, "workspace", "workspaces")],
      ]),
    ),
  ];
}

function stepBody(step: SetupStep, ctx: SectionContext): HTMLElement[] {
  switch (step) {
    case "root":
      return rootStep(ctx);
    case "toolchains":
      return toolchainStep(ctx);
    case "source_control":
      return sourceControlStep(ctx);
    case "connections":
      return connectionStep(ctx);
    case "workspace":
      return workspaceStep(ctx);
    case "done":
      return doneStep(ctx);
  }
}

/**
 * The guide's page: the step list, the step's header, its cards, and Back with Next, Skip, or
 * Finish. Skip setup sits in the header of every step before the last. It is drawn inside the
 * window's body, so every control is disabled with the rest while a change waits.
 */
export function renderSetup(
  step: SetupStep,
  ctx: SectionContext,
  handlers: SetupHandlers,
): HTMLElement[] {
  const { index, info } = find(step);
  const last = step === "done";
  const skipAll = last ? null : button(SKIP_SETUP_LABEL, handlers.finish);
  const eyebrow = last ? "Setup" : `Step ${index + 1} of ${SETUP_STEPS.length - 1}`;
  const back = button("Back", () => handlers.go(SETUP_STEPS[index - 1]?.id ?? "root"));
  back.disabled = index === 0;
  const next = last
    ? button(FINISH_LABEL, handlers.finish, { class: "primary" })
    : button(
        stepComplete(step, ctx.overview) ? "Next" : "Skip",
        () => handlers.go(SETUP_STEPS[index + 1]?.id ?? "done"),
        { class: stepComplete(step, ctx.overview) ? "primary" : "" },
      );
  const actions = el("div", { class: "setup-actions" }, back, next);
  return [
    stepList(step, ctx.overview, handlers),
    pageHead(
      eyebrow,
      info?.title ?? "",
      info?.help ?? null,
      ...(skipAll === null ? [] : [skipAll]),
    ),
    ...stepBody(step, ctx),
    actions,
  ];
}
