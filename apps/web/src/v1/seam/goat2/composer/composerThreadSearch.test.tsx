// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { HostClient, type SearchThreadsAnswer } from "../../../../host/client.ts";
import { blankCard, FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu.tsx";
import { useComposerTriggerSources } from "./useComposerTriggerSources.ts";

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
  const card = blankCard("loaded", "user", "Obsidian loaded", "2026-11-28T10:00:00Z", { botId: null, parent: null, model: "m", cwd: "/repo" });
  const answer = (matches: Array<{ threadId: string; title: string }>): SearchThreadsAnswer => ({
    ok: true,
    value: { matches: matches.map((m) => ({ ...m, status: "idle", updatedAt: card.updatedAt, archived: false, source: "title", snippet: "" })), total: matches.length, hasMore: false, nextOffset: null, truncated: false, indexComplete: true },
  });
  function Harness({ query }: { query: string }) {
    const result = useComposerTriggerSources({
      trigger: { kind: "path", query, rangeStart: 0, rangeEnd: query.length + 1 },
      cwd: null, threadId: "active", cardsOverride: { loaded: card }, sideChatAvailable: false, canFork: false,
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

    render("obsidian");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(search).toHaveBeenCalledWith(expect.objectContaining({ query: "obsidian", titlesOnly: true }), expect.any(AbortSignal));
    await act(async () => pending.get("obsidian")!(answer([{ threadId: "loaded", title: "Obsidian remote duplicate" }, { threadId: "older", title: "Obsidian old" }])));
    expect(document.querySelectorAll('[data-composer-item-id="thread:loaded"]')).toHaveLength(1);
    expect(document.querySelector('[data-composer-item-id="thread:loaded"]')?.textContent).toContain("Obsidian loaded");
    expect(document.querySelector('[data-composer-item-id="thread:older"]')).not.toBeNull();

    render("obsidians");
    expect(document.querySelector('[data-composer-item-id="thread:older"]')).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    render("failure");
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    await act(async () => pending.get("obsidians")!(answer([{ threadId: "stale", title: "obsidians stale" }])));
    expect(document.querySelector('[data-composer-item-id="thread:stale"]')).toBeNull();
    await act(async () => pending.get("failure")!({ ok: false, error: { code: "internal", reason: "internal", message: "offline", retryable: true } }));
    expect(document.querySelector('[data-composer-thread-search-error]')?.textContent).toContain("Couldn't search threads.");
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    vi.restoreAllMocks();
  }
});
