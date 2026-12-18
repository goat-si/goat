import { Platform } from "react-native";
// The context module, not the layout component: composers and bot screens read these hooks, and
// the layout module's graph (navigation, presentation state, expo) must not load with them.
import { useAdaptiveWorkspaceLayout } from "../layout/adaptive-workspace-context";
import { useDeviceType, useNativeLayoutMetrics } from "../../native/native-layout-metrics";
import { useWorkspaceTabs } from "./workspace-tabs-context";
import { resolveWorkspaceChrome } from "./workspace-tabs-state";

function useResolvedWorkspaceChrome() {
  const { layout } = useAdaptiveWorkspaceLayout();
  const deviceType = useDeviceType();
  const metrics = useNativeLayoutMetrics();
  const workspace = useWorkspaceTabs();
  return resolveWorkspaceChrome({
    platform: Platform.OS,
    deviceType,
    layout,
    verticalBarEdge: metrics?.verticalBarEdge,
    selectedTab: workspace?.state.selectedTab,
    settingsOpen: workspace?.settingsOpen,
  });
}

export function useSidebarWorkspaceTabs(): "picker" | "toolbar" | null {
  return useResolvedWorkspaceChrome().sidebarTabs;
}

export function useCompactWorkspaceTabs() {
  return useResolvedWorkspaceChrome().compactTabs;
}

export function useSystemWorkspaceTabBar() {
  return useResolvedWorkspaceChrome().systemTabBar;
}
