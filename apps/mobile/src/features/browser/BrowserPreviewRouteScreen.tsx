import { SheetHeader } from "../../components/ui/SheetHeader";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import * as Dialog from "../../components/ui/Dialog";
import { useIsFocused, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { createNativeStackNavigator } from "@react-navigation/native-stack";
import {
  isRemoteGoat2ThreadId,
  type PreviewFrameSurface,
} from "@goat/client-runtime/goat2/live-view";
import { EnvironmentId, ThreadId, type PreviewSessionSnapshot } from "@goat/contracts";
import { normalizePreviewUrl, previewPdfAssetUrl } from "@goat/shared/preview";
import * as Option from "effect/Option";
import { useCallback, useEffect, useRef, useState } from "react";
import { Platform, TextInput, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { ControlPill } from "../../components/ui/ControlPill";
import { useGT } from "../../i18n/I18nProvider";
import { useAppForeground } from "../../lib/appState";
import { AppBar } from "../../components/ui/AppBar";

import { useEnvironmentServerConfig } from "../../state/entities";
import {
  GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
  GOAT2_PHONE_CAPABILITY_DESKTOP_LIVE_VIEW_CONTROL,
  GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
  hasGoat2PhoneCapability,
  useGoat2PhoneCapabilities,
} from "../../state/goat2PhoneCapabilities";
import { useThreadServerBrowserTabs } from "../../state/preview";
import { usePreparedConnection } from "../../state/session";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { BrowserTabMenu } from "./BrowserTabMenu";
import { browserTabTitle, browserTabUrl, latestBrowserTab } from "./browserTabs";
import { Goat2LiveViewWebView, type Goat2LiveViewRef } from "./Goat2LiveViewWebView";
import {
  PreviewStreamWebView,
  type PreviewPictureInPictureState,
  type PreviewStreamRef,
} from "./PreviewStreamWebView";
import { useGoat2LiveViewThreadTarget } from "./useGoat2LiveViewBridge";

const BrowserPreviewStack = createNativeStackNavigator<{ BrowserPreview: undefined }>();

const NO_PICTURE_IN_PICTURE: PreviewPictureInPictureState = { supported: false, active: false };

type BrowserPreviewRouteScreenProps = StaticScreenProps<{
  readonly environmentId: string;
  readonly threadId: string;
  readonly tabId?: string;
  readonly surface?: PreviewFrameSurface;
}>;

export function BrowserPreviewRouteScreen({ route }: BrowserPreviewRouteScreenProps) {
  const navigation = useNavigation();
  const onClose = useCallback(() => navigation.goBack(), [navigation]);
  const { environmentId, threadId, surface } = route.params;
  if (!environmentId?.trim() || !threadId?.trim()) {
    return <BrowserUnavailableScreen onClose={onClose} />;
  }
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
              environmentId={EnvironmentId.make(environmentId)}
              threadId={ThreadId.make(threadId)}
              initialTabId={route.params.tabId ?? null}
              requestedSurface={surface ?? null}
              onClose={onClose}
            />
          )}
        </BrowserPreviewStack.Screen>
      </BrowserPreviewStack.Navigator>
    </View>
  );
}

function BrowserPreviewRouteContent({
  environmentId,
  threadId,
  initialTabId,
  requestedSurface,
  onClose,
}: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly initialTabId: string | null;
  readonly requestedSurface: PreviewFrameSurface | null;
  readonly onClose: () => void;
}) {
  const phoneCaps = useGoat2PhoneCapabilities(environmentId, true);
  const { themeVariables } = useAppearancePreferences();
  if (!phoneCaps.loaded) {
    return (
      <View className="flex-1 items-center justify-center bg-sheet">
        <AppActivityIndicator color={themeVariables["--color-icon"]} />
      </View>
    );
  }
  const hasGoat2Browser = hasGoat2PhoneCapability(
    phoneCaps.capabilities,
    GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
  );
  const surfaceToUse: PreviewFrameSurface = requestedSurface ?? "browser";
  const canOperate =
    surfaceToUse === "browser"
      ? hasGoat2PhoneCapability(phoneCaps.capabilities, GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL)
      : hasGoat2PhoneCapability(
          phoneCaps.capabilities,
          GOAT2_PHONE_CAPABILITY_DESKTOP_LIVE_VIEW_CONTROL,
        );
  if (requestedSurface !== null || hasGoat2Browser) {
    return (
      <Goat2LiveViewScreen
        environmentId={environmentId}
        threadId={threadId}
        surface={surfaceToUse}
        tabId={initialTabId}
        canOperate={canOperate}
        onClose={onClose}
      />
    );
  }
  return (
    <BrowserPreviewScreen
      environmentId={environmentId}
      threadId={threadId}
      initialTabId={initialTabId}
      onClose={onClose}
    />
  );
}

/**
 * GOAT 2 mobile live view over Pen (`subscribe_preview_frames` + `live_view_*`).
 * - Privacy Rule 5: remote-machine threads stay masked with 0 preview subscriptions until
 *   explicitly opened, and re-mask + wipe + release on background, blur, or disconnect.
 * - Privacy Rule 6: phone browser header shows ONLY "Browser" + "in GOAT browser [· <machine>]"
 *   with ZERO page URL, ZERO page title, and ZERO address bar.
 */
function Goat2LiveViewScreen({
  environmentId,
  threadId,
  surface,
  tabId,
  canOperate,
  onClose,
}: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly surface: PreviewFrameSurface;
  readonly tabId: string | null;
  readonly canOperate: boolean;
  readonly onClose: () => void;
}) {
  const gt = useGT();
  const insets = useSafeAreaInsets();
  const { themeVariables } = useAppearancePreferences();
  const focused = useIsFocused();
  const foreground = useAppForeground();
  const streamRef = useRef<Goat2LiveViewRef>(null);
  const [pictureInPicture, setPictureInPicture] = useState(NO_PICTURE_IN_PICTURE);
  const [streaming, setStreaming] = useState(false);
  const isRemote = isRemoteGoat2ThreadId(threadId);
  const threadTarget = useGoat2LiveViewThreadTarget(environmentId, threadId, true);
  // Privacy Rule 5: remote threads default masked until the person explicitly opens live view,
  // and re-mask on environment/thread switch, blur, background, or disconnect.
  const [remoteOpened, setRemoteOpened] = useState(false);

  useEffect(() => {
    setRemoteOpened(false);
    setPictureInPicture(NO_PICTURE_IN_PICTURE);
    setStreaming(false);
  }, [environmentId, threadId]);

  useEffect(() => {
    if (!focused || !foreground) {
      setRemoteOpened(false);
      if (isRemote) {
        setPictureInPicture(NO_PICTURE_IN_PICTURE);
        setStreaming(false);
      }
    }
  }, [focused, foreground, isRemote]);

  const onPictureInPicture = useCallback(
    (state: PreviewPictureInPictureState, detail?: string) => {
      if (isRemote) {
        setPictureInPicture(NO_PICTURE_IN_PICTURE);
        return;
      }
      setPictureInPicture({ supported: state.supported, active: state.active });
      if (detail) Dialog.alert(String(gt("Picture in picture is unavailable")), detail);
    },
    [gt, isRemote],
  );

  const onDisconnected = useCallback(() => {
    if (isRemote) {
      setRemoteOpened(false);
      setPictureInPicture(NO_PICTURE_IN_PICTURE);
      setStreaming(false);
    }
  }, [isRemote]);

  const machineLabel = threadTarget?.machineName ?? null;
  const headerTitle =
    surface === "desktop" ? String(gt("Desktop")) : String(gt("Browser"));
  const headerSubtitle =
    surface === "browser"
      ? machineLabel
        ? String(gt("in GOAT browser · {machine}", { machine: machineLabel }))
        : String(gt("in GOAT browser"))
      : machineLabel
        ? String(gt("Live view · {machine}", { machine: machineLabel }))
        : String(gt("Admitted app live view"));

  const allowPiP = !isRemote && surface === "browser";
  // Privacy Rules 2, 4 & 5: remote threads and desktop apps NEVER stream in PiP or background.
  const live = isRemote
    ? focused && foreground && remoteOpened
    : allowPiP
      ? (focused && foreground) || pictureInPicture.active
      : focused && foreground;
  // Privacy Rule 4: interactive takeover is released immediately on blur, background, or PiP.
  const canControlNow = canOperate && focused && foreground && !pictureInPicture.active;
  const remoteUnsupported = isRemote && threadTarget?.remotePreviewSupported === false;

  return (
    <View className="flex-1 bg-sheet" style={{ paddingBottom: insets.bottom }}>
      <AppBar
        title={headerTitle}
        sidebar={false}
        onBack={onClose}
        options={{ headerBackVisible: false }}
        actions={
          Platform.OS === "ios" && allowPiP && live && streaming && pictureInPicture.supported
            ? [
                {
                  accessibilityLabel: pictureInPicture.active
                    ? String(gt("Exit picture in picture"))
                    : String(gt("Picture in picture")),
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
      />
      {Platform.OS === "ios" ? (
        <SheetHeader
          title={headerTitle}
          onClose={onClose}
          accessibilityLabel={String(gt("Close live view"))}
        />
      ) : null}
      <View className="border-b border-secondary-border px-4 py-1.5">
        <AppText numberOfLines={1} className="text-xs text-foreground-muted">
          {headerSubtitle}
        </AppText>
      </View>

      {isRemote && !remoteOpened ? (
        <View className="flex-1 items-center justify-center gap-4 px-6">
          <View className="h-12 w-12 items-center justify-center rounded-2xl border border-secondary-border bg-subtle">
            <SymbolView
              name={surface === "desktop" ? "desktopcomputer" : "globe"}
              size={22}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
          </View>
          <View className="items-center gap-1.5">
            <AppText className="text-center font-goat-semibold text-base text-foreground">
              {machineLabel
                ? gt("Live view on {machine}", { machine: machineLabel })
                : gt("Remote live view")}
            </AppText>
            <AppText className="text-center text-sm text-foreground-muted">
              {remoteUnsupported
                ? gt("Update GOAT 2 on the paired host to view live screens from this machine.")
                : gt("Nothing streams from this machine until you open live view.")}
            </AppText>
          </View>
          <Button
            label={String(gt("Open live view"))}
            tone="primary"
            disabled={remoteUnsupported}
            onPress={() => setRemoteOpened(true)}
          />
        </View>
      ) : (
        <Goat2LiveViewWebView
          ref={streamRef}
          environmentId={environmentId}
          threadId={threadId}
          surface={surface}
          {...(tabId !== null ? { tabId } : {})}
          active={live}
          canOperate={canControlNow}
          allowPictureInPicture={allowPiP}
          background={themeVariables["--color-sheet-solid"]}
          onPictureInPicture={onPictureInPicture}
          onStreamingChange={setStreaming}
          onDisconnected={onDisconnected}
        />
      )}
    </View>
  );
}

function BrowserUnavailableScreen({ onClose }: { readonly onClose: () => void }) {
  const insets = useSafeAreaInsets();
  return (
    <View
      className="flex-1 bg-sheet"
      style={{ paddingTop: insets.top, paddingBottom: insets.bottom }}
    >
      <SheetHeader title="Browser" onClose={onClose} accessibilityLabel="Close browser" />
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
  const onPictureInPicture = useCallback((state: PreviewPictureInPictureState, detail?: string) => {
    setPictureInPicture({ supported: state.supported, active: state.active });
    if (detail) Dialog.alert("Picture in picture is unavailable", detail);
  }, []);
  const selectTab = (next: string) => {
    setPictureInPicture(NO_PICTURE_IN_PICTURE);
    setSelectedTabId(next);
  };
  const live = (focused && foreground) || pictureInPicture.active;

  return (
    <View className="flex-1 bg-sheet" style={{ paddingBottom: insets.bottom }}>
      <AppBar
        title={tab ? browserTabTitle(tab) : "Browser"}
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
                    ? "Exit picture in picture"
                    : "Picture in picture",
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
                  title: "Tabs",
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
          title={tab ? browserTabTitle(tab) : "Browser"}
          onClose={onClose}
          accessibilityLabel="Close browser"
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
      Dialog.alert("Could not open this address", "Enter an http or https URL.");
    }
  };
  return (
    <View className="flex-row items-center gap-1 px-2 pb-2">
      <ControlPill
        icon="chevron.left"
        accessibilityLabel="Back"
        disabled={!ready || !tab.canGoBack}
        onPress={() => onCommand({ type: "history", delta: -1 })}
      />
      <ControlPill
        icon="chevron.right"
        accessibilityLabel="Forward"
        disabled={!ready || !tab.canGoForward}
        onPress={() => onCommand({ type: "history", delta: 1 })}
      />
      <TextInput
        accessibilityLabel="Address"
        editable={ready}
        value={draft ?? url}
        onChangeText={setDraft}
        onBlur={() => setDraft(null)}
        onSubmitEditing={submit}
        placeholder="Enter a URL"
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
        accessibilityLabel={stoppable ? "Stop loading" : "Reload page"}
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
