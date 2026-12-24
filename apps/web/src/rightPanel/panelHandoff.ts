// A right panel tab handed from a desktop popout to the main window, as text inside the deep link that opens its thread.
// Each window keeps its own panel store in memory, and the link waits for a main window that is still loading.
import type { ScopedThreadRef } from "@goat2/contracts";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { migratePersistedRightPanelState, selectThreadRightPanelState, useRightPanelStore, type RightPanelSurface } from "../rightPanelStore.ts";

/** The tab this window just opened for the thread; null when it has none. */
export function encodePanelTab(ref: ScopedThreadRef): string | null {
  const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
  const surface = panel.surfaces.find((entry) => entry.id === panel.activeSurfaceId);
  return surface ? JSON.stringify(surface) : null;
}

/** Reads a handed tab by the rules the saved panel state is read with; null when it is not one. */
export function decodePanelTab(ref: ScopedThreadRef, text: string): RightPanelSurface | null {
  let surface: { readonly id?: unknown; readonly kind?: unknown } | null;
  try {
    surface = JSON.parse(text) as typeof surface;
  } catch {
    return null;
  }
  if (typeof surface?.id !== "string" || typeof surface.kind !== "string") return null;
  const key = scopedThreadKey(ref);
  const read = migratePersistedRightPanelState({ byThreadKey: { [key]: { isOpen: true, activeSurfaceId: surface.id, surfaces: [surface] } } });
  return read.byThreadKey[key]?.surfaces[0] ?? null;
}
