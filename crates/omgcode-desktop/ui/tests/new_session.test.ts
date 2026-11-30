import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type {
  ConnectionChoice,
  SessionSetup,
  SessionSummary,
  WorkspaceChoice,
} from "../src/ipc/types";
import {
  CLOUD_SUFFIX,
  CLOUD_WARNING,
  EMPTY_NOTE,
  HOSTED_WARNING,
  UNLISTED_SUFFIX,
} from "../src/main/model_picker";
import { createNewSessionDialog, type NewSessionDialog } from "../src/main/new_session";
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
  folder_display: "C:\\work",
  model_tools: true,
  read: "allow",
  write: "prompt",
  execute: "deny",
};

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
    workspace_list: () => ({ development_root_set: true, workspaces: [WORKSPACE] }),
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
    list.resolve({ development_root_set: true, workspaces: [WORKSPACE] });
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
      workspace_list: () => ({ development_root_set: false, workspaces: [] }),
      settings_show_window: () => rejection("window_unavailable", "gone"),
    });
    expect(dialog.element.textContent).toContain("register a workspace in Settings");
    buttonByText(dialog.element, "Open settings").click();
    await settle();
    expect(ipc.callsTo("settings_show_window")).toHaveLength(1);
    expect(dialog.element.open).toBe(false);
  });
});
