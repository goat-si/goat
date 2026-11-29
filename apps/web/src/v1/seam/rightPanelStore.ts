// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/rightPanelStore.ts @916b5cc. No right file panel in GOAT 2's thread view: opening a file there does nothing, and (wp8) the sidebar's PR-list click opens no panel (GOAT 2 threads carry no PRs yet).
// P3-T wp5b: the side-chat surface (v1 singletonSurface "side-chat", rightPanelStore.ts:89, 230-231) with v1's open / toggle /
// close (rightPanelStore.ts:625-634, 1007-1013, 1028-1043) and selectors (1174-1198), until P3-W's tab frame adopts this state.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { scopedThreadKey } from "@goat/client-runtime/environment";
import type { ScopedThreadRef } from "@goat/contracts";
import { createStore } from "zustand/vanilla";

type RightPanelSurface =
  | { id: string; kind: "terminal"; terminalIds: string[]; activeTerminalId: string }
  | { id: string; kind: "diff" }
  | { id: "side-chat"; kind: "side-chat" };

/** Surface kinds this seam can open (v1 RIGHT_PANEL_KINDS); others wait for their lanes. */
const OPENABLE_KINDS = new Set(["side-chat"]);

type ThreadRightPanelState = {
  isOpen: boolean;
  activeSurfaceId: string | null;
  surfaces: RightPanelSurface[];
};

type RightPanelState = {
  byThreadKey: Record<string, ThreadRightPanelState>;
  openFile: (threadRef: ScopedThreadRef, path: string, line?: number | null) => void;
  /** v1 open: shows the kind's surface. Only "side-chat" opens here; the sidebar's PR-list click (v1 SidebarThreadRow)
   * opens no panel, as GOAT 2 threads carry no PRs yet (wp8). */
  open: (threadRef: ScopedThreadRef, surface: string) => void;
  /** v1 toggle: hides the panel when the kind is the active surface, else opens it. */
  toggle: (threadRef: ScopedThreadRef, surface: string) => void;
  close: (threadRef: ScopedThreadRef) => void;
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

/** v1 rightPanelStore.ts:1174-1181. */
export function selectActiveRightPanel(
  byThreadKey: RightPanelState["byThreadKey"],
  ref: ScopedThreadRef | null | undefined,
): RightPanelSurface["kind"] | null {
  return selectActiveRightPanelSurface(byThreadKey, ref)?.kind ?? null;
}

/** v1 rightPanelStore.ts:1183-1198. */
export function selectActiveRightPanelSurface(
  byThreadKey: RightPanelState["byThreadKey"],
  ref: ScopedThreadRef | null | undefined,
): RightPanelSurface | null {
  const state = selectThreadRightPanelState(byThreadKey, ref);
  if (!state.isOpen) return null;
  return state.surfaces.find((surface) => surface.id === state.activeSurfaceId) ?? null;
}

/** v1 upsertSurface for a singleton kind: add it once, make it active and show the panel. */
function showSingleton(panel: ThreadRightPanelState, kind: string): ThreadRightPanelState {
  if (kind !== "side-chat") return panel;
  const surfaces = panel.surfaces.some((surface) => surface.id === kind)
    ? panel.surfaces
    : [...panel.surfaces, { id: "side-chat", kind: "side-chat" } as const];
  if (panel.isOpen && panel.activeSurfaceId === kind && surfaces === panel.surfaces) return panel;
  return { ...panel, isOpen: true, activeSurfaceId: kind, surfaces };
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
    open: (ref, kind) => {
      if (OPENABLE_KINDS.has(kind)) update(ref, (panel) => showSingleton(panel, kind));
    },
    toggle: (ref, kind) => {
      if (!OPENABLE_KINDS.has(kind)) return;
      update(ref, (panel) => {
        const active = panel.surfaces.find((surface) => surface.id === panel.activeSurfaceId);
        if (panel.isOpen && active?.kind === kind) return { ...panel, isOpen: false };
        return showSingleton(panel, kind);
      });
    },
    close: (ref) => update(ref, (panel) => (panel.isOpen ? { ...panel, isOpen: false } : panel)),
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
