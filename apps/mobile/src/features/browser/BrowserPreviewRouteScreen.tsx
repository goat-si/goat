import { SheetHeader } from "../../components/ui/SheetHeader";
import { useFullScreenModalLayout } from "../../components/ui/useFullScreenModalLayout";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { useIsFocused, useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { createNativeStackNavigator } from "@react-navigation/native-stack";
import { AuthOrchestrationOperateScope, AuthOrchestrationReadScope, EnvironmentId, ThreadId } from "@goat2/contracts";
import { previewPdfAssetUrl } from "@goat2/shared/preview";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { useCallback, useEffect, useRef, useState } from "react";
import { Image, KeyboardAvoidingView, Platform, Pressable, TextInput, View, type GestureResponderEvent, type LayoutChangeEvent } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";


import { ControlPill } from "../../components/ui/ControlPill";
import { useAppForeground } from "../../lib/appState";
import { AppBar } from "../../components/ui/AppBar";

import {
  GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP,
  hasGoat2PhoneCapability,
  useGoat2BrowserOwners,
  useGoat2PhoneCapabilities,
  useHostComputerUseState,
  type HostComputerUseControlState,
} from "../../state/goat2PhoneCapabilities";
import { useThreadServerBrowserTabs } from "../../state/preview";
import { useThreadShell } from "../../state/entities";
import { liveAccessPreviewGate, liveAccessViewOnlyMessage } from "../settings/remoteLiveAccess/remoteLiveAccess.logic";
import { useRemoteLiveAccess } from "../settings/remoteLiveAccess/useRemoteLiveAccess";
import {
  useEnvironmentIsGoat2Pen,
  useEnvironmentScope,
  useEnvironmentScopeDenied,
  usePreparedConnection,
} from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { stopHostComputerUseCommand } from "../threads/MobileComputerUseEmergencyStop";
import { browserTabTitle, browserTabUrl, latestBrowserTab } from "./browserTabs";
import { BrowserAddressBar } from "./BrowserAddressBar";
import { LiveViewAddressBar } from "./LiveViewAddressBar";
import {
  PreviewStreamWebView,
  type PreviewPictureInPictureState,
  type PreviewStreamRef,
} from "./PreviewStreamWebView";
import { liveViewCursorPosition } from "./liveViewCoords";
import {
  describeLiveViewUnavailable,
  normalizeLiveViewController,
  requiredLiveControlCapability,
  requiredPreviewFrameCapability,
  selectGoat2BrowserTabs,
} from "./liveViewStatus";
import {
  mapLiveViewTouchToPoint,
  useGoat2LiveView,
  type Goat2LiveViewSurface,
} from "./useGoat2LiveView";
import { useSafeGT } from "../../i18n/safeGT";
import { decodeRemoteMachineThreadId } from "@goat2/client";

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

function formatCommandFailure(cause: Cause.Cause<unknown>, fallback: string): string {
  const err = Cause.squash(cause);
  return err instanceof Error && err.message.trim().length > 0 ? err.message.trim() : fallback;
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
  // Landscape tablets and spanned folds: side safe areas, one side of the fold, a centered control dock.
  const modalLayout = useFullScreenModalLayout(12);

  const canRead = useEnvironmentScope(environmentId, AuthOrchestrationReadScope);
  const readDenied = useEnvironmentScopeDenied(environmentId, AuthOrchestrationReadScope);
  const canOperate = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  const operateDenied = useEnvironmentScopeDenied(environmentId, AuthOrchestrationOperateScope);

  const phoneCaps = useGoat2PhoneCapabilities(environmentId, live);
  const hostSupportsFrames = phoneCaps.loaded
    ? hasGoat2PhoneCapability(phoneCaps.capabilities, requiredPreviewFrameCapability(surface))
    : true;
  const hostSupportsControl =
    phoneCaps.loaded &&
    hasGoat2PhoneCapability(phoneCaps.capabilities, requiredLiveControlCapability(surface));
  const hostSupportsComputerUseStop =
    phoneCaps.loaded &&
    hasGoat2PhoneCapability(phoneCaps.capabilities, GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP);

  const owners = useGoat2BrowserOwners(environmentId, threadId, surface === "browser" && live && canRead);
  const [selectedTabId, setSelectedTabId] = useState<string | null>(initialTabId);
  const { tabs: selectableTabs, activeTabId } =
    surface === "browser"
      ? selectGoat2BrowserTabs(owners, selectedTabId)
      : { tabs: [], activeTabId: null };

  const decodedRemote = decodeRemoteMachineThreadId(threadId);
  const isRemoteThread = decodedRemote !== null;
  const liveAccess = liveAccessPreviewGate(useRemoteLiveAccess(environmentId, live && !isRemoteThread), surface, isRemoteThread);
  // The machine that owns a remote thread is named by its thread card; the browser owners stream
  // names the paired machine that relays it, never the peer that Stop reaches.
  const remoteThreadShell = useThreadShell(isRemoteThread ? { environmentId, threadId } : null);
  const remoteShellMachine = remoteThreadShell?.source.remoteMachine;
  const remoteMachine =
    decodedRemote !== null
      ? {
          nodeId: decodedRemote.nodeId,
          name:
            remoteShellMachine?.nodeId === decodedRemote.nodeId && remoteShellMachine.name.trim()
              ? remoteShellMachine.name.trim()
              : decodedRemote.nodeId,
        }
      : undefined;

  // Stop on either surface is the host's computer-use stop (`stop_computer_use`): it aborts the
  // agent's in-flight browser and desktop actions and refuses new ones until a person resumes on
  // desktop, while the thread's turn keeps running. This host's own state is streamed; another
  // machine's state is not, so a remote stop is tracked from its acknowledgement.
  const hostComputerUseState = useHostComputerUseState(
    environmentId,
    live && hostSupportsComputerUseStop && !isRemoteThread,
  );

  const stopScopeKey = `${environmentId}\0${threadId}\0${surface}`;
  const [stopping, setStopping] = useState(false);
  const [stoppedState, setStoppedState] = useState<{
    readonly scopeKey: string;
    readonly sawHostStopped: boolean;
    readonly ackedAtMs: number;
    /**
     * This host's last known state when Stop was pressed. Any other state seen afterwards came
     * from the host after the press (a stream that pauses while backgrounded replays this same
     * cached object, which is no news).
     */
    readonly hostStateBeforeStop: HostComputerUseControlState | null;
  } | null>(null);
  const [stopErrorState, setStopErrorState] = useState<{
    readonly scopeKey: string;
    readonly message: string;
  } | null>(null);
  const stopInFlightRef = useRef(false);
  const mountedRef = useRef(true);
  const hostComputerUseStateRef = useRef(hostComputerUseState);
  const lastHostComputerUseStateRef = useRef(hostComputerUseState);
  // Read by the Stop handler at press and at its reply, never during render.
  useEffect(() => {
    hostComputerUseStateRef.current = hostComputerUseState;
    if (hostComputerUseState !== null) lastHostComputerUseStateRef.current = hostComputerUseState;
  }, [hostComputerUseState]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const [layout, setLayout] = useState<{ readonly width: number; readonly height: number }>({
    width: 0,
    height: 0,
  });
  const [textDraft, setTextDraft] = useState("");

  const hostStopped = !isRemoteThread && hostComputerUseState?.emergencyStopped === true;
  const activeStoppedState = stoppedState?.scopeKey === stopScopeKey ? stoppedState : null;
  const stoppedLocally = activeStoppedState !== null;
  const effectiveDesktopStopped = surface === "desktop" && (hostStopped || stoppedLocally);
  // A stopped browser keeps showing its page and stays open to the person's own control.
  const effectiveBrowserStopped = surface === "browser" && (hostStopped || stoppedLocally);
  const stopErrorMessage = stopErrorState?.scopeKey === stopScopeKey ? stopErrorState.message : null;

  const canStream = canRead && (!phoneCaps.loaded || hostSupportsFrames) && liveAccess.blockReason === null;
  const canTakeControl = canOperate && hostSupportsControl && !liveAccess.viewOnly;

  const stopComputerUse = useAtomCommand(stopHostComputerUseCommand, { reportFailure: false });

  const liveView = useGoat2LiveView({
    environmentId,
    threadId,
    surface,
    tabId: activeTabId,
    enabled: live,
    canStream,
    canControl: canTakeControl && !stopping && !effectiveDesktopStopped,
  });

  // Track authoritative stop/resume broadcasts. A local thread recovers ONLY on a host state that
  // is not stopped and is not the state known when Stop was pressed (never on that pre-stop state,
  // even when a paused stream replays it), so a resume that lands while the stop is pending, before
  // its stopped broadcast is seen, or while backgrounded still clears it. Remote desktop recovers
  // ONLY after observing host "stopped" or a frame captured strictly after stop acknowledgement.
  // Browser frames keep flowing while stopped, so a remote browser stays stopped until the person
  // takes control or leaves.
  useEffect(() => {
    if (activeStoppedState === null) return;
    if (!isRemoteThread) {
      if (hostComputerUseState === null) return;
      if (hostComputerUseState.emergencyStopped && !activeStoppedState.sawHostStopped) {
        setStoppedState({ ...activeStoppedState, sawHostStopped: true });
        return;
      }
      if (
        !hostComputerUseState.emergencyStopped &&
        (activeStoppedState.sawHostStopped ||
          hostComputerUseState !== activeStoppedState.hostStateBeforeStop)
      ) {
        setStoppedState(null);
      }
      return;
    }
    if (surface === "desktop" && isRemoteThread) {
      if (liveView.unavailableReason === "stopped" && !activeStoppedState.sawHostStopped) {
        setStoppedState({ ...activeStoppedState, sawHostStopped: true });
        return;
      }
      if (liveView.frame !== null) {
        const capturedAfterAck =
          typeof liveView.frame.capturedAt === "number" &&
          liveView.frame.capturedAt > activeStoppedState.ackedAtMs;
        if (activeStoppedState.sawHostStopped || capturedAfterAck) {
          setStoppedState(null);
        }
      }
    }
  }, [
    activeStoppedState,
    surface,
    isRemoteThread,
    hostComputerUseState,
    liveView.unavailableReason,
    liveView.frame,
  ]);

  const viewUnavailableReason = liveAccess.blockReason ?? liveView.unavailableReason;
  const effectiveUnavailableReason: string | null = readDenied
    ? "permission_denied"
    : effectiveDesktopStopped
      ? "stopped"
      : phoneCaps.loaded && !hostSupportsFrames
        ? "host_unsupported"
        : viewUnavailableReason !== null
          ? viewUnavailableReason
          : surface === "browser" &&
              owners?.ready === true &&
              selectableTabs.length === 0 &&
              liveView.frame === null
            ? "windowGone"
            : null;

  const controller = normalizeLiveViewController(liveView.control?.controller);
  const inControl = controller === "you" && liveView.control?.canOperate === true;
  const anotherViewerInControl = controller === "anotherViewer";
  const canInteract =
    inControl && canTakeControl && !stopping && !effectiveDesktopStopped && effectiveUnavailableReason === null;

  const controlBlockedByReason =
    effectiveUnavailableReason === "disconnected" ||
    effectiveUnavailableReason === "host_unsupported" ||
    effectiveUnavailableReason === "remote_unsupported" ||
    effectiveUnavailableReason === "permission_denied" ||
    effectiveUnavailableReason === "stopped" ||
    effectiveUnavailableReason?.startsWith("live_access_") === true ||
    effectiveUnavailableReason === "windowGone";

  const takeControlDisabled =
    liveView.busy || stopping || anotherViewerInControl || !canTakeControl || controlBlockedByReason;
  // The host opens an address only for the viewer holding the tab's lease: shown to a phone that may take
  // control, usable while it is in control (as Back, Forward and Reload are).
  const showAddressBar = surface === "browser" && canTakeControl;

  const canStop =
    canOperate && hostSupportsComputerUseStop && effectiveUnavailableReason !== "disconnected";
  const showStop = canStop && !effectiveDesktopStopped && !effectiveBrowserStopped;
  const stopLabel = surface === "desktop" ? gt("Stop screen control") : gt("Stop browser control");

  const screenTitle = surface === "desktop" ? gt("Desktop") : gt("Browser");

  const handleViewportLayout = (event: LayoutChangeEvent) => {
    const { width, height } = event.nativeEvent.layout;
    if (width > 0 && height > 0) {
      setLayout({ width, height });
    }
  };

  const handleViewportPress = (event: GestureResponderEvent) => {
    if (!canInteract || liveView.frame === null) return;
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
    if (!canInteract || textDraft.length === 0) return;
    const text = textDraft;
    setTextDraft("");
    void liveView.sendInput({ type: "text", text });
  };

  const handleStop = () => {
    if (stopInFlightRef.current || stopping || !canStop) return;
    const targetScopeKey = stopScopeKey;
    const hostStateBeforeStop = lastHostComputerUseStateRef.current;
    stopInFlightRef.current = true;
    setStopping(true);
    setStopErrorState(null);

    // Synchronously invalidate any pending takeControl and release any held lease in parallel,
    // without ever blocking emergency Stop behind releaseControl.
    const releasePromise = (
      typeof liveView.cancelAndReleaseControl === "function"
        ? liveView.cancelAndReleaseControl()
        : inControl
          ? liveView.releaseControl()
          : Promise.resolve({ ok: true as const })
    ).catch((error: unknown) => ({
      ok: false as const,
      errorMessage: error instanceof Error && error.message.trim() ? error.message.trim() : undefined,
    }));

    const fallbackStopError =
      surface === "desktop" ? gt("Could not stop computer use.") : gt("Could not stop browser control.");
    const reason =
      surface === "desktop"
        ? "Emergency stop requested from mobile live view"
        : "Browser control stop requested from mobile live view";

    const stopPromise = stopComputerUse({
      environmentId,
      input:
        remoteMachine !== undefined ? { reason, machine: remoteMachine, threadId } : { reason },
    });

    void stopPromise
      .then((result) => {
        if (!mountedRef.current) return;
        if (result._tag === "Failure") {
          setStopErrorState({
            scopeKey: targetScopeKey,
            message: formatCommandFailure(result.cause, fallbackStopError),
          });
          return;
        }
        setStoppedState({
          scopeKey: targetScopeKey,
          sawHostStopped: hostComputerUseStateRef.current?.emergencyStopped === true,
          ackedAtMs: Date.now(),
          hostStateBeforeStop,
        });
        void releasePromise.then((releaseOutcome) => {
          if (!mountedRef.current || releaseOutcome.ok) return;
          setStopErrorState({
            scopeKey: targetScopeKey,
            message: releaseOutcome.errorMessage ?? gt("Stopped, but control may still be held."),
          });
        });
      })
      .catch((error: unknown) => {
        if (!mountedRef.current) return;
        setStopErrorState({
          scopeKey: targetScopeKey,
          message:
            error instanceof Error && error.message.trim().length > 0
              ? error.message.trim()
              : fallbackStopError,
        });
      })
      .finally(() => {
        stopInFlightRef.current = false;
        if (mountedRef.current) {
          setStopping(false);
        }
      });
  };

  const unavailablePresentation =
    effectiveUnavailableReason !== null
      ? describeLiveViewUnavailable(effectiveUnavailableReason, surface, gt)
      : null;

  const statusNotice: string | null = anotherViewerInControl
    ? gt("Another viewer is in control.")
    : operateDenied
      ? gt("This device does not have permission to take control.")
      : phoneCaps.loaded && !hostSupportsControl && effectiveUnavailableReason === null
        ? gt("Live control is not enabled on this host.")
        : liveAccess.viewOnly ? liveAccessViewOnlyMessage(surface, gt) : null;

  const stopDisclosure: string | null = showStop
    ? remoteMachine !== undefined
      ? gt(
          "Stop pauses all agent control of browsers, screens and devices on {machine} right away. The conversation keeps going. Resume on desktop.",
          { machine: remoteMachine.name },
        )
      : gt(
          "Stop pauses all agent control of browsers, screens and devices on this machine right away. The conversation keeps going. Resume on desktop.",
        )
    : null;

  const combinedErrorMessage = stopErrorMessage ?? liveView.errorMessage;

  const cursorPoint = liveView.frame?.cursorState?.point;
  const showCursor =
    !canInteract &&
    effectiveUnavailableReason === null &&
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

  const shownFrame = effectiveUnavailableReason === null ? liveView.frame : null;

  return (
    <KeyboardAvoidingView
      testID="goat2-live-view-screen"
      behavior="padding"
      className="flex-1 bg-sheet"
      style={{ paddingBottom: insets.bottom, paddingLeft: modalLayout.paddingLeft, paddingRight: modalLayout.paddingRight }}
    >
      <AppBar
        title={screenTitle}
        sidebar={false}
        onBack={onClose}
        options={{ headerBackVisible: false }}
        actions={[]}
        menus={
          selectableTabs.length > 1
            ? [
                {
                  title: gt("Tabs"),
                  icon: "square.on.square",
                  items: selectableTabs.map((entry, idx) => ({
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

      {canInteract ? (
        <View
          testID="goat2-live-view-controlling-banner"
          className="flex-row items-center justify-between gap-2 border-b border-border bg-card px-3 py-2"
        >
          <View className="min-w-0 flex-1 flex-row items-center gap-2">
            <SymbolView name="cursorarrow" size={14} type="monochrome" />
            <Text numberOfLines={1} className="font-goat-semibold text-xs text-foreground">
              {gt("You are controlling")}
            </Text>
          </View>
          <Text numberOfLines={1} className="text-xs text-foreground-muted">
            {gt("Tap Release control when done.")}
          </Text>
        </View>
      ) : null}

      <View className="flex-1 items-center justify-center px-3 py-2">
        {shownFrame !== null ? (
          <Pressable
            testID="goat2-live-view-viewport"
            disabled={!canInteract}
            onPress={handleViewportPress}
            onLayout={handleViewportLayout}
            className="w-full overflow-hidden rounded-xl border border-border bg-card"
            style={{
              aspectRatio:
                shownFrame.height > 0 ? shownFrame.width / shownFrame.height : 16 / 10,
              maxHeight: "100%",
            }}
          >
            <Image
              testID="goat2-live-view-image"
              source={{ uri: `data:${shownFrame.mime};base64,${shownFrame.data}` }}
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
        ) : unavailablePresentation !== null ? (
          <View testID="goat2-live-view-unavailable" className="items-center gap-2 px-6">
            <SymbolView
              name={unavailablePresentation.icon}
              size={22}
              type="monochrome"
            />
            <Text className="text-center text-sm text-foreground-muted">
              {unavailablePresentation.message}
            </Text>
            {effectiveDesktopStopped ? (
              <Text className="text-center text-xs text-foreground-muted">
                {gt("Resume on desktop")}
              </Text>
            ) : null}
          </View>
        ) : (
          <AppActivityIndicator color={themeVariables["--color-icon"]} />
        )}
      </View>

      <View
        testID="goat2-live-view-controls"
        className="gap-2 border-t border-border bg-card py-2.5"
        style={{ paddingHorizontal: modalLayout.dockPaddingHorizontal }}
      >
        {showAddressBar ? (
          <LiveViewAddressBar
            key={`${environmentId}:${threadId}:${activeTabId ?? ""}`}
            enabled={canInteract}
            onOpen={(url) =>
              liveView.navigate(url).then((result) => {
                // The shown tab was gone: the host opened the address in a new one, so follow it.
                if (result.openedTabId !== undefined) setSelectedTabId(result.openedTabId);
                return result;
              })
            }
          />
        ) : null}
        {combinedErrorMessage !== null ? (
          <Text
            testID="goat2-live-view-error"
            accessibilityRole="alert"
            className="text-xs text-danger-foreground"
          >
            {combinedErrorMessage}
          </Text>
        ) : null}
        {statusNotice !== null ? (
          <Text testID="goat2-live-view-status-notice" className="text-xs text-foreground-muted">
            {statusNotice}
          </Text>
        ) : null}
        {stopDisclosure !== null ? (
          <Text testID="goat2-live-view-stop-notice" className="text-xs text-foreground-muted">
            {stopDisclosure}
          </Text>
        ) : null}
        {effectiveBrowserStopped ? (
          <Text testID="goat2-live-view-stopped-status" className="text-xs text-foreground-muted">
            {gt("Browser control stopped. The conversation keeps going. Resume on desktop.")}
          </Text>
        ) : null}
        <View className="flex-row flex-wrap items-center justify-between gap-2">
          {surface === "browser" ? (
            <View className="flex-row items-center gap-1">
              <ControlPill
                icon="chevron.left"
                accessibilityLabel={gt("Back")}
                disabled={!canInteract}
                onPress={() => void liveView.sendInput({ type: "history", direction: "back" })}
              />
              <ControlPill
                icon="chevron.right"
                accessibilityLabel={gt("Forward")}
                disabled={!canInteract}
                onPress={() => void liveView.sendInput({ type: "history", direction: "forward" })}
              />
              <ControlPill
                icon="arrow.clockwise"
                accessibilityLabel={gt("Reload page")}
                disabled={!canInteract}
                onPress={() => void liveView.sendInput({ type: "reload" })}
              />
            </View>
          ) : (
            <View className="min-w-0 flex-1" />
          )}
          <View className="ml-auto max-w-full flex-row flex-wrap items-center justify-end gap-2">
            {showStop ? (
              <Pressable
                testID="goat2-live-view-stop"
                accessibilityRole="button"
                accessibilityLabel={stopLabel}
                disabled={stopping}
                onPress={() => void handleStop()}
                className="min-h-[44px] max-w-full shrink flex-row items-center justify-center gap-1.5 rounded-full bg-composer-stop px-4 py-2 active:opacity-80"
              >
                {stopping ? (
                  <AppActivityIndicator size="small" />
                ) : (
                  <SymbolView
                    name="stop.fill"
                    size={12}
                    tintColorClassName="accent-composer-stop-foreground"
                  />
                )}
                <Text className="shrink font-goat-semibold text-xs text-composer-stop-foreground">
                  {stopping ? gt("Stopping...") : stopLabel}
                </Text>
              </Pressable>
            ) : null}
            {inControl || !liveAccess.viewOnly ? (
              <Pressable
                testID={inControl ? "goat2-live-view-release-control" : "goat2-live-view-take-control"}
                accessibilityRole="button"
                accessibilityLabel={inControl ? gt("Release control") : gt("Take control")}
                disabled={inControl ? liveView.busy || stopping : takeControlDisabled}
                onPress={() => {
                  if (inControl) {
                    void liveView.releaseControl();
                  } else {
                    const takeScopeKey = stopScopeKey;
                    setStopErrorState(null);
                    // The stopped note goes only once the person really holds the page.
                    void liveView.takeControl().then((result) => {
                      if (!mountedRef.current || !result.ok) return;
                      setStoppedState((current) => (current?.scopeKey === takeScopeKey ? null : current));
                    });
                  }
                }}
                className="min-h-[44px] max-w-full shrink flex-row items-center justify-center rounded-full border border-border bg-subtle px-4 py-2 active:opacity-80 disabled:opacity-45"
              >
                <Text className="shrink font-goat-semibold text-xs text-foreground">
                  {inControl ? gt("Release control") : gt("Take control")}
                </Text>
              </Pressable>
            ) : null}
          </View>
        </View>
        {canInteract ? (
          <View className="flex-row items-center gap-2">
            <TextInput
              testID="goat2-live-view-text-input"
              value={textDraft}
              onChangeText={setTextDraft}
              onSubmitEditing={handleSendText}
              placeholder={
                surface === "browser" ? gt("Type into the browser...") : gt("Type text...")
              }
              placeholderTextColorClassName="accent-placeholder"
              autoCapitalize="none"
              autoCorrect={false}
              returnKeyType="send"
              className="min-h-[44px] min-w-0 flex-1 rounded-full border border-input-border bg-input px-4 py-2 font-sans text-sm text-foreground"
            />
            <Pressable
              testID="goat2-live-view-send-text"
              accessibilityRole="button"
              accessibilityLabel={gt("Send")}
              disabled={textDraft.length === 0}
              onPress={handleSendText}
              className="min-h-[44px] items-center justify-center rounded-full border border-border bg-subtle px-4 py-2 active:opacity-80 disabled:opacity-45"
            >
              <Text className="font-goat-semibold text-xs text-foreground">{gt("Send")}</Text>
            </Pressable>
          </View>
        ) : null}
      </View>
    </KeyboardAvoidingView>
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
        presentation="inline"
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
  const modalLayout = useFullScreenModalLayout(8);

  return (
    <View
      className="flex-1 bg-sheet"
      style={{ paddingBottom: insets.bottom, paddingLeft: modalLayout.paddingLeft, paddingRight: modalLayout.paddingRight }}
    >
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
            paddingHorizontal={modalLayout.dockPaddingHorizontal}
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
