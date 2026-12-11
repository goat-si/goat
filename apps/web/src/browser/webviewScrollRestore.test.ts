import { describe, expect, it, vi } from "vitest";

import { captureWebviewDocumentScroll, forgetWebviewDocumentScroll, preserveWebviewDocumentScroll, restoreWebviewDocumentScroll } from "./webviewScrollRestore";

describe("webview document scroll restoration", () => {
  it("bounds retries and lets a later dom-ready retry", async () => {
    vi.useFakeTimers();
    const webview = { executeJavaScript: vi.fn(async () => ({ scrollLeft: 0, scrollTop: 0 })) };
    preserveWebviewDocumentScroll("tab-bounded", { scrollLeft: 0, scrollTop: 200 });
    const restoring = restoreWebviewDocumentScroll("tab-bounded", webview);
    await vi.advanceTimersByTimeAsync(120_000);
    await restoring;
    expect(webview.executeJavaScript.mock.calls.length).toBeLessThanOrEqual(40);
    forgetWebviewDocumentScroll("tab-bounded");
    vi.useRealTimers();
  });

  it("cancels an older loop when dom-ready starts a replacement", async () => {
    vi.useFakeTimers();
    const old = { executeJavaScript: vi.fn(async () => ({ scrollLeft: 0, scrollTop: 0 })) };
    const replacement = { executeJavaScript: vi.fn(async () => ({ scrollLeft: 0, scrollTop: 200 })) };
    preserveWebviewDocumentScroll("tab-replacement", { scrollLeft: 0, scrollTop: 200 });
    const first = restoreWebviewDocumentScroll("tab-replacement", old);
    await vi.advanceTimersByTimeAsync(0);
    await restoreWebviewDocumentScroll("tab-replacement", replacement);
    await vi.advanceTimersByTimeAsync(50);
    await first;
    expect(old.executeJavaScript).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });

  it("aborts a hung guest script without waiting for it", async () => {
    const controller = new AbortController();
    const webview = { executeJavaScript: vi.fn(() => new Promise<unknown>(() => {})) };
    preserveWebviewDocumentScroll("tab-abort", { scrollLeft: 0, scrollTop: 200 });
    const restoring = restoreWebviewDocumentScroll("tab-abort", webview, controller.signal);
    await Promise.resolve();
    controller.abort();
    await restoring;
    expect(webview.executeJavaScript).toHaveBeenCalledTimes(1);
    forgetWebviewDocumentScroll("tab-abort");
  });
  it("retries a clamped scroll until growing content reaches the saved position", async () => {
    vi.useFakeTimers();
    const position = { scrollLeft: 18, scrollTop: 420 };
    let restoreCalls = 0;
    const webview = {
      executeJavaScript: vi.fn(async (code: string) => {
        if (code.startsWith("({ scrollLeft:")) return position;
        restoreCalls += 1;
        return restoreCalls === 1 ? { scrollLeft: 18, scrollTop: 0 } : position;
      }),
    };
    const captured = await captureWebviewDocumentScroll(webview);
    expect(captured).toEqual(position);
    preserveWebviewDocumentScroll("tab-growing", captured!);

    const restoring = restoreWebviewDocumentScroll("tab-growing", webview);
    await vi.advanceTimersByTimeAsync(0);
    expect(restoreCalls).toBe(1);
    await vi.advanceTimersByTimeAsync(50);
    await restoring;
    expect(restoreCalls).toBe(2);

    await restoreWebviewDocumentScroll("tab-growing", webview);
    expect(restoreCalls).toBe(2);
    vi.useRealTimers();
  });

  it("cancels a pending retry when the tab closes and its saved position is cleared", async () => {
    vi.useFakeTimers();
    const position = { scrollLeft: 0, scrollTop: 200 };
    let restoreCalls = 0;
    const webview = {
      executeJavaScript: vi.fn(async () => {
        restoreCalls += 1;
        return { scrollLeft: 0, scrollTop: 0 };
      }),
    };
    preserveWebviewDocumentScroll("tab-closed", position);
    const restoring = restoreWebviewDocumentScroll("tab-closed", webview);
    await vi.advanceTimersByTimeAsync(0);
    expect(restoreCalls).toBe(1);
    forgetWebviewDocumentScroll("tab-closed", position);
    await vi.advanceTimersByTimeAsync(50);
    await restoring;
    expect(restoreCalls).toBe(1);
    vi.useRealTimers();
  });

  it("stops retrying when the guest reports user interaction", async () => {
    const position = { scrollLeft: 0, scrollTop: 200, url: "https://example.test/article" };
    const webview = { executeJavaScript: vi.fn<(script: string) => Promise<{ cancelled: boolean; url: string; scrollLeft: number; scrollTop: number }>>(async () => ({ cancelled: true, url: position.url, scrollLeft: 0, scrollTop: 0 })) };
    preserveWebviewDocumentScroll("tab-interacted", position);
    await restoreWebviewDocumentScroll("tab-interacted", webview);
    expect(webview.executeJavaScript).toHaveBeenCalledTimes(1);
    expect(webview.executeJavaScript.mock.calls[0]![0]).toContain('"wheel"');
    await restoreWebviewDocumentScroll("tab-interacted", webview);
    expect(webview.executeJavaScript).toHaveBeenCalledTimes(1);
  });

  it("drops a saved offset when the guest has navigated to another URL", async () => {
    const position = { scrollLeft: 0, scrollTop: 200, url: "https://example.test/old" };
    const webview = { executeJavaScript: vi.fn(async () => ({ url: "https://example.test/new", scrollLeft: 0, scrollTop: 0 })) };
    preserveWebviewDocumentScroll("tab-navigated", position);
    await restoreWebviewDocumentScroll("tab-navigated", webview);
    expect(webview.executeJavaScript).toHaveBeenCalledTimes(1);
    await restoreWebviewDocumentScroll("tab-navigated", webview);
    expect(webview.executeJavaScript).toHaveBeenCalledTimes(1);
  });
});
