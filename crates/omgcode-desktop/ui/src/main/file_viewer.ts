import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { IpcFailure } from "../ipc/errors";
import type { FileView } from "../ipc/types";
import { closeDialog, openDialog } from "../ui/dialog";

/** A file of the open session's workspace, named by its components (ADR-0155). */
export interface FileTarget {
  sessionId: string;
  /** Relative components; Rust validates them again. */
  path: string[];
}

export const VIEWER_LOADING = "Loading…";
export const VIEWER_BINARY =
  "This file is not text, so it is not shown here. Use Open with to open it in another application.";

/** The viewer's text for a file larger than `maxBytes`. */
export function tooLargeText(maxBytes: number): string {
  const mib = Math.round(maxBytes / (1024 * 1024));
  return `This file is larger than ${mib} MiB, so it is not shown here. Use Open with to open it in another application.`;
}

export interface FileViewer {
  /** The `<dialog>`; the window adds it to the document once. */
  element: HTMLDialogElement;
  /** Opens the viewer on `target` and reads it; a later call replaces an earlier one. */
  show(target: FileTarget): void;
  close(): void;
}

/**
 * A read-only viewer for one workspace file (ADR-0155). Rust returns the whole file as text, at
 * most 1 MiB, or says it is binary or too large. The text is untrusted and goes into one text
 * node inside a `<pre>`, so nothing in it is markup, a link, or a style. Nothing can be edited
 * or saved, and nothing is sent back.
 */
export function createFileViewer(): FileViewer {
  const title = el("h2", {
    class: "file-viewer-title",
    attrs: { id: "file-viewer-title" },
  });
  const status = el("p", { class: "file-viewer-status muted", attrs: { role: "status" } });
  const body = el("pre", {
    class: "file-viewer-text",
    attrs: { tabindex: "0", "aria-labelledby": "file-viewer-title" },
  });
  const closeButton = button("Close", () => close(), { class: "file-viewer-close" });
  const dialog = el(
    "dialog",
    { class: "dialog file-viewer", attrs: { "aria-labelledby": "file-viewer-title" } },
    el("div", { class: "file-viewer-head" }, title, closeButton),
    status,
    body,
  );
  // Each read carries the counter it started with; a stale answer is dropped.
  let reads = 0;

  function setStatus(text: string | null, alert = false): void {
    status.hidden = text === null;
    status.classList.toggle("file-viewer-error", alert);
    if (alert) {
      status.setAttribute("role", "alert");
    } else {
      status.setAttribute("role", "status");
    }
    replaceChildren(status, text ?? "");
  }

  function render(view: FileView): void {
    if (view.state === "text") {
      setStatus(view.text === "" ? "This file is empty." : null);
      body.hidden = view.text === "";
      replaceChildren(body, view.text);
      return;
    }
    body.hidden = true;
    replaceChildren(body);
    setStatus(view.state === "binary" ? VIEWER_BINARY : tooLargeText(view.max_bytes));
  }

  function close(): void {
    reads += 1;
    closeDialog(dialog);
    replaceChildren(body);
  }

  async function show(target: FileTarget): Promise<void> {
    const read = ++reads;
    replaceChildren(title, target.path.join("/"));
    replaceChildren(body);
    body.hidden = true;
    setStatus(VIEWER_LOADING);
    if (!dialog.open) {
      openDialog(dialog);
    }
    try {
      const view = await api.workspaceFileView(target.sessionId, target.path);
      if (read === reads) {
        render(view);
      }
    } catch (error) {
      if (read === reads) {
        const reason = error instanceof IpcFailure ? error.message : "The file could not be read.";
        setStatus(`The file could not be shown: ${reason}`, true);
      }
    }
  }

  dialog.addEventListener("close", () => {
    reads += 1;
    replaceChildren(body);
  });

  return {
    element: dialog,
    show(target) {
      void show(target);
    },
    close,
  };
}
