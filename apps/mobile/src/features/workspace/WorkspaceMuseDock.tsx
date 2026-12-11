import {
  GOAT_BOT_HEAD_PATH,
  GOAT_BOT_HEAD_VIEWBOX,
  goatBotHeadArt,
} from "@goat2/client-runtime/goatBot";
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
import { useSafeGT } from "../../i18n/safeGT";
import { decisionInbox } from "../../state/threads";
import { useMobilePreviewDemoState } from "../showcase/mobilePreviewDemo";
import { NAVIGATION_TAB_ORDER, type NavigationTab } from "./navigation-tab-order";
import { WORKSPACE_TAB_LABELS } from "./navigation-tabs";
import { localizedWorkspaceTabLabel } from "./workspace-tab-labels";
import { useSelectWorkspaceTab } from "./useSelectWorkspaceTab";
import { useWorkspaceTabs } from "./WorkspaceTabsContext";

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
  const inboxSummary = useAtomValue(decisionInbox.summaryAtom);
  const demo = useMobilePreviewDemoState();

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
    if (!settingsOpen && tab === selectedTab) return;
    if (Platform.OS === "ios") {
      void Haptics.selectionAsync().catch(() => {});
    }
    Keyboard.dismiss();
    selectTab(tab);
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

            <View
              className="flex-row items-center"
              accessibilityRole={Platform.OS === "ios" ? "tabbar" : "tablist"}
            >
              {NAVIGATION_TAB_ORDER.map((tab) => {
                const selected = !settingsOpen && selectedTab === tab;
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
                      selected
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
          </View>
        </GlassSurface>
      </View>
    </>
  );
}

export { museDockBottomClearance } from "./workspace-tabs-state";
