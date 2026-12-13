import {
  GOAT_BOT_HEAD_PATH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotHeadArt,
} from "@goat2/client-runtime/goatBot";
import { useNavigation } from "@react-navigation/native";
import * as Haptics from "expo-haptics";
import { startTransition, use, useLayoutEffect, useMemo, useOptimistic, useState } from "react";
import { I18nManager, Keyboard, Platform, Pressable, View } from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import { useKeyboardState } from "react-native-keyboard-controller";
import Animated, { useAnimatedStyle, useReducedMotion } from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { useSafeGT } from "../../i18n/safeGT";
import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";
import { decisionInbox } from "../../state/threads";
import { useAtomValueWhileVisible } from "../../state/use-visible-atom-value";
import { useMobilePreviewDemoState } from "../showcase/mobilePreviewDemo";
import { NAVIGATION_TAB_ORDER, type NavigationTab } from "./navigation-tab-order";
import { WORKSPACE_TAB_LABELS } from "./navigation-tabs";
import { localizedWorkspaceTabLabel } from "./workspace-tab-labels";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";
import {
  dockIndicator,
  dockSlotAt,
  dockTouchDown,
  dockTouchUp,
  pressDockIndicator,
  syncDockIndicator,
} from "./workspace-dock-indicator";

const RTL = I18nManager.isRTL;
/** The tab row's last measured size: a dock mounting in another native slot starts with the pill drawn at once. */
let lastRow = { width: 0, height: 0 };

const ThemedPath = withUniwind(Path);

function GoatTabGlyph(props: { readonly selected: boolean; readonly size?: number }) {
  const size = props.size ?? 20;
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
          <ThemedPath d={art.eyes} colorClassName="accent-screen" fill="currentColor" />
        ) : null}
      </Svg>
    </View>
  );
}

/**
 * GOAT 2 floating bottom dock:
 * - Bots & Threads tabs show the thumb-zone composer row ("Message GOAT" / "New thread")
 * - Inbox & Library tabs show the labeled 4-tab bar alone.
 * - Only the Inbox tab carries the semantic attention dot when items wait.
 */
export function WorkspaceMuseDock(props: {
  readonly onNewTask: () => void;
  readonly onMessageGoat?: () => void;
  /** Opens the terminal launcher; the Threads composer row asks for it while the Terminals filter is on. */
  readonly onNewTerminal?: () => void;
  readonly composer?: "thread" | "terminal";
}) {
  const gt = useSafeGT();
  const workspace = useWorkspaceTabs();
  const selectTab = useSelectWorkspaceTab();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const keyboardVisible = useKeyboardState((state) => state.isVisible);
  const inboxSummary = useAtomValueWhileVisible(decisionInbox.summaryAtom, true);
  const demo = useMobilePreviewDemoState();
  const reduceMotion = useReducedMotion();
  // iOS keeps a dock in every retained native tab slot; only the visible slot's dock drives the shared pill (Android
  // has one dock and no slot context).
  const drivesPill = use(NativeWorkspaceTabActivityContext)?.active ?? true;
  const committedTab = workspace && !workspace.settingsOpen ? workspace.state.selectedTab : null;
  // The tab the dock shows: the tapped one from the press until the switch commits (or is dropped).
  const [shownTab, showTab] = useOptimistic<NavigationTab | null>(committedTab);
  const [row, setRow] = useState(() => lastRow);
  const rowWidth = row.width;
  const indicator = dockIndicator();
  const position = indicator.position;
  const slotWidth = rowWidth / NAVIGATION_TAB_ORDER.length;
  const pillStyle = useAnimatedStyle(() => ({
    width: slotWidth,
    transform: [{ translateX: position.value * slotWidth * (RTL ? -1 : 1) }],
  }));
  // UI-thread tap path: a tap that lifts on the tab it went down on moves the pill on touch-up, even while the JS
  // thread is busy. The gesture never activates, so it cancels nothing; the Pressable still selects the tab (and
  // serves accessibility) on the JS thread.
  const pillTouch = useMemo(() => {
    const tabCount = NAVIGATION_TAB_ORDER.length;
    const { width, height } = row;
    const animate = !reduceMotion;
    return Gesture.Manual()
      .enabled(drivesPill)
      .onTouchesDown((event) => {
        "worklet";
        const touch = event.changedTouches[0];
        const inRow = touch !== undefined && touch.y >= 0 && touch.y <= height;
        // Only the first finger starts a tap; a second finger would otherwise replace it.
        if (touch === undefined || event.allTouches.length > 1) return;
        dockTouchDown(indicator, touch.id, inRow ? dockSlotAt(touch.x, width, tabCount, RTL) : -1);
      })
      .onTouchesUp((event, manager) => {
        "worklet";
        const touch = event.changedTouches[0];
        const inRow = touch !== undefined && touch.y >= 0 && touch.y <= height;
        if (touch !== undefined) {
          dockTouchUp(indicator, touch.id, inRow ? dockSlotAt(touch.x, width, tabCount, RTL) : -1, animate);
        }
        manager.fail();
      })
      .onTouchesCancelled(() => {
        "worklet";
        // A system gesture or a call took the touch: no tap.
        dockTouchDown(indicator, -1, -1);
      });
  }, [row, reduceMotion, drivesPill, indicator]);
  const committedIndex = committedTab === null ? -1 : NAVIGATION_TAB_ORDER.indexOf(committedTab);
  // oxlint-disable-next-line goat/react-effect-budget -- moves the shared UI-thread pill when the tab changes without a dock tap (deep link, Back, another bar)
  useLayoutEffect(() => {
    if (!drivesPill || shownTab !== committedTab) return;
    syncDockIndicator(committedIndex, { animate: !reduceMotion });
  }, [drivesPill, shownTab, committedTab, committedIndex, workspace, reduceMotion]);

  if (!workspace || keyboardVisible) return null;

  const selectedTab = workspace.state.selectedTab;
  const settingsOpen = workspace.settingsOpen;
  const showComposer = !settingsOpen && (selectedTab === "bots" || selectedTab === "threads");
  const needsYouCount = demo.enabled ? demo.inbox.length : inboxSummary.count;
  const terminalComposer =
    selectedTab === "threads" && props.composer === "terminal" && props.onNewTerminal !== undefined;
  const composerPlaceholder =
    selectedTab === "bots" ? gt("Message GOAT") : terminalComposer ? gt("New terminal") : gt("New thread");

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
    if (terminalComposer) {
      props.onNewTerminal?.();
      return;
    }
    props.onNewTask();
  };

  const handleSelectTab = (tab: NavigationTab) => {
    // Every press is counted, a re-tap included, so the UI-thread and JS tap counts stay aligned.
    pressDockIndicator(NAVIGATION_TAB_ORDER.indexOf(tab), { animate: !reduceMotion });
    // Compare with the shown tab: going back to the committed tab while a switch is pending is a real tap.
    if (tab === shownTab) return;
    if (Platform.OS === "ios") {
      void Haptics.selectionAsync().catch(() => {});
    }
    Keyboard.dismiss();
    // Leaving Settings also closes its route in the navigation store, which React always renders at once; selecting
    // the tab in the same render keeps the two in one commit.
    if (settingsOpen) {
      selectTab(tab);
      return;
    }
    // The switch renders as a transition: the dock paints the tapped tab first, and a later tap interrupts
    // a switch that is still rendering instead of waiting behind it.
    startTransition(() => {
      showTab(tab);
      selectTab(tab);
    });
  };

  const bottomPadding = Math.max(insets.bottom, 12);

  return (
    <>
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
              <View className="flex-row items-center gap-2">
                <Pressable
                  testID={terminalComposer ? "muse-new-terminal" : "muse-composer"}
                  accessibilityRole="button"
                  accessibilityLabel={composerPlaceholder}
                  onPress={handleComposerPress}
                  className="min-h-[44px] android:min-h-[48px] flex-1 flex-row items-center gap-2 rounded-full border border-border bg-screen px-3 active:opacity-80"
                >
                  <View className="size-6 items-center justify-center rounded-full">
                    <SymbolView name="plus" size={17} tintColorClassName="accent-icon" />
                  </View>
                  <Text
                    numberOfLines={1}
                    className="flex-1 font-sans text-[15px] text-foreground-muted"
                  >
                    {composerPlaceholder}
                  </Text>
                </Pressable>
              </View>
            ) : null}

            <GestureDetector gesture={pillTouch}>
              <View
                className="flex-row items-center"
                accessibilityRole={Platform.OS === "ios" ? "tabbar" : "tablist"}
                onLayout={(event) => {
                  const { width, height } = event.nativeEvent.layout;
                  lastRow = { width, height };
                  setRow((current) =>
                    current.width === width && current.height === height ? current : { width, height },
                  );
                }}
              >
                {shownTab !== null && rowWidth > 0 ? (
                  <Animated.View
                    testID="muse-tab-indicator"
                    pointerEvents="none"
                    accessibilityElementsHidden
                    importantForAccessibility="no-hide-descendants"
                    className="absolute inset-y-0 start-0 rounded-full bg-thread-selected"
                    style={pillStyle}
                  />
                ) : null}
                {NAVIGATION_TAB_ORDER.map((tab) => {
                  const selected = shownTab === tab;
                  const showAttentionDot = tab === "inbox" && needsYouCount > 0;
                  const tabLabel = localizedWorkspaceTabLabel(tab, gt) || WORKSPACE_TAB_LABELS[tab];
                  return (
                    <Pressable
                      key={tab}
                      testID={`muse-tab-${tab}`}
                      accessibilityRole={Platform.OS === "ios" ? "button" : "tab"}
                      accessibilityLabel={
                        showAttentionDot
                          ? gt("{label}, {count} waiting", {
                              label: tabLabel,
                              count: needsYouCount,
                            })
                          : tabLabel
                      }
                      accessibilityState={{ selected }}
                      onPress={() => handleSelectTab(tab)}
                      className={
                        selected && rowWidth === 0
                          ? "min-h-[48px] flex-1 items-center justify-center gap-0.5 rounded-full bg-thread-selected py-1"
                          : "min-h-[48px] flex-1 items-center justify-center gap-0.5 rounded-full py-1"
                      }
                    >
                      <View className="relative items-center justify-center">
                        {tab === "bots" ? (
                          <GoatTabGlyph selected={selected} size={20} />
                        ) : (
                          <SymbolView
                            name={
                              tab === "threads"
                                ? "text.alignleft"
                                : tab === "inbox"
                                  ? "tray"
                                  : "square.grid.2x2"
                            }
                            size={19}
                            tintColorClassName={selected ? "accent-icon" : "accent-icon-muted"}
                          />
                        )}
                        {showAttentionDot ? (
                          <View
                            testID="inbox-needs-you-dot"
                            className="absolute -top-1 -right-2 size-2 rounded-full bg-attention"
                          />
                        ) : null}
                      </View>
                      <Text
                        numberOfLines={1}
                        className={
                          selected
                            ? "font-goat-medium text-2xs text-foreground"
                            : "font-sans text-2xs text-foreground-muted"
                        }
                      >
                        {tabLabel}
                      </Text>
                    </Pressable>
                  );
                })}
              </View>
            </GestureDetector>
          </View>
        </GlassSurface>
      </View>
    </>
  );
}

export { museDockBottomClearance } from "./workspace-tabs-state";
