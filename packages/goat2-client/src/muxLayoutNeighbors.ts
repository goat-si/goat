// Directional pane neighbours of a multiplexer layout: what Cmd+Option+arrow focuses and Cmd+Option+Shift+arrow swaps with.
// Panes are placed on a unit square from the split weights, so the answer matches what the person sees. Pure.
import { findPane, type MuxLayoutState, type MuxNode } from "./muxLayoutTree.ts";

export type MuxPaneDirection = "left" | "right" | "up" | "down";

interface PaneBox {
  readonly id: string;
  readonly left: number;
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
}

const EPSILON = 1e-6;

function placePanes(node: MuxNode, box: Omit<PaneBox, "id">, out: PaneBox[]): PaneBox[] {
  if (node.type === "pane") {
    out.push({ id: node.id, ...box });
    return out;
  }
  const share = node.weights[0] / (node.weights[0] + node.weights[1]);
  if (node.direction === "horizontal") {
    const seam = box.left + (box.right - box.left) * share;
    placePanes(node.children[0], { ...box, right: seam }, out);
    placePanes(node.children[1], { ...box, left: seam }, out);
  } else {
    const seam = box.top + (box.bottom - box.top) * share;
    placePanes(node.children[0], { ...box, bottom: seam }, out);
    placePanes(node.children[1], { ...box, top: seam }, out);
  }
  return out;
}

function touches(from: PaneBox, to: PaneBox, direction: MuxPaneDirection): boolean {
  switch (direction) {
    case "left": return Math.abs(to.right - from.left) < EPSILON;
    case "right": return Math.abs(to.left - from.right) < EPSILON;
    case "up": return Math.abs(to.bottom - from.top) < EPSILON;
    case "down": return Math.abs(to.top - from.bottom) < EPSILON;
  }
}

function sharedEdge(from: PaneBox, to: PaneBox, direction: MuxPaneDirection): number {
  return direction === "left" || direction === "right"
    ? Math.min(from.bottom, to.bottom) - Math.max(from.top, to.top)
    : Math.min(from.right, to.right) - Math.max(from.left, to.left);
}

/**
 * The pane that shares an edge with `paneId` on that side, or null at the edge of the layout. When several panes touch
 * it, the one focused last wins, then the one sharing the longest edge, then reading order.
 */
export function adjacentPaneId(state: MuxLayoutState, paneId: string, direction: MuxPaneDirection): string | null {
  if (!findPane(state.root, paneId)) return null;
  const boxes = placePanes(state.root, { left: 0, top: 0, right: 1, bottom: 1 }, []);
  const from = boxes.find((box) => box.id === paneId) as PaneBox;
  const recency = (id: string) => {
    const index = state.focusStack.indexOf(id);
    return index < 0 ? Number.POSITIVE_INFINITY : index;
  };
  let best: { readonly id: string; readonly rank: number; readonly edge: number } | null = null;
  for (const box of boxes) {
    const edge = sharedEdge(from, box, direction);
    if (box.id === paneId || edge <= EPSILON || !touches(from, box, direction)) continue;
    const rank = recency(box.id);
    if (best === null || rank < best.rank || (rank === best.rank && edge > best.edge + EPSILON)) best = { id: box.id, rank, edge };
  }
  return best?.id ?? null;
}
