/** The parts of a keyboard event the mapping reads, so a test can pass a plain object. */
export interface KeyLike {
  key: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
  isComposing?: boolean;
  getModifierState?(name: string): boolean;
}

export interface KeyModes {
  /** Whether the program asked for the application form of the cursor keys (DECCKM). */
  applicationCursor: boolean;
}

const ESC = "\x1b";

/** Keys that end in a letter: `CSI letter`, or `CSI 1 ; modifier letter` with a modifier. */
const LETTER_KEYS: Readonly<Record<string, string>> = {
  ArrowUp: "A",
  ArrowDown: "B",
  ArrowRight: "C",
  ArrowLeft: "D",
  Home: "H",
  End: "F",
};

/** Function keys F1 to F4, sent as `SS3 letter`. */
const SS3_KEYS: Readonly<Record<string, string>> = { F1: "P", F2: "Q", F3: "R", F4: "S" };

/** Keys that end in a tilde: `CSI number ~`, or `CSI number ; modifier ~`. */
const TILDE_KEYS: Readonly<Record<string, number>> = {
  Insert: 2,
  Delete: 3,
  PageUp: 5,
  PageDown: 6,
  F5: 15,
  F6: 17,
  F7: 18,
  F8: 19,
  F9: 20,
  F10: 21,
  F11: 23,
  F12: 24,
};

/** The xterm modifier parameter: 1 plus shift 1, alt 2, control 4. */
function modifierParameter(shift: boolean, alt: boolean, ctrl: boolean): number {
  return 1 + (shift ? 1 : 0) + (alt ? 2 : 0) + (ctrl ? 4 : 0);
}

/** The control character for `ctrl` and `key`, for the keys that have one. */
function controlCharacter(key: string): string | null {
  if (key.length !== 1) {
    return null;
  }
  const code = key.toUpperCase().charCodeAt(0);
  if (code >= 0x41 && code <= 0x5a) {
    return String.fromCharCode(code - 0x40);
  }
  switch (key) {
    case " ":
    case "@":
      return "\x00";
    case "[":
      return ESC;
    case "\\":
      return "\x1c";
    case "]":
      return "\x1d";
    case "^":
    case "6":
      return "\x1e";
    case "_":
    case "-":
      return "\x1f";
    default:
      return null;
  }
}

/**
 * The bytes a keypress sends to the shell, or `null` when the key sends nothing (a modifier alone,
 * a dead key, a composition in progress, or a shortcut of the operating system). The forms are
 * xterm's: the cursor keys are `CSI` or, in application mode, `SS3`; modified keys carry xterm's
 * modifier parameter; Control with a letter is its control character; Alt prefixes `ESC`.
 *
 * AltGr, which Windows reports as Control and Alt together, is a plain character here, so layouts
 * that type `@`, `{`, or `€` with it keep working.
 */
export function encodeKey(event: KeyLike, modes: KeyModes): string | null {
  if (event.isComposing === true || event.metaKey) {
    return null;
  }
  const altGraph = event.getModifierState?.("AltGraph") === true;
  const ctrl = event.ctrlKey && !altGraph;
  const alt = event.altKey && !altGraph;
  const { key, shiftKey: shift } = event;
  const mod = modifierParameter(shift, alt, ctrl);
  const plain = mod === 1;

  const letter = LETTER_KEYS[key];
  if (letter !== undefined) {
    if (plain) {
      return `${ESC}${modes.applicationCursor ? "O" : "["}${letter}`;
    }
    return `${ESC}[1;${mod}${letter}`;
  }
  const ss3 = SS3_KEYS[key];
  if (ss3 !== undefined) {
    return plain ? `${ESC}O${ss3}` : `${ESC}[1;${mod}${ss3}`;
  }
  const tilde = TILDE_KEYS[key];
  if (tilde !== undefined) {
    return plain ? `${ESC}[${tilde}~` : `${ESC}[${tilde};${mod}~`;
  }

  switch (key) {
    case "Enter":
      return alt ? `${ESC}\r` : "\r";
    case "Backspace":
      if (ctrl) {
        return "\b";
      }
      return alt ? `${ESC}\x7f` : "\x7f";
    case "Tab":
      return shift ? `${ESC}[Z` : alt ? `${ESC}\t` : "\t";
    case "Escape":
      return ESC;
    default:
      break;
  }

  // What remains is a character key. `key` is the character itself, or a name such as "Shift".
  if ([...key].length !== 1) {
    return null;
  }
  if (ctrl) {
    const control = controlCharacter(key);
    if (control === null) {
      return null;
    }
    return alt ? `${ESC}${control}` : control;
  }
  return alt ? `${ESC}${key}` : key;
}

/** What opens a bracketed paste, and what closes it, which the shell waits for. */
export const PASTE_START = `${ESC}[200~`;
export const PASTE_END = `${ESC}[201~`;

/** Most characters a paste sends in one `terminal_input` call, in UTF-16 units, below 64 KiB of UTF-8. */
export const PASTE_CHUNK = 16 * 1024;

/**
 * Prepares pasted text. Line breaks become carriage returns, as typing Enter sends. Every other
 * control character is dropped, including ESC, so a paste cannot carry a terminal command, and
 * above all cannot end a bracketed paste early with `ESC [ 201 ~` and then type into the shell.
 * Tab stays. With bracketed paste the text is wrapped in its markers so the shell can tell a paste
 * from typing.
 */
export function preparePaste(text: string, bracketed: boolean): string {
  const clean = text
    .replace(/\r\n?|\n/g, "\r")
    // biome-ignore lint/suspicious/noControlCharactersInRegex: removing C0 and C1 controls is the purpose.
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g, "");
  return bracketed ? `${PASTE_START}${clean}${PASTE_END}` : clean;
}

/**
 * Where a piece of `text` that starts at `start` and holds at most `size` UTF-16 units ends: after
 * the last unit that fits, but never between the two halves of a surrogate pair, which cannot be
 * sent as text. With a size of one there is no room to step back, so both halves are taken.
 */
export function splitPoint(text: string, start: number, size: number): number {
  const end = Math.min(start + size, text.length);
  const last = text.charCodeAt(end - 1);
  if (end < text.length && last >= 0xd800 && last <= 0xdbff) {
    return end - 1 > start ? end - 1 : Math.min(start + 2, text.length);
  }
  return end;
}

/**
 * Moves `cut` back to the start of a bracketed-paste marker it would split, so the shell is never
 * given half of one: a piece that is refused after that would leave it holding the start of an
 * escape sequence. Anything can follow a marker in queued input, because typing waits behind a
 * paste, so every marker in the text counts and not only one that ends it. A cut at either end of
 * a marker is already whole, and one in a marker at the very start has nowhere earlier to go.
 */
export function keepMarkerWhole(text: string, cut: number): number {
  for (const marker of [PASTE_START, PASTE_END]) {
    // The earliest place a marker that reaches past `cut` can start.
    const at = text.indexOf(marker, Math.max(0, cut - marker.length + 1));
    if (at > 0 && at < cut) {
      return at;
    }
  }
  return cut;
}

/**
 * Splits `text` into pieces of at most `size` UTF-16 units, never between the two halves of a
 * surrogate pair. Pieces joined give `text` again.
 */
export function chunks(text: string, size: number): string[] {
  const pieces: string[] = [];
  let start = 0;
  while (start < text.length) {
    const end = splitPoint(text, start, size);
    pieces.push(text.slice(start, end));
    start = end;
  }
  return pieces;
}
