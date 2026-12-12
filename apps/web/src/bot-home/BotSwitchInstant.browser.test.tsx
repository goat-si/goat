// Owner report 2026-12-11: clicking a bot could leave the old screen up for seconds. The click committed the new bot
// and remounted its whole chat (history rows, timeline, inspector) in one synchronous render, so nothing painted until
// all of it was built. The first commit after the click must already show the new bot (sidebar selection, its live
// composer) with the transcript and inspector still pending; the heavy parts arrive in a later, interruptible render.
import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";
import { DeferredMount } from "./deferredMount.tsx";
import { BotInspector } from "../slot-features/bot-inspector/BotInspector.tsx";
import { botRow, connectedClient, makeBotCard } from "./botChatTestHarness.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";

vi.setConfig({ testTimeout: 60_000 });
beforeEach(() => setUpDom());
afterEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  tearDown();
});

interface CommitView {
  readonly selected: string | null;
  readonly composerLabel: string | null;
  readonly transcriptPending: boolean;
  readonly timelineThread: string | null;
  readonly inspectorBot: string | null;
  readonly inspectorPending: boolean;
}

function readView(root: HTMLElement): CommitView {
  const editor = root.querySelector<HTMLElement>('[data-bot-chat-column] [contenteditable="true"]');
  return {
    selected: root.querySelector<HTMLElement>('[data-bot-row][aria-current="true"]')?.dataset.botRow ?? null,
    composerLabel: editor?.getAttribute("aria-label") ?? null,
    transcriptPending: root.querySelector("[data-bot-chat-column] [data-bot-transcript-pending]") !== null,
    timelineThread: root.querySelector<HTMLElement>("[data-bot-chat-column] [data-bot-timeline]")?.dataset.botTimeline ?? null,
    inspectorBot: root.querySelector<HTMLElement>("[data-bot-inspector]")?.dataset.botInspector ?? null,
    inspectorPending: root.querySelector("[data-bot-panel-pending]") !== null,
  };
}

it("paints the clicked bot with its live composer on the first commit, before its timeline and inspector render", async () => {
  await page.viewport(1440, 900);
  const { container } = await mountBotHome({ botId: "standup" });
  await waitFor(() => container.querySelector('[data-bot-timeline="t-standup"]'), "Standup's timeline");
  await waitFor(() => container.querySelector('[data-bot-inspector="standup"]'), "Standup's inspector");

  // Record what each React commit leaves in the DOM: a MutationObserver callback runs in the microtask right after the
  // commit's DOM writes, before the next task (where a background render would run).
  const commits: CommitView[] = [];
  const observer = new MutationObserver(() => commits.push(readView(container)));
  observer.observe(container, { childList: true, subtree: true, attributes: true, characterData: true });
  // A real click, outside act(): act() would flush the background render into the same turn.
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
  const row = container.querySelector<HTMLElement>('[data-bot-row="scout"]');
  expect(row).not.toBeNull();
  row!.click();
  // Drain microtasks only (React's sync flush, then the observer's record); no task boundary, so no background render.
  for (let i = 0; i < 10; i++) await Promise.resolve();
  const first = commits[0];
  expect(first, "the click committed nothing in its own turn").toBeDefined();
  expect(first).toMatchObject({ selected: "scout", composerLabel: expect.stringContaining("Scout") });
  // The heavy parts have not rendered yet: the transcript and the inspector show their calm placeholders, never the
  // previous bot's.
  expect(first).toMatchObject({ transcriptPending: true, timelineThread: null, inspectorPending: true, inspectorBot: null });

  // Then they arrive on their own, without another click.
  await waitFor(() => container.querySelector('[data-bot-timeline="t-scout"]'), "Scout's timeline");
  await waitFor(() => container.querySelector('[data-bot-inspector="scout"]'), "Scout's inspector");
  observer.disconnect();
  const settled = readView(container);
  expect(settled).toMatchObject({ selected: "scout", transcriptPending: false, timelineThread: "t-scout", inspectorPending: false, inspectorBot: "scout" });
  // The composer the person saw on the first commit is the one that stays (same label, never replaced by another bot's).
  expect(settled.composerLabel).toBe(first!.composerLabel);
});


// Review P1: "Open Work" opens the panel and scrolls its Tasks section into view. The inspector now mounts in a deferred
// render that can take many frames for a busy bot, so the request waits in the inspector itself and is consumed when its
// Tasks section commits, however long that takes (no frame budget to run out).
it("scrolls Open Work's Tasks section once a slow, deferred inspector finally mounts", async () => {
  function Slow({ ms }: { readonly ms: number }) {
    const until = performance.now() + ms;
    while (performance.now() < until) { /* a busy row of a long task list */ }
    return null;
  }
  const card = makeBotCard("t-open-work");
  const { client } = connectedClient(card);
  const scrolled: Element[] = [];
  const scrollSpy = vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(function (this: Element) { scrolled.push(this); });
  const handled = vi.fn();
  const host = document.createElement("div");
  document.body.appendChild(host);
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
  const root = createRoot(host);
  const started = performance.now();
  root.render(
    createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-11T03:00:00Z"), desktop: false, build: null },
      children: createElement(ProvidersProvider, {
        port: null,
        children: createElement(DeferredMount, {
          fallback: createElement("span", { "data-bot-panel-pending": "" }),
          // Longer than the 30 frames a one-shot lookup used to wait.
          children: [
            ...Array.from({ length: 70 }, (_, i) => createElement(Slow, { key: i, ms: 10 })),
            createElement(BotInspector, {
              key: "inspector", bot: botRow(card), scene: null, hiddenSuggestions: [], onHideSuggestion: vi.fn(), onOpenTask: vi.fn(),
              onEdit: vi.fn(), onOpenMemory: vi.fn(), onOpenMachines: vi.fn(), onOpenRoutines: vi.fn(), onOpenChannels: vi.fn(),
              focusWorkNonce: 1, focusWorkRequest: 1, onFocusWorkHandled: handled,
            }),
          ],
        }),
      }),
    }),
  );
  await vi.waitFor(() => expect(handled).toHaveBeenCalledTimes(1), { timeout: 10_000, interval: 20 });
  expect(performance.now() - started).toBeGreaterThan(500);
  expect(scrolled.map((el) => (el as HTMLElement).dataset.inspectorSection)).toEqual(["tasks"]);
  scrollSpy.mockRestore();
  root.unmount();
  host.remove();
});
