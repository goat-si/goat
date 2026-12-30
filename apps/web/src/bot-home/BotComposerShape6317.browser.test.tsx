// Issue #6317: the last answer bottom fade appears only while more conversation sits below.
import { act, createElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { BotChat } from "../app/BotChat.tsx";
import { item as makeItem } from "../host/fakeHost.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 60_000 });

const html = document.documentElement;
const wasDark = html.classList.contains("dark");
const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  html.classList.toggle("dark", wasDark);
  setWebLocaleForTest(null);
});

async function frames(n = 3) {
  for (let i = 0; i < n; i++) await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
}

const THREAD = "t-bot-6317";
const at = (s: number) => new Date(Date.UTC(2026, 11, 17, 3, 0, 0) + s * 1000).toISOString();
function conversation(): Array<Record<string, unknown>> {
  const lines: Array<Record<string, unknown>> = [];
  let seq = 1;
  for (let i = 0; i < 18; i++) {
    const run = "r-" + i;
    lines.push({ seq: seq++, at: at(seq), type: "input.accepted", inputId: "in-" + i, clientRequestId: "cr-" + i, from: { kind: "user" }, mode: "followup", text: "Question " + i });
    lines.push({ seq: seq++, at: at(seq), type: "run.started", runId: run, inputIds: ["in-" + i], generation: 1, engineRef: null });
    lines.push({ seq: seq++, at: at(seq), type: "item.completed", runId: run, engineLocator: null, item: makeItem(THREAD, run, "m-" + i, at(seq), { type: "assistant_message", messageId: "m-" + i, text: "Answer " + i + ". " + "The shards ran in parallel and the slowest one took most of the time. ".repeat(6), streaming: false }) });
    lines.push({ seq: seq++, at: at(seq), type: "run.finished", runId: run, outcome: "completed" });
  }
  return lines;
}

async function mountBotChat(width: number) {
  await page.viewport(width + 100, 800);
  act(() => setWebLocaleForTest("en"));
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement("div", { "data-bot-chat-column": "", style: { width: width + "px", height: "720px", display: "flex", flexDirection: "column" } }, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })));
  cleanup.push(mounted.unmount);
  const subId = threadSubId(transport);
  const lines = conversation();
  act(() => {
    for (const line of lines) transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, ...line } as never });
    transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: lines.length } });
  });
  const lane = () => mounted.host.querySelector<HTMLElement>('[data-message-id="m-17"]')?.closest<HTMLElement>(".chat-content-lane") ?? null;
  await vi.waitFor(() => expect(lane()).toBeInstanceOf(HTMLElement), { timeout: 15000 });
  await frames(4);
  return { host: mounted.host };
}

describe("#6317 last answer does not fade at the end", () => {
  it("draws the bottom fade only while there is more conversation below", async () => {
    html.classList.add("dark");
    const { host } = await mountBotChat(1000);
    const viewport = host.querySelector<HTMLElement>("[data-goat2-timeline-root] [data-assistant-citation-viewport]")!;
    const scroller = viewport.querySelector<HTMLElement>(".messages-timeline-scroll")!;
    const fade = () => {
      const after = getComputedStyle(viewport, "::after");
      return after.content !== "none" && after.display !== "none" && after.opacity !== "0" && parseFloat(after.height) > 0;
    };
    await vi.waitFor(() => expect(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop).toBeLessThanOrEqual(2), { timeout: 15000 });
    await frames(4);
    expect(fade(), "the last answer fades out while the chat is scrolled to the very end").toBe(false);

    // A real mouse wheel up into the history: now there is conversation below, and the fade says so.
    await userEvent.wheel(scroller, { delta: { y: -400 }, times: 3 });
    await vi.waitFor(() => expect(fade(), "no fade while more conversation sits below").toBe(true), { timeout: 5000 });

    // And back down to the very end: the last answer is crisp again.
    await userEvent.wheel(scroller, { delta: { y: 4000 }, times: 3 });
    await vi.waitFor(() => expect(scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop).toBeLessThanOrEqual(2), { timeout: 5000 });
    await vi.waitFor(() => expect(fade(), "the fade stays after scrolling back to the end").toBe(false), { timeout: 5000 });
  });
});
