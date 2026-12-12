import { expect, it } from "vitest";
import { renderTablePng } from "./tablePng";

it("draws a long word broken across lines as runs that join back to the cell text", async () => {
  const table = document.createElement("table");
  table.style.cssText = "table-layout:fixed;width:80px;overflow-wrap:anywhere";
  const cell = table.insertRow().insertCell();
  cell.textContent = "😀word".repeat(50);
  document.body.append(table);
  const drawn: string[] = [];
  const fillText = CanvasRenderingContext2D.prototype.fillText;
  CanvasRenderingContext2D.prototype.fillText = function (this: CanvasRenderingContext2D, text: string, x: number, y: number, maxWidth?: number) {
    drawn.push(text);
    return maxWidth === undefined ? fillText.call(this, text, x, y) : fillText.call(this, text, x, y, maxWidth);
  };
  try {
    const range = document.createRange();
    range.selectNodeContents(cell);
    expect(range.getClientRects().length).toBeGreaterThan(1);
    const blob = await renderTablePng(table);
    expect(blob.type).toBe("image/png");
    expect(blob.size).toBeGreaterThan(0);
    // One run per visual line, nothing dropped, repeated or split inside a grapheme.
    expect(drawn.length).toBeGreaterThan(1);
    expect(drawn.join("")).toBe(cell.textContent);
  } finally {
    CanvasRenderingContext2D.prototype.fillText = fillText;
    table.remove();
  }
});
