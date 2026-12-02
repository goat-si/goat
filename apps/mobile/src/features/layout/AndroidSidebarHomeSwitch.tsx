import type { ComponentProps } from "react";

import { MobileBotList } from "../goat-bot/MobileBotList";
import { useMobileGoatBotModeWithOfflineSummary } from "../goat-bot/useMobileGoatBotHomeMode";
import { AndroidHomeFabLayout } from "../home/AndroidHomeFab";
import { ThreadNavigationSidebar } from "../threads/ThreadNavigationSidebar";

/**
 * Isolates the GoatBot mode subscription inside the Android split-view sidebar so the root
 * AdaptiveWorkspaceLayout never subscribes to presentationsAtom on iOS or phone layouts.
 */
export function AndroidSidebarHomeSwitch(
  props: Omit<ComponentProps<typeof ThreadNavigationSidebar>, "visible"> & {
    readonly enabled: boolean;
    readonly primarySidebarVisible: boolean;
    readonly onStartNewTask: () => void;
  },
) {
  const { enabled, primarySidebarVisible, onStartNewTask, ...sidebarProps } = props;
  const botHome = useMobileGoatBotModeWithOfflineSummary(enabled);
  if (enabled && botHome.mode === "bot") {
    return <MobileBotList visible={primarySidebarVisible} />;
  }
  return (
    <AndroidHomeFabLayout sidebar onStartNewTask={onStartNewTask}>
      <ThreadNavigationSidebar {...sidebarProps} visible={primarySidebarVisible} />
    </AndroidHomeFabLayout>
  );
}
