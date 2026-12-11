// @vitest-environment jsdom
// Verdicts 95 & 97 + localized indexing progress tests across palette, hook, and footer components.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { blankCard } from "../host/fakeHost.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { openCommandPalette } from "../commandPaletteBus.ts";
import { clearPalettePortStateForTests } from "./palettePort.ts";
import { clearPaletteSearchStatus } from "./paletteSearchStatus.ts";
import {
  usePaletteRemoteThreadSearch,
  type HostThreadSearcher,
  type PaletteThreadSearchRequest,
  type PaletteThreadSearchResult,
  type RemoteThreadSearchState,
} from "./search.ts";
import { PaletteSearchStatusOverlay } from "./PaletteSearchStatusOverlay.tsx";
import { SearchStatusFooter } from "./SearchStatusFooter.tsx";
import { V1CommandPalette } from "./V1CommandPalette.tsx";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => OpenCommandPaletteDialog.preload(), 30_000);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string, title: string, updatedAt = "2026-12-02T12:00:00.000Z"): ThreadCard {
  return {
    ...blankCard(id, "user", title, updatedAt, {
      botId: null,
      parent: null,
      model: "claude-sonnet",
      cwd: "/repo",
    }),
    projectId: "proj-1",
  } as unknown as ThreadCard;
}

describe("Verdict 95 & 97 search states (palette, hook, and SearchStatusFooter)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.useFakeTimers();
    setWebLocaleForTest("en");
    clearPalettePortStateForTests();
    clearPaletteSearchStatus();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    clearPalettePortStateForTests();
    clearPaletteSearchStatus();
    setWebLocaleForTest(null);
    document.documentElement.lang = "en";
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("localizes indexing progress in EN and KO and removes em dashes from status messages", async () => {
    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [],
      hasMore: false,
      indexComplete: false,
      indexProgress: { indexed: 42, total: 120 },
    }));

    let latest: RemoteThreadSearchState | null = null;
    function Harness({ connected }: { connected: boolean }) {
      latest = usePaletteRemoteThreadSearch({
        query: "deploy",
        active: true,
        connected,
        searcher,
        debounceMs: 50,
      });
      return null;
    }

    await act(async () => {
      root.render(createElement(Harness, { connected: true }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60);
    });
    expect((latest as RemoteThreadSearchState | null)?.statusMessage).toBe("Indexing 42 of 120 threads…");
    expect((latest as RemoteThreadSearchState | null)?.statusMessage).not.toContain("—");

    await act(async () => {
      setWebLocaleForTest("ko");
    });
    expect((latest as RemoteThreadSearchState | null)?.statusMessage).toBe("스레드 120개 중 42개 색인 중…");
    expect((latest as RemoteThreadSearchState | null)?.statusMessage).not.toContain("—");

    await act(async () => {
      root.render(createElement(Harness, { connected: false }));
    });
    expect((latest as RemoteThreadSearchState | null)?.statusMessage).toBe("오프라인입니다. 이 기기의 결과만 표시합니다.");
    expect((latest as RemoteThreadSearchState | null)?.statusMessage).not.toContain("—");
  });

  it("propagates hasMore, renders Verdict 95 cap row outside listbox, sets aria-setsize=-1, and announces once at 500ms", async () => {
    const measureHeight = (el: Element) =>
      typeof el.className === "string" && el.className.includes("overflow-x-hidden") ? 800 : 36;
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {
      configurable: true,
      get() {
        return measureHeight(this);
      },
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 520 });
    Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
      configurable: true,
      get() {
        return measureHeight(this);
      },
    });
    HTMLElement.prototype.getBoundingClientRect = function () {
      const h = measureHeight(this);
      return {
        width: 520,
        height: h,
        top: 0,
        left: 0,
        right: 520,
        bottom: h,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      } as DOMRect;
    };

    const cards: Record<string, ThreadCard> = {};
    const matches: Array<PaletteThreadSearchResult["matches"][number]> = [];
    for (let i = 1; i <= 20; i += 1) {
      const id = `t-${String(i).padStart(2, "0")}`;
      const ts = new Date(Date.parse("2026-12-01T00:00:00Z") + i * 60_000).toISOString();
      cards[id] = makeCard(id, `Thread ${i}`, ts);
      matches.push({
        threadId: id,
        projectId: "proj-1",
        title: `Thread ${i}`,
        updatedAt: ts,
        source: "assistant_message",
        snippet: `Matched billing query in thread ${i}`,
        messageId: `m-${i}`,
        messageCreatedAt: ts,
      });
    }

    const searcher = vi.fn<HostThreadSearcher>(async () => ({
      matches,
      hasMore: true,
      indexComplete: true,
    }));

    await act(async () => {
      root.render(
        createElement(V1CommandPalette, {
          browse: async () => ({ error: { message: "unused" } }),
          openProjectFolder: async () => ({ error: "unused" }),
          cards: () => cards,
          openThread: () => {},
          openNewThread: () => {},
          openBot: () => {},
          projectsUnavailable: () => null,
          searcher,
          connected: true,
          bots: [],
        }),
      );
    });

    // Open Command Palette directly via the v1 opener helper.
    await act(async () => {
      openCommandPalette();
    });

    const input = document.querySelector<HTMLInputElement>('[data-command-palette="true"] input')!;
    expect(input).not.toBeNull();
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    await act(async () => {
      setter?.call(input, "billing");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });

    const popup = document.querySelector('[data-command-palette="true"]')!;
    const listbox = popup.querySelector('[role="listbox"]')!;
    const capRow = popup.querySelector<HTMLElement>('[data-testid="search-results-capped-row"]')!;
    expect(capRow).not.toBeNull();
    // Strictly OUTSIDE role="listbox", non-focusable, NOT a live region itself.
    expect(listbox.contains(capRow)).toBe(false);
    expect(capRow.tabIndex).toBeLessThan(0);
    expect(capRow.getAttribute("role")).toBeNull();
    expect(capRow.getAttribute("aria-live")).toBeNull();

    const options = [...listbox.querySelectorAll<HTMLElement>('[role="option"]')];
    // Lifted CommandPaletteThreadItems displays PALETTE_MESSAGE_LIMIT (10) rows even when host returns 20;
    // the Verdict 95 cap count MUST match the actual visible rows on screen (P2 #2).
    expect(options.length).toBe(10);
    expect(capRow.textContent).toBe(
      `Showing the top ${options.length} results. Type more to narrow them down.`,
    );
    // All options have aria-setsize="-1" while capped.
    for (const opt of options) {
      expect(opt.getAttribute("aria-setsize")).toBe("-1");
    }

    // Live region is quiet until ~500 ms after settle.
    const liveRegion = popup.querySelector<HTMLElement>('[data-testid="search-status-live-region"]')!;
    expect(liveRegion.getAttribute("role")).toBe("status");
    expect(liveRegion.getAttribute("aria-live")).toBe("polite");
    expect(liveRegion.getAttribute("aria-atomic")).toBe("true");
    expect(liveRegion.textContent).toBe("");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(liveRegion.textContent).toBe(
      `Showing the top ${options.length} results. Type more to narrow them down.`,
    );

    // Korean copy verification.
    await act(async () => {
      setWebLocaleForTest("ko");
    });
    expect(capRow.textContent).toBe(
      `상위 ${options.length}개 결과만 표시합니다. 검색어를 더 입력해 범위를 좁혀 보세요.`,
    );
  });

  it("renders Verdict 97 partial failure (1, 2, 3+ machines), empty-partial, zero-hosts alert, popover detail, and ordering above cap row in EN and KO", async () => {
    const onRetryFailedPeers = vi.fn();
    const onRetryAll = vi.fn();

    const renderFooter = async (props: Parameters<typeof SearchStatusFooter>[0]) => {
      await act(async () => {
        root.render(createElement(SearchStatusFooter, props));
      });
    };

    // 1 unreachable host + hasMore=true -> partial row pinned ABOVE cap row.
    await renderFooter({
      visibleCount: 20,
      isPending: false,
      hasMore: true,
      unavailableHosts: [{ host: "m1", name: "Mac Studio", reason: "offline" }],
      allHostsFailed: false,
      retryingHosts: false,
      onRetryFailedPeers,
      onRetryAll,
    });
    const partialRow = container.querySelector<HTMLElement>('[data-testid="search-partial-failure-row"]')!;
    const capRow = container.querySelector<HTMLElement>('[data-testid="search-results-capped-row"]')!;
    expect(partialRow.textContent).toContain("Couldn't reach Mac Studio. Results may be incomplete.");
    // No amber/red fill classes.
    expect(partialRow.className).not.toMatch(/amber|red|destructive|warning/i);
    // Partial row is strictly ABOVE cap row.
    expect(partialRow.compareDocumentPosition(capRow) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // Open popover and verify machine detail.
    const trigger = container.querySelector<HTMLButtonElement>('[data-testid="search-unavailable-details-trigger"]')!;
    await act(async () => {
      trigger.click();
    });
    expect(container.querySelector('[data-testid="search-unavailable-popover"]')?.textContent).toContain(
      "Mac Studio: offline",
    );

    // 2 unreachable hosts (EN + KO) with mixed offline + timed_out.
    await renderFooter({
      visibleCount: 10,
      isPending: false,
      hasMore: false,
      unavailableHosts: [
        { host: "m1", name: "Mac Studio", reason: "offline" },
        { host: "m2", name: "Linux Box", reason: "timed_out" },
      ],
      allHostsFailed: false,
      retryingHosts: false,
      onRetryFailedPeers,
      onRetryAll,
    });
    expect(container.querySelector('[data-testid="search-partial-failure-row"]')?.textContent).toContain(
      "Couldn't reach Mac Studio and Linux Box. Results may be incomplete.",
    );
    expect(container.querySelector('[data-testid="search-unavailable-popover"]')?.textContent).toContain(
      "Linux Box: timed out",
    );

    await act(async () => {
      setWebLocaleForTest("ko");
    });
    expect(container.querySelector('[data-testid="search-partial-failure-row"]')?.textContent).toContain(
      "Mac Studio, Linux Box에 연결하지 못했습니다. 결과가 일부만 표시될 수 있습니다.",
    );
    expect(container.querySelector('[data-testid="search-unavailable-popover"]')?.textContent).toContain(
      "Mac Studio: 오프라인",
    );
    expect(container.querySelector('[data-testid="search-unavailable-popover"]')?.textContent).toContain(
      "Linux Box: 시간 초과",
    );

    // 3+ unreachable hosts (EN + KO).
    await renderFooter({
      visibleCount: 0,
      isPending: false,
      hasMore: false,
      unavailableHosts: [
        { host: "m1", name: "Mac Studio", reason: "offline" },
        { host: "m2", name: "Linux Box", reason: "timed_out" },
        { host: "m3", name: "Mac Mini", reason: "offline" },
        { host: "m4", name: "Cloud VM", reason: "timed_out" },
      ],
      allHostsFailed: false,
      retryingHosts: true,
      onRetryFailedPeers,
      onRetryAll,
    });
    expect(container.querySelector('[data-testid="search-partial-empty"]')?.textContent).toBe(
      "응답한 기기에서는 일치하는 항목이 없습니다.",
    );
    expect(container.querySelector('[data-testid="search-partial-failure-row"]')?.textContent).toContain(
      "Mac Studio, Linux Box 외 2대에 연결하지 못했습니다. 결과가 일부만 표시될 수 있습니다.",
    );
    const retryBtn = container.querySelector<HTMLButtonElement>('[data-testid="search-retry-button"]')!;
    expect(retryBtn.getAttribute("aria-disabled")).toBe("true");
    expect(retryBtn.textContent).toBe("다시 시도 중…");
    // Clicking while aria-disabled="true" is ignored.
    await act(async () => {
      retryBtn.click();
    });
    expect(onRetryFailedPeers).not.toHaveBeenCalled();

    await act(async () => {
      setWebLocaleForTest("en");
    });
    expect(container.querySelector('[data-testid="search-partial-empty"]')?.textContent).toBe(
      "No matches on the machines that responded.",
    );
    expect(container.querySelector('[data-testid="search-partial-failure-row"]')?.textContent).toContain(
      "Couldn't reach Mac Studio, Linux Box, and 2 more. Results may be incomplete.",
    );
    expect(retryBtn.textContent).toBe("Retrying…");

    // Zero hosts answered -> role="alert" (EN + KO).
    await renderFooter({
      visibleCount: 0,
      isPending: false,
      hasMore: false,
      unavailableHosts: [],
      allHostsFailed: true,
      retryingHosts: false,
      onRetryFailedPeers,
      onRetryAll,
    });
    const alert = container.querySelector<HTMLElement>('[role="alert"]')!;
    expect(alert.textContent).toContain("Search failed. Couldn't reach any machine.");
    await act(async () => {
      setWebLocaleForTest("ko");
    });
    expect(alert.textContent).toContain("검색에 실패했습니다. 연결할 수 있는 기기가 없습니다.");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="search-retry-button"]')?.click();
    });
    expect(onRetryAll).toHaveBeenCalledTimes(1);
  });

  it("retries ONLY failed peers via hosts filter and appends new hits without shifting existing results", async () => {
    const requests: PaletteThreadSearchRequest[] = [];
    let resolveRetry!: (res: PaletteThreadSearchResult) => void;
    const searcher = vi.fn<HostThreadSearcher>((req) => {
      requests.push(req);
      if (!req.hosts) {
        return Promise.resolve({
          matches: [
            {
              threadId: "t-local-1",
              title: "Local 1",
              updatedAt: "2026-12-01T10:00:00Z",
              source: "assistant_message",
              snippet: "Local hit 1",
            },
            {
              threadId: "t-local-2",
              title: "Local 2",
              updatedAt: "2026-12-01T09:00:00Z",
              source: "assistant_message",
              snippet: "Local hit 2",
            },
          ],
          hasMore: false,
          unavailableHosts: [
            { host: "dev-slow", name: "Linux Box", reason: "timed_out" },
            { host: "dev-off", name: "Mac Mini", reason: "offline" },
          ],
        });
      }
      return new Promise<PaletteThreadSearchResult>((resolve) => {
        resolveRetry = resolve;
      });
    });

    let latest: RemoteThreadSearchState | null = null;
    function Harness() {
      latest = usePaletteRemoteThreadSearch({
        query: "deploy",
        active: true,
        connected: true,
        searcher,
        debounceMs: 50,
      });
      return null;
    }

    await act(async () => {
      root.render(createElement(Harness));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60);
    });
    expect((latest as RemoteThreadSearchState | null)?.matches.map((m) => m.threadId)).toEqual(["t-local-1", "t-local-2"]);
    expect((latest as RemoteThreadSearchState | null)?.unavailableHosts.map((h) => h.host)).toEqual(["dev-slow", "dev-off"]);

    // Click Retry -> sends ONLY failed hosts, keeps existing results untouched while retrying.
    await act(async () => {
      (latest as RemoteThreadSearchState | null)?.retryFailedPeers();
    });
    expect((latest as RemoteThreadSearchState | null)?.retryingHosts).toBe(true);
    expect((latest as RemoteThreadSearchState | null)?.matches.map((m) => m.threadId)).toEqual(["t-local-1", "t-local-2"]);
    expect(requests).toHaveLength(2);
    expect(requests[1]?.hosts).toEqual(["dev-slow", "dev-off"]);

    // Resolve retry: dev-slow recovers with a newer timestamp; dev-off remains offline.
    // Existing results MUST stay at indices 0 and 1 (appended, never shifted!).
    await act(async () => {
      resolveRetry({
        matches: [
          {
            threadId: "t-remote-new",
            host: "dev-slow",
            hostName: "Linux Box",
            title: "Recovered",
            updatedAt: "2026-12-02T23:59:00Z",
            source: "assistant_message",
            snippet: "Recovered hit",
          },
        ],
        unavailableHosts: [{ host: "dev-off", name: "dev-off", reason: "offline" }],
      });
      await Promise.resolve();
    });

    expect((latest as RemoteThreadSearchState | null)?.retryingHosts).toBe(false);
    expect((latest as RemoteThreadSearchState | null)?.matches.map((m) => m.threadId)).toEqual([
      "t-local-1",
      "t-local-2",
      "t-remote-new",
    ]);
    // Display name "Mac Mini" preserved even when retry fallback returned raw host id.
    expect((latest as RemoteThreadSearchState | null)?.unavailableHosts).toEqual([
      { host: "dev-off", name: "Mac Mini", reason: "offline" },
    ]);
  });

  it("keeps debounce active on subsequent queries after a one-shot retrySearch (P2 #1)", async () => {
    const queries: string[] = [];
    const searcher = vi.fn<HostThreadSearcher>(async (req) => {
      queries.push(req.query);
      if (queries.length === 1) throw new Error("boom");
      return { matches: [], hasMore: false, indexComplete: true };
    });

    let latest: RemoteThreadSearchState | null = null;
    function Harness({ query }: { query: string }) {
      latest = usePaletteRemoteThreadSearch({
        query,
        active: true,
        connected: true,
        searcher,
        debounceMs: 160,
      });
      return null;
    }

    await act(async () => {
      root.render(createElement(Harness, { query: "alpha" }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(170);
    });
    expect(queries).toEqual(["alpha"]);
    expect((latest as RemoteThreadSearchState | null)?.failed).toBe(true);

    // Retry fires immediately (0 ms delay).
    await act(async () => {
      (latest as RemoteThreadSearchState | null)?.retrySearch();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });
    expect(queries).toEqual(["alpha", "alpha"]);

    // Subsequent keystroke MUST wait for the 160 ms debounce again.
    await act(async () => {
      root.render(createElement(Harness, { query: "alphab" }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(80);
    });
    expect(queries).toEqual(["alpha", "alpha"]);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(queries).toEqual(["alpha", "alpha", "alphab"]);
  });

  it("renders indexing progress, GOAT 1 searchFailed + Retry, and clears live-region text when states clear (P2 #3/#4, P3 #1/#7)", async () => {
    const onRetryFailedPeers = vi.fn();
    const onRetryAll = vi.fn();

    // Indexing progress row + capped row -> live region announces at 500ms, then clears when uncapped.
    await act(async () => {
      root.render(
        createElement(SearchStatusFooter, {
          visibleCount: 5,
          isPending: false,
          hasMore: true,
          unavailableHosts: [],
          allHostsFailed: false,
          indexProgress: { indexed: 12, total: 50 },
          retryingHosts: false,
          onRetryFailedPeers,
          onRetryAll,
        }),
      );
    });
    expect(container.querySelector('[data-testid="search-indexing-progress-row"]')?.textContent).toBe(
      "Indexing 12 of 50 threads…",
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(container.querySelector('[data-testid="search-status-live-region"]')?.textContent).toBe(
      "Showing the top 5 results. Type more to narrow them down.",
    );

    // Clear capped state -> live region text clears after settle delay.
    await act(async () => {
      root.render(
        createElement(SearchStatusFooter, {
          visibleCount: 5,
          isPending: false,
          hasMore: false,
          unavailableHosts: [],
          allHostsFailed: false,
          indexProgress: null,
          retryingHosts: false,
          onRetryFailedPeers,
          onRetryAll,
        }),
      );
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(container.querySelector('[data-testid="search-status-live-region"]')?.textContent ?? "").toBe("");

    // Non-reachability search error uses GOAT 1 wording + Retry (EN & KO).
    await act(async () => {
      root.render(
        createElement(SearchStatusFooter, {
          visibleCount: 0,
          isPending: false,
          hasMore: false,
          unavailableHosts: [],
          allHostsFailed: false,
          searchFailed: true,
          retryingHosts: false,
          onRetryFailedPeers,
          onRetryAll,
        }),
      );
    });
    const failedRow = container.querySelector<HTMLElement>('[data-testid="search-messages-failed"]')!;
    expect(failedRow.querySelector('[role="status"]')?.textContent).toBe(
      "Couldn't search thread messages.",
    );
    await act(async () => {
      setWebLocaleForTest("ko");
    });
    expect(failedRow.querySelector('[role="status"]')?.textContent).toBe(
      "스레드 메시지를 검색하지 못했습니다.",
    );
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="search-retry-button"]')?.click();
    });
    expect(onRetryAll).toHaveBeenCalledTimes(1);
  });

  it("keeps live region mounted across pending transitions so consecutive capped queries announce only once (Verdict 95)", async () => {
    vi.useFakeTimers();
    const { publishPaletteSearchStatus } = await import("./paletteSearchStatus.ts");
    const popup = document.createElement("div");
    popup.setAttribute("data-command-palette", "true");
    popup.setAttribute("data-palette-mode", "command");
    const listbox = document.createElement("div");
    listbox.setAttribute("role", "listbox");
    for (let i = 0; i < 10; i += 1) {
      const opt = document.createElement("div");
      opt.setAttribute("role", "option");
      opt.textContent = `Match ${i}`;
      listbox.appendChild(opt);
    }
    popup.appendChild(listbox);
    document.body.appendChild(popup);

    try {
      await act(async () => {
        root.render(createElement(PaletteSearchStatusOverlay));
      });

      const baseStatus = {
        active: true,
        resultCount: 10,
        unavailableHosts: [],
        allHostsFailed: false,
        searchFailed: false,
        indexProgress: null,
        retryingHosts: false,
        onRetryFailedPeers: () => {},
        onRetryAll: () => {},
      };

      // Query 1 settles capped -> announces once after 500 ms.
      await act(async () => {
        publishPaletteSearchStatus({ ...baseStatus, query: "dep", isPending: false, hasMore: true });
      });
      const liveNode1 = popup.querySelector<HTMLElement>('[data-testid="search-status-live-region"]');
      expect(liveNode1).not.toBeNull();
      const observedChanges: string[] = [];
      const observer = new MutationObserver(() => {
        observedChanges.push(liveNode1!.textContent ?? "");
      });
      observer.observe(liveNode1!, { childList: true, characterData: true, subtree: true });

      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      expect(liveNode1!.textContent).toBe(
        "Showing the top 10 results. Type more to narrow them down.",
      );
      expect(observedChanges).toHaveLength(1);

      // Query 2 enters pending state -> live region stays mounted (same DOM node, no recreation).
      await act(async () => {
        publishPaletteSearchStatus({ ...baseStatus, query: "depl", isPending: true, hasMore: true });
      });
      expect(popup.querySelector('[data-testid="search-status-live-region"]')).toBe(liveNode1);

      // Query 2 settles STILL capped -> must NOT announce a second time.
      await act(async () => {
        publishPaletteSearchStatus({ ...baseStatus, query: "depl", isPending: false, hasMore: true });
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(600);
      });
      expect(popup.querySelector('[data-testid="search-status-live-region"]')).toBe(liveNode1);
      expect(observedChanges).toHaveLength(1);

      observer.disconnect();
    } finally {
      popup.remove();
    }
  });

  it("surfaces Verdict 97 zero-host alert and Retry in CommandPalette when disconnected from host", async () => {
    vi.useFakeTimers();
    const offlineSearcher = vi.fn<HostThreadSearcher>(async () => ({
      matches: [],
      hasMore: false,
      indexComplete: true,
    }));

    await act(async () => {
      root.render(
        createElement(V1CommandPalette, {
          browse: async () => ({ error: { message: "unused" } }),
          openProjectFolder: async () => ({ error: "unused" }),
          cards: () => ({}),
          openThread: () => {},
          openNewThread: () => {},
          openBot: () => {},
          projectsUnavailable: () => null,
          searcher: offlineSearcher,
          connected: false,
          bots: [],
        }),
      );
    });
    await act(async () => {
      openCommandPalette();
    });
    const input = document.querySelector<HTMLInputElement>('[data-command-palette="true"] input')!;
    expect(input).not.toBeNull();
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    await act(async () => {
      setValue?.call(input, "deploy");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });

    const alert = document.querySelector<HTMLElement>('[data-testid="search-all-hosts-failed"]');
    expect(alert).not.toBeNull();
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toContain("Search failed. Couldn't reach any machine.");
    expect(document.querySelector('[data-testid="search-retry-button"]')).not.toBeNull();
    expect(offlineSearcher).not.toHaveBeenCalled();
  });
});
