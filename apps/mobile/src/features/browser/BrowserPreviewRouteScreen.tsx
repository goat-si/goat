import { SheetHeader } from "../../components/ui/SheetHeader";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { useIsFocused, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { createNativeStackNavigator } from "@react-navigation/native-stack";
import { EnvironmentId, ThreadId, type PreviewSessionSnapshot } from "@goat/contracts";
import { normalizePreviewUrl, previewPdfAssetUrl } from "@goat/shared/preview";
import * as Option from "effect/Option";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  Image,
  Platform,
  Pressable,
  TextInput,
  View,
  type GestureResponderEvent,
  type LayoutChangeEvent,
} from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { ControlPill } from "../../components/ui/ControlPill";
import { useAppForeground } from "../../lib/appState";
import { AppBar } from "../../components/ui/AppBar";

import { useEnvironmentServerConfig } from "../../state/entities";
import { useGoat2BrowserOwners } from "../../state/goat2PhoneCapabilities";
import { useThreadServerBrowserTabs } from "../../state/preview";
import { useEnvironmentIsGoat2Pen, usePreparedConnection } from "../../state/session";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { BrowserTabMenu } from "./BrowserTabMenu";
import { browserTabTitle, browserTabUrl, latestBrowserTab } from "./browserTabs";
import {
  PreviewStreamWebView,
  type PreviewPictureInPictureState,
  type PreviewStreamRef,
} from "./PreviewStreamWebView";
import { liveViewCursorPosition } from "./liveViewCoords";
import {
  mapLiveViewTouchToPoint,
  useGoat2LiveView,
  type Goat2LiveViewSurface,
} from "./useGoat2LiveView";
import { useSafeGT } from "../../i18n/safeGT";

const BrowserPreviewStack = createNativeStackNavigator<{ BrowserPreview: undefined }>();

const NO_PICTURE_IN_PICTURE: PreviewPictureInPictureState = { supported: false, active: false };

type BrowserPreviewRouteScreenProps = StaticScreenProps<{
  readonly environmentId: string;
  readonly threadId: string;
  readonly tabId?: string;
  readonly surface?: Goat2LiveViewSurface;
}>;

export function BrowserPreviewRouteScreen({ route }: BrowserPreviewRouteScreenProps) {
  const navigation = useNavigation();
  const onClose = useCallback(() => navigation.goBack(), [navigation]);
  const { environmentId, threadId } = route.params;
  if (!environmentId?.trim() || !threadId?.trim()) {
    return <BrowserUnavailableScreen onClose={onClose} />;
  }
  const envId = EnvironmentId.make(environmentId);
  const tid = ThreadId.make(threadId);
  const surface: Goat2LiveViewSurface = route.params.surface === "desktop" ? "desktop" : "browser";
  return (
    <View collapsable={false} className="flex-1 bg-sheet">
      <BrowserPreviewStack.Navigator
        screenOptions={{
          headerShown: Platform.OS === "ios",
          headerBackVisible: false,
          headerShadowVisible: false,
          headerTransparent: false,
          headerTitleStyle: { fontSize: 17, fontWeight: "600" },
        }}
      >
        <BrowserPreviewStack.Screen name="BrowserPreview">
          {() => (
            <BrowserPreviewRouteContent
              environmentId={envId}
              threadId={tid}
              initialTabId={route.params.tabId ?? null}
              surface={surface}
              onClose={onClose}
            />
          )}
        </BrowserPreviewStack.Screen>
      </BrowserPreviewStack.Navigator>
    </View>
  );
}

function BrowserPreviewRouteContent(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly initialTabId: string | null;
  readonly surface: Goat2LiveViewSurface;
  readonly onClose: () => void;
}) {
  const isGoat2 = useEnvironmentIsGoat2Pen(props.environmentId);
  if (isGoat2) {
    return <Goat2LiveViewScreen {...props} />;
  }
  return (
    <BrowserPreviewScreen
      environmentId={props.environmentId}
      threadId={props.threadId}
      initialTabId={props.initialTabId}
      onClose={props.onClose}
    />
  );
}

function Goat2LiveViewScreen({
  environmentId,
  threadId,
  initialTabId,
  surface,
  onClose,
}: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly initialTabId: string | null;
  readonly surface: Goat2LiveViewSurface;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const { themeVariables } = useAppearancePreferences();
  const focused = useIsFocused();
  const foreground = useAppForeground();
  const live = focused && foreground;
  const owners = useGoat2BrowserOwners(environmentId, threadId, surface === "browser" && live);
  const agentTabs =
    surface === "browser" && owners?.ready
      ? Object.values(owners.tabs).filter((tab) => tab.owner === "agent")
      : [];
  const [selectedTabId, setSelectedTabId] = useState<string | null>(initialTabId);
  const activeTabId =
    surface === "browser"
      ? (selectedTabId ?? agentTabs[0]?.tabId ?? null)
      : null;

  const liveView = useGoat2LiveView({
    environmentId,
    threadId,
    surface,
    tabId: activeTabId,
    enabled: live,
  });

  const [layout, setLayout] = useState<{ readonly width: number; readonly height: number }>({
    width: 0,
    height: 0,
  });
  const [textDraft, setTextDraft] = useState("");
  const inControl = liveView.control?.controller === "you" && liveView.control.canOperate;
  const screenTitle = surface === "desktop" ? gt("Desktop") : gt("Browser");

  const handleViewportLayout = (event: LayoutChangeEvent) => {
    const { width, height } = event.nativeEvent.layout;
    if (width > 0 && height > 0) {
      setLayout({ width, height });
    }
  };

  const handleViewportPress = (event: GestureResponderEvent) => {
    if (!inControl || liveView.frame === null) return;
    const viewportWidth =
      liveView.control?.viewportWidth ?? liveView.frame.viewportWidth ?? liveView.frame.width;
    const viewportHeight =
      liveView.control?.viewportHeight ?? liveView.frame.viewportHeight ?? liveView.frame.height;
    const pt = mapLiveViewTouchToPoint(
      event.nativeEvent.locationX,
      event.nativeEvent.locationY,
      layout.width,
      layout.height,
      viewportWidth,
      viewportHeight,
      liveView.frame.width,
      liveView.frame.height,
    );
    if (pt === null) return;
    void liveView.sendInput({
      type: "mouse",
      action: "down",
      x: pt.x,
      y: pt.y,
      button: "left",
      buttons: 1,
      clickCount: 1,
      modifiers: 0,
    });
    void liveView.sendInput({
      type: "mouse",
      action: "up",
      x: pt.x,
      y: pt.y,
      button: "left",
      buttons: 0,
      clickCount: 1,
      modifiers: 0,
    });
  };

  const handleSendText = () => {
    if (!inControl || textDraft.length === 0) return;
    const text = textDraft;
    setTextDraft("");
    void liveView.sendInput({ type: "text", text });
  };

  const unavailableMessage =
    liveView.unavailableReason === "person_in_control"
      ? gt("A person is in control")
      : liveView.unavailableReason === "disconnected"
        ? gt("Browser viewer stopped. Reconnect to try again.")
        : gt("Browser viewer could not load. Reconnect to try again.");

  const cursorPoint = liveView.frame?.cursorState?.point;
  const showCursor =
    !inControl &&
    liveView.frame?.cursorState?.phase !== "hidden" &&
    liveView.frame?.cursorState?.phase !== "yielded" &&
    cursorPoint !== undefined &&
    Number.isFinite(cursorPoint.fx) &&
    Number.isFinite(cursorPoint.fy) &&
    cursorPoint.fx >= 0 &&
    cursorPoint.fx <= 1 &&
    cursorPoint.fy >= 0 &&
    cursorPoint.fy <= 1;
  const cursorStyle =
    showCursor && cursorPoint !== undefined && liveView.frame !== null
      ? liveViewCursorPosition(
          cursorPoint.fx,
          cursorPoint.fy,
          layout.width,
          layout.height,
          liveView.frame.width,
          liveView.frame.height,
        )
      : null;

  return (
    <View testID="goat2-live-view-screen" className="flex-1 bg-sheet" style={{ paddingBottom: insets.bottom }}>
      <AppBar
        title={screenTitle}
        sidebar={false}
        onBack={onClose}
        options={{ headerBackVisible: false }}
        actions={[]}
        menus={
          agentTabs.length > 1
            ? [
                {
                  title: gt("Tabs"),
                  icon: "square.on.square",
                  items: agentTabs.map((entry, idx) => ({
                    id: entry.tabId,
                    title: `${gt("Browser")} ${idx + 1}`,
                    selected: entry.tabId === activeTabId,
                    onPress: () => setSelectedTabId(entry.tabId),
                  })),
                },
              ]
            : []
        }
      />
      {Platform.OS === "ios" ? (
        <SheetHeader
          title={screenTitle}
          onClose={onClose}
          accessibilityLabel={gt("Close browser")}
        />
      ) : null}

      <View className="flex-1 items-center justify-center px-3 py-2">
        {liveView.frame !== null ? (
          <Pressable
            testID="goat2-live-view-viewport"
            disabled={!inControl}
            onPress={handleViewportPress}
            onLayout={handleViewportLayout}
            className="w-full overflow-hidden rounded-xl border border-border bg-card"
            style={{
              aspectRatio:
                liveView.frame.height > 0 ? liveView.frame.width / liveView.frame.height : 16 / 10,
              maxHeight: "100%",
            }}
          >
            <Image
              testID="goat2-live-view-image"
              source={{ uri: `data:${liveView.frame.mime};base64,${liveView.frame.data}` }}
              resizeMode="contain"
              style={{ width: "100%", height: "100%" }}
            />
            {cursorStyle !== null ? (
              <View
                testID="goat2-live-view-cursor"
                pointerEvents="none"
                style={{
                  position: "absolute",
                  left: cursorStyle.left,
                  top: cursorStyle.top,
                }}
              >
                <SymbolView
                  name="cursorarrow"
                  size={16}
                  type="monochrome"
                  accessibilityLabel={gt("Agent cursor")}
                />
              </View>
            ) : null}
          </Pressable>
        ) : liveView.unavailableReason !== null ? (
          <View testID="goat2-live-view-unavailable" className="items-center gap-2 px-6">
            <SymbolView
              name={liveView.unavailableReason === "person_in_control" ? "person.crop.circle" : "lock"}
              size={22}
              type="monochrome"
            />
            <Text className="text-center text-sm text-foreground-muted">{unavailableMessage}</Text>
          </View>
        ) : (
          <AppActivityIndicator color={themeVariables["--color-icon"]} />
        )}
      </View>

      <View className="gap-2 border-t border-border bg-card px-3 py-2.5">
        {liveView.errorMessage !== null ? (
          <Text testID="goat2-live-view-error" className="text-xs text-danger-foreground">
            {liveView.errorMessage}
          </Text>
        ) : null}
        <View className="flex-row items-center justify-between gap-2">
          {surface === "browser" ? (
            <View className="flex-row items-center gap-1">
              <ControlPill
                icon="chevron.left"
                accessibilityLabel={gt("Back")}
                disabled={!inControl}
                onPress={() => void liveView.sendInput({ type: "history", direction: "back" })}
              />
              <ControlPill
                icon="chevron.right"
                accessibilityLabel={gt("Forward")}
                disabled={!inControl}
                onPress={() => void liveView.sendInput({ type: "history", direction: "forward" })}
              />
              <ControlPill
                icon="arrow.clockwise"
                accessibilityLabel={gt("Reload page")}
                disabled={!inControl}
                onPress={() => void liveView.sendInput({ type: "reload" })}
              />
            </View>
          ) : (
            <Text className="text-xs text-foreground-muted">
              {inControl ? gt("Release control") : gt("Take control to respond.")}
            </Text>
          )}
          <Pressable
            testID={inControl ? "goat2-live-view-release-control" : "goat2-live-view-take-control"}
            accessibilityRole="button"
            accessibilityLabel={inControl ? gt("Release control") : gt("Take control")}
            disabled={liveView.busy}
            onPress={() => void (inControl ? liveView.releaseControl() : liveView.takeControl())}
            className="min-h-[38px] flex-row items-center justify-center rounded-full border border-border bg-subtle px-4 py-1.5 active:opacity-80"
          >
            <Text className="font-goat-semibold text-xs text-foreground">
              {inControl ? gt("Release control") : gt("Take control")}
            </Text>
          </Pressable>
        </View>
        {inControl ? (
          <View className="flex-row items-center gap-2">
            <TextInput
              testID="goat2-live-view-text-input"
              value={textDraft}
              onChangeText={setTextDraft}
              onSubmitEditing={handleSendText}
              placeholder={gt("Take control to respond.")}
              placeholderTextColorClassName="accent-placeholder"
              autoCapitalize="none"
              autoCorrect={false}
              returnKeyType="send"
              className="h-10 min-w-0 flex-1 rounded-full border border-input-border bg-input px-4 font-sans text-sm text-foreground"
            />
            <Pressable
              testID="goat2-live-view-send-text"
              accessibilityRole="button"
              accessibilityLabel={gt("Send")}
              disabled={textDraft.length === 0}
              onPress={handleSendText}
              className="min-h-[38px] items-center justify-center rounded-full border border-border bg-subtle px-4 py-1.5 active:opacity-80"
            >
              <Text className="font-goat-semibold text-xs text-foreground">{gt("Send")}</Text>
            </Pressable>
          </View>
        ) : null}
      </View>
    </View>
  );
}

function BrowserUnavailableScreen({ onClose }: { readonly onClose: () => void }) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  return (
    <View
      className="flex-1 bg-sheet"
      style={{ paddingTop: insets.top, paddingBottom: insets.bottom }}
    >
      <SheetHeader
        title={gt("Browser")}
        onClose={onClose}
        accessibilityLabel={gt("Close browser")}
      />
    </View>
  );
}

function BrowserPreviewScreen({
  environmentId,
  threadId,
  initialTabId,
  onClose,
}: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly initialTabId: string | null;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const { themeVariables } = useAppearancePreferences();
  const prepared = usePreparedConnection(environmentId);
  const httpBaseUrl = Option.isSome(prepared) ? prepared.value.httpBaseUrl : null;
  const focused = useIsFocused();
  const foreground = useAppForeground();
  const [selectedTabId, setSelectedTabId] = useState(initialTabId);
  const [pictureInPicture, setPictureInPicture] = useState(NO_PICTURE_IN_PICTURE);
  const [streaming, setStreaming] = useState(false);
  const [canControl, setCanControl] = useState(false);
  const streamRef = useRef<PreviewStreamRef>(null);
  const { tabs, loaded } = useThreadServerBrowserTabs({ environmentId, threadId, enabled: true });
  const tab = tabs.find((entry) => entry.tabId === selectedTabId) ?? latestBrowserTab(tabs);
  const pdfUri =
    tab?.navStatus._tag === "Success" ? previewPdfAssetUrl(tab.navStatus.url, httpBaseUrl) : null;
  const tabId = tab?.tabId ?? null;
  if (tabId !== null && tabId !== selectedTabId) {
    setPictureInPicture(NO_PICTURE_IN_PICTURE);
    setSelectedTabId(tabId);
  }
  useEffect(() => {
    if (focused && loaded && tabs.length === 0) onClose();
  }, [focused, loaded, tabs.length, onClose]);
  const onPictureInPicture = useCallback(
    (state: PreviewPictureInPictureState, detail?: string) => {
      setPictureInPicture({ supported: state.supported, active: state.active });
      if (detail) Dialog.alert(gt("Picture in picture is unavailable"), detail);
    },
    [gt],
  );
  const selectTab = (next: string) => {
    setPictureInPicture(NO_PICTURE_IN_PICTURE);
    setSelectedTabId(next);
  };
  const live = (focused && foreground) || pictureInPicture.active;

  return (
    <View className="flex-1 bg-sheet" style={{ paddingBottom: insets.bottom }}>
      <AppBar
        title={tab ? browserTabTitle(tab) : gt("Browser")}
        sidebar={false}
        onBack={onClose}
        options={{ headerBackVisible: false }}
        actions={
          // Android WebView cannot play video in picture in picture.
          Platform.OS === "ios" &&
          pictureInPicture.supported &&
          (pictureInPicture.active || pdfUri === null)
            ? [
                {
                  accessibilityLabel: pictureInPicture.active
                    ? gt("Exit picture in picture")
                    : gt("Picture in picture"),
                  icon: {
                    ios: pictureInPicture.active ? "pip.exit" : "pip.enter",
                    android: "visibility",
                  },
                  selected: pictureInPicture.active,
                  onPress: () => streamRef.current?.togglePictureInPicture(),
                },
              ]
            : []
        }
        menus={
          tabs.length > 1
            ? [
                {
                  title: gt("Tabs"),
                  icon: "square.on.square",
                  items: tabs.map((entry) => ({
                    id: entry.tabId,
                    title: browserTabTitle(entry),
                    subtitle: browserTabUrl(entry),
                    selected: entry.tabId === tabId,
                    onPress: () => selectTab(entry.tabId),
                  })),
                },
              ]
            : []
        }
      />
      {Platform.OS === "ios" ? (
        <SheetHeader
          title={tab ? browserTabTitle(tab) : gt("Browser")}
          onClose={onClose}
          accessibilityLabel={gt("Close browser")}
        />
      ) : null}
      {tab ? (
        <>
          <BrowserAddressBar
            key={`address:${tab.tabId}`}
            environmentId={environmentId}
            tab={tab}
            streaming={streaming}
            ready={streaming && canControl}
            onCommand={(input) => streamRef.current?.command(input)}
            onPaste={() => streamRef.current?.paste()}
          />
          {live ? (
            <PreviewStreamWebView
              key={`stream:${tab.tabId}`}
              environmentId={environmentId}
              threadId={threadId}
              tabId={tab.tabId}
              pdfUri={pdfUri}
              ref={streamRef}
              interactive
              background={themeVariables["--color-sheet-solid"]}
              onPictureInPicture={onPictureInPicture}
              onStreamingChange={setStreaming}
              onControl={(control) => setCanControl(control?.controller === "you")}
            />
          ) : (
            <View className="flex-1" />
          )}
        </>
      ) : (
        <View className="flex-1 items-center justify-center">
          {focused && foreground ? (
            <AppActivityIndicator color={themeVariables["--color-icon"]} />
          ) : null}
        </View>
      )}
    </View>
  );
}

function BrowserAddressBar({
  environmentId,
  tab,
  ready,
  streaming,
  onCommand,
  onPaste,
}: {
  readonly environmentId: EnvironmentId;
  readonly tab: PreviewSessionSnapshot;
  readonly ready: boolean;
  readonly streaming: boolean;
  readonly onCommand: PreviewStreamRef["command"];
  readonly onPaste: () => void;
}) {
  const gt = useSafeGT();
  const url = browserTabUrl(tab);
  const [draft, setDraft] = useState<string | null>(null);
  const serverConfig = useEnvironmentServerConfig(environmentId);
  // Stop reaches the page only on servers that say so; older ones ignore it.
  const stoppable =
    tab.navStatus._tag === "Loading" &&
    serverConfig?.environment.capabilities.serverBrowserStopLoading === true;
  const submit = () => {
    const value = draft ?? url;
    setDraft(null);
    try {
      onCommand({ type: "navigate", url: normalizePreviewUrl(value) });
    } catch {
      Dialog.alert(gt("Could not open this address"), gt("Enter an http or https URL."));
    }
  };
  return (
    <View className="flex-row items-center gap-1 px-2 pb-2">
      <ControlPill
        icon="chevron.left"
        accessibilityLabel={gt("Back")}
        disabled={!ready || !tab.canGoBack}
        onPress={() => onCommand({ type: "history", delta: -1 })}
      />
      <ControlPill
        icon="chevron.right"
        accessibilityLabel={gt("Forward")}
        disabled={!ready || !tab.canGoForward}
        onPress={() => onCommand({ type: "history", delta: 1 })}
      />
      <TextInput
        accessibilityLabel={gt("Address")}
        editable={ready}
        value={draft ?? url}
        onChangeText={setDraft}
        onBlur={() => setDraft(null)}
        onSubmitEditing={submit}
        placeholder={gt("Enter a URL")}
        placeholderTextColorClassName="accent-placeholder"
        autoCapitalize="none"
        autoCorrect={false}
        keyboardType="url"
        returnKeyType="go"
        selectTextOnFocus
        lineBreakModeIOS="tail"
        className="h-10 min-w-0 flex-1 rounded-full border border-input-border bg-input px-4 font-sans text-sm text-foreground"
      />
      <ControlPill
        icon={stoppable ? "xmark" : "arrow.clockwise"}
        accessibilityLabel={stoppable ? gt("Stop loading") : gt("Reload page")}
        disabled={!ready}
        onPress={() => onCommand(stoppable ? { type: "stopLoading" } : { type: "reload" })}
      />
      <BrowserTabMenu
        environmentId={environmentId}
        tab={tab}
        streaming={streaming}
        onPaste={ready ? onPaste : undefined}
      />
    </View>
  );
}
