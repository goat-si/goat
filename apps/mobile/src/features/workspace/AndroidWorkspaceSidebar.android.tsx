import { useState, type ReactNode } from "react";
import { AccountMenuPopover } from "./AccountMenuPopover";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { NAVIGATION_TAB_ORDER } from "./navigation-tab-order";
import { useEnabledNavigationTabs } from "./navigation-tabs";
import { DeferredWorkspaceExtraTab } from "./deferred-workspace-parts.android";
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
  const [accountMenuOpen, setAccountMenuOpen] = useState(false);
  const openAccountMenu = () => setAccountMenuOpen(true);
  const closeAccountMenu = () => setAccountMenuOpen(false);
  if (enabled.length === 0) return <WorkspaceNoTabs />;
  return (
    <>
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
            <DeferredWorkspaceExtraTab tab={tab} onOpenAccountMenu={openAccountMenu} />
          )
        }
      />
      <AccountMenuPopover open={accountMenuOpen} onClose={closeAccountMenu} />
    </>
  );
}
