import { useCallback } from "react";
import { Keyboard } from "react-native";

import { useAdaptiveWorkspaceLayout } from "../layout/adaptive-workspace-context";
import { beginNavMark } from "../../perf/perfTrace";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";
import { beginWorkspaceTabSelection } from "./workspace-tab-switch";
import type { WorkspaceTab } from "./workspace-tabs-state";

/**
 * Opens a workspace tab, Settings included, from a tab bar, rail, toolbar or command. A page
 * still held from before the selection no longer opens over it.
 */
export function useSelectWorkspaceTab() {
  const workspace = useWorkspaceTabs();
  const dispatch = workspace?.dispatch;
  const selectedTab = workspace?.state.selectedTab;
  const { openWorkspaceTab } = useAdaptiveWorkspaceLayout();
  return useCallback(
    (tab: WorkspaceTab | "settings") => {
      // NAV-01 tap-to-paint, for selections that change the tab: WorkspaceTabsProvider closes the mark once the
      // newly selected tab paints.
      if (tab !== "settings" && tab !== selectedTab) beginNavMark("NAV-01");
      beginWorkspaceTabSelection();
      Keyboard.dismiss();
      openWorkspaceTab(tab);
      if (tab !== "settings") dispatch?.({ type: "select", tab });
    },
    [dispatch, openWorkspaceTab, selectedTab],
  );
}
