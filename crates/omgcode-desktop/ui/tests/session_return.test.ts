import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type { SessionSummary, WorkspaceChoice } from "../src/ipc/types";
import { type MainApp, startMain } from "../src/main/app";
import { RUNNING_TRANSCRIPT_NOTICE } from "../src/main/conversation";
import {
  buttonByText,
  type Handler,
  installFakeIpc,
  mainHandlers,
  mountRoot,
  page,
  rejection,
  session,
  settle,
  tree,
  userMessage,
} from "./helpers";

const FRAME_MS = 20;
const live = session({ session_id: "s-live", title: "Live" });
const other = session({ session_id: "s-other", title: "Other" });
const running = { session_id: "s-live", state: "running", outcome: null, error: null };

type Push = (value: unknown) => void;

let app: MainApp | null = null;
let root: HTMLElement;
let push: Push;

function itemFor(id: string): HTMLElement {
  const found = Array.from(root.querySelectorAll<HTMLElement>("[data-session-id]")).find(
    (node) => node.dataset.sessionId === id,
  );
  if (found === undefined) {
    throw new Error(`No tree item for ${id}`);
  }
  return found;
}

async function start(handlers: Record<string, Handler> = {}): Promise<void> {
  installFakeIpc(
    mainHandlers({
      session_tree: () => tree([{ id: "g1", folder: "C:\\work\\one", sessions: [live, other] }]),
      session_transcript: (args) =>
        args.session_id === "s-other"
          ? page(other, [userMessage(1, "other")])
          : page(live, [userMessage(1, "hi")]),
      chat_subscribe: (args) => {
        push = (args.on_event as { onmessage: Push }).onmessage;
        return null;
      },
      chat_send: () => running,
      chat_status: () => running,
      ...handlers,
    }),
  );
  root = mountRoot();
  app = startMain(root);
  await settle();
  itemFor("s-live").click();
  await settle();
}

async function send(): Promise<void> {
  const box = root.querySelector(".message-box") as HTMLTextAreaElement;
  box.value = "hello";
  box.dispatchEvent(new Event("input", { bubbles: true }));
  buttonByText(root, "Send").click();
  await settle();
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

describe("returning to a session whose turn is running", () => {
  it("shows the transcript from before the turn and the live preview, not the busy panel", async () => {
    let busy = false;
    await start({
      // A running turn keeps its journal locked, so core answers `busy` until the turn ends.
      session_transcript: (args) => {
        if (args.session_id === "s-other") {
          return page(other, [userMessage(1, "other")]);
        }
        if (busy) {
          return rejection("busy", "The session is in use.");
        }
        return page(live, [userMessage(1, "hi")]);
      },
    });
    await send();
    push({ kind: "request_started", session_id: "s-live", request: 1 });
    push({ kind: "delta", session_id: "s-live", request: 1, text: "working" });
    await settle(FRAME_MS);
    busy = true;

    itemFor("s-other").click();
    await settle(FRAME_MS);
    itemFor("s-live").click();
    await settle(FRAME_MS);

    const transcript = root.querySelector(".transcript") as HTMLElement;
    expect(transcript.textContent).toContain("hi");
    expect(transcript.querySelector(".panel")).toBeNull();
    expect(transcript.textContent).not.toContain("Another process is writing");
    expect(transcript.querySelector(".bubble-live")?.textContent).toContain("working");
    expect((root.querySelector(".notice") as HTMLElement).textContent).toBe(
      RUNNING_TRANSCRIPT_NOTICE,
    );
  });

  it("still explains a busy session that no turn in this window is running", async () => {
    await start({
      session_transcript: (args) =>
        args.session_id === "s-other"
          ? rejection("busy", "The session is in use.")
          : page(live, [userMessage(1, "hi")]),
    });
    itemFor("s-other").click();
    await settle(FRAME_MS);
    expect(root.querySelector(".transcript .panel")?.textContent).toContain(
      "Another process is writing this session",
    );
  });
});

describe("joining a session", () => {
  const VIEW = 200;

  /** Gives the transcript a 200-pixel view whose offset is clamped like a browser's. */
  function fakeScroll(height: number): { top: number } {
    const transcript = root.querySelector<HTMLElement>(".transcript") as HTMLElement;
    const state = { top: 0 };
    Object.defineProperty(transcript, "scrollHeight", { configurable: true, value: height });
    Object.defineProperty(transcript, "clientHeight", { configurable: true, value: VIEW });
    Object.defineProperty(transcript, "scrollTop", {
      configurable: true,
      get: () => state.top,
      set: (value: number) => {
        state.top = Math.max(0, Math.min(value, height - VIEW));
      },
    });
    return state;
  }

  it("reads every page and scrolls to the most recent message", async () => {
    await start({
      session_transcript: (args) => {
        if (args.session_id !== "s-other") {
          return page(live, [userMessage(1, "hi")]);
        }
        return args.after_seq === null
          ? page(other, [userMessage(1, "first")], { next_after_seq: 1 })
          : page(other, [userMessage(2, "latest")]);
      },
    });
    const state = fakeScroll(1000);
    itemFor("s-other").click();
    await settle(FRAME_MS);
    const transcript = root.querySelector(".transcript") as HTMLElement;
    expect(transcript.textContent).toContain("latest");
    expect(root.querySelector(".load-more")).toBeNull();
    expect(state.top).toBe(1000 - VIEW);
  });
});

describe("New session from a workspace row", () => {
  const workspaces: WorkspaceChoice[] = [
    {
      workspace_id: "w-one",
      parent_workspace_id: null,
      source_control_accounts: [],
      folder_display: "C:\\work\\one",
      model_tools: false,
      read: "allow",
      write: "allow",
      execute: "prompt",
    },
    {
      workspace_id: "w-two",
      parent_workspace_id: null,
      source_control_accounts: [],
      folder_display: "/home/dev/two",
      model_tools: false,
      read: "allow",
      write: "allow",
      execute: "prompt",
    },
  ];

  async function startGroups(
    registered: WorkspaceChoice[] = workspaces,
    extra: Record<string, Handler> = {},
  ): Promise<void> {
    const group = (id: string, folder: string, sessions: SessionSummary[]) => ({
      id,
      folder,
      sessions,
    });
    await start({
      session_tree: () =>
        tree([group("g1", "C:\\work\\one", [live]), group("g2", "/home/dev/two", [other])]),
      workspace_list: () => ({
        development_root_set: true,
        workspaces: registered,
        source_control_accounts: [],
      }),
      ...extra,
    });
  }

  function newSessionButtons(): HTMLButtonElement[] {
    return Array.from(root.querySelectorAll<HTMLButtonElement>(".group-row .group-new"));
  }

  it("puts a named button on every workspace row, before its session count", async () => {
    await startGroups();
    const buttons = newSessionButtons();
    expect(buttons).toHaveLength(2);
    expect(buttons[0]?.getAttribute("aria-label")).toBe("New session in C:\\work\\one");
    expect(buttons[1]?.getAttribute("aria-label")).toBe("New session in /home/dev/two");
    for (const button of buttons) {
      expect(button.nextElementSibling?.classList.contains("count")).toBe(true);
    }
  });

  it("opens the dialog with that row's workspace selected, without toggling the row", async () => {
    await startGroups();
    (newSessionButtons()[1] as HTMLButtonElement).click();
    await settle();
    const select = root.querySelector<HTMLSelectElement>('dialog select[aria-label="Workspace"]');
    expect(select?.value).toBe("w-two");
    const group = root.querySelectorAll('[data-kind="group"]')[1];
    expect(group?.getAttribute("aria-expanded")).toBe("true");
  });

  it("shows no form when more than one workspace shows the row's folder text", async () => {
    // Display text is lossy, so two workspaces can share it; the row cannot pick between them.
    const twin: WorkspaceChoice = { ...(workspaces[1] as WorkspaceChoice), workspace_id: "w-twin" };
    await startGroups([...workspaces, twin]);
    (newSessionButtons()[1] as HTMLButtonElement).click();
    await settle();
    const dialog = root.querySelector("dialog") as HTMLDialogElement;
    expect(dialog.querySelector('select[aria-label="Workspace"]')).toBeNull();
    expect(dialog.textContent).toContain("2 registered workspaces show the folder text");
    expect(dialog.textContent).toContain("/home/dev/two");
  });

  it("creates the session in the workspace of the row that was clicked", async () => {
    // The provider, model, and effort lists belong to the connection, so they are not reloaded
    // when a workspace is preselected; the workspace reaches the session only through the select.
    const created: Array<Record<string, unknown>> = [];
    await startGroups(workspaces, {
      session_create: (args) => {
        created.push(args);
        return session({ session_id: "s-new", title: "Fresh" });
      },
    });
    (newSessionButtons()[1] as HTMLButtonElement).click();
    await settle();
    const dialog = root.querySelector("dialog") as HTMLDialogElement;
    const title = dialog.querySelector('input[type="text"]') as HTMLInputElement;
    title.value = "Fresh";
    title.dispatchEvent(new Event("input", { bubbles: true }));
    buttonByText(dialog, "Create").click();
    await settle();
    expect(created).toHaveLength(1);
    expect(created[0]).toMatchObject({ workspace_id: "w-two", title: "Fresh" });
  });

  it("does not toggle the row when Enter is pressed on the button", async () => {
    await startGroups();
    (newSessionButtons()[0] as HTMLButtonElement).dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
    const group = root.querySelectorAll('[data-kind="group"]')[0];
    expect(group?.getAttribute("aria-expanded")).toBe("true");
  });

  it("offers Settings instead of a form when the row's folder is not a registered workspace", async () => {
    await startGroups([workspaces[0] as WorkspaceChoice]);
    (newSessionButtons()[1] as HTMLButtonElement).click();
    await settle();
    const dialog = root.querySelector("dialog") as HTMLDialogElement;
    expect(dialog.textContent).toContain("/home/dev/two is not a registered workspace");
    expect(dialog.querySelector('select[aria-label="Workspace"]')).toBeNull();
  });
});
