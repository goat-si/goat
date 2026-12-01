import {
  GOAT_BOT_HEAD_PATH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotHeadArt,
} from "@goat/client-runtime/goatBot";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation } from "@react-navigation/native";
import * as Haptics from "expo-haptics";
import { Keyboard, Platform, Pressable, View } from "react-native";
import { useKeyboardState } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { decisionInbox } from "../../state/threads";
import { useMobilePreviewDemoState } from "../showcase/mobilePreviewDemo";
import { NAVIGATION_TAB_ORDER, type NavigationTab } from "./navigation-tab-order";
import { WORKSPACE_TAB_LABELS } from "./navigation-tabs";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";

const ThemedPath = withUniwind(Path);

function GoatTabGlyph(props: { readonly selected: boolean; readonly size?: number }) {
  const size = props.size ?? 23;
  const art = goatBotHeadArt("idle");
  return (
    <View style={{ width: size, height: size }}>
      <Svg width={size} height={size} viewBox={GOAT_BOT_HEAD_VIEWBOX}>
        <ThemedPath
          d={GOAT_BOT_HEAD_PATH}
          colorClassName={props.selected ? "accent-icon" : "accent-icon-muted"}
          fill="currentColor"
        />
        {art.eyes !== "" ? (
          <ThemedPath
            d={art.eyes}
            colorClassName="accent-screen"
            fill="currentColor"
          />
        ) : null}
      </Svg>
    </View>
  );
}

/**
 * GOAT 2 Muse-style floating bottom card (Part 9 boards A1, B1, C0, C1):
 * - Bots & Threads tabs show the composer row ("Message GOAT" / "New thread") above the 4-tab bar.
 * - Inbox & Library tabs show the 4-tab pill bar alone.
 * - Only the Inbox tab carries the single blue (#0169CC / bg-focus) needs-you dot when items wait.
 */
export function WorkspaceMuseDock(props: {
  readonly onNewTask: () => void;
  readonly onMessageGoat?: () => void;
}) {
  const workspace = useWorkspaceTabs();
  const selectTab = useSelectWorkspaceTab();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const keyboardVisible = useKeyboardState((state) => state.isVisible);
  const inboxSummary = useAtomValue(decisionInbox.summaryAtom);
  const demo = useMobilePreviewDemoState();

  if (!workspace || keyboardVisible) return null;

  const selectedTab = workspace.state.selectedTab;
  const settingsOpen = workspace.settingsOpen;
  const showComposer = !settingsOpen && (selectedTab === "bots" || selectedTab === "threads");
  const needsYouCount = demo.enabled ? demo.inbox.length : inboxSummary.count;
  const composerPlaceholder = selectedTab === "bots" ? "Message GOAT" : "New thread";

  const handleComposerPress = () => {
    if (Platform.OS === "ios") {
      void Haptics.selectionAsync().catch(() => {});
    }
    if (selectedTab === "bots") {
      if (props.onMessageGoat) {
        props.onMessageGoat();
      } else {
        navigation.navigate("GoatBot", {});
      }
      return;
    }
    props.onNewTask();
  };

  const handleSelectTab = (tab: NavigationTab) => {
    if (!settingsOpen && tab === selectedTab) return;
    if (Platform.OS === "ios") {
      void Haptics.selectionAsync().catch(() => {});
    }
    Keyboard.dismiss();
    selectTab(tab);
  };

  const bottomPadding = Math.max(insets.bottom, 12);

  return (
    <View
      pointerEvents="box-none"
      className="absolute inset-x-0 bottom-0"
      style={{ paddingHorizontal: 14, paddingBottom: bottomPadding }}
    >
      <GlassSurface
        className="border border-border bg-card"
        fallbackClassName="bg-card"
        style={{
          borderRadius: showComposer ? 28 : 30,
        }}
      >
        <View style={{ padding: 7, gap: showComposer ? 6 : 0 }}>
          {showComposer ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={composerPlaceholder}
              onPress={handleComposerPress}
              className="min-h-[44px] flex-row items-center gap-2.5 rounded-full border border-border bg-screen px-3 active:opacity-80"
            >
              <View className="size-7 items-center justify-center rounded-full">
                <SymbolView name="plus" size={18} tintColorClassName="accent-icon" />
              </View>
              <Text
                numberOfLines={1}
                className="flex-1 font-sans text-[16px] text-foreground-muted"
              >
                {composerPlaceholder}
              </Text>
              <View className="size-8 items-center justify-center rounded-full border border-border bg-subtle">
                <SymbolView name="sparkles" size={15} tintColorClassName="accent-icon" />
              </View>
            </Pressable>
          ) : null}

          <View className="flex-row items-center" accessibilityRole="tablist">
            {NAVIGATION_TAB_ORDER.map((tab) => {
              const selected = !settingsOpen && selectedTab === tab;
              const showBlueDot = tab === "inbox" && needsYouCount > 0;
              return (
                <Pressable
                  key={tab}
                  testID={`muse-tab-${tab}`}
                  accessibilityRole="tab"
                  accessibilityLabel={
                    showBlueDot
                      ? `${WORKSPACE_TAB_LABELS[tab]}, ${needsYouCount} waiting`
                      : WORKSPACE_TAB_LABELS[tab]
                  }
                  accessibilityState={{ selected }}
                  onPress={() => handleSelectTab(tab)}
                  className={
                    selected
                      ? "min-h-[46px] flex-1 items-center justify-center rounded-full bg-thread-selected"
                      : "min-h-[46px] flex-1 items-center justify-center rounded-full"
                  }
                >
                  <View className="relative items-center justify-center">
                    {tab === "bots" ? (
                      <GoatTabGlyph selected={selected} size={23} />
                    ) : (
                      <SymbolView
                        name={
                          tab === "threads"
                            ? "text.alignleft"
                            : tab === "inbox"
                              ? "tray"
                              : "square.grid.2x2"
                        }
                        size={21}
                        tintColorClassName={selected ? "accent-icon" : "accent-icon-muted"}
                      />
                    )}
                    {showBlueDot ? (
                      <View
                        testID="inbox-needs-you-dot"
                        className="absolute -top-1 -right-2 size-2 rounded-full bg-focus"
                      />
                    ) : null}
                  </View>
                </Pressable>
              );
            })}
          </View>
        </View>
      </GlassSurface>
    </View>
  );
}

export { museDockBottomClearance } from "./workspace-tabs-state";
