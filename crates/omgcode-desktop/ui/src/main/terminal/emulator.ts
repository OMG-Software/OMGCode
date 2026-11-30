import { Terminal } from "@xterm/headless/lib-headless/xterm-headless.mjs";
import { nearestPaletteIndex } from "./palette";

/** Lines kept above the screen. Older lines are dropped. */
export const SCROLLBACK_LINES = 1000;
/** Most bytes written to the emulator in one call, so a message cannot hold the thread. */
export const MAX_WRITE_BYTES = 256 * 1024;

/** A run of cells with the same look. `cls` names classes of `styles/terminal.css`; no style is inline. */
export interface Run {
  text: string;
  cls: string;
}

/** One screen row. `key` is equal for equal looks, so the view can skip rows that did not change. */
export interface ScreenRow {
  key: string;
  runs: Run[];
}

export interface Screen {
  rows: ScreenRow[];
}

/** A color of a cell: a palette index, or the stylesheet's default text or background color. */
type CellColor = number | null;

/**
 * A terminal screen without a display: the VT parser and the screen buffer of `@xterm/headless`
 * (no DOM, no network, no clipboard, no links), which also answers the queries a pseudoterminal
 * puts to its host. The view draws `screen()` as text nodes with classes.
 *
 * Output arrives as bytes and is untrusted. Its escape sequences are interpreted only by the
 * parser, which changes this screen and sends answers through `onResponse`. They never reach the
 * page, the clipboard, or another window: titles, hyperlinks, clipboard writes, and mouse modes
 * are parsed and ignored.
 */
export class Emulator {
  private readonly term: Terminal;
  private cursorVisible = true;
  private lines = 0;
  private listeners: Array<() => void> = [];

  constructor(
    private cols: number,
    private rows: number,
    onResponse: (data: string) => void,
  ) {
    // `allowProposedApi` only lets this class call the parser hook below. No addon is loaded and
    // the shell's output cannot call any API, so it widens nothing the output can reach.
    this.term = new Terminal({ cols, rows, scrollback: SCROLLBACK_LINES, allowProposedApi: true });
    this.term.onData(onResponse);
    // The terminal reports no cursor visibility, so follow `CSI ? 25 h` and `CSI ? 25 l` here and
    // leave the default handling in place by returning false.
    for (const [final, visible] of [
      ["h", true],
      ["l", false],
    ] as const) {
      this.term.parser.registerCsiHandler({ prefix: "?", final }, (params) => {
        if (params.some((param) => param === 25)) {
          this.cursorVisible = visible;
        }
        return false;
      });
    }
    this.term.onWriteParsed(() => this.changed());
  }

  /** Calls `listener` after output was parsed or the size changed. Returns a function that stops it. */
  onChange(listener: () => void): () => void {
    this.listeners.push(listener);
    return () => {
      this.listeners = this.listeners.filter((other) => other !== listener);
    };
  }

  private changed(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  /**
   * Writes output bytes. A write larger than `MAX_WRITE_BYTES` is cut, never queued whole.
   * `parsed` is called after the parser has taken the bytes in.
   */
  write(bytes: Uint8Array, parsed?: () => void): void {
    this.term.write(
      bytes.length > MAX_WRITE_BYTES ? bytes.subarray(0, MAX_WRITE_BYTES) : bytes,
      parsed,
    );
  }

  resize(cols: number, rows: number): void {
    if (cols === this.cols && rows === this.rows) {
      return;
    }
    this.cols = cols;
    this.rows = rows;
    this.term.resize(cols, rows);
    this.changed();
  }

  /** Whether the cursor keys send their application form (`ESC O A` instead of `ESC [ A`). */
  get applicationCursor(): boolean {
    return this.term.modes.applicationCursorKeysMode;
  }

  /** Whether a paste is wrapped in the bracketed paste markers. */
  get bracketedPaste(): boolean {
    return this.term.modes.bracketedPasteMode;
  }

  /** Lines above the screen that a scroll can show. Zero on the alternate screen. */
  get scrollable(): number {
    return this.term.buffer.active.baseY;
  }

  /** Lines the view is scrolled up from the live screen. */
  get offset(): number {
    return this.lines;
  }

  /** Scrolls the view by `delta` lines, up when positive, within the kept lines. */
  scrollBy(delta: number): void {
    const next = Math.min(Math.max(this.lines + Math.trunc(delta), 0), this.scrollable);
    if (next !== this.lines) {
      this.lines = next;
      this.changed();
    }
  }

  scrollToBottom(): void {
    if (this.lines !== 0) {
      this.lines = 0;
      this.changed();
    }
  }

  /** The visible rows, from the live screen or from the scrolled position. */
  screen(): Screen {
    const buffer = this.term.buffer.active;
    // Never above the first line, and never more lines than there are.
    this.lines = Math.min(this.lines, buffer.baseY);
    const first = buffer.baseY - this.lines;
    const cursor =
      this.lines === 0 && this.cursorVisible ? { row: buffer.cursorY, col: buffer.cursorX } : null;
    const cell = buffer.getNullCell();
    const rows: ScreenRow[] = [];
    for (let y = 0; y < this.rows; y += 1) {
      const line = buffer.getLine(first + y);
      const runs: Run[] = [];
      if (line !== undefined) {
        for (let x = 0; x < this.cols; x += 1) {
          const read = line.getCell(x, cell);
          if (read === undefined || read.getWidth() === 0) {
            // The second half of a wide character: the first half already takes its place.
            continue;
          }
          const atCursor = cursor !== null && cursor.row === y && cursor.col === x;
          const cls = `${classesOf(read)}${atCursor ? " t-cursor" : ""}`.trim();
          const text = read.getChars() || " ";
          const last = runs[runs.length - 1];
          if (last !== undefined && last.cls === cls) {
            last.text += text;
          } else {
            runs.push({ text, cls });
          }
        }
      }
      // Plain blanks after the last visible cell say nothing, and cost a text node.
      const end = runs[runs.length - 1];
      if (end !== undefined && end.cls === "") {
        end.text = end.text.trimEnd();
        if (end.text === "") {
          runs.pop();
        }
      }
      rows.push({ key: runs.map((run) => `${run.cls}\u0001${run.text}`).join("\u0002"), runs });
    }
    return { rows };
  }

  dispose(): void {
    this.listeners = [];
    this.term.dispose();
  }
}

/** The classes for one cell's look. Colors are palette classes; true color is matched to the palette. */
function classesOf(cell: ReturnType<Terminal["buffer"]["active"]["getNullCell"]>): string {
  const fg: CellColor = cell.isFgDefault()
    ? null
    : cell.isFgRGB()
      ? nearestPaletteIndex(cell.getFgColor())
      : cell.getFgColor();
  const bg: CellColor = cell.isBgDefault()
    ? null
    : cell.isBgRGB()
      ? nearestPaletteIndex(cell.getBgColor())
      : cell.getBgColor();
  const classes: string[] = [];
  if (cell.isInverse()) {
    // Swapped: the background shows as text, and the default colors swap to their classes.
    classes.push(bg === null ? "tf-bg" : `tf-${bg}`, fg === null ? "tb-fg" : `tb-${fg}`);
  } else {
    if (fg !== null) {
      classes.push(`tf-${fg}`);
    }
    if (bg !== null) {
      classes.push(`tb-${bg}`);
    }
  }
  if (cell.isBold()) {
    classes.push("t-bold");
  }
  if (cell.isDim()) {
    classes.push("t-dim");
  }
  if (cell.isItalic()) {
    classes.push("t-italic");
  }
  if (cell.isUnderline()) {
    classes.push("t-underline");
  }
  if (cell.isStrikethrough()) {
    classes.push("t-strike");
  }
  if (cell.isInvisible()) {
    classes.push("t-hidden");
  }
  return classes.join(" ");
}
