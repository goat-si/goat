// @vitest-environment jsdom
import NodeVM from "node:vm";
import { act, forwardRef, useImperativeHandle, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

interface CapturedWebViewProps {
  readonly source?: { readonly html?: string; readonly baseUrl?: string; readonly uri?: string };
  readonly incognito?: boolean;
  readonly cacheEnabled?: boolean;
  readonly domStorageEnabled?: boolean;
  readonly thirdPartyCookiesEnabled?: boolean;
  readonly sharedCookiesEnabled?: boolean;
  readonly geolocationEnabled?: boolean;
  readonly mediaCapturePermissionGrantType?: string;
  readonly allowsBackForwardNavigationGestures?: boolean;
  readonly style?: Record<string, unknown>;
  readonly onMessage?: (event: { readonly nativeEvent: { readonly data: string } }) => void;
  readonly onLoadEnd?: () => void;
}

const harness = vi.hoisted(() => ({
  latestProps: null as CapturedWebViewProps | null,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  PixelRatio: { getFontScale: () => 1 },
  AppState: {
    currentState: "active",
    addEventListener: () => ({ remove: () => {} }),
  },
  AccessibilityInfo: {
    isReduceMotionEnabled: async () => false,
    addEventListener: () => ({ remove: () => {} }),
  },
  View: ({ children, style }: { children?: ReactNode; style?: Record<string, unknown> }) => (
    <div style={style as React.CSSProperties}>{children}</div>
  ),
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button type="button" onClick={onPress}>
      {children}
    </button>
  ),
}));

vi.mock("react-native-webview", () => ({
  WebView: forwardRef<{ injectJavaScript: (script: string) => void }, CapturedWebViewProps>(
    function MockWebView(props, ref) {
      harness.latestProps = props;
      useImperativeHandle(ref, () => ({ injectJavaScript: () => {} }));
      return (
        <div
          data-testid="webview"
          data-opacity={String(props.style?.opacity ?? "1")}
        />
      );
    },
  ),
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner" />,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../lib/openExternalUrl", () => ({ tryOpenWebLink: vi.fn() }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeId: "goat-dark",
    themeAppearance: "dark",
    themeVariables: {},
    systemColorsActive: false,
  }),
}));

import {
  buildLiveVisualBootstrapShell,
  LiveVisualWebView,
  shouldAllowLiveVisualNavigation,
} from "./LiveVisualWebView";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  harness.latestProps = null;
  vi.restoreAllMocks();
});

describe("Mobile LiveVisualWebView zero-exfil hardening & double-rAF reveal", () => {
  it("blocks all external network schemes in navigation and locks down WebRTC, Workers, WS, EventSource, fetch/XHR inside bootstrap", async () => {
    expect(shouldAllowLiveVisualNavigation({ url: "about:blank" })).toBe(true);
    expect(shouldAllowLiveVisualNavigation({ url: "https://evil.example/a" })).toBe(false);
    expect(shouldAllowLiveVisualNavigation({ url: "http://127.0.0.1:8080" })).toBe(false);
    expect(shouldAllowLiveVisualNavigation({ url: "wss://evil.example/ws" })).toBe(false);
    expect(shouldAllowLiveVisualNavigation({ url: "ws://127.0.0.1:9000" })).toBe(false);
    expect(shouldAllowLiveVisualNavigation({ url: "javascript:alert(1)" })).toBe(false);
    expect(shouldAllowLiveVisualNavigation({ url: "data:text/html,<script>1</script>" })).toBe(false);

    const html = buildLiveVisualBootstrapShell("0123456789abcdef0123456789abcdef");
    const scriptMatch = /<script>([\s\S]*?)<\/script>/.exec(html);
    expect(scriptMatch?.[1]).toBeDefined();

    const fetchCalls: string[] = [];
    const xhrCalls: string[] = [];
    class FakeXHR {
      open(_method: string, url: string) {
        xhrCalls.push(url);
      }
    }
    const win: Record<string, unknown> = {
      innerHeight: 400,
      innerWidth: 320,
      RTCPeerConnection: function FakeRTC() {},
      webkitRTCPeerConnection: function FakeWebkitRTC() {},
      Worker: function FakeWorker() {},
      SharedWorker: function FakeSharedWorker() {},
      WebSocket: function FakeWS() {},
      EventSource: function FakeES() {},
      open: () => ({}),
      fetch: async (input: unknown) => {
        fetchCalls.push(String(input));
        return { ok: true };
      },
      XMLHttpRequest: FakeXHR,
      navigator: {
        sendBeacon: () => true,
        serviceWorker: { register: async () => ({}) },
        mediaDevices: { getUserMedia: async () => ({}) },
      },
      ReactNativeWebView: { postMessage: () => {} },
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => true,
    };
    win.window = win;

    const scriptBody = scriptMatch?.[1];
    expect(scriptBody).toBeTruthy();
    NodeVM.runInNewContext(scriptBody ?? "", {
      window: win,
      navigator: win.navigator,
      document: {
        visibilityState: "visible",
        documentElement: { classList: { toggle: () => false }, getAttribute: () => null, setAttribute: () => {}, removeAttribute: () => {} },
        body: {},
        getElementById: () => null,
        addEventListener: () => {},
      },
      Node: { prototype: {} },
      Element: { prototype: {} },
      EventTarget: { prototype: { addEventListener: () => {}, removeEventListener: () => {} } },
      CustomEvent: class {},
      setTimeout: () => 0,
    });

    expect(win.RTCPeerConnection).toBeUndefined();
    expect(win.webkitRTCPeerConnection).toBeUndefined();
    expect(win.Worker).toBeUndefined();
    expect(win.SharedWorker).toBeUndefined();
    expect(win.WebSocket).toBeUndefined();
    expect(win.EventSource).toBeUndefined();
    expect((win.navigator as Record<string, unknown>).serviceWorker).toBeUndefined();
    expect((win.navigator as Record<string, unknown>).mediaDevices).toBeUndefined();
    expect((win.navigator as { sendBeacon: () => boolean }).sendBeacon()).toBe(false);

    const fetchFn = win.fetch as (input: unknown) => Promise<unknown>;
    await expect(fetchFn("https://evil.example/leak")).rejects.toThrow(/blocked/i);
    await expect(fetchFn("data:text/plain,ok")).resolves.toMatchObject({ ok: true });
    expect(fetchCalls).toEqual(["data:text/plain,ok"]);

    const xhr = new FakeXHR();
    expect(() => xhr.open("GET", "https://evil.example/leak")).toThrow(/blocked/i);
    xhr.open("GET", "blob:null/1");
    expect(xhrCalls).toEqual(["blob:null/1"]);
  });

  it("sets ephemeral zero-exfil WebView props and waits for double-rAF before revealing opacity", async () => {
    const rafQueue = new Map<number, FrameRequestCallback>();
    let nextId = 1;
    const origRaf = globalThis.requestAnimationFrame;
    const origCaf = globalThis.cancelAnimationFrame;
    globalThis.requestAnimationFrame = (cb: FrameRequestCallback) => {
      const id = nextId++;
      rafQueue.set(id, cb);
      return id;
    };
    globalThis.cancelAnimationFrame = (id?: number | null) => {
      if (typeof id === "number") rafQueue.delete(id);
    };

    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      await act(async () => {
        root.render(
          <LiveVisualWebView id="art:mobile-hardening" html="<p>Safe artifact</p>" isFinal title="Artifact" />,
        );
      });

      const props = harness.latestProps!;
      expect(props).not.toBeNull();
      expect(props.incognito).toBe(true);
      expect(props.cacheEnabled).toBe(false);
      expect(props.domStorageEnabled).toBe(false);
      expect(props.thirdPartyCookiesEnabled).toBe(false);
      expect(props.sharedCookiesEnabled).toBe(false);
      expect(props.geolocationEnabled).toBe(false);
      expect(props.mediaCapturePermissionGrantType).toBe("deny");
      expect(props.allowsBackForwardNavigationGestures).toBe(false);

      // Hidden before ready.
      expect(host.querySelector('[data-testid="webview"]')?.getAttribute("data-opacity")).toBe("0");

      const secretMatch = /var secret="([0-9a-f]{32})"/.exec(props.source?.html ?? "");
      expect(secretMatch?.[1]).toHaveLength(32);

      // Emit goat/ready -> stays opacity 0 until 2 animation frames pass.
      await act(async () => {
        props.onMessage?.({
          nativeEvent: {
            data: JSON.stringify({ secret: secretMatch![1], type: "goat/ready", height: 180 }),
          },
        });
      });
      expect(host.querySelector('[data-testid="webview"]')?.getAttribute("data-opacity")).toBe("0");
      expect(rafQueue.size).toBe(1);

      // 1st rAF -> schedules 2nd rAF, still opacity 0.
      await act(async () => {
        const [id, cb] = [...rafQueue.entries()][0]!;
        rafQueue.delete(id);
        cb(16);
      });
      expect(host.querySelector('[data-testid="webview"]')?.getAttribute("data-opacity")).toBe("0");
      expect(rafQueue.size).toBe(1);

      // 2nd rAF -> reveals at opacity 1 without flash.
      await act(async () => {
        const [id, cb] = [...rafQueue.entries()][0]!;
        rafQueue.delete(id);
        cb(32);
      });
      expect(host.querySelector('[data-testid="webview"]')?.getAttribute("data-opacity")).toBe("1");
    } finally {
      await act(async () => root.unmount());
      globalThis.requestAnimationFrame = origRaf;
      globalThis.cancelAnimationFrame = origCaf;
    }
  });
});
