// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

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
  reset() {
    this.webViews = [];
    this.tryOpenExternalUrl.mockClear();
  },
}));

vi.mock("react-native", () => ({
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
    expect(webView?.originWhitelist).not.toContain("*");
    expect(webView?.originWhitelist).toContain("about:blank");
    expect(webView?.originWhitelist).toContain("https://env.example");
    expect(webView?.allowFileAccess).toBe(false);
    expect(webView?.allowFileAccessFromFileURLs).toBe(false);
    expect(webView?.allowUniversalAccessFromFileURLs).toBe(false);
    expect(webView?.mixedContentMode).toBe("never");
    expect(webView?.setSupportMultipleWindows).toBe(false);
    expect(webView?.onShouldStartLoadWithRequest).toBeTypeOf("function");

    const decide = webView!.onShouldStartLoadWithRequest!;

    // Initial PDF and fragment page navigation stay allowed.
    expect(decide({ url: pdfUri, isTopFrame: true })).toBe(true);
    expect(
      decide({ url: "https://env.example/api/assets/tok/report.pdf#page=7", isTopFrame: true }),
    ).toBe(true);
    expect(decide({ url: "about:blank", isTopFrame: true })).toBe(true);

    // Unsafe schemes and non-https navigations are blocked fail-closed.
    for (const url of [
      "javascript:alert(1)",
      "file:///etc/passwd",
      "data:text/html,<script>alert(1)</script>",
      "intent://open#Intent;end",
      "tel:+15551234567",
      "shortcuts://run",
      "http://evil.example/phish",
    ]) {
      expect(decide({ url, isTopFrame: true }), `expected block for ${url}`).toBe(false);
    }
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
    expect(webView.originWhitelist).not.toContain("*");
    expect(webView.originWhitelist).toContain("file://");
    const decide = webView.onShouldStartLoadWithRequest!;
    expect(decide({ url: localPdf, isTopFrame: true })).toBe(true);
    expect(decide({ url: `${localPdf}#page=3`, isTopFrame: true })).toBe(true);
    expect(decide({ url: "file:///etc/passwd", isTopFrame: true })).toBe(false);
    expect(decide({ url: "file:///var/mobile/Containers/other.pdf", isTopFrame: true })).toBe(
      false,
    );
  });
});
