import { useState } from "react";
import { View } from "react-native";
import { WebView } from "react-native-webview";

import { FilePreviewLoading, FilePreviewNotice } from "../features/files/FilePreviewFeedback";
import { isAllowedExternalUrl, tryOpenExternalUrl } from "../lib/openExternalUrl";

const withoutFragment = (url: string): string => url.split("#", 1)[0] ?? "";

function hasControlChar(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

function parsePreviewUrl(raw: string): URL | null {
  if (raw.length === 0 || hasControlChar(raw)) return null;
  try {
    return new URL(raw);
  } catch {
    return null;
  }
}

export function pdfPreviewOriginWhitelist(uri: string): string[] {
  const origins = ["about:blank"];
  const parsed = parsePreviewUrl(uri);
  if (parsed !== null) {
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      origins.push(parsed.origin);
    } else if (parsed.protocol === "file:") {
      origins.push("file://");
    }
  }
  origins.push("https://*");
  return origins;
}

export type PdfPreviewNavigationDecision =
  | { readonly action: "allow" }
  | { readonly action: "open-external"; readonly url: string }
  | { readonly action: "block" };

export function evaluatePdfPreviewNavigation(
  request: { readonly url: string; readonly isTopFrame?: boolean | undefined },
  initialUri: string,
): PdfPreviewNavigationDecision {
  if (typeof request.url !== "string" || request.url.length === 0) {
    return { action: "block" };
  }
  if (withoutFragment(request.url) === "about:blank") {
    return { action: "allow" };
  }
  const initial = parsePreviewUrl(initialUri);
  const target = parsePreviewUrl(request.url);
  if (initial === null || target === null) {
    return { action: "block" };
  }
  if (
    (initial.protocol === "http:" ||
      initial.protocol === "https:" ||
      initial.protocol === "file:") &&
    withoutFragment(target.href) === withoutFragment(initial.href)
  ) {
    return { action: "allow" };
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

export function PdfPreview(props: { readonly uri: string }) {
  const [error, setError] = useState<string | null>(null);
  const originWhitelist = pdfPreviewOriginWhitelist(props.uri);
  return (
    <View className="flex-1 bg-card">
      {error ? <FilePreviewNotice title="Could not load PDF">{error}</FilePreviewNotice> : null}
      <WebView
        source={{ uri: props.uri }}
        originWhitelist={originWhitelist}
        allowFileAccess={false}
        allowFileAccessFromFileURLs={false}
        allowUniversalAccessFromFileURLs={false}
        mixedContentMode="never"
        javaScriptCanOpenWindowsAutomatically={false}
        setSupportMultipleWindows={false}
        onShouldStartLoadWithRequest={(request) => {
          const decision = evaluatePdfPreviewNavigation(request, props.uri);
          if (decision.action === "allow") return true;
          if (decision.action === "open-external") {
            void tryOpenExternalUrl(decision.url, "file-preview");
          }
          return false;
        }}
        automaticallyAdjustContentInsets={false}
        contentInsetAdjustmentBehavior="never"
        startInLoadingState
        onError={(event) =>
          setError(event.nativeEvent.description || "The PDF could not be loaded.")
        }
        onHttpError={(event) =>
          setError(`The server returned HTTP ${event.nativeEvent.statusCode}.`)
        }
        renderLoading={() => <FilePreviewLoading message="Loading PDF..." background="card" />}
        style={{ flex: 1, backgroundColor: "transparent" }}
      />
    </View>
  );
}
