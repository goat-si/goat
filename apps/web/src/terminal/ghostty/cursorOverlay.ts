import { GHOSTTY_CELL_WIDE } from "./core";
import { renderGhosttySnapshot } from "./renderer";
import "./cursorOverlay.css";

export type Paint = Parameters<typeof renderGhosttySnapshot>[0];

/** A one-cell transparent bitmap preserves the reference block's inverted glyph
 * (including Powerline and wide cells). Only CSS changes opacity during blink. */
export class CursorOverlay {
  private readonly canvas = document.createElement("canvas");
  private last = "";

  constructor(mount: HTMLElement) {
    this.canvas.className = "goat-ghostty-cursor";
    this.canvas.setAttribute("aria-hidden", "true");
    this.hide();
    mount.append(this.canvas);
  }

  hide(): void {
    this.canvas.hidden = true;
    this.canvas.setAttribute("data-blink", "false");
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
    canvas.style.left = left / dpr + "px";
    canvas.style.top = top / dpr + "px";
    canvas.hidden = false;
    canvas.setAttribute("data-blink", String(blink && s.cursorStyle !== 3));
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
    this.canvas.remove();
  }
}
