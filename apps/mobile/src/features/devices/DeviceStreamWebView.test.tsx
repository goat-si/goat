// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act, forwardRef, useImperativeHandle } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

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
  reset() {
    this.webViews = [];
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

  it("disables allowUniversalAccessFromFileURLs, allowFileAccess, mixedContentMode, and wildcard originWhitelist on Android", async () => {
    mocks.platformOs = "android";
    await act(async () =>
      root.render(<DeviceStreamWebView {...baseProps} platform="android" />),
    );

    const webView = mocks.webViews.at(-1)!;
    expect(webView.originWhitelist).toEqual(["about:blank", "https://localhost"]);
    expect(webView.allowFileAccess).toBe(false);
    expect(webView.allowFileAccessFromFileURLs).toBe(false);
    expect(webView.allowUniversalAccessFromFileURLs).toBe(false);
    expect(webView.mixedContentMode).toBe("never");
    expect(webView.setSupportMultipleWindows).toBe(false);

    const decide = webView.onShouldStartLoadWithRequest!;
    expect(decide({ url: "about:blank", isTopFrame: true })).toBe(true);
    expect(decide({ url: "https://localhost/", isTopFrame: true })).toBe(true);
    expect(decide({ url: "https://localhost/", isTopFrame: false })).toBe(false);
    expect(decide({ url: "https://evil.example/", isTopFrame: true })).toBe(false);
    expect(decide({ url: "file:///etc/passwd", isTopFrame: true })).toBe(false);
    expect(decide({ url: "javascript:alert(1)", isTopFrame: true })).toBe(false);
    expect(decide({ url: "intent://open#Intent;end", isTopFrame: true })).toBe(false);
  });

  it("constrains originWhitelist to the environment origin for iOS targets on Android and exact file:/// on iOS", async () => {
    mocks.platformOs = "android";
    await act(async () => root.render(<DeviceStreamWebView {...baseProps} platform="ios" />));
    const androidView = mocks.webViews.at(-1)!;
    expect(androidView.originWhitelist).toEqual(["about:blank", "http://127.0.0.1:43123"]);
    expect(androidView.mixedContentMode).toBe("never");
    expect(androidView.allowUniversalAccessFromFileURLs).toBe(false);

    mocks.platformOs = "ios";
    await act(async () => root.render(<DeviceStreamWebView {...baseProps} platform="ios" />));
    const iosView = mocks.webViews.at(-1)!;
    expect(iosView.originWhitelist).toEqual(["about:blank", "file://"]);
    expect(iosView.allowUniversalAccessFromFileURLs).toBe(false);
    expect(iosView.mixedContentMode).toBe("never");
    const decide = iosView.onShouldStartLoadWithRequest!;
    expect(decide({ url: "file:///", isTopFrame: true })).toBe(true);
    expect(decide({ url: "file:///etc/passwd", isTopFrame: true })).toBe(false);
  });
});
