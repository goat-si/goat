// Narrow desktop windows (Part 7 MUX-4): the stage's size and the window width, read from the DOM on window resize, and
// the pane the Pane Switcher Strip shows. The strip only hides panes (display: none + inert, as the zoom does); it never
// writes the Space's split tree, so widening the window shows the same split, weights and pane ids.
import { useSyncExternalStore } from "react";
import { resolveNarrowDesktop, type MuxLayoutState, type NarrowDesktopView } from "@goat2/client";
import { MUX_PANE_MIN } from "./dropGeometry.ts";

export interface StageViewport {
  readonly width: number;
  readonly height: number;
  readonly viewportWidth: number;
}

function subscribeResize(listener: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  window.addEventListener("resize", listener);
  return () => window.removeEventListener("resize", listener);
}

function readViewport(stage: HTMLElement | null): string {
  if (stage === null || typeof window === "undefined") return "";
  const box = stage.getBoundingClientRect();
  return Math.round(box.width) + "x" + Math.round(box.height) + "x" + Math.round(window.innerWidth);
}

export function parseStageViewport(snapshot: string): StageViewport | null {
  const [width, height, viewportWidth] = snapshot.split("x").map(Number);
  if (width === undefined || height === undefined || viewportWidth === undefined || [width, height, viewportWidth].some((n) => !Number.isFinite(n))) return null;
  return { width, height, viewportWidth };
}

/** The stage's size and the window width; a string snapshot so React sees a stable value between resizes. */
export function useStageViewport(stage: HTMLElement | null): StageViewport | null {
  const snapshot = useSyncExternalStore(subscribeResize, () => readViewport(stage), () => "");
  return parseStageViewport(snapshot);
}

export function minPaneSize(kind: string): { readonly width: number; readonly height: number } {
  return kind === "terminal" ? MUX_PANE_MIN.terminal : MUX_PANE_MIN.chat;
}

/** The narrow view of a Space, or null for the single view or before the stage has a size. */
export function narrowStageView(layout: MuxLayoutState | null, viewport: StageViewport | null): NarrowDesktopView | null {
  if (layout === null || viewport === null || viewport.width <= 0) return null;
  return resolveNarrowDesktop({ ...viewport, layout, minSize: minPaneSize });
}

/** The one pane left visible: the zoomed pane, else the strip's pane, else none (every pane shows). */
export function soloPaneId(layout: MuxLayoutState, view: NarrowDesktopView | null): string | null {
  if (layout.maximizedPaneId !== null) return layout.maximizedPaneId;
  return view?.mode === "strip" ? view.visiblePaneId : null;
}
