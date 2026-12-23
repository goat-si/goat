import { describe, expect, it } from "vitest";
import { createMuxLayout, focusPane, splitPane, updateSplitWeights } from "./muxLayout.ts";
import { adjacentPaneId } from "./muxLayoutNeighbors.ts";
import type { MuxLayoutState, MuxPaneContent } from "./muxLayoutTree.ts";

const chat = (threadKey: string): MuxPaneContent => ({ kind: "chat", threadKey, dockedTerminalOpen: false });

/** a | b over c: one column on the left, two rows on the right. */
function columnAndRows(): { state: MuxLayoutState; a: string; b: string; c: string } {
  const base = createMuxLayout(chat("a"));
  const right = splitPane(base, base.focusedPaneId, "right", chat("b"));
  const below = splitPane(right.state, right.paneId as string, "bottom", chat("c"));
  return { state: below.state, a: base.focusedPaneId, b: right.paneId as string, c: below.paneId as string };
}

describe("adjacentPaneId", () => {
  it("walks the visible geometry in all four directions and stops at the edges", () => {
    const { state, a, b, c } = columnAndRows();
    expect(adjacentPaneId(state, b, "left")).toBe(a);
    expect(adjacentPaneId(state, c, "left")).toBe(a);
    expect(adjacentPaneId(state, b, "down")).toBe(c);
    expect(adjacentPaneId(state, c, "up")).toBe(b);
    for (const direction of ["left", "up", "down"] as const) expect(adjacentPaneId(state, a, direction)).toBeNull();
    expect(adjacentPaneId(state, b, "right")).toBeNull();
    expect(adjacentPaneId(state, "missing", "left")).toBeNull();
  });

  it("returns to the pane focused last when several share the edge", () => {
    const { state, a, b, c } = columnAndRows();
    expect(adjacentPaneId(focusPane(focusPane(state, c), a), a, "right")).toBe(c);
    expect(adjacentPaneId(focusPane(focusPane(state, b), a), a, "right")).toBe(b);
  });

  it("prefers the longest shared edge when no candidate was focused, whatever the weights", () => {
    const { state, a, b, c } = columnAndRows();
    const inner = state.root.type === "split" && state.root.children[1].type === "split" ? state.root.children[1].id : "";
    const unseen = { ...updateSplitWeights(state, inner, [30, 70]), focusStack: [a], focusedPaneId: a };
    expect(adjacentPaneId(unseen, a, "right")).toBe(c);
    expect(adjacentPaneId({ ...updateSplitWeights(state, inner, [70, 30]), focusStack: [a], focusedPaneId: a }, a, "right")).toBe(b);
  });
});
