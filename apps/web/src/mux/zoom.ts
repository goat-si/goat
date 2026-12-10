// Zoomed pane (Part 7 P1-26, MUX-2; Cmd+Shift+Enter): one pane fills the stage while its siblings stay mounted
// (display: none + inert), so their scroll, drafts and terminals keep their state. The zoom is the MUX-1 layout's
// maximizedPaneId: focusing a sibling clears it, and so does a drag hovering the stage for 300ms. Pure.
import type { MuxLayoutState, MuxNode } from "@goat2/client";

export const ZOOM_DRAG_HOVER_UNZOOM_MS = 300;

function paneIds(node: MuxNode): string[] {
  return node.type === "pane" ? [node.id] : [...paneIds(node.children[0]), ...paneIds(node.children[1])];
}

/** "Zoomed (index/total)": the zoomed pane's reading-order slot, or null when nothing is zoomed. */
export function zoomPill(layout: MuxLayoutState): { readonly index: number; readonly total: number } | null {
  if (layout.maximizedPaneId === null) return null;
  const ids = paneIds(layout.root);
  const index = ids.indexOf(layout.maximizedPaneId);
  return index < 0 || ids.length < 2 ? null : { index: index + 1, total: ids.length };
}

/** Whether a pane is hidden by the zoom (it stays mounted; the stage hides it and makes it inert). */
export function hiddenByZoom(layout: MuxLayoutState, paneId: string): boolean {
  return layout.maximizedPaneId !== null && layout.maximizedPaneId !== paneId;
}

export function shouldUnzoomForDragHover(hoverStartedAt: number | null, now: number): boolean {
  return hoverStartedAt !== null && now - hoverStartedAt >= ZOOM_DRAG_HOVER_UNZOOM_MS;
}

