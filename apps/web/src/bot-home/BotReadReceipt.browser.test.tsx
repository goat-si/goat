// What a person sees under the latest read user bubble in the web Bot chat (owner report 2026-12-07): the "Read"
// receipt hugs the bubble's bottom edge with the time the message was sent, the way the mobile Bot chat shows it.
import { act, createElement } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../v1/index.css";
import "../v1/seam/v1-entry.css";
import { BotChat } from "../App.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { botRow, connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-bot-read-receipt";
const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanup.splice(0).reverse()) fn();
  setWebLocaleForTest(null);
});

it("puts Read and the send time directly under the latest read user bubble", async () => {
  await page.viewport(1000, 760);
  act(() => setWebLocaleForTest("en"));
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement("div", { style: { width: "900px", height: "700px", display: "flex" } }, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })));
  cleanup.push(mounted.unmount);
  const subId = threadSubId(transport);
  act(() => {
    transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: "2026-12-05T03:12:00Z", type: "input.accepted", inputId: "in-1", clientRequestId: "cr-1", from: { kind: "user" }, mode: "followup", text: "하이요" } });
    transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 2, at: "2026-12-05T03:12:01Z", type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null } });
    transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 2 } });
  });

  const row = () => mounted.host.querySelector<HTMLElement>('[data-timeline-row-kind="message"][data-message-role="user"][data-message-id="req:cr-1"]');
  await vi.waitFor(() => expect(row()?.querySelector('[data-bot-slot="read-receipt"] .bot-read-receipt')).toBeInstanceOf(HTMLElement), { timeout: 10000 });
  const receipt = row()!.querySelector<HTMLElement>('[data-bot-slot="read-receipt"] .bot-read-receipt')!;
  const bubble = row()!.querySelector<HTMLElement>("[data-user-message-body]")!.closest<HTMLElement>(".rounded-2xl")!;
  const sent = new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(new Date("2026-12-05T03:12:00Z"));

  const bubbleBox = bubble.getBoundingClientRect();
  const receiptBox = receipt.getBoundingClientRect();
  // Directly under the bubble: no hidden hover row between them, and right-aligned with its edge.
  expect(receiptBox.top - bubbleBox.bottom).toBeGreaterThanOrEqual(0);
  expect(receiptBox.top - bubbleBox.bottom).toBeLessThanOrEqual(6);
  expect(Math.abs(receiptBox.right - bubbleBox.right)).toBeLessThanOrEqual(8);
  expect(receipt.textContent).toBe(`Read · ${sent}`);
});

