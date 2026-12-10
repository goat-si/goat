import { describe, expect, it } from "vitest";
import { createMuxLayout, splitPane, toggleMaximizePane } from "@goat2/client";
import {
  DEFAULT_SIDEBAR_SPLIT,
  dragSidebarSplit,
  parseSidebarSplit,
  serializeSidebarSplit,
  sidebarSplitHeight,
  TERMINALS_FOLDED_HEIGHT,
  type SidebarSplitState,
} from "./sidebarSplit.ts";
import { shouldUnzoomForDragHover, zoomPill } from "./zoom.ts";
import { soloPaneId } from "./narrowStage.ts";
import { matchMuxShortcut, muxShortcutLabel } from "./muxShortcuts.ts";

describe("SidebarSplit snap-fold", () => {
  it("folds below 76px and unfolds from 96px (20px hysteresis), at least 112px when open", () => {
    let state: SidebarSplitState = { folded: false, openHeight: 200 };
    const heights: number[] = [];
    for (const raw of [180, 120, 100, 80, 76, 75, 80, 95, 96, 140]) {
      state = dragSidebarSplit(state, raw, 600);
      heights.push(sidebarSplitHeight(state));
    }
    expect(heights).toEqual([180, 120, 112, 112, 112, TERMINALS_FOLDED_HEIGHT, 28, 28, 112, 140]);
  });

  it("caps the open height at the room the sidebar has and persists the state", () => {
    expect(dragSidebarSplit({ folded: false, openHeight: 200 }, 900, 400).openHeight).toBe(400);
    const state = { folded: true, openHeight: 260 };
    expect(parseSidebarSplit(serializeSidebarSplit(state))).toEqual(state);
    expect(parseSidebarSplit("{bad")).toBe(DEFAULT_SIDEBAR_SPLIT);
    expect(parseSidebarSplit(JSON.stringify({ folded: false, openHeight: 10 }))).toEqual({ folded: false, openHeight: 112 });
  });
});

describe("zoomed pane", () => {
  it("names the zoomed slot and hides only its siblings", () => {
    const base = createMuxLayout();
    const two = splitPane(base, base.focusedPaneId, "right", { kind: "launcher" }).state;
    const three = splitPane(two, two.focusedPaneId, "bottom", { kind: "launcher" }).state;
    expect(zoomPill(three)).toBeNull();
    const zoomed = toggleMaximizePane(three, three.focusedPaneId);
    expect(zoomPill(zoomed)).toEqual({ index: 3, total: 3 });
    // The zoomed pane is the only one shown, whatever the narrow strip would pick.
    expect(soloPaneId(zoomed, null)).toBe(three.focusedPaneId);
    expect(soloPaneId(zoomed, { sidebar: "overlay", mode: "strip", paneIds: [base.focusedPaneId], visiblePaneId: base.focusedPaneId, index: 1, count: 3 })).toBe(three.focusedPaneId);
    expect(soloPaneId(three, null)).toBeNull();
  });

  it("unzooms after a drag hovers the stage for 300ms", () => {
    expect(shouldUnzoomForDragHover(null, 1000)).toBe(false);
    expect(shouldUnzoomForDragHover(1000, 1299)).toBe(false);
    expect(shouldUnzoomForDragHover(1000, 1300)).toBe(true);
  });
});

describe("multiplexer shortcuts", () => {
  const key = (code: string, mods: Partial<Record<"metaKey" | "ctrlKey" | "altKey" | "shiftKey", boolean>> = {}) =>
    ({ code, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...mods });
  it("matches on macOS with Cmd and elsewhere with Ctrl", () => {
    expect(matchMuxShortcut(key("KeyT", { metaKey: true, altKey: true }), "MacIntel")).toBe("quickTerminal");
    expect(matchMuxShortcut(key("KeyT", { ctrlKey: true, altKey: true }), "Linux x86_64")).toBe("quickTerminal");
    expect(matchMuxShortcut(key("KeyT", { ctrlKey: true, altKey: true }), "MacIntel")).toBeNull();
    expect(matchMuxShortcut(key("Enter", { metaKey: true, shiftKey: true }), "MacIntel")).toBe("zoom");
    expect(matchMuxShortcut(key("KeyW", { metaKey: true }), "MacIntel")).toBe("closePane");
    expect(matchMuxShortcut(key("KeyW", { metaKey: true, altKey: true }), "MacIntel")).toBe("dissolveSpace");
    expect(matchMuxShortcut(key("KeyW", { metaKey: true, altKey: true, shiftKey: true }), "MacIntel")).toBe("dissolveAllSpaces");
    expect(matchMuxShortcut(key("Equal", { metaKey: true, shiftKey: true }), "MacIntel")).toBe("equalize");
    expect(matchMuxShortcut({ ...key("KeyT", { metaKey: true, altKey: true }), repeat: true }, "MacIntel")).toBeNull();
    expect(muxShortcutLabel("zoom", "MacIntel")).toBe("\u2318\u21e7\u21a9");
    expect(muxShortcutLabel("quickTerminal", "Win32")).toBe("Ctrl+Alt+T");
  });
});

