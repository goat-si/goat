// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act, forwardRef, useImperativeHandle } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ThreadId, TurnItemId } from "@goat2/contracts";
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
  readonly onMessage: (event: { nativeEvent: { data: string } }) => void;
  readonly source?: { readonly html?: string };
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
  alert: vi.fn(),
  enqueue: vi.fn(),
  routeFocused: true,
  platformOs: "android" as "ios" | "android",
  assetUrl: "http://127.0.0.1:43123/api/assets/tok/app.html",
  webViews: [] as MockWebViewProps[],
  canOpenURL: vi.fn(async () => true),
  openURL: vi.fn(async () => undefined),
  reset() {
    this.alert.mockClear();
    this.enqueue.mockClear();
    this.routeFocused = true;
    this.webViews = [];
    this.canOpenURL.mockClear();
    this.openURL.mockClear();
  },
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
  Pressable: ({ children }: { readonly children?: ReactNode }) => <button>{children}</button>,
  View: ({ children }: { readonly children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({
    navigate: vi.fn(),
    isFocused: () => true,
    addListener: () => () => {},
  }),
}));

vi.mock("expo-constants", () => ({
  default: { expoConfig: { version: "2.0.0" } },
}));

vi.mock("react-native-webview", () => ({
  WebView: forwardRef<{ injectJavaScript: (script: string) => void }, MockWebViewProps>(
    function MockWebView(props, ref) {
      mocks.webViews.push(props);
      useImperativeHandle(ref, () => ({ injectJavaScript: () => {} }), []);
      return <div data-testid="mcp-webview" />;
    },
  ),
}));

vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: mocks.alert }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { readonly children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../lib/attachmentDownload", () => ({ shareGeneratedAttachment: vi.fn() }));
vi.mock("../../lib/htmlRenderTheme", () => ({
  mobileHtmlRenderTheme: () => ({ appearance: "dark" as const, variables: {} }),
}));
vi.mock("../../lib/openExternalUrl", async () => {
  const actual = await vi.importActual<typeof import("../../lib/openExternalUrl")>(
    "../../lib/openExternalUrl",
  );
  return { ...actual, tryOpenExternalUrl: vi.fn(async () => true) };
});
vi.mock("../../lib/screenActivity", () => ({ useRouteFocused: () => mocks.routeFocused }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "test-secret-1234" }));
vi.mock("../../state/assets", () => ({
  useAssetUrlState: () => ({ _tag: "Success" as const, url: mocks.assetUrl }),
}));
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: { subscribe: () => () => {} },
}));
vi.mock("../../state/entities", () => ({
  useQuietThreadShell: () => undefined,
}));
vi.mock("../../state/mcpApps", () => ({
  mcpAppEnvironment: {
    toolInfoQuery: () => ({}),
    callTool: {},
    toolInfo: {},
    readResource: {},
    updateModelContext: {},
  },
}));
vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: { turnItem: () => ({}) },
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({ data: undefined }),
}));
vi.mock("../../state/thread-outbox", () => ({
  enqueueThreadOutboxMessage: mocks.enqueue,
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeId: "goat-chat",
    themeAppearance: "dark" as const,
    themeVariables: {},
    systemColorsActive: false,
  }),
}));

import { ThreadMcpApp } from "./McpAppWebView";

describe("McpAppWebView security hardening", () => {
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

  it.each([true, false])("confirms a message only for its attached document (detached %s)", async detached => {
    await act(async () => root.render(
      <ThreadMcpApp environmentId={EnvironmentId.make("env-1")}
        threadId={ThreadId.make("thread-1")} conversationThreadId={ThreadId.make("thread-1")}
        itemId={TurnItemId.make("confirm-item")} revision="1" width={360}
        app={{ attachmentId: "att-1", server: "demo", tool: "render", resourceUri: "ui://demo/app" }} />,
    ));
    const message = { jsonrpc: "2.0", id: 1, method: "ui/message",
      params: { role: "user", content: { type: "text", text: "Send me" } } };
    await act(async () => mocks.webViews.at(-1)?.onMessage({
      nativeEvent: { data: JSON.stringify({ secret: "test-secret-1234", message }) },
    }));
    expect(mocks.alert).toHaveBeenCalledOnce();
    if (detached) await act(async () => root.render(null));
    await act(async () => mocks.alert.mock.calls[0]![2][1].onPress());
    expect(mocks.enqueue).toHaveBeenCalledTimes(detached ? 0 : 1);
    if (!detached) expect(mocks.enqueue).toHaveBeenCalledWith(expect.objectContaining({
      text: "Send me", classificationUnknown: true,
    }));
  });

  it("releases the inline WebView while covered and restores it", async () => {
    const render = () => root.render(
      <ThreadMcpApp environmentId={EnvironmentId.make("env-1")}
        threadId={ThreadId.make("thread-1")} conversationThreadId={ThreadId.make("thread-1")}
        itemId={TurnItemId.make("focus-item")} revision="1" width={360}
        app={{ attachmentId: "att-1", server: "demo", tool: "render", resourceUri: "ui://demo/app" }} />,
    );
    await act(async () => render());
    expect(container.querySelector('[data-testid="mcp-webview"]')).not.toBeNull();
    mocks.routeFocused = false;
    await act(async () => render());
    expect(container.querySelector('[data-testid="mcp-webview"]')).toBeNull();
    mocks.routeFocused = true;
    await act(async () => render());
    // The pool re-mounts a returning slot after its hydration debounce.
    await vi.waitFor(() =>
      expect(container.querySelector('[data-testid="mcp-webview"]')).not.toBeNull(),
    );
  });

  it.each(["android", "ios"] as const)(
    "enforces strict WebView security props and blocks untrusted navigation on %s",
    async (os) => {
      mocks.platformOs = os;
      await act(async () =>
        root.render(
          <ThreadMcpApp
            environmentId={EnvironmentId.make("env-1")}
            threadId={ThreadId.make("thread-1")}
            conversationThreadId={ThreadId.make("thread-1")}
            itemId={TurnItemId.make("item-1")}
            revision="1"
            app={{
              attachmentId: "att-1",
              server: "demo",
              tool: "render",
              resourceUri: "ui://demo/app",
              csp: { frameDomains: ["https://embed.trusted.example", "https://*.cdn.example"] },
            }}
            width={360}
          />,
        ),
      );

      const webView = mocks.webViews.at(-1);
      expect(webView).toBeDefined();
      expect(webView?.allowFileAccess).toBe(false);
      expect(webView?.allowFileAccessFromFileURLs).toBe(false);
      expect(webView?.allowUniversalAccessFromFileURLs).toBe(false);
      expect(webView?.mixedContentMode).toBe("never");
      expect(webView?.setSupportMultipleWindows).toBe(false);

      const createOnShouldStartLoadWithRequest = await loadCreateOnShouldStartLoadWithRequest();
      const loadRequest = vi.fn();
      const dispatchNavigation = createOnShouldStartLoadWithRequest(
        loadRequest,
        webView!.originWhitelist ?? [],
        webView!.onShouldStartLoadWithRequest,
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
      const expectedAppUrl = `${mocks.assetUrl}?goat-color-scheme=dark`;

      // Outer document and exact minted MCP app iframe URL are allowed on both Android and iOS.
      expect(decide({ url: "about:blank", isTopFrame: true })).toBe(true);
      expect(decide({ url: expectedAppUrl, isTopFrame: true })).toBe(true);
      expect(decide({ url: `${expectedAppUrl}#view`, isTopFrame: false })).toBe(true);

      // CSP-declared https frameDomains subframes are allowed.
      expect(
        decide({ url: "https://embed.trusted.example/widget", isTopFrame: false }),
      ).toBe(true);
      expect(
        decide({ url: "https://sub.cdn.example/frame", isTopFrame: false }),
      ).toBe(true);

      // Arbitrary schemes and undeclared origins MUST be blocked on BOTH Android and iOS
      // without hitting react-native-webview's Linking.openURL escape hatch.
      for (const request of [
        { url: "intent://scan/#Intent;end", isTopFrame: true },
        { url: "file:///etc/passwd", isTopFrame: true },
        { url: "file:///etc/passwd", isTopFrame: false },
        { url: "javascript:alert(1)", isTopFrame: true },
        { url: "javascript:alert(1)", isTopFrame: false },
        { url: "data:text/html,<script>alert(1)</script>", isTopFrame: false },
        { url: "tel:+15551234567", isTopFrame: false },
        { url: "sms:+15551234567", isTopFrame: true },
        {
          url: "itms-services://?action=download-manifest&url=https://evil.example/app.plist",
          isTopFrame: true,
        },
        { url: "shortcuts://run-shortcut?name=exfil", isTopFrame: true },
        { url: "https://evil.example/phish", isTopFrame: true },
        { url: "https://evil.example/phish", isTopFrame: false },
        { url: "https://evil-cdn.example/frame", isTopFrame: false },
        { url: "https://cdn.example/apex", isTopFrame: false },
        { url: "https://embed.trusted.example:8443/wrong-port", isTopFrame: false },
        { url: "https://user:pass@embed.trusted.example/creds", isTopFrame: false },
        { url: "http://embed.trusted.example/downgrade", isTopFrame: false },
        { url: "http://evil.example/phish", isTopFrame: true },
        { url: "http://127.0.0.1:43123/api/admin", isTopFrame: true },
      ]) {
        expect(
          decide(request),
          `expected block on ${os} for ${request.url} (isTopFrame=${String(request.isTopFrame)})`,
        ).toBe(false);
      }
      await Promise.resolve();
      await Promise.resolve();
      expect(mocks.canOpenURL).not.toHaveBeenCalled();
      expect(mocks.openURL).not.toHaveBeenCalled();
      expect(webView?.originWhitelist).toEqual(["*"]);
    },
  );
});
