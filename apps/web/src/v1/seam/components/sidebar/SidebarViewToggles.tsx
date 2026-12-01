// Seam (G20) for v1 apps/web/src/components/sidebar/SidebarViewToggles.tsx @916b5ccc1b2:
// Controls the thread sidebar view mode (Activity vs Projects) persisted in ClientSettings.projectsSidebarEnabled.
import { shortcutLabelForCommand } from "../../../keybindings";
import { getClientSettings, updateClientSettings, useClientSettings } from "../../hooks/useSettings";
import { useResolvedKeybindings } from "../../goat2/keybindingsStore";

export function useSidebarActivityToggle(): {
  readonly supported: boolean;
  readonly activityActive: boolean;
  readonly toggleActivity: () => Promise<void>;
} {
  const projectsSidebar = useClientSettings((settings) => settings.projectsSidebarEnabled);
  const toggleActivity = async () => {
    const current = getClientSettings().projectsSidebarEnabled;
    await updateClientSettings({ projectsSidebarEnabled: !current });
  };
  return {
    supported: true,
    activityActive: !projectsSidebar,
    toggleActivity,
  };
}

export function useSidebarActivityShortcutLabel(): string | null {
  const keybindings = useResolvedKeybindings();
  return shortcutLabelForCommand(keybindings, "sidebar.toggleActivity");
}
