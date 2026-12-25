import {
  GHOSTTY_CELL_WIDE,
  ghosttyColorsEqual,
  type GhosttyCell,
  type GhosttyColor,
  type GhosttyRow,
} from "./core";
import { renderGhosttySnapshot } from "./renderer";
import type { Paint } from "./cursorOverlay";

export const ATLAS_SIZE = 2048;

function rgb(c: GhosttyColor): number {
  return (c.r << 16) | (c.g << 8) | c.b;
}

function flags(c: GhosttyCell): number {
  return (
    c.wide |
    (+c.bold << 2) |
    (+c.italic << 3) |
    (+c.invisible << 4) |
    (+c.selected << 5) |
    (+c.underline << 6) |
    (+c.overline << 7) |
    (+c.strikethrough << 8)
  );
}

/** Hash the actual visual fields, including empty cells. No strings or arrays on this path. */
export function hashRow(row: GhosttyRow): number {
  let h = 0x811c9dc5;
  for (let x = 0; x < row.cells.length; x++) {
    const c = row.cells[x];
    if (!c) continue;
    h = Math.imul(h ^ rgb(c.foreground), 16777619);
    h = Math.imul(h ^ rgb(c.background), 16777619);
    h = Math.imul(h ^ flags(c), 16777619);
    h = Math.imul(h ^ c.text.length, 16777619);
    for (let i = 0; i < c.text.length; i++) h = Math.imul(h ^ c.text.charCodeAt(i), 16777619);
  }
  return h;
}

// Ghostty replaces immutable rows in a reused array. Compare the retained row
// on a hash hit so a collision cannot leave stale pixels on screen.
export function sameRow(a: GhosttyRow | undefined, b: GhosttyRow): boolean {
  if (a === b) return true;
  if (!a || a.cells.length !== b.cells.length) return false;
  for (let i = 0; i < a.cells.length; i++) {
    const l = a.cells[i];
    const r = b.cells[i];
    if (!l || !r) return false;
    if (l === r) continue;
    if (
      l.text !== r.text ||
      flags(l) !== flags(r) ||
      rgb(l.foreground) !== rgb(r.foreground) ||
      rgb(l.background) !== rgb(r.background)
    )
      return false;
  }
  return true;
}

const SUBPIXELS = 64;

/** A device position in 1/64 pixels. The whole pixel is `>> 6`, the rest of it `& 63`. */
export function snapGlyphPosition(position: number): number {
  return Math.round(position * SUBPIXELS);
}

/**
 * Whether glyphs can be drawn on the terminal's own background. Only then may the browser use the RGB stripes of an LCD
 * for their edges, which it decides with the person's font settings. It needs an opaque background and cells that start on
 * whole pixels, so that neighbouring glyphs share no pixel. macOS has no such antialiasing.
 */
export function drawsOpaqueGlyphs(paint: Paint, ratio: number, mac: boolean): boolean {
  if (mac || paint.transparentBackground) return false;
  const position = snapGlyphPosition(paint.padding * ratio) | snapGlyphPosition(paint.metrics.width * ratio);
  return (position & (SUBPIXELS - 1)) === 0;
}

type Slot = { u: number; v: number; width: number; height: number };
type Emit = (slot: Slot, x: number, y: number) => void;

/** Shelf-packed, bounded atlas. Before reusing any occupied texel, submit all
 * pending instances referring to it. The retained framebuffer is independent. */
export class GlyphAtlas {
  private readonly slots = new Map<string, Map<number, Slot>>();
  private readonly strengthenStems = /Mac/.test(navigator.platform);
  private raster: CanvasRenderingContext2D;
  private readonly rasters: { opaque: CanvasRenderingContext2D | null; readonly transparent: CanvasRenderingContext2D };
  private readonly gl: WebGL2RenderingContext;
  private readonly flush: () => void;
  private x = 0;
  private y = 0;
  private shelf = 0;

  constructor(gl: WebGL2RenderingContext, flush: () => void) {
    const raster = document.createElement("canvas").getContext("2d");
    if (!raster) throw new Error("Cannot rasterize terminal glyphs");
    this.raster = raster;
    this.rasters = { opaque: null, transparent: raster };
    this.gl = gl;
    this.flush = flush;
  }

  clear(): void {
    this.slots.clear();
    this.x = this.y = this.shelf = 0;
  }

  private allocate(width: number, height: number): Slot {
    if (width > ATLAS_SIZE || height > ATLAS_SIZE) throw new RangeError("Oversized terminal glyph");
    if (this.x + width > ATLAS_SIZE) {
      this.x = 0;
      this.y += this.shelf;
      this.shelf = 0;
    }
    if (this.y + height > ATLAS_SIZE) {
      this.flush();
      this.clear();
    }
    const slot = { u: this.x, v: this.y, width, height };
    this.x += width;
    this.shelf = Math.max(this.shelf, height);
    return slot;
  }

  private upload(slot: Slot, left = 0): void {
    const gl = this.gl;
    gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, left);
    gl.texSubImage2D(
      gl.TEXTURE_2D,
      0,
      slot.u,
      slot.v,
      slot.width,
      slot.height,
      gl.RGBA,
      gl.UNSIGNED_BYTE,
      this.raster.canvas,
    );
    gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, 0);
  }

  private prepare(width: number, height: number, ratio: number, background: GhosttyColor | null): CanvasRenderingContext2D {
    if (background) {
      this.rasters.opaque ??= document.createElement("canvas").getContext("2d", { alpha: false });
      this.raster = this.rasters.opaque ?? this.rasters.transparent;
    } else this.raster = this.rasters.transparent;
    const ctx = this.raster;
    if (ctx.canvas.width < width) ctx.canvas.width = width;
    if (ctx.canvas.height < height) ctx.canvas.height = height;
    ctx.resetTransform();
    ctx.textAlign = "start";
    if (background) {
      ctx.fillStyle = `rgb(${background.r},${background.g},${background.b})`;
      ctx.fillRect(0, 0, width, height);
    } else ctx.clearRect(0, 0, width, height);
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    return ctx;
  }

  row(paint: Paint, index: number, top: number, height: number, ratio: number, emit: Emit): void {
    const { snapshot, metrics, fontSize, fontFamily, hoveredLinkRange: link } = paint;
    const row = snapshot.rowData[index];
    if (!row) return;
    const background = drawsOpaqueGlyphs(paint, ratio, this.strengthenStems) ? snapshot.background : null;
    // Background seams, decorations, italic overhangs, Powerline caps and
    // complex shaping must survive fractional edges. Rasterize these as a
    // single shaped run with the reference painter, then tile it into the atlas.
    if (
      (link && index >= link.start.y && index <= link.end.y) ||
      row.cells.some(
        (c, i) =>
          c.selected ||
          c.underline ||
          c.strikethrough ||
          c.overline ||
          c.italic ||
          !ghosttyColorsEqual(c.background, snapshot.background) ||
          (c.text.length > 0 &&
            (c.text.length > 1 || c.text.charCodeAt(0) > 126) &&
            row.cells[i + 1]?.wide !== GHOSTTY_CELL_WIDE.spacerTail),
      )
    ) {
      this.shapedRow(paint, row, index, top, height, ratio, background, emit);
      return;
    }
    for (let i = 0; i < row.cells.length; i++) {
      const cell = row.cells[i];
      if (!cell || cell.invisible || !cell.text || cell.text === " ") continue;
      const position = snapGlyphPosition((paint.padding + i * metrics.width) * ratio);
      const left = Math.floor(position / SUBPIXELS);
      // Keeps the bearing of the font. Cells are whole device pixels wide, so all columns share one phase.
      const phase = position - left * SUBPIXELS;
      const wide = row.cells[i + 1]?.wide === GHOSTTY_CELL_WIDE.spacerTail;
      const box = metrics.width * (wide ? 2 : 1);
      // A two-level lookup avoids allocating a string on every atlas hit.
      const key =
        (((height * SUBPIXELS + phase) * 2 + +wide) * 2 + +cell.bold) * 0x1000000 +
        rgb(cell.foreground);
      let slot = this.slots.get(cell.text)?.get(key);
      if (!slot) {
        // An opaque box must end where the next one starts, so a rounding error may not widen it.
        const boxWidth = background ? Math.round(box * ratio) : Math.ceil(box * ratio + phase / SUBPIXELS);
        slot = this.allocate(boxWidth, height);
        const ctx = this.prepare(slot.width, height, ratio, background);
        ctx.font = (cell.bold ? "700 " : "400 ") + fontSize + "px " + fontFamily;
        const { r, g, b } = cell.foreground;
        ctx.fillStyle = `rgb(${r},${g},${b})`;
        ctx.textAlign = wide ? "center" : "start";
        const anchor = phase / SUBPIXELS / ratio + (wide ? metrics.width : 0);
        ctx.fillText(cell.text, anchor, metrics.baseline, box);
        // Transparent glyph textures lose the heavier stems common on macOS.
        // Reinforce edge coverage without widening the advance or tinting emoji.
        if (this.strengthenStems && !wide && !cell.bold) {
          ctx.globalAlpha = 0.15;
          ctx.fillText(cell.text, anchor, metrics.baseline, box);
          ctx.globalAlpha = 1;
        }
        this.upload(slot);
        let variants = this.slots.get(cell.text);
        if (!variants) this.slots.set(cell.text, (variants = new Map()));
        variants.set(key, slot);
      }
      emit(slot, left, top);
    }
  }

  private shapedRow(
    paint: Paint,
    row: GhosttyRow,
    index: number,
    top: number,
    height: number,
    ratio: number,
    background: GhosttyColor | null,
    emit: Emit,
  ): void {
    const width = paint.context.canvas.width;
    const context = this.prepare(width, height, ratio, background);
    const link = paint.hoveredLinkRange;
    const snapshot = paint.snapshot;
    renderGhosttySnapshot({
      ...paint,
      context,
      cursorOn: false,
      forceFull: true,
      // Preserve the original rounding phase. Underlines use the nominal
      // CSS height while the background spans the snapped device pixels.
      originY: (paint.originY ?? paint.padding) + index * paint.metrics.height - top / ratio,
      snapshot: { ...snapshot, rows: 1, cursorVisible: false, rowData: [row] },
      hoveredLinkRange: link
        ? {
            start: { x: link.start.x, y: link.start.y - index },
            end: { x: link.end.x, y: link.end.y - index },
          }
        : null,
    });
    for (let x = 0; x < width; x += ATLAS_SIZE) {
      const slot = this.allocate(Math.min(ATLAS_SIZE, width - x), height);
      this.upload(slot, x);
      emit(slot, x, top);
    }
  }
}
