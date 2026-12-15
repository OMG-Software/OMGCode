import { describe, expect, it } from "vitest";
import type { DiffRunView } from "../src/ipc/types";
import { changeCounts, diffRows, extraRows, splitLines, splitRows } from "../src/main/diff_rows";

function compared(old_text: string, new_text: string, runs: DiffRunView[]) {
  return diffRows({ old_text, new_text, runs });
}

describe("splitting lines as Rust counts them (ADR-0159)", () => {
  it("ends a line after each newline and keeps a last line without one", () => {
    expect(splitLines("")).toEqual([]);
    expect(splitLines("a")).toEqual(["a"]);
    expect(splitLines("a\n")).toEqual(["a"]);
    expect(splitLines("a\n\n")).toEqual(["a", ""]);
    expect(splitLines("a\nb")).toEqual(["a", "b"]);
    expect(splitLines("\n")).toEqual([""]);
  });

  it("drops one carriage return before each newline for display", () => {
    expect(splitLines("a\r\nb\r\n")).toEqual(["a", "b"]);
    expect(splitLines("a\r\r\n")).toEqual(["a\r"]);
  });
});

describe("stacked rows", () => {
  it("numbers each side and keeps the runs' order", () => {
    const rows = compared("a\nb\nc\n", "a\nB\nc\nd\n", [
      { kind: "same", lines: 1 },
      { kind: "removed", lines: 1 },
      { kind: "added", lines: 1 },
      { kind: "same", lines: 1 },
      { kind: "added", lines: 1 },
    ]);
    expect(rows).toEqual([
      { kind: "same", oldNumber: 1, newNumber: 1, text: "a" },
      { kind: "removed", oldNumber: 2, newNumber: null, text: "b" },
      { kind: "added", oldNumber: null, newNumber: 2, text: "B" },
      { kind: "same", oldNumber: 3, newNumber: 3, text: "c" },
      { kind: "added", oldNumber: null, newNumber: 4, text: "d" },
    ]);
    expect(changeCounts(rows ?? [])).toEqual({ added: 2, removed: 1 });
  });

  it("shows a new file as all added and two empty texts as no rows", () => {
    expect(compared("", "x\ny", [{ kind: "added", lines: 2 }])).toEqual([
      { kind: "added", oldNumber: null, newNumber: 1, text: "x" },
      { kind: "added", oldNumber: null, newNumber: 2, text: "y" },
    ]);
    expect(compared("", "", [])).toEqual([]);
  });

  it("refuses runs that do not add up to both texts' lines", () => {
    // Too few lines on one side.
    expect(compared("a\n", "a\n", [])).toBeNull();
    expect(compared("a\n", "a\nb\n", [{ kind: "same", lines: 1 }])).toBeNull();
    // Too many.
    expect(compared("a\n", "a\n", [{ kind: "same", lines: 2 }])).toBeNull();
    expect(compared("a\n", "", [{ kind: "removed", lines: 2 }])).toBeNull();
    expect(compared("", "a\n", [{ kind: "added", lines: 2 }])).toBeNull();
    // A same run needs a line on both sides.
    expect(compared("", "a\n", [{ kind: "same", lines: 1 }])).toBeNull();
    // Counts that are not whole and positive.
    for (const lines of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY]) {
      expect(compared("a\n", "a\n", [{ kind: "same", lines }])).toBeNull();
    }
  });
});

describe("side-by-side rows", () => {
  it("pairs removed with added lines in order and leaves the longer side's extra lines alone", () => {
    const rows =
      compared("k\nr1\nr2\nr3\nk2\n", "k\na1\nk2\na2\n", [
        { kind: "same", lines: 1 },
        { kind: "removed", lines: 3 },
        { kind: "added", lines: 1 },
        { kind: "same", lines: 1 },
        { kind: "added", lines: 1 },
      ]) ?? [];
    expect(splitRows(rows)).toEqual([
      {
        left: { kind: "same", number: 1, text: "k" },
        right: { kind: "same", number: 1, text: "k" },
      },
      {
        left: { kind: "removed", number: 2, text: "r1" },
        right: { kind: "added", number: 2, text: "a1" },
      },
      { left: { kind: "removed", number: 3, text: "r2" }, right: null },
      { left: { kind: "removed", number: 4, text: "r3" }, right: null },
      {
        left: { kind: "same", number: 5, text: "k2" },
        right: { kind: "same", number: 3, text: "k2" },
      },
      { left: null, right: { kind: "added", number: 4, text: "a2" } },
    ]);
  });
});

describe("wrap marks", () => {
  it("counts the visual rows a line takes beyond its first", () => {
    expect(extraRows([18, 36, 54, 17.6, 36.4, 0], 18)).toEqual([0, 1, 2, 0, 1, 0]);
  });

  it("marks nothing when no row height can be measured", () => {
    expect(extraRows([36, 54], 0)).toEqual([0, 0]);
    expect(extraRows([36], Number.NaN)).toEqual([0]);
  });
});
