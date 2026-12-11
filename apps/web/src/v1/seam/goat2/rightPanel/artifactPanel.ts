// ART-UX (owner 2026-12-08): an artifact's tab in a thread's right panel, or in the Artifacts page's own panel (its
// page key), opened from a sidebar row, a timeline chip or the Artifacts list, and which artifact that panel shows.
import { useRightPanelStore, selectThreadRightPanelState } from "../../../rightPanelStore.ts";
import { requestWorkspaceFocus } from "../../../lib/workspaceFocus";
import { rightPanelThreadRef } from "./rightPanelControls.ts";

/** ART-UX: opens an artifact's tab (that version, else the latest) in this thread's right panel, or in the Artifacts
 * page's own panel (its page key), and shows the panel. */
export function openArtifactInThreadPanel(
  threadId: string,
  tab: { readonly artifactId: string; readonly machine: { readonly nodeId: string; readonly name: string } | null; readonly title: string; readonly version?: number | null },
): void {
  useRightPanelStore.getState().openArtifact(rightPanelThreadRef(threadId), tab);
}

/** Artifacts page (owner 2026-12-11): a plain click shows the artifact in place of the active artifact tab, so one
 * artifact keeps one calm header; an artifact that is already open is switched to, and without an active artifact tab
 * it opens as a tab. Opening a new tab stays an explicit choice (openArtifactInThreadPanel: Cmd/Ctrl-click, "+"). */
export function replaceArtifactInThreadPanel(
  threadId: string,
  tab: Parameters<typeof openArtifactInThreadPanel>[1],
): void {
  const store = useRightPanelStore.getState();
  const ref = rightPanelThreadRef(threadId);
  const before = selectThreadRightPanelState(store.byThreadKey, ref);
  const active = before.surfaces.find((entry) => entry.id === before.activeSurfaceId);
  const alreadyOpen = before.surfaces.some((entry) => entry.kind === "artifact" && entry.artifactId === tab.artifactId && (entry.machine?.nodeId ?? null) === (tab.machine?.nodeId ?? null));
  store.openArtifact(ref, tab);
  if (alreadyOpen || active?.kind !== "artifact") return;
  const index = before.surfaces.findIndex((entry) => entry.id === active.id);
  const opened = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).activeSurfaceId;
  if (!opened || opened === active.id) return;
  store.closeSurface(ref, active.id);
  useRightPanelStore.getState().moveSurface(ref, opened, index);
  // The open asked for panel focus before the close and move settled the tabs; ask again for the final layout, as
  // opening a panel from a control does (rightPanelControls.ts).
  requestWorkspaceFocus({ area: "panel" });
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
