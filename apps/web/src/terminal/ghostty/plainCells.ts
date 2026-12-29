import type { GhosttyCell, GhosttyColor } from "./core";

const FIRST = 0x20;
const LAST = 0x7e;
/** A terminal uses a handful of color pairs. A program that draws gradients only starts the table again. */
const MAX_PAIRS = 32;

const TEXT = Array.from({ length: LAST - FIRST + 1 }, (_, index) => String.fromCharCode(FIRST + index));

interface Pair {
  readonly foreground: GhosttyColor;
  readonly background: GhosttyColor;
  readonly cells: (GhosttyCell | undefined)[];
}

const MAX_COLOR_CACHE = 256;
const colorCache = new Map<number, GhosttyColor>();

export function colorOf(rgb: number): GhosttyColor {
  let color = colorCache.get(rgb);
  if (color === undefined) {
    if (colorCache.size >= MAX_COLOR_CACHE) colorCache.clear();
    color = Object.freeze({ r: (rgb >> 16) & 255, g: (rgb >> 8) & 255, b: rgb & 255 });
    colorCache.set(rgb, color);
  }
  return color;
}

/** Whether [PlainCells] has a cell for this character: printable ASCII, or 0 for an empty cell. */
export function isPlainCode(code: number): boolean {
  return code === 0 || (code >= FIRST && code <= LAST);
}

/**
 * One frozen cell per printable ASCII letter (and the empty cell) and color pair. Most cells of a streaming terminal
 * are such letters, and every dirty row would otherwise make a new cell and two new colors for each of them.
 */
export class PlainCells {
  private readonly table = new Map<number, Pair>();
  private lastKey = -1;
  private last: Pair | null = null;

  get pairs(): number {
    return this.table.size;
  }

  cell(code: number, foreground: number, background: number): GhosttyCell {
    const pair = this.pair(foreground, background);
    const slot = code === 0 ? 0 : code - FIRST + 1;
    return (pair.cells[slot] ??= Object.freeze({
      text: code === 0 ? "" : (TEXT[code - FIRST] ?? ""),
      wide: 0,
      foreground: pair.foreground,
      background: pair.background,
      bold: false,
      italic: false,
      invisible: false,
      strikethrough: false,
      overline: false,
      underline: false,
      selected: false,
    }));
  }

  private pair(foreground: number, background: number): Pair {
    const key = foreground * 0x1000000 + background;
    if (key === this.lastKey && this.last) return this.last;
    let pair = this.table.get(key);
    if (!pair) {
      if (this.table.size >= MAX_PAIRS) this.table.clear();
      pair = {
        foreground: Object.freeze(colorOf(foreground)),
        background: Object.freeze(colorOf(background)),
        cells: new Array<GhosttyCell | undefined>(TEXT.length + 1),
      };
      this.table.set(key, pair);
    }
    this.lastKey = key;
    this.last = pair;
    return pair;
  }
}
