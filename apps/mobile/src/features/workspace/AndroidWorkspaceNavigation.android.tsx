import { useAtomValue } from "@effect/atom-react";
import { selectedNavigationTab, visibleNavigationTabs } from "./navigation-tab-order";
import { requireNativeView } from "expo";
import { CommonActions, useNavigation } from "@react-navigation/native";
import {
  Keyboard,
  processColor,
  View,
  type NativeSyntheticEvent,
  type ViewProps,
} from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useKeyboardState } from "react-native-keyboard-controller";

import { useAndroidControlSizing } from "../../components/ui/useAndroidControlSizing";
import { useToolbarLayout } from "../../components/ui/useToolbarLayout";
import { useSafeGT } from "../../i18n/safeGT";
import { flattenThemeColor, themeColorWithContrast } from "../../lib/mobileTheme";
import { decisionInbox } from "../../state/threads";
import { useWorkspaceConnectionState } from "../../state/workspace";
import { liveInboxBadgeCount } from "../decisions/inboxBadge";
import { useMobilePreviewDemoState } from "../showcase/mobilePreviewDemo";
import { androidWorkspaceNavigationColors } from "./android-workspace-navigation-colors";
import {
  androidWorkspaceTabNavigationState,
  type AndroidWorkspaceNavigationTab,
} from "./android-workspace-tabs";
import { localizedWorkspaceTabLabel } from "./workspace-tab-labels";
import { beginWorkspaceTabSelection } from "./workspace-tab-switch";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { useAndroidWorkspaceRoot } from "./AndroidWorkspaceTabsProvider";
import { useNavigationTabOrder, useHiddenNavigationTabs } from "./navigation-tabs";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";

// Matches RAIL_WIDTH in the native rail.
export const ANDROID_WORKSPACE_RAIL_WIDTH = 72;

interface NativeNavigationProps extends ViewProps {
  readonly rail: boolean;
  readonly compactRail?: boolean;
  readonly tabs: readonly string[];
  readonly selectedTab: AndroidWorkspaceNavigationTab;
  readonly dark: boolean;
  readonly textScale: number;
  readonly newEnabled: boolean;
  readonly inboxBadgeCount?: number;
  readonly safeAreaTop: number;
  readonly safeAreaBottom: number;
  readonly headerHeight: number;
  readonly containerColor: number;
  readonly selectedColor: number;
  readonly indicatorColor: number;
  readonly unselectedColor: number;
  readonly actionColor: number;
  readonly actionContentColor: number;
  readonly attentionColor: number;
  readonly attentionContentColor: number;
  readonly tabLabels: Readonly<Record<string, string>>;
  readonly newThreadLabel: string;
  readonly navigationLabel: string;
  readonly closeNavigationLabel: string;
  readonly pendingBadgeLabel: string;
  readonly onTabSelected: (
    event: NativeSyntheticEvent<{ readonly tab: AndroidWorkspaceNavigationTab }>,
  ) => void;
  readonly onNewThread: () => void;
  readonly onOverlayChange: (event: NativeSyntheticEvent<{ readonly overlay: boolean }>) => void;
}

const NativeNavigation = requireNativeView<NativeNavigationProps>("GoatWorkspaceNavigation");

function nativeColor(value: string) {
  const color = processColor(value);
  return typeof color === "number" ? color : 0;
}

type AndroidWorkspaceNavigationProps = {
  readonly onNewThread: () => void;
  readonly rail?: boolean;
  readonly compactRail?: boolean;
  readonly onSelect?: () => void;
  /** The rail needs the whole workspace while it widens over the list. */
  readonly onOverlayChange?: (overlay: boolean) => void;
};

function AndroidWorkspaceNavigationContent(
  props: AndroidWorkspaceNavigationProps & { readonly rail: boolean },
) {
  const gt = useSafeGT();
  const workspace = useWorkspaceTabs()!;
  const order = useNavigationTabOrder();
  const hidden = useHiddenNavigationTabs();
  const root = useAndroidWorkspaceRoot();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const toolbar = useToolbarLayout();
  const connectionState = useWorkspaceConnectionState();
  const summary = useAtomValue(decisionInbox.summaryAtom);
  const demo = useMobilePreviewDemoState();
  const inboxBadgeCount = liveInboxBadgeCount({
    demoEnabled: demo.enabled,
    demoCount: demo.inbox.length,
    summaryCount: summary.count,
  });
  const { themeAppearance, themeVariables: colors } = useAppearancePreferences();
  const { scale } = useAndroidControlSizing();
  const rail = props.rail;
  const { containerColor, indicatorColor, selectedColor, unselectedColor } =
    androidWorkspaceNavigationColors(colors, rail);
  const attentionColor = flattenThemeColor(
    colors["--color-attention"] ?? colors["--color-primary"],
    containerColor,
  );
  const attentionContentColor = themeColorWithContrast(
    colors["--color-primary-foreground"],
    attentionColor,
    4.5,
  );
  const tabLabels = {
    bots: localizedWorkspaceTabLabel("bots", gt),
    threads: localizedWorkspaceTabLabel("threads", gt),
    inbox: localizedWorkspaceTabLabel("inbox", gt),
    library: localizedWorkspaceTabLabel("library", gt),
    settings: gt("Settings"),
  };
  const pendingBadgeLabel =
    inboxBadgeCount > 0 ? gt("{count} pending", { count: inboxBadgeCount }) : "";
  const selectedTab = selectedNavigationTab(
    order,
    workspace.state.selectedTab,
    root?.settingsOpen ?? false,
    hidden,
    rail ? 5 : 4,
  );

  return (
    <View
      style={
        // The rail draws its own surface and pads the system bars; while open it spans the
        // workspace, so the rest of it must stay transparent.
        rail ? { flex: 1 } : { backgroundColor: containerColor, paddingBottom: insets.bottom }
      }
    >
      <NativeNavigation
        rail={rail}
        compactRail={rail && Boolean(props.compactRail)}
        tabs={[...visibleNavigationTabs(order, hidden, rail ? 5 : 4), "settings"]}
        selectedTab={selectedTab}
        dark={themeAppearance === "dark"}
        textScale={scale}
        newEnabled={connectionState.hasConnections}
        inboxBadgeCount={inboxBadgeCount}
        safeAreaTop={toolbar.paddingTop}
        safeAreaBottom={insets.bottom}
        headerHeight={toolbar.height}
        containerColor={nativeColor(containerColor)}
        selectedColor={nativeColor(selectedColor)}
        indicatorColor={nativeColor(indicatorColor)}
        unselectedColor={nativeColor(unselectedColor)}
        actionColor={nativeColor(colors["--color-primary"])}
        actionContentColor={nativeColor(colors["--color-primary-foreground"])}
        attentionColor={nativeColor(attentionColor)}
        attentionContentColor={nativeColor(attentionContentColor)}
        tabLabels={tabLabels}
        newThreadLabel={gt("New thread")}
        navigationLabel={gt("Navigation")}
        closeNavigationLabel={gt("Close")}
        pendingBadgeLabel={pendingBadgeLabel}
        onTabSelected={(event) => {
          Keyboard.dismiss();
          beginWorkspaceTabSelection();
          const tab = event.nativeEvent.tab;
          if (tab !== "settings") workspace.dispatch({ type: "select", tab });
          // Reset the root stack even when a nested settings navigator has focus.
          if (root) {
            navigation.dispatch({
              ...CommonActions.reset(androidWorkspaceTabNavigationState(root.getState(), tab)),
              target: root.key,
            });
          }
          props.onSelect?.();
        }}
        onNewThread={() => {
          Keyboard.dismiss();
          props.onNewThread();
        }}
        onOverlayChange={(event) => props.onOverlayChange?.(event.nativeEvent.overlay)}
        style={rail ? { flex: 1 } : { height: 80 * Math.max(1, scale) }}
      />
    </View>
  );
}

function AndroidWorkspaceBottomBar(props: AndroidWorkspaceNavigationProps) {
  const keyboardVisible = useKeyboardState((state) => state.isVisible);
  if (keyboardVisible) return null;
  return <AndroidWorkspaceNavigationContent {...props} rail={false} />;
}

export function AndroidWorkspaceNavigation(props: AndroidWorkspaceNavigationProps) {
  if (props.rail) {
    return <AndroidWorkspaceNavigationContent {...props} rail />;
  }
  return <AndroidWorkspaceBottomBar {...props} />;
}
