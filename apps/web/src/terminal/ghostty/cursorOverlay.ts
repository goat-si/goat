import { bitmapLayer } from "./bitmapLayer";
import { GHOSTTY_CELL_WIDE } from "./core";
import { renderGhosttySnapshot } from "./renderer";
import "./cursorOverlay.css";

export type Paint = Parameters<typeof renderGhosttySnapshot>[0];

/** A one-cell transparent bitmap preserves the reference block's inverted glyph
 * (including Powerline and wide cells). Only CSS changes opacity during blink. */
export class CursorOverlay {
  private readonly canvas = document.createElement("canvas");
  private readonly layer = bitmapLayer(this.canvas, "goat-ghostty-cursor");
  private last = "";
  private blinking = false;
  private animation: Animation | undefined;

  restart(): void {
    if (!this.blinking) return;
    this.animation ??= this.layer.getAnimations?.()[0];
    if (this.animation) this.animation.currentTime = 0;
  }

  constructor(mount: HTMLElement) {
    this.hide();
    mount.append(this.layer);
  }

  hide(): void {
    this.animation = undefined;
    this.blinking = false;
    this.layer.hidden = true;
    this.layer.setAttribute("data-blink", "false");
  }

  draw(paint: Paint, blink: boolean): void {
    const { snapshot: s, metrics, focused, padding, fontFamily, fontSize } = paint;
    const row = s.rowData[s.cursorY];
    const cell = row?.cells[s.cursorX];
    if (!s.cursorVisible || !row || !cell) return this.hide();
    const wide = row.cells[s.cursorX + 1]?.wide === GHOSTTY_CELL_WIDE.spacerTail;
    const dpr = paint.context.getTransform().a;
    const x = (padding + s.cursorX * metrics.width) * dpr;
    const y = (paint.originY ?? padding) + s.cursorY * metrics.height;
    const top = Math.round(y * dpr);
    const height = Math.round((y + metrics.height) * dpr) - top;
    const left = Math.floor(x);
    const width = Math.ceil(x + metrics.width * (wide ? 2 : 1) * dpr) - left;
    const canvas = this.canvas;
    this.layer.style.left = left / dpr + "px";
    this.layer.style.top = top / dpr + "px";
    this.layer.hidden = false;
    this.blinking = blink && s.cursorStyle !== 3;
    if (!this.blinking) this.animation = undefined;
    this.layer.setAttribute("data-blink", String(this.blinking));
    const key = [
      width,
      height,
      dpr,
      x - left,
      metrics.width,
      metrics.baseline,
      fontSize,
      fontFamily,
      focused,
      s.cursorStyle,
      s.cursor.r,
      s.cursor.g,
      s.cursor.b,
      s.background.r,
      s.background.g,
      s.background.b,
      wide,
      cell.bold,
      cell.italic,
      cell.text,
    ].join("|");
    if (key === this.last) return;
    this.last = key;
    canvas.width = width;
    canvas.height = height;
    canvas.style.width = width / dpr + "px";
    canvas.style.height = height / dpr + "px";
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Terminal cursor canvas unavailable");
    context.setTransform(dpr, 0, 0, dpr, 0, 0);
    // The reference renderer paints the cursor after the row. Suppress the
    // normal glyph, selection and decorations underneath the transparent caret.
    const blank = {
      ...cell,
      text: "",
      invisible: true,
      selected: false,
      background: s.background,
      underline: false,
      overline: false,
      strikethrough: false,
    };
    const cells = [{ ...blank, text: cell.text }];
    if (wide) cells.push({ ...blank, wide: GHOSTTY_CELL_WIDE.spacerTail });
    renderGhosttySnapshot({
      ...paint,
      context,
      padding: (x - left) / dpr,
      originY: 0,
      cursorOn: true,
      metrics: { ...metrics, height: height / dpr },
      forceFull: true,
      transparentBackground: true,
      hoveredLinkRange: null,
      snapshot: {
        ...s,
        rows: 1,
        cols: cells.length,
        cursorY: 0,
        cursorX: 0,
        rowData: [{ ...row, cells }],
      },
    });
  }

  dispose(): void {
    this.layer.remove();
  }
}
