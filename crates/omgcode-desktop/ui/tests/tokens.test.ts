import { describe, expect, it } from "vitest";

const sheets = import.meta.glob<string>("../src/styles/tokens.css", {
  query: "?raw",
  import: "default",
  eager: true,
});
const tokens = Object.values(sheets)[0] ?? "";

/** Reads every `--name: #rrggbb;` declaration in the root block. */
function colours(css: string): Map<string, string> {
  const found = new Map<string, string>();
  for (const match of css.matchAll(/^\s*--([a-z0-9-]+):\s*(#[0-9a-f]{6});/gim)) {
    const [, name, value] = match;
    if (name !== undefined && value !== undefined) {
      found.set(name, value.toLowerCase());
    }
  }
  return found;
}

function channel(hex: string, offset: number): number {
  const value = Number.parseInt(hex.slice(offset, offset + 2), 16) / 255;
  return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

/** WCAG 2.x relative luminance. */
function luminance(hex: string): number {
  return 0.2126 * channel(hex, 1) + 0.7152 * channel(hex, 3) + 0.0722 * channel(hex, 5);
}

/** WCAG 2.x contrast ratio. */
function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

const palette = colours(tokens);

function token(name: string): string {
  const value = palette.get(name);
  if (value === undefined) {
    throw new Error(`tokens.css has no colour --${name}`);
  }
  return value;
}

const SURFACES = ["bg", "surface", "surface-2", "surface-3"];

/** Text tokens that must reach WCAG AA (4.5:1) on every surface. */
const TEXT = ["text", "muted", "accent-fg", "danger", "warn", "success"];

/** Text on a tinted or filled background, each at least 4.5:1. */
const PAIRS: Array<[string, string]> = [
  ["accent-text", "accent"],
  ["accent-text", "accent-hover"],
  ["accent-fg", "accent-soft"],
  ["text", "accent-soft"],
  ["danger", "danger-bg"],
  ["alert-text", "alert"],
  ["alert", "alert-text"],
  ["warn", "warn-bg"],
  ["text", "mark"],
  ["bg", "text"],
  // The diff view (ADR-0159): code on a changed line, and each sign on its own line's tint.
  ["text", "diff-added-bg"],
  ["text", "diff-removed-bg"],
  ["diff-added", "diff-added-bg"],
  ["diff-removed", "diff-removed-bg"],
  ["diff-added", "surface-2"],
  ["diff-removed", "surface-2"],
];

/**
 * Machado, Oliveira and Fernandes (2009) simulation matrices at full severity, applied to linear
 * RGB, for the two red-green colour vision deficiencies.
 */
const DEFICIENCIES: Record<string, ReadonlyArray<readonly [number, number, number]>> = {
  deuteranopia: [
    [0.367322, 0.860646, -0.227968],
    [0.280085, 0.672501, 0.047413],
    [-0.01182, 0.04294, 0.968881],
  ],
  protanopia: [
    [0.152286, 1.052583, -0.204868],
    [0.114503, 0.786281, 0.099216],
    [-0.003882, -0.048116, 1.051998],
  ],
};

function linear(hex: string): [number, number, number] {
  return [channel(hex, 1), channel(hex, 3), channel(hex, 5)];
}

/** CIELAB under D65 from linear sRGB. */
function lab([r, g, b]: readonly number[]): [number, number, number] {
  const [rr, gg, bb] = [r ?? 0, g ?? 0, b ?? 0];
  const x = (0.4124 * rr + 0.3576 * gg + 0.1805 * bb) / 0.95047;
  const y = 0.2126 * rr + 0.7152 * gg + 0.0722 * bb;
  const z = (0.0193 * rr + 0.1192 * gg + 0.9505 * bb) / 1.08883;
  const f = (t: number): number => (t > 0.008856 ? Math.cbrt(t) : 7.787 * t + 16 / 116);
  return [116 * f(y) - 16, 500 * (f(x) - f(y)), 200 * (f(y) - f(z))];
}

/** CIE76 colour difference between two colours as a viewer with `deficiency` sees them. */
function seenDifference(a: string, b: string, deficiency: string): number {
  const matrix = DEFICIENCIES[deficiency] ?? [];
  const simulate = (hex: string): number[] => {
    const rgb = linear(hex);
    return matrix.map((row) =>
      Math.min(1, Math.max(0, row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2])),
    );
  };
  const [l1, a1, b1] = lab(simulate(a));
  const [l2, a2, b2] = lab(simulate(b));
  return Math.hypot(l1 - l2, a1 - a2, b1 - b2);
}

describe("theme tokens", () => {
  it("declares one dark scheme and no light override", () => {
    expect(tokens).toMatch(/color-scheme:\s*dark;/);
    expect(tokens).not.toMatch(/prefers-color-scheme/);
  });

  it.each(TEXT.flatMap((fg) => SURFACES.map((bg) => [fg, bg] as const)))(
    "%s on %s reaches 4.5:1",
    (fg, bg) => {
      expect(contrast(token(fg), token(bg))).toBeGreaterThanOrEqual(4.5);
    },
  );

  it.each(PAIRS)("%s on %s reaches 4.5:1", (fg, bg) => {
    expect(contrast(token(fg), token(bg))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(["bg", "surface", "surface-2"])("control borders and focus reach 3:1 on %s", (bg) => {
    expect(contrast(token("control-border"), token(bg))).toBeGreaterThanOrEqual(3);
    expect(contrast(token("accent"), token(bg))).toBeGreaterThanOrEqual(3);
  });

  // Added and removed lines must stay apart for red-green colour blindness (ADR-0159). A CIE76
  // difference above about 10 is plainly visible side by side; the signs and the line tints are
  // held well above it. The + and − signs carry the change without colour as well.
  it.each(Object.keys(DEFICIENCIES))("added and removed stay distinct under %s", (deficiency) => {
    expect(
      seenDifference(token("diff-added-bg"), token("diff-removed-bg"), deficiency),
    ).toBeGreaterThanOrEqual(15);
    expect(
      seenDifference(token("diff-added"), token("diff-removed"), deficiency),
    ).toBeGreaterThanOrEqual(25);
  });

  it("simulates colour vision with the reference matrices", () => {
    // Pure red and green differ hugely with full colour vision and far less under deuteranopia.
    const normal = Math.hypot(
      ...lab(linear("#ff0000")).map((value, index) => value - (lab(linear("#00ff00"))[index] ?? 0)),
    );
    expect(normal).toBeGreaterThan(150);
    expect(seenDifference("#ff0000", "#00ff00", "deuteranopia")).toBeLessThan(normal / 3);
    expect(seenDifference("#777777", "#777777", "protanopia")).toBeCloseTo(0, 5);
  });

  it("computes the reference contrast values correctly", () => {
    expect(contrast("#000000", "#ffffff")).toBeCloseTo(21, 5);
    expect(contrast("#777777", "#777777")).toBeCloseTo(1, 5);
  });
});
