import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setInvoker } from "../src/ipc/client";
import type {
  FileDiffView,
  FileHandlers,
  FileView,
  GitPathView,
  GitStatusView,
  WorkspaceEntry,
} from "../src/ipc/types";
import { attachFileMenu, closeFileMenu, MENU_NONE, MENU_WAITING } from "../src/main/file_menu";
import {
  createFileViewer,
  DIFF_BINARY,
  DIFF_INVALID,
  DIFF_NEW_FILE,
  DIFF_NO_CHANGES,
  DIFF_NORMALIZED,
  DIFF_NOT_REPOSITORY,
  type FileViewer,
  MAX_ROWS,
  VIEWER_BINARY,
  VIEWER_LOADING,
  WRAP_MARK,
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

/** The viewer's scrolling code area. */
function codeArea(): HTMLElement {
  return viewer.element.querySelector(".file-viewer-text") as HTMLElement;
}

/** The text of each drawn line, without its wrap marks. */
function shownLines(): string[] {
  return Array.from(viewer.element.querySelectorAll(".code-line")).map(
    (line) => line.firstChild?.textContent ?? "",
  );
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

  it("views the file read-only, each line a numbered text node", async () => {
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
    expect(shownLines()).toEqual(['<img src=x onerror="alert(1)">', "\tindented"]);
    expect(
      Array.from(viewer.element.querySelectorAll(".code-num")).map((cell) => cell.textContent),
    ).toEqual(["1", "2"]);
    for (const line of viewer.element.querySelectorAll(".code-line")) {
      expect(line.firstChild?.nodeType).toBe(Node.TEXT_NODE);
    }
    expect(codeArea().querySelector("img")).toBeNull();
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
    expect(codeArea().hidden).toBe(true);
    expect(shownLines()).toEqual([]);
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
    expect(shownLines()).toEqual(["second"]);
    viewer.close();
    expect(viewer.element.hasAttribute("open")).toBe(false);
    expect(codeArea().textContent).toBe("");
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

/** A comparison: `src/lib.rs` with one changed line and one added at the end. */
function compared(overrides: Partial<FileDiffView> = {}): FileDiffView {
  return {
    state: "text",
    note: null,
    in_head: true,
    old_text: "keep\n<b>old</b>\ntail\n",
    new_text: "keep\nnew\ntail\nmore\n",
    runs: [
      { kind: "same", lines: 1 },
      { kind: "removed", lines: 1 },
      { kind: "added", lines: 1 },
      { kind: "same", lines: 1 },
      { kind: "added", lines: 1 },
    ],
    line_endings_normalized: false,
    max_bytes: 1024 * 1024,
    ...overrides,
  };
}

function cells(row: Element): string[] {
  return Array.from(row.querySelectorAll("td")).map(
    (cell) => cell.querySelector(".code-line")?.firstChild?.textContent ?? cell.textContent ?? "",
  );
}

function tableRows(): Element[] {
  return Array.from(viewer.element.querySelectorAll(".code-table tr"));
}

function control(label: string): HTMLButtonElement {
  const found = Array.from(viewer.element.querySelectorAll<HTMLButtonElement>("button")).find(
    (b) => b.textContent === label,
  );
  if (found === undefined) {
    throw new Error(`No control ${label}`);
  }
  return found;
}

describe("the diff view (ADR-0160)", () => {
  async function gitTab(diff: FileDiffView | (() => unknown) = compared()) {
    ipc = installFakeIpc({
      workspace_git_status: () => ({
        branch: { state: "branch", name: "main", note: null },
        state: "ready",
        note: null,
        paths: [{ path: "src/lib.rs", index: null, worktree: "modified", openable: true }],
        truncated: false,
      }),
      workspace_file_handlers: () => HANDLERS,
      workspace_file_view: () => text("x"),
      workspace_file_diff: typeof diff === "function" ? diff : () => diff,
    });
    const tab = createGitTab(viewer);
    document.body.append(tab.element, viewer.element);
    tab.showSession("s-1");
    await settle();
    return tab;
  }

  async function openDiff(diff: FileDiffView | (() => unknown) = compared()) {
    const tab = await gitTab(diff);
    rightClick(document.querySelector(".git-row") as HTMLElement);
    await settle();
    item("Diff").click();
    await settle();
    return tab;
  }

  it("offers Diff in the Git tab's menu, after View, and not in the Files tab's", async () => {
    const tab = await gitTab();
    rightClick(document.querySelector(".git-row") as HTMLElement);
    await settle();
    expect(menuItems()).toEqual(["View", "Diff", "Editor (default)", "<b>Viewer</b>"]);
    key(document.activeElement as HTMLElement, "ArrowDown");
    expect(document.activeElement?.textContent).toBe("Diff");
    tab.dispose();

    closeFileMenu();
    document.body.replaceChildren();
    await filesTab();
    rightClick(fileRow("main.rs"));
    await settle();
    expect(menuItems()).toEqual(["View", "Editor (default)", "<b>Viewer</b>"]);
  });

  it("asks Rust for the comparison by path and draws it stacked, signs and numbers per side", async () => {
    const tab = await openDiff();
    expect(menu()).toBeNull();
    expect(ipc.callsTo("workspace_file_diff")).toEqual([
      { command: "workspace_file_diff", args: { session_id: "s-1", path: ["src", "lib.rs"] } },
    ]);
    expect(viewer.element.hasAttribute("open")).toBe(true);
    expect(viewer.element.classList.contains("file-viewer-diff")).toBe(true);
    expect(viewer.element.querySelector("h2")?.textContent).toContain("src/lib.rs");
    const rows = tableRows();
    expect(rows.map((row) => row.className)).toEqual([
      "code-row diff-same",
      "code-row diff-removed",
      "code-row diff-added",
      "code-row diff-same",
      "code-row diff-added",
    ]);
    expect(rows.map(cells)).toEqual([
      ["1", "1", " ", "keep"],
      ["2", "", "−", "<b>old</b>"],
      ["", "2", "+", "new"],
      ["3", "3", " ", "tail"],
      ["", "4", "+", "more"],
    ]);
    // Untrusted text stays text, and a screen reader hears what changed.
    expect(viewer.element.querySelector(".code-table b")).toBeNull();
    expect(rows[1]?.querySelector(".visually-hidden")?.textContent).toBe("Removed: ");
    expect(rows[2]?.querySelector(".visually-hidden")?.textContent).toBe("Added: ");
    expect(viewer.element.querySelector(".file-viewer-summary")?.textContent).toContain("+2 −1");
    expect(viewer.element.querySelector("textarea, input, [contenteditable]")).toBeNull();
    tab.dispose();
  });

  it("switches to side by side and back without reading again, keeping the choice", async () => {
    const tab = await openDiff();
    const layout = viewer.element.querySelector('[role="radiogroup"]') as HTMLElement;
    expect(layout.getAttribute("aria-label")).toBe("Diff layout");
    control("Side by side").click();
    expect(viewer.element.querySelector(".diff-split")).not.toBeNull();
    expect(tableRows().map(cells)).toEqual([
      ["1", " ", "keep", "1", " ", "keep"],
      ["2", "−", "<b>old</b>", "2", "+", "new"],
      ["3", " ", "tail", "3", " ", "tail"],
      ["", "", "", "4", "+", "more"],
    ]);
    expect(tableRows()[3]?.querySelectorAll(".diff-empty")).toHaveLength(3);
    expect(ipc.callsTo("workspace_file_diff")).toHaveLength(1);
    expect(viewer.element.querySelector('[role="radio"][aria-checked="true"]')?.textContent).toBe(
      "Side by side",
    );

    // Closing the viewer keeps the choice for the next diff.
    viewer.close();
    viewer.showDiff({ sessionId: "s-1", path: ["src", "lib.rs"] });
    await settle();
    expect(viewer.element.querySelector(".diff-split")).not.toBeNull();
    control("Stacked").click();
    expect(viewer.element.querySelector(".diff-stacked")).not.toBeNull();
    tab.dispose();
  });

  it("names a new file, converted line endings, and no changes", async () => {
    const tab = await openDiff(
      compared({
        in_head: false,
        old_text: "",
        new_text: "a\n",
        runs: [{ kind: "added", lines: 1 }],
      }),
    );
    expect(viewer.element.textContent).toContain(DIFF_NEW_FILE);
    tab.dispose();

    ipc.on("workspace_file_diff", () =>
      compared({
        old_text: "a\n",
        new_text: "a\n",
        runs: [{ kind: "same", lines: 1 }],
        line_endings_normalized: true,
      }),
    );
    viewer.showDiff({ sessionId: "s-1", path: ["a"] });
    await settle();
    expect(viewer.element.textContent).toContain(DIFF_NORMALIZED);
    expect(viewer.element.textContent).toContain(DIFF_NO_CHANGES);
    expect(viewer.element.textContent).not.toContain(DIFF_NEW_FILE);
  });

  it.each([
    [{ state: "binary" }, DIFF_BINARY],
    [{ state: "too_large" }, "larger than 1 MiB"],
    [{ state: "not_repository" }, DIFF_NOT_REPOSITORY],
    [{ state: "unavailable", note: "HEAD cannot be read" }, "HEAD cannot be read"],
  ] as const)("says why nothing is compared for %o", async (overrides, expected) => {
    await openDiff(
      compared({ ...overrides, old_text: "", new_text: "", runs: [] } as Partial<FileDiffView>),
    );
    expect(viewer.element.textContent).toContain(expected);
    expect(tableRows()).toHaveLength(0);
    expect(codeArea().hidden).toBe(true);
  });

  it("refuses an answer whose runs do not match its texts, and reports a failure", async () => {
    await openDiff(compared({ runs: [{ kind: "same", lines: 1 }] }));
    expect(viewer.element.querySelector('[role="alert"]')?.textContent).toBe(DIFF_INVALID);
    expect(tableRows()).toHaveLength(0);

    ipc.on("workspace_file_diff", () => rejection("unknown_workspace", "not registered"));
    viewer.showDiff({ sessionId: "s-1", path: ["a"] });
    await settle();
    expect(viewer.element.querySelector('[role="alert"]')?.textContent).toBe(
      "The comparison could not be shown: not registered",
    );
  });

  it("draws only the first rows of a very long comparison and says so", async () => {
    const count = MAX_ROWS + 5;
    await openDiff(
      compared({
        in_head: false,
        old_text: "",
        new_text: "x\n".repeat(count),
        runs: [{ kind: "added", lines: count }],
      }),
    );
    expect(tableRows()).toHaveLength(MAX_ROWS);
    expect(viewer.element.textContent).toContain(
      `Showing the first ${MAX_ROWS.toLocaleString("en")} of ${count.toLocaleString("en")} lines`,
    );
    // Drawing every row up to the limit is slow in jsdom, and took longer
    // than the default five seconds in CI.
  }, 30_000);
});

describe("wrapping lines", () => {
  /** Pretend layout: each line is `rows[text]` rows of 18 pixels tall. */
  function fakeLayout(rows: Record<string, number>): void {
    vi.spyOn(window, "getComputedStyle").mockImplementation(
      () => ({ lineHeight: "18px" }) as CSSStyleDeclaration,
    );
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
      this: HTMLElement,
    ) {
      const height = 18 * (rows[this.firstChild?.textContent ?? ""] ?? 1);
      return { height } as DOMRect;
    });
  }

  afterEach(() => {
    vi.restoreAllMocks();
  });

  async function viewing(body: string) {
    ipc = installFakeIpc({ workspace_file_view: () => text(body) });
    document.body.append(viewer.element);
    viewer.show({ sessionId: "s-1", path: ["a.txt"] });
    await settle();
    vi.runAllTimers();
  }

  function marks(): string[] {
    return Array.from(viewer.element.querySelectorAll(".wrap-mark")).map(
      (mark) => mark.textContent ?? "",
    );
  }

  it("toggles wrapping and marks each visual row a wrapped line continues past", async () => {
    fakeLayout({ short: 1, long: 3, middle: 2 });
    await viewing("short\nlong\nmiddle\n");
    const wrap = control("Wrap lines");
    expect(wrap.getAttribute("aria-pressed")).toBe("false");
    expect(codeArea().classList.contains("wrap")).toBe(false);
    expect(marks()).toEqual(["", "", ""]);

    wrap.click();
    vi.runAllTimers();
    expect(wrap.getAttribute("aria-pressed")).toBe("true");
    expect(codeArea().classList.contains("wrap")).toBe(true);
    expect(marks()).toEqual(["", `${WRAP_MARK}\n${WRAP_MARK}`, WRAP_MARK]);
    const lines = Array.from(viewer.element.querySelectorAll(".code-line"));
    expect(lines.map((line) => line.classList.contains("wrapped"))).toEqual([false, true, true]);
    // The marks are decoration: hidden from assistive technology.
    for (const mark of viewer.element.querySelectorAll(".wrap-mark")) {
      expect(mark.getAttribute("aria-hidden")).toBe("true");
    }

    wrap.click();
    vi.runAllTimers();
    expect(lines.map((line) => line.classList.contains("wrapped"))).toEqual([false, false, false]);
  });

  it("keeps the wrap choice for the next file and for the diff view, after closing", async () => {
    fakeLayout({ long: 2 });
    await viewing("long\n");
    control("Wrap lines").click();
    vi.runAllTimers();
    viewer.close();

    ipc.on("workspace_file_diff", () =>
      compared({
        old_text: "",
        new_text: "long\n",
        in_head: false,
        runs: [{ kind: "added", lines: 1 }],
      }),
    );
    viewer.showDiff({ sessionId: "s-1", path: ["a.txt"] });
    await settle();
    vi.runAllTimers();
    expect(control("Wrap lines").getAttribute("aria-pressed")).toBe("true");
    expect(marks()).toEqual([WRAP_MARK]);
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
    expect(codeArea().hidden).toBe(true);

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
    expect(shownLines()).toEqual(["kept"]);
    viewer.element.dispatchEvent(new Event("close"));
    expect(codeArea().textContent).toBe("");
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
