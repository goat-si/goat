import { describe, expect, it } from "vitest";
import { gridControl, showFitPill } from "./fitPill.ts";

describe("multi-viewer Fit pill", () => {
  it("trusts the host's leadership flag first", () => {
    expect(gridControl({ leads: false })).toBe("elsewhere");
    expect(gridControl({ leads: true, sharedGrid: { cols: 40, rows: 10 }, localGrid: { cols: 200, rows: 50 } })).toBe("here");
  });

  it("without the flag, a shared grid clearly smaller than this pane's fit means another viewer sized it", () => {
    expect(gridControl({ sharedGrid: { cols: 80, rows: 24 }, localGrid: { cols: 160, rows: 48 } })).toBe("elsewhere");
    expect(gridControl({ sharedGrid: { cols: 159, rows: 48 }, localGrid: { cols: 160, rows: 48 } })).toBe("here");
    expect(gridControl({ sharedGrid: { cols: 200, rows: 60 }, localGrid: { cols: 160, rows: 48 } })).toBe("here");
    expect(gridControl({ sharedGrid: null, localGrid: { cols: 160, rows: 48 } })).toBe("unknown");
    expect(gridControl({})).toBe("unknown");
  });

  it("shows only on a live terminal another client sizes", () => {
    expect(showFitPill("elsewhere", true)).toBe(true);
    expect(showFitPill("elsewhere", false)).toBe(false);
    expect(showFitPill("unknown", true)).toBe(false);
  });
});
