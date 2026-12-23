import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type {
  ConnectionChoice,
  SessionSetup,
  SessionSummary,
  SourceControlAccountChoice,
  WorkspaceChoice,
} from "../src/ipc/types";
import {
  CLOUD_SUFFIX,
  CLOUD_WARNING,
  EMPTY_NOTE,
  HOSTED_WARNING,
  UNLISTED_SUFFIX,
} from "../src/main/model_picker";
import {
  ACCOUNT_HELP,
  createNewSessionDialog,
  FETCH_HELP,
  type NewSessionDialog,
  NO_ACCOUNTS,
} from "../src/main/new_session";
import {
  buttonByText,
  choose,
  connectionStatus,
  type FakeIpc,
  type Handler,
  installFakeIpc,
  rejection,
  session,
  settle,
} from "./helpers";

const WORKSPACE: WorkspaceChoice = {
  workspace_id: "w1",
  parent_workspace_id: null,
  source_control_accounts: ["github"],
  folder_display: "C:\\work",
  model_tools: true,
  read: "allow",
  write: "prompt",
  execute: "deny",
};

const ACCOUNTS: SourceControlAccountChoice[] = [
  { name: "github", host: "GitHub" },
  { name: "work-token", host: "GitHub" },
];

const OLLAMA: ConnectionChoice = {
  name: "ollama",
  kind: "ollama_local",
  endpoint: "http://127.0.0.1:11434/v1",
  active: false,
};

function prepared(overrides: Partial<SessionSetup> = {}): SessionSetup {
  return {
    setup_id: "setup-1",
    connection: connectionStatus().connection,
    model: "",
    models: [{ id: "qwen", cloud_tag: false }],
    reasoning_efforts: ["low", "high"],
    list_error: null,
    ...overrides,
  };
}

interface Deferred<T> {
  promise: Promise<T>;
  resolve(value: T): void;
  reject(reason: unknown): void;
}

function deferred<T>(): Deferred<T> {
  let resolve: (value: T) => void = () => undefined;
  let reject: (reason: unknown) => void = () => undefined;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

let ipc: FakeIpc;
let dialog: NewSessionDialog;
let created: Array<{ session: SessionSummary; folder: string }>;

function mount(handlers: Record<string, Handler> = {}): void {
  ipc = installFakeIpc({
    workspace_list: () => ({
      development_root_set: true,
      workspaces: [WORKSPACE],
      source_control_accounts: ACCOUNTS,
    }),
    connection_status: () => connectionStatus(),
    session_setup: () => prepared(),
    session_create: () => session({ session_id: "s-new", title: "Fresh" }),
    settings_show_window: () => null,
    ...handlers,
  });
  created = [];
  dialog = createNewSessionDialog((made, folder) => created.push({ session: made, folder }));
  document.body.replaceChildren(dialog.element);
}

async function show(handlers: Record<string, Handler> = {}): Promise<void> {
  mount(handlers);
  void dialog.show();
  await settle();
}

function field<T extends HTMLElement>(selector: string): T {
  const found = dialog.element.querySelector<T>(selector);
  if (found === null) {
    throw new Error(`No ${selector} in the dialog`);
  }
  return found;
}

const providerSelect = (): HTMLSelectElement => field('[aria-label="Provider"]');
const modelSelect = (): HTMLSelectElement => field('[aria-label="Model"]');
const titleInput = (): HTMLInputElement => field('input[type="text"]');
const errorLine = (): HTMLElement => field(".error");
const warningLine = (): HTMLElement => field(".model-warning");
const modelNote = (): HTMLElement => field('p.muted[role="status"]');

function typeTitle(value: string): void {
  const input = titleInput();
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function closeFromOutside(): void {
  dialog.element.removeAttribute("open");
}

function setupCalls(): Array<Record<string, unknown>> {
  return ipc.callsTo("session_setup").map((call) => call.args);
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  document.body.replaceChildren();
  setInvoker(null);
  vi.useRealTimers();
});

describe("new session dialog: loading workspaces", () => {
  it("opens once, and says so when the workspace list cannot be read", async () => {
    await show({ workspace_list: () => rejection("busy", "The index is busy.") });
    expect(dialog.element.textContent).toContain("The index is busy. (busy)");

    // Showing it again while it is open asks nothing more.
    await dialog.show();
    expect(ipc.callsTo("workspace_list")).toHaveLength(1);
  });

  it("builds no form when the dialog was closed while the workspaces loaded", async () => {
    const list = deferred<unknown>();
    mount({ workspace_list: () => list.promise });
    void dialog.show();
    await settle();
    closeFromOutside();
    list.resolve({
      development_root_set: true,
      workspaces: [WORKSPACE],
      source_control_accounts: ACCOUNTS,
    });
    await settle();
    expect(ipc.callsTo("connection_status")).toHaveLength(0);
    expect(dialog.element.querySelector("select")).toBeNull();
  });

  it("builds no form when the dialog was closed while the connection was read", async () => {
    const status = deferred<unknown>();
    mount({ connection_status: () => status.promise });
    void dialog.show();
    await settle();
    closeFromOutside();
    status.resolve(connectionStatus());
    await settle();
    expect(dialog.element.querySelector("select")).toBeNull();
    expect(ipc.callsTo("session_setup")).toHaveLength(0);
  });

  it("shows no failure to an operator who already closed the dialog", async () => {
    const list = deferred<unknown>();
    mount({ workspace_list: () => list.promise });
    void dialog.show();
    await settle();
    closeFromOutside();
    list.reject({ code: "busy", message: "The index is busy." });
    await settle();
    expect(dialog.element.textContent).not.toContain("busy");
  });
});

describe("new session dialog: provider choice", () => {
  it("names a connection fixed at launch and offers no other", async () => {
    const fixed = connectionStatus({
      connection: { ...connectionStatus().connection, selectable: false },
    });
    await show({ connection_status: () => fixed });
    const provider = providerSelect();
    expect(provider.disabled).toBe(true);
    expect(provider.options).toHaveLength(1);
    expect(provider.options[0]?.textContent).toContain("Set at launch");
    expect(provider.options[0]?.textContent).toContain(fixed.connection.endpoint);
  });

  it("asks for Follow, the default endpoint, or a named profile as the operator chooses", async () => {
    await show({ connection_status: () => connectionStatus({ choices: [OLLAMA] }) });
    expect(setupCalls()).toEqual([{ provider: { kind: "follow" } }]);

    choose(providerSelect(), "ollama");
    await settle();
    choose(providerSelect(), "");
    await settle();
    choose(providerSelect(), "?follow");
    await settle();
    expect(setupCalls()).toEqual([
      { provider: { kind: "follow" } },
      { provider: { kind: "profile", name: "ollama" } },
      { provider: { kind: "default" } },
      { provider: { kind: "follow" } },
    ]);
  });

  it("asks for nothing more while a listing is still running", async () => {
    const first = deferred<unknown>();
    await show({
      connection_status: () => connectionStatus({ choices: [OLLAMA] }),
      session_setup: () => first.promise,
    });
    expect(providerSelect().disabled).toBe(true);
    choose(providerSelect(), "ollama");
    await settle();
    expect(ipc.callsTo("session_setup")).toHaveLength(1);

    first.resolve(prepared());
    await settle();
    expect(providerSelect().disabled).toBe(false);
  });

  it("keeps the earlier provider shown when the operator declines the choice", async () => {
    await show({ connection_status: () => connectionStatus({ choices: [OLLAMA] }) });
    ipc.on("session_setup", () => rejection("cancelled", "The operator cancelled."));
    choose(providerSelect(), "ollama");
    await settle();
    expect(providerSelect().value).toBe("?follow");
    expect(errorLine().hidden).toBe(true);
  });

  it("shows any other refusal with its code", async () => {
    await show({ connection_status: () => connectionStatus({ choices: [OLLAMA] }) });
    ipc.on("session_setup", () => rejection("control", "The connection is not selectable."));
    choose(providerSelect(), "ollama");
    await settle();
    expect(errorLine().hidden).toBe(false);
    expect(errorLine().textContent).toBe("The connection is not selectable. (control)");
    expect(providerSelect().value).toBe("?follow");
  });
});

describe("new session dialog: model list", () => {
  it("lists a hosted connection's models with the hosted warning, and a saved model the server omitted", async () => {
    await show({
      session_setup: () =>
        prepared({
          connection: { ...connectionStatus().connection, kind: "openai" },
          model: "custom-model",
          models: [{ id: "gpt-5", cloud_tag: false }],
        }),
    });
    expect([...modelSelect().options].map((option) => option.textContent)).toEqual([
      "Choose a model",
      `custom-model${UNLISTED_SUFFIX}`,
      "gpt-5",
    ]);
    expect(modelSelect().value).toBe("custom-model");
    expect(warningLine().hidden).toBe(false);
    expect(warningLine().textContent).toBe(HOSTED_WARNING);
  });

  it("warns about an Ollama cloud model by its listing, and about a saved one by its tag", async () => {
    await show({
      session_setup: () =>
        prepared({
          connection: { ...connectionStatus().connection, kind: "ollama_local" },
          model: "gpt-oss:120b-cloud",
          models: [
            { id: "gpt-oss:20b-cloud", cloud_tag: true },
            { id: "lfm2.5:latest", cloud_tag: false },
          ],
        }),
    });
    // The saved model is not listed, but its tag is enough.
    expect(warningLine().textContent).toBe(CLOUD_WARNING);

    choose(modelSelect(), "gpt-oss:20b-cloud");
    expect(modelSelect().selectedOptions[0]?.textContent).toBe(`gpt-oss:20b-cloud${CLOUD_SUFFIX}`);
    expect(warningLine().textContent).toBe(CLOUD_WARNING);

    choose(modelSelect(), "lfm2.5:latest");
    expect(warningLine().hidden).toBe(true);
    expect(warningLine().textContent).toBe("");
  });

  it("says so when the server reported no models, and still lets the session be created", async () => {
    await show({ session_setup: () => prepared({ models: [] }) });
    expect(modelNote().textContent).toBe(EMPTY_NOTE);
    expect(modelSelect().disabled).toBe(true);

    typeTitle("Fresh");
    buttonByText(dialog.element, "Create").click();
    await settle();
    expect(ipc.callsTo("session_create")[0]?.args).toEqual({
      workspace_id: "w1",
      title: "Fresh",
      setup: { setup_id: "setup-1", model: "", reasoning_effort: null },
      worktree: true,
      fetch: false,
    });
  });

  it("offers Refresh models after a listing failed, and asks for the list again under the same setup", async () => {
    await show({
      session_setup: () => prepared({ models: [], list_error: "The server is down (unreachable)" }),
    });
    expect(modelNote().textContent).toBe("The server is down (unreachable)");
    const refresh = buttonByText(dialog.element, "Refresh models");
    expect(refresh.hidden).toBe(false);

    ipc.on("session_setup", () => prepared({ setup_id: "setup-2" }));
    refresh.click();
    await settle();
    expect(setupCalls().at(-1)).toEqual({ provider: { kind: "refresh", setup_id: "setup-1" } });
    expect(refresh.hidden).toBe(true);
    expect(modelNote().hidden).toBe(true);
    expect([...modelSelect().options].map((option) => option.value)).toEqual(["", "qwen"]);
  });

  it("offers Refresh models when the first request failed, and asks for the same provider again", async () => {
    await show({ session_setup: () => rejection("busy", "Another change is waiting.") });
    expect(errorLine().textContent).toBe("Another change is waiting. (busy)");
    expect(buttonByText(dialog.element, "Create").disabled).toBe(true);

    ipc.on("session_setup", () => prepared());
    buttonByText(dialog.element, "Refresh models").click();
    await settle();
    expect(setupCalls().at(-1)).toEqual({ provider: { kind: "follow" } });
    expect(errorLine().hidden).toBe(true);
    expect(buttonByText(dialog.element, "Create").disabled).toBe(false);
  });

  it("drops the setup when its refresh is refused because the provider changed", async () => {
    await show({
      session_setup: () => prepared({ models: [], list_error: "The server is down (unreachable)" }),
    });
    ipc.on("session_setup", () => rejection("stale_revision", "The settings changed."));
    buttonByText(dialog.element, "Refresh models").click();
    await settle();
    expect(errorLine().textContent).toBe("The settings changed. (stale_revision)");
    expect(buttonByText(dialog.element, "Create").disabled).toBe(true);

    // The next request names the provider again instead of the lost setup.
    ipc.on("session_setup", () => prepared({ setup_id: "setup-3" }));
    buttonByText(dialog.element, "Refresh models").click();
    await settle();
    expect(setupCalls().at(-1)).toEqual({ provider: { kind: "follow" } });
  });

  it("keeps the setup when a refresh fails for another reason", async () => {
    await show({
      session_setup: () => prepared({ models: [], list_error: "The server is down (unreachable)" }),
    });
    ipc.on("session_setup", () => rejection("busy", "Another change is waiting."));
    buttonByText(dialog.element, "Refresh models").click();
    await settle();
    expect(errorLine().textContent).toBe("Another change is waiting. (busy)");

    ipc.on("session_setup", () => prepared({ setup_id: "setup-4" }));
    buttonByText(dialog.element, "Refresh models").click();
    await settle();
    expect(setupCalls().at(-1)).toEqual({ provider: { kind: "refresh", setup_id: "setup-1" } });
  });

  it("ignores a listing that arrives after the dialog was closed", async () => {
    const listing = deferred<unknown>();
    await show({ session_setup: () => listing.promise });
    closeFromOutside();
    listing.resolve(prepared());
    await settle();
    expect(modelSelect().options).toHaveLength(0);
    expect(modelNote().textContent).toBe("Listing models…");
  });

  it("shows no failure for a listing that fails after the dialog was closed", async () => {
    const listing = deferred<unknown>();
    await show({ session_setup: () => listing.promise });
    closeFromOutside();
    listing.reject({ code: "busy", message: "Another change is waiting." });
    await settle();
    expect(errorLine().hidden).toBe(true);
  });
});

describe("new session dialog: creating", () => {
  async function ready(handlers: Record<string, Handler> = {}): Promise<void> {
    await show(handlers);
    typeTitle("Fresh");
  }

  it("asks for a title that fits before it asks core anything", async () => {
    await ready();
    typeTitle("   ");
    buttonByText(dialog.element, "Create").click();
    expect(errorLine().textContent).toBe("Enter a title.");

    typeTitle("é".repeat(200));
    buttonByText(dialog.element, "Create").click();
    expect(errorLine().textContent).toBe("The title is longer than 256 bytes.");
    expect(ipc.callsTo("session_create")).toHaveLength(0);
  });

  it("asks for a model when the server listed some", async () => {
    await ready();
    buttonByText(dialog.element, "Create").click();
    expect(errorLine().textContent).toBe("Choose a model for this session.");
    expect(ipc.callsTo("session_create")).toHaveLength(0);

    choose(modelSelect(), "qwen");
    buttonByText(dialog.element, "Create").click();
    await settle();
    expect(ipc.callsTo("session_create")).toHaveLength(1);
  });

  it("reports the created session with its workspace folder and closes", async () => {
    await ready();
    choose(modelSelect(), "qwen");
    buttonByText(dialog.element, "Create").click();
    await settle();
    expect(created).toEqual([
      { session: session({ session_id: "s-new", title: "Fresh" }), folder: "C:\\work" },
    ]);
    expect(dialog.element.open).toBe(false);
  });

  it("cannot be cancelled while the session is being created", async () => {
    const pending = deferred<unknown>();
    await ready({ session_create: () => pending.promise });
    choose(modelSelect(), "qwen");
    buttonByText(dialog.element, "Create").click();
    await settle();
    expect(buttonByText(dialog.element, "Close").disabled).toBe(true);
    expect(titleInput().disabled).toBe(true);

    const refused = new Event("cancel", { cancelable: true });
    dialog.element.dispatchEvent(refused);
    expect(refused.defaultPrevented).toBe(true);

    pending.resolve(session({ session_id: "s-new" }));
    await settle();
    const allowed = new Event("cancel", { cancelable: true });
    dialog.element.dispatchEvent(allowed);
    expect(allowed.defaultPrevented).toBe(false);
    expect(created).toHaveLength(1);
  });

  it("keeps the dialog open with the refusal, and asks for the provider again", async () => {
    await ready({
      session_create: () => rejection("invalid_request", "Provider setup expired."),
    });
    choose(modelSelect(), "qwen");
    buttonByText(dialog.element, "Create").click();
    await settle();
    expect(errorLine().textContent).toBe("Provider setup expired. (invalid_request)");
    expect(created).toEqual([]);
    expect(dialog.element.open).toBe(true);
    expect(buttonByText(dialog.element, "Close").disabled).toBe(false);
    // The used setup is gone, so nothing can be created until the provider is chosen again.
    expect(buttonByText(dialog.element, "Create").disabled).toBe(true);

    ipc.on("session_setup", () => prepared({ setup_id: "setup-2" }));
    buttonByText(dialog.element, "Refresh models").click();
    await settle();
    expect(setupCalls().at(-1)).toEqual({ provider: { kind: "follow" } });
    expect(buttonByText(dialog.element, "Create").disabled).toBe(false);
  });
});

describe("new session dialog: no workspace", () => {
  it("sends the operator to Settings, and says nothing when Settings cannot open", async () => {
    await show({
      workspace_list: () => ({
        development_root_set: false,
        workspaces: [],
        source_control_accounts: ACCOUNTS,
      }),
      settings_show_window: () => rejection("window_unavailable", "gone"),
    });
    expect(dialog.element.textContent).toContain("register a workspace in Settings");
    buttonByText(dialog.element, "Open settings").click();
    await settle();
    expect(ipc.callsTo("settings_show_window")).toHaveLength(1);
    expect(dialog.element.open).toBe(false);
  });
});

describe("new session dialog: worktree (ADR-0164)", () => {
  const WORKTREE: WorkspaceChoice = {
    ...WORKSPACE,
    workspace_id: "w2",
    folder_display: "C:\\worktrees\\work-fix-abc123",
    parent_workspace_id: "w1",
  };

  function check(label: string): HTMLInputElement {
    const found = Array.from(dialog.element.querySelectorAll("label.field-check")).find(
      (each) => each.textContent === label,
    );
    const box = found?.querySelector("input");
    if (box === null || box === undefined) {
      throw new Error(`No ${label} checkbox`);
    }
    return box;
  }

  function toggle(box: HTMLInputElement): void {
    box.click();
  }

  async function create(): Promise<Record<string, unknown> | undefined> {
    typeTitle("Fresh");
    choose(modelSelect(), "qwen");
    buttonByText(dialog.element, "Create").click();
    await settle();
    return ipc.callsTo("session_create")[0]?.args;
  }

  it("offers a worktree by default, without a fetch, and says what a fetch needs", async () => {
    await show();
    const worktree = check("Create a worktree");
    const fetch = check("Fetch origin first");
    expect(worktree.checked).toBe(true);
    expect(fetch.checked).toBe(false);
    expect(fetch.disabled).toBe(false);
    expect(dialog.element.textContent).toContain(FETCH_HELP);
    // What core checks before the fetch, and where the branch starts (ADR-0164).
    for (const fact of [
      "execute, read, write, and task networking preferences set to Allow or Ask",
      "a Git toolchain profile assigned to the workspace",
      "a source control account for a private remote",
      "A worktree without a fetch needs none of these.",
      "the branch that origin/HEAD points to, or else the first of origin/main, origin/master, main, and master",
    ]) {
      expect(FETCH_HELP).toContain(fact);
    }
    expect(await create()).toMatchObject({ worktree: true, fetch: false });
  });

  it("sends a fetch only with a worktree", async () => {
    await show();
    toggle(check("Fetch origin first"));
    expect(await create()).toMatchObject({ workspace_id: "w1", worktree: true, fetch: true });
  });

  it("disables and clears Fetch origin first while no worktree is wanted", async () => {
    await show();
    const fetch = check("Fetch origin first");
    toggle(fetch);
    toggle(check("Create a worktree"));
    expect(fetch.checked).toBe(false);
    expect(fetch.disabled).toBe(true);

    // Turning the worktree back on enables the fetch again, still unchecked.
    toggle(check("Create a worktree"));
    expect(fetch.disabled).toBe(false);
    expect(fetch.checked).toBe(false);

    toggle(check("Create a worktree"));
    expect(await create()).toMatchObject({ worktree: false, fetch: false });
  });

  it("hides the worktree choices for a workspace that is itself a worktree", async () => {
    await show({
      workspace_list: () => ({
        development_root_set: true,
        workspaces: [WORKSPACE, WORKTREE],
        source_control_accounts: ACCOUNTS,
      }),
    });
    const fields = field(".worktree-fields");
    expect(fields.hidden).toBe(false);
    choose(field('[aria-label="Workspace"]'), "w2");
    expect(fields.hidden).toBe(true);
    // A checked box that is hidden is not sent: a worktree gets no worktree of its own.
    expect(check("Create a worktree").checked).toBe(true);
    expect(await create()).toMatchObject({ workspace_id: "w2", worktree: false, fetch: false });
  });

  it("shows the worktree failure Rust reports and creates nothing", async () => {
    await show({
      session_create: () =>
        rejection("worktree_fetch_failed", "git fetch origin failed: no network."),
    });
    toggle(check("Fetch origin first"));
    await create();
    expect(errorLine().textContent).toBe(
      "git fetch origin failed: no network. (worktree_fetch_failed)",
    );
    expect(created).toEqual([]);
    expect(dialog.element.open).toBe(true);
  });

  it("opens a worktree session with its worktree's folder, not the chosen workspace's", async () => {
    const made = session({ session_id: "s-new", title: "Fresh" });
    await show({
      session_tree: () => ({
        groups: [
          { group_id: "w1", folder_display: WORKSPACE.folder_display, sessions: [] },
          { group_id: "w9", folder_display: WORKTREE.folder_display, sessions: [made] },
        ],
        reviews: [],
        indexed_sessions: 1,
        skipped_entries: 0,
      }),
    });
    await create();
    expect(created).toEqual([{ session: made, folder: WORKTREE.folder_display }]);
  });

  it("falls back to the chosen workspace's folder when the tree cannot be read", async () => {
    await show({ session_tree: () => rejection("index", "The index is unavailable.") });
    await create();
    expect(created[0]?.folder).toBe(WORKSPACE.folder_display);
  });

  it("asks for no tree without a worktree", async () => {
    await show();
    toggle(check("Create a worktree"));
    await create();
    expect(ipc.callsTo("session_tree")).toHaveLength(0);
    expect(created[0]?.folder).toBe(WORKSPACE.folder_display);
  });

  describe("the fetch's source control account (ADR-0183)", () => {
    const accountSelect = (): HTMLSelectElement => field('[aria-label="Source control account"]');
    const accountFields = (): HTMLElement => field(".worktree-account");
    const optionTexts = (): (string | null)[] =>
      Array.from(accountSelect().options, (option) => option.textContent);

    /** The names of the calls that change something, in order. */
    const changes = (): string[] =>
      ipc.calls
        .map((call) => call.command)
        .filter((name) => name === "workspace_account_select" || name === "session_create");

    it("offers the accounts only while a fetch is wanted, the workspace's own first", async () => {
      await show();
      expect(accountFields().hidden).toBe(true);
      toggle(check("Fetch origin first"));
      expect(accountFields().hidden).toBe(false);
      expect(accountFields().textContent).toContain(ACCOUNT_HELP);
      expect(accountSelect().value).toBe("");
      expect(optionTexts()).toEqual(["Workspace's own: github", "work-token · GitHub"]);
      toggle(check("Create a worktree"));
      expect(accountFields().hidden).toBe(true);
    });

    it("changes no account when the workspace's own is kept", async () => {
      await show();
      toggle(check("Fetch origin first"));
      expect(await create()).toMatchObject({ fetch: true });
      expect(changes()).toEqual(["session_create"]);
    });

    it("changes the workspace's account before the fetch", async () => {
      await show({ workspace_account_select: () => ["work-token"] });
      toggle(check("Fetch origin first"));
      choose(accountSelect(), "work-token");
      expect(await create()).toMatchObject({ workspace_id: "w1", worktree: true, fetch: true });
      expect(changes()).toEqual(["workspace_account_select", "session_create"]);
      expect(ipc.callsTo("workspace_account_select")[0]?.args).toEqual({
        workspace_id: "w1",
        account: "work-token",
      });
      expect(created).toHaveLength(1);
    });

    it("sends no account that was chosen before the fetch was turned off", async () => {
      await show();
      toggle(check("Fetch origin first"));
      choose(accountSelect(), "work-token");
      toggle(check("Fetch origin first"));
      expect(await create()).toMatchObject({ worktree: true, fetch: false });
      expect(changes()).toEqual(["session_create"]);
    });

    it("creates nothing and keeps the prepared provider when the change is declined", async () => {
      await show({
        workspace_account_select: () => rejection("cancelled", "No change was made."),
      });
      toggle(check("Fetch origin first"));
      choose(accountSelect(), "work-token");
      await create();
      expect(changes()).toEqual(["workspace_account_select"]);
      expect(errorLine().textContent).toBe("No change was made. (cancelled)");
      expect(accountSelect().value).toBe("work-token");
      expect(accountSelect().disabled).toBe(false);
      // The setup was not redeemed, so another try needs no new one.
      expect(modelSelect().value).toBe("qwen");
      choose(accountSelect(), "");
      buttonByText(dialog.element, "Create").click();
      await settle();
      expect(created).toHaveLength(1);
      expect(setupCalls()).toHaveLength(1);
    });

    it("shows the new account as the workspace's own when the fetch then fails", async () => {
      await show({
        workspace_account_select: () => ["work-token"],
        session_create: () => rejection("worktree_fetch_failed", "refused"),
      });
      toggle(check("Fetch origin first"));
      choose(accountSelect(), "work-token");
      await create();
      expect(errorLine().textContent).toBe("refused (worktree_fetch_failed)");
      expect(accountSelect().value).toBe("");
      expect(optionTexts()).toEqual(["Workspace's own: work-token", "github · GitHub"]);
    });

    it("offers each workspace its own accounts and forgets a choice for another one", async () => {
      const other = { ...WORKSPACE, workspace_id: "w3", source_control_accounts: [] };
      await show({
        workspace_list: () => ({
          development_root_set: true,
          workspaces: [WORKSPACE, other],
          source_control_accounts: ACCOUNTS,
        }),
      });
      toggle(check("Fetch origin first"));
      choose(accountSelect(), "work-token");
      choose(field('[aria-label="Workspace"]'), "w3");
      expect(accountSelect().value).toBe("");
      expect(optionTexts()).toEqual(["No account", "github · GitHub", "work-token · GitHub"]);
    });

    it("says where to add an account when none is recorded", async () => {
      await show({
        workspace_list: () => ({
          development_root_set: true,
          workspaces: [{ ...WORKSPACE, source_control_accounts: [] }],
          source_control_accounts: [],
        }),
      });
      toggle(check("Fetch origin first"));
      expect(accountFields().textContent).toBe(NO_ACCOUNTS);
      expect(accountFields().querySelector("select")).toBeNull();
      expect(await create()).toMatchObject({ fetch: true });
      expect(changes()).toEqual(["session_create"]);
    });
  });
});
