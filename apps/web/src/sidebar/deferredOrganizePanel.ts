// The panel of the sidebar's organize popover mounts only while the popover is open, so it is its own chunk, fetched with the idle
// preload after the first frame (surfaces.shell.ts preloadDeferredSurfaces) or on a first open.
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import type { SidebarOrganizePanelProps } from "./SidebarOrganizePanel.tsx";

export const SidebarOrganizePanel = deferredSurface<SidebarOrganizePanelProps>(
  () => import("./SidebarOrganizePanel.tsx").then((m) => m.SidebarOrganizePanel),
  { failed: DeferredLoadFailedNotice },
);
