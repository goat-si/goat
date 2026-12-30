// Bot Home normally shows the inspector, so Workspace must swap in the thread panel for file and artifact links.
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";

/** Calls `onOpen` each time a person's action opens a file, the Files tab or an artifact in this thread's panel. */
export function subscribeBotPanelFileOpens(panelThreadId: string, onOpen: () => void): () => void {
  const ref = rightPanelThreadRef(panelThreadId);
  const key = scopedThreadKey(ref);
  return useRightPanelStore.subscribe((state, previous) => {
    const revision = state.userActionRevisionByThreadKey[key] ?? 0;
    if (revision === (previous.userActionRevisionByThreadKey[key] ?? 0)) return;
    const panel = selectThreadRightPanelState(state.byThreadKey, ref);
    const active = panel.surfaces.find((surface) => surface.id === panel.activeSurfaceId);
    if (panel.isOpen && (active?.kind === "file" || active?.kind === "files" || active?.kind === "artifact")) onOpen();
  });
}
