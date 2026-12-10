// Which narrow-window overlays the workspace's mode allows (split from Workspace.tsx): the bot's right-panel sheet is a
// bots-mode surface and the sidebar drawer belongs to modes with a sidebar.
import { useEffect } from "react";
import type { ResponsiveSidebarState } from "../ui-state/useNarrowViewport.ts";

type Overlay = Pick<ResponsiveSidebarState, "overlayHeld" | "openOverlay" | "closeOverlay">;

export function useModeOverlays({ botsMode, modeHasSidebar, splitThreadId, panelOpen, rightPanel, sidebar }: {
  readonly botsMode: boolean;
  readonly modeHasSidebar: boolean;
  readonly splitThreadId: string | null | undefined;
  readonly panelOpen: boolean;
  readonly rightPanel: Overlay;
  readonly sidebar: Overlay;
}): void {
  const openSplitOverlay = rightPanel.openOverlay;
  // ratchet-allow react-effect-hooks -- restores/opens the narrow split overlay in bots mode only when the mode, selection, openness or viewport changes.
  useEffect(() => {
    if (botsMode && splitThreadId && panelOpen) openSplitOverlay();
  }, [botsMode, splitThreadId, panelOpen, openSplitOverlay]);
  // Leaving the mode closes its overlay in the same render, and nothing holds it open while another mode shows.
  if (!botsMode && rightPanel.overlayHeld) rightPanel.closeOverlay();
  if (!modeHasSidebar && sidebar.overlayHeld) sidebar.closeOverlay();
}
