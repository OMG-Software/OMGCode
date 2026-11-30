import { afterEach, describe, expect, it } from "vitest";
import { Emulator, type Run } from "../src/main/terminal/emulator";
import { nearestPaletteIndex } from "../src/main/terminal/palette";

const ESC = "\x1b";
const BEL = "\x07";
const encoder = new TextEncoder();

const open: Emulator[] = [];
const responses: string[] = [];

function emulator(cols = 20, rows = 4): Emulator {
  const made = new Emulator(cols, rows, (data) => responses.push(data));
  open.push(made);
  return made;
}

/** Writes text and waits for the parser to finish it. */
function feed(target: Emulator, text: string): Promise<void> {
  return new Promise((resolve) => {
    const stop = target.onChange(() => {
      stop();
      resolve();
    });
    target.write(encoder.encode(text));
  });
}

function rowText(target: Emulator, row: number): string {
  return (target.screen().rows[row]?.runs ?? []).map((run) => run.text).join("");
}

function runsOf(target: Emulator, row: number): Run[] {
  return target.screen().rows[row]?.runs ?? [];
}

afterEach(() => {
  for (const made of open.splice(0)) {
    made.dispose();
  }
  responses.length = 0;
});

describe("terminal emulator", () => {
  it("shows plain text and puts the cursor after it", async () => {
    const screen = emulator();
    await feed(screen, "hello\r\nworld");
    expect(runsOf(screen, 0)).toEqual([{ text: "hello", cls: "" }]);
    // The cursor is a cell of its own, after the text.
    expect(runsOf(screen, 1)).toEqual([
      { text: "world", cls: "" },
      { text: " ", cls: "t-cursor" },
    ]);
  });

  it("gives a row the same key while it looks the same, and a new one when it changes", async () => {
    const screen = emulator();
    await feed(screen, "abc");
    const before = screen.screen().rows[0]?.key;
    expect(screen.screen().rows[0]?.key).toBe(before);
    await feed(screen, "d");
    expect(screen.screen().rows[0]?.key).not.toBe(before);
    // A row below the cursor did not change.
    expect(screen.screen().rows[3]?.key).toBe("");
  });

  it("names the classes of the 16 colors, bold, and the reset", async () => {
    const screen = emulator(40);
    await feed(screen, `${ESC}[31mred${ESC}[0m ${ESC}[1;32mbold${ESC}[0m${ESC}[44m b${ESC}[0m`);
    const runs = runsOf(screen, 0);
    expect(runs.slice(0, 5)).toEqual([
      { text: "red", cls: "tf-1" },
      { text: " ", cls: "" },
      { text: "bold", cls: "tf-2 t-bold" },
      { text: " b", cls: "tb-4" },
      { text: " ", cls: "t-cursor" },
    ]);
  });

  it("names palette colors, and matches a true color to the palette", async () => {
    const screen = emulator(40);
    await feed(
      screen,
      `${ESC}[38;5;208ma${ESC}[48;5;17mb${ESC}[38;2;10;20;30;48;2;255;255;255mc${ESC}[0m`,
    );
    const near = nearestPaletteIndex(0x0a141e);
    const white = nearestPaletteIndex(0xffffff);
    expect(runsOf(screen, 0).slice(0, 3)).toEqual([
      { text: "a", cls: "tf-208" },
      { text: "b", cls: "tf-208 tb-17" },
      { text: "c", cls: `tf-${near} tb-${white}` },
    ]);
  });

  it("swaps the colors for inverse, and swaps the defaults to their own classes", async () => {
    const screen = emulator(40);
    await feed(screen, `${ESC}[7mx${ESC}[0m${ESC}[31;44;7my${ESC}[0m`);
    expect(runsOf(screen, 0).slice(0, 2)).toEqual([
      { text: "x", cls: "tf-bg tb-fg" },
      { text: "y", cls: "tf-4 tb-1" },
    ]);
  });

  it("names the other attributes", async () => {
    const screen = emulator(40);
    await feed(screen, `${ESC}[2;3;4;9mq${ESC}[0m${ESC}[8mh${ESC}[0m`);
    const [styled, hidden] = runsOf(screen, 0);
    expect(styled?.cls.split(" ").sort()).toEqual(["t-dim", "t-italic", "t-strike", "t-underline"]);
    expect(hidden).toEqual({ text: "h", cls: "t-hidden" });
  });

  it("keeps a wide character to one text run without its empty second cell", async () => {
    const screen = emulator();
    await feed(screen, "a中文b");
    expect(rowText(screen, 0).startsWith("a中文b")).toBe(true);
  });

  it("follows the cursor's visibility", async () => {
    const screen = emulator();
    await feed(screen, "ab");
    const cursors = (): number =>
      screen.screen().rows.flatMap((row) => row.runs.filter((run) => run.cls.includes("t-cursor")))
        .length;
    expect(cursors()).toBe(1);
    await feed(screen, `${ESC}[?25l`);
    expect(cursors()).toBe(0);
    await feed(screen, `${ESC}[?25h`);
    expect(cursors()).toBe(1);
  });

  it("reports the modes the keyboard depends on", async () => {
    const screen = emulator();
    expect(screen.applicationCursor).toBe(false);
    expect(screen.bracketedPaste).toBe(false);
    await feed(screen, `${ESC}[?1h${ESC}[?2004h`);
    expect(screen.applicationCursor).toBe(true);
    expect(screen.bracketedPaste).toBe(true);
    await feed(screen, `${ESC}[?1l${ESC}[?2004l`);
    expect(screen.applicationCursor).toBe(false);
    expect(screen.bracketedPaste).toBe(false);
  });

  it("answers the queries a pseudoterminal puts to its host, as a terminal does", async () => {
    const screen = emulator();
    await feed(screen, `hi${ESC}[6n`);
    // The cursor is on row 1 after two characters, so column 3.
    expect(responses).toContain(`${ESC}[1;3R`);
    await feed(screen, `${ESC}[c`);
    expect(responses.some((data) => data.startsWith(`${ESC}[?`) && data.endsWith("c"))).toBe(true);
  });

  it("scrolls through the kept lines and snaps back", async () => {
    const screen = emulator(10, 3);
    expect(screen.scrollable).toBe(0);
    await feed(screen, Array.from({ length: 12 }, (_, index) => `line${index}`).join("\r\n"));
    expect(screen.scrollable).toBeGreaterThan(5);
    expect(rowText(screen, 2).startsWith("line11")).toBe(true);
    expect(screen.offset).toBe(0);

    screen.scrollBy(4);
    expect(screen.offset).toBe(4);
    expect(rowText(screen, 2).startsWith("line7")).toBe(true);
    // A scrolled view shows no cursor.
    expect(
      screen.screen().rows.some((row) => row.runs.some((run) => run.cls.includes("t-cursor"))),
    ).toBe(false);
    screen.scrollBy(1000);
    expect(screen.offset).toBe(screen.scrollable);
    screen.scrollBy(-5000);
    expect(screen.offset).toBe(0);
    screen.scrollBy(3);
    screen.scrollToBottom();
    expect(screen.offset).toBe(0);
    expect(rowText(screen, 2).startsWith("line11")).toBe(true);
  });

  it("resizes, and does nothing for the size it already has", async () => {
    const screen = emulator(10, 3);
    await feed(screen, "abc");
    let changes = 0;
    screen.onChange(() => {
      changes += 1;
    });
    screen.resize(10, 3);
    expect(changes).toBe(0);
    screen.resize(6, 5);
    expect(changes).toBe(1);
    expect(screen.screen().rows).toHaveLength(5);
    expect(rowText(screen, 0).startsWith("abc")).toBe(true);
  });

  it("treats hostile output as text and parses its escapes without effect", async () => {
    const title = document.title;
    const screen = emulator(60);
    await feed(
      screen,
      [
        `${ESC}]0;evil title${BEL}`,
        `${ESC}]52;c;ZXZpbA==${BEL}`,
        `${ESC}]8;;https://example.invalid/x${BEL}link${ESC}]8;;${BEL}`,
        `${ESC}[?1000h${ESC}[?1006h`,
        "<img src=x onerror=alert(1)>",
      ].join(""),
    );
    // The page, its title, and its markup are untouched; the text is shown as text.
    expect(document.title).toBe(title);
    expect(document.querySelector("img")).toBeNull();
    expect(rowText(screen, 0)).toContain("link<img src=x onerror=alert(1)>");
    expect(rowText(screen, 0)).not.toContain("evil");
    // Nothing in that output asks the host for an answer.
    expect(responses).toEqual([]);
  });

  it("cuts a write above its bound instead of holding it whole", async () => {
    const screen = emulator(80, 3);
    await feed(screen, "x".repeat(300 * 1024));
    expect(rowText(screen, 0).startsWith("xxxx")).toBe(true);
  });
});
