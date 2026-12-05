// GOAT 2 mobile live-view surface backed by Pen WebSocket frames (`subscribe_preview_frames`)
// and paired-person takeover/input (`live_view_take_control`, `live_view_release_control`,
// `live_view_input`, `live_view_control_changed`).
//
// Reuses GOAT 1's lifted WebView gesture, keyboard, IME, and PiP engine AS-IS
// (`apps/mobile/src/features/browser/preview-stream.browser.ts`: TAP_SLOP_PX, probeCache,
// visualViewport resize, onKey :527, Android SENTINEL/keySent :557, onCompositionEnd, PiP :620;
// `packages/v1/client-runtime/src/preview/serverBrowserStream.ts:503-566` painter with setSuppressed)
// while replacing only the raw v1 server WS URL transport with the GOAT 2 Pen bridge.
import previewStreamScript from "@goat/mobile-preview-stream";
import type { PreviewFrameSurface } from "@goat/client-runtime/goat2/live-view";
import type {
  PreviewStreamControl,
  PreviewStreamInput,
} from "@goat/client-runtime/preview/server-browser-stream";
import type { EnvironmentId } from "@goat/contracts";
import * as Clipboard from "expo-clipboard";
import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type Ref,
} from "react";
import { Platform, Pressable, View } from "react-native";
import { WebView } from "react-native-webview";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import * as Dialog from "../../components/ui/Dialog";
import { useGT } from "../../i18n/I18nProvider";
import type { PreviewPictureInPictureState } from "./PreviewStreamWebView";
import {
  previewStreamDocument,
  previewStreamMessage,
  type PreviewStreamBridgePacket,
  type PreviewStreamConfiguration,
} from "./preview-stream-document";
import {
  useGoat2LiveViewBridge,
  type Goat2LiveViewOverlayReason,
} from "./useGoat2LiveViewBridge";

export interface Goat2LiveViewRef {
  readonly togglePictureInPicture: () => void;
  readonly releaseControl: () => void;
}

export interface Goat2LiveViewWebViewProps {
  readonly ref?: Ref<Goat2LiveViewRef>;
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly surface: PreviewFrameSurface;
  readonly tabId?: string;
  /** True ONLY while visible, foregrounded, and (for remote threads) explicitly opened. */
  readonly active: boolean;
  /** True when the paired host advertises `live_view_control` and takeover is currently allowed. */
  readonly canOperate: boolean;
  /** True only for local threads (Privacy Rule 5 bans background PiP on remote threads). */
  readonly allowPictureInPicture?: boolean;
  readonly background: string;
  readonly onControlChange?: (control: PreviewStreamControl) => void;
  readonly onPictureInPicture?: (state: PreviewPictureInPictureState, detail?: string) => void;
  readonly onStreamingChange?: (streaming: boolean) => void;
  readonly onDisconnected?: () => void;
}

function overlayCopy(
  gt: ReturnType<typeof useGT>,
  reason: Goat2LiveViewOverlayReason,
  surface: PreviewFrameSurface,
  errorDetail: string | null,
): { readonly title: string; readonly detail: string; readonly icon: "eye.slash" | "pause" | "stop.fill" | "globe" | "wifi.slash" | "exclamationmark.triangle" | null } {
  switch (reason) {
    case "private":
      return {
        title: String(gt("Hidden for privacy")),
        detail: String(gt("Sensitive content is hidden in live view.")),
        icon: "eye.slash",
      };
    case "paused":
      return {
        title: String(gt("Live view paused")),
        detail: String(gt("Paused while this surface is in use on the desktop.")),
        icon: "pause",
      };
    case "stopped":
      return {
        title: String(gt("Live view stopped")),
        detail: String(gt("Live view is currently stopped on this computer.")),
        icon: "stop.fill",
      };
    case "no_tab":
      return {
        title:
          surface === "browser"
            ? String(gt("No open browser tab"))
            : String(gt("No active window")),
        detail:
          surface === "browser"
            ? String(gt("Waiting for the thread's browser tab to open."))
            : String(gt("Waiting for an admitted app window.")),
        icon: "globe",
      };
    case "disconnected":
      return {
        title: String(gt("Disconnected")),
        detail: String(gt("Live view paused while reconnecting to the host.")),
        icon: "wifi.slash",
      };
    case "error":
      return {
        title: String(gt("Live view unavailable")),
        detail: errorDetail ?? String(gt("Live view could not connect.")),
        icon: "exclamationmark.triangle",
      };
    default:
      return {
        title: String(gt("Connecting to live view…")),
        detail: "",
        icon: null,
      };
  }
}

export function Goat2LiveViewWebView({
  ref,
  environmentId,
  threadId,
  surface,
  tabId,
  active,
  canOperate,
  allowPictureInPicture = false,
  background,
  onControlChange,
  onPictureInPicture,
  onStreamingChange,
  onDisconnected,
}: Goat2LiveViewWebViewProps) {
  const gt = useGT();
  const webViewRef = useRef<WebView<object>>(null);
  const webViewReadyRef = useRef(false);
  const autoRecoverCountRef = useRef(0);
  const [webViewEpoch, setWebViewEpoch] = useState(0);
  const [webViewError, setWebViewError] = useState<string | null>(null);

  const injectPacket = useCallback((packet: PreviewStreamBridgePacket) => {
    if (!webViewReadyRef.current) return;
    webViewRef.current?.injectJavaScript(
      `window.GoatPreviewStream?.receive(${JSON.stringify(packet)}); true;`,
    );
  }, []);

  const handleControlError = useCallback(
    (message: string) => {
      Dialog.alert(String(gt("Live view unavailable")), message);
    },
    [gt],
  );

  const bridge = useGoat2LiveViewBridge({
    environmentId,
    threadId,
    surface,
    ...(tabId !== undefined ? { tabId } : {}),
    active,
    canOperate,
    onPacket: injectPacket,
    onControlError: handleControlError,
    ...(onDisconnected !== undefined ? { onDisconnected } : {}),
  });

  const bridgeRef = useRef(bridge);
  bridgeRef.current = bridge;

  // Keep `interactive: true` in bridge mode when the host can operate or once initialized so
  // entering read-only local iOS PiP (toggling `canOperate` false) never reloads the WebView;
  // actual input gating is enforced by `control.controller === "you"` & `canOperate` in the bridge.
  const configuration = useMemo(
    () =>
      JSON.stringify({
        transport: "goat2-bridge",
        threadId,
        tabId: tabId ?? "active",
        interactive: true,
        allowPictureInPicture,
        background,
      } satisfies PreviewStreamConfiguration),
    [allowPictureInPicture, background, tabId, threadId],
  );

  const source = useMemo(
    () => ({
      html: previewStreamDocument(configuration, previewStreamScript),
      baseUrl: Platform.OS === "android" ? "https://localhost/" : "file:///",
    }),
    [configuration],
  );

  useEffect(() => {
    webViewReadyRef.current = false;
  }, [configuration, webViewEpoch]);

  // Match GOAT 1 `PreviewStreamWebView.tsx:298-309`: capture `webViewRef.current` BEFORE React
  // nulls it on unmount so `stop()` runs inside WKWebView/WebView and exits PiP cleanly.
  useLayoutEffect(
    () => () => {
      const view = webViewRef.current;
      view?.injectJavaScript("window.GoatPreviewStream?.stop(); true;");
    },
    [],
  );

  const retryWebView = useCallback(() => {
    autoRecoverCountRef.current = 0;
    webViewReadyRef.current = false;
    setWebViewError(null);
    setWebViewEpoch((value) => value + 1);
  }, []);

  const handleProcessTermination = useCallback(() => {
    webViewReadyRef.current = false;
    if (autoRecoverCountRef.current < 1) {
      autoRecoverCountRef.current += 1;
      setWebViewError(null);
      setWebViewEpoch((value) => value + 1);
      return;
    }
    setWebViewError(String(gt("Browser viewer stopped.")));
  }, [gt]);

  const sendCommand = useCallback((input: PreviewStreamInput) => {
    bridgeRef.current.handleBridgeInput(input);
  }, []);

  const focusDesktopKeyboard = useCallback(() => {
    webViewRef.current?.injectJavaScript("window.GoatPreviewStream?.focusKeyboard?.(); true;");
  }, []);

  const pasteClipboard = useCallback(() => {
    void Clipboard.getStringAsync().then(
      (text) => {
        if (text) bridgeRef.current.handleBridgeInput({ type: "text", text });
      },
      () => Dialog.alert(String(gt("Could not read the clipboard"))),
    );
  }, [gt]);

  useImperativeHandle(
    ref,
    () => ({
      togglePictureInPicture: () => {
        webViewRef.current?.injectJavaScript("window.GoatPreviewStream?.pictureInPicture(); true;");
      },
      releaseControl: () => bridgeRef.current.releaseControl(),
    }),
    [],
  );

  const effectiveOverlay: Goat2LiveViewOverlayReason = webViewError ? "error" : bridge.overlay;
  const isStreaming = effectiveOverlay === "streaming";
  const controlling = isStreaming && bridge.control.controller === "you";
  const anotherViewer = isStreaming && bridge.control.controller === "another-viewer";

  useEffect(() => {
    onStreamingChange?.(isStreaming);
  }, [isStreaming, onStreamingChange]);

  const overlayInfo = overlayCopy(
    gt,
    effectiveOverlay,
    surface,
    webViewError ?? bridge.errorDetail,
  );

  return (
    <View className="flex-1" style={{ backgroundColor: background }}>
      {/* Privacy Rule 4: Persistent unmistakable takeover state & >= 44px one-tap Give back */}
      <View
        className={
          controlling
            ? "flex-row items-center justify-between gap-2 border-b border-border bg-adaptive-sky-500-a12-a16 px-3 py-2"
            : "flex-row items-center justify-between gap-2 border-b border-secondary-border px-3 py-2"
        }
      >
        <View className="min-w-0 flex-1 flex-row items-center gap-2">
          <View
            className={
              controlling
                ? "h-2.5 w-2.5 rounded-full bg-adaptive-sky-600-400"
                : effectiveOverlay === "streaming"
                  ? "h-2 w-2 rounded-full bg-adaptive-emerald-600-400"
                  : "h-2 w-2 rounded-full bg-border"
            }
          />
          <AppText
            numberOfLines={1}
            className={
              controlling
                ? "min-w-0 flex-1 font-goat-semibold text-xs text-adaptive-sky-600-400"
                : "min-w-0 flex-1 text-xs text-foreground-muted"
            }
          >
            {controlling
              ? gt("You are controlling")
              : anotherViewer
                ? gt("Another viewer is controlling")
                : gt("Watching live")}
          </AppText>
        </View>

        {canOperate ? (
          controlling ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={String(gt("Give back"))}
              disabled={bridge.controlPending}
              onPress={bridge.releaseControl}
              className="min-h-[44px] min-w-[44px] items-center justify-center rounded-lg border border-border bg-card px-3.5 py-2 active:opacity-75"
            >
              <AppText className="font-goat-semibold text-xs text-foreground">
                {gt("Give back")}
              </AppText>
            </Pressable>
          ) : (
            <Button
              label={String(gt("Take control"))}
              tone="secondary"
              disabled={!isStreaming || anotherViewer || bridge.controlPending}
              onPress={bridge.takeControl}
            />
          )
        ) : null}
      </View>

      {/* Privacy Rule 6: Browser actions ONLY when controlling — ZERO URL, ZERO page title */}
      {surface === "browser" && controlling ? (
        <View className="flex-row items-center justify-between gap-2 border-b border-secondary-border bg-subtle px-2 py-1.5">
          <View className="flex-row items-center gap-1">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={String(gt("Back"))}
              onPress={() => sendCommand({ type: "history", delta: -1 })}
              className="min-h-[44px] min-w-[44px] items-center justify-center rounded-lg active:opacity-70"
            >
              <SymbolView
                name="chevron.left"
                size={16}
                tintColorClassName="accent-foreground"
                type="monochrome"
              />
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={String(gt("Forward"))}
              onPress={() => sendCommand({ type: "history", delta: 1 })}
              className="min-h-[44px] min-w-[44px] items-center justify-center rounded-lg active:opacity-70"
            >
              <SymbolView
                name="chevron.right"
                size={16}
                tintColorClassName="accent-foreground"
                type="monochrome"
              />
            </Pressable>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={String(gt("Reload page"))}
              onPress={() => sendCommand({ type: "reload" })}
              className="min-h-[44px] min-w-[44px] items-center justify-center rounded-lg active:opacity-70"
            >
              <SymbolView
                name="arrow.clockwise"
                size={15}
                tintColorClassName="accent-foreground"
                type="monochrome"
              />
            </Pressable>
          </View>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={String(gt("Paste"))}
            onPress={pasteClipboard}
            className="min-h-[44px] flex-row items-center gap-1.5 rounded-lg border border-secondary-border bg-card px-3 py-2 active:opacity-75"
          >
            <SymbolView
              name="doc.on.doc"
              size={14}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
            <AppText className="font-goat-medium text-xs text-foreground">{gt("Paste")}</AppText>
          </Pressable>
        </View>
      ) : null}

      {/* Desktop admitted-app controlling bar: manual keyboard toggle (for custom editors without AX editable) + Paste; ZERO browser nav */}
      {surface === "desktop" && controlling ? (
        <View className="flex-row items-center justify-end gap-2 border-b border-secondary-border bg-subtle px-2 py-1.5">
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={String(gt("Keyboard"))}
            onPress={focusDesktopKeyboard}
            className="min-h-[44px] flex-row items-center gap-1.5 rounded-lg border border-secondary-border bg-card px-3 py-2 active:opacity-75"
          >
            <SymbolView
              name="keyboard"
              size={14}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
            <AppText className="font-goat-medium text-xs text-foreground">
              {gt("Keyboard")}
            </AppText>
          </Pressable>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={String(gt("Paste"))}
            onPress={pasteClipboard}
            className="min-h-[44px] flex-row items-center gap-1.5 rounded-lg border border-secondary-border bg-card px-3 py-2 active:opacity-75"
          >
            <SymbolView
              name="doc.on.doc"
              size={14}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
            <AppText className="font-goat-medium text-xs text-foreground">{gt("Paste")}</AppText>
          </Pressable>
        </View>
      ) : null}

      <View className="relative flex-1">
        <WebView<object>
          key={`${threadId}:${tabId ?? "active"}:${allowPictureInPicture ? "pip" : "nopip"}:${webViewEpoch}`}
          ref={webViewRef}
          source={source}
          originWhitelist={["*"]}
          scrollEnabled={false}
          bounces={false}
          mixedContentMode="always"
          allowUniversalAccessFromFileURLs
          contentInsetAdjustmentBehavior="never"
          setSupportMultipleWindows={false}
          allowsInlineMediaPlayback
          allowsPictureInPictureMediaPlayback={allowPictureInPicture}
          mediaPlaybackRequiresUserAction={false}
          keyboardDisplayRequiresUserAction={false}
          style={{ flex: 1, backgroundColor: background }}
          onError={() => setWebViewError(String(gt("Browser viewer could not load.")))}
          onHttpError={() => setWebViewError(String(gt("Browser viewer could not load.")))}
          onContentProcessDidTerminate={handleProcessTermination}
          onRenderProcessGone={handleProcessTermination}
          onShouldStartLoadWithRequest={(request) =>
            request.url === "about:blank" || request.url === source.baseUrl
          }
          onMessage={(event) => {
            const message = previewStreamMessage(event.nativeEvent.data);
            if (message === null) return;
            switch (message.type) {
              case "ready":
                autoRecoverCountRef.current = 0;
                webViewReadyRef.current = true;
                setWebViewError(null);
                bridgeRef.current.flushToWebView();
                return;
              case "status":
                if (message.status === "error") {
                  setWebViewError(message.detail ?? String(gt("Browser viewer stopped.")));
                }
                return;
              case "bridgeInput":
                bridgeRef.current.handleBridgeInput(message.input);
                return;
              case "control":
                onControlChange?.(message);
                return;
              case "pictureInPicture":
                onPictureInPicture?.(message, message.detail);
                return;
              default:
                return;
            }
          }}
        />

        {effectiveOverlay !== "streaming" ? (
          <View
            className="absolute inset-0 items-center justify-center gap-3 px-6"
            style={{ backgroundColor: background }}
          >
            {effectiveOverlay === "connecting" ? (
              <AppActivityIndicator colorClassName="accent-icon" />
            ) : overlayInfo.icon !== null ? (
              <SymbolView
                name={overlayInfo.icon}
                size={28}
                tintColorClassName="accent-foreground-muted"
                type="monochrome"
              />
            ) : null}
            <AppText
              accessibilityLiveRegion="polite"
              className="text-center font-goat-medium text-sm text-foreground"
            >
              {overlayInfo.title}
            </AppText>
            {overlayInfo.detail.length > 0 ? (
              <AppText className="text-center text-xs text-foreground-muted">
                {overlayInfo.detail}
              </AppText>
            ) : null}
            {webViewError !== null ? (
              <Button label={String(gt("Retry"))} tone="secondary" onPress={retryWebView} />
            ) : null}
          </View>
        ) : null}
      </View>
    </View>
  );
}
