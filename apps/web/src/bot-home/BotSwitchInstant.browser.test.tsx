// Owner report 2026-12-11: clicking a bot could leave the old screen up for seconds. The click committed the new bot
// and remounted its whole chat (history rows, timeline, inspector) in one synchronous render, so nothing painted until
// all of it was built. The first commit after the click must already show the new bot (sidebar selection, its live
// composer) with the transcript and inspector still pending; the heavy parts arrive in a later, interruptible render.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../v1/index.css";
import "../v1/seam/v1-entry.css";
import { mountBotHome, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";
import { DeferredMount, whenElementMounted } from "./deferredMount.tsx";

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
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });
  await waitFor(() => container.querySelector('[data-bot-timeline="t-scout"]'), "Scout's timeline");
  await waitFor(() => container.querySelector('[data-bot-inspector="scout"]'), "Scout's inspector");
  observer.disconnect();
  const settled = readView(container);
  expect(settled).toMatchObject({ selected: "scout", transcriptPending: false, timelineThread: "t-scout", inspectorPending: false, inspectorBot: "scout" });
  // The composer the person saw on the first commit is the one that stays (same label, never replaced by another bot's).
  expect(settled.composerLabel).toBe(first!.composerLabel);
});


// Plan audit P1: "Open Work" opens the panel and scrolls its Tasks section into view. The inspector now mounts in a
// deferred render that can span several frames for a busy bot, so the scroll waits for it instead of querying once on
// the next frame (Workspace onOpenWork -> whenElementMounted).
it("reaches an inspector section that mounts in a deferred render spanning several frames", async () => {
  function Slow({ ms }: { readonly ms: number }) {
    const until = performance.now() + ms;
    while (performance.now() < until) { /* a busy row of a long task list */ }
    return null;
  }
  const host = document.createElement("div");
  document.body.appendChild(host);
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
  const root = createRoot(host);
  root.render(
    createElement(DeferredMount, { fallback: createElement("span", { "data-bot-panel-pending": "" }) },
      ...Array.from({ length: 12 }, (_, i) => createElement(Slow, { key: i, ms: 6 })),
      createElement("div", { key: "panel", "data-bot-inspector": "scout" }, createElement("section", { "data-inspector-section": "tasks" }))),
  );
  const selector = '[data-bot-inspector="scout"] [data-inspector-section="tasks"]';
  let nextFrame: Element | null | undefined;
  requestAnimationFrame(() => { nextFrame = document.querySelector(selector); });
  const reached = new Promise<Element>((resolve) => whenElementMounted(selector, resolve, 120));
  const section = await reached;
  expect(section.isConnected).toBe(true);
  // A single next-frame lookup (what Open Work did before) found nothing: the panel was still rendering.
  expect(nextFrame).toBeNull();
  root.unmount();
  host.remove();
});

