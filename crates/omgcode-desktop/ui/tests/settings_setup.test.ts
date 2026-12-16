import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type { SettingsOverview, WorkspaceSettingsView, WriteToolAccess } from "../src/ipc/types";
import { createMockBackend } from "../src/mock/backend";
import { HOSTILE } from "../src/mock/fixtures";
import { type SettingsApp, startSettings } from "../src/settings/app";
import { DISCOVER_LABEL } from "../src/settings/discovery_panel";
import { SETUP_GUIDE_LABEL } from "../src/settings/nav";
import {
  FINISH_LABEL,
  REGISTER_LABEL,
  ROOT_FIRST,
  SETUP_STEPS,
  SKIP_SETUP_LABEL,
  stepComplete,
  WORKTREE_NOTE,
} from "../src/settings/setup_guide";
import {
  buttonByText,
  chatDefaultsView,
  type FakeIpc,
  installFakeIpc,
  mountRoot,
  rejection,
  settle,
} from "./helpers";

const FIRST = "11111111-1111-4111-8111-111111111111";
const SECOND = "22222222-2222-4222-8222-222222222222";
const ALL_TOOLS: WriteToolAccess = {
  edit: "allow",
  multi_edit: "allow",
  create: "allow",
  rename: "allow",
  delete: "allow",
  create_directory: "allow",
};

function workspace(id: string, folder: string): WorkspaceSettingsView {
  return {
    workspace_id: id,
    parent_workspace_id: null,
    worktree_branch: null,
    folder_display: folder,
    model_tools: true,
    read: "allow",
    write: "allow",
    execute: "allow",
    task_network: "prompt",
    host_services: "prompt",
    web_fetch: "allow",
    git: "prompt",
    web_fetch_hosts: [],
    git_worker: { state: "ready", folder_display: null },
    granted_folders: [],
    profiles: [],
    source_control_accounts: [],
    write_tools: { ...ALL_TOOLS },
    package_cache_root: null,
    instructions: "",
    instructions_max_bytes: 16_360,
  };
}

/** A data root that has never been set up: nothing recorded and the guide not finished. */
function fresh(overrides: Partial<SettingsOverview> = {}): SettingsOverview {
  return {
    revision: 0,
    development_root: null,
    worktree_root: null,
    worktree_root_default: null,
    workspaces: [],
    connection: {
      endpoint: "http://127.0.0.1:1234/v1",
      source: "active",
      profile: null,
      kind: null,
      selectable: true,
    },
    provider_profiles: [],
    toolchain_profiles: [],
    profile_platform: "linux",
    package_profiles: [],
    container_grants: [],
    container_grants_supported: false,
    skills: [],
    review_hosts: [],
    chat: chatDefaultsView(),
    git_identity: null,
    scope: null,
    setup_finished: false,
    ...overrides,
  };
}

let app: SettingsApp | null = null;
let root: HTMLElement;
let ipc: FakeIpc;

async function start(
  reply: () => unknown,
  more: Record<string, (args: Record<string, unknown>) => unknown> = {},
): Promise<void> {
  ipc = installFakeIpc({ settings_overview: reply, ...more });
  root = mountRoot();
  app = startSettings(root);
  await settle();
}

function title(): string | null | undefined {
  return root.querySelector("h2.page-title")?.textContent;
}

function eyebrow(): string | null | undefined {
  return root.querySelector(".page-head .eyebrow")?.textContent;
}

function currentStep(): string | null | undefined {
  return root.querySelector('.setup-step[aria-current="step"] .setup-step-label')?.textContent;
}

function nav(): HTMLElement {
  return root.querySelector(".settings-nav") as HTMLElement;
}

/** The step list's button for the step labelled `label`. */
function stepButton(label: string): HTMLButtonElement {
  const found = Array.from(root.querySelectorAll<HTMLButtonElement>(".setup-step")).find(
    (step) => step.querySelector(".setup-step-label")?.textContent === label,
  );
  if (found === undefined) {
    throw new Error(`No step ${label}`);
  }
  return found;
}

/** The guide's own Back, Next, Skip, or Finish button, at the foot of the step. */
function footButton(label: string): HTMLButtonElement {
  const found = Array.from(root.querySelectorAll<HTMLButtonElement>(".setup-actions button")).find(
    (candidate) => candidate.textContent === label,
  );
  if (found === undefined) {
    throw new Error(`No foot button ${label}`);
  }
  return found;
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  app?.dispose();
  app = null;
  setInvoker(null);
  vi.useRealTimers();
});

describe("the first-run setup guide (ADR-0152)", () => {
  it("opens on the first step in place of the pages while setup is not finished", async () => {
    await start(() => fresh());
    expect(nav().hidden).toBe(true);
    expect(root.querySelector(".settings-window")?.classList.contains("setup")).toBe(true);
    expect(eyebrow()).toBe("Step 1 of 5");
    expect(title()).toBe("Choose your workspace root");
    expect(currentStep()).toBe("Workspace root");
    expect(
      Array.from(root.querySelectorAll(".setup-step-label")).map((label) => label.textContent),
    ).toEqual([
      "Workspace root",
      "Toolchains",
      "Source control",
      "Model connections",
      "First workspace",
      "Done",
    ]);
    // Opening the guide reads and records nothing.
    expect(ipc.calls.map((call) => call.command)).toEqual(["settings_overview"]);
  });

  it("shows the pages, not the guide, once setup is finished", async () => {
    await start(() => fresh({ setup_finished: true }));
    expect(nav().hidden).toBe(false);
    expect(root.querySelector(".setup-steps")).toBeNull();
    expect(title()).toBe("All workspaces");
  });

  it("walks the five steps in order with Skip and Back, and ends on the summary", async () => {
    await start(() => fresh());
    expect(footButton("Back").disabled).toBe(true);
    const titles = [title()];
    for (let step = 0; step < 5; step += 1) {
      // Nothing is recorded, so every step offers Skip, not Next.
      footButton("Skip").click();
      titles.push(title());
    }
    expect(titles).toEqual(SETUP_STEPS.map((step) => step.title));
    expect(eyebrow()).toBe("Setup");
    expect(currentStep()).toBe("Done");
    expect(root.textContent).toContain("Workspace root");
    expect(root.textContent).toContain("Not set");
    // The last step offers Finish instead of Skip setup.
    expect(() => buttonByText(root, SKIP_SETUP_LABEL)).toThrow();
    footButton("Back").click();
    expect(title()).toBe("Register your first workspace");
    // Moving between steps reads and records nothing.
    expect(ipc.calls.map((call) => call.command)).toEqual(["settings_overview"]);
  });

  it("jumps to a step from the step list and moves focus to its title", async () => {
    await start(() => fresh());
    stepButton("Model connections").click();
    expect(title()).toBe("Connect a model");
    expect(document.activeElement).toBe(root.querySelector("h2.page-title"));
    // The Connections page's cards, with its add form.
    expect(root.textContent).toContain("Active connection");
    expect(root.textContent).toContain("Add connection");
  });

  it("chooses the workspace root through the same command as the Workspaces page", async () => {
    let current = fresh();
    await start(() => current, {
      settings_choose_root: () => {
        current = fresh({ revision: 1, development_root: "/home/dev" });
        return current;
      },
    });
    buttonByText(root, "Choose folder…").click();
    await settle();
    expect(ipc.callsTo("settings_choose_root")).toEqual([
      { command: "settings_choose_root", args: { revision: 0 } },
    ]);
    // The step is now done: it is checked in the list and offers Next.
    expect(stepButton("Workspace root").getAttribute("aria-label")).toBe("Workspace root, done");
    expect(footButton("Next").classList.contains("primary")).toBe(true);
    // A change leaves the operator on the step they were on.
    expect(title()).toBe("Choose your workspace root");
  });

  it("shows the worktree root and what a fetch at session start needs (ADR-0164)", async () => {
    let current = fresh({ revision: 2, development_root: "/home/dev" });
    current = { ...current, worktree_root_default: "/home/dev/.worktrees" };
    await start(() => current, {
      settings_choose_worktree_root: () => {
        current = { ...current, revision: 3, worktree_root: "/srv/trees" };
        return current;
      },
    });
    const card = root.querySelector(".worktree-root") as HTMLElement;
    expect(card.textContent).toContain("/home/dev/.worktrees (default)");
    expect(root.textContent).toContain(WORKTREE_NOTE);
    for (const need of [
      "execute, read, write, and task networking preferences set to Allow or Ask",
      "Git toolchain profile",
      "source control account for a private remote",
      "A worktree without a fetch needs none of these.",
      "the branch that origin/HEAD points to, or else the first of origin/main, origin/master, main, and master",
    ]) {
      expect(WORKTREE_NOTE).toContain(need);
    }
    buttonByText(card, "Choose…").click();
    await settle();
    expect(ipc.callsTo("settings_choose_worktree_root")).toEqual([
      { command: "settings_choose_worktree_root", args: { revision: 2 } },
    ]);
    expect(title()).toBe("Choose your workspace root");
    stepButton("Done").click();
    expect(root.querySelector(".facts")?.textContent).toContain("Worktree root/srv/trees");
  });

  it("offers toolchain discovery and the source control accounts and Git identity", async () => {
    await start(() => fresh());
    stepButton("Toolchains").click();
    expect(root.textContent).toContain("Toolchain profiles");
    expect(buttonByText(root, DISCOVER_LABEL)).toBeDefined();
    stepButton("Source control").click();
    buttonByText(root, "Add account…").click();
    expect(root.querySelector("select#new-account-kind")).not.toBeNull();
    expect(buttonByText(root, "Save Git identity")).toBeDefined();
  });

  it("asks for the root first on the workspace step and disables registration", async () => {
    await start(() => fresh());
    stepButton("First workspace").click();
    expect(root.textContent).toContain(ROOT_FIRST);
    expect(buttonByText(root, REGISTER_LABEL).disabled).toBe(true);
  });

  it("registers a workspace and shows the one that was added, not the first", async () => {
    const existing = workspace(FIRST, "/home/dev/old");
    let current = fresh({ revision: 4, development_root: "/home/dev", workspaces: [existing] });
    await start(() => current, {
      settings_register_workspace: () => {
        current = {
          ...current,
          revision: 5,
          workspaces: [existing, workspace(SECOND, "/home/dev/new")],
        };
        return { ...current, registered_workspace_id: SECOND };
      },
    });
    stepButton("First workspace").click();
    expect(root.querySelector(".workspace-title")?.textContent).toContain("/home/dev/old");
    buttonByText(root, REGISTER_LABEL).click();
    await settle();
    expect(ipc.callsTo("settings_register_workspace")).toEqual([
      { command: "settings_register_workspace", args: { revision: 4 } },
    ]);
    expect(root.querySelector(".workspace-title")?.textContent).toContain("/home/dev/new");
    // The guide shows the workspace's permissions but not its removal.
    expect(root.textContent).toContain("Permissions");
    expect(() => buttonByText(root, "Remove workspace")).toThrow();
  });

  it("shows an existing workspace whose folder was registered again", async () => {
    const first = workspace(FIRST, "/home/dev/first");
    const second = workspace(SECOND, "/home/dev/second");
    const current = fresh({
      revision: 4,
      development_root: "/home/dev",
      workspaces: [first, second],
    });
    await start(() => current, {
      // Core reuses the existing workspace's identifier, so nothing is added.
      settings_register_workspace: () => ({ ...current, registered_workspace_id: SECOND }),
    });
    stepButton("First workspace").click();
    expect(root.querySelector(".workspace-title")?.textContent).toContain("/home/dev/first");
    buttonByText(root, REGISTER_LABEL).click();
    await settle();
    expect(root.querySelector(".workspace-title")?.textContent).toContain("/home/dev/second");
  });

  it("records the finish, then shows the pages", async () => {
    let current = fresh({ development_root: "/home/dev", revision: 1 });
    await start(() => current, {
      settings_finish_setup: () => {
        current = { ...current, setup_finished: true };
        return current;
      },
    });
    stepButton("Done").click();
    expect(root.textContent).toContain("/home/dev");
    footButton(FINISH_LABEL).click();
    await settle();
    // It grants nothing, so it sends no revision.
    expect(ipc.callsTo("settings_finish_setup")).toEqual([
      { command: "settings_finish_setup", args: {} },
    ]);
    expect(nav().hidden).toBe(false);
    expect(root.querySelector(".setup-steps")).toBeNull();
    expect(title()).toBe("All workspaces");
    // Later reads do not reopen it.
    window.dispatchEvent(new Event("focus"));
    await settle();
    expect(root.querySelector(".setup-steps")).toBeNull();
  });

  it("records Skip setup the same way from any step", async () => {
    let current = fresh();
    await start(() => current, {
      settings_finish_setup: () => {
        current = { ...current, setup_finished: true };
        return current;
      },
    });
    stepButton("Source control").click();
    buttonByText(root, SKIP_SETUP_LABEL).click();
    await settle();
    expect(ipc.callsTo("settings_finish_setup")).toHaveLength(1);
    expect(root.querySelector(".setup-steps")).toBeNull();
  });

  it("stays on the step with the error when the finish cannot be recorded", async () => {
    await start(() => fresh(), {
      settings_finish_setup: () => rejection("setup", "OMGCode could not record it."),
    });
    stepButton("Toolchains").click();
    buttonByText(root, SKIP_SETUP_LABEL).click();
    await settle();
    expect(title()).toBe("Find your toolchains");
    expect(root.querySelector(".change-error")?.textContent).toContain("(setup)");
  });

  it("does not reopen on a later read once the operator has left it some other way", async () => {
    // A read that still says not finished, after the window was scoped and unscoped, keeps the
    // operator where they are rather than throwing them back to step one.
    let current = fresh({ development_root: "/home/dev" });
    await start(() => current);
    stepButton("Model connections").click();
    current = { ...current, revision: 2 };
    window.dispatchEvent(new Event("focus"));
    await settle();
    expect(title()).toBe("Connect a model");
  });

  it("yields to a scope from the main window and returns with All settings", async () => {
    const scoped = workspace(FIRST, "/home/dev/project");
    let current = fresh({
      development_root: "/home/dev",
      workspaces: [scoped],
      scope: { workspace_id: FIRST },
    });
    await start(() => current, {
      settings_clear_scope: () => {
        current = { ...current, scope: null };
        return current;
      },
    });
    expect(root.querySelector(".setup-steps")).toBeNull();
    expect(root.querySelector(".workspace-title")?.textContent).toContain("/home/dev/project");
    buttonByText(root, "All settings").click();
    await settle();
    expect(title()).toBe("Choose your workspace root");
  });

  it("opens again from Setup guide in the navigation", async () => {
    await start(() => fresh({ setup_finished: true }));
    buttonByText(nav(), SETUP_GUIDE_LABEL).click();
    expect(nav().hidden).toBe(true);
    expect(title()).toBe("Choose your workspace root");
    expect(ipc.calls.map((call) => call.command)).toEqual(["settings_overview"]);
  });

  it("disables the step list and buttons while a change waits", async () => {
    let finish: (value: SettingsOverview) => void = () => undefined;
    await start(() => fresh(), {
      settings_choose_root: () =>
        new Promise<SettingsOverview>((resolve) => {
          finish = resolve;
        }),
    });
    buttonByText(root, "Choose folder…").click();
    await settle();
    expect((root.querySelector("fieldset.settings-body") as HTMLFieldSetElement).disabled).toBe(
      true,
    );
    expect(root.querySelector("fieldset.settings-body")?.contains(stepButton("Done"))).toBe(true);
    expect(root.querySelector("fieldset.settings-body")?.contains(footButton("Skip"))).toBe(true);
    finish(fresh({ revision: 1, development_root: "/home/dev" }));
    await settle();
  });

  it("shows untrusted folder text as text in the summary", async () => {
    await start(() => fresh({ development_root: HOSTILE.img }));
    stepButton("Done").click();
    expect(root.querySelector("img")).toBeNull();
    expect(root.querySelector(".facts")?.textContent).toContain("<img");
  });

  it("marks a step done only when what it asks for is recorded", () => {
    const empty = fresh();
    for (const step of SETUP_STEPS) {
      expect(stepComplete(step.id, empty)).toBe(false);
    }
    const full = fresh({
      development_root: "/home/dev",
      workspaces: [workspace(FIRST, "/home/dev/a")],
      toolchain_profiles: [
        {
          name: "rust",
          platform: "linux",
          read_only_roots: [],
          path_entries: [],
          environment_names: [],
        },
      ],
      review_hosts: [
        {
          name: "work",
          kind: "github",
          kind_label: "GitHub",
          base_url: null,
          organization: null,
          rest_origin: "https://api.github.com",
          token_readable: true,
          credential_manager: null,
          username: "x-access-token",
          sign_in: null,
        },
      ],
      provider_profiles: [
        {
          name: "lms",
          kind: "lm_studio",
          auth: "none",
          endpoint: "http://127.0.0.1:1234/v1",
          credential_bound: false,
          selectable: true,
          active: true,
          account_label: null,
        },
      ],
    });
    expect(SETUP_STEPS.map((step) => stepComplete(step.id, full))).toEqual([
      true,
      true,
      true,
      true,
      true,
      false,
    ]);
  });
});

describe("the mock backend's setup marker", () => {
  it("starts set up and records a finish", async () => {
    const { invoke } = createMockBackend(() => 0);
    const start = (await invoke("settings_overview", {})) as SettingsOverview;
    expect(start.setup_finished).toBe(true);
    const finished = (await invoke("settings_finish_setup", {})) as SettingsOverview;
    expect(finished.setup_finished).toBe(true);
    expect(finished.revision).toBe(start.revision);
  });
});
