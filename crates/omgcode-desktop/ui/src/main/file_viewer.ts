import { button, el, replaceChildren } from "../dom";
import { api } from "../ipc/client";
import { IpcFailure } from "../ipc/errors";
import type { FileDiffView, FileView } from "../ipc/types";
import { closeDialog, openDialog } from "../ui/dialog";
import { segmented } from "../ui/segmented";
import {
  changeCounts,
  type DiffRow,
  diffRows,
  extraRows,
  type LineKind,
  type SideCell,
  splitLines,
  splitRows,
} from "./diff_rows";

/** A file of the open session's workspace, named by its components (ADR-0155). */
export interface FileTarget {
  sessionId: string;
  /** Relative components; Rust validates them again. */
  path: string[];
}

export const VIEWER_LOADING = "Loading…";
export const VIEWER_BINARY =
  "This file is not text, so it is not shown here. Use Open with to open it in another application.";
export const DIFF_BINARY =
  "This file or its committed version is not text, so no comparison is shown.";
export const DIFF_NOT_REPOSITORY =
  "The workspace is not a Git repository, so there is nothing to compare with.";
export const DIFF_NO_CHANGES = "No changes since the last commit.";
export const DIFF_NEW_FILE = "New file: the last commit does not have it.";
export const DIFF_NORMALIZED =
  "The last commit stores LF line endings, so this file's CRLF endings were compared as LF.";
export const DIFF_INVALID = "The comparison could not be shown: its line counts do not match.";
/** The mark drawn at the end of each visual row a wrapped line continues past. */
export const WRAP_MARK = "↩";

/**
 * The most lines drawn as numbered rows. A longer file is shown as one text node without line
 * numbers or wrap marks, and a longer comparison shows its first rows only, so one large file
 * cannot stall the window.
 */
export const MAX_ROWS = 20_000;

/** The viewer's text for a file larger than `maxBytes`. */
export function tooLargeText(maxBytes: number): string {
  const mib = Math.round(maxBytes / (1024 * 1024));
  return `This file is larger than ${mib} MiB, so it is not shown here. Use Open with to open it in another application.`;
}

/** The diff view's text when a side is larger than `maxBytes`. */
export function diffTooLargeText(maxBytes: number): string {
  const mib = Math.round(maxBytes / (1024 * 1024));
  return `This file or its committed version is larger than ${mib} MiB, so no comparison is shown.`;
}

export type DiffLayout = "stacked" | "split";

export interface FileViewer {
  /** The `<dialog>`; the window adds it to the document once. */
  element: HTMLDialogElement;
  /** Opens the viewer on `target` and reads it; a later call replaces an earlier one. */
  show(target: FileTarget): void;
  /** Opens the viewer on `target` compared with its `HEAD` version (ADR-0160). */
  showDiff(target: FileTarget): void;
  close(): void;
}

const SIGN: Readonly<Record<LineKind, string>> = { same: " ", removed: "−", added: "+" };
const KIND_LABEL: Readonly<Record<LineKind, string>> = {
  same: "Unchanged",
  removed: "Removed",
  added: "Added",
};

/** The number of digits in the largest line number, for the number columns' width class. */
function digitsClass(largest: number): string {
  return `digits-${Math.min(7, Math.max(1, String(largest).length))}`;
}

/**
 * A line's text, in a block that wrap marks can be measured against and placed in. The text is
 * one text node; the marks are decoration, hidden from assistive technology and not selectable.
 */
function lineText(text: string): HTMLElement {
  return el(
    "div",
    { class: "code-line" },
    text,
    el("span", { class: "wrap-mark", attrs: { "aria-hidden": "true" } }),
  );
}

function numberCell(value: number | null): HTMLTableCellElement {
  return el("td", { class: "code-num", text: value === null ? "" : String(value) });
}

function signCell(kind: LineKind): HTMLTableCellElement {
  return el("td", {
    class: "code-sign",
    text: SIGN[kind],
    attrs: kind === "same" ? { "aria-hidden": "true" } : { title: KIND_LABEL[kind] },
  });
}

function textCell(text: string, kind: LineKind | null): HTMLTableCellElement {
  const cell = el("td", { class: "code-text" }, lineText(text));
  if (kind !== null && kind !== "same") {
    // Read before the line's text, since colour alone carries nothing to a screen reader.
    cell.prepend(el("span", { class: "visually-hidden", text: `${KIND_LABEL[kind]}: ` }));
  }
  return cell;
}

function table(className: string, columns: string[], rows: HTMLTableRowElement[]): HTMLElement {
  return el(
    "table",
    { class: className },
    el("colgroup", {}, ...columns.map((column) => el("col", { class: column }))),
    el("tbody", {}, ...rows),
  );
}

function viewTable(lines: readonly string[]): HTMLElement {
  const rows = lines.map((line, index) =>
    el("tr", { class: "code-row" }, numberCell(index + 1), textCell(line, null)),
  );
  return table(`code-table code-view ${digitsClass(lines.length)}`, ["num-col", "text-col"], rows);
}

function stackedTable(rows: readonly DiffRow[], largest: number): HTMLElement {
  const drawn = rows.map((row) =>
    el(
      "tr",
      { class: `code-row diff-${row.kind}` },
      numberCell(row.oldNumber),
      numberCell(row.newNumber),
      signCell(row.kind),
      textCell(row.text, row.kind),
    ),
  );
  return table(
    `code-table diff-stacked ${digitsClass(largest)}`,
    ["num-col", "num-col", "sign-col", "text-col"],
    drawn,
  );
}

function sideCells(cell: SideCell | null): HTMLTableCellElement[] {
  if (cell === null) {
    const empty = (className: string): HTMLTableCellElement =>
      el("td", { class: `${className} diff-empty` });
    return [empty("code-num"), empty("code-sign"), empty("code-text")];
  }
  const kindClass = `diff-${cell.kind}`;
  const cells = [numberCell(cell.number), signCell(cell.kind), textCell(cell.text, cell.kind)];
  for (const part of cells) {
    part.classList.add(kindClass);
  }
  return cells;
}

function splitTable(rows: readonly DiffRow[], largest: number): HTMLElement {
  const drawn = splitRows(rows).map((row) =>
    el("tr", { class: "code-row" }, ...sideCells(row.left), ...sideCells(row.right)),
  );
  return table(
    `code-table diff-split ${digitsClass(largest)}`,
    ["num-col", "sign-col", "text-col", "num-col", "sign-col", "text-col"],
    drawn,
  );
}

/**
 * A read-only viewer for one workspace file (ADR-0155) that can also compare it with its `HEAD`
 * version (ADR-0160). Rust returns at most 1 MiB of text per side, or says a side is binary or
 * too large. Every line is untrusted and goes into its own text node, so nothing in it is markup,
 * a link, or a style. Nothing can be edited or saved, and nothing is sent back.
 *
 * **Wrap lines** wraps long lines instead of scrolling sideways; a wrapped line shows
 * {@link WRAP_MARK} at the end of each visual row it continues past. The marks are measured after
 * layout and redrawn when the view's width changes. The wrap choice and the diff layout carry over
 * to the next file, so closing the viewer keeps them; they last until the `main` window closes or
 * reloads, and nothing is stored.
 */
export function createFileViewer(): FileViewer {
  const title = el("h2", {
    class: "file-viewer-title",
    attrs: { id: "file-viewer-title" },
  });
  const summary = el("p", { class: "file-viewer-summary muted" });
  const status = el("p", { class: "file-viewer-status muted", attrs: { role: "status" } });
  const notes = el("div", { class: "file-viewer-notes" });
  const body = el("div", {
    class: "file-viewer-text",
    attrs: { tabindex: "0", role: "region", "aria-labelledby": "file-viewer-title" },
  });
  const layoutSlot = el("div", { class: "file-viewer-layout" });
  const wrapButton = button("Wrap lines", () => setWrap(!wrap), {
    class: "file-viewer-wrap",
    attrs: { "aria-pressed": "false" },
  });
  const closeButton = button("Close", () => close(), { class: "file-viewer-close" });
  const dialog = el(
    "dialog",
    { class: "dialog file-viewer", attrs: { "aria-labelledby": "file-viewer-title" } },
    el(
      "div",
      { class: "file-viewer-head" },
      el("div", { class: "file-viewer-heading" }, title, summary),
      el("div", { class: "file-viewer-tools" }, layoutSlot, wrapButton, closeButton),
    ),
    status,
    notes,
    body,
  );

  // Each read carries the counter it started with; a stale answer is dropped.
  let reads = 0;
  let wrap = false;
  let layout: DiffLayout = "stacked";
  let mode: "view" | "diff" = "view";
  /** The rows of the comparison on show, kept so the layout can change without a new read. */
  let shownDiff: { rows: DiffRow[]; largest: number } | null = null;
  let markFrame: number | null = null;

  function setStatus(text: string | null, alert = false): void {
    status.hidden = text === null;
    status.classList.toggle("file-viewer-error", alert);
    status.setAttribute("role", alert ? "alert" : "status");
    replaceChildren(status, text ?? "");
  }

  function setNotes(...texts: string[]): void {
    replaceChildren(notes, ...texts.map((text) => el("p", { class: "file-viewer-note", text })));
    notes.hidden = texts.length === 0;
  }

  function clearBody(): void {
    shownDiff = null;
    replaceChildren(body);
    body.hidden = true;
    replaceChildren(summary);
    summary.hidden = true;
  }

  /** Writes the wrap marks: a measuring pass, then a writing pass, so layout runs once. */
  function drawMarks(): void {
    markFrame = null;
    const lines = Array.from(body.querySelectorAll<HTMLElement>(".code-line"));
    if (!wrap) {
      for (const line of lines) {
        line.classList.remove("wrapped");
      }
      return;
    }
    const first = lines[0];
    const rowHeight =
      first === undefined ? 0 : Number.parseFloat(getComputedStyle(first).lineHeight);
    const extras = extraRows(
      lines.map((line) => line.getBoundingClientRect().height),
      rowHeight,
    );
    lines.forEach((line, index) => {
      const extra = extras[index] ?? 0;
      const mark = line.lastElementChild;
      line.classList.toggle("wrapped", extra > 0);
      if (mark !== null) {
        mark.textContent = extra > 0 ? Array(extra).fill(WRAP_MARK).join("\n") : "";
      }
    });
  }

  function scheduleMarks(): void {
    if (markFrame !== null || !dialog.open) {
      return;
    }
    if (typeof requestAnimationFrame !== "function") {
      drawMarks();
      return;
    }
    markFrame = requestAnimationFrame(drawMarks);
  }

  const observer = typeof ResizeObserver === "function" ? new ResizeObserver(scheduleMarks) : null;
  observer?.observe(body);

  function setWrap(next: boolean): void {
    wrap = next;
    wrapButton.setAttribute("aria-pressed", String(wrap));
    body.classList.toggle("wrap", wrap);
    scheduleMarks();
  }

  function renderLayoutChoice(): void {
    if (mode !== "diff") {
      replaceChildren(layoutSlot);
      return;
    }
    replaceChildren(
      layoutSlot,
      segmented<DiffLayout>({
        label: "Diff layout",
        choices: [
          ["stacked", "Stacked"],
          ["split", "Side by side"],
        ],
        value: layout,
        onChoose: (next) => {
          layout = next;
          renderLayoutChoice();
          layoutSlot.querySelector<HTMLElement>('[aria-checked="true"]')?.focus();
          drawDiff();
        },
      }),
    );
  }

  function drawDiff(): void {
    if (shownDiff === null) {
      return;
    }
    const rows = shownDiff.rows.slice(0, MAX_ROWS);
    replaceChildren(
      body,
      layout === "split"
        ? splitTable(rows, shownDiff.largest)
        : stackedTable(rows, shownDiff.largest),
    );
    body.hidden = rows.length === 0;
    scheduleMarks();
  }

  function renderView(view: FileView): void {
    if (view.state !== "text") {
      clearBody();
      setStatus(view.state === "binary" ? VIEWER_BINARY : tooLargeText(view.max_bytes));
      return;
    }
    const lines = splitLines(view.text);
    if (lines.length === 0) {
      clearBody();
      setStatus("This file is empty.");
      return;
    }
    setStatus(null);
    body.hidden = false;
    if (lines.length > MAX_ROWS) {
      // One text node, as before ADR-0160: no numbers or marks, but the wrap choice still holds.
      setNotes(
        `This file has more than ${MAX_ROWS.toLocaleString("en")} lines, so it is shown without line numbers or wrap marks.`,
      );
      replaceChildren(body, el("pre", { class: "code-plain", text: view.text }));
      return;
    }
    replaceChildren(body, viewTable(lines));
    scheduleMarks();
  }

  function renderDiff(view: FileDiffView): void {
    switch (view.state) {
      case "binary":
        clearBody();
        setStatus(DIFF_BINARY);
        return;
      case "too_large":
        clearBody();
        setStatus(diffTooLargeText(view.max_bytes));
        return;
      case "not_repository":
        clearBody();
        setStatus(DIFF_NOT_REPOSITORY);
        return;
      case "unavailable":
        clearBody();
        setStatus(
          `The committed version could not be read${view.note === null ? "." : `: ${view.note}`}`,
          true,
        );
        return;
      case "text":
        break;
    }
    const rows = diffRows(view);
    if (rows === null) {
      clearBody();
      setStatus(DIFF_INVALID, true);
      return;
    }
    const counts = changeCounts(rows);
    const largest = Math.max(splitLines(view.old_text).length, splitLines(view.new_text).length);
    const texts: string[] = [];
    if (!view.in_head) {
      texts.push(DIFF_NEW_FILE);
    }
    if (view.line_endings_normalized) {
      texts.push(DIFF_NORMALIZED);
    }
    if (rows.length > MAX_ROWS) {
      texts.push(
        `Showing the first ${MAX_ROWS.toLocaleString("en")} of ${rows.length.toLocaleString("en")} lines of the comparison.`,
      );
    }
    setNotes(...texts);
    replaceChildren(
      summary,
      el("span", { class: "diff-count-added", text: `+${counts.added}` }),
      " ",
      el("span", { class: "diff-count-removed", text: `−${counts.removed}` }),
      el("span", { class: "visually-hidden", text: " lines added and removed" }),
    );
    summary.hidden = false;
    if (rows.length === 0) {
      setStatus("This file is empty in both versions.");
    } else if (counts.added === 0 && counts.removed === 0) {
      setStatus(DIFF_NO_CHANGES);
    } else {
      setStatus(null);
    }
    shownDiff = { rows, largest };
    drawDiff();
  }

  function close(): void {
    reads += 1;
    closeDialog(dialog);
    clearBody();
  }

  function open(target: FileTarget, next: "view" | "diff"): number {
    const read = ++reads;
    mode = next;
    dialog.classList.toggle("file-viewer-diff", mode === "diff");
    replaceChildren(title, target.path.join("/"));
    if (mode === "diff") {
      title.append(
        el("span", { class: "file-viewer-kind muted", text: " — changes since the last commit" }),
      );
    }
    renderLayoutChoice();
    clearBody();
    setNotes();
    setStatus(VIEWER_LOADING);
    if (!dialog.open) {
      openDialog(dialog);
    }
    return read;
  }

  function failed(read: number, error: unknown, what: string): void {
    if (read === reads) {
      const reason = error instanceof IpcFailure ? error.message : `The ${what} could not be read.`;
      setStatus(`The ${what} could not be shown: ${reason}`, true);
    }
  }

  async function show(target: FileTarget): Promise<void> {
    const read = open(target, "view");
    try {
      const view = await api.workspaceFileView(target.sessionId, target.path);
      if (read === reads) {
        renderView(view);
      }
    } catch (error) {
      failed(read, error, "file");
    }
  }

  async function showDiff(target: FileTarget): Promise<void> {
    const read = open(target, "diff");
    try {
      const view = await api.workspaceFileDiff(target.sessionId, target.path);
      if (read === reads) {
        renderDiff(view);
      }
    } catch (error) {
      failed(read, error, "comparison");
    }
  }

  dialog.addEventListener("close", () => {
    reads += 1;
    clearBody();
  });

  setWrap(false);
  setNotes();
  clearBody();

  return {
    element: dialog,
    show(target) {
      void show(target);
    },
    showDiff(target) {
      void showDiff(target);
    },
    close,
  };
}
