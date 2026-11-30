/**
 * The xterm 256-color palette beyond the 16 theme colors, as `0xRRGGBB`: a 6x6x6 color cube
 * (indices 16 to 231) and 24 grays (232 to 255). `styles/terminal_palette.css` holds the same
 * values as classes, and `tests/terminal_palette.test.ts` checks the two against each other. The
 * 16 theme colors (0 to 15) belong to the stylesheet alone, so they are never matched here.
 */
const CUBE_LEVELS = [0, 95, 135, 175, 215, 255] as const;

/** The color of palette index `index`, or `null` for the theme colors and anything out of range. */
export function paletteColor(index: number): number | null {
  if (!Number.isInteger(index) || index < 16 || index > 255) {
    return null;
  }
  if (index < 232) {
    const n = index - 16;
    const red = CUBE_LEVELS[Math.floor(n / 36)] ?? 0;
    const green = CUBE_LEVELS[Math.floor(n / 6) % 6] ?? 0;
    const blue = CUBE_LEVELS[n % 6] ?? 0;
    return (red << 16) | (green << 8) | blue;
  }
  const gray = 8 + 10 * (index - 232);
  return (gray << 16) | (gray << 8) | gray;
}

/** Most remembered matches. A program that prints many colors cannot grow the cache past this. */
const CACHE_LIMIT = 4096;
const matches = new Map<number, number>();

/**
 * The palette index (16 to 255) whose color is nearest to `rgb`, by squared distance in RGB. True
 * color is shown through the palette because the stylesheet carries one class per palette color
 * and the frontend writes no inline style (ADR-0101).
 */
export function nearestPaletteIndex(rgb: number): number {
  const value = rgb & 0xffffff;
  const known = matches.get(value);
  if (known !== undefined) {
    return known;
  }
  const red = value >> 16;
  const green = (value >> 8) & 0xff;
  const blue = value & 0xff;
  let best = 16;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (let index = 16; index <= 255; index += 1) {
    const color = paletteColor(index) ?? 0;
    const dr = red - (color >> 16);
    const dg = green - ((color >> 8) & 0xff);
    const db = blue - (color & 0xff);
    const distance = dr * dr + dg * dg + db * db;
    if (distance < bestDistance) {
      best = index;
      bestDistance = distance;
    }
  }
  if (matches.size >= CACHE_LIMIT) {
    matches.clear();
  }
  matches.set(value, best);
  return best;
}
