import { scheduleDoubleRafReveal } from "@goat2/client";
import { useNavigation } from "@react-navigation/native";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  htmlRenderFileName,
  htmlRenderFrameHeight,
  type HtmlRenderReference,
} from "@goat2/shared/htmlRender";
import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { Platform, Pressable, View, type ColorValue } from "react-native";
import { WebView, type WebViewMessageEvent } from "react-native-webview";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import {
  buildGoatVizThemeInjectScript,
  mobileHtmlRenderTheme,
  type MobileHtmlRenderTheme,
} from "../../lib/htmlRenderTheme";
import { useOpenPullRequest } from "../../native/useOpenPullRequest";
import { useAssetUrlState, useRefreshAssetUrl } from "../../state/assets";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import {
  generateBridgeSecret,
  mobileWidgetWebViewLru,
  setCachedWidgetHeight,
  ThreadWidgetVisibilityContext,
  useWidgetWebViewSlot,
} from "./widgetWebViewLru";

const ROW_BOTTOM_MARGIN = 8;
const ACTION_ROW_HEIGHT = 32;
const FULL_SCREEN_GUTTER = 16;

export function htmlRenderRowHeight(frameHeight: number) {
  return ACTION_ROW_HEIGHT + frameHeight + ROW_BOTTOM_MARGIN;
}

function useHtmlRenderTheme() {
  const { themeId, themeAppearance, themeVariables, systemColorsActive } =
    useAppearancePreferences();
  return useMemo(
    () =>
      mobileHtmlRenderTheme({
        themeId,
        appearance: themeAppearance,
        variables: themeVariables,
        systemColors: systemColorsActive,
        platform: Platform.OS,
      }),
    [themeId, themeAppearance, themeVariables, systemColorsActive],
  );
}

function postTheme(
  view: WebView<object> | null,
  theme: Partial<MobileHtmlRenderTheme> & { readonly variables: Readonly<Record<string, string>> },
) {
  view?.injectJavaScript(buildGoatVizThemeInjectScript(theme));
}

const OVERFLOW_MESSAGE_TYPE = "goat/overflow";
const BRIDGE_SECRET_HEX_LENGTH = 32;
const TOUCH_RECENCY_MS = 1500;

function timingSafeEqualString(left: string, right: string): boolean {
  if (left.length !== right.length) return false;
  let diff = 0;
  for (let index = 0; index < left.length; index += 1) {
    diff |= left.charCodeAt(index) ^ right.charCodeAt(index);
  }
  return diff === 0;
}

function isRecentNativeTouch(lastTouchEndAt: number, now = Date.now()): boolean {
  return lastTouchEndAt > 0 && now >= lastTouchEndAt && now - lastTouchEndAt <= TOUCH_RECENCY_MS;
}

// The secret lives only in this closure. The render bootstrap (host html_bootstrap.html), which runs
// before any author script, takes it once through a non-writable hand-off and deletes the hand-off;
// later callers get "". No window property ever holds the secret itself.
function buildBridgeSecretPreloadScript(secret: string): string {
  const encodedSecret = JSON.stringify(secret)
    .replace(/</g, "\\u003c")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
  return `(function(){"use strict";var secret=${encodedSecret};var taken=false;try{Object.defineProperty(window,"__goatTakeBridgeSecret",{value:function(){if(taken)return "";taken=true;var value=secret;secret="";return value;},writable:false,enumerable:false,configurable:true});}catch(_){}})();true;`;
}

type Overflow = { readonly x: boolean; readonly y: boolean };

const NO_OVERFLOW: Overflow = { x: false, y: false };

function readOverflowMessage(data: string, expectedSecret: string): Overflow | null {
  if (expectedSecret.length !== BRIDGE_SECRET_HEX_LENGTH) return null;
  try {
    const message: unknown = JSON.parse(data);
    return typeof message === "object" &&
      message !== null &&
      "secret" in message &&
      typeof message.secret === "string" &&
      timingSafeEqualString(message.secret, expectedSecret) &&
      "type" in message &&
      message.type === OVERFLOW_MESSAGE_TYPE &&
      "x" in message &&
      typeof message.x === "boolean" &&
      "y" in message &&
      typeof message.y === "boolean"
      ? { x: message.x, y: message.y }
      : null;
  } catch {
    return null;
  }
}

const withoutFragment = (url: string) => url.split("#", 1)[0];

export function HtmlRenderWebView(props: {
  readonly uri: string;
  readonly title: string;
  readonly nested: boolean;
  readonly topInsetHandled?: boolean;
  readonly onLoadError?: () => void;
}) {
  const theme = useHtmlRenderTheme();
  const openLink = useOpenPullRequest();
  const [bridgeSecret] = useState(generateBridgeSecret);
  const [generation, setGeneration] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const [overflow, setOverflow] = useState(NO_OVERFLOW);
  const webView = useRef<WebView<object>>(null);
  const crashes = useRef(0);
  const lastTouchEndAt = useRef(0);
  const shownTheme = useRef<typeof theme | null>(null);
  const cancelRevealRef = useRef<(() => void) | null>(null);
  const source = useMemo(() => ({ uri: props.uri }), [props.uri]);
  const bridgeSecretPreloadScript = useMemo(
    () => buildBridgeSecretPreloadScript(bridgeSecret),
    [bridgeSecret],
  );

  useEffect(() => {
    return () => {
      cancelRevealRef.current?.();
      cancelRevealRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (shownTheme.current === null || shownTheme.current === theme) return;
    shownTheme.current = theme;
    postTheme(webView.current, theme);
  }, [theme]);

  const restart = () => {
    crashes.current += 1;
    if (crashes.current > 1) {
      props.onLoadError?.();
      return;
    }
    shownTheme.current = null;
    cancelRevealRef.current?.();
    cancelRevealRef.current = null;
    setLoaded(false);
    setOverflow(NO_OVERFLOW);
    setGeneration((value) => value + 1);
  };

  const scrollable = !props.nested || overflow.x || overflow.y;
  return (
    <View
      onTouchEnd={() => {
        lastTouchEndAt.current = Date.now();
      }}
      style={
        props.nested
          ? { flex: 1 }
          : {
              flex: 1,
              paddingHorizontal: FULL_SCREEN_GUTTER,
              backgroundColor: theme.variables["--background"],
            }
      }
    >
      <WebView<object>
        key={generation}
        ref={webView}
        source={source}
        incognito
        thirdPartyCookiesEnabled={false}
        sharedCookiesEnabled={false}
        geolocationEnabled={false}
        mediaCapturePermissionGrantType="deny"
        allowsBackForwardNavigationGestures={false}
        allowFileAccess={false}
        allowFileAccessFromFileURLs={false}
        allowUniversalAccessFromFileURLs={false}
        mixedContentMode="never"
        javaScriptCanOpenWindowsAutomatically={false}
        setSupportMultipleWindows={true}
        accessibilityLabel={props.title}
        style={{ flex: 1, backgroundColor: "transparent", opacity: loaded ? 1 : 0 }}
        allowsInlineMediaPlayback
        contentInsetAdjustmentBehavior={
          props.nested || props.topInsetHandled ? "never" : "automatic"
        }
        bounces={!props.nested}
        showsVerticalScrollIndicator={!props.nested}
        showsHorizontalScrollIndicator={!props.nested}
        scrollEnabled={scrollable}
        // Android's patched WebView always keeps horizontal drags. Only pages
        // with vertical overflow hold vertical drags until they reach an edge.
        nestedScrollEnabled={props.nested && overflow.y}
        overScrollMode={props.nested ? "never" : "always"}
        onShouldStartLoadWithRequest={(request) =>
          withoutFragment(request.url) === withoutFragment(props.uri)
        }
        onOpenWindow={(event) => {
          if (!isRecentNativeTouch(lastTouchEndAt.current)) return;
          const url = event.nativeEvent.targetUrl;
          if (typeof url === "string" && /^https?:\/\//i.test(url)) void openLink(url);
        }}
        onLoadEnd={() => {
          shownTheme.current = theme;
          postTheme(webView.current, theme);
          cancelRevealRef.current?.();
          cancelRevealRef.current = scheduleDoubleRafReveal(() => {
            cancelRevealRef.current = null;
            setLoaded(true);
          });
        }}
        onError={props.onLoadError}
        onHttpError={props.onLoadError}
        onContentProcessDidTerminate={restart}
        onRenderProcessGone={restart}
        {...(props.nested
          ? {
              injectedJavaScriptBeforeContentLoaded: bridgeSecretPreloadScript,
              onMessage: (event: WebViewMessageEvent) => {
                const next = readOverflowMessage(event.nativeEvent.data, bridgeSecret);
                if (next !== null) setOverflow(next);
              },
            }
          : {})}
      />
      {loaded ? null : (
        <View pointerEvents="none" className="absolute inset-0 items-center justify-center">
          <AppActivityIndicator />
        </View>
      )}
    </View>
  );
}

export function ThreadHtmlRender(props: {
  readonly slotId?: string | undefined;
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly render: HtmlRenderReference;
  readonly frameWidth: number;
  readonly iconColor: ColorValue;
}) {
  const navigation = useNavigation();
  const { attachmentId, title } = props.render;
  const slotId = props.slotId ?? `html-render:${attachmentId}`;
  const height = htmlRenderFrameHeight(props.render, props.frameWidth);
  const feedVisibility = useContext(ThreadWidgetVisibilityContext);
  const active = useWidgetWebViewSlot(slotId, {
    visible: feedVisibility?.visible ?? true,
    streaming: false,
    sizeVisible: feedVisibility?.sizeVisible,
  });

  useEffect(() => {
    setCachedWidgetHeight(slotId, height);
  }, [slotId, height]);

  const fileName = htmlRenderFileName(title);
  const resource = useMemo(
    () => ({
      _tag: "attachment" as const,
      attachmentId,
      fileName,
      mimeType: "text/html",
      disposition: "inline" as const,
    }),
    [attachmentId, fileName],
  );
  const asset = useAssetUrlState(props.environmentId, resource);
  const refresh = useRefreshAssetUrl(props.environmentId, resource);
  // Signed URLs are re-minted periodically; following them would reload the page.
  const [uri, setUri] = useState<string | null>(null);
  if (uri === null && asset._tag === "Success") setUri(asset.url);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const retried = useRef(false);
  const handleLoadError = () => {
    if (retried.current) {
      setFailed(true);
      return;
    }
    retried.current = true;
    void refresh().then((next) => {
      if (next === null) setFailed(true);
      else if (next !== uri) setUri(next);
      else setAttempt((value) => value + 1);
    });
  };

  return (
    <View style={{ marginBottom: ROW_BOTTOM_MARGIN }}>
      <View style={{ height: ACTION_ROW_HEIGHT }} className="flex-row items-start justify-end">
        {uri !== null && !failed ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Open ${title}`}
            hitSlop={8}
            className="h-7 w-7 items-center justify-center rounded-full border border-border/60 bg-card/80"
            onPress={() =>
              navigation.navigate("ThreadAttachment", {
                environmentId: String(props.environmentId),
                threadId: String(props.threadId),
                attachmentId,
                name: fileName,
                mimeType: "text/html",
                sizeBytes: "0",
                htmlRender: "1",
              })
            }
          >
            <SymbolView
              name="arrow.up.left.and.arrow.down.right"
              size={12}
              tintColor={props.iconColor}
              type="monochrome"
            />
          </Pressable>
        ) : null}
      </View>
      <View style={{ height }}>
        {!active ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Restore ${title}`}
            className="flex-1 items-center justify-center rounded-xl border border-border bg-card px-4"
            onPress={() => mobileWidgetWebViewLru.touchSlot(slotId)}
          >
            <Text className="font-goat-medium text-sm text-foreground" numberOfLines={1}>
              {title}
            </Text>
            <Text className="text-xs text-foreground-muted">
              Tap or scroll to restore visual
            </Text>
          </Pressable>
        ) : uri !== null && !failed ? (
          <HtmlRenderWebView
            key={`${uri}:${attempt}`}
            uri={uri}
            title={title}
            nested
            onLoadError={handleLoadError}
          />
        ) : failed || asset._tag === "Failure" ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Reload ${title}`}
            className="flex-1 items-center justify-center"
            onPress={() => {
              retried.current = false;
              setFailed(false);
              if (uri === null) void refresh().then((next) => next !== null && setUri(next));
            }}
          >
            <Text className="text-sm text-foreground-muted">Page unavailable</Text>
          </Pressable>
        ) : (
          <View className="flex-1 items-center justify-center">
            <AppActivityIndicator />
          </View>
        )}
      </View>
    </View>
  );
}
