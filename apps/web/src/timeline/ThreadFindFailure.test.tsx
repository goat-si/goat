// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { closeThreadFind, openThreadFind, setThreadFindQuery } from "../components/chat/threadFindStore.ts";
import { ThreadFind, type HostThreadFindResult } from "./ThreadFind.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("ThreadFind host failure and retry", () => {
  afterEach(() => {
    vi.useRealTimers();
    closeThreadFind();
    document.body.innerHTML = "";
  });

  it("shows Search failed when host find fails, never auto-loops onLoadOlder, and retries on Retry or new query", async () => {
    vi.useFakeTimers();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const loadOlder = vi.fn();
    let shouldFail = true;
    const findInThread = vi.fn(async (): Promise<HostThreadFindResult> => {
      if (shouldFail) throw new Error("store_error");
      return {
        matches: [{ entryId: "m-1", runId: "r-1", occurrence: 0, seq: 1 }],
        total: 1,
        scannedThroughSeq: 10,
      };
    });

    const render = () =>
      root.render(
        createElement(ThreadFind, {
          enabled: true,
          threadKey: "t",
          items: [],
          hasOlder: true,
          loading: false,
          pageError: null,
          onLoadOlder: loadOlder,
          onFindInThread: findInThread,
          connected: true,
          children: null,
        }),
      );

    try {
      act(() => {
        openThreadFind("t");
        setThreadFindQuery("t", "needle");
        render();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(150);
      });

      expect(loadOlder).toHaveBeenCalledTimes(0);
      expect(findInThread).toHaveBeenCalledTimes(1);
      expect(host.textContent).toContain("Search failed");
      expect(host.querySelector('[role="search"]')?.getAttribute("aria-busy")).toBe("false");

      // Clicking Retry re-runs host find and settles cleanly on success.
      shouldFail = false;
      const retryBtn = Array.from(host.querySelectorAll("button")).find((b) => b.textContent?.includes("Retry"));
      expect(retryBtn).toBeDefined();
      act(() => retryBtn!.click());
      await act(async () => {
        await vi.advanceTimersByTimeAsync(150);
        await import("./threadFindHostMerge.ts");
      });

      expect(findInThread).toHaveBeenCalledTimes(2);
      expect(loadOlder).toHaveBeenCalledTimes(0);
      expect(host.querySelector("[data-thread-find-count]")?.textContent).toBe("1/1");
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });
});
