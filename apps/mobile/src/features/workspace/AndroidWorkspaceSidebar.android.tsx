import type { ReactNode } from "react";
import { View } from "react-native";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { NAVIGATION_TAB_ORDER } from "./navigation-tab-order";
import { useEnabledNavigationTabs } from "./navigation-tabs";
import { WorkspaceNoTabs } from "./WorkspaceNoTabs";
import { WorkspaceTabPanes } from "./WorkspaceTabPanes";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";

export function AndroidWorkspaceSidebar(props: {
  readonly bots?: ReactNode;
  readonly children: ReactNode;
  readonly onRequestVisibility: () => void;
  readonly selectedPullRequestKey: string | null;
}) {
  const workspace = useWorkspaceTabs()!;
  const enabled = useEnabledNavigationTabs();
  const { themeAppearance, themeId, systemColorsActive } = useAppearancePreferences();
  const themeResetKey = `${themeAppearance}:${themeId}:${systemColorsActive ? "1" : "0"}`;
  if (enabled.length === 0) return <WorkspaceNoTabs />;
  return (
    <WorkspaceTabPanes
      tabs={NAVIGATION_TAB_ORDER}
      selected={workspace.state.selectedTab}
      resetKey={themeResetKey}
      renderTab={(tab) =>
        tab === "bots" ? (
          (props.bots ?? props.children)
        ) : tab === "threads" ? (
          props.children
        ) : (
          // Inbox and Library open as full-width workspace pages in WorkspaceRootScreen while
          // AdaptiveWorkspaceLayout keeps this sidebar hidden underneath; mounting them here would
          // duplicate live screens outside any React Navigation screen context.
          <View className="flex-1 bg-screen" />
        )
      }
    />
  );
}
