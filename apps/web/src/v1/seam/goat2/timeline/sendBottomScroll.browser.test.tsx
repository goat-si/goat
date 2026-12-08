// Owner P0 2026-12-08 (Desktop 0.1.0-nightly.20261208.2): a steer sent from the very bottom of a long running thread
// jumped the timeline to its top ("Load earlier turns" in view, then the Scroll to end pill) the moment its "Sending"
// row drained into the accepted message. Chromium, the app's styles, the real list and composer: the person types,
// presses Enter, the host accepts and delivers the steer at once, and the work after it keeps arriving.
//
// Mechanism: the send pin called LegendList's scrollToEnd, which opens a scroll session that stays open until the
// list's computed end matches the scroll position. Its computed end sat 16px past the DOM's end, so the session never
// closed; when the "Sending" row left the list, LegendList's onScroll clamp read a content size it was still
// recomputing (one estimated row) and scrolled to the top, and follow took that for the person scrolling up.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../../../../host/wire.ts";
import { ProvidersProvider } from "../../../../providers/context.tsx";
import { ThreadColumn } from "../../../../threads/ThreadMode.tsx";

vi.setConfig({ testTimeout: 60_000 });

const THREAD = "t-send-bottom";
const AT = "2026-12-08T12:13:00.000Z";

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { act(() => { for (const cb of this.frameCbs) cb(frame); }); }
  close() {}
}

const card = (): ThreadCard => ({
  id: THREAD, kind: "user", title: "Send from the bottom", projectId: null, botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null, status: "running", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: AT, epoch: "e1", appliedSeq: 1, cardSeq: 1,
}) as ThreadCard;

const item = (id: string, runId: string, type: string, extra: Record<string, unknown>) => ({
  id, threadId: THREAD, runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal: 0, status: "completed", title: null, startedAt: AT, completedAt: AT, updatedAt: AT, type, ...extra,
});
const command = (id: string, runId: string, input: string) =>
  item(id, runId, "command_execution", { input, title: input, exitCode: 0, outputOmitted: true });
const fold = {
  activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, queuedInputs: [], heldInputs: [], openRequests: [],
  runningChildIds: [], lastRunOutcome: null, counters: { inputs: 1, runs: 1, items: 0 },
};
const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

it("a steer sent from the bottom of a long running thread keeps the timeline at its end", async () => {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  host.style.cssText = "height:700px;width:840px;display:flex;flex-direction:column;";
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.remove(); });
  act(() => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date(AT) }}>
        <ProvidersProvider port={null}><ThreadColumn card={card()} onStarted={() => {}} /></ProvidersProvider>
      </HostProvider>,
    );
  });
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (!cardsSub || cardsSub.type !== "subscribe_cards") throw new Error("no cards subscription");
  transport.emit({ type: "card_changed", subId: cardsSub.subId, card: card() });
  transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
  await vi.waitFor(() => expect(transport.sent.some((f) => f.type === "subscribe_thread")).toBe(true));
  const sub = (transport.sent.find((f) => f.type === "subscribe_thread") as Extract<ClientFrame, { type: "subscribe_thread" }>).subId;
  let seq = 400;
  const lineOf = (event: Record<string, unknown>) =>
    transport.emit({ type: "thread_event", subId: sub, threadId: THREAD, line: { seq: ++seq, at: AT, ...event } as never });
  // The replay starts at a checkpoint past the thread's first line, so the list has older turns to load, as the
  // owner's thread did.
  lineOf({ type: "checkpoint", card: card(), fold });

  for (let turn = 1; turn <= 40; turn += 1) {
    const runId = "r-" + turn;
    lineOf({ type: "input.accepted", inputId: "i-" + turn, from: { kind: "user" }, mode: "followup", text: "Question " + turn + " about the layout", clientRequestId: "c-" + turn });
    lineOf({ type: "run.started", runId, inputIds: ["i-" + turn], generation: 1, engineRef: null });
    for (let n = 0; n < 6; n += 1) lineOf({ type: "item.completed", runId, item: command("x-" + turn + "-" + n, runId, "rg thing " + n) });
    lineOf({ type: "item.completed", runId, item: item("m-" + turn, runId, "assistant_message", { messageId: "m-" + turn, text: ("Answer " + turn + ". ").repeat(40), streaming: false }) });
    lineOf({ type: "run.finished", runId, outcome: "completed" });
    lineOf({ type: "checkpoint", card: card(), fold });
  }
  // The running turn: its work, an earlier steer and the work after it.
  lineOf({ type: "input.accepted", inputId: "i-live", from: { kind: "user" }, mode: "followup", text: "Live question", clientRequestId: "c-live" });
  lineOf({ type: "run.started", runId: "r-live", inputIds: ["i-live"], generation: 1, engineRef: null });
  for (let n = 0; n < 18; n += 1) lineOf({ type: "item.completed", runId: "r-live", item: command("lx-" + n, "r-live", "ls " + n) });
  lineOf({ type: "input.accepted", inputId: "i-p0", from: { kind: "user" }, mode: "steer", text: "p0", clientRequestId: "c-p0" });
  lineOf({ type: "input.steering", inputId: "i-p0", runId: "r-live" });
  lineOf({ type: "input.delivered", inputId: "i-p0", runId: "r-live", as: "steer", outcome: "accepted" });
  for (let n = 0; n < 4; n += 1) lineOf({ type: "item.completed", runId: "r-live", item: command("px-" + n, "r-live", "cat " + n) });
  transport.emit({ type: "thread_caught_up", subId: sub, threadId: THREAD, cursor: { epoch: "e1", seq } });

  const scroller = () => host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
  const distanceFromEnd = () => { const s = scroller(); return s.scrollHeight - s.clientHeight - s.scrollTop; };
  await vi.waitFor(() => {
    const s = scroller();
    expect(s).not.toBeNull();
    expect(s.dataset.timelineReady).toBe("true");
    expect(s.scrollHeight).toBeGreaterThan(s.clientHeight * 10);
    expect(distanceFromEnd()).toBeLessThanOrEqual(1);
  }, { timeout: 10_000 });
  for (let n = 0; n < 10; n += 1) await frame();
  expect(client.getSnapshot().state.threads[THREAD]?.hasOlder).toBe(true);
  const bottomTop = scroller().scrollTop;

  // Watch every frame from the send on: the lowest scrollTop and whether the pill ever showed.
  let lowest = bottomTop;
  let pill = false;
  let watching = true;
  cleanups.push(() => { watching = false; });
  void (async () => {
    while (watching) {
      await frame();
      const s = scroller();
      if (!s) continue;
      lowest = Math.min(lowest, s.scrollTop);
      pill ||= host.querySelector("button[data-scroll-to-end]") !== null;
    }
  })();

  const editor = host.querySelector<HTMLElement>('[data-testid="composer-editor"]')!;
  await userEvent.click(editor);
  await userEvent.keyboard("hello steer");
  await userEvent.keyboard("{Enter}");
  const send = transport.sent.find((f) => f.type === "send_input") as Extract<ClientFrame, { type: "send_input" }> | undefined;
  expect(send?.mode).toBe("steer");
  // The host takes the steer at once: its "Sending" row drains into the accepted message.
  lineOf({ type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "hello steer", clientRequestId: send!.clientRequestId });
  transport.emit({ type: "command_result", reqId: send!.reqId, ok: true } as never);
  lineOf({ type: "input.steering", inputId: "i-s", runId: "r-live" });
  lineOf({ type: "input.delivered", inputId: "i-s", runId: "r-live", as: "steer", outcome: "accepted" });
  for (let n = 0; n < 10; n += 1) {
    // The work after the steer arrives a few frames apart, as the host streams it.
    for (let f = 0; f < 4; f += 1) await frame();
    lineOf({ type: "item.completed", runId: "r-live", item: command("ax-" + n, "r-live", "after " + n) });
  }
  for (let n = 0; n < 10; n += 1) await frame();
  watching = false;

  expect(host.textContent).toContain("hello steer");
  // Never pulled away from the end (rows below the fold grow it by a few px at most), never offered Scroll to end.
  expect(bottomTop - lowest).toBeLessThan(200);
  expect(pill).toBe(false);
  expect(distanceFromEnd()).toBeLessThanOrEqual(2);
});


