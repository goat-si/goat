// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import type { SearchThreadsAnswer } from "@goat2/client";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { useComposerTriggerSources, type WorkspacePathSearchPort } from "./useComposerTriggerSources.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("debounces title searches, hides stale hits, deduplicates cards, and shows failures", async () => {
  vi.useFakeTimers();
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const fake = new FakeHost({ epoch: "test", threads: {}, bots: [], projects: [] });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const pending = new Map<string, (answer: SearchThreadsAnswer) => void>();
  const search = vi.spyOn(client, "searchThreads").mockImplementation(({ query }) =>
    new Promise((resolve) => pending.set(query, resolve)),
  );
  const card = blankCard("loaded", "user", "Obsidian loaded", "2026-11-28T10:00:00Z", { botId: null, parent: null, model: "m", cwd: "/home/dev/.goat2/worktrees/repo/lane-1234567890abcdef" });
  const remoteCard = { ...card, id: "remote-card", title: "Unrelated", machine: { nodeId: "m4", name: " Studio Mini " } };
  const answer = (matches: Array<{ threadId: string; title: string; kind?: "user" | "bot" | "worker"; sideChat?: boolean; host?: string; hostName?: string }>): SearchThreadsAnswer => ({
    ok: true,
    value: { matches: matches.map((m) => ({ ...m, status: "idle", updatedAt: card.updatedAt, archived: false, source: "title", snippet: "" })), total: matches.length, hasMore: false, nextOffset: null, truncated: false, indexComplete: true },
  });
  function Harness({ query }: { query: string }) {
    const result = useComposerTriggerSources({
      trigger: { kind: "path", query, rangeStart: 0, rangeEnd: query.length + 1 },
      cwd: null, threadId: "active", cardsOverride: { loaded: card, "remote-card": remoteCard }, sideChatAvailable: false, canFork: false,
      globalSkillsOverride: [], computerUseTargetsOverride: null,
    });
    return createElement(ComposerTriggerMenu, {
      open: true, triggerKind: "path", ...result, highlightedIndex: 0,
      onHighlightIndex: () => {}, onSelect: () => {}, onDismiss: () => {},
    });
  }
  const render = (query: string) => act(() => root.render(createElement(HostProvider, {
    value: { client, now: () => new Date(), desktop: false, build: null },
    children: createElement(Harness, { query }),
  })));
  try {
    render("");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    render("o");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(search).not.toHaveBeenCalled();

    render("obs");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(search).toHaveBeenCalledWith(
      expect.objectContaining({ query: "obs", titlesOnly: true, kinds: ["user"], excludeSideChats: true }),
      expect.any(AbortSignal),
    );
    await act(async () => pending.get("obs")!(answer([
      { threadId: "loaded", title: "Obsidian remote duplicate" }, { threadId: "older", title: "Obsidian old" },
      { threadId: "bot", title: "Obsidian bot", kind: "bot" }, { threadId: "worker", title: "Obsidian worker", kind: "worker" },
      { threadId: "side", title: "Obsidian side", sideChat: true },
      { threadId: "peer", title: "Obsidian peer", host: "m2", hostName: "Mac Studio" },
    ])));
    expect(document.querySelectorAll('[data-composer-item-id="thread:loaded"]')).toHaveLength(1);
    expect(document.querySelector('[data-composer-item-id="thread:loaded"]')?.textContent).toContain("Obsidian loaded");
    expect(document.querySelector('[data-composer-item-id="thread:loaded"]')?.textContent).toContain("repo");
    expect(document.querySelector('[data-composer-item-id="thread:loaded"]')?.textContent).not.toContain("lane-1234567890abcdef");
    expect(document.querySelector('[data-composer-item-id="thread:older"]')).not.toBeNull();
    for (const id of ["bot", "worker", "side"]) expect(document.querySelector(`[data-composer-item-id="thread:${id}"]`)).toBeNull();
    expect(document.querySelector('[data-composer-item-id="thread:m2:peer"]')?.textContent).toContain("Thread · Mac Studio");

    const older = document.querySelector('[data-composer-item-id="thread:older"]');
    render("obsi");
    expect(document.querySelector('[data-composer-item-id="thread:older"]')).toBe(older);
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    await act(async () => pending.get("obsi")!(answer([
      { threadId: "older", title: "Obsidian old" },
      { threadId: "fallback", title: "Obsidian fallback", host: "m3" },
    ])));
    expect(document.querySelector('[data-composer-item-id="thread:older"]')).toBe(older);
    expect(document.querySelector('[data-composer-item-id="thread:m3:fallback"]')?.textContent).toContain("Thread · m3");
    render("obsid");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    render("failure");
    expect(document.querySelector('[data-composer-item-id="thread:older"]')).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    await act(async () => pending.get("obsid")!(answer([{ threadId: "stale", title: "obsid stale" }])));
    expect(document.querySelector('[data-composer-item-id="thread:stale"]')).toBeNull();
    await act(async () => pending.get("failure")!({ ok: false, error: { code: "internal", reason: "internal", message: "offline", retryable: true } }));
    expect(document.querySelector('[data-composer-thread-search-error]')?.textContent).toContain("Couldn't search threads.");
    render("resolved");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    await act(async () => pending.get("resolved")!(answer([{ threadId: "resolved", title: "Resolved thread", host: "m4" }])));
    expect(document.querySelector('[data-composer-item-id="thread:m4:resolved"]')?.textContent).toContain("Thread · Studio Mini");
    render("hidden");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    await act(async () => pending.get("hidden")!(answer([
      { threadId: "hidden-bot", title: "Hidden bot", kind: "bot" },
      { threadId: "hidden-worker", title: "Hidden worker", kind: "worker" },
      { threadId: "hidden-side", title: "Hidden side", sideChat: true },
    ])));
    for (const id of ["hidden-bot", "hidden-worker", "hidden-side"]) expect(document.querySelector(`[data-composer-item-id="thread:${id}"]`)).toBeNull();
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  }
});

it("shows read-specific file-search and thread-search errors with a real Retry button in EN and KO instead of a false empty state", async () => {
  vi.useFakeTimers();
  setWebLocaleForTest("en");
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const fake = new FakeHost({ epoch: "test", threads: {}, bots: [], projects: [] });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });

  let fileAttempt = 0;
  const pathSearchPort: WorkspacePathSearchPort = {
    search: vi.fn(async () => {
      fileAttempt += 1;
      if (fileAttempt === 1) {
        throw new Error("workspace search unavailable");
      }
      return { entries: [{ path: "src/recovered.ts", kind: "file" as const }], truncated: false };
    }),
  };

  let threadAttempt = 0;
  const searchThreadsSpy = vi.spyOn(client, "searchThreads").mockImplementation(async () => {
    threadAttempt += 1;
    if (threadAttempt === 1) {
      return { ok: false, error: { code: "internal", reason: "internal", message: "boom", retryable: true } };
    }
    return {
      ok: true,
      value: {
        matches: [
          {
            threadId: "t-recovered",
            title: "Recovered thread",
            status: "idle",
            updatedAt: "2026-12-01T10:00:00Z",
            archived: false,
            source: "title",
            snippet: "Recovered thread",
          },
        ],
        total: 1,
        hasMore: false,
        nextOffset: null,
        truncated: false,
        indexComplete: true,
      },
    };
  });

  function Harness({ query }: { query: string }) {
    const result = useComposerTriggerSources({
      trigger: { kind: "path", query, rangeStart: 0, rangeEnd: query.length + 1 },
      cwd: "/repo",
      threadId: "active",
      pathSearchPort,
      cardsOverride: {},
      sideChatAvailable: false,
      canFork: false,
      globalSkillsOverride: [],
      computerUseTargetsOverride: null,
    } as unknown as Parameters<typeof useComposerTriggerSources>[0]);
    return createElement(ComposerTriggerMenu, {
      open: true,
      triggerKind: "path",
      ...result,
      highlightedIndex: 0,
      onHighlightIndex: () => {},
      onSelect: () => {},
      onDismiss: () => {},
    });
  }

  const renderQuery = (query: string) =>
    act(() =>
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness, { query }),
        }),
      ),
    );

  try {
    // 1. `@file:recovered` -> file search rejects: shows read-specific error + Retry OUTSIDE listbox, NOT false empty state.
    renderQuery("file:recovered");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120);
    });
    const fileError = document.querySelector<HTMLElement>('[data-composer-search-error="true"]')!;
    expect(fileError).not.toBeNull();
    expect(fileError.textContent).toContain("Couldn't search files.");
    expect(document.querySelector('[data-composer-trigger-empty="true"]')).toBeNull();
    const listbox = document.querySelector('[role="listbox"]');
    expect(listbox?.contains(fileError) ?? false).toBe(false);

    // Korean copy verification.
    await act(async () => {
      setWebLocaleForTest("ko");
    });
    expect(fileError.textContent).toContain("파일을 검색하지 못했습니다.");
    const retryBtn = document.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]')!;
    expect(retryBtn.textContent).toBe("다시 시도");

    // Click Retry -> re-queries and recovers file result.
    await act(async () => {
      retryBtn.click();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20);
    });
    expect(pathSearchPort.search).toHaveBeenCalledTimes(2);
    expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();
    expect(document.querySelector('[data-composer-item-id="path:src/recovered.ts"]')).not.toBeNull();

    // 2. `@thread:recover` -> thread search fails, shows localized KO/EN error + Retry, then recovers.
    renderQuery("thread:recover");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(220);
    });
    const threadError = document.querySelector<HTMLElement>('[data-composer-search-error="true"]')!;
    expect(threadError.textContent).toContain("스레드를 검색하지 못했습니다.");
    await act(async () => {
      setWebLocaleForTest("en");
    });
    expect(threadError.textContent).toContain("Couldn't search threads.");
    const threadRetry = document.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]')!;
    expect(threadRetry.textContent).toBe("Retry");
    await act(async () => {
      threadRetry.click();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20);
    });
    expect(searchThreadsSpy).toHaveBeenCalledTimes(2);
    expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();
    expect(document.querySelector('[data-composer-item-id="thread:t-recovered"]')).not.toBeNull();
  } finally {
    setWebLocaleForTest(null);
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  }
});

it("surfaces partial-failure unavailableHosts and targeted Retry in composer @thread search", async () => {
  vi.useFakeTimers();
  setWebLocaleForTest("en");
  const fake = new FakeHost({ epoch: "test", threads: {}, bots: [], projects: [] });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const calls: Array<{ hosts?: ReadonlyArray<string> }> = [];
  let attempt = 0;
  vi.spyOn(client, "searchThreads").mockImplementation(async (input) => {
    calls.push({ ...(input.hosts ? { hosts: input.hosts } : {}) });
    attempt += 1;
    if (attempt === 1) {
      return {
        ok: true,
        value: {
          matches: [],
          total: 0,
          hasMore: false,
          nextOffset: null,
          truncated: false,
          indexComplete: true,
          unavailableHosts: [{ host: "dev-air", name: "MacBook Air", reason: "offline" as const }],
        },
      };
    }
    return {
      ok: true,
      value: {
        matches: [
          {
            threadId: "t-air-1",
            title: "Air Deploy Notes",
            status: "idle" as const,
            updatedAt: "2026-12-03T02:00:00Z",
            archived: false,
            source: "title" as const,
            snippet: "Air Deploy Notes",
            host: "dev-air",
            hostName: "MacBook Air",
            kind: "user" as const,
            sideChat: false,
          },
        ],
        total: 1,
        hasMore: false,
        nextOffset: null,
        truncated: false,
        indexComplete: true,
        unavailableHosts: [],
      },
    };
  });

  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);

  function Harness() {
    const result = useComposerTriggerSources({
      cwd: "/repo",
      threadId: "active",
      trigger: { kind: "path", query: "thread:deploy", rangeStart: 0, rangeEnd: 14 },
      providers: [],
      cardsOverride: {},
      browserTabsOverride: [],
      computerUseTargetsOverride: null,
    } as unknown as Parameters<typeof useComposerTriggerSources>[0]);
    return createElement(ComposerTriggerMenu, {
      open: true,
      triggerKind: "path",
      ...result,
      highlightedIndex: 0,
      onHighlightIndex: () => {},
      onSelect: () => {},
      onDismiss: () => {},
    });
  }

  try {
    act(() =>
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness),
        }),
      ),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(220);
    });
    const partialError = document.querySelector<HTMLElement>('[data-composer-search-error="true"]')!;
    expect(partialError).not.toBeNull();
    expect(partialError.textContent).toContain("Couldn't reach MacBook Air. Results may be incomplete.");
    const retryBtn = document.querySelector<HTMLButtonElement>('[data-testid="composer-search-retry-button"]')!;
    expect(retryBtn).not.toBeNull();

    await act(async () => {
      retryBtn.click();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20);
    });
    expect(calls).toEqual([{}, { hosts: ["dev-air"] }]);
    expect(document.querySelector('[data-composer-search-error="true"]')).toBeNull();
    expect(document.querySelector('[data-composer-item-id="thread:dev-air:t-air-1"]')).not.toBeNull();
  } finally {
    setWebLocaleForTest(null);
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  }
});
