import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { memoryStorage } from "./outbox.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) { this.sent.push(f); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => { this.states.delete(cb); }; }
  open() { this.state = "open"; for (const cb of this.states) cb("open"); }
  close() { this.state = "closed"; for (const cb of this.states) cb("closed"); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

const card = demoWorld().threads["t-main"]!.card;
const inputs = (t: ScriptedTransport) => t.sent.filter((f) => f.type === "send_input");
function setup() {
  const t = new ScriptedTransport();
  const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
  t.open();
  const sub = t.sent.find((f) => f.type === "subscribe_cards")!;
  if (sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
  t.emit({ type: "card_changed", subId: sub.subId, card });
  t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: card.cardSeq } });
  client.watchThread(card.id);
  return { t, client, sub };
}

describe("follow-ups while cards replay", () => {
  it("sends a known subscribed thread immediately through a reset and 20 second catch-up", () => {
    vi.useFakeTimers();
    try {
      const { t, client, sub } = setup();
      t.emit({ type: "cards_reset", subId: sub.subId, reason: "too_far_behind", epoch: "e2" });
      client.sendMessage({ threadId: card.id }, "follow-up", "followup");
      expect(inputs(t)).toHaveLength(1);
      vi.advanceTimersByTime(20_000);
      t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e2", cardSeq: 0 } });
      expect(inputs(t)).toHaveLength(1);
    } finally { vi.useRealTimers(); }
  });

  it("flushes after reconnect resubscribes, without waiting for cards", () => {
    const { t, client } = setup();
    t.close();
    client.sendMessage({ threadId: card.id }, "queued", "followup");
    expect(inputs(t)).toHaveLength(0);
    t.open();
    expect(inputs(t)).toHaveLength(1);
    const inputIndex = t.sent.findIndex((f) => f.type === "send_input");
    expect(t.sent.slice(0, inputIndex).filter((f) => f.type === "subscribe_thread")).toHaveLength(2);
  });

  it("keeps unresolved, fenced, and replaying remote targets queued", () => {
    const { t, client, sub } = setup();
    const machine = { nodeId: "peer", name: "Peer" };
    t.emit({ type: "card_changed", subId: sub.subId, card: { ...card, id: "remote", machine } });
    t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "r2", machine });
    t.emit({ type: "card_changed", subId: sub.subId, card: { ...card, id: "remote", machine } });
    client.sendMessage({ threadId: "remote", machine }, "remote", "followup");
    expect(inputs(t)).toHaveLength(0);
    t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: card.cardSeq } });
    expect(inputs(t)).toHaveLength(1);
    t.emit({ type: "card_changed", subId: sub.subId, card: { ...card, fenced: { at: "2026-01-01T00:00:00Z", reason: "disk_full" } } });
    client.sendMessage({ threadId: card.id }, "fenced", "followup");
    t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "e2" });
    client.sendMessage({ threadId: "new-thread" }, "new", "followup");
    expect(inputs(t)).toHaveLength(1);
  });

  it("honors a newly replayed fence and a removal before catch-up", () => {
    const { t, client, sub } = setup();
    t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "e2" });
    t.emit({ type: "card_changed", subId: sub.subId, card: { ...card, fenced: { at: "2026-01-01T00:00:00Z", reason: "disk_full" } } });
    client.sendMessage({ threadId: card.id }, "fenced", "followup");
    t.emit({ type: "card_removed", subId: sub.subId, threadId: card.id, cardSeq: card.cardSeq + 1 });
    client.sendMessage({ threadId: card.id }, "removed", "followup");
    expect(inputs(t)).toHaveLength(0);
  });

  it("holds a newly watched thread until the card replay finishes", () => {
    const { t, client, sub } = setup();
    t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "e2" });
    t.emit({ type: "card_changed", subId: sub.subId, card: { ...card, id: "new-thread" } });
    client.watchThread("new-thread");
    client.sendMessage({ threadId: "new-thread" }, "new", "followup");
    expect(inputs(t)).toHaveLength(0);
    t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e2", cardSeq: card.cardSeq } });
    expect(inputs(t)).toHaveLength(1);
  });
});
