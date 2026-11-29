// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/rightPanelStore.ts @916b5cc. No right file panel in GOAT 2's thread view: opening a file there does nothing, and (wp8) the sidebar's PR-list click opens no panel (GOAT 2 threads carry no PRs yet).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { scopedThreadKey } from "@goat/client-runtime/environment";
import type { ScopedThreadRef } from "@goat/contracts";
import { createStore } from "zustand/vanilla";

type RightPanelSurface =
  | { id: string; kind: "terminal"; terminalIds: string[]; activeTerminalId: string }
  | { id: string; kind: "diff" };

type ThreadRightPanelState = {
  isOpen: boolean;
  activeSurfaceId: string | null;
  surfaces: RightPanelSurface[];
};

type RightPanelState = {
  byThreadKey: Record<string, ThreadRightPanelState>;
  openFile: (threadRef: ScopedThreadRef, path: string, line?: number | null) => void;
  /** The sidebar's PR-list click (v1 SidebarThreadRow): GOAT 2 threads carry no PRs yet, so no panel opens (wp8). */
  open: (threadRef: ScopedThreadRef, surface: string) => void;
  activateTerminal: (ref: ScopedThreadRef, surfaceId: string, terminalId: string) => void;
  activateSurface: (ref: ScopedThreadRef, surfaceId: string) => void;
};

const EMPTY_THREAD_STATE: ThreadRightPanelState = { isOpen: false, activeSurfaceId: null, surfaces: [] };

export function selectThreadRightPanelState(
  byThreadKey: RightPanelState["byThreadKey"],
  ref: ScopedThreadRef | null | undefined,
): ThreadRightPanelState {
  if (!ref) return EMPTY_THREAD_STATE;
  return byThreadKey[scopedThreadKey(ref)] ?? EMPTY_THREAD_STATE;
}

// P3-T adds the state used by the lifted terminal focus and reveal helpers to lane F's seam.
export const useRightPanelStore = createStore<RightPanelState>((set) => {
  const update = (ref: ScopedThreadRef, change: (panel: ThreadRightPanelState) => ThreadRightPanelState) =>
    set((state) => {
      const panel = selectThreadRightPanelState(state.byThreadKey, ref);
      const next = change(panel);
      return next === panel ? state : { byThreadKey: { ...state.byThreadKey, [scopedThreadKey(ref)]: next } };
    });
  return {
    byThreadKey: {},
    openFile: () => {},
    open: () => {},
    activateTerminal: (ref, surfaceId, terminalId) => update(ref, (panel) => {
      const surface = panel.surfaces.find((entry) => entry.id === surfaceId);
      if (surface?.kind !== "terminal" || !surface.terminalIds.includes(terminalId)) return panel;
      return {
        ...panel,
        activeSurfaceId: surfaceId,
        surfaces: panel.surfaces.map((entry) => entry === surface ? { ...surface, activeTerminalId: terminalId } : entry),
      };
    }),
    activateSurface: (ref, surfaceId) => update(ref, (panel) =>
      panel.surfaces.some((surface) => surface.id === surfaceId)
        ? { ...panel, isOpen: true, activeSurfaceId: surfaceId }
        : panel),
  };
});
