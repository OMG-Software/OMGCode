import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type {
  FileHandlers,
  FileView,
  GitPathView,
  GitStatusView,
  WorkspaceEntry,
} from "../src/ipc/types";
import { attachFileMenu, closeFileMenu, MENU_NONE, MENU_WAITING } from "../src/main/file_menu";
import {
  createFileViewer,
  type FileViewer,
  VIEWER_BINARY,
  VIEWER_LOADING,
} from "../src/main/file_viewer";
import { createFilesTab } from "../src/main/files_tab";
import { createGitTab } from "../src/main/git_tab";
import { type FakeIpc, installFakeIpc, rejection, settle } from "./helpers";

const HANDLERS: FileHandlers = {
  handlers: [
    { id: "org.example.editor.desktop", name: "Editor", default: true },
    { id: "org.example.viewer.desktop", name: "<b>Viewer</b>", default: false },
  ],
  note: null,
};

function text(body: string): FileView {
  return { state: "text", text: body, max_bytes: 1024 * 1024 };
}

function entry(name: string, kind: WorkspaceEntry["kind"], extra: Partial<WorkspaceEntry> = {}) {
  return { name, kind, lossy: false, openable: kind !== "other", ...extra };
}

let ipc: FakeIpc;
let viewer: FileViewer;

beforeEach(() => {
  vi.useFakeTimers();
  document.body.replaceChildren();
  viewer = createFileViewer();
});

afterEach(() => {
  setInvoker(null);
  vi.useRealTimers();
  document.body.replaceChildren();
});

/** A Files tab on a root with one folder, three files, and a link. */
async function filesTab(
  overrides: Record<string, (args: Record<string, unknown>) => unknown> = {},
) {
  ipc = installFakeIpc({
    workspace_entries: () => ({
      entries: [
        entry("src", "directory"),
        entry("main.rs", "file"),
        entry("bad\\name", "file", { openable: false }),
        entry("caf�", "file", { lossy: true, openable: false }),
        entry("link", "other"),
      ],
      truncated: false,
    }),
    workspace_file_view: () => text("fn main() {}\n"),
    workspace_file_handlers: () => HANDLERS,
    workspace_file_open_with: () => null,
    ...overrides,
  });
  const tab = createFilesTab(viewer);
  document.body.append(tab.content, viewer.element);
  tab.setSession("s-1");
  tab.onVisible?.(true);
  await settle();
  return tab;
}

function fileRow(name: string): HTMLElement {
  const found = Array.from(document.querySelectorAll<HTMLElement>(".files-row")).find(
    (row) => row.querySelector(".files-name")?.textContent === name,
  );
  if (found === undefined) {
    throw new Error(`No row ${name}`);
  }
  return found;
}

function menu(): HTMLElement | null {
  return document.querySelector<HTMLElement>(".file-menu");
}

function menuItems(): string[] {
  return Array.from(document.querySelectorAll(".file-menu-item")).map((b) => b.textContent ?? "");
}

function item(label: string): HTMLButtonElement {
  const found = Array.from(document.querySelectorAll<HTMLButtonElement>(".file-menu-item")).find(
    (b) => b.textContent === label,
  );
  if (found === undefined) {
    throw new Error(`No menu item ${label}`);
  }
  return found;
}

function rightClick(target: HTMLElement): MouseEvent {
  const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  return event;
}

function key(target: HTMLElement, name: string, shiftKey = false): void {
  target.dispatchEvent(new KeyboardEvent("keydown", { key: name, shiftKey, bubbles: true }));
}

describe("the file menu in the Files tab", () => {
  it("opens on a right-click with View and the applications Rust lists, default first", async () => {
    await filesTab();
    const event = rightClick(fileRow("main.rs"));
    expect(event.defaultPrevented).toBe(true);
    expect(menu()?.getAttribute("role")).toBe("menu");
    expect(document.activeElement?.textContent).toBe("View");
    await settle();
    expect(ipc.callsTo("workspace_file_handlers")).toEqual([
      {
        command: "workspace_file_handlers",
        args: { session_id: "s-1", path: ["main.rs"] },
      },
    ]);
    expect(menuItems()).toEqual(["View", "Editor (default)", "<b>Viewer</b>"]);
    // An application's name is text, never markup.
    expect(menu()?.querySelector("b")).toBeNull();
  });

  it("is offered only on files Rust marks openable and whose names are not lossy", async () => {
    await filesTab();
    for (const name of ["bad\\name", "caf�", "link"]) {
      const row = fileRow(name);
      expect(rightClick(row).defaultPrevented).toBe(false);
      expect(row.hasAttribute("aria-haspopup")).toBe(false);
    }
    expect(menu()).toBeNull();
    expect(ipc.callsTo("workspace_file_handlers")).toHaveLength(0);
  });

  it("opens from the keyboard with Shift+F10 or the Menu key, and Escape returns the focus", async () => {
    await filesTab();
    const row = fileRow("main.rs");
    expect(row.tabIndex).toBe(0);
    row.focus();
    key(row, "F10", true);
    expect(menu()).not.toBeNull();
    await settle();
    key(document.activeElement as HTMLElement, "ArrowDown");
    expect(document.activeElement?.textContent).toBe("Editor (default)");
    key(document.activeElement as HTMLElement, "End");
    expect(document.activeElement?.textContent).toBe("<b>Viewer</b>");
    key(document.activeElement as HTMLElement, "ArrowDown");
    expect(document.activeElement?.textContent).toBe("View");
    key(document.activeElement as HTMLElement, "Escape");
    expect(menu()).toBeNull();
    expect(document.activeElement).toBe(row);
    key(row, "ContextMenu");
    expect(menu()).not.toBeNull();
  });

  it("closes on a click elsewhere, and only one menu is open at a time", async () => {
    await filesTab();
    rightClick(fileRow("main.rs"));
    await settle();
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    expect(menu()).toBeNull();
    rightClick(fileRow("main.rs"));
    rightClick(fileRow("main.rs"));
    expect(document.querySelectorAll(".file-menu")).toHaveLength(1);
  });

  it("views the file read-only, with its text as one text node", async () => {
    await filesTab({
      workspace_file_view: () => text('<img src=x onerror="alert(1)">\n\tindented'),
    });
    const row = fileRow("main.rs");
    rightClick(row);
    const showModal = vi.fn();
    viewer.element.showModal = function (this: HTMLDialogElement) {
      // The focus the modal will return to on closing.
      showModal(document.activeElement);
      this.setAttribute("open", "");
    };
    item("View").click();
    expect(menu()).toBeNull();
    expect(showModal).toHaveBeenCalledWith(row);
    expect(viewer.element.hasAttribute("open")).toBe(true);
    await settle();
    expect(ipc.callsTo("workspace_file_view")).toEqual([
      { command: "workspace_file_view", args: { session_id: "s-1", path: ["main.rs"] } },
    ]);
    const body = viewer.element.querySelector("pre") as HTMLElement;
    expect(body.textContent).toBe('<img src=x onerror="alert(1)">\n\tindented');
    expect(body.querySelector("img")).toBeNull();
    expect(viewer.element.querySelector("h2")?.textContent).toBe("main.rs");
    expect(viewer.element.querySelector("textarea, input, [contenteditable]")).toBeNull();
  });

  it("views on Enter and on a double-click", async () => {
    await filesTab();
    const row = fileRow("main.rs");
    key(row, "Enter");
    row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    await settle();
    expect(ipc.callsTo("workspace_file_view")).toHaveLength(2);
  });

  it("asks Rust to open the file with the chosen application by its identifier", async () => {
    let finish: (value: null) => void = () => undefined;
    await filesTab({
      workspace_file_open_with: () =>
        new Promise<null>((resolve) => {
          finish = resolve;
        }),
    });
    const row = fileRow("main.rs");
    rightClick(row);
    await settle();
    item("<b>Viewer</b>").click();
    await settle();
    expect(ipc.callsTo("workspace_file_open_with")).toEqual([
      {
        command: "workspace_file_open_with",
        args: { session_id: "s-1", path: ["main.rs"], handler_id: "org.example.viewer.desktop" },
      },
    ]);
    // While the native confirmation is open the menu waits and cannot be used again.
    expect(menu()?.textContent).toContain(MENU_WAITING);
    expect(
      Array.from(document.querySelectorAll<HTMLButtonElement>(".file-menu-item")).every(
        (b) => b.disabled,
      ),
    ).toBe(true);
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    expect(menu()).not.toBeNull();
    finish(null);
    await settle();
    expect(menu()).toBeNull();
    expect(document.activeElement).toBe(row);
  });

  it("closes quietly when the operator declines, and shows any other failure in the menu", async () => {
    await filesTab({
      workspace_file_open_with: () => rejection("cancelled", "The change was cancelled."),
    });
    rightClick(fileRow("main.rs"));
    await settle();
    item("Editor (default)").click();
    await settle();
    expect(menu()).toBeNull();

    ipc.on("workspace_file_open_with", () =>
      rejection("invalid_request", "The application could not be started."),
    );
    rightClick(fileRow("main.rs"));
    await settle();
    item("Editor (default)").click();
    await settle();
    const alert = menu()?.querySelector('[role="alert"]');
    expect(alert?.textContent).toBe("The application could not be started.");
    expect(item("Editor (default)").disabled).toBe(false);
  });

  it("says when no application is offered, with Rust's note when it gives one", async () => {
    await filesTab({ workspace_file_handlers: () => ({ handlers: [], note: null }) });
    rightClick(fileRow("main.rs"));
    await settle();
    expect(menuItems()).toEqual(["View"]);
    expect(menu()?.textContent).toContain(MENU_NONE);

    ipc.on("workspace_file_handlers", () => ({ handlers: [], note: "Not for review folders." }));
    rightClick(fileRow("main.rs"));
    await settle();
    expect(menu()?.textContent).toContain("Not for review folders.");
  });

  it("closes its menu when the session changes", async () => {
    const tab = await filesTab();
    rightClick(fileRow("main.rs"));
    await settle();
    tab.setSession("s-2");
    expect(menu()).toBeNull();
  });
});

describe("the file viewer", () => {
  async function shown(view: FileView | (() => unknown)): Promise<HTMLElement> {
    ipc = installFakeIpc({
      workspace_file_view: typeof view === "function" ? view : () => view,
    });
    document.body.append(viewer.element);
    viewer.show({ sessionId: "s-1", path: ["a", "b.bin"] });
    await settle();
    return viewer.element;
  }

  it("says a binary or too large file is not shown, and shows no text", async () => {
    const element = await shown({ state: "binary", text: "", max_bytes: 1024 * 1024 });
    expect(element.textContent).toContain(VIEWER_BINARY);
    expect((element.querySelector("pre") as HTMLElement).hidden).toBe(true);
    viewer.show({ sessionId: "s-1", path: ["big.log"] });
    ipc.on("workspace_file_view", () => ({ state: "too_large", text: "", max_bytes: 1024 * 1024 }));
    viewer.show({ sessionId: "s-1", path: ["big.log"] });
    await settle();
    expect(element.textContent).toContain("larger than 1 MiB");
  });

  it("reports a failure as an alert", async () => {
    const element = await shown(() => rejection("not_found", "file not found"));
    expect(element.querySelector('[role="alert"]')?.textContent).toBe(
      "The file could not be shown: file not found",
    );
  });

  it("drops an answer for a file that is no longer shown, and closes clean", async () => {
    const pending: Array<(value: FileView) => void> = [];
    await shown(() => new Promise<FileView>((resolve) => pending.push(resolve)));
    viewer.show({ sessionId: "s-1", path: ["second.rs"] });
    await settle();
    pending[1]?.(text("second"));
    await settle();
    pending[0]?.(text("first"));
    await settle();
    expect(viewer.element.querySelector("pre")?.textContent).toBe("second");
    viewer.close();
    expect(viewer.element.hasAttribute("open")).toBe(false);
    expect(viewer.element.querySelector("pre")?.textContent).toBe("");
  });
});

describe("the file menu in the Git tab", () => {
  function status(paths: GitPathView[]): GitStatusView {
    return {
      branch: { state: "branch", name: "main", note: null },
      state: "ready",
      note: null,
      paths,
      truncated: false,
    };
  }

  it("is offered on openable paths and sends the path split at the slash", async () => {
    ipc = installFakeIpc({
      workspace_git_status: () =>
        status([
          { path: "src/lib.rs", index: "modified", worktree: null, openable: true },
          { path: "old.rs", index: null, worktree: "deleted", openable: false },
          { path: "target/", index: null, worktree: "untracked", openable: false },
        ]),
      workspace_file_handlers: () => HANDLERS,
      workspace_file_view: () => text("x"),
    });
    const tab = createGitTab(viewer);
    document.body.append(tab.element, viewer.element);
    tab.showSession("s-1");
    await settle();
    const rows = Array.from(document.querySelectorAll<HTMLElement>(".git-row"));
    const byPath = (path: string) =>
      rows.find((row) => row.querySelector(".git-path")?.textContent === path) as HTMLElement;
    for (const path of ["old.rs", "target/"]) {
      expect(rightClick(byPath(path)).defaultPrevented).toBe(false);
    }
    expect(menu()).toBeNull();
    rightClick(byPath("src/lib.rs"));
    await settle();
    expect(ipc.callsTo("workspace_file_handlers")).toEqual([
      {
        command: "workspace_file_handlers",
        args: { session_id: "s-1", path: ["src", "lib.rs"] },
      },
    ]);
    item("View").click();
    await settle();
    expect(ipc.callsTo("workspace_file_view")[0]?.args).toEqual({
      session_id: "s-1",
      path: ["src", "lib.rs"],
    });
    tab.dispose();
  });
});

describe("the file menu's edges", () => {
  it("reports a failed handler list, with the client's text when Rust gives none", async () => {
    await filesTab({
      workspace_file_handlers: () => rejection("not_found", "file not found"),
    });
    rightClick(fileRow("main.rs"));
    await settle();
    expect(menu()?.querySelector('[role="alert"]')?.textContent).toBe("file not found");
    expect(menuItems()).toEqual(["View"]);

    ipc.on("workspace_file_handlers", () => rejection("internal", ""));
    rightClick(fileRow("main.rs"));
    await settle();
    expect(menu()?.querySelector('[role="alert"]')?.textContent).toBe(
      "The applications could not be listed.",
    );

    ipc.on("workspace_file_handlers", () => {
      throw new Error("transport");
    });
    rightClick(fileRow("main.rs"));
    await settle();
    expect(menu()?.querySelector('[role="alert"]')?.textContent).toBe("The command failed.");
  });

  it("drops a handler list or a failure that arrives after the menu closed", async () => {
    const pending: Array<{ resolve: (value: FileHandlers) => void; reject: (e: unknown) => void }> =
      [];
    await filesTab({
      workspace_file_handlers: () =>
        new Promise<FileHandlers>((resolve, reject) => pending.push({ resolve, reject })),
    });
    rightClick(fileRow("main.rs"));
    closeFileMenu();
    pending[0]?.resolve(HANDLERS);
    await settle();
    expect(menu()).toBeNull();
    rightClick(fileRow("main.rs"));
    closeFileMenu();
    pending[1]?.reject({ code: "internal", message: "late" });
    await settle();
    expect(menu()).toBeNull();
    expect(document.body.textContent).not.toContain("late");
  });

  it("drops an open failure that arrives after the menu closed", async () => {
    let fail: (reason: unknown) => void = () => undefined;
    await filesTab({
      workspace_file_open_with: () =>
        new Promise<null>((_, reject) => {
          fail = reject;
        }),
    });
    rightClick(fileRow("main.rs"));
    await settle();
    item("Editor (default)").click();
    await settle();
    closeFileMenu();
    fail({ code: "invalid_request", message: "late" });
    await settle();
    expect(menu()).toBeNull();
  });

  it("names a failure with no message by the client's text", async () => {
    await filesTab({
      workspace_file_open_with: () => {
        throw new Error("transport");
      },
    });
    rightClick(fileRow("main.rs"));
    await settle();
    item("Editor (default)").click();
    await settle();
    expect(menu()?.querySelector('[role="alert"]')?.textContent).toBe("The command failed.");
  });

  it("keeps the menu open on Escape or Tab while the confirmation is open", async () => {
    await filesTab({ workspace_file_open_with: () => new Promise<null>(() => undefined) });
    rightClick(fileRow("main.rs"));
    await settle();
    const chosen = item("Editor (default)");
    chosen.click();
    await settle();
    const inside = menu() as HTMLElement;
    for (const name of ["Escape", "Tab", "ArrowDown", "Home"]) {
      key(inside, name);
    }
    expect(menu()).not.toBeNull();
  });

  it("wraps with ArrowUp, goes Home, and closes on Tab", async () => {
    await filesTab();
    rightClick(fileRow("main.rs"));
    await settle();
    key(document.activeElement as HTMLElement, "ArrowUp");
    expect(document.activeElement?.textContent).toBe("<b>Viewer</b>");
    key(document.activeElement as HTMLElement, "Home");
    expect(document.activeElement?.textContent).toBe("View");
    key(document.activeElement as HTMLElement, "x");
    expect(menu()).not.toBeNull();
    key(document.activeElement as HTMLElement, "Tab");
    expect(menu()).toBeNull();
  });

  it("scrolls the menu into view where the webview can", async () => {
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    try {
      await filesTab();
      rightClick(fileRow("main.rs"));
      expect(scroll).toHaveBeenCalledWith({ block: "nearest" });
    } finally {
      delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });

  it("does nothing on a row whose target is gone, and keeps a row's own tab stop", async () => {
    ipc = installFakeIpc({});
    const row = document.createElement("div");
    row.tabIndex = 3;
    document.body.append(row);
    attachFileMenu(row, row, () => null, viewer);
    expect(row.tabIndex).toBe(3);
    rightClick(row);
    key(row, "ContextMenu");
    key(row, "Enter");
    key(row, "a");
    row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    await settle();
    expect(menu()).toBeNull();
    expect(ipc.calls).toHaveLength(0);
  });

  it("opens nothing from a Files row left from an earlier session", async () => {
    const tab = await filesTab();
    const old = fileRow("main.rs");
    tab.setSession("s-2");
    rightClick(old);
    old.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    await settle();
    expect(menu()).toBeNull();
    expect(ipc.callsTo("workspace_file_view")).toHaveLength(0);
  });
});

describe("the file viewer's edges", () => {
  it("says an empty file is empty, reports a transport failure, and clears on close", async () => {
    ipc = installFakeIpc({ workspace_file_view: () => text("") });
    document.body.append(viewer.element);
    viewer.show({ sessionId: "s-1", path: ["empty.txt"] });
    expect(viewer.element.textContent).toContain(VIEWER_LOADING);
    await settle();
    expect(viewer.element.textContent).toContain("This file is empty.");
    expect((viewer.element.querySelector("pre") as HTMLElement).hidden).toBe(true);

    ipc.on("workspace_file_view", () => {
      throw new Error("transport");
    });
    viewer.show({ sessionId: "s-1", path: ["x.txt"] });
    await settle();
    expect(viewer.element.querySelector('[role="alert"]')?.textContent).toBe(
      "The file could not be shown: The command failed.",
    );

    ipc.on("workspace_file_view", () => text("kept"));
    viewer.show({ sessionId: "s-1", path: ["x.txt"] });
    await settle();
    viewer.element.dispatchEvent(new Event("close"));
    expect(viewer.element.querySelector("pre")?.textContent).toBe("");
  });
});

describe("the file menu in the Git tab's edges", () => {
  it("leaves events from its own menu to the menu, and opens nothing for an earlier session", async () => {
    ipc = installFakeIpc({
      workspace_git_status: () => ({
        branch: { state: "branch", name: "main", note: null },
        state: "ready",
        note: null,
        paths: [{ path: "src/lib.rs", index: "modified", worktree: null, openable: true }],
        truncated: false,
      }),
      workspace_file_handlers: () => HANDLERS,
      workspace_file_view: () => text("x"),
    });
    const tab = createGitTab(viewer);
    document.body.append(tab.element, viewer.element);
    tab.showSession("s-1");
    await settle();
    const row = document.querySelector<HTMLElement>(".git-row") as HTMLElement;
    rightClick(row);
    await settle();
    const inside = menu() as HTMLElement;
    // A key, a right-click, or a double-click inside the menu bubbles through the row.
    key(inside, "Enter");
    key(inside, "F10", true);
    expect(rightClick(inside).defaultPrevented).toBe(true);
    inside.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    await settle();
    expect(document.querySelectorAll(".file-menu")).toHaveLength(1);
    expect(ipc.callsTo("workspace_file_view")).toHaveLength(0);

    tab.showSession("s-2");
    await settle();
    row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    key(row, "Enter");
    await settle();
    expect(ipc.callsTo("workspace_file_view")).toHaveLength(0);
    tab.dispose();
  });
});
