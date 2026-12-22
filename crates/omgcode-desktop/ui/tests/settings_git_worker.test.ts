import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type {
  GitWorkerState,
  GitWorkerView,
  SettingsOverview,
  WorkspaceSettingsView,
} from "../src/ipc/types";
import { createMockBackend } from "../src/mock/backend";
import { type SettingsApp, startSettings } from "../src/settings/app";
import { REPAIR_ACCESS_HELP, REPAIR_ACCESS_LABEL } from "../src/settings/execution_forms";
import {
  GIT_WORKER_GRANT_LABEL,
  GIT_WORKER_HELP,
  gitWorkerMessage,
} from "../src/settings/git_worker";
import {
  buttonByText,
  chatDefaultsView,
  type FakeIpc,
  installFakeIpc,
  mountRoot,
  rejection,
  settle,
} from "./helpers";

const A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const RELEASE = "C:\\Users\\you\\Downloads\\omgcode-windows-x86_64";

function workspace(worker: GitWorkerView) {
  return {
    workspace_id: A,
    parent_workspace_id: null,
    worktree_branch: null,
    folder_display: "C:\\dev\\a",
    model_tools: true,
    read: "allow",
    write: "allow",
    execute: "allow",
    task_network: "deny",
    host_services: "deny",
    web_fetch: "deny",
    git: "prompt",
    git_worker: worker,
    web_fetch_hosts: [],
    granted_folders: [],
    profiles: [],
    source_control_accounts: [],
    write_tools: {
      edit: "allow",
      multi_edit: "allow",
      create: "allow",
      rename: "allow",
      delete: "allow",
      create_directory: "allow",
    },
    package_cache_root: null,
    instructions: "",
    instructions_max_bytes: 16_360,
  } satisfies WorkspaceSettingsView;
}

function overview(worker: GitWorkerView, extra: Partial<SettingsOverview> = {}): SettingsOverview {
  return {
    revision: 3,
    development_root: "C:\\dev",
    worktree_root: null,
    worktree_root_default: null,
    workspaces: [workspace(worker)],
    connection: {
      endpoint: "http://127.0.0.1:1234/v1",
      source: "active",
      profile: null,
      kind: null,
      selectable: true,
    },
    provider_profiles: [],
    toolchain_profiles: [],
    profile_platform: "windows",
    package_profiles: [],
    container_grants: [],
    container_grants_supported: true,
    skills: [],
    chat: chatDefaultsView(),
    review_hosts: [],
    git_identity: null,
    scope: null,
    setup_finished: true,
    ...extra,
  };
}

const NOT_GRANTED: GitWorkerView = { state: "folder_not_granted", folder_display: RELEASE };
const READY: GitWorkerView = { state: "ready", folder_display: null };

let app: SettingsApp | null = null;
let root: HTMLElement;
let ipc: FakeIpc;

/** Opens the window on the workspace page, as the operator reaches it from the navigation. */
async function start(
  reply: () => SettingsOverview,
  more: Record<string, (args: Record<string, unknown>) => unknown> = {},
): Promise<void> {
  ipc = installFakeIpc({ settings_overview: reply, ...more });
  root = mountRoot();
  app = startSettings(root);
  await settle();
  root.querySelector<HTMLButtonElement>(".nav-child")?.click();
}

function workerBlock(): HTMLElement {
  const found = root.querySelector<HTMLElement>(".git-worker");
  if (found === null) {
    throw new Error("No Git worker block");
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

describe("the Git worker line", () => {
  it("sits in the Permissions card and says when the worker can start", async () => {
    await start(() => overview(READY));
    const line = workerBlock();
    expect(line.closest(".block")?.querySelector("h3")?.textContent).toBe("Permissions");
    expect(line.textContent).toContain("Git worker");
    expect(line.textContent).toContain("Ready");
    expect(line.textContent).toContain(gitWorkerMessage("ready"));
    expect(line.querySelector("button")?.textContent ?? "").not.toContain(GIT_WORKER_GRANT_LABEL);
    expect(GIT_WORKER_HELP).toContain("omgcode executable");
  });

  it("names the worker's folder and offers its grant when the sandbox cannot read it", async () => {
    await start(() => overview(NOT_GRANTED));
    const line = workerBlock();
    expect(line.textContent).toContain("Not offered");
    expect(line.textContent).toContain(gitWorkerMessage("folder_not_granted"));
    expect(line.querySelector(".git-worker-folder")?.textContent).toBe(RELEASE);
    expect(buttonByText(line, GIT_WORKER_GRANT_LABEL)).toBeTruthy();
  });

  it.each<GitWorkerState>([
    "no_program",
    "unavailable",
    "grants_unsettled",
    "folder_unavailable",
    "workspace_not_granted",
  ])("explains %s and offers no grant", async (state) => {
    await start(() => overview({ state, folder_display: null }));
    const line = workerBlock();
    expect(line.textContent).toContain("Not offered");
    expect(line.textContent).toContain(gitWorkerMessage(state));
    expect(line.querySelector(".git-worker-folder")).toBeNull();
    expect(() => buttonByText(line, GIT_WORKER_GRANT_LABEL)).toThrow();
  });

  it("sends the revision and the workspace only, and shows the state Rust returns", async () => {
    await start(() => overview(NOT_GRANTED), {
      settings_grant_git_worker_folder: () =>
        overview({ state: "workspace_not_granted", folder_display: null }, { revision: 4 }),
    });
    buttonByText(workerBlock(), GIT_WORKER_GRANT_LABEL).click();
    await settle();
    expect(ipc.callsTo("settings_grant_git_worker_folder")[0]?.args).toEqual({
      revision: 3,
      workspace_id: A,
    });
    expect(workerBlock().textContent).toContain(gitWorkerMessage("workspace_not_granted"));
    expect(() => buttonByText(workerBlock(), GIT_WORKER_GRANT_LABEL)).toThrow();
  });

  it.each<GitWorkerState>(["folder_not_granted", "workspace_not_granted", "grants_unsettled"])(
    "offers the repair for %s and sends the revision only",
    async (state) => {
      await start(() => overview({ state, folder_display: null }), {
        settings_repair_access: () => overview(READY, { revision: 4 }),
      });
      buttonByText(workerBlock(), REPAIR_ACCESS_LABEL).click();
      await settle();
      expect(ipc.callsTo("settings_repair_access")[0]?.args).toEqual({ revision: 3 });
      expect(workerBlock().textContent).toContain(gitWorkerMessage("ready"));
      expect(() => buttonByText(workerBlock(), REPAIR_ACCESS_LABEL)).toThrow();
    },
  );

  it.each<GitWorkerState>(["no_program", "unavailable", "folder_unavailable"])(
    "offers no repair for %s, which no grant causes",
    async (state) => {
      await start(() => overview({ state, folder_display: null }));
      expect(() => buttonByText(workerBlock(), REPAIR_ACCESS_LABEL)).toThrow();
    },
  );

  it("offers the repair on the Sandbox grants page, and only on Windows", async () => {
    let supported = true;
    await start(() => overview(READY, { container_grants_supported: supported }), {
      settings_repair_access: () => rejection("nothing_to_repair", "Every grant is in place."),
    });
    buttonByText(root, "Sandbox grants").click();
    expect(root.textContent).toContain(REPAIR_ACCESS_HELP);
    buttonByText(root, REPAIR_ACCESS_LABEL).click();
    await settle();
    expect(ipc.callsTo("settings_repair_access")[0]?.args).toEqual({ revision: 3 });
    expect(root.textContent).toContain("Every grant is in place.");

    supported = false;
    await app?.refresh();
    await settle();
    expect(() => buttonByText(root, REPAIR_ACCESS_LABEL)).toThrow();
  });

  it("keeps the line when the grant is refused", async () => {
    await start(() => overview(NOT_GRANTED), {
      settings_grant_git_worker_folder: () =>
        rejection(
          "invalid_request",
          "The Git worker's folder is a drive root, your home folder, or one of its ancestors.",
        ),
    });
    buttonByText(workerBlock(), GIT_WORKER_GRANT_LABEL).click();
    await settle();
    expect(root.textContent).toContain("drive root");
    expect(workerBlock().querySelector(".git-worker-folder")?.textContent).toBe(RELEASE);
  });

  it("shows a hostile folder name as text", async () => {
    const hostile = '<img src="x" onerror="alert(1)">';
    await start(() => overview({ state: "folder_not_granted", folder_display: hostile }));
    const folder = workerBlock().querySelector(".git-worker-folder");
    expect(folder?.textContent).toBe(hostile);
    expect(workerBlock().querySelector("img")).toBeNull();
  });
});

describe("the mock backend", () => {
  async function overviewOf(
    invoke: (command: string, args: Record<string, unknown>) => Promise<unknown>,
  ): Promise<SettingsOverview> {
    return (await invoke("settings_overview", {})) as SettingsOverview;
  }

  it("grants the worker's folder read and execute, as Rust does, and revoking undoes it", async () => {
    const { invoke } = createMockBackend();
    const before = await overviewOf(invoke);
    const first = before.workspaces[0];
    if (first === undefined) {
      throw new Error("the mock has a workspace");
    }
    expect(first.git_worker.state).toBe("folder_not_granted");

    const granted = (await invoke("settings_grant_git_worker_folder", {
      revision: before.revision,
      workspace_id: first.workspace_id,
    })) as SettingsOverview;
    const grant = granted.container_grants[0];
    expect(grant?.access).toBe("read_execute");
    expect(grant?.directory).toBe(first.git_worker.folder_display);
    // The mock workspace has no read-write grant of its own, so that is missing next.
    expect(granted.workspaces[0]?.git_worker.state).toBe("workspace_not_granted");

    await expect(
      invoke("settings_grant_git_worker_folder", {
        revision: granted.revision,
        workspace_id: first.workspace_id,
      }),
    ).rejects.toMatchObject({ code: "invalid_request" });

    const revoked = (await invoke("settings_revoke_container_grant", {
      revision: granted.revision,
      grant_id: grant?.grant_id,
    })) as SettingsOverview;
    expect(revoked.workspaces[0]?.git_worker.state).toBe("folder_not_granted");
  });

  it("repairs every workspace at once, and then has nothing to repair", async () => {
    const { invoke } = createMockBackend();
    const before = await overviewOf(invoke);
    const repaired = (await invoke("settings_repair_access", {
      revision: before.revision,
    })) as SettingsOverview;
    expect(repaired.workspaces[0]?.git_worker.state).toBe("ready");
    for (const { git_worker } of repaired.workspaces) {
      // A grant cannot help a workspace whose worker program is missing.
      expect(["ready", "no_program"]).toContain(git_worker.state);
    }
    await expect(
      invoke("settings_repair_access", { revision: repaired.revision }),
    ).rejects.toMatchObject({ code: "nothing_to_repair" });
  });

  it("repairs a revoked root of an assigned profile and a connection without grants", async () => {
    const { invoke } = createMockBackend();
    const change = async (command: string, args: Record<string, unknown> = {}) =>
      (await invoke(command, {
        revision: (await overviewOf(invoke)).revision,
        ...args,
      })) as SettingsOverview;
    const workspace_id = (await change("settings_repair_access")).workspaces[0]?.workspace_id;
    const assigned = await change("settings_assign_toolchain_profile", {
      workspace_id,
      name: "rust",
    });
    const roots = assigned.toolchain_profiles.find((p) => p.name === "rust")?.read_only_roots ?? [];
    const root = assigned.container_grants.find(
      (grant) => grant.workspace_id === workspace_id && roots.includes(grant.directory),
    );
    expect(root).toBeDefined();
    await change("settings_revoke_container_grant", { grant_id: root?.grant_id });
    const restored = await change("settings_repair_access");
    expect(
      restored.container_grants.filter(
        (grant) => grant.workspace_id === workspace_id && grant.directory === root?.directory,
      ),
    ).toHaveLength(1);

    const cached = await change("settings_choose_package_cache", { workspace_id });
    const cache = cached.workspaces.find(
      (w) => w.workspace_id === workspace_id,
    )?.package_cache_root;
    expect(cache).toBeTruthy();
    expect(
      (await change("settings_repair_access")).container_grants.filter(
        (grant) => grant.workspace_id === workspace_id && grant.directory === cache,
      ),
    ).toHaveLength(1);

    await change("settings_add_claude_code", { name: "claude" });
    await expect(change("settings_repair_access")).rejects.toMatchObject({
      code: "nothing_to_repair",
    });
    await change("settings_revoke_claude_code", { name: "claude" });
    const repaired = await change("settings_repair_access");
    expect(
      repaired.provider_profiles.find((p) => p.name === "claude")?.claude_code?.grants,
    ).toHaveLength(4);
    await expect(change("settings_repair_access")).rejects.toMatchObject({
      code: "nothing_to_repair",
    });
  });

  it("derives the state from the grants, so following the line's advice makes it ready", async () => {
    const { invoke } = createMockBackend();
    const before = await overviewOf(invoke);
    const workspaceId = before.workspaces[0]?.workspace_id;
    const granted = (await invoke("settings_grant_git_worker_folder", {
      revision: before.revision,
      workspace_id: workspaceId,
    })) as SettingsOverview;
    expect(granted.workspaces[0]?.git_worker.state).toBe("workspace_not_granted");
    expect(gitWorkerMessage("workspace_not_granted")).toContain("Grant the workspace folder…");

    // The generic grant the sentence names, not the worker's own command.
    const own = (await invoke("settings_grant_container_folder", {
      revision: granted.revision,
      workspace_id: workspaceId,
      access: "read_write",
    })) as SettingsOverview;
    expect(own.workspaces[0]?.git_worker.state).toBe("ready");
    expect((await overviewOf(invoke)).workspaces[0]?.git_worker.state).toBe("ready");

    // Revoking the workspace grant takes the worker back to the missing piece.
    const workspaceGrant = own.container_grants.find((g) => g.access === "read_write");
    const revoked = (await invoke("settings_revoke_container_grant", {
      revision: own.revision,
      grant_id: workspaceGrant?.grant_id,
    })) as SettingsOverview;
    expect(revoked.workspaces[0]?.git_worker.state).toBe("workspace_not_granted");
  });
});
