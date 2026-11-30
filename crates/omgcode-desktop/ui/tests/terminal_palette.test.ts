import { describe, expect, it } from "vitest";
import { nearestPaletteIndex, paletteColor } from "../src/main/terminal/palette";
import css from "../src/styles/terminal_palette.css?raw";

/** Every `.tf-N` or `.tb-N` rule in the stylesheet, as index to value. */
function rules(prefix: "tf" | "tb", property: string): Map<number, string[]> {
  const found = new Map<number, string[]>();
  const pattern = new RegExp(`\\.${prefix}-(\\d+) \\{\\s*${property}: ([^;]+);`, "g");
  for (const match of css.matchAll(pattern)) {
    const index = Number(match[1]);
    found.set(index, [...(found.get(index) ?? []), match[2] as string]);
  }
  return found;
}

function hex(color: number): string {
  return `#${color.toString(16).padStart(6, "0")}`;
}

describe("terminal palette", () => {
  it("holds one text and one background class for each of the 256 colors", () => {
    const text = rules("tf", "color");
    const background = rules("tb", "background-color");
    for (let index = 0; index < 256; index += 1) {
      expect(text.get(index), `tf-${index}`).toHaveLength(1);
      expect(background.get(index), `tb-${index}`).toHaveLength(1);
      expect(text.get(index)).toEqual(background.get(index));
    }
    expect(text.size).toBe(256);
    expect(background.size).toBe(256);
  });

  it("leaves the 16 theme colors to variables and writes every other color out", () => {
    const text = rules("tf", "color");
    for (let index = 0; index < 16; index += 1) {
      expect(text.get(index)).toEqual([`var(--term-${index})`]);
    }
    for (let index = 16; index < 256; index += 1) {
      const color = paletteColor(index);
      expect(color, `index ${index}`).not.toBeNull();
      expect(text.get(index), `tf-${index}`).toEqual([hex(color ?? 0)]);
    }
  });

  it("has the color cube and the grays of xterm", () => {
    expect(hex(paletteColor(16) ?? -1)).toBe("#000000");
    expect(hex(paletteColor(21) ?? -1)).toBe("#0000ff");
    expect(hex(paletteColor(196) ?? -1)).toBe("#ff0000");
    expect(hex(paletteColor(208) ?? -1)).toBe("#ff8700");
    expect(hex(paletteColor(231) ?? -1)).toBe("#ffffff");
    expect(hex(paletteColor(232) ?? -1)).toBe("#080808");
    expect(hex(paletteColor(255) ?? -1)).toBe("#eeeeee");
  });

  it("has no color for a theme index or a value that is not an index", () => {
    for (const index of [-1, 0, 15, 256, 1.5, Number.NaN]) {
      expect(paletteColor(index), String(index)).toBeNull();
    }
  });

  it("matches each palette color to itself", () => {
    for (let index = 16; index < 256; index += 1) {
      const color = paletteColor(index) ?? 0;
      // Some grays equal a cube color, so compare colors, not indices.
      expect(paletteColor(nearestPaletteIndex(color))).toBe(color);
    }
  });

  it("matches a true color to the nearest palette color", () => {
    expect(nearestPaletteIndex(0x000000)).toBe(16);
    expect(nearestPaletteIndex(0xffffff)).toBe(231);
    // Near orange `#ff8700`, index 208.
    expect(nearestPaletteIndex(0xff8a05)).toBe(208);
    const odd = 0x0a141e;
    let best = Number.POSITIVE_INFINITY;
    for (let index = 16; index < 256; index += 1) {
      const color = paletteColor(index) ?? 0;
      const distance =
        ((odd >> 16) - (color >> 16)) ** 2 +
        (((odd >> 8) & 255) - ((color >> 8) & 255)) ** 2 +
        ((odd & 255) - (color & 255)) ** 2;
      best = Math.min(best, distance);
    }
    const chosen = paletteColor(nearestPaletteIndex(odd)) ?? 0;
    const distance =
      ((odd >> 16) - (chosen >> 16)) ** 2 +
      (((odd >> 8) & 255) - ((chosen >> 8) & 255)) ** 2 +
      ((odd & 255) - (chosen & 255)) ** 2;
    expect(distance).toBe(best);
  });

  it("stays correct after more distinct colors than it remembers", () => {
    for (let color = 0; color < 5000; color += 1) {
      nearestPaletteIndex(color * 3_000);
    }
    expect(nearestPaletteIndex(0xffffff)).toBe(231);
  });
});
