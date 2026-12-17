import { useNavigation, useRoute } from "@react-navigation/native";
import type { ReactNode } from "react";
import { Platform, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import type { AppBarProps } from "../../../components/ui/AppBar.types";
import { AppBar } from "../../../components/ui/AppBar";
import { ScreenContent as SettingsScreenContent } from "../../../components/ui/ScreenContent";
import { useSafeGT } from "../../../i18n/safeGT";
import { useAdaptiveWorkspaceLayout } from "../../layout/adaptive-workspace-context";
import { useWorkspaceTabs } from "../../workspace/WorkspaceTabsContext";
import { useWorkspaceSurface } from "../../workspace/useWorkspaceSurface";
import { useDeviceType } from "../../../native/native-layout-metrics";
import { useCompactWorkspaceTabs } from "../../workspace/useSystemWorkspaceTabBar";
import { museDockBottomClearance } from "../../workspace/workspace-tabs-state";
import {
  ScreenScrollViewBottomInset,
  ScreenScrollViewSurface,
} from "../../../components/ui/ScreenScrollView";

export { SettingsScreenContent };

export function SettingsScreen(
  props: Pick<AppBarProps, "title" | "actions" | "trailing" | "search"> & {
    readonly children: ReactNode;
    readonly formSheet?: boolean;
    readonly workspaceRoot?: boolean;
    /** Opt-in when this screen hosts internal sub-views that temporarily override the single native header back action. */
    readonly subViewHost?: boolean;
    readonly onBack?: () => void;
    readonly backAccessibilityLabel?: string;
  },
) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const route = useRoute();
  const workspace = useWorkspaceTabs();
  const { layout } = useAdaptiveWorkspaceLayout();
  const insets = useSafeAreaInsets();
  const surface = useWorkspaceSurface();
  const deviceType = useDeviceType();
  const compactTabs = useCompactWorkspaceTabs();
  const cover = deviceType === "duo-folded";
  const androidPhoneSettingsDock =
    Platform.OS === "android" && workspace !== null && !layout.usesSplitView && !props.formSheet;
  // Android opens Settings as a workspace tab; its root page has nothing to go back to.
  const workspaceRoot =
    props.workspaceRoot ||
    (Platform.OS === "android" && workspace !== null && route.name === "Settings");

  // Settings' grouped cards only lift off the screen surface, so the folded Duo doesn't take
  // the workspace's drawer surface here.
  const surfaceClassName = cover ? "bg-screen" : workspaceRoot ? surface.className : "bg-sheet";
  const customBack = !workspaceRoot ? props.onBack : undefined;
  const iosCustomBackOptions =
    Platform.OS === "ios" && (customBack || props.subViewHost)
      ? customBack
        ? {
            headerBackVisible: false,
            gestureEnabled: false,
            unstable_headerLeftItems: () => [
              {
                type: "button" as const,
                label: "",
                accessibilityLabel: props.backAccessibilityLabel ?? gt("Back"),
                icon: { type: "sfSymbol" as const, name: "chevron.backward" as const },
                glassEffect: false,
                hidesSharedBackground: false,
                sharesBackground: true,
                variant: "plain" as const,
                onPress: customBack,
              },
            ],
          }
        : {
            headerBackVisible: true,
            gestureEnabled: true,
            unstable_headerLeftItems: undefined,
          }
      : undefined;

  return (
    <View collapsable={false} className={`flex-1 ${surfaceClassName}`}>
      <AppBar
        title={props.title}
        actions={props.actions}
        search={props.search}
        trailing={Platform.OS === "android" ? props.trailing : undefined}
        sidebar={false}
        onBack={workspaceRoot ? undefined : (customBack ?? (() => navigation.goBack()))}
        hideBottomBorder={!props.formSheet}
        options={iosCustomBackOptions}
        optionsVersion={
          Platform.OS === "ios"
            ? [Boolean(customBack), props.backAccessibilityLabel ?? ""]
            : undefined
        }
      />
      <ScreenScrollViewBottomInset
        value={
          deviceType === "pad"
            ? 80
            : androidPhoneSettingsDock
              ? museDockBottomClearance({ bottomInset: insets.bottom, showsComposer: false })
              : workspaceRoot && compactTabs
                ? museDockBottomClearance({ bottomInset: 0, showsComposer: false })
                : 0
        }
      >
        <ScreenScrollViewSurface value={surfaceClassName}>
          {props.formSheet ? (
            props.children
          ) : (
            <SettingsScreenContent>{props.children}</SettingsScreenContent>
          )}
        </ScreenScrollViewSurface>
      </ScreenScrollViewBottomInset>
    </View>
  );
}
