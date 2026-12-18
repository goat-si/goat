import { useState } from "react";
import { View } from "react-native";
import { WebView } from "react-native-webview";
import { SafeAreaView } from "react-native-safe-area-context";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { FilePreviewLoading } from "./FilePreviewFeedback";
import { LoadingStrip } from "../../components/ui/LoadingStrip";
import { PdfPreview } from "../../components/PdfPreview";
import { ControlPill } from "../../components/ui/ControlPill";
import { useHardwareBack } from "../../lib/backHandler";
import { isAllowedExternalUrl, tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { isPdfPreviewUri } from "../../lib/pdfPreview";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";

const withoutFragment = (url: string): string => url.split("#", 1)[0] ?? "";

function hasControlChar(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

function parseHttpUrl(raw: string): URL | null {
  if (raw.length === 0 || hasControlChar(raw)) return null;
  try {
    const parsed = new URL(raw);
    return (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      parsed.hostname.length > 0 &&
      parsed.username === "" &&
      parsed.password === ""
      ? parsed
      : null;
  } catch {
    return null;
  }
}

export type WorkspaceFileNavigationDecision =
  | { readonly action: "allow" }
  | { readonly action: "open-pdf"; readonly url: string }
  | { readonly action: "open-external"; readonly url: string }
  | { readonly action: "block" };

export function evaluateWorkspaceFileNavigation(
  request: { readonly url: string; readonly isTopFrame?: boolean | undefined },
  initialUri: string,
): WorkspaceFileNavigationDecision {
  if (typeof request.url !== "string" || request.url.length === 0) {
    return { action: "block" };
  }
  if (withoutFragment(request.url) === "about:blank") {
    return { action: "allow" };
  }
  const initial = parseHttpUrl(initialUri);
  const target = parseHttpUrl(request.url);
  if (initial === null || target === null) {
    return { action: "block" };
  }
  if (target.origin === initial.origin) {
    if (withoutFragment(target.href) === withoutFragment(initial.href)) {
      return { action: "allow" };
    }
    if (target.pathname.startsWith("/api/assets/")) {
      if (request.isTopFrame !== false && isPdfPreviewUri(request.url)) {
        return { action: "open-pdf", url: request.url };
      }
      return { action: "allow" };
    }
    return { action: "block" };
  }
  if (
    request.isTopFrame !== false &&
    target.protocol === "https:" &&
    isAllowedExternalUrl(request.url)
  ) {
    return { action: "open-external", url: request.url };
  }
  return { action: "block" };
}

export function WorkspaceFileWebPreview(props: {
  readonly uri: string | null;
  readonly topInsetHandled?: boolean;
}) {
  const gt = useSafeGT();
  if (props.uri === null) {
    return (
      <NativeHeaderTopInset enabled={!props.topInsetHandled} className="flex-1 bg-card">
        <FilePreviewLoading message={gt("Preparing preview…")} background="card" />
      </NativeHeaderTopInset>
    );
  }
  return (
    <DocumentWebPreview
      key={props.uri}
      uri={props.uri}
      topInsetHandled={props.topInsetHandled}
    />
  );
}

function DocumentWebPreview(props: {
  readonly uri: string;
  readonly topInsetHandled?: boolean;
}) {
  const gt = useSafeGT();
  const parentHandled = Boolean(props.topInsetHandled);
  const [loadProgress, setLoadProgress] = useState(0);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [linkedPdf, setLinkedPdf] = useState<string | null>(null);

  useHardwareBack(linkedPdf !== null, () => {
    setLinkedPdf(null);
    return true;
  });

  if (isPdfPreviewUri(props.uri)) {
    return (
      <NativeHeaderTopInset enabled={!parentHandled} className="flex-1">
        <PdfPreview uri={props.uri} />
      </NativeHeaderTopInset>
    );
  }

  const wrapTopChrome = Boolean(loadError !== null && !parentHandled);
  const webViewInsetHandled = parentHandled || loadError !== null;

  return (
    <View className="relative flex-1 bg-card">
      {linkedPdf ? (
        <NativeHeaderTopInset enabled={!parentHandled} className="flex-1">
          <PdfPreview key={linkedPdf} uri={linkedPdf} />
          <SafeAreaView edges={["bottom"]} className="border-t border-border px-4 py-2">
            <ControlPill
              label={gt("Back to document")}
              variant="pill"
              onPress={() => setLinkedPdf(null)}
            />
          </SafeAreaView>
        </NativeHeaderTopInset>
      ) : null}
      <NativeHeaderTopInset
        enabled={wrapTopChrome}
        className="flex-1"
        style={linkedPdf ? { display: "none" } : undefined}
      >
        {loadProgress > 0 && loadProgress < 1 ? <LoadingStrip progress={loadProgress} /> : null}
        {loadError ? (
          <View className="border-b border-border bg-card px-4 py-2">
            <Text className="text-xs font-goat-bold text-foreground">{gt("Preview failed")}</Text>
            <Text className="mt-0.5 text-xs leading-snug text-foreground-muted">{loadError}</Text>
          </View>
        ) : null}
        <WebView
          source={{ uri: props.uri }}
          contentInsetAdjustmentBehavior={webViewInsetHandled ? "never" : "automatic"}
          // react-native-webview@14.0.1 WebViewShared.tsx::createOnShouldStartLoadWithRequest uses
          // originWhitelist as a Linking.openURL escape hatch (not a deny policy): any non-matching
          // URL skips onShouldStartLoadWithRequest and calls Linking.openURL directly. Keep ["*"]
          // so 100% of navigations pass through our fail-closed onShouldStartLoadWithRequest gate.
          originWhitelist={["*"]}
          allowFileAccess={false}
          allowFileAccessFromFileURLs={false}
          allowUniversalAccessFromFileURLs={false}
          mixedContentMode="never"
          javaScriptCanOpenWindowsAutomatically={false}
          allowsBackForwardNavigationGestures
          allowsFullscreenVideo
          allowsInlineMediaPlayback
          setSupportMultipleWindows={false}
          onShouldStartLoadWithRequest={(request) => {
            const decision = evaluateWorkspaceFileNavigation(request, props.uri);
            if (decision.action === "allow") return true;
            if (decision.action === "open-pdf") {
              setLinkedPdf(decision.url);
              return false;
            }
            if (decision.action === "open-external") {
              void tryOpenExternalUrl(decision.url, "file-preview");
            }
            return false;
          }}
          startInLoadingState
          onLoadProgress={(event) => {
            setLoadProgress(event.nativeEvent.progress);
          }}
          onLoadStart={() => {
            setLoadProgress(0.05);
            setLoadError(null);
          }}
          onLoadEnd={() => {
            setLoadProgress(0);
          }}
          onError={(event) => {
            setLoadProgress(0);
            setLoadError(event.nativeEvent.description || "The file could not be rendered.");
          }}
          renderLoading={() => (
            <View className="absolute inset-0 items-center justify-center bg-card">
              <AppActivityIndicator />
            </View>
          )}
          style={{ flex: 1, backgroundColor: "transparent" }}
        />
      </NativeHeaderTopInset>
    </View>
  );
}
