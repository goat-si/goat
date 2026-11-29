// Seam (lane F) for v1 apps/web/src/hooks/useProjectGroupUpdate.ts @916b5ccc1b2: v1 pins a project group through its
// project commands. GOAT 2 has no client project command yet (lane P5-P's project operations are agent tools), so no
// project offers v1's pin button (canPinProjectGroup false), as v1 shows for a project it cannot operate.
import type { SidebarProjectSnapshot } from "../../sidebarProjectGrouping";

export function useProjectPin() {
  return {
    canPinProjectGroup: (_group: SidebarProjectSnapshot): boolean => false,
    toggleProjectGroupPin: (_group: SidebarProjectSnapshot): void => {},
  };
}
