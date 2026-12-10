// Narrow desktop windows (Part 7 MUX-4). Below 880px the sidebar overlays the well (Cmd+B), and when the active split
// tree no longer gives every pane its minimum size, a 36px Pane Switcher Strip shows one pane at a time (i/N). Nothing
// here returns or edits a layout: the split tree, its weights and pane ids stay exactly as they were, so widening the
// window back shows the same split bit for bit.
import { collectPanes, findPane, type MuxLayoutState, type MuxNode } from "./muxLayoutTree.ts";

export const NARROW_DESKTOP_MAX_PX = 880;
export const PANE_SWITCHER_STRIP_PX = 36;

export interface PaneExtent {
  readonly width: number;
  readonly height: number;
}

export interface NarrowDesktopInput {
  /** The stage's size, which the panes share. */
  readonly width: number;
  readonly height: number;
  /** The window's width, which decides narrow mode; defaults to the stage width. */
  readonly viewportWidth?: number;
  readonly layout: MuxLayoutState;
  /** Minimum size of a pane by content kind ("chat", "terminal", "launcher"). */
  readonly minSize: (kind: string) => PaneExtent;
  /** The pane the person picked in the strip; a stale id falls back to the focused pane. */
  readonly stripPaneId?: string | null;
}

export interface NarrowDesktopView {
  readonly sidebar: "docked" | "overlay";
  readonly mode: "split" | "strip";
  readonly paneIds: readonly string[];
  readonly visiblePaneId: string;
  /** 1-based position of the visible pane, for the strip's i/N. */
  readonly index: number;
  readonly count: number;
}

/** Each pane's size from the split weights (dividers ignored). */
export function paneExtents(root: MuxNode, size: PaneExtent): Map<string, PaneExtent> {
  const out = new Map<string, PaneExtent>();
  const walk = (node: MuxNode, width: number, height: number) => {
    if (node.type === "pane") {
      out.set(node.id, { width, height });
      return;
    }
    const [a, b] = node.weights;
    const total = a + b > 0 ? a + b : 100;
    if (node.direction === "horizontal") {
      walk(node.children[0], (width * a) / total, height);
      walk(node.children[1], (width * b) / total, height);
    } else {
      walk(node.children[0], width, (height * a) / total);
      walk(node.children[1], width, (height * b) / total);
    }
  };
  walk(root, size.width, size.height);
  return out;
}

export function isNarrowDesktop(width: number): boolean {
  return width < NARROW_DESKTOP_MAX_PX;
}

/** The media query of a narrow desktop window, for the sidebar's overlay mode. */
export const NARROW_DESKTOP_QUERY = "(max-width: " + (NARROW_DESKTOP_MAX_PX - 1) + "px)";

export function resolveNarrowDesktop(input: NarrowDesktopInput): NarrowDesktopView {
  const panes = collectPanes(input.layout.root);
  const paneIds = panes.map((pane) => pane.id);
  const narrow = isNarrowDesktop(input.viewportWidth ?? input.width);
  const extents = paneExtents(input.layout.root, { width: input.width, height: Math.max(0, input.height - PANE_SWITCHER_STRIP_PX) });
  const tooSmall = panes.some((pane) => {
    const extent = extents.get(pane.id);
    const min = input.minSize(pane.content.kind);
    return extent !== undefined && (extent.width < min.width || extent.height < min.height);
  });
  const mode = narrow && panes.length > 1 && tooSmall ? "strip" : "split";
  const picked = input.stripPaneId && findPane(input.layout.root, input.stripPaneId) ? input.stripPaneId : null;
  const focused = findPane(input.layout.root, input.layout.focusedPaneId) ? input.layout.focusedPaneId : (paneIds[0] ?? input.layout.focusedPaneId);
  const visiblePaneId = picked ?? focused;
  return {
    sidebar: narrow ? "overlay" : "docked",
    mode,
    paneIds,
    visiblePaneId,
    index: Math.max(0, paneIds.indexOf(visiblePaneId)) + 1,
    count: paneIds.length,
  };
}

export function stepSwitcherPane(paneIds: readonly string[], currentId: string, delta: number): string {
  if (paneIds.length === 0) return currentId;
  const index = paneIds.indexOf(currentId);
  if (index < 0) return paneIds[0] ?? currentId;
  const next = (((index + delta) % paneIds.length) + paneIds.length) % paneIds.length;
  return paneIds[next] ?? currentId;
}
