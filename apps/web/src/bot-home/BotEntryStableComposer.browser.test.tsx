// Bot entry (owner 2026-12-11): the composer is the one thing that never moves. From the first frame a bot chat shows,
// while its history, status and banners are still on their way, the person can click into the composer and type; the
// editor keeps its exact box (0 px), its focus and every typed character as the conversation hydrates around it.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { BotChat } from "../app/BotChat.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { item as makeItem } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { ProvidersProvider } from "../providers/context.tsx";
import { botRow, connectedClient, makeBotCard, threadSubId } from "./botChatTestHarness.tsx";

vi.setConfig({ testTimeout: 60_000 });
const THREAD = "t-bot-entry";
const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  setWebLocaleForTest(null);
});

const at = (s: number) => new Date(Date.UTC(2026, 11, 11, 3, 0, 0) + s * 1000).toISOString();
async function frames(n = 3) {
  for (let i = 0; i < n; i++) await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
}

function history(): Array<Record<string, unknown>> {
  const lines: Array<Record<string, unknown>> = [];
  let seq = 1;
  for (let i = 0; i < 24; i++) {
    const run = "r-" + i;
    lines.push({ seq: seq++, at: at(seq), type: "input.accepted", inputId: "in-" + i, clientRequestId: "cr-" + i, from: { kind: "user" }, mode: "followup", text: "Question " + i });
    lines.push({ seq: seq++, at: at(seq), type: "run.started", runId: run, inputIds: ["in-" + i], generation: 1, engineRef: null });
    lines.push({ seq: seq++, at: at(seq), type: "item.completed", runId: run, engineLocator: null, item: makeItem(THREAD, run, "m-" + i, at(seq), { type: "assistant_message", messageId: "m-" + i, text: "Answer " + i + ", with enough words to wrap onto a second line in a narrow column.", streaming: false }) });
    lines.push({ seq: seq++, at: at(seq), type: "run.finished", runId: run, outcome: "completed" });
  }
  return lines;
}

type Box = readonly [number, number, number, number];
const box = (el: Element | null | undefined): Box | null => {
  if (!el) return null;
  const r = el.getBoundingClientRect();
  return [r.top, r.bottom, r.left, r.right];
};

it("keeps the composer in place, focused and holding the draft while the bot's history hydrates", async () => {
  await page.viewport(1400, 760);
  act(() => setWebLocaleForTest("en"));
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const bot = botRow(card);
  const column = createElement(
    "div",
    { "data-bot-chat-column": "", style: { display: "flex", flexDirection: "column", width: "1200px", height: "640px", minHeight: 0 } },
    createElement(BotChat, { bot, onOpenTask: vi.fn(), onOpenWork: vi.fn() }),
  );

  // The first commit that shows the composer, recorded the moment React writes it (a MutationObserver callback runs in
  // the microtask right after the commit, before any later background render). Mounted outside act(), which would flush
  // the background render into the same turn.
  let firstEditor: Box | null = null;
  let firstPending = false;
  const host = document.createElement("div");
  document.body.appendChild(host);
  const observer = new MutationObserver(() => {
    if (firstEditor !== null) return;
    const editor = host.querySelector('[data-bot-chat-column] [contenteditable="true"]');
    if (!editor) return;
    firstEditor = box(editor);
    firstPending = host.querySelector("[data-bot-transcript-pending]") !== null;
  });
  observer.observe(host, { childList: true, subtree: true, attributes: true });
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = false;
  const root = createRoot(host);
  root.render(
    createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-11T03:00:00Z"), desktop: false, build: null },
      children: createElement(ProvidersProvider, { port: null, children: column }),
    }),
  );
  const mounted = { host };
  cleanup.push(() => { act(() => root.unmount()); host.remove(); });
  await frames(6);
  observer.disconnect();
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

  // The composer was there, and the transcript still loading, in that very first commit.
  expect(firstEditor, "no composer in the first commit").not.toBeNull();
  expect(firstPending, "the first commit rendered the whole timeline instead of a pending transcript").toBe(true);

  const editor = mounted.host.querySelector<HTMLElement>('[data-bot-chat-column] [contenteditable="true"]')!;
  const surface = () => box(mounted.host.querySelector("[data-bot-chat-column] [data-chat-composer-surface]"));
  const editorBox = () => box(mounted.host.querySelector('[data-bot-chat-column] [contenteditable="true"]'));
  const start = editorBox();
  const startSurface = surface();
  expect(start).toEqual(firstEditor);

  // The person starts typing at once; the history replay is still held by the host.
  await userEvent.click(editor);
  await userEvent.keyboard("draft typed while loading");
  const typed = () => mounted.host.querySelector('[data-bot-chat-column] [contenteditable="true"]')?.textContent ?? "";
  const focused = () => {
    const live = mounted.host.querySelector('[data-bot-chat-column] [contenteditable="true"]');
    return live !== null && live.contains(document.activeElement);
  };
  expect(typed()).toContain("draft typed while loading");
  expect(focused()).toBe(true);

  // Until the first line arrives the column says the conversation is loading, it is not blank.
  expect(mounted.host.querySelector("[data-bot-transcript-pending]"), "the held history shows a blank column").not.toBeNull();
  const subId = threadSubId(transport);
  const lines = history();
  const steps: Array<[string, () => void]> = [
    ["history replay", () => { for (const line of lines) transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, ...line } as never }); }],
    ["caught up", () => transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: lines.length } })],
  ];
  for (const [label, step] of steps) {
    act(step);
    await frames(4);
    expect(editorBox(), "editor moved after " + label).toEqual(start);
    expect(surface(), "composer surface moved after " + label).toEqual(startSurface);
    expect(focused(), "focus left the composer after " + label).toBe(true);
    expect(typed(), "draft lost after " + label).toContain("draft typed while loading");
  }
  // The history really is in now (the test is about hydration, not an empty chat).
  expect(mounted.host.querySelector('[data-bot-timeline="' + THREAD + '"]')).not.toBeNull();
  expect(mounted.host.querySelector("[data-bot-transcript-pending]")).toBeNull();
});


it.each([1200, 742])("draws the loading chat where the loaded one stands, answers as lines and only the person in a bubble (%i px)", async (width) => {
  await page.viewport(1400, 760);
  act(() => setWebLocaleForTest("en"));
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  cleanup.push(() => { act(() => root.unmount()); host.remove(); });
  await act(async () => root.render(
    createElement(HostProvider, {
      value: { client, now: () => new Date("2026-12-11T03:00:00Z"), desktop: false, build: null },
      children: createElement(ProvidersProvider, {
        port: null,
        children: createElement(
          "div",
          { "data-bot-chat-column": "", style: { display: "flex", flexDirection: "column", width: width + "px", height: "640px", minHeight: 0 } },
          createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() }),
        ),
      }),
    }),
  ));
  await vi.waitFor(() => expect(host.querySelector("[data-bot-timeline] [data-bot-transcript-pending]")).not.toBeNull());
  const all = (selector: string) => [...host.querySelectorAll<HTMLElement>("[data-bot-transcript-pending] " + selector)].map((el) => el.getBoundingClientRect());
  const bubbles = all(".bot-skeleton-bubble");
  const bars = all(".bot-skeleton-answer > .goat2-skeleton-bar");
  expect(bubbles).toHaveLength(2);
  expect(bars.length).toBeGreaterThan(2);

  const subId = threadSubId(transport);
  const lines = history();
  act(() => {
    for (const line of lines) transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, ...line } as never });
    transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: lines.length } });
  });
  const last = (selector: string) => [...host.querySelectorAll<HTMLElement>('[data-timeline-row-kind="message"]' + selector)].at(-1);
  await vi.waitFor(() => { expect(last('[data-message-role="user"] .bg-message')).toBeTruthy(); expect(last('[data-message-role="assistant"] .chat-markdown p')).toBeTruthy(); }, { timeout: 5_000 });
  await frames(4);
  expect(host.querySelector("[data-bot-transcript-pending]")).toBeNull();
  const answer = last('[data-message-role="assistant"] .chat-markdown p')!;
  const person = last('[data-message-role="user"] .bg-message')!.getBoundingClientRect();
  for (const bubble of bubbles) expect(Math.abs(bubble.right - person.right), "right edge of the person's bubble").toBeLessThan(1);
  for (const bar of bars) expect(Math.abs(bar.left - answer.getBoundingClientRect().left), "left edge of the answer").toBeLessThan(1);
  expect(Math.abs(bars[1]!.top - bars[0]!.top - parseFloat(getComputedStyle(answer).lineHeight)), "from line to line").toBeLessThan(0.5);
});
