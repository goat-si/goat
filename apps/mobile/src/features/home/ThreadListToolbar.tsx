import { useCallback, useEffect, useRef, useState, type ComponentProps } from "react";
import { useNavigation, useNavigationState } from "@react-navigation/native";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import {
  BackHandler,
  Keyboard,
  type TextInputInstance,
  View,
  type LayoutChangeEvent,
} from "react-native";
import type { MenuAction } from "@react-native-menu/menu";

import { useSafeGT } from "../../i18n/safeGT";
import { dismissAndroidKeyboardIfVisible } from "../../lib/android-keyboard-back";
import { AndroidHeaderIconButton } from "../../components/ui/AndroidScreenHeader";
import { AndroidAnchoredMenu } from "../../components/ui/AndroidAnchoredMenu";
import { Menu } from "../../components/ui/Menu";
import { SearchField } from "../../components/ui/SearchField";
import { useHardwareKeyboardCommand } from "../keyboard/hardwareKeyboardCommands";
import { MobileHomeModeSegments } from "../goat-bot/MobileBotList";
import { WorkspaceListToolbarRow } from "../workspace/WorkspaceListToolbarRow";
import { useWorkspaceConnectionState } from "../../state/workspace";
import { useToolbarLayout } from "../../components/ui/useToolbarLayout";

export function ThreadListToolbar(props: {
  readonly homeMode?: "thread" | "bot";
  readonly botKnown?: boolean;
  readonly onToggleHomeMode?: () => void;
  readonly searchQuery: string;
  readonly onSearchQueryChange: (query: string) => void;
  readonly filterActions: MenuAction[];
  readonly filterCustomized: boolean;
  readonly onFilterAction: NonNullable<ComponentProps<typeof Menu>["onPressAction"]>;
  readonly onOpenEnvironments: () => void;
  readonly sidebar?: boolean;
  readonly compact?: boolean;
  readonly onLayout?: (event: LayoutChangeEvent) => void;
  readonly onRequestVisibility?: () => void;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const workspace = useWorkspaceTabs();
  const isTabActive = workspace?.isTabActive;
  const homeFocused = useNavigationState((state) => state.routes[state.index]?.name === "Home");
  const listFocused =
    homeFocused && (workspace === null || workspace.state.selectedTab === "threads");
  const { paddingTop, paddingBottom } = useToolbarLayout();
  const connectionState = useWorkspaceConnectionState();
  const { onRequestVisibility, onSearchQueryChange } = props;
  const searchRef = useRef<TextInputInstance>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const searching = searchOpen || props.searchQuery.length > 0;
  const openSearch = useCallback(() => {
    onRequestVisibility?.();
    setSearchOpen(true);
    searchRef.current?.focus();
    return true;
  }, [onRequestVisibility]);
  useHardwareKeyboardCommand("focusSearch", openSearch);

  const closeSearch = useCallback(() => {
    onSearchQueryChange("");
    setSearchOpen(false);
    Keyboard.dismiss();
  }, [onSearchQueryChange]);

  useEffect(() => {
    if (!searching || !listFocused) return;
    const subscription = BackHandler.addEventListener("hardwareBackPress", () => {
      // Frozen Home screens can keep effects alive after a detail route opens.
      const state = navigation.getState();
      if (
        !state ||
        state.routes[state.index]?.name !== "Home" ||
        isTabActive?.("threads") === false
      )
        return false;
      if (dismissAndroidKeyboardIfVisible()) return true;
      closeSearch();
      return true;
    });
    return () => subscription.remove();
  }, [closeSearch, searching, listFocused, navigation, isTabActive]);

  const filterIcon = props.filterCustomized
    ? "line.3.horizontal.decrease.circle.fill"
    : "line.3.horizontal.decrease.circle";
  const searchField = (
    <SearchField
      inputRef={searchRef}
      accessibilityLabel={gt("Search threads")}
      clearAccessibilityLabel={gt("Clear search")}
      placeholder={gt("Search")}
      value={props.searchQuery}
      onChangeText={onSearchQueryChange}
    />
  );
  const compact = Boolean(props.compact);
  const filterButton = connectionState.hasConnections ? (
    <AndroidAnchoredMenu actions={props.filterActions} onPressAction={props.onFilterAction}>
      {(open) => (
        <AndroidHeaderIconButton
          accessibilityLabel={gt("Filter threads")}
          icon={filterIcon}
          compact={compact}
          iconScale={compact ? 0.92 : 1}
          onPress={open}
        />
      )}
    </AndroidAnchoredMenu>
  ) : null;

  // Notes was dropped from the 4-tab GOAT 2 workspace (matching iOS HomeHeader).
  const goatControls =
    workspace === null ? (
      <>
        <AndroidHeaderIconButton
          accessibilityLabel={gt("Open notes")}
          icon="doc.text"
          onPress={() => navigation.navigate("Notes")}
        />
      </>
    ) : null;

  return (
    <View
      onLayout={props.onLayout}
      className={
        props.sidebar
          ? compact
            ? "absolute inset-x-0 top-0 z-[4] bg-header px-1"
            : "absolute inset-x-0 top-0 z-[4] bg-header px-2"
          : "bg-header px-2"
      }
      style={{ paddingTop, paddingBottom }}
    >
      <WorkspaceListToolbarRow
        compact={compact}
        searching={searching}
        searchField={searchField}
        onCloseSearch={closeSearch}
        onOpenSearch={openSearch}
        searchAccessibilityLabel={gt("Search threads")}
        titleAccessibilityLabel={gt("GOAT, Threads")}
        onOpenEnvironments={props.onOpenEnvironments}
        filter={
          <>
            {filterButton}
            {!searching ? goatControls : null}
          </>
        }
      />
      {workspace === null ? <MobileHomeModeSegments /> : null}
    </View>
  );
}
