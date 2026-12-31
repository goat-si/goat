// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PreviewUnreachable } from "./PreviewUnreachable.tsx";
import { resetPreviewAutoRetry } from "./previewAutoRetry.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: state,
  });
  document.dispatchEvent(new Event("visibilitychange"));
}

function setOnline(online: boolean) {
  Object.defineProperty(navigator, "onLine", {
    configurable: true,
    value: online,
  });
  window.dispatchEvent(new Event(online ? "online" : "offline"));
}

beforeEach(() => {
  vi.useFakeTimers();
  setVisibility("visible");
  setOnline(true);
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

/** A failed page that retries by itself, with a fresh backoff. */
const failedPage = (scopeKey: string, url: string, code: number, description: string) => {
  resetPreviewAutoRetry(scopeKey);
  const onReload = vi.fn();
  const page = <PreviewUnreachable url={url} code={code} description={description} onReload={onReload} autoRetry={{ scopeKey, active: true, loading: false }} />;
  return { onReload, page };
};

describe("PreviewUnreachable bounded backoff auto-retry", () => {
  it("advances backoff across LoadFailed -> Loading -> LoadFailed remounts (1s, 1s, 2s, 3s, 5s) and resets on Success", () => {
    const scopeKey = "tab:remount-backoff";
    const { onReload, page } = failedPage(scopeKey, "http://localhost:4173/", -102, "ERR_CONNECTION_REFUSED");
    const mountFailed = () => act(() => root.render(<StrictMode>{page}</StrictMode>));

    const simulateLoadingAndFailAgain = () => {
      // Simulates V1BrowserTab unmounting PreviewUnreachable while navStatus === Loading,
      // then remounting it when the reload fails with the same error.
      act(() => {
        root.render(<div data-loading="" />);
      });
      mountFailed();
    };

    mountFailed();
    expect(host.querySelector('[data-preview-auto-retry-status="server"]')).not.toBeNull();

    // Toggling Details must NOT reset the pending retry timer.
    const detailsBtn = host.querySelectorAll("button")[0]!;
    act(() => {
      vi.advanceTimersByTime(600);
      detailsBtn.click();
      vi.advanceTimersByTime(400);
    });
    expect(onReload).toHaveBeenCalledTimes(1);

    // Attempts 2 to 5, each this long after its remount.
    for (const [index, delay] of [1_000, 2_000, 3_000, 5_000].entries()) {
      simulateLoadingAndFailAgain();
      act(() => vi.advanceTimersByTime(delay - 1));
      expect(onReload).toHaveBeenCalledTimes(index + 1);
      act(() => vi.advanceTimersByTime(1));
      expect(onReload).toHaveBeenCalledTimes(index + 2);
    }

    // Reset (as on Success or manual Reload) restores the 1000ms initial delay.
    resetPreviewAutoRetry(scopeKey);
    simulateLoadingAndFailAgain();
    act(() => vi.advanceTimersByTime(1000));
    expect(onReload).toHaveBeenCalledTimes(6);
  });

  it("pauses while hidden and waits for online on ERR_INTERNET_DISCONNECTED", () => {
    const { onReload, page } = failedPage("tab:visibility-online", "https://example.com/", -106, "ERR_INTERNET_DISCONNECTED");
    setOnline(false);
    act(() => root.render(page));

    expect(host.querySelector('[data-preview-auto-retry-status="online"]')).not.toBeNull();
    act(() => vi.advanceTimersByTime(10_000));
    expect(onReload).not.toHaveBeenCalled();

    // Hide the document before coming online -> still paused.
    act(() => {
      setVisibility("hidden");
      setOnline(true);
      vi.advanceTimersByTime(10_000);
    });
    expect(onReload).not.toHaveBeenCalled();

    // Become visible while online -> retries after 1000ms.
    act(() => {
      setVisibility("visible");
      vi.advanceTimersByTime(1000);
    });
    expect(onReload).toHaveBeenCalledTimes(1);
  });

  it("never auto-retries certificate errors or redirect loops", () => {
    const { onReload, page } = failedPage("tab:cert-error", "https://self-signed.local/", -202, "ERR_CERT_AUTHORITY_INVALID");
    act(() => root.render(page));

    expect(host.querySelector("[data-preview-auto-retry-status]")).toBeNull();
    act(() => vi.advanceTimersByTime(30_000));
    expect(onReload).not.toHaveBeenCalled();
  });
});
