import type { DiffRunView, FileDiffView } from "../ipc/types";

/**
 * Turns Rust's comparison of a file with its `HEAD` version (ADR-0160) into rows to draw. Rust
 * sends both texts and the runs that align them; this module only splits and pairs lines, so
 * nothing here decides what changed.
 */

export type LineKind = DiffRunView["kind"];

/** One line of the stacked view. */
export interface DiffRow {
  kind: LineKind;
  /** The line's number in the `HEAD` version, or `null` for an added line. */
  oldNumber: number | null;
  /** The line's number in the working file, or `null` for a removed line. */
  newNumber: number | null;
  text: string;
}

/** One side of a side-by-side row. */
export interface SideCell {
  kind: LineKind;
  number: number;
  text: string;
}

/** One row of the side-by-side view; a side is `null` where the other side has extra lines. */
export interface SplitRow {
  left: SideCell | null;
  right: SideCell | null;
}

/**
 * Splits text into lines as Rust counts them: a line ends after each `\n`, and a last line
 * without one is still a line, so text ending in `\n` has no empty last line. One trailing `\r`
 * is dropped from each line for display.
 */
export function splitLines(text: string): string[] {
  if (text === "") {
    return [];
  }
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") {
    lines.pop();
  }
  return lines.map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
}

/**
 * The stacked rows of a comparison, or `null` when the runs do not add up to both texts' lines,
 * which would mean the answer is not one Rust produced.
 */
export function diffRows(
  view: Pick<FileDiffView, "old_text" | "new_text" | "runs">,
): DiffRow[] | null {
  const before = splitLines(view.old_text);
  const after = splitLines(view.new_text);
  const rows: DiffRow[] = [];
  let oldIndex = 0;
  let newIndex = 0;
  for (const run of view.runs) {
    if (!Number.isSafeInteger(run.lines) || run.lines < 1) {
      return null;
    }
    for (let step = 0; step < run.lines; step += 1) {
      if (run.kind === "added") {
        const text = after[newIndex];
        if (text === undefined) {
          return null;
        }
        newIndex += 1;
        rows.push({ kind: "added", oldNumber: null, newNumber: newIndex, text });
      } else if (run.kind === "removed") {
        const text = before[oldIndex];
        if (text === undefined) {
          return null;
        }
        oldIndex += 1;
        rows.push({ kind: "removed", oldNumber: oldIndex, newNumber: null, text });
      } else {
        const text = after[newIndex];
        if (text === undefined || before[oldIndex] === undefined) {
          return null;
        }
        oldIndex += 1;
        newIndex += 1;
        rows.push({ kind: "same", oldNumber: oldIndex, newNumber: newIndex, text });
      }
    }
  }
  return oldIndex === before.length && newIndex === after.length ? rows : null;
}

/**
 * Pairs stacked rows side by side: an unchanged line sits on both sides, and in each block of
 * changes the removed lines are paired in order with the added ones, the longer side's extra
 * lines facing an empty cell.
 */
export function splitRows(rows: readonly DiffRow[]): SplitRow[] {
  const result: SplitRow[] = [];
  let removed: SideCell[] = [];
  let added: SideCell[] = [];
  const flush = (): void => {
    const count = Math.max(removed.length, added.length);
    for (let index = 0; index < count; index += 1) {
      result.push({ left: removed[index] ?? null, right: added[index] ?? null });
    }
    removed = [];
    added = [];
  };
  for (const row of rows) {
    if (row.kind === "removed" && row.oldNumber !== null) {
      removed.push({ kind: "removed", number: row.oldNumber, text: row.text });
    } else if (row.kind === "added" && row.newNumber !== null) {
      added.push({ kind: "added", number: row.newNumber, text: row.text });
    } else if (row.oldNumber !== null && row.newNumber !== null) {
      flush();
      result.push({
        left: { kind: "same", number: row.oldNumber, text: row.text },
        right: { kind: "same", number: row.newNumber, text: row.text },
      });
    }
  }
  flush();
  return result;
}

/** How many lines were added and removed. */
export function changeCounts(rows: readonly DiffRow[]): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const row of rows) {
    if (row.kind === "added") {
      added += 1;
    } else if (row.kind === "removed") {
      removed += 1;
    }
  }
  return { added, removed };
}

/**
 * How many visual rows each wrapped line takes beyond its first, from each line's measured
 * height and the height of one row. Rounding absorbs sub-pixel layout; a height under one row,
 * as in a document with no layout, counts as one row.
 */
export function extraRows(heights: readonly number[], rowHeight: number): number[] {
  if (!(rowHeight > 0)) {
    return heights.map(() => 0);
  }
  return heights.map((height) => Math.max(0, Math.round(height / rowHeight) - 1));
}
