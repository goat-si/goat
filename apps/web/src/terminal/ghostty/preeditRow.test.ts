import { describe, expect, it } from "vitest";
import type { GhosttyCell, GhosttySnapshot } from "./core";
import { composePreedit } from "./preeditRow";

const color = { r: 1, g: 2, b: 3 };
const background = { r: 9, g: 9, b: 9 };
const cell = (text: string, wide = 0): GhosttyCell => ({
  text,
  wide,
  foreground: color,
  background,
  bold: true,
  italic: false,
  invisible: false,
  strikethrough: false,
  overline: false,
  underline: false,
  selected: false,
});
const width = (text: string) => (/[\u1100-\uffdc]/.test(text) ? 2 : 1);

function snapshot(cells: GhosttyCell[], cursorX: number, cursorVisible = true): GhosttySnapshot {
  return {
    cols: cells.length,
    rows: 1,
    foreground: color,
    background,
    cursor: color,
    cursorX,
    cursorY: 0,
    cursorVisible,
    cursorBlinking: true,
    cursorStyle: 1,
    dirtyRows: new Set(),
    rowData: [{ cells, text: "", isWrapContinuation: false, wrapsToNext: false }],
  };
}
const texts = (value: GhosttySnapshot | null) => value?.rowData[0]?.cells.map((c) => c.text + (c.wide ? "<" : "") + (c.underline ? "_" : ""));

describe("composePreedit", () => {
  it("draws a syllable over two underlined cells and moves the cursor behind it", () => {
    const base = snapshot([cell("$"), cell(" "), cell(""), cell(""), cell("z")], 2);
    const composed = composePreedit(base, "한", width);
    expect(texts(composed)).toEqual(["$", " ", "한_", "<_", "z"]);
    expect(composed?.rowData[0]?.cells[2]).toMatchObject({ bold: false, foreground: color, background });
    expect(composed).toMatchObject({ cursorX: 4, cursorVisible: true });
    expect(texts(base)).toEqual(["$", " ", "", "", "z"]);
  });

  it("blanks the other half of a wide character it cuts on either side", () => {
    const row = [cell("東"), cell("", 2), cell("京"), cell("", 2), cell("x")];
    expect(texts(composePreedit(snapshot(row, 1), "ㅎ", width))).toEqual(["", "ㅎ_", "<_", "", "x"]);
  });

  it("moves left when the row ends, and hides a cursor that has no cell left", () => {
    const composed = composePreedit(snapshot([cell("a"), cell("b"), cell("c")], 2), "한", width);
    expect(texts(composed)).toEqual(["a", "한_", "<_"]);
    expect(composed?.cursorVisible).toBe(false);
  });

  it("leaves it to the overlay when the cursor is not shown or the text is wider than the row", () => {
    expect(composePreedit(snapshot([cell("a"), cell("b")], 0, false), "x", width)).toBeNull();
    expect(composePreedit(snapshot([cell("a"), cell("b"), cell("c")], 0), "한글", width)).toBeNull();
    expect(composePreedit(snapshot([cell("a")], 0), "", width)).toBeNull();
  });
});
