import { View } from "react-native";

import { WorkspaceTabsProvider, useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import { PullRequestsScreen } from "./PullRequestsScreen";

/**
 * Pushed Pull requests screen reachable from the top-left Account button menu
 * (GOAT 2 Part 9 board U2, confirmed 2026-11-30).
 */
export function PullRequestsRouteScreen() {
  const existing = useWorkspaceTabs();
  if (existing) {
    return (
      <View className="flex-1 bg-screen">
        <PullRequestsScreen pushed />
      </View>
    );
  }
  return (
    <WorkspaceTabsProvider>
      <View className="flex-1 bg-screen">
        <PullRequestsScreen pushed />
      </View>
    </WorkspaceTabsProvider>
  );
}
