// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act } from "react";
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
  readonly source?: { readonly uri?: string };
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
  webViews: [] as MockWebViewProps[],
  pdfUris: [] as string[],
  tryOpenExternalUrl: vi.fn(async () => true),
  canOpenURL: vi.fn(async () => true),
  openURL: vi.fn(async () => undefined),
  reset() {
    this.webViews = [];
    this.pdfUris = [];
    this.tryOpenExternalUrl.mockClear();
    this.canOpenURL.mockClear();
    this.openURL.mockClear();
  },
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Linking: { canOpenURL: mocks.canOpenURL, openURL: mocks.openURL },
  StyleSheet: { create: <T,>(styles: T) => styles },
  ActivityIndicator: () => null,
  Text: ({ children }: { readonly children?: ReactNode }) => <span>{children}</span>,
  View: ({ children }: { readonly children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("react-native-safe-area-context", () => ({
  SafeAreaView: ({ children }: { readonly children?: ReactNode }) => <div>{children}</div>,
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));

vi.mock("react-native-webview", () => ({
  WebView: (props: MockWebViewProps) => {
    mocks.webViews.push(props);
    return <div data-testid="workspace-webview" />;
  },
}));

vi.mock("../../components/PdfPreview", () => ({
  PdfPreview: (props: { readonly uri: string }) => {
    mocks.pdfUris.push(props.uri);
    return <div data-testid="linked-pdf">{props.uri}</div>;
  },
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { readonly children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/ControlPill", () => ({ ControlPill: () => null }));
vi.mock("../../components/ui/LoadingStrip", () => ({ LoadingStrip: () => null }));
vi.mock("./FilePreviewFeedback", () => ({ FilePreviewLoading: () => null }));
vi.mock("../../lib/backHandler", () => ({ useHardwareBack: () => {} }));
vi.mock("../../lib/attachmentDownload", () => ({ downloadAttachmentForPreview: vi.fn() }));
vi.mock("../../native/native-layout-metrics", () => ({
  useNativeColumnLayoutMetrics: () => null,
}));
vi.mock("../../lib/openExternalUrl", async () => {
  const actual = await vi.importActual<typeof import("../../lib/openExternalUrl")>(
    "../../lib/openExternalUrl",
  );
  return {
    ...actual,
    tryOpenExternalUrl: mocks.tryOpenExternalUrl,
  };
});

import { WorkspaceFileWebPreview } from "./WorkspaceFileWebPreview";

describe("WorkspaceFileWebPreview security hardening", () => {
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

  it("hardens WebView props and blocks unsafe origins, schemes, and cross-origin PDF injection", async () => {
    const initialUri = "http://127.0.0.1:43123/api/assets/tok/docs/index.html";
    await act(async () => root.render(<WorkspaceFileWebPreview uri={initialUri} />));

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

    // Legitimate initial preview + same-origin /api/assets/ navigations stay allowed.
    expect(decide({ url: initialUri, isTopFrame: true })).toBe(true);
    expect(decide({ url: `${initialUri}#section-2`, isTopFrame: true })).toBe(true);
    expect(
      decide({ url: "http://127.0.0.1:43123/api/assets/tok/docs/other.html", isTopFrame: true }),
    ).toBe(true);
    expect(decide({ url: "about:blank", isTopFrame: true })).toBe(true);

    // Malicious schemes & non-asset host endpoints must be blocked via onShouldStartLoadWithRequest
    // WITHOUT hitting react-native-webview's Linking.openURL escape hatch.
    for (const url of [
      "javascript:alert(1)",
      "file:///etc/passwd",
      "file:///etc/passwd.pdf",
      "data:text/html,<script>alert(1)</script>",
      "intent://evil#Intent;end",
      "tel:+15551234567",
      "sms:+15551234567",
      "itms-services://?action=download-manifest&url=https://evil.example/app.plist",
      "shortcuts://run",
      "goat2://settings/usage",
      "http://evil.example/phish",
      "http://127.0.0.1:43123/api/admin/secrets",
      "https://evil.example/subframe",
    ]) {
      const isTopFrame = url !== "https://evil.example/subframe";
      expect(decide({ url, isTopFrame }), `expected block for ${url}`).toBe(false);
    }
    await Promise.resolve();
    await Promise.resolve();
    expect(mocks.canOpenURL).not.toHaveBeenCalled();
    expect(mocks.openURL).not.toHaveBeenCalled();
    expect(webView?.originWhitelist).toEqual(["*"]);
    expect(mocks.tryOpenExternalUrl).not.toHaveBeenCalled();
    expect(mocks.pdfUris).toEqual([]);

    // Cross-origin https PDF must NEVER open in PdfPreview; it routes externally as an https link.
    await act(async () => {
      expect(decide({ url: "https://evil.example/a.pdf", isTopFrame: true })).toBe(false);
    });
    expect(mocks.pdfUris).toEqual([]);
    expect(mocks.tryOpenExternalUrl).toHaveBeenCalledWith("https://evil.example/a.pdf", "file-preview");

    // Legitimate external https link routes through hardened tryOpenExternalUrl.
    mocks.tryOpenExternalUrl.mockClear();
    await act(async () => {
      expect(decide({ url: "https://docs.example.com/guide", isTopFrame: true })).toBe(false);
    });
    expect(mocks.tryOpenExternalUrl).toHaveBeenCalledWith(
      "https://docs.example.com/guide",
      "file-preview",
    );

    // Same-origin /api/assets/ PDF still opens inside PdfPreview.
    const sameOriginPdf = "http://127.0.0.1:43123/api/assets/tok/docs/spec.pdf";
    await act(async () => {
      expect(decide({ url: sameOriginPdf, isTopFrame: true })).toBe(false);
    });
    expect(mocks.pdfUris).toEqual([sameOriginPdf]);
  });
});
