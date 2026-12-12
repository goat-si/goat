import { expect, it } from "vitest";
import { renderTablePng } from "./tablePng";

it("renders wrapped long words and Unicode to PNG", async () => {
  const table = document.createElement("table");
  table.style.cssText = "table-layout:fixed;width:80px;overflow-wrap:anywhere";
  const cell = table.insertRow().insertCell();
  cell.textContent = "😀word".repeat(50);
  document.body.append(table);
  try {
    const range = document.createRange();
    range.selectNodeContents(cell);
    expect(range.getClientRects().length).toBeGreaterThan(1);
    const blob = await renderTablePng(table);
    expect(blob.type).toBe("image/png");
    expect(blob.size).toBeGreaterThan(0);
  } finally { table.remove(); }
});
