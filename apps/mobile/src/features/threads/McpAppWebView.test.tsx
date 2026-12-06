// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act, forwardRef, useImperativeHandle } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId, ThreadId, TurnItemId } from "@goat/contracts";

interface MockWebViewProps {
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
  platformOs: "android" as "ios" | "android",
  assetUrl: "http://127.0.0.1:43123/api/assets/tok/app.html",
  webViews: [] as MockWebViewProps[],
  reset() {
    this.webViews = [];
  },
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mocks.platformOs;
    },
  },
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
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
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
  enqueueThreadOutboxMessage: vi.fn(),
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
      expect(webView?.originWhitelist).not.toContain("*");
      expect(webView?.originWhitelist).toContain("about:blank");
      expect(webView?.originWhitelist).toContain("http://127.0.0.1:43123");
      expect(webView?.allowFileAccess).toBe(false);
      expect(webView?.allowFileAccessFromFileURLs).toBe(false);
      expect(webView?.allowUniversalAccessFromFileURLs).toBe(false);
      expect(webView?.mixedContentMode).toBe("never");
      expect(webView?.setSupportMultipleWindows).toBe(false);

      const decide = webView!.onShouldStartLoadWithRequest!;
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

      // Arbitrary schemes and undeclared origins MUST be blocked on BOTH Android and iOS.
      for (const request of [
        { url: "intent://scan/#Intent;end", isTopFrame: true },
        { url: "file:///etc/passwd", isTopFrame: true },
        { url: "file:///etc/passwd", isTopFrame: false },
        { url: "javascript:alert(1)", isTopFrame: true },
        { url: "javascript:alert(1)", isTopFrame: false },
        { url: "data:text/html,<script>alert(1)</script>", isTopFrame: false },
        { url: "tel:+15551234567", isTopFrame: false },
        { url: "https://evil.example/phish", isTopFrame: true },
        { url: "https://evil.example/phish", isTopFrame: false },
        { url: "https://evil-cdn.example/frame", isTopFrame: false },
        { url: "https://cdn.example/apex", isTopFrame: false },
        { url: "https://embed.trusted.example:8443/wrong-port", isTopFrame: false },
        { url: "https://user:pass@embed.trusted.example/creds", isTopFrame: false },
        { url: "http://embed.trusted.example/downgrade", isTopFrame: false },
        { url: "http://127.0.0.1:43123/api/admin", isTopFrame: true },
      ]) {
        expect(
          decide(request),
          `expected block on ${os} for ${request.url} (isTopFrame=${String(request.isTopFrame)})`,
        ).toBe(false);
      }
    },
  );
});
