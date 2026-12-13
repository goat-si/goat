import { HeaderHeightContext } from "@react-navigation/elements";
import { use } from "react";
import { Platform, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { FileModeSwitch } from "./FileModeSwitch";
import { AppBar } from "../../components/ui/AppBar";
import { useSafeGT } from "../../i18n/safeGT";
import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";

export function FilesBrowserHeader(props: {
  readonly projectName: string;
  readonly searchQuery: string;
  readonly onSearchQueryChange: (query: string) => void;
  readonly onRefresh: () => void;
  readonly onBack: () => void;
  /** New folder in the thread's workspace; absent when the connection cannot make one. */
  readonly onNewFolder?: () => void;
}) {
  const gt = useSafeGT();
  return (
    <AppBar
      title="Files"
      subtitle={props.projectName}
      onBack={props.onBack}
      hideBottomBorder
      matchSearchSurface
      search={{
        value: props.searchQuery,
        onChangeText: props.onSearchQueryChange,
        placeholder: "Search files",
        closeAccessibilityLabel: "Close file search",
        clearAccessibilityLabel: "Clear file search",
      }}
      actions={
        Platform.OS !== "android" && props.onNewFolder
          ? [{ accessibilityLabel: gt("New folder"), icon: "folder.badge.plus", onPress: props.onNewFolder }]
          : undefined
      }
      menus={
        Platform.OS === "android"
          ? [
              {
                title: "File options",
                icon: "ellipsis",
                items: [
                  ...(props.onNewFolder
                    ? [{ id: "new-folder", title: gt("New folder"), onPress: props.onNewFolder }]
                    : []),
                  { id: "refresh", title: "Refresh files", onPress: props.onRefresh },
                ],
              },
            ]
          : undefined
      }
    />
  );
}

export function FileHeader(props: {
  readonly title: string;
  readonly subtitle: string;
  readonly iconColor: string;
  readonly activeMode: string;
  readonly showModeSwitch: boolean;
  readonly fileInspectorSupported: boolean;
  readonly onBack: () => void;
  readonly onReturnToThread: () => void;
  readonly actions: ReadonlyArray<{
    readonly id: string;
    readonly title: string;
    readonly icon: string;
    readonly inline: boolean;
    readonly onPress: () => unknown;
  }>;
}) {
  const { panes, toggleAuxiliaryPane } = useAdaptiveWorkspaceLayout();
  const headerHeight = use(HeaderHeightContext);
  const insets = useSafeAreaInsets();
  const modes = props.actions.filter(({ inline }) => inline);
  const preview = modes.find((action) => action.id === "preview");
  const source = modes.find((action) => action.id === "source");
  const showSwitch = props.showModeSwitch && preview && source;
  const bar = (
    <AppBar
      title={props.title}
      subtitle={props.subtitle}
      onBack={props.onBack}
      hideBottomBorder
      options={{
        headerTintColor: props.iconColor,
        headerTitle: props.title,
        ...(showSwitch ? { headerTransparent: false } : {}),
      }}
      backInSplitView={
        props.fileInspectorSupported
          ? {
              accessibilityLabel: "Return to chat",
              icon: "chevron.left",
              onPress: props.onReturnToThread,
            }
          : undefined
      }
      actions={
        props.fileInspectorSupported
          ? [
              {
                accessibilityLabel: panes.auxiliaryPaneVisible
                  ? "Hide file navigator"
                  : "Show file navigator",
                icon: "sidebar.right",
                selected: panes.auxiliaryPaneVisible,
                onPress: toggleAuxiliaryPane,
              },
            ]
          : undefined
      }
      menus={[
        {
          title: "File actions",
          icon: "ellipsis",
          separateBackground: false,
          items: [
            ...(modes.length > 0
              ? [
                  {
                    id: "modes",
                    inline: true,
                    items: modes.map((action) => ({
                      ...action,
                      selected: action.id === props.activeMode,
                    })),
                  },
                ]
              : []),
            ...props.actions.filter(({ inline }) => !inline),
          ],
        },
      ]}
    />
  );
  if (!showSwitch) return bar;
  const modeSwitch = (
    <FileModeSwitch
      rendered={props.activeMode === "preview"}
      onChange={(rendered) => (rendered ? preview : source).onPress()}
    />
  );
  // UIKit places the header outside RN layout. The column reports the entire
  // overlap (including the status bar), or zero when it is already reserved.
  return (
    <>
      {bar}
      {Platform.OS === "ios" ? (
        <View style={{ paddingTop: headerHeight ?? insets.top + IOS_NAV_BAR_HEIGHT }}>
          {modeSwitch}
        </View>
      ) : modeSwitch}
    </>
  );
}
