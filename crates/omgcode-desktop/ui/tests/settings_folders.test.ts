import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type {
  GrantedFolderView,
  SettingsOverview,
  WorkspaceSettingsView,
  WriteToolAccess,
} from "../src/ipc/types";
import { NOTHING_CHANGED, type SettingsApp, startSettings } from "../src/settings/app";
import {
  ADD_FOLDER_LABEL,
  FOLDERS_FULL,
  GRANTED_FOLDERS_EMPTY,
  GRANTED_FOLDERS_HELP,
  GRANTED_FOLDERS_SANDBOX_HELP,
  MAX_GRANTED_FOLDERS,
  NEED_ONE_FLAG,
} from "../src/settings/granted_folders";
import {
  buttonByLabel,
  buttonByText,
  chatDefaultsView,
  type FakeIpc,
  installFakeIpc,
  mountRoot,
  rejection,
  settle,
} from "./helpers";

const A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const G1 = "00000000-0000-4000-8002-000000000001";
const G2 = "00000000-0000-4000-8002-000000000002";
const ALL_TOOLS: WriteToolAccess = {
  edit: "allow",
  multi_edit: "allow",
  create: "allow",
  rename: "allow",
  delete: "allow",
  create_directory: "allow",
};

function folder(id: string, name: string, extra: Partial<GrantedFolderView> = {}) {
  return {
    id,
    name,
    folder_display: `/srv/${name}`,
    read: true,
    write: false,
    execute: false,
    ...extra,
  } satisfies GrantedFolderView;
}

function workspace(folders: GrantedFolderView[]) {
  return {
    workspace_id: A,
    parent_workspace_id: null,
    worktree_branch: null,
    folder_display: "/home/dev/a",
    model_tools: true,
    read: "allow",
    write: "prompt",
    execute: "deny",
    task_network: "deny",
    host_services: "deny",
    web_fetch: "deny",
    git: "deny",
    web_fetch_hosts: [],
    git_worker: { state: "ready", folder_display: null },
    granted_folders: folders,
    profiles: [],
    source_control_accounts: [],
    write_tools: { ...ALL_TOOLS },
    package_cache_root: null,
    instructions: "",
    instructions_max_bytes: 16_360,
  } satisfies WorkspaceSettingsView;
}

function overview(
  folders: GrantedFolderView[],
  extra: Partial<SettingsOverview> = {},
): SettingsOverview {
  return {
    revision: 3,
    development_root: "/home/dev",
    worktree_root: null,
    worktree_root_default: null,
    workspaces: [workspace(folders)],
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
    chat: chatDefaultsView(),
    review_hosts: [],
    git_identity: null,
    scope: null,
    setup_finished: true,
    ...extra,
  };
}

let app: SettingsApp | null = null;
let root: HTMLElement;
let ipc: FakeIpc;

/** Opens the window on the workspace page, as the operator reaches it from the navigation. */
async function start(
  reply: () => SettingsOverview,
  more: Record<string, (args: Record<string, unknown>) => unknown> = {},
): Promise<void> {
  app?.dispose();
  ipc = installFakeIpc({ settings_overview: reply, ...more });
  root = mountRoot();
  app = startSettings(root);
  await settle();
  root.querySelector<HTMLButtonElement>(".nav-child")?.click();
}

function box(name: string): HTMLInputElement {
  const found = Array.from(root.querySelectorAll<HTMLInputElement>("input[type=checkbox]")).find(
    (input) => input.getAttribute("aria-label") === name,
  );
  if (found === undefined) {
    throw new Error(`No checkbox named ${name}`);
  }
  return found;
}

function tick(name: string, checked: boolean): void {
  const input = box(name);
  input.checked = checked;
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

const NEXT = "Read, Operations for the next folder";
const WRITE_NEXT = "Write, Operations for the next folder";
const EXECUTE_NEXT = "Execute, Operations for the next folder";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  app?.dispose();
  app = null;
  vi.useRealTimers();
  setInvoker(null);
});

describe("granted folders in the settings window", () => {
  it("lists each folder with its name, display text, and ticked operations", async () => {
    await start(() =>
      overview([folder(G1, "docs"), folder(G2, "tools", { read: false, execute: true })]),
    );
    const rows = Array.from(root.querySelectorAll(".granted-folder"));
    expect(rows).toHaveLength(2);
    expect(rows[0]?.textContent).toContain("docs");
    expect(rows[0]?.textContent).toContain("/srv/docs");
    expect(root.querySelector(".granted-folder-count")?.textContent).toBe("2 of 16");
    expect(root.textContent).toContain(GRANTED_FOLDERS_HELP);
    expect([
      box("Read docs").checked,
      box("Write docs").checked,
      box("Execute docs").checked,
    ]).toEqual([true, false, false]);
    expect([
      box("Read tools").checked,
      box("Write tools").checked,
      box("Execute tools").checked,
    ]).toEqual([false, false, true]);
  });

  it("says no folder is granted, and offers the add control with Read ticked", async () => {
    await start(() => overview([]));
    expect(root.textContent).toContain(GRANTED_FOLDERS_EMPTY);
    expect(box(NEXT).checked).toBe(true);
    expect(box(WRITE_NEXT).checked).toBe(false);
    expect(box(EXECUTE_NEXT).checked).toBe(false);
    expect(buttonByText(root, ADD_FOLDER_LABEL).disabled).toBe(false);
  });

  it("mentions the permission change only where the sandbox has one to make", async () => {
    await start(() => overview([]));
    expect(root.textContent).not.toContain(GRANTED_FOLDERS_SANDBOX_HELP);
    await start(() => overview([], { container_grants_supported: true }));
    expect(root.textContent).toContain(GRANTED_FOLDERS_SANDBOX_HELP);
  });

  it("sends the flags and the revision to add, and never a path or a name", async () => {
    await start(() => overview([]), {
      settings_add_granted_folder: () =>
        overview([folder(G1, "docs", { write: true, execute: true })], { revision: 4 }),
    });
    // Write without Read is kept only with Execute, where a command can still change the folder.
    tick(EXECUTE_NEXT, true);
    tick(WRITE_NEXT, true);
    tick(NEXT, false);
    buttonByText(root, ADD_FOLDER_LABEL).click();
    await settle();
    const calls = ipc.callsTo("settings_add_granted_folder");
    expect(calls).toHaveLength(1);
    expect(calls[0]?.args).toEqual({
      revision: 3,
      workspace_id: A,
      read: false,
      write: true,
      execute: true,
    });
    expect(root.querySelectorAll(".granted-folder")).toHaveLength(1);
  });

  it("will not add with nothing ticked", async () => {
    await start(() => overview([]));
    tick(NEXT, false);
    const choose = buttonByText(root, ADD_FOLDER_LABEL);
    expect(choose.disabled).toBe(true);
    expect(root.textContent).toContain(NEED_ONE_FLAG);
    choose.click();
    await settle();
    expect(ipc.callsTo("settings_add_granted_folder")).toHaveLength(0);
    tick(EXECUTE_NEXT, true);
    expect(buttonByText(root, ADD_FOLDER_LABEL).disabled).toBe(false);
  });

  it("keeps the ticked operations for the next folder", async () => {
    await start(() => overview([]), {
      settings_add_granted_folder: () => overview([folder(G1, "docs")], { revision: 4 }),
    });
    tick(WRITE_NEXT, true);
    buttonByText(root, ADD_FOLDER_LABEL).click();
    await settle();
    expect(box(WRITE_NEXT).checked).toBe(true);
  });

  it("sends the whole new set when an operation is ticked or unticked", async () => {
    await start(() => overview([folder(G1, "docs", { write: true })]), {
      settings_set_granted_folder_access: () => overview([folder(G1, "docs")], { revision: 4 }),
    });
    tick("Execute docs", true);
    await settle();
    tick("Write docs", false);
    await settle();
    const calls = ipc.callsTo("settings_set_granted_folder_access");
    expect(calls.map((call) => call.args)).toEqual([
      { revision: 3, grant_id: G1, read: true, write: true, execute: true },
      { revision: 4, grant_id: G1, read: true, write: false, execute: false },
    ]);
  });

  it("ticks Read with Write on a folder, because every write reads first", async () => {
    await start(() => overview([folder(G1, "docs", { read: false, execute: true })]), {
      settings_set_granted_folder_access: () => overview([folder(G1, "docs")], { revision: 4 }),
    });
    tick("Write docs", true);
    await settle();
    expect(ipc.callsTo("settings_set_granted_folder_access").map((call) => call.args)).toEqual([
      { revision: 3, grant_id: G1, read: true, write: true, execute: true },
    ]);
  });

  it("clears Write with Read unless Execute is ticked", async () => {
    await start(
      () =>
        overview([
          folder(G1, "docs", { write: true }),
          folder(G2, "tools", { write: true, execute: true }),
        ]),
      {
        settings_set_granted_folder_access: () => overview([folder(G1, "docs")], { revision: 4 }),
      },
    );
    tick("Read docs", false);
    await settle();
    tick("Read tools", false);
    await settle();
    expect(ipc.callsTo("settings_set_granted_folder_access").map((call) => call.args)).toEqual([
      // Nothing is left ticked, so that one is not sent; this is the second folder.
      { revision: 3, grant_id: G2, read: false, write: true, execute: true },
    ]);
  });

  it("clears Write when Execute is cleared with Read off", async () => {
    await start(() => overview([folder(G1, "docs", { read: false, write: true, execute: true })]), {
      settings_set_granted_folder_access: () => overview([folder(G1, "docs")], { revision: 4 }),
    });
    tick("Execute docs", false);
    await settle();
    // The proposed access is empty. Keep the recorded flags and send no change.
    expect(ipc.callsTo("settings_set_granted_folder_access")).toHaveLength(0);
    expect(box("Write docs").checked).toBe(true);
    expect(box("Execute docs").checked).toBe(true);
  });

  it("keeps the add control's boxes in step: Write ticks Read, and clearing Read clears Write", async () => {
    await start(() => overview([]));
    tick(WRITE_NEXT, true);
    expect(box(NEXT).checked).toBe(true);
    expect(box(WRITE_NEXT).checked).toBe(true);
    tick(NEXT, false);
    expect(box(WRITE_NEXT).checked).toBe(false);
    tick(EXECUTE_NEXT, true);
    tick(WRITE_NEXT, true);
    tick(NEXT, false);
    expect(box(WRITE_NEXT).checked).toBe(true);
    expect(box(EXECUTE_NEXT).checked).toBe(true);
  });

  it("says in its help that Write needs Read", async () => {
    await start(() => overview([]));
    expect(GRANTED_FOLDERS_HELP).toContain("needs Read too");
    expect(root.textContent).toContain(GRANTED_FOLDERS_HELP);
  });

  it("does not send a set with nothing ticked, and draws the folder as it was", async () => {
    await start(() => overview([folder(G1, "docs")]));
    tick("Read docs", false);
    await settle();
    expect(ipc.callsTo("settings_set_granted_folder_access")).toHaveLength(0);
    expect(box("Read docs").checked).toBe(true);
  });

  it("gives every tick box a stable identifier from its folder and operation", async () => {
    await start(() => overview([folder(G1, "docs"), folder(G2, "tools")]));
    const ids = Array.from(root.querySelectorAll<HTMLInputElement>("input[type=checkbox]"))
      .map((input) => input.id)
      .filter((id) => id.startsWith("folder-"));
    expect(ids).toContain(`folder-${G1}-read`);
    expect(ids).toContain(`folder-${G2}-execute`);
    expect(ids).toContain(`folder-add-${A}-write`);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids).toHaveLength(9);
  });

  it("keeps keyboard focus on a tick box the window draws again", async () => {
    await start(() => overview([folder(G1, "docs")]));
    box("Read docs").focus();
    tick("Read docs", false);
    await settle();
    expect(document.activeElement?.id).toBe(`folder-${G1}-read`);
  });

  it("offers Apply again only for an Execute folder where the sandbox has permissions", async () => {
    const folders = [
      folder(G1, "docs", { execute: true }),
      folder(G2, "notes", { execute: false }),
    ];
    await start(() => overview(folders, { container_grants_supported: true }));
    expect(buttonByLabel(root, "Apply docs again")).toBeDefined();
    expect(root.querySelector('button[aria-label="Apply notes again"]')).toBeNull();

    await start(() => overview(folders, { container_grants_supported: false }));
    expect(root.querySelector('button[aria-label="Apply docs again"]')).toBeNull();
  });

  it("sends the recorded flags unchanged to finish a change that failed halfway", async () => {
    // The record already shows the widened set, so a tick would clear it; Apply again sends it as is.
    await start(
      () =>
        overview([folder(G1, "docs", { read: true, write: true, execute: true })], {
          container_grants_supported: true,
        }),
      {
        settings_set_granted_folder_access: () =>
          overview([folder(G1, "docs", { read: true, write: true, execute: true })], {
            revision: 4,
            container_grants_supported: true,
          }),
      },
    );
    buttonByLabel(root, "Apply docs again").click();
    await settle();
    expect(ipc.callsTo("settings_set_granted_folder_access").map((call) => call.args)).toEqual([
      { revision: 3, grant_id: G1, read: true, write: true, execute: true },
    ]);
    expect(box("Execute docs").checked).toBe(true);
  });

  it("removes the named folder by its identifier", async () => {
    await start(() => overview([folder(G1, "docs"), folder(G2, "tools")]), {
      settings_remove_granted_folder: () => overview([folder(G2, "tools")], { revision: 4 }),
    });
    buttonByLabel(root, "Remove folder docs").click();
    await settle();
    expect(ipc.callsTo("settings_remove_granted_folder")[0]?.args).toEqual({
      revision: 3,
      grant_id: G1,
    });
    expect(root.querySelectorAll(".granted-folder")).toHaveLength(1);
  });

  it("shows a refusal from Rust and keeps the list as it was", async () => {
    await start(() => overview([]), {
      settings_add_granted_folder: () =>
        rejection(
          "control",
          "container grant refused: a granted folder must not be the workspace, contain it, or lie inside it",
        ),
    });
    buttonByText(root, ADD_FOLDER_LABEL).click();
    await settle();
    expect(root.querySelector(".change-error")?.textContent).toContain("(control)");
    expect(root.querySelector(".change-error")?.textContent).toContain("must not be the workspace");
    expect(root.querySelectorAll(".granted-folder")).toHaveLength(0);
  });

  it("says nothing changed when the operator cancels a dialog", async () => {
    await start(() => overview([]), {
      settings_add_granted_folder: () => rejection("cancelled", "The change was cancelled."),
    });
    buttonByText(root, ADD_FOLDER_LABEL).click();
    await settle();
    expect(root.textContent).toContain(NOTHING_CHANGED);
    expect(root.querySelector<HTMLElement>(".change-error")?.hidden).toBe(true);
  });

  it("stops offering to add at the most a workspace may hold", async () => {
    const full = Array.from({ length: MAX_GRANTED_FOLDERS }, (_, index) =>
      folder(`00000000-0000-4000-8002-${String(index + 1).padStart(12, "0")}`, `f${index}`),
    );
    await start(() => overview(full));
    expect(root.querySelector(".granted-folder-count")?.textContent).toBe("16 of 16");
    expect(root.textContent).toContain(FOLDERS_FULL);
    expect(buttonByText(root, ADD_FOLDER_LABEL).disabled).toBe(true);
  });

  it("shows hostile folder text as text and neutralises direction controls", async () => {
    const hostile = folder(G1, "<img src=x onerror=alert(1)>", {
      folder_display: "/srv/\u202egpj.exe<script>1</script>",
    });
    await start(() => overview([hostile]));
    expect(root.querySelector(".granted-folder img, .granted-folder script")).toBeNull();
    const row = root.querySelector(".granted-folder");
    expect(row?.textContent).toContain("<img src=x onerror=alert(1)>");
    expect(row?.textContent).not.toContain("\u202e");
  });
});
