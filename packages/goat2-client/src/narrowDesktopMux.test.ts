import { describe, expect, it } from "vitest";
import { createMuxLayout, splitPane } from "./muxLayout.ts";
import { serializeMuxLayout } from "./muxLayoutCodec.ts";
import type { MuxLayoutState } from "./muxLayoutTree.ts";
import {
  NARROW_DESKTOP_MAX_PX,
  NARROW_DESKTOP_QUERY,
  PANE_SWITCHER_STRIP_PX,
  paneExtents,
  resolveNarrowDesktop,
  stepSwitcherPane,
} from "./narrowDesktopMux.ts";

function deepFreeze<T>(value: T): T {
  if (value && typeof value === "object") {
    for (const child of Object.values(value)) deepFreeze(child);
    Object.freeze(value);
  }
  return value;
}

const minSize = (kind: string) => (kind === "terminal" ? { width: 240, height: 140 } : { width: 320, height: 220 });

function threePanes(): MuxLayoutState {
  let layout = createMuxLayout();
  const first = layout.focusedPaneId;
  const a = splitPane(layout, first, "right", { kind: "terminal", binding: { mode: "linked" }, activeTerminalId: null, terminalIds: [] });
  layout = a.state;
  const b = splitPane(layout, layout.focusedPaneId, "right", { kind: "chat", threadKey: "t2", dockedTerminalOpen: false });
  return b.state;
}

describe("narrow desktop (< 880px)", () => {
  it("uses the 880px breakpoint and a 36px strip", () => {
    expect(NARROW_DESKTOP_MAX_PX).toBe(880);
    expect(PANE_SWITCHER_STRIP_PX).toBe(36);
  });

  it("computes pane extents from the split weights", () => {
    const layout = threePanes();
    const extents = paneExtents(layout.root, { width: 1200, height: 800 });
    const total = [...extents.values()].reduce((sum, rect) => sum + rect.width, 0);
    expect(extents.size).toBe(3);
    expect(Math.round(total)).toBe(1200);
  });

  it("keeps the split and a docked sidebar at 880px and wider", () => {
    const layout = threePanes();
    const view = resolveNarrowDesktop({ width: 1200, height: 800, layout, minSize });
    expect(view.sidebar).toBe("docked");
    expect(view.mode).toBe("split");
  });

  it("overlays the sidebar below 880px and keeps the split while every pane still fits", () => {
    const layout = createMuxLayout();
    const view = resolveNarrowDesktop({ width: 820, height: 800, layout, minSize });
    expect(view.sidebar).toBe("overlay");
    expect(view.mode).toBe("split");
  });

  it("switches to the strip below 880px when a pane drops under its minimum, showing the focused pane as i/N", () => {
    const layout = threePanes();
    const view = resolveNarrowDesktop({ width: 820, height: 800, layout, minSize });
    expect(view.mode).toBe("strip");
    expect(view.count).toBe(3);
    expect(view.paneIds[view.index - 1]).toBe(layout.focusedPaneId);
  });

  it("an explicit strip choice wins over the focused pane, and a stale one falls back", () => {
    const layout = threePanes();
    const target = layout.focusStack[layout.focusStack.length - 1] ?? layout.focusedPaneId;
    expect(resolveNarrowDesktop({ width: 820, height: 800, layout, minSize, stripPaneId: target }).visiblePaneId).toBe(target);
    expect(resolveNarrowDesktop({ width: 820, height: 800, layout, minSize, stripPaneId: "nope" }).visiblePaneId).toBe(layout.focusedPaneId);
  });

  it("is non-destructive: collapsing to 820px and widening to 1200px leaves the layout bit for bit", () => {
    const layout = deepFreeze(threePanes());
    const before = serializeMuxLayout(layout);
    const narrow = resolveNarrowDesktop({ width: 820, height: 800, layout, minSize });
    stepSwitcherPane(narrow.paneIds, narrow.visiblePaneId, 1);
    const wide = resolveNarrowDesktop({ width: 1200, height: 800, layout, minSize });
    expect(wide.mode).toBe("split");
    expect(serializeMuxLayout(layout)).toBe(before);
  });

  it("decides narrow mode by the window width when given, the pane sizes by the stage", () => {
    const layout = threePanes();
    const view = resolveNarrowDesktop({ width: 700, height: 800, viewportWidth: 1000, layout, minSize });
    expect(view.sidebar).toBe("docked");
    expect(view.mode).toBe("split");
    expect(NARROW_DESKTOP_QUERY).toBe("(max-width: 879px)");
  });

  it("steps through panes with wrap-around", () => {
    expect(stepSwitcherPane(["a", "b", "c"], "c", 1)).toBe("a");
    expect(stepSwitcherPane(["a", "b", "c"], "a", -1)).toBe("c");
    expect(stepSwitcherPane(["a"], "x", 1)).toBe("a");
  });
});
