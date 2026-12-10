import { describe, expect, it } from "vitest";
import { canSplitPane, edgeBandFraction, hitTestZone, MUX_ZONE_HYSTERESIS_PX, stageMaxPanes, zonePreviewRect } from "./dropGeometry.ts";

const pane = { left: 100, top: 50, width: 800, height: 600 };

describe("5-zone hit test", () => {
  it("uses an edge band of min(0.25, max(0.20, 44 / extent))", () => {
    expect(edgeBandFraction(100)).toBe(0.25);
    expect(edgeBandFraction(200)).toBeCloseTo(0.22);
    expect(edgeBandFraction(1000)).toBe(0.2);
  });

  it("maps edges, the center and the outside", () => {
    // Bands: 160px left/right (0.2 * 800), 120px top/bottom (0.2 * 600).
    expect(hitTestZone(pane, 150, 350)).toBe("left");
    expect(hitTestZone(pane, 880, 350)).toBe("right");
    expect(hitTestZone(pane, 500, 80)).toBe("top");
    expect(hitTestZone(pane, 500, 640)).toBe("bottom");
    expect(hitTestZone(pane, 500, 350)).toBe("center");
    expect(hitTestZone(pane, 99, 350)).toBeNull();
    expect(hitTestZone(pane, 500, 651)).toBeNull();
    // A corner takes the nearer edge.
    expect(hitTestZone(pane, 110, 140)).toBe("left");
    expect(hitTestZone(pane, 200, 60)).toBe("top");
  });

  it("keeps the previous zone until the pointer crosses its boundary by 16px", () => {
    expect(MUX_ZONE_HYSTERESIS_PX).toBe(16);
    const boundary = 100 + 160;
    expect(hitTestZone(pane, boundary + 10, 350, "left")).toBe("left");
    expect(hitTestZone(pane, boundary + 16, 350, "left")).toBe("left");
    expect(hitTestZone(pane, boundary + 17, 350, "left")).toBe("center");
    expect(hitTestZone(pane, boundary - 10, 350, "center")).toBe("center");
    expect(hitTestZone(pane, boundary - 17, 350, "center")).toBe("left");
    expect(hitTestZone(pane, boundary - 10, 350, null)).toBe("left");
  });
});

describe("stage limits", () => {
  it("fits min(6, floor(W/320) * floor(H/200)) panes and never less than one", () => {
    expect(stageMaxPanes(1280, 800)).toBe(6);
    expect(stageMaxPanes(640, 400)).toBe(4);
    expect(stageMaxPanes(960, 300)).toBe(3);
    expect(stageMaxPanes(300, 150)).toBe(1);
  });

  it("refuses a split that leaves a chat under 320x220 or a terminal under 240x140", () => {
    expect(canSplitPane({ left: 0, top: 0, width: 640, height: 400 }, "right", "chat", "chat")).toBe(true);
    expect(canSplitPane({ left: 0, top: 0, width: 600, height: 400 }, "right", "chat", "chat")).toBe(false);
    expect(canSplitPane({ left: 0, top: 0, width: 480, height: 300 }, "left", "terminal", "terminal")).toBe(true);
    expect(canSplitPane({ left: 0, top: 0, width: 480, height: 300 }, "left", "terminal", "chat")).toBe(false);
    expect(canSplitPane({ left: 0, top: 0, width: 400, height: 440 }, "bottom", "chat", "chat")).toBe(true);
    expect(canSplitPane({ left: 0, top: 0, width: 400, height: 430 }, "bottom", "chat", "chat")).toBe(false);
    expect(canSplitPane({ left: 0, top: 0, width: 320, height: 220 }, "center", "terminal", "chat")).toBe(true);
  });

  it("previews half the pane for an edge and the whole pane for the center", () => {
    expect(zonePreviewRect(pane, "right")).toEqual({ left: 500, top: 50, width: 400, height: 600 });
    expect(zonePreviewRect(pane, "center")).toBe(pane);
  });
});

