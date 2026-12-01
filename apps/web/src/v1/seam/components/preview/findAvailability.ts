// Reports whether in-page browser find is currently available for the active thread.
import { scopedThreadKey } from "@goat/client-runtime/environment";
import type { ScopedThreadRef } from "@goat/contracts";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { useGoat2BrowserTabsStore } from "../../previewStateStore";

export function usePreviewFindAvailable(threadRef: ScopedThreadRef | null): boolean {
  const activeTabId = useRightPanelStore((state) => {
    if (!threadRef) return null;
    const panel = selectThreadRightPanelState(state.byThreadKey, threadRef);
    if (!panel.isOpen || panel.activeSurfaceId === null) return null;
    const active = panel.surfaces.find((surface) => surface.id === panel.activeSurfaceId);
    return active?.kind === "preview" ? active.resourceId : null;
  });
  return useGoat2BrowserTabsStore((state) => {
    if (!threadRef || activeTabId === null) return false;
    const thread = state.byThreadKey[scopedThreadKey(threadRef)];
    const tab = thread?.tabs[activeTabId];
    return tab !== undefined && tab.url !== null;
  });
}
