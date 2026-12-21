import { describe, expect, it } from "vitest";

import type { GhosttyCell, GhosttyColor, GhosttySnapshot } from "./core";
import { measureGhosttyCell, renderGhosttySnapshot } from "./renderer";
import { snapToDevicePixel, terminalContentOriginY } from "./surfaceGeometry";

const background = { r: 0, g: 0, b: 0 };
const foreground = { r: 255, g: 255, b: 255 };
const explicitBackground = { r: 16, g: 32, b: 48 };

function cell(color: GhosttyColor, selected = false): GhosttyCell {
  return {
    text: "",
    wide: 0,
    foreground,
    background: color,
    bold: false,
    italic: false,
    invisible: false,
    strikethrough: false,
    overline: false,
    underline: false,
    selected,
  };
}

function snapshot(dirtyRows: ReadonlySet<number>): GhosttySnapshot {
  return {
    cols: 2,
    rows: 2,
    foreground,
    background,
    cursor: foreground,
    cursorX: -1,
    cursorY: -1,
    cursorVisible: false,
    cursorBlinking: false,
    cursorStyle: 0,
    dirtyRows,
    rowData: [
      {
        cells: [cell(background), cell(explicitBackground)],
        text: "",
        isWrapContinuation: false,
        wrapsToNext: false,
      },
      {
        cells: [cell(background, true), cell(background)],
        text: "",
        isWrapContinuation: false,
        wrapsToNext: false,
      },
    ],
  };
}

function recordingContext() {
  const paints: Array<{ kind: "clear" | "fill"; color?: string; rect: number[] }> = [];
  const context = {
    canvas: { width: 100, height: 50 },
    fillStyle: "",
    save() {},
    restore() {},
    resetTransform() {},
    getTransform() {
      return { a: 1, d: 1 };
    },
    clearRect(...rect: number[]) {
      paints.push({ kind: "clear", rect });
    },
    fillRect(...rect: number[]) {
      paints.push({ kind: "fill", color: context.fillStyle, rect });
    },
  };
  return { context: context as unknown as CanvasRenderingContext2D, paints };
}

function draw(
  context: CanvasRenderingContext2D,
  forceFull: boolean,
  transparentBackground: boolean,
) {
  renderGhosttySnapshot({
    context,
    snapshot: snapshot(new Set([0])),
    metrics: { width: 10, height: 10, baseline: 8 },
    fontSize: 12,
    fontFamily: "monospace",
    padding: 4,
    forceFull,
    transparentBackground,
    cursorOn: false,
    selectionBackground: "rgba(72, 122, 191, 0.35)",
  });
}

describe("Ghostty background rendering", () => {
  it("clears the transparent canvas and default-background rows while painting explicit and selected cells", () => {
    const { context, paints } = recordingContext();
    draw(context, true, true);

    expect(paints.filter((paint) => paint.kind === "clear").map((paint) => paint.rect)).toEqual([
      [0, 0, 100, 50],
      [0, 4, 100, 10],
      [0, 14, 100, 10],
    ]);
    expect(paints.filter((paint) => paint.kind === "fill")).toEqual([
      { kind: "fill", color: "rgb(16, 32, 48)", rect: [14, 4, 10, 10] },
      { kind: "fill", color: "rgba(72, 122, 191, 0.35)", rect: [4, 14, 10, 10] },
    ]);

    paints.length = 0;
    draw(context, false, true);
    expect(paints).toEqual([
      { kind: "clear", rect: [0, 4, 100, 10] },
      { kind: "fill", color: "rgb(16, 32, 48)", rect: [14, 4, 10, 10] },
    ]);
  });

  it("keeps the opaque canvas and default rows filled", () => {
    const { context, paints } = recordingContext();
    draw(context, true, false);

    expect(paints.filter((paint) => paint.kind === "clear")).toEqual([]);
    expect(paints.filter((paint) => paint.kind === "fill")).toEqual([
      { kind: "fill", color: "rgb(0, 0, 0)", rect: [0, 0, 100, 50] },
      { kind: "fill", color: "rgb(0, 0, 0)", rect: [0, 4, 100, 10] },
      { kind: "fill", color: "rgb(16, 32, 48)", rect: [14, 4, 10, 10] },
      { kind: "fill", color: "rgb(0, 0, 0)", rect: [0, 14, 100, 10] },
      { kind: "fill", color: "rgba(72, 122, 191, 0.35)", rect: [4, 14, 10, 10] },
    ]);
  });

  it.each([
    ["transparent", true, "clear"],
    ["opaque", false, "fill"],
  ] as const)(
    "repaints the cursor row across the canvas width on a %s background after the cursor leaves its edge cell",
    (_name, transparentBackground, backgroundPaint) => {
      const { context, paints } = recordingContext();
      const options = {
        context,
        metrics: { width: 10, height: 10, baseline: 8 },
        fontSize: 12,
        fontFamily: "monospace",
        padding: 4,
        transparentBackground,
      };
      renderGhosttySnapshot({
        ...options,
        snapshot: { ...snapshot(new Set()), cursorX: 1, cursorY: 0, cursorVisible: true },
        forceFull: true,
        cursorOn: true,
      });

      paints.length = 0;
      renderGhosttySnapshot({
        ...options,
        snapshot: snapshot(new Set()),
        forceFull: false,
        cursorOn: false,
        previousCursorY: 0,
      });

      const rowBackground = paints.filter(
        (paint) =>
          paint.kind === backgroundPaint &&
          (backgroundPaint === "clear" || paint.color === "rgb(0, 0, 0)"),
      );
      const unpaintedColumns = Array.from({ length: 100 }, (_, x) => x).filter(
        (x) =>
          !rowBackground.some(
            ({ rect: [left = 0, top = 0, width = 0, height = 0] }) =>
              left <= x && x + 1 <= left + width && top <= 4 && 14 <= top + height,
          ),
      );
      expect(unpaintedColumns).toEqual([]);
    },
  );

  it("clips at most once per text row instead of per styled run", () => {
    let clipCount = 0;
    const fillTexts: Array<{ text: string; x: number; fillStyle: string }> = [];
    const context = {
      canvas: { width: 200, height: 40 },
      fillStyle: "",
      font: "",
      textAlign: "start",
      textBaseline: "alphabetic",
      save() {},
      restore() {},
      resetTransform() {},
      beginPath() {},
      rect() {},
      clip() {
        clipCount += 1;
      },
      getTransform() {
        return { a: 1, d: 1 };
      },
      clearRect() {},
      fillRect() {},
      fillText(text: string, x: number) {
        fillTexts.push({ text, x, fillStyle: String(context.fillStyle) });
      },
    } as unknown as CanvasRenderingContext2D;

    const styledCell = (text: string, r: number): GhosttyCell => ({
      ...cell(background),
      text,
      foreground: { r, g: 128, b: 200 },
    });

    renderGhosttySnapshot({
      context,
      snapshot: {
        ...snapshot(new Set([0])),
        cols: 6,
        rows: 1,
        rowData: [
          {
            cells: [
              styledCell("a", 10),
              styledCell("b", 20),
              styledCell("c", 30),
              styledCell("d", 40),
              styledCell("e", 50),
              styledCell("f", 60),
            ],
            text: "abcdef",
            isWrapContinuation: false,
            wrapsToNext: false,
          },
        ],
      },
      metrics: { width: 10, height: 14, baseline: 11 },
      fontSize: 12,
      fontFamily: "monospace",
      padding: 4,
      forceFull: true,
      cursorOn: false,
    });

    expect(fillTexts.map((entry) => entry.text)).toEqual(["a", "b", "c", "d", "e", "f"]);
    expect(clipCount).toBe(1);
  });

  it("snaps cell metrics and content origin to the 1/devicePixelRatio grid", () => {
    const fakeCtx = {
      font: "",
      measureText(sample: string) {
        if (sample === "M") return { width: 7.828125 };
        return { actualBoundingBoxAscent: 11.2, actualBoundingBoxDescent: 3.3 };
      },
    } as unknown as CanvasRenderingContext2D;

    for (const dpr of [1, 1.25, 1.5, 2]) {
      const m = measureGhosttyCell(fakeCtx, 13, "monospace", dpr);
      expect(Number.isInteger(Math.round(m.width * dpr * 1e6) / 1e6)).toBe(true);
      expect(Number.isInteger(Math.round(m.height * dpr * 1e6) / 1e6)).toBe(true);
      expect(Number.isInteger(Math.round(m.baseline * dpr * 1e6) / 1e6)).toBe(true);
      expect(m.width).toBeGreaterThanOrEqual(1);
      expect(m.height).toBeGreaterThanOrEqual(14.5);

      const origin = terminalContentOriginY(301.3, 4, 15, m.height, true, dpr);
      expect(Number.isInteger(Math.round(origin * dpr * 1e6) / 1e6)).toBe(true);
      expect(origin + 15 * m.height).toBeLessThanOrEqual(301.3 - 4 + 1e-6);
    }

    // Invalid DPR falls back safely to 1.
    expect(snapToDevicePixel(7.8, 0)).toBe(8);
    expect(snapToDevicePixel(7.8, Number.NaN)).toBe(8);
  });
});
