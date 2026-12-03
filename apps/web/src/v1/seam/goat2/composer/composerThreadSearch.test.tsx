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
