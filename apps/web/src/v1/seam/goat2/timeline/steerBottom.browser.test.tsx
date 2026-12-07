// Owner report 2026-12-07 (lane ST), in Chromium with the app's styles and the real list: a steer sent while the answer
// streams shows at the bottom at once, the answer in flight stays above it, and the work after it shows below it as it
// arrives (host/firstSeen.ts, steerOrder.ts). Screenshots of each step go to .vitest/ for the PR.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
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

const THREAD = "t-steer-browser";
const AT = "2026-12-07T11:33:00.000Z";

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
  id: THREAD, kind: "user", title: "Steer placement", projectId: null, botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null, status: "running", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: AT, epoch: "e1", appliedSeq: 1, cardSeq: 1,
}) as ThreadCard;

const turnItem = (id: string, type: string, extra: Record<string, unknown>) => ({
  id, threadId: THREAD, runId: "r-1", providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal: 0, status: "completed", title: null, startedAt: AT, completedAt: AT, updatedAt: AT, type, ...extra,
});

it("a steer mid-answer lands at the bottom and the work after it shows below it", async () => {
  await page.viewport(900, 760);
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  host.style.cssText = "height:700px;width:840px;display:flex;flex-direction:column;background:var(--background, #fff);";
  document.body.append(host);
  const root = createRoot(host);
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
  let seq = 0;
  const lineOf = (event: Record<string, unknown>) => transport.emit({ type: "thread_event", subId: sub, threadId: THREAD, line: { seq: ++seq, at: AT, ...event } as never });
  const append = (itemId: string, offset: number, text: string, streamKind?: string) =>
    transport.emit({ type: "text_append", subId: sub, threadId: THREAD, itemId, offset, text, ...(streamKind ? { streamKind } : {}) } as never);
  const order = () => {
    const text = host.querySelector("[data-goat2-timeline-root]")?.textContent ?? "";
    return ["Fix the chip spacing", "Checked the composer", "The chip spacing comes", "use 6px", "Switching to 6px", "Done: 6px"]
      .filter((m) => text.includes(m)).sort((a, b) => text.indexOf(a) - text.indexOf(b));
  };
  const shot = async (name: string) => {
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    await page.screenshot({ element: host, path: `../../../../../../../.vitest/steer-${name}.png` });
  };

  lineOf({ type: "input.accepted", inputId: "i-0", from: { kind: "user" }, mode: "followup", text: "Fix the chip spacing in the composer", clientRequestId: "c-0" });
  lineOf({ type: "run.started", runId: "r-1", inputIds: ["i-0"], generation: 1, engineRef: null });
  transport.emit({ type: "thread_caught_up", subId: sub, threadId: THREAD, cursor: { epoch: "e1", seq } });
  lineOf({ type: "item.completed", runId: "r-1", item: turnItem("rs-1", "reasoning", { text: "Checked the composer footer styles.", streaming: false }) });
  append("m-1", 0, "The chip spacing comes from the 8px gap in the footer row, so");
  await vi.waitFor(() => expect(order()).toEqual(["Fix the chip spacing", "Checked the composer", "The chip spacing comes"]));

  let crid = "";
  act(() => { crid = client.sendMessage({ threadId: THREAD }, "Actually, use 6px", "steer").clientRequestId; });
  await vi.waitFor(() => expect(order()).toEqual(["Fix the chip spacing", "Checked the composer", "The chip spacing comes", "use 6px"]));
  await shot("1-sent");

  append("rs-2", 0, "Switching to 6px as asked.", "reasoning_text");
  lineOf({ type: "input.accepted", inputId: "i-s", from: { kind: "user" }, mode: "steer", text: "Actually, use 6px", clientRequestId: crid });
  lineOf({ type: "input.steering", inputId: "i-s", runId: "r-1" });
  lineOf({ type: "input.delivered", inputId: "i-s", runId: "r-1", as: "steer", outcome: "accepted" });
  await vi.waitFor(() => expect(order()).toEqual(["Fix the chip spacing", "Checked the composer", "The chip spacing comes", "use 6px", "Switching to 6px"]));
  await shot("2-delivered");

  lineOf({ type: "item.completed", runId: "r-1", item: turnItem("m-1", "assistant_message", { messageId: "m-1", text: "The chip spacing comes from the 8px gap in the footer row, so I will change that.", streaming: false }) });
  lineOf({ type: "item.completed", runId: "r-1", item: turnItem("rs-2", "reasoning", { text: "Switching to 6px as asked.", streaming: false }) });
  append("m-2", 0, "Done: 6px gap in the composer footer.");
  await vi.waitFor(() => expect(order()).toEqual(["Fix the chip spacing", "Checked the composer", "The chip spacing comes", "use 6px", "Switching to 6px", "Done: 6px"]));
  await shot("3-after");

  act(() => root.unmount());
  client.close();
  host.remove();
});
