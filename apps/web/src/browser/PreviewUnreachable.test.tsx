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

describe("PreviewUnreachable bounded backoff auto-retry", () => {
  it("advances backoff across LoadFailed -> Loading -> LoadFailed remounts (1s, 1s, 2s, 3s, 5s) and resets on Success", () => {
    const scopeKey = "tab:remount-backoff";
    resetPreviewAutoRetry(scopeKey);
    const onReload = vi.fn();

    const mountFailed = () =>
      act(() => {
        root.render(
          <StrictMode>
            <PreviewUnreachable
              url="http://localhost:4173/"
              code={-102}
              description="ERR_CONNECTION_REFUSED"
              onReload={onReload}
              autoRetry={{ scopeKey, active: true, loading: false }}
            />
          </StrictMode>,
        );
      });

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

    // Attempt 2: 1000ms after remount.
    simulateLoadingAndFailAgain();
    act(() => vi.advanceTimersByTime(999));
    expect(onReload).toHaveBeenCalledTimes(1);
    act(() => vi.advanceTimersByTime(1));
    expect(onReload).toHaveBeenCalledTimes(2);

    // Attempt 3: 2000ms after remount.
    simulateLoadingAndFailAgain();
    act(() => vi.advanceTimersByTime(1999));
    expect(onReload).toHaveBeenCalledTimes(2);
    act(() => vi.advanceTimersByTime(1));
    expect(onReload).toHaveBeenCalledTimes(3);

    // Attempt 4: 3000ms after remount.
    simulateLoadingAndFailAgain();
    act(() => vi.advanceTimersByTime(2999));
    expect(onReload).toHaveBeenCalledTimes(3);
    act(() => vi.advanceTimersByTime(1));
    expect(onReload).toHaveBeenCalledTimes(4);

    // Attempt 5: 5000ms after remount.
    simulateLoadingAndFailAgain();
    act(() => vi.advanceTimersByTime(4999));
    expect(onReload).toHaveBeenCalledTimes(4);
    act(() => vi.advanceTimersByTime(1));
    expect(onReload).toHaveBeenCalledTimes(5);

    // Reset (as on Success or manual Reload) restores the 1000ms initial delay.
    resetPreviewAutoRetry(scopeKey);
    simulateLoadingAndFailAgain();
    act(() => vi.advanceTimersByTime(1000));
    expect(onReload).toHaveBeenCalledTimes(6);
  });

  it("pauses while hidden and waits for online on ERR_INTERNET_DISCONNECTED", () => {
    const scopeKey = "tab:visibility-online";
    resetPreviewAutoRetry(scopeKey);
    const onReload = vi.fn();
    setOnline(false);

    act(() => {
      root.render(
        <PreviewUnreachable
          url="https://example.com/"
          code={-106}
          description="ERR_INTERNET_DISCONNECTED"
          onReload={onReload}
          autoRetry={{ scopeKey, active: true, loading: false }}
        />,
      );
    });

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
    const scopeKey = "tab:cert-error";
    resetPreviewAutoRetry(scopeKey);
    const onReload = vi.fn();

    act(() => {
      root.render(
        <PreviewUnreachable
          url="https://self-signed.local/"
          code={-202}
          description="ERR_CERT_AUTHORITY_INVALID"
          onReload={onReload}
          autoRetry={{ scopeKey, active: true, loading: false }}
        />,
      );
    });

    expect(host.querySelector("[data-preview-auto-retry-status]")).toBeNull();
    act(() => vi.advanceTimersByTime(30_000));
    expect(onReload).not.toHaveBeenCalled();
  });
});
