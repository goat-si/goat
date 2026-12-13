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
  const dispatch = useWorkspaceTabs()?.dispatch;
  const { openWorkspaceTab } = useAdaptiveWorkspaceLayout();
  return useCallback(
    (tab: WorkspaceTab | "settings") => {
      // NAV-01 tap-to-paint: WorkspaceTabsProvider closes the mark once the selected tab paints.
      if (tab !== "settings") beginNavMark("NAV-01");
      beginWorkspaceTabSelection();
      Keyboard.dismiss();
      openWorkspaceTab(tab);
      if (tab !== "settings") dispatch?.({ type: "select", tab });
    },
    [dispatch, openWorkspaceTab],
  );
}
