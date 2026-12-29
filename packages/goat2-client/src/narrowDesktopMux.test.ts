import { describe, expect, it } from "vitest";
import { createMuxLayout, splitPane } from "./muxLayout.ts";
import { serializeMuxLayout } from "./muxLayoutCodec.ts";
import type { MuxLayoutState } from "./muxLayoutTree.ts";
import {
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

describe("narrow desktop", () => {
  it("is non-destructive: collapsing to 820px and widening to 1200px leaves the layout bit for bit", () => {
    const layout = deepFreeze(threePanes());
    const before = serializeMuxLayout(layout);
    const narrow = resolveNarrowDesktop({ width: 820, height: 800, layout, minSize });
    stepSwitcherPane(narrow.paneIds, narrow.visiblePaneId, 1);
    expect(narrow.mode).toBe("strip");
    expect(narrow.paneIds[narrow.index - 1]).toBe(layout.focusedPaneId);
    const wide = resolveNarrowDesktop({ width: 1200, height: 800, layout, minSize });
    expect(wide.mode).toBe("split");
    expect(serializeMuxLayout(layout)).toBe(before);
  });
});
