import { describe, expect, it } from "vitest";
import { PlainCells } from "./plainCells";

describe("PlainCells", () => {
  it("gives one frozen cell per letter and color pair", () => {
    const cells = new PlainCells();
    const a = cells.cell(0x61, 0xffffff, 0x000000);
    expect(a).toMatchObject({
      text: "a",
      wide: 0,
      foreground: { r: 255, g: 255, b: 255 },
      background: { r: 0, g: 0, b: 0 },
      bold: false,
      selected: false,
    });
    expect(Object.isFrozen(a) && Object.isFrozen(a.foreground)).toBe(true);
    expect(cells.cell(0x61, 0xffffff, 0x000000)).toBe(a);
    expect(cells.cell(0x61, 0xfffffe, 0x000000)).not.toBe(a);
    expect(cells.cell(0, 0xffffff, 0x000000).text).toBe("");
    expect(cells.cell(0x20, 0xffffff, 0x000000).text).toBe(" ");
    expect(cells.cell(0x7e, 0xffffff, 0x000000).text).toBe("~");
  });

  it("starts again when a program uses more color pairs than it keeps", () => {
    const cells = new PlainCells();
    for (let color = 0; color < 5_000; color += 1) {
      expect(cells.cell(0x61, color, 0).foreground.b).toBe(color & 255);
      expect(cells.pairs).toBeLessThanOrEqual(32);
    }
  });
});
