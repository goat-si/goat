// ART-UX (owner 2026-12-08): an artifact's tab in a thread's right panel, or in the Artifacts page's own panel (its
// page key), opened from a sidebar row, a timeline chip or the Artifacts list, and which artifact that panel shows.
import { useRightPanelStore, selectThreadRightPanelState } from "../../../rightPanelStore.ts";
import { rightPanelThreadRef } from "./V1ThreadRightPanel.tsx";

/** ART-UX: opens an artifact's tab (that version, else the latest) in this thread's right panel, or in the Artifacts
 * page's own panel (its page key), and shows the panel. */
export function openArtifactInThreadPanel(
  threadId: string,
  tab: { readonly artifactId: string; readonly machine: { readonly nodeId: string; readonly name: string } | null; readonly title: string; readonly version?: number | null },
): void {
  useRightPanelStore.getState().openArtifact(rightPanelThreadRef(threadId), tab);
}

/** ART-UX: the artifact the thread's right panel has selected ("<nodeId or local>\u0000<artifactId>"), else null. */
export function useThreadPanelArtifact(threadId: string): string | null {
  const ref = rightPanelThreadRef(threadId);
  return useRightPanelStore((s) => {
    const state = selectThreadRightPanelState(s.byThreadKey, ref);
    const surface = state.surfaces.find((entry) => entry.id === state.activeSurfaceId);
    return surface?.kind === "artifact" ? (surface.machine?.nodeId ?? "local") + "\u0000" + surface.artifactId : null;
  });
}
