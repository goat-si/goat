import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  openedLinks: [] as string[],
  openWindow: null as ((event: { nativeEvent: { targetUrl: string } }) => void) | null,
  shouldStartLoad: null as
    | ((request: { url: string; isTopFrame?: boolean }) => boolean)
    | null,
  onMessage: null as ((event: { nativeEvent: { data: string } }) => void) | null,
  onTouchEnd: null as (() => void) | null,
  injectedBefore: undefined as string | undefined,
  injectedAfter: undefined as string | undefined,
  scrollEnabled: undefined as boolean | undefined,
}));

type Children = { children?: ReactNode };

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children, onTouchEnd }: Children & { onTouchEnd?: () => void }) => {
    if (onTouchEnd) harness.onTouchEnd = onTouchEnd;
    return <div>{children}</div>;
  },
  Pressable: ({ children }: Children) => <div>{children}</div>,
}));
vi.mock("react-native-webview", () => ({
  WebView: (props: {
    onOpenWindow: typeof harness.openWindow;
    onShouldStartLoadWithRequest?: typeof harness.shouldStartLoad;
    onMessage?: typeof harness.onMessage;
    injectedJavaScriptBeforeContentLoaded?: string;
    injectedJavaScript?: string;
    scrollEnabled?: boolean;
  }) => {
    harness.openWindow = props.onOpenWindow;
    harness.shouldStartLoad = props.onShouldStartLoadWithRequest ?? null;
    harness.onMessage = props.onMessage ?? null;
    harness.injectedBefore = props.injectedJavaScriptBeforeContentLoaded;
    harness.injectedAfter = props.injectedJavaScript;
    harness.scrollEnabled = props.scrollEnabled;
    return null;
  },
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: Children) => <span>{children}</span>,
}));
vi.mock("../../lib/htmlRenderTheme", () => ({
  mobileHtmlRenderTheme: () => ({ variables: {} }),
  buildGoatVizThemeInjectScript: () => "true;",
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({}),
}));
vi.mock("../../state/assets", () => ({
  useAssetUrlState: () => ({ _tag: "Initial" }),
  useRefreshAssetUrl: () => async () => null,
}));
vi.mock("../../native/useOpenPullRequest", () => ({
  useOpenPullRequest: () => async (url: string) => {
    harness.openedLinks.push(url);
    return true;
  },
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({}) }));

import { HtmlRenderWebView } from "./HtmlRenderWebView";

// Run the injected preload script against a stand-in window, the way the WebView runs it.
function runPreload(script: string): Record<string, unknown> {
  const fakeWindow: Record<string, unknown> = {};
  new Function("window", script)(fakeWindow);
  return fakeWindow;
}

function takeSecret(fakeWindow: Record<string, unknown>): unknown {
  const take = fakeWindow.__goatTakeBridgeSecret;
  return typeof take === "function" ? take() : undefined;
}

it("keeps the bridge secret in a closure: no window property holds it and it is handed out once", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(<HtmlRenderWebView uri="https://assets.test/render.html" title="Secret" nested />),
  );
  const script = harness.injectedBefore ?? "";
  expect(script).not.toContain("__GOAT_BRIDGE_SECRET__");

  const fakeWindow = runPreload(script);
  for (const name of Object.getOwnPropertyNames(fakeWindow)) {
    expect(typeof fakeWindow[name]).not.toBe("string");
  }
  expect(Object.keys(fakeWindow)).toEqual([]);
  // An author script cannot swap the hand-off for its own function.
  expect(() => {
    fakeWindow.__goatTakeBridgeSecret = () => "spoofed";
  }).toThrow(TypeError);

  const secret = takeSecret(fakeWindow);
  expect(secret).toMatch(/^[0-9a-f]{32}$/);
  // Taken once by the bootstrap; any later caller (author script) gets nothing.
  expect(takeSecret(fakeWindow)).toBe("");

  await act(async () => root.unmount());
});

it("opens a render's issue link only after native touch recency and hardens WebView navigation & secret injection", async () => {
  harness.openedLinks.length = 0;
  harness.onTouchEnd = null;
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(<HtmlRenderWebView uri="https://assets.test/render.html" title="Links" nested />),
  );

  // 1. Secret injected BEFORE content loads (not colliding post-load injectedJavaScript)
  expect(harness.injectedBefore).toContain("__goatTakeBridgeSecret");
  expect(harness.injectedAfter).toBeUndefined();

  // 2. Subframe external navigation is blocked (defense-in-depth with frame-src 'none')
  expect(
    harness.shouldStartLoad?.({ url: "https://evil.example/frame", isTopFrame: false }),
  ).toBe(false);
  expect(
    harness.shouldStartLoad?.({ url: "https://assets.test/render.html#top", isTopFrame: true }),
  ).toBe(true);

  // 3. onOpenWindow requires recent native touch (blocks autonomous script popups)
  const issueUrl = "https://github.com/goat-si/goat/issues/41939";
  await act(async () => harness.openWindow?.({ nativeEvent: { targetUrl: issueUrl } }));
  expect(harness.openedLinks).toEqual([]);

  await act(async () => harness.onTouchEnd?.());
  await act(async () => harness.openWindow?.({ nativeEvent: { targetUrl: issueUrl } }));
  expect(harness.openedLinks).toEqual([issueUrl]);

  // 4. Overflow bridge validates 128-bit bridgeSecret and rejects spoofed messages
  const bridgeSecret = takeSecret(runPreload(harness.injectedBefore ?? ""));
  expect(bridgeSecret).toMatch(/^[0-9a-f]{32}$/);
  expect(harness.scrollEnabled).toBe(false);
  await act(async () =>
    harness.onMessage?.({
      nativeEvent: {
        data: JSON.stringify({ secret: "0".repeat(32), type: "goat/overflow", x: true, y: false }),
      },
    }),
  );
  expect(harness.scrollEnabled).toBe(false);
  await act(async () =>
    harness.onMessage?.({
      nativeEvent: {
        data: JSON.stringify({ secret: bridgeSecret, type: "goat/overflow", x: true, y: false }),
      },
    }),
  );
  expect(harness.scrollEnabled).toBe(true);

  await act(async () => root.unmount());
});
