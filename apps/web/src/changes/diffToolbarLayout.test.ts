import { describe, expect, it } from "vitest";

import { DIFF_TOOL_SLOTS, diffToolbarLayout, FULL_DIFF_TOOLBAR_LAYOUT } from "./diffToolbarLayout";

const at = (room: number, comparison: boolean, rem = 16) =>
  diffToolbarLayout({ room, control: 1.75 * rem, rem }, comparison);

describe("diffToolbarLayout", () => {
  it("keeps every tool in the strip without a measurement", () => {
    expect(at(0, true)).toEqual(FULL_DIFF_TOOLBAR_LAYOUT);
    expect(diffToolbarLayout({ room: 400, control: 0, rem: 16 }, true)).toEqual(FULL_DIFF_TOOLBAR_LAYOUT);
  });

  it("only takes tools away as the row narrows, and never parts the stacked and split pair", () => {
    for (const comparison of [true, false]) {
      let previous = at(1200, comparison);
      expect(previous).toEqual(FULL_DIFF_TOOLBAR_LAYOUT);
      for (let room = 1199; room > 0; room -= 1) {
        const next = at(room, comparison);
        expect(next.toolCount).toBeLessThanOrEqual(previous.toolCount);
        expect(Number(next.comparisonStat)).toBeLessThanOrEqual(Number(previous.comparisonStat));
        expect(Number(next.comparisonHead)).toBeLessThanOrEqual(Number(previous.comparisonHead));
        // A cut after "stacked" would leave half of the layout choice in the menu.
        expect(DIFF_TOOL_SLOTS[next.toolCount - 1]).not.toBe("stacked");
        // Seven tools and the menu button are as wide as all eight tools.
        expect(next.toolCount).not.toBe(7);
        previous = next;
      }
      expect(previous.toolCount).toBe(0);
    }
  });

  it("gives up the tools first, then the line counts, then the head branch of a comparison", () => {
    const order: string[] = [];
    for (let room = 1200; room > 0; room -= 1) {
      const { toolCount, comparisonStat, comparisonHead } = at(room, true);
      const state = `${toolCount === 0 ? "menu" : "tools"} ${comparisonStat ? "counts" : ""} ${comparisonHead ? "head" : ""}`.trim();
      if (order.at(-1) !== state) order.push(state);
    }
    expect(order).toEqual(["tools counts head", "menu counts head", "menu  head", "menu"]);
  });

  it("leaves more tools in place in a scope that names no branches", () => {
    expect(at(487, true).toolCount).toBe(2);
    expect(at(487, false).toolCount).toBe(8);
  });

  it("follows the interface font size", () => {
    expect(at(487 * 1.25, true, 20)).toEqual(at(487, true));
  });
});
