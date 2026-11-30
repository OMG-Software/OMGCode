import { el, replaceChildren } from "../../dom";
import { copyText } from "../clipboard";
import { Emulator } from "./emulator";
import { encodeKey, preparePaste } from "./keys";

/** The size before the first measurement, and where nothing can be measured. */
export const DEFAULT_COLS = 80;
export const DEFAULT_ROWS = 24;
/** The bounds Rust enforces (`TERMINAL_MAX_COLS` and `TERMINAL_MAX_ROWS` and their minimums). */
export const MIN_COLS = 2;
export const MAX_COLS = 500;
export const MIN_ROWS = 1;
export const MAX_ROWS = 200;
/** The wait that joins a burst of output into one paint. */
export const RENDER_DELAY_MS = 16;
/** The wait that joins a drag of the panel's edge into one resize request. */
export const RESIZE_DELAY_MS = 120;
/** Lines one turn of the wheel scrolls. */
export const WHEEL_LINES = 3;
/** Characters in the probe that measures one cell. */
const PROBE_CHARS = 40;

export interface TerminalViewHandlers {
  /** Text for the shell: keystrokes, a paste, or the emulator's answer to the shell's query. */
  onData(data: string): void;
  /** The screen's size changed. Called once a drag of the panel's edge settles. */
  onResize(cols: number, rows: number): void;
}

export interface TerminalView {
  element: HTMLElement;
  /**
   * Gives output bytes from the shell to the screen. `parsed` is called once the screen has
   * taken them in, which is what the shell's flow control waits for.
   */
  write(bytes: Uint8Array, parsed?: () => void): void;
  /** Re-measures the surface and resizes the screen to fit. */
  refit(): void;
  /** Whether the view is on screen. A view that is not paints nothing and keeps its screen. */
  setActive(active: boolean): void;
  focus(): void;
  size(): { cols: number; rows: number };
  dispose(): void;
}

function clamp(value: number, low: number, high: number): number {
  return Math.min(Math.max(value, low), high);
}

/**
 * The terminal's screen and keyboard. The emulator holds the screen; this draws the visible rows
 * as text nodes and class names, and turns keys and pastes into bytes for the shell. It writes no
 * HTML and no inline style, and it reads no clipboard: a paste is the page's own paste event, and
 * a copy writes only the text the operator selected here (ADR-0124).
 *
 * Selecting rows and copying works as it does for any text. The wheel and Shift+Page keys scroll
 * the kept lines. Mouse reporting, links, and title changes from the shell are not supported.
 */
export function createTerminalView(
  handlers: TerminalViewHandlers,
  initial?: { cols: number; rows: number },
): TerminalView {
  let cols = initial?.cols ?? DEFAULT_COLS;
  let rows = initial?.rows ?? DEFAULT_ROWS;
  let active = false;
  let disposed = false;
  let paintTimer: ReturnType<typeof setTimeout> | null = null;
  let resizeTimer: ReturnType<typeof setTimeout> | null = null;
  const drawn: string[] = [];
  const rowElements: HTMLElement[] = [];

  const emulator = new Emulator(cols, rows, (data) => send(data));

  const rowsElement = el("div", { class: "term-rows" });
  const probe = el("span", {
    class: "term-probe",
    text: "W".repeat(PROBE_CHARS),
    attrs: { "aria-hidden": "true" },
  });
  // The page's own text field takes the keys, the paste, and input-method composition, as any
  // terminal does. It is off screen and never holds what the operator typed.
  const input = el("textarea", {
    class: "term-input",
    attrs: {
      "aria-label": "Terminal input",
      autocapitalize: "off",
      autocomplete: "off",
      spellcheck: "false",
      rows: "1",
    },
  });
  const surface = el("div", { class: "term-surface" }, rowsElement, probe);
  const element = el("div", { class: "term-view" }, surface, input);

  /**
   * Hands text to the owner whole. A paste is one unit: the owner accepts all of it or refuses
   * all of it, so a bracketed paste is never cut before its end marker, and it splits what it
   * accepts for the interface itself.
   */
  function send(data: string): void {
    if (!disposed) {
      handlers.onData(data);
    }
  }

  function ensureRows(count: number): void {
    while (rowElements.length < count) {
      const row = el("div", { class: "term-row" });
      rowElements.push(row);
      rowsElement.append(row);
    }
    while (rowElements.length > count) {
      rowElements.pop()?.remove();
    }
    drawn.length = Math.min(drawn.length, count);
  }

  function paint(): void {
    paintTimer = null;
    if (!active || disposed) {
      return;
    }
    const screen = emulator.screen();
    ensureRows(screen.rows.length);
    screen.rows.forEach((row, index) => {
      const target = rowElements[index];
      if (target === undefined || drawn[index] === row.key) {
        return;
      }
      drawn[index] = row.key;
      replaceChildren(
        target,
        ...row.runs.map((run) =>
          run.cls === "" ? run.text : el("span", { class: run.cls, text: run.text }),
        ),
      );
    });
  }

  function schedule(): void {
    if (paintTimer === null && active && !disposed) {
      paintTimer = setTimeout(paint, RENDER_DELAY_MS);
    }
  }
  const stopListening = emulator.onChange(schedule);

  /** Cells that fit the surface, or `null` where nothing can be measured (hidden, or no layout). */
  function measure(): { cols: number; rows: number } | null {
    const cell = probe.getBoundingClientRect();
    const width = cell.width / PROBE_CHARS;
    const height = cell.height;
    const box = surface.getBoundingClientRect();
    if (!(width > 0) || !(height > 0) || !(box.width > 0) || !(box.height > 0)) {
      return null;
    }
    return {
      cols: clamp(Math.floor(box.width / width), MIN_COLS, MAX_COLS),
      rows: clamp(Math.floor(box.height / height), MIN_ROWS, MAX_ROWS),
    };
  }

  function refit(): void {
    if (disposed) {
      return;
    }
    const next = measure();
    if (next === null || (next.cols === cols && next.rows === rows)) {
      return;
    }
    cols = next.cols;
    rows = next.rows;
    emulator.resize(cols, rows);
    if (resizeTimer !== null) {
      clearTimeout(resizeTimer);
    }
    resizeTimer = setTimeout(() => {
      resizeTimer = null;
      if (!disposed) {
        handlers.onResize(cols, rows);
      }
    }, RESIZE_DELAY_MS);
  }

  /** The selected text, when the selection lies inside the rows. */
  function selectedText(): string {
    const selection = globalThis.getSelection?.();
    if (!selection || selection.isCollapsed) {
      return "";
    }
    const anchor = selection.anchorNode;
    return anchor !== null && rowsElement.contains(anchor) ? selection.toString() : "";
  }

  function copySelection(): boolean {
    const text = selectedText();
    if (text === "") {
      return false;
    }
    // A refused write changes nothing the operator typed, so a failure is not reported.
    copyText(text).catch(() => undefined);
    return true;
  }

  function paste(text: string): void {
    if (text === "") {
      return;
    }
    emulator.scrollToBottom();
    send(preparePaste(text, emulator.bracketedPaste));
  }

  input.addEventListener("keydown", (event) => {
    if (disposed || event.isComposing) {
      return;
    }
    const letter = event.key.toLowerCase();
    // Copy and paste, as terminals bind them: Control with Shift, so Control+C still interrupts.
    if (event.ctrlKey && event.shiftKey && !event.altKey && letter === "c") {
      event.preventDefault();
      copySelection();
      return;
    }
    if (event.ctrlKey && event.shiftKey && !event.altKey && letter === "v") {
      // The browser's own paste follows, and arrives as a paste event below.
      return;
    }
    // Control+C copies a selection, as Windows Terminal does, and otherwise interrupts.
    if (event.ctrlKey && !event.shiftKey && !event.altKey && letter === "c" && copySelection()) {
      event.preventDefault();
      return;
    }
    if (event.shiftKey && !event.ctrlKey && !event.altKey) {
      if (event.key === "PageUp" || event.key === "PageDown") {
        event.preventDefault();
        emulator.scrollBy((event.key === "PageUp" ? 1 : -1) * Math.max(rows - 1, 1));
        return;
      }
    }
    const data = encodeKey(event, { applicationCursor: emulator.applicationCursor });
    if (data === null) {
      return;
    }
    event.preventDefault();
    emulator.scrollToBottom();
    send(data);
  });
  input.addEventListener("paste", (event) => {
    event.preventDefault();
    paste(event.clipboardData?.getData("text/plain") ?? "");
  });
  // An input method's finished text, which `keydown` leaves to the field.
  input.addEventListener("compositionend", (event) => {
    input.value = "";
    if (event.data) {
      emulator.scrollToBottom();
      send(event.data);
    }
  });
  // Text that arrives without a key event, such as dictation or an on-screen keyboard, which also
  // sends Backspace and Enter as edits. A key `keydown` handled never reaches here, and a
  // composition is sent whole by `compositionend`, so neither is sent twice.
  input.addEventListener("input", (event) => {
    input.value = "";
    if (disposed || event.isComposing || event.inputType.startsWith("insertComposition")) {
      return;
    }
    const data =
      event.inputType === "deleteContentBackward"
        ? "\x7f"
        : event.inputType === "insertLineBreak" || event.inputType === "insertParagraph"
          ? "\r"
          : (event.data ?? "");
    if (data !== "") {
      emulator.scrollToBottom();
      send(data);
    }
  });
  rowsElement.addEventListener(
    "wheel",
    (event) => {
      if (event.deltaY === 0) {
        return;
      }
      event.preventDefault();
      emulator.scrollBy((event.deltaY < 0 ? 1 : -1) * WHEEL_LINES);
    },
    { passive: false },
  );
  // A click that selects nothing puts the keyboard back on the terminal.
  surface.addEventListener("click", () => {
    if (!globalThis.getSelection?.()?.toString()) {
      input.focus();
    }
  });

  const observer = typeof ResizeObserver === "function" ? new ResizeObserver(() => refit()) : null;
  observer?.observe(surface);

  return {
    element,
    write(bytes, parsed) {
      if (!disposed) {
        emulator.write(bytes, parsed);
      }
    },
    refit,
    setActive(next) {
      active = next;
      if (next) {
        refit();
        paint();
      }
    },
    focus() {
      input.focus();
    },
    size() {
      return { cols, rows };
    },
    dispose() {
      disposed = true;
      observer?.disconnect();
      stopListening();
      if (paintTimer !== null) {
        clearTimeout(paintTimer);
      }
      if (resizeTimer !== null) {
        clearTimeout(resizeTimer);
      }
      emulator.dispose();
    },
  };
}
