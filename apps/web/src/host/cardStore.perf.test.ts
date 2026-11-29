import { describe, expect, it } from "vitest";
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
