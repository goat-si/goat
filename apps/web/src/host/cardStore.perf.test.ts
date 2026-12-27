import { describe, expect, it, vi } from "vitest";
// Owner 2026-11-30 (perf.md #14, P5-N's find): a 10,000-card reset applies in 50 ms or less (cards go into a private
// draft and publish once). Timing gate: the perf project runs it alone.
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { blankCard } from "./fakeHost.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
}

const N = 10_000;
const AT = "2026-11-30T00:00:00.000Z";
const card = (i: number, seq: number, title = "Thread " + i): ThreadCard =>
  ({ ...blankCard("t" + i, "user", title, AT, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/w" }), cardSeq: seq });

function connected() {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.open();
  const sub = transport.sent.findLast((f) => f.type === "subscribe_cards");
  if (!sub || sub.type !== "subscribe_cards") throw new Error("no subscribe_cards");
  return { transport, client, subId: sub.subId };
}
function reset(transport: ScriptedTransport, subId: string, cards: ThreadCard[]) {
  transport.emit({ type: "cards_reset", subId, reason: "epoch_changed", epoch: "e2" } as HostFrame);
  for (const c of cards) transport.emit({ type: "card_changed", subId, card: c });
  transport.emit({ type: "cards_caught_up", subId, cursor: { epoch: "e2", cardSeq: cards.length } });
}

describe("card reset timing (owner 2026-11-30)", () => {
  it("a 10,000-card reset applies in 50 ms or less", () => {
    const cards = Array.from({ length: N }, (_, i) => card(i, i + 1));
    let best = Infinity;
    for (let round = 0; round < 3; round++) {
      const { transport, client, subId } = connected();
      const t0 = performance.now();
      reset(transport, subId, cards);
      const snap = client.getSnapshot();
      best = Math.min(best, performance.now() - t0);
      expect(Object.keys(snap.state.cards)).toHaveLength(N);
      expect(snap.state.cardsCaughtUp).toBe(true);
    }
    expect(best).toBeLessThanOrEqual(50);
  });

});


// Owner 2026-11-30 (P5-N on 9a9c073: 1,710 ms per 20 s): a hidden window streaming next to 10,000 cards, 50 card changes
// a second, with a reader looking every 250 ms as the card watchers do, spends at most 500 ms per 20 s in the store fold.
describe("hidden streaming fold (owner 2026-11-30)", () => {
  it("50 card changes and 200 stream frames a second for 20 s next to 10,000 cards: the store fold stays within 500 ms", async () => {
    const g = globalThis as { document?: unknown };
    const had = "document" in g;
    const before = g.document;
    g.document = { visibilityState: "hidden" };
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      const { transport, client, subId } = connected();
      reset(transport, subId, Array.from({ length: N }, (_, i) => card(i, i + 1)));
      const stop = client.watchCards(() => { void client.getSnapshot().state.cards["t40"]; });
      // A second reader on the same interval (the dock badge beside the notifications), registered later.
      await vi.advanceTimersByTimeAsync(100);
      const stopBadge = client.watchCards(() => { void client.getSnapshot().state.cards["t40"]; });
      // The streaming thread is subscribed, so its text really folds into its view (review P2 on c647dd7).
      const stopThread = client.watchThread("t40");
      const threadSub = transport.sent.findLast((f) => f.type === "subscribe_thread");
      if (!threadSub || threadSub.type !== "subscribe_thread") throw new Error("no subscribe_thread");
      let offset = 0;
      let fold = 0;
      for (let i = 0; i < 20 * 50; i++) {
        const t0 = performance.now();
        transport.emit({ type: "card_changed", subId, card: card(40, N + 1 + i, "t" + i) });
        // A thread streams beside the cards (review P1 on c35b7fb): its frames must not publish the cards early.
        for (let k = 0; k < 4; k++) { transport.emit({ type: "text_append", subId: threadSub.subId, threadId: "t40", itemId: "x", offset, text: "…" } as HostFrame); offset += 1; }
        fold += performance.now() - t0;
        await vi.advanceTimersByTimeAsync(20);
      }
      stop();
      stopBadge();
      stopThread();
      // Let the final hidden CARD_PUBLISH_HIDDEN_MS batch publish before reading the final title.
      await vi.advanceTimersByTimeAsync(250);
      expect(client.getSnapshot().state.threads["t40"]?.streaming["x"]?.length).toBe(20 * 50 * 4);
      console.info("hidden streaming, 10,000 cards, 20 s at 50 card changes/s: client store fold " + fold.toFixed(0) + " ms");
      expect(client.getSnapshot().state.cards["t40"]!.title).toBe("t999");
      expect(fold).toBeLessThanOrEqual(500);
    } finally {
      vi.useRealTimers();
      if (had) g.document = before; else delete g.document;
    }
  }, 120_000);
});

