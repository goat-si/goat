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
  tryOpenExternalUrl: vi.fn(async () => true),
  canOpenURL: vi.fn(async () => true),
  openURL: vi.fn(async () => undefined),
  reset() {
    this.webViews = [];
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

vi.mock("react-native-webview", () => ({
  WebView: (props: MockWebViewProps) => {
    mocks.webViews.push(props);
    return <div data-testid="pdf-webview" />;
  },
}));

vi.mock("../features/files/FilePreviewFeedback", () => ({
  FilePreviewLoading: () => null,
  FilePreviewNotice: ({ children }: { readonly children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("../lib/openExternalUrl", async () => {
  const actual = await vi.importActual<typeof import("../lib/openExternalUrl")>(
    "../lib/openExternalUrl",
  );
  return {
    ...actual,
    tryOpenExternalUrl: mocks.tryOpenExternalUrl,
  };
});

import { PdfPreview } from "./PdfPreview";

describe("PdfPreview security hardening", () => {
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

  it("hardens WebView props, confines navigation to the PDF URI, and routes https links externally", async () => {
    const pdfUri = "https://env.example/api/assets/tok/report.pdf#page=2";
    await act(async () => root.render(<PdfPreview uri={pdfUri} />));

    const webView = mocks.webViews.at(-1);
    expect(webView).toBeDefined();
    expect(webView?.allowFileAccess).toBe(false);
    expect(webView?.allowFileAccessFromFileURLs).toBe(false);
    expect(webView?.allowUniversalAccessFromFileURLs).toBe(false);
    expect(webView?.mixedContentMode).toBe("never");
    expect(webView?.setSupportMultipleWindows).toBe(false);
    expect(webView?.onShouldStartLoadWithRequest).toBeTypeOf("function");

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

    // Initial PDF and fragment page navigation stay allowed.
    expect(decide({ url: pdfUri, isTopFrame: true })).toBe(true);
    expect(
      decide({ url: "https://env.example/api/assets/tok/report.pdf#page=7", isTopFrame: true }),
    ).toBe(true);
    expect(decide({ url: "about:blank", isTopFrame: true })).toBe(true);

    // Unsafe schemes and non-https navigations are blocked fail-closed without triggering Linking.openURL.
    for (const url of [
      "javascript:alert(1)",
      "file:///etc/passwd",
      "data:text/html,<script>alert(1)</script>",
      "intent://open#Intent;end",
      "tel:+15551234567",
      "sms:+15551234567",
      "itms-services://?action=download-manifest&url=https://evil.example/app.plist",
      "shortcuts://run",
      "goat2://settings/usage",
      "http://evil.example/phish",
    ]) {
      expect(decide({ url, isTopFrame: true }), `expected block for ${url}`).toBe(false);
    }
    await Promise.resolve();
    await Promise.resolve();
    expect(mocks.canOpenURL).not.toHaveBeenCalled();
    expect(mocks.openURL).not.toHaveBeenCalled();
    expect(webView?.originWhitelist).toEqual(["*"]);
    expect(mocks.tryOpenExternalUrl).not.toHaveBeenCalled();

    // Embedded https link annotation routes through hardened tryOpenExternalUrl without navigating the WebView.
    expect(decide({ url: "https://docs.example.com/ref", isTopFrame: true })).toBe(false);
    expect(mocks.tryOpenExternalUrl).toHaveBeenCalledWith(
      "https://docs.example.com/ref",
      "file-preview",
    );
  });

  it("allows an exact local file:// PDF on iOS while blocking any other file:// path", async () => {
    const localPdf = "file:///var/mobile/Containers/report.pdf";
    await act(async () => root.render(<PdfPreview uri={localPdf} />));

    const webView = mocks.webViews.at(-1)!;
    expect(webView.originWhitelist).toEqual(["*"]);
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
    expect(decide({ url: localPdf, isTopFrame: true })).toBe(true);
    expect(decide({ url: `${localPdf}#page=3`, isTopFrame: true })).toBe(true);
    expect(decide({ url: "file:///etc/passwd", isTopFrame: true })).toBe(false);
    expect(decide({ url: "file:///var/mobile/Containers/other.pdf", isTopFrame: true })).toBe(
      false,
    );
    await Promise.resolve();
    await Promise.resolve();
    expect(mocks.openURL).not.toHaveBeenCalled();
  });
});
