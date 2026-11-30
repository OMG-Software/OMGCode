import { describe, expect, it } from "vitest";
import {
  chunks,
  encodeKey,
  type KeyLike,
  keepMarkerWhole,
  PASTE_CHUNK,
  PASTE_END,
  PASTE_START,
  preparePaste,
  splitPoint,
} from "../src/main/terminal/keys";

const ESC = "\x1b";

function key(name: string, extra: Partial<KeyLike> = {}): KeyLike {
  return { key: name, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...extra };
}

const normal = { applicationCursor: false };
const application = { applicationCursor: true };

describe("terminal keys", () => {
  it("sends printable characters as they are", () => {
    for (const character of ["a", "Z", "7", " ", "~", "é", "€", "中", "😀"]) {
      expect(encodeKey(key(character), normal), character).toBe(character);
    }
    // Shift only changes which character the key is, which `key` already says.
    expect(encodeKey(key("A", { shiftKey: true }), normal)).toBe("A");
  });

  it("sends the editing keys of a terminal", () => {
    expect(encodeKey(key("Enter"), normal)).toBe("\r");
    expect(encodeKey(key("Backspace"), normal)).toBe("\x7f");
    expect(encodeKey(key("Tab"), normal)).toBe("\t");
    expect(encodeKey(key("Tab", { shiftKey: true }), normal)).toBe(`${ESC}[Z`);
    expect(encodeKey(key("Escape"), normal)).toBe(ESC);
    expect(encodeKey(key("Delete"), normal)).toBe(`${ESC}[3~`);
    expect(encodeKey(key("Insert"), normal)).toBe(`${ESC}[2~`);
    expect(encodeKey(key("PageUp"), normal)).toBe(`${ESC}[5~`);
    expect(encodeKey(key("PageDown"), normal)).toBe(`${ESC}[6~`);
  });

  it("sends the cursor keys in the form the program asked for", () => {
    const keys: Array<[string, string]> = [
      ["ArrowUp", "A"],
      ["ArrowDown", "B"],
      ["ArrowRight", "C"],
      ["ArrowLeft", "D"],
      ["Home", "H"],
      ["End", "F"],
    ];
    for (const [name, letter] of keys) {
      expect(encodeKey(key(name), normal), name).toBe(`${ESC}[${letter}`);
      expect(encodeKey(key(name), application), name).toBe(`${ESC}O${letter}`);
      // A modifier always takes the numeric form, as in xterm.
      expect(encodeKey(key(name, { ctrlKey: true }), application), name).toBe(
        `${ESC}[1;5${letter}`,
      );
    }
    expect(encodeKey(key("ArrowLeft", { shiftKey: true, altKey: true }), normal)).toBe(
      `${ESC}[1;4D`,
    );
  });

  it("sends the function keys", () => {
    expect(encodeKey(key("F1"), normal)).toBe(`${ESC}OP`);
    expect(encodeKey(key("F4"), normal)).toBe(`${ESC}OS`);
    expect(encodeKey(key("F5"), normal)).toBe(`${ESC}[15~`);
    expect(encodeKey(key("F12"), normal)).toBe(`${ESC}[24~`);
    expect(encodeKey(key("F2", { shiftKey: true }), normal)).toBe(`${ESC}[1;2Q`);
    expect(encodeKey(key("F6", { ctrlKey: true }), normal)).toBe(`${ESC}[17;5~`);
    expect(encodeKey(key("Delete", { ctrlKey: true, shiftKey: true }), normal)).toBe(`${ESC}[3;6~`);
  });

  it("turns Control with a letter into its control character", () => {
    expect(encodeKey(key("c", { ctrlKey: true }), normal)).toBe("\x03");
    expect(encodeKey(key("C", { ctrlKey: true, shiftKey: true }), normal)).toBe("\x03");
    expect(encodeKey(key("a", { ctrlKey: true }), normal)).toBe("\x01");
    expect(encodeKey(key("z", { ctrlKey: true }), normal)).toBe("\x1a");
    expect(encodeKey(key("[", { ctrlKey: true }), normal)).toBe(ESC);
    expect(encodeKey(key("\\", { ctrlKey: true }), normal)).toBe("\x1c");
    expect(encodeKey(key(" ", { ctrlKey: true }), normal)).toBe("\x00");
    expect(encodeKey(key("Backspace", { ctrlKey: true }), normal)).toBe("\b");
    // A key with no control character sends nothing.
    expect(encodeKey(key("é", { ctrlKey: true }), normal)).toBeNull();
    expect(encodeKey(key("1", { ctrlKey: true }), normal)).toBeNull();
  });

  it("prefixes Escape for Alt", () => {
    expect(encodeKey(key("b", { altKey: true }), normal)).toBe(`${ESC}b`);
    expect(encodeKey(key("Enter", { altKey: true }), normal)).toBe(`${ESC}\r`);
    expect(encodeKey(key("Backspace", { altKey: true }), normal)).toBe(`${ESC}\x7f`);
    expect(encodeKey(key("d", { altKey: true, ctrlKey: true }), normal)).toBe(`${ESC}\x04`);
  });

  it("treats AltGr as a plain character, as Windows reports it as Control and Alt", () => {
    const altGraph = (name: string) =>
      key(name, {
        ctrlKey: true,
        altKey: true,
        getModifierState: (state: string) => state === "AltGraph",
      });
    expect(encodeKey(altGraph("@"), normal)).toBe("@");
    expect(encodeKey(altGraph("€"), normal)).toBe("€");
    expect(encodeKey(altGraph("{"), normal)).toBe("{");
  });

  it("sends nothing for modifiers alone, dead keys, compositions, and system shortcuts", () => {
    for (const name of ["Shift", "Control", "Alt", "Meta", "CapsLock", "Dead", "Unidentified"]) {
      expect(encodeKey(key(name), normal), name).toBeNull();
    }
    expect(encodeKey(key("a", { isComposing: true }), normal)).toBeNull();
    expect(encodeKey(key("c", { metaKey: true }), normal)).toBeNull();
    expect(encodeKey(key("ArrowUp", { metaKey: true }), normal)).toBeNull();
  });
});

describe("terminal paste", () => {
  it("turns every line break into a carriage return, as Enter sends", () => {
    expect(preparePaste("a\r\nb\nc\rd", false)).toBe("a\rb\rc\rd");
  });

  it("keeps tabs and drops every other control character, including Escape", () => {
    expect(preparePaste("a\tb\x00c\x07d\x08e\x7ff\x85g\x9bh", false)).toBe("a\tbcdefgh");
    expect(preparePaste(`x${ESC}[31my`, false)).toBe("x[31my");
  });

  it("cannot end a bracketed paste early", () => {
    const hostile = `ls${ESC}[201~; rm -rf /`;
    const sent = preparePaste(hostile, true);
    expect(sent.startsWith(`${ESC}[200~`)).toBe(true);
    expect(sent.endsWith(`${ESC}[201~`)).toBe(true);
    // The only end marker is the last thing in the text.
    expect(sent.split(`${ESC}[201~`)).toHaveLength(2);
    expect(sent.slice(`${ESC}[200~`.length, -`${ESC}[201~`.length)).toBe("ls[201~; rm -rf /");
  });

  it("wraps only when the program asked for bracketed paste", () => {
    expect(preparePaste("echo hi", true)).toBe(`${ESC}[200~echo hi${ESC}[201~`);
    expect(preparePaste("echo hi", false)).toBe("echo hi");
  });
});

describe("terminal split point", () => {
  it("ends a piece where it fits, and never inside a surrogate pair", () => {
    expect(splitPoint("abcdef", 0, 4)).toBe(4);
    expect(splitPoint("ab", 0, 10)).toBe(2);
    // Units: a, b, high, low, c. Three would end after the high half, so it stops at two.
    expect(splitPoint("ab\u{1f600}c", 0, 3)).toBe(2);
    // Starting after the first piece.
    expect(splitPoint("abcdef", 4, 4)).toBe(6);
    // No room to step back: both halves are taken.
    expect(splitPoint("\u{1f600}", 0, 1)).toBe(2);
  });
});

describe("terminal marker cut", () => {
  it("moves a cut that falls inside a paste marker back to the marker's start", () => {
    const text = `abc${PASTE_END}d`;
    // The marker is units 3 to 8; any cut from 4 to 8 would give the shell part of it.
    for (let cut = 4; cut <= 8; cut += 1) {
      expect(keepMarkerWhole(text, cut)).toBe(3);
    }
    const opened = `ab${PASTE_START}cd`;
    for (let cut = 3; cut <= 7; cut += 1) {
      expect(keepMarkerWhole(opened, cut)).toBe(2);
    }
  });

  it("leaves a cut at either end of a marker, or away from one, where it is", () => {
    const text = `abc${PASTE_END}d`;
    expect(keepMarkerWhole(text, 3)).toBe(3);
    expect(keepMarkerWhole(text, 9)).toBe(9);
    expect(keepMarkerWhole(text, 2)).toBe(2);
    expect(keepMarkerWhole("plain text", 5)).toBe(5);
    // A marker at the very start has nowhere earlier to go.
    expect(keepMarkerWhole(`${PASTE_START}x`, 3)).toBe(3);
  });

  it("finds a marker that is not the last thing queued", () => {
    // Typing queued behind a paste follows the end marker.
    const text = `${PASTE_START}${"x".repeat(10)}${PASTE_END}dd`;
    const endAt = PASTE_START.length + 10;
    expect(keepMarkerWhole(text, endAt + 3)).toBe(endAt);
  });
});

describe("terminal chunks", () => {
  it("splits text so that the pieces joined give the text again", () => {
    const text = "abcdefghij";
    const pieces = chunks(text, 4);
    expect(pieces).toEqual(["abcd", "efgh", "ij"]);
    expect(pieces.join("")).toBe(text);
    expect(chunks("", 4)).toEqual([]);
  });

  it("never splits a surrogate pair, even with room for one unit", () => {
    const text = "a😀b😀😀c";
    for (const size of [1, 2, 3, 4, 5]) {
      const pieces = chunks(text, size);
      expect(pieces.join(""), `size ${size}`).toBe(text);
      for (const piece of pieces) {
        const first = piece.charCodeAt(0);
        const last = piece.charCodeAt(piece.length - 1);
        // A piece ends with no high surrogate and starts with no low one.
        expect(last >= 0xd800 && last <= 0xdbff, `size ${size} ends`).toBe(false);
        expect(first >= 0xdc00 && first <= 0xdfff, `size ${size} starts`).toBe(false);
      }
    }
  });

  it("keeps one call below the 64 KiB the Rust side accepts", () => {
    expect(PASTE_CHUNK * 3).toBeLessThanOrEqual(64 * 1024);
  });
});
