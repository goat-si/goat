// GOAT View Multiplexer drag geometry (Part 7 P1-26, MUX-2): the 5-zone hit test over one pane, its 16px hysteresis,
// the stage's pane cap and the minimum pane sizes. Pure: rects and points in CSS pixels.
import type { MuxDropZone, MuxEdgeZone } from "@goat2/client";

export const MUX_ZONE_HYSTERESIS_PX = 16;
export const MUX_MAX_STAGE_PANES = 6;
export const MUX_PANE_MIN = {
  chat: { width: 320, height: 220 },
  terminal: { width: 240, height: 140 },
} as const;
export type MuxPaneKind = keyof typeof MUX_PANE_MIN;

export interface MuxRect {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

export function edgeBandFraction(extent: number): number {
  if (!(extent > 0)) return 0.25;
  return Math.min(0.25, Math.max(0.2, 44 / extent));
}

/** How many panes the stage fits: min(6, floor(W / 320) * floor(H / 200)), never below 1. */
export function stageMaxPanes(width: number, height: number): number {
  const fit = Math.floor(Math.max(0, width) / 320) * Math.floor(Math.max(0, height) / 200);
  return Math.max(1, Math.min(MUX_MAX_STAGE_PANES, fit));
}

function edgeDistances(rect: MuxRect, x: number, y: number): Record<MuxEdgeZone, number> {
  return { left: x - rect.left, right: rect.left + rect.width - x, top: y - rect.top, bottom: rect.top + rect.height - y };
}

function bandPx(rect: MuxRect, zone: MuxEdgeZone): number {
  return zone === "left" || zone === "right" ? edgeBandFraction(rect.width) * rect.width : edgeBandFraction(rect.height) * rect.height;
}

const EDGES: readonly MuxEdgeZone[] = ["left", "right", "top", "bottom"];

/** Keep the previous zone within the same pane until the pointer clears
 * the boundary by the hysteresis margin to prevent flicker. */
export function hitTestZone(rect: MuxRect, x: number, y: number, previous: MuxDropZone | null = null): MuxDropZone | null {
  if (rect.width <= 0 || rect.height <= 0) return null;
  const u = (x - rect.left) / rect.width;
  const v = (y - rect.top) / rect.height;
  if (u < 0 || u > 1 || v < 0 || v > 1) return null;
  const distance = edgeDistances(rect, x, y);
  const h = MUX_ZONE_HYSTERESIS_PX;
  if (previous !== null && previous !== "center" && distance[previous] <= bandPx(rect, previous) + h) return previous;
  // From the center an edge takes over only 16px inside its band; with no previous zone the plain band applies.
  const slack = previous === "center" ? h : 0;
  let best: MuxEdgeZone | null = null;
  for (const zone of EDGES) {
    if (distance[zone] >= bandPx(rect, zone) - slack) continue;
    if (best === null || distance[zone] < distance[best]) best = zone;
  }
  return best ?? "center";
}

export function canSplitPane(rect: MuxRect, zone: MuxDropZone, targetKind: MuxPaneKind, incomingKind: MuxPaneKind): boolean {
  const target = MUX_PANE_MIN[targetKind];
  const incoming = MUX_PANE_MIN[incomingKind];
  if (zone === "center") return rect.width >= incoming.width && rect.height >= incoming.height;
  const horizontal = zone === "left" || zone === "right";
  const width = horizontal ? rect.width / 2 : rect.width;
  const height = horizontal ? rect.height : rect.height / 2;
  return width >= Math.max(target.width, incoming.width) && height >= Math.max(target.height, incoming.height);
}

export function zonePreviewRect(rect: MuxRect, zone: MuxDropZone): MuxRect {
  switch (zone) {
    case "left": return { ...rect, width: rect.width / 2 };
    case "right": return { ...rect, left: rect.left + rect.width / 2, width: rect.width / 2 };
    case "top": return { ...rect, height: rect.height / 2 };
    case "bottom": return { ...rect, top: rect.top + rect.height / 2, height: rect.height / 2 };
    default: return rect;
  }
}

