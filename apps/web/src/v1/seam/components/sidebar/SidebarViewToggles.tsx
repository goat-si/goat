// Seam (G20) for v1 apps/web/src/components/sidebar/SidebarViewToggles.tsx @916b5ccc1b2:
// Controls the thread sidebar view mode (Activity vs Projects) persisted in ClientSettings.projectsSidebarEnabled,
// synchronized with any extra local Group By mode (Status / None) from the Organize popover.
import { shortcutLabelForCommand } from "../../../keybindings";
import { getClientSettings, updateClientSettings, useClientSettings } from "../../hooks/useSettings";
import { useResolvedKeybindings } from "../../goat2/keybindingsStore";
import {
  getSidebarArchivedOnly,
  getSidebarExtraGroupMode,
  setSidebarArchivedOnly,
  setSidebarExtraGroupMode,
  useSidebarArchivedOnly,
  useSidebarExtraGroupMode,
} from "../../goat2/sidebar/sidebarOrganizeState.ts";

export function useSidebarActivityToggle(): {
  readonly supported: boolean;
  readonly activityActive: boolean;
  readonly toggleActivity: () => Promise<void>;
} {
  const projectsSidebar = useClientSettings((settings) => settings.projectsSidebarEnabled);
  const extraGroupMode = useSidebarExtraGroupMode();
  const archivedOnly = useSidebarArchivedOnly();
  const toggleActivity = async () => {
    if (getSidebarArchivedOnly()) {
      setSidebarArchivedOnly(false);
      if (getSidebarExtraGroupMode() !== null) setSidebarExtraGroupMode(null);
      await updateClientSettings({ projectsSidebarEnabled: false });
      return;
    }
    if (getSidebarExtraGroupMode() !== null) {
      setSidebarExtraGroupMode(null);
      await updateClientSettings({ projectsSidebarEnabled: false });
      return;
    }
    const current = getClientSettings().projectsSidebarEnabled;
    await updateClientSettings({ projectsSidebarEnabled: !current });
  };
  return {
    supported: true,
    activityActive: !archivedOnly && extraGroupMode === null && !projectsSidebar,
    toggleActivity,
  };
}

export function useSidebarActivityShortcutLabel(): string | null {
  const keybindings = useResolvedKeybindings();
  return shortcutLabelForCommand(keybindings, "sidebar.toggleActivity");
}
