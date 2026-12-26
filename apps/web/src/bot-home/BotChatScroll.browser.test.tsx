// Owner P0 2026-12-09: after #4568 (bot chat tabs) the Bot chat timeline no longer scrolled on Desktop and Web.
// Workspace wraps <BotChat> in a column flex box (data-bot-chat-column) for the tab strip; the chat column inside it
// clips overflow without being a scroll container, so its min-height stayed auto and it grew to the whole transcript
// instead of shrinking to the window, leaving .messages-timeline-scroll nothing to scroll. These tests mount the real
// BotChat in that wrapper, with and without the tab strip and the split pane, in a bounded window.
import { act, createElement, type ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { BotChat } from "../app/BotChat.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { item as makeItem } from "../host/fakeHost.ts";
import { BotChatTabs } from "./BotChatTabs.tsx";
import { SplitThreadLayout } from "./SplitThreadLayout.tsx";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 60_000 });

const THREAD = "t-bot-scroll";
const WINDOW_HEIGHT = 600;
const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  setWebLocaleForTest(null);
});

const at = (s: number) => new Date(Date.UTC(2026, 11, 9, 3, 0, 0) + s * 1000).toISOString();

/** 30 finished exchanges: far taller than the window. */
function longConversation(): Array<Record<string, unknown>> {
  const lines: Array<Record<string, unknown>> = [];
  let seq = 1;
  for (let i = 0; i < 30; i++) {
    const run = "r-" + i;
    lines.push({ seq: seq++, at: at(seq), type: "input.accepted", inputId: "in-" + i, clientRequestId: "cr-" + i, from: { kind: "user" }, mode: "followup", text: "Question " + i + " about the build" });
    lines.push({ seq: seq++, at: at(seq), type: "run.started", runId: run, inputIds: ["in-" + i], generation: 1, engineRef: null });
    lines.push({ seq: seq++, at: at(seq), type: "item.completed", runId: run, engineLocator: null, item: makeItem(THREAD, run, "m-" + i, at(seq), { type: "assistant_message", messageId: "m-" + i, text: "Answer " + i + ". The shards ran in parallel and the slowest one took most of the time.", streaming: false }) });
    lines.push({ seq: seq++, at: at(seq), type: "run.finished", runId: run, outcome: "completed" });
  }
  return lines;
}

async function frames(n = 3) {
  for (let i = 0; i < n; i++) await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
}

/** Mounts BotChat the way Workspace does: SplitThreadLayout > data-bot-chat-column > [BotChatTabs] + BotChat. */
async function mountWorkspaceBotChat({ tabs, split, splitLayout = true }: { tabs: boolean; split: boolean; splitLayout?: boolean }) {
  await page.viewport(1400, WINDOW_HEIGHT + 100);
  act(() => setWebLocaleForTest("en"));
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const bot = botRow(card);
  const profile = { botId: bot.botId, name: bot.name, sessionThreadId: THREAD, chatTabs: [] } as never;
  const column = createElement(
    "div",
    { "data-bot-chat-column": "", style: { display: "flex", flexDirection: "column", flex: 1, minWidth: 0, minHeight: 0 } },
    tabs ? createElement(BotChatTabs, { bot: profile, activeThreadId: THREAD }) : null,
    createElement(BotChat, { bot, onOpenTask: vi.fn(), onOpenWork: vi.fn() }),
  );
  const panel: ReactNode = split ? createElement("div", { "data-test-split-panel": "", style: { flex: 1 } }, "Task") : null;
  // The main well: a bounded column, as Workspace's shell gives the bot view; a row when the column sits in it directly.
  const well = createElement(
    "div",
    { "data-test-well": "", style: { display: "flex", flexDirection: splitLayout ? "column" : "row", width: "1300px", height: WINDOW_HEIGHT + "px" } },
    splitLayout ? createElement(SplitThreadLayout, { split, onClose: vi.fn(), chat: column, panel }) : column,
  );
  const mounted = mountWithHost(client, well);
  cleanup.push(mounted.unmount);
  const subId = threadSubId(transport);
  const lines = longConversation();
  act(() => {
    for (const line of lines) transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, ...line } as never });
    transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: lines.length } });
  });
  // The transcript is in: its content is taller than the window (the timeline virtualizes, so count height, not rows).
  await vi.waitFor(() => expect(mounted.host.querySelector<HTMLElement>(".messages-timeline-scroll")?.scrollHeight ?? 0).toBeGreaterThan(WINDOW_HEIGHT * 2), { timeout: 15_000 });
  await frames(6);
  return mounted.host;
}

async function expectScrollable(host: HTMLElement) {
  const well = host.querySelector<HTMLElement>("[data-test-well]")!;
  const scroller = host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
  expect(scroller).toBeInstanceOf(HTMLElement);
  // The chat fits the window: the timeline is shorter than its content and the composer sits inside the well.
  expect(scroller.clientHeight).toBeGreaterThan(0);
  expect(scroller.clientHeight).toBeLessThan(WINDOW_HEIGHT);
  expect(scroller.clientHeight).toBeLessThan(scroller.scrollHeight);
  const composer = host.querySelector<HTMLElement>('[data-chat-composer-surface="true"]')!;
  expect(composer.getBoundingClientRect().bottom).toBeLessThanOrEqual(well.getBoundingClientRect().bottom + 1);
  // A real mouse wheel over the timeline moves it: up into the history, then back down.
  const atEnd = scroller.scrollTop;
  await userEvent.wheel(scroller, { delta: { y: -400 }, times: 3 });
  await vi.waitFor(() => expect(scroller.scrollTop).toBeLessThan(atEnd - 200));
  // The page still applies wheel steps after the call returns: read the place once it stands still.
  let seen = Number.NaN;
  await vi.waitFor(() => { const before = seen; seen = scroller.scrollTop; expect(seen).toBe(before); }, { interval: 250, timeout: 10_000 });
  const scrolledUp = scroller.scrollTop;
  await userEvent.wheel(scroller, { delta: { y: 200 } });
  await vi.waitFor(() => expect(scroller.scrollTop).toBeGreaterThan(scrolledUp));
}

it("scrolls the Bot chat timeline under the chat tab strip", async () => {
  const host = await mountWorkspaceBotChat({ tabs: true, split: false });
  expect(host.querySelector("[data-bot-chat-tabs]")).toBeInstanceOf(HTMLElement);
  await expectScrollable(host);
});

it("scrolls the Bot chat timeline without the chat tab strip", async () => {
  const host = await mountWorkspaceBotChat({ tabs: false, split: false });
  expect(host.querySelector("[data-bot-chat-tabs]")).toBeNull();
  await expectScrollable(host);
});

it("scrolls the Bot chat timeline beside an open split pane", async () => {
  const host = await mountWorkspaceBotChat({ tabs: true, split: true });
  expect(host.querySelector("[data-test-split-panel]")).toBeInstanceOf(HTMLElement);
  await expectScrollable(host);
});

it("scrolls the Bot chat timeline when the chat column sits in the well without the split layout", async () => {
  const host = await mountWorkspaceBotChat({ tabs: true, split: false, splitLayout: false });
  expect(host.querySelector("[data-split-layout]")).toBeNull();
  await expectScrollable(host);
});

