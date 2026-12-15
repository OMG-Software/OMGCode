import { el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { IpcFailure } from "../ipc/errors";
import type { FileHandlerView } from "../ipc/types";
import type { FileTarget, FileViewer } from "./file_viewer";

export const MENU_FINDING = "Finding applications…";
export const MENU_NONE = "No application is registered for this file type.";
export const MENU_WAITING = "Confirm in the system dialog…";

/** The menu that is open, if any: only one is open at a time across the window. */
let current: { close(focus: boolean): void } | null = null;

/** Closes the open file menu, if any, without moving the focus. */
export function closeFileMenu(): void {
  current?.close(false);
}

function failureText(reason: unknown, fallback: string): string {
  return reason instanceof IpcFailure && reason.message !== "" ? reason.message : fallback;
}

function menuItem(text: string, onChoose: () => void, extraClass = ""): HTMLButtonElement {
  const item = el("button", {
    class: extraClass === "" ? "file-menu-item" : `file-menu-item ${extraClass}`,
    text,
    attrs: { role: "menuitem", tabindex: "-1" },
  });
  item.type = "button";
  item.addEventListener("click", onChoose);
  return item;
}

/** What a file row's menu offers besides **View** and **Open with**. */
export interface FileMenuOptions {
  /**
   * Offer **Diff**, which compares the file with its version in the last commit (ADR-0160). The
   * Git tab sets it; a file the Git tab lists is one Git tracks or could track.
   */
  diff?: boolean;
}

/**
 * Opens the file menu for `target` under `anchor` (ADR-0155): **View**, **Diff** when `options`
 * asks for it (ADR-0160), then the applications Rust lists under **Open with**. Choosing one asks Rust to open the file, which shows a native
 * confirmation first; the webview names the application only by the identifier Rust gave.
 * Application names are display text. The menu is placed by its stylesheet under the row it
 * belongs to, so no position is written as a style. Escape, Tab, or a click elsewhere closes it.
 */
export function openFileMenu(
  anchor: HTMLElement,
  target: FileTarget,
  viewer: FileViewer,
  returnFocus: HTMLElement,
  options: FileMenuOptions = {},
): void {
  current?.close(false);
  let closed = false;
  let busy = false;
  const handlersBox = el("div", { class: "file-menu-handlers", attrs: { role: "group" } });
  const note = el("p", { class: "file-menu-note", text: MENU_FINDING });
  const view = menuItem("View", () => {
    // The row takes the focus first, so the modal viewer returns it there when it closes.
    close(true);
    viewer.show(target);
  });
  const diff =
    options.diff === true
      ? menuItem("Diff", () => {
          close(true);
          viewer.showDiff(target);
        })
      : null;
  const label = el("p", {
    class: "file-menu-label",
    text: "Open with",
    attrs: { id: "file-menu-open-with" },
  });
  handlersBox.setAttribute("aria-labelledby", "file-menu-open-with");
  const menu = el(
    "div",
    { class: "file-menu", attrs: { role: "menu", "aria-label": "File actions" } },
    view,
    diff,
    el("hr", { class: "file-menu-separator", attrs: { role: "separator" } }),
    label,
    handlersBox,
    note,
  );

  function items(): HTMLButtonElement[] {
    return [...menu.querySelectorAll<HTMLButtonElement>(".file-menu-item")].filter(
      (item) => !item.disabled,
    );
  }

  function setNote(text: string | null, alert = false): void {
    note.hidden = text === null;
    note.classList.toggle("file-menu-error", alert);
    if (alert) {
      note.setAttribute("role", "alert");
    } else {
      note.removeAttribute("role");
    }
    replaceChildren(note, text ?? "");
  }

  function close(focus: boolean): void {
    if (closed) {
      return;
    }
    closed = true;
    menu.remove();
    anchor.classList.remove("file-menu-open");
    document.removeEventListener("pointerdown", onPointer, true);
    if (current?.close === close) {
      current = null;
    }
    if (focus) {
      returnFocus.focus();
    }
  }

  function onPointer(event: Event): void {
    if (!busy && !menu.contains(event.target as Node)) {
      close(false);
    }
  }

  async function openWith(handler: FileHandlerView, chosen: HTMLButtonElement): Promise<void> {
    busy = true;
    for (const item of menu.querySelectorAll<HTMLButtonElement>(".file-menu-item")) {
      item.disabled = true;
    }
    setNote(MENU_WAITING);
    try {
      await api.workspaceFileOpenWith(target.sessionId, target.path, handler.id);
      busy = false;
      close(true);
    } catch (reason) {
      busy = false;
      if (closed) {
        return;
      }
      if (reason instanceof IpcFailure && reason.code === "cancelled") {
        close(true);
        return;
      }
      for (const item of menu.querySelectorAll<HTMLButtonElement>(".file-menu-item")) {
        item.disabled = false;
      }
      setNote(failureText(reason, "The application could not be started."), true);
      chosen.focus();
    }
  }

  async function loadHandlers(): Promise<void> {
    try {
      const found = await api.workspaceFileHandlers(target.sessionId, target.path);
      if (closed) {
        return;
      }
      const buttons = found.handlers.map((handler) => {
        const item = menuItem(
          handler.default ? `${handler.name} (default)` : handler.name,
          () => void openWith(handler, item),
          "file-menu-app",
        );
        return item;
      });
      replaceChildren(handlersBox, ...buttons);
      setNote(buttons.length > 0 ? null : (found.note ?? MENU_NONE));
    } catch (reason) {
      if (!closed) {
        setNote(failureText(reason, "The applications could not be listed."), true);
      }
    }
  }

  menu.addEventListener("keydown", (event) => {
    const list = items();
    const index = list.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      if (!busy) {
        close(true);
      }
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (list.length > 0) {
        const step = event.key === "ArrowDown" ? 1 : -1;
        const next = (index + step + list.length) % list.length;
        list[next]?.focus();
      }
    } else if (event.key === "Home" || event.key === "End") {
      event.preventDefault();
      (event.key === "Home" ? list[0] : list[list.length - 1])?.focus();
    } else if (event.key === "Tab" && !busy) {
      close(false);
    }
  });

  anchor.classList.add("file-menu-open");
  anchor.append(menu);
  // The side panel scrolls; bring a menu near its end into view. Not every webview (nor jsdom)
  // has the call.
  if (typeof menu.scrollIntoView === "function") {
    menu.scrollIntoView({ block: "nearest" });
  }
  document.addEventListener("pointerdown", onPointer, true);
  current = { close };
  view.focus();
  void loadHandlers();
}

/**
 * Makes `row` open the file menu for `target` on a right-click, the Menu key, or Shift+F10, and
 * view the file on Enter or a double-click. `target` is read when the menu opens, so it follows
 * the tab's open session.
 */
export function attachFileMenu(
  row: HTMLElement,
  anchor: HTMLElement,
  target: () => FileTarget | null,
  viewer: FileViewer,
  options: FileMenuOptions = {},
): void {
  if (row.tabIndex < 0) {
    row.tabIndex = 0;
  }
  row.setAttribute("aria-haspopup", "menu");
  // Events from the menu itself bubble through the row it is placed in; they are the menu's.
  const fromMenu = (event: Event): boolean =>
    event.target instanceof Element && event.target.closest(".file-menu") !== null;
  const open = (): void => {
    const chosen = target();
    if (chosen !== null) {
      openFileMenu(anchor, chosen, viewer, row, options);
    }
  };
  row.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    if (!fromMenu(event)) {
      open();
    }
  });
  row.addEventListener("keydown", (event) => {
    if (fromMenu(event)) {
      return;
    }
    if (event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey)) {
      event.preventDefault();
      open();
    } else if (event.key === "Enter" && event.target === row) {
      event.preventDefault();
      const chosen = target();
      if (chosen !== null) {
        viewer.show(chosen);
      }
    }
  });
  row.addEventListener("dblclick", (event) => {
    if (fromMenu(event)) {
      return;
    }
    const chosen = target();
    if (chosen !== null) {
      viewer.show(chosen);
    }
  });
}
