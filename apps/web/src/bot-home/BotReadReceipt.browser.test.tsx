// What a person sees under the latest read user bubble in the web Bot chat (owner reports 2026-12-07): the "Read"
// receipt with the time the message was sent, on the bubble's one meta line beside the copy button, the way the
// mobile Bot chat shows one caption line.
import { act, createElement } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { BotChat } from "../app/BotChat.tsx";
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
  const bubble = row()!.querySelector<HTMLElement>("[data-user-message-body]")!.closest<HTMLElement>("[data-user-message-bubble]")!;
  const sent = new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(new Date("2026-12-05T03:12:00Z"));

  const bubbleBox = bubble.getBoundingClientRect();
  const receiptBox = receipt.getBoundingClientRect();
  // On the line directly under the bubble (one meta line, centred on its buttons), which ends at the bubble's edge.
  const line = receipt.closest<HTMLElement>("[data-user-message-meta]")!;
  expect(receiptBox.top - bubbleBox.bottom).toBeGreaterThanOrEqual(0);
  expect(receiptBox.top - bubbleBox.bottom).toBeLessThanOrEqual(12);
  expect(Math.abs(line.getBoundingClientRect().right - bubbleBox.right)).toBeLessThanOrEqual(8);
  expect(receipt.textContent).toBe(`Read · ${sent}`);
});

// Owner report 2026-12-07: under the latest read bubble "Read · 8:52 PM" and a second "8:52 PM" + copy line stacked.
// The receipt and the send time are the same moment, so the bubble shows one meta line: "Read · time" with the copy
// button beside it (as the mobile Bot chat's single caption line); an older message keeps just its time and copy.
it("shows one meta line under the latest read bubble: Read and its time beside the copy button", async () => {
  await page.viewport(1000, 760);
  act(() => setWebLocaleForTest("en"));
  const card = makeBotCard(THREAD);
  const { transport, client } = connectedClient(card);
  const mounted = mountWithHost(client, createElement("div", { style: { width: "900px", height: "700px", display: "flex" } }, createElement(BotChat, { bot: botRow(card), onOpenTask: vi.fn(), onOpenWork: vi.fn() })));
  cleanup.push(mounted.unmount);
  const subId = threadSubId(transport);
  act(() => {
    transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 1, at: "2026-12-05T03:10:00Z", type: "input.accepted", inputId: "in-1", clientRequestId: "cr-1", from: { kind: "user" }, mode: "followup", text: "first" } });
    transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 2, at: "2026-12-05T03:10:01Z", type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null } });
    transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 3, at: "2026-12-05T03:12:00Z", type: "input.accepted", inputId: "in-2", clientRequestId: "cr-2", from: { kind: "user" }, mode: "followup", text: "second" } });
    transport.emit({ type: "thread_event", subId, threadId: THREAD, line: { v: 1, seq: 4, at: "2026-12-05T03:12:01Z", type: "run.started", runId: "r-2", inputIds: ["in-2"], generation: 1, engineRef: null } });
    transport.emit({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "e1", seq: 4 } });
  });

  const row = (id: string) => mounted.host.querySelector<HTMLElement>(`[data-timeline-row-kind="message"][data-message-role="user"][data-message-id="${id}"]`);
  await vi.waitFor(() => expect(row("req:cr-2")?.querySelector('[data-bot-slot="read-receipt"] .bot-read-receipt')).toBeInstanceOf(HTMLElement), { timeout: 10000 });
  const latest = row("req:cr-2")!;
  const receipt = latest.querySelector<HTMLElement>(".bot-read-receipt")!;
  const copyButton = latest.querySelector<HTMLElement>('button[aria-label="Copy message"]')!;
  const sent = new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(new Date("2026-12-05T03:12:00Z"));
  expect(receipt.textContent).toBe(`Read · ${sent}`);
  expect(latest.querySelectorAll('[data-bot-slot="read-receipt"]')).toHaveLength(1);
  // One line: the receipt and the copy button share a vertical centre. Owner 2026-12-07 ("위치 미쳤냐고"): the receipt
  // ends at the bubble's right edge, so the hover buttons sit before it instead of pushing it in from the edge.
  const middle = (el: HTMLElement) => { const box = el.getBoundingClientRect(); return (box.top + box.bottom) / 2; };
  expect(Math.abs(middle(receipt) - middle(copyButton))).toBeLessThanOrEqual(3);
  expect(copyButton.getBoundingClientRect().right).toBeLessThanOrEqual(receipt.getBoundingClientRect().left);
  const bubbleRight = latest.querySelector<HTMLElement>("[data-user-message-body]")!.closest<HTMLElement>("[data-user-message-bubble]")!.getBoundingClientRect().right;
  expect(bubbleRight - receipt.getBoundingClientRect().right).toBeGreaterThanOrEqual(0);
  expect(bubbleRight - receipt.getBoundingClientRect().right).toBeLessThanOrEqual(8);
  // v1's own time for this message is not drawn a second time.
  for (const time of latest.querySelectorAll<HTMLElement>("p.tabular-nums")) expect(time.getClientRects()).toHaveLength(0);
  // The receipt is visible without hovering (v1 reveals its meta row only on hover or focus, with a 200ms fade).
  await vi.waitFor(() => {
    for (let el: HTMLElement | null = receipt; el && el !== latest; el = el.parentElement) expect(getComputedStyle(el).opacity).toBe("1");
  });

  // The older message keeps v1's line: its time and the copy button, no receipt.
  const older = row("req:cr-1")!;
  expect(older.querySelector('[data-bot-slot="read-receipt"]')).toBeNull();
  const olderTime = older.querySelector<HTMLElement>("p.tabular-nums")!;
  expect(olderTime.getClientRects().length).toBeGreaterThan(0);
  expect(Math.abs(middle(olderTime) - middle(older.querySelector<HTMLElement>('button[aria-label="Copy message"]')!))).toBeLessThanOrEqual(3);
});

