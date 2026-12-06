// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act, forwardRef, useImperativeHandle } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

type CreateOnShouldStartLoadWithRequest = (
  loadRequest: (shouldStart: boolean, url: string, lockIdentifier: number) => void,
  originWhitelist: readonly string[],
  onShouldStartLoadWithRequest?: (request: {
    readonly url: string;
    readonly isTopFrame?: boolean;
  }) => boolean,
) => (event: { readonly nativeEvent: Record<string, unknown> }) => void;

async function loadCreateOnShouldStartLoadWithRequest(): Promise<CreateOnShouldStartLoadWithRequest> {
  const specifier: string = "react-native-webview/src/WebViewShared";
  const mod = await vi.importActual<{
    readonly createOnShouldStartLoadWithRequest: CreateOnShouldStartLoadWithRequest;
  }>(specifier);
  return mod.createOnShouldStartLoadWithRequest;
}

interface MockWebViewProps {
  readonly source?: { readonly html?: string; readonly baseUrl?: string };
  readonly originWhitelist?: ReadonlyArray<string>;
  readonly allowFileAccess?: boolean;
  readonly allowFileAccessFromFileURLs?: boolean;
  readonly allowUniversalAccessFromFileURLs?: boolean;
  readonly mixedContentMode?: string;
  readonly setSupportMultipleWindows?: boolean;
  readonly onShouldStartLoadWithRequest?: (request: {
    readonly url: string;
    readonly isTopFrame?: boolean;
  }) => boolean;
}

const mocks = vi.hoisted(() => ({
  platformOs: "android" as "ios" | "android",
  webViews: [] as MockWebViewProps[],
  canOpenURL: vi.fn(async () => true),
  openURL: vi.fn(async () => undefined),
  reset() {
    this.webViews = [];
    this.canOpenURL.mockClear();
    this.openURL.mockClear();
  },
}));

vi.mock("@goat/mobile-device-stream", () => ({
  default: "var GoatDeviceStream={start(){},stop(){},command(){}};",
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mocks.platformOs;
    },
  },
  Linking: { canOpenURL: mocks.canOpenURL, openURL: mocks.openURL },
  StyleSheet: { create: <T,>(styles: T) => styles },
  ActivityIndicator: () => null,
  Text: ({ children }: { readonly children?: ReactNode }) => <span>{children}</span>,
  View: ({ children }: { readonly children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("react-native-webview", () => ({
  WebView: forwardRef<{ injectJavaScript: (script: string) => void }, MockWebViewProps>(
    function MockWebView(props, ref) {
      mocks.webViews.push(props);
      useImperativeHandle(ref, () => ({ injectJavaScript: () => {} }));
      return <div data-testid="device-stream-webview" />;
    },
  ),
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { readonly children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));

import { DeviceStreamWebView } from "./DeviceStreamWebView";

const baseProps = {
  access: {
    httpBase: "http://127.0.0.1:43123",
    wsBase: "ws://127.0.0.1:43123",
    query: { ticket: "ticket-1" },
    credentials: false,
  },
  deviceId: "emulator-5554",
  colors: {
    background: "#000000",
    foreground: "#ffffff",
    muted: "#999999",
    buttonBackground: "#222222",
    buttonForeground: "#ffffff",
    buttonBorder: "#444444",
  },
  onUnauthorized: async () => {},
  onInputConnected: async () => {},
  streamScript: "var GoatDeviceStream={start(){},stop(){},command(){}};",
};

describe("DeviceStreamWebView security hardening", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mocks.reset();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("disables allowUniversalAccessFromFileURLs, allowFileAccess, and mixedContentMode and blocks untrusted navigations without Linking.openURL on Android", async () => {
    mocks.platformOs = "android";
    await act(async () =>
      root.render(<DeviceStreamWebView {...baseProps} platform="android" />),
    );

    const webView = mocks.webViews.at(-1)!;
    expect(webView.allowFileAccess).toBe(false);
    expect(webView.allowFileAccessFromFileURLs).toBe(false);
    expect(webView.allowUniversalAccessFromFileURLs).toBe(false);
    expect(webView.mixedContentMode).toBe("never");
    expect(webView.setSupportMultipleWindows).toBe(false);

    const createOnShouldStartLoadWithRequest = await loadCreateOnShouldStartLoadWithRequest();
    const loadRequest = vi.fn();
    const dispatchNavigation = createOnShouldStartLoadWithRequest(
      loadRequest,
      webView.originWhitelist ?? [],
      webView.onShouldStartLoadWithRequest,
    );
    const decide = (request: { readonly url: string; readonly isTopFrame?: boolean }): boolean => {
      loadRequest.mockClear();
      dispatchNavigation({
        nativeEvent: {
          url: request.url,
          isTopFrame: request.isTopFrame ?? true,
          lockIdentifier: 1,
          title: "",
          loading: false,
          canGoBack: false,
          canGoForward: false,
          navigationType: "click",
          mainDocumentURL: request.url,
        },
      });
      expect(loadRequest).toHaveBeenCalledTimes(1);
      return loadRequest.mock.calls[0]![0] as boolean;
    };
    expect(decide({ url: "about:blank", isTopFrame: true })).toBe(true);
    expect(decide({ url: "https://localhost/", isTopFrame: true })).toBe(true);
    for (const request of [
      { url: "https://localhost/", isTopFrame: false },
      { url: "https://evil.example/", isTopFrame: true },
      { url: "http://evil.example/", isTopFrame: true },
      { url: "file:///etc/passwd", isTopFrame: true },
      { url: "javascript:alert(1)", isTopFrame: true },
      { url: "tel:+15551234567", isTopFrame: true },
      { url: "sms:+15551234567", isTopFrame: true },
      {
        url: "itms-services://?action=download-manifest&url=https://evil.example/app.plist",
        isTopFrame: true,
      },
      { url: "shortcuts://run", isTopFrame: true },
      { url: "intent://open#Intent;end", isTopFrame: true },
    ]) {
      expect(decide(request), `expected block for ${request.url}`).toBe(false);
    }
    await Promise.resolve();
    await Promise.resolve();
    expect(mocks.canOpenURL).not.toHaveBeenCalled();
    expect(mocks.openURL).not.toHaveBeenCalled();
    expect(webView.originWhitelist).toEqual(["*"]);
  });

  it("enforces strict navigation gating for iOS targets on Android and exact file:/// on iOS without Linking.openURL fallback", async () => {
    mocks.platformOs = "android";
    await act(async () => root.render(<DeviceStreamWebView {...baseProps} platform="ios" />));
    const androidView = mocks.webViews.at(-1)!;
    expect(androidView.originWhitelist).toEqual(["*"]);
    expect(androidView.mixedContentMode).toBe("never");
    expect(androidView.allowUniversalAccessFromFileURLs).toBe(false);

    mocks.platformOs = "ios";
    await act(async () => root.render(<DeviceStreamWebView {...baseProps} platform="ios" />));
    const iosView = mocks.webViews.at(-1)!;
    expect(iosView.originWhitelist).toEqual(["*"]);
    expect(iosView.allowUniversalAccessFromFileURLs).toBe(false);
    expect(iosView.mixedContentMode).toBe("never");
    const createOnShouldStartLoadWithRequest = await loadCreateOnShouldStartLoadWithRequest();
    const loadRequest = vi.fn();
    const dispatchNavigation = createOnShouldStartLoadWithRequest(
      loadRequest,
      iosView.originWhitelist ?? [],
      iosView.onShouldStartLoadWithRequest,
    );
    const decide = (request: { readonly url: string; readonly isTopFrame?: boolean }): boolean => {
      loadRequest.mockClear();
      dispatchNavigation({
        nativeEvent: {
          url: request.url,
          isTopFrame: request.isTopFrame ?? true,
          lockIdentifier: 1,
          title: "",
          loading: false,
          canGoBack: false,
          canGoForward: false,
          navigationType: "click",
          mainDocumentURL: request.url,
        },
      });
      expect(loadRequest).toHaveBeenCalledTimes(1);
      return loadRequest.mock.calls[0]![0] as boolean;
    };
    expect(decide({ url: "file:///", isTopFrame: true })).toBe(true);
    expect(decide({ url: "file:///etc/passwd", isTopFrame: true })).toBe(false);
    expect(decide({ url: "tel:+15551234567", isTopFrame: true })).toBe(false);
    await Promise.resolve();
    await Promise.resolve();
    expect(mocks.canOpenURL).not.toHaveBeenCalled();
    expect(mocks.openURL).not.toHaveBeenCalled();
    expect(iosView.originWhitelist).toEqual(["*"]);
  });
});
