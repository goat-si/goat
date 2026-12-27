// The zoom level of each open artifact tab, kept while its viewer unmounts (another tab, another version, a chip clicked
// again). One level per tab: the panel's thread, the artifact's machine and the artifact name it. Small enough for the
// entry chunk (ui-state/panelZoom.ts steps it from the keyboard).
import { useSyncExternalStore } from "react";

export type ZoomDirection = "in" | "out" | "reset";

/** Stops for everything read as a page: HTML, Markdown, charts, code, changes. */
const DOCUMENT_ZOOM_STEPS = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2] as const;
/** Stops of the SVG and Mermaid canvas. */
const CANVAS_ZOOM_STEPS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4] as const;

/** The next stop in a direction (a level between stops moves to the nearest stop that way), or 100% on reset. */
function zoomStep(steps: readonly number[], current: number, direction: ZoomDirection): number {
  if (direction === "reset") return 1;
  if (direction === "in") return steps.find((step) => step > current + 1e-9) ?? steps.at(-1) ?? current;
  return steps.findLast((step) => step < current - 1e-9) ?? steps[0] ?? current;
}

/** What a page shows of a level: a drawing goes further than its source or its changes do. */
export function documentZoom(level: number): number {
  return Math.min(DOCUMENT_ZOOM_STEPS[DOCUMENT_ZOOM_STEPS.length - 1] ?? 2, Math.max(DOCUMENT_ZOOM_STEPS[0], level));
}

/** `resets` counts the resets, so a drawing that was moved goes back to its place with its size. */
interface ArtifactZoom { readonly level: number; readonly resets: number }
const UNTOUCHED: ArtifactZoom = { level: 1, resets: 0 };
export function artifactZoomKey(panelId: string, machineId: string, artifactId: string): string {
  return JSON.stringify([panelId, machineId, artifactId]);
}

const zooms = new Map<string, ArtifactZoom>();
const listeners = new Set<() => void>();

/** The levels of this window's artifact tabs by artifactZoomKey. */
export const artifactZooms = {
  read: (key: string): ArtifactZoom => zooms.get(key) ?? UNTOUCHED,
  /** Moves a tab's level one stop, on the canvas' stops or a page's. */
  step(key: string, direction: ZoomDirection, canvas: boolean): void {
    const current = artifactZooms.read(key);
    const level = canvas
      ? zoomStep(CANVAS_ZOOM_STEPS, current.level, direction)
      : zoomStep(DOCUMENT_ZOOM_STEPS, documentZoom(current.level), direction);
    if (level === current.level && direction !== "reset") return;
    zooms.set(key, { level, resets: current.resets + (direction === "reset" ? 1 : 0) });
    for (const listener of listeners) listener();
  },
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  },
};

export function useArtifactZoom(key: string): ArtifactZoom {
  const read = () => artifactZooms.read(key);
  return useSyncExternalStore(artifactZooms.subscribe, read, read);
}
