import { useIsFocused } from "@react-navigation/native";
import {
  AuthOrchestrationReadScope,
  type EnvironmentId,
  type PreviewSessionSnapshot,
  type ThreadId,
} from "@goat/contracts";
import { previewPdfAssetUrl } from "@goat/shared/preview";
import * as Option from "effect/Option";
import { useCallback, useState } from "react";
import { Image, Pressable, View } from "react-native";
import Animated, { FadeIn, FadeOut, ReduceMotion } from "react-native-reanimated";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import { useSafeGT } from "../../i18n/safeGT";
import { useAppForeground } from "../../lib/appState";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { browserTabTitle } from "./browserTabs";
import { PreviewStreamWebView } from "./PreviewStreamWebView";
import { useThreadServerBrowserTabs } from "../../state/preview";
import {
  useEnvironmentIsGoat2Pen,
  useEnvironmentScope,
  usePreparedConnection,
} from "../../state/session";
import { useGoat2BrowserOwners } from "../../state/goat2PhoneCapabilities";
import { useGoat2LiveView } from "./useGoat2LiveView";

const PLAYER_LONG_SIDE = 184;
const PLAYER_ENTERING = FadeIn.duration(180).reduceMotion(ReduceMotion.System);
const PLAYER_EXITING = FadeOut.duration(120).reduceMotion(ReduceMotion.System);

export function ThreadBrowserFloat(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  /** Whether the environment serves browser tabs. */
  readonly enabled: boolean;
  readonly top: number;
  readonly onOpen: (tabId: string) => void;
  readonly connected?: boolean;
  readonly goat2Enabled?: boolean;
  readonly hasBrowserWork?: boolean;
}) {
  const goat2 = useEnvironmentIsGoat2Pen(props.environmentId);
  return goat2 ? (props.goat2Enabled === false ? null : <Goat2BrowserFloat {...props} />) : <LegacyBrowserFloat {...props} />;
}

function Goat2BrowserFloat(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly top: number;
  readonly onOpen: (tabId: string) => void;
  readonly connected?: boolean;
  readonly hasBrowserWork?: boolean;
}) {
  const gt = useSafeGT();
  const focused = useIsFocused();
  const foreground = useAppForeground();
  const connected = props.connected !== false;
  const canRead = useEnvironmentScope(props.environmentId, AuthOrchestrationReadScope);
  const isRemoteThread = decodeRemoteMachineThreadId(props.threadId) !== null;
  const observed = useGoat2BrowserOwners(props.environmentId, props.threadId, focused && connected);
  const owners = connected ? observed : null;
  const threadKey = `${props.environmentId}\0${props.threadId}`;
  const [seenThread, setSeenThread] = useState<string | null>(null);
  const seenNow = owners !== null && Object.keys(owners.tabs).length > 0;
  if (seenNow && seenThread !== threadKey) setSeenThread(threadKey);
  if (!focused) return null;
  if (!seenNow && seenThread !== threadKey && !props.hasBrowserWork) return null;
  const tabs = owners ? Object.values(owners.tabs) : [];
  const cards = tabs.length ? tabs : [null];
  return (
    <View className="absolute right-3 z-30 gap-2" style={{ top: props.top, width: PLAYER_LONG_SIDE }}>
      {cards.map((tab) => {
        const agent = owners?.ready === true && tab?.owner === "agent";
        const cursor = agent && tab ? owners?.cursors[tab.tabId] : undefined;
        const point = cursor?.point;
        const showCursor = cursor && cursor.phase !== "hidden" && cursor.phase !== "yielded" && point && Number.isFinite(point.fx) && Number.isFinite(point.fy) && point.fx >= 0 && point.fx <= 1 && point.fy >= 0 && point.fy <= 1;
        if (tab !== null) {
          return (
            <Goat2FloatCard
              key={tab.tabId}
              environmentId={props.environmentId} threadId={props.threadId} tabId={tab.tabId}
              machine={owners?.machine} enabled={connected && foreground && !isRemoteThread}
              canStream={canRead} onOpen={props.onOpen}
              cursor={showCursor ? point : undefined}
            />
          );
        }
        return (
          <View key="unknown" className="overflow-hidden rounded-2xl border border-border bg-sheet-solid p-3" style={{ minHeight: 112 }}>
            <View className="flex-1 items-center justify-center gap-2"><SymbolView name="globe" size={18} type="monochrome" /><Text className="text-center text-xs text-foreground-muted">{gt("Browser")}</Text></View>
          </View>
        );
      })}
    </View>
  );
}

function Goat2FloatCard(props: { readonly environmentId: EnvironmentId; readonly threadId: ThreadId; readonly tabId: string; readonly machine?: string; readonly enabled: boolean; readonly canStream: boolean; readonly onOpen: (tabId: string) => void; readonly cursor?: { readonly fx: number; readonly fy: number } }) {
  const gt = useSafeGT();
  const live = useGoat2LiveView({
    environmentId: props.environmentId,
    threadId: props.threadId,
    surface: "browser",
    tabId: props.tabId,
    enabled: props.enabled,
    canStream: props.canStream,
    canControl: false,
  });
  const masked =
    live.unavailableReason === "private" || live.unavailableReason === "permission_denied";
  const frame = live.unavailableReason !== null ? null : live.frame;
  return (
    <View className="overflow-hidden rounded-2xl border border-border bg-sheet-solid">
      <Pressable testID="goat2-browser-float-open" accessibilityRole="button" accessibilityLabel={gt("Open live view")} onPress={() => props.onOpen(props.tabId)} className="p-3 active:opacity-80" style={{ minHeight: 112 }}>
        {frame ? <Image source={{ uri: `data:${frame.mime};base64,${frame.data}` }} resizeMode="contain" style={{ position: "absolute", inset: 0 }} /> : null}
        <View className="flex-row items-center gap-2"><SymbolView name={masked ? "lock" : "globe"} size={18} type="monochrome" /><Text numberOfLines={1} className="font-goat-medium text-sm text-foreground">{gt("Browser")}</Text></View>
        <View className="mt-2 max-w-full flex-row flex-wrap self-start rounded-full border border-border px-2 py-0.5"><Text className="text-xs text-foreground-muted">{gt("in GOAT browser")}</Text>{props.machine ? <Text className="text-xs text-foreground-muted">{" · "}{props.machine}</Text> : null}</View>
        {props.cursor ? <View pointerEvents="none" style={{ position: "absolute", left: `${props.cursor.fx * 100}%`, top: `${props.cursor.fy * 100}%` }}><SymbolView name="cursorarrow" size={16} type="monochrome" accessibilityLabel={gt("Agent cursor")} /></View> : null}
      </Pressable>
      {live.errorMessage ? (
        <View testID="goat2-float-error" className="gap-1.5 border-t border-border bg-background/95 px-3 py-2">
          <Text numberOfLines={2} className="text-xs text-foreground">
            {live.errorMessage}
          </Text>
          <Pressable
            testID="goat2-float-release"
            accessibilityRole="button"
            accessibilityLabel={gt("Release control")}
            onPress={() => {
              void live.cancelAndReleaseControl();
            }}
            className="min-h-[44px] items-center justify-center rounded-xl border border-border bg-sheet-solid px-2.5 active:opacity-80"
          >
            <Text className="font-goat-medium text-xs text-foreground">{gt("Release control")}</Text>
          </Pressable>
        </View>
      ) : null}
    </View>
  );
}

function LegacyBrowserFloat(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly enabled: boolean;
  readonly top: number;
  readonly onOpen: (tabId: string) => void;
}) {
  // Read here rather than by the thread screen, so a list read re-renders only the float.
  const { tabs, loaded } = useThreadServerBrowserTabs(props);
  const [tabId, setTabId] = useState<string | null>(null);
  // The reveal requests already seen, so only a tab revealed after the first
  // list pops the player.
  const [seen, setSeen] = useState<{
    readonly tabs: ReadonlyArray<PreviewSessionSnapshot>;
    readonly reveals: ReadonlyMap<string, string | undefined>;
  } | null>(null);
  if (loaded && seen?.tabs !== tabs) {
    setSeen({
      tabs,
      reveals: new Map(tabs.map((tab) => [tab.tabId, tab.revealRequest?.id])),
    });
    const previous = seen?.reveals;
    const opened =
      previous === undefined
        ? undefined
        : tabs.findLast(
            (tab) =>
              tab.reveal === true &&
              (tab.revealRequest
                ? previous.get(tab.tabId) !== tab.revealRequest.id
                : !previous.has(tab.tabId)),
          );
    if (opened !== undefined) setTabId(opened.tabId);
  }
  const focused = useIsFocused();
  const foreground = useAppForeground();
  const tab = tabs.find((entry) => entry.tabId === tabId) ?? null;
  const onOpen = props.onOpen;
  const open = useCallback(() => {
    if (tabId === null) return;
    setTabId(null);
    onOpen(tabId);
  }, [onOpen, tabId]);
  const close = useCallback(() => setTabId(null), []);
  if (!tab || !focused) return null;
  return (
    <FloatingBrowserPlayer
      environmentId={props.environmentId}
      threadId={props.threadId}
      tab={tab}
      live={foreground}
      top={props.top}
      onOpen={open}
      onClose={close}
    />
  );
}

function FloatingBrowserPlayer(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly tab: PreviewSessionSnapshot;
  readonly live: boolean;
  readonly top: number;
  readonly onOpen: () => void;
  readonly onClose: () => void;
}) {
  const { themeVariables } = useAppearancePreferences();
  const prepared = usePreparedConnection(props.environmentId);
  const httpBaseUrl = Option.isSome(prepared) ? prepared.value.httpBaseUrl : null;
  const [viewport, setViewport] = useState<{ width: number; height: number } | null>(null);
  const aspect = Math.min(Math.max(viewport ? viewport.width / viewport.height : 16 / 10, 0.5), 2);
  const width = aspect >= 1 ? PLAYER_LONG_SIDE : Math.round(PLAYER_LONG_SIDE * aspect);
  const height = Math.round(width / aspect);
  const background = themeVariables["--color-sheet-solid"];
  return (
    <Animated.View
      entering={PLAYER_ENTERING}
      exiting={PLAYER_EXITING}
      className="absolute right-3 z-30 overflow-hidden rounded-2xl border border-border shadow-md shadow-black/20"
      style={{ top: props.top, width, height, backgroundColor: background }}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`Open browser, ${browserTabTitle(props.tab)}`}
        accessibilityHint="Opens the browser tab full screen"
        onPress={props.onOpen}
        className="flex-1"
      >
        <View pointerEvents="none" className="flex-1">
          <PreviewStreamWebView
            environmentId={props.environmentId}
            threadId={props.threadId}
            tabId={props.tab.tabId}
            pdfUri={
              props.tab.navStatus._tag === "Success"
                ? previewPdfAssetUrl(props.tab.navStatus.url, httpBaseUrl)
                : null
            }
            interactive={false}
            background={background}
            compact
            paused={!props.live}
            onViewport={setViewport}
            onGone={props.onClose}
          />
        </View>
      </Pressable>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Close floating preview"
        hitSlop={8}
        onPress={props.onClose}
        className="absolute right-1.5 top-1.5 size-6 items-center justify-center rounded-full bg-black/55"
      >
        <SymbolView name="xmark" size={11} tintColor="#ffffff" type="monochrome" />
      </Pressable>
    </Animated.View>
  );
}
