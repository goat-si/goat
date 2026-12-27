// Remote machines' cards (R-D; contracts subscribe.rs CardsReset / CardCursor.remotes): the client subscribes with
// includeRemote, sends the cursor back as received, and a machine-scoped cards_reset resets that machine only.
import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import type { CacheStorage } from "@goat2/client";
import { memoryStorage } from "./outbox.ts";
import { cardsSettled } from "./store.ts";
import { threadKey } from "./threadIdentity.ts";
import { watchNeedsYouCount } from "../notifications/needsYouBadge.ts";
import { demoWorld } from "./demoWorld.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "./wire.ts";
import type { AccessRefusal, ConnectionState, Transport } from "./transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private refusalCbs = new Set<(reason: AccessRefusal) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  onRefusal(cb: (reason: AccessRefusal) => void) { this.refusalCbs.add(cb); return () => { this.refusalCbs.delete(cb); }; }
  refuse(reason: AccessRefusal) { for (const cb of this.refusalCbs) cb(reason); this.close(); }
  open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
}

const base = demoWorld().threads["t-main"]!.card;
const card = (id: string, seq: number, nodeId?: string): ThreadCard =>
  ({ ...base, id, title: id, cardSeq: seq, ...(nodeId ? { machine: { nodeId, name: "Machine " + nodeId } } : {}) }) as ThreadCard;
const remoteKey = (id: string, nodeId: string) => threadKey(id, { nodeId });
const lastSubscribe = (t: ScriptedTransport) => t.sent.filter((f) => f.type === "subscribe_cards").at(-1) as Extract<ClientFrame, { type: "subscribe_cards" }>;
const bot = demoWorld().bots ? Object.values(demoWorld().bots)[0] : undefined;

/** A client caught up on one local card, one card each from machines m2 and m3, and a bot. */
function caughtUp() {
  const t = new ScriptedTransport();
  const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
  t.open();
  const sub = lastSubscribe(t);
  t.emit({ type: "card_changed", subId: sub.subId, card: card("local", 1) });
  t.emit({ type: "card_changed", subId: sub.subId, card: card("on-m2", 7, "m2") });
  t.emit({ type: "card_changed", subId: sub.subId, card: card("on-m3", 3, "m3") });
  if (bot) t.emit({ type: "bot_changed", subId: sub.subId, bot } as HostFrame);
  t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m2", epoch: "r2", cardSeq: 7 }, { nodeId: "m3", epoch: "r3", cardSeq: 3 }] } });
  return { t, client, sub };
}

describe("remote cards (R-D)", () => {
  it("subscribes with includeRemote and resumes with the cursor exactly as received, remotes included", () => {
    const { t } = caughtUp();
    expect(lastSubscribe(t)).toMatchObject({ after: null, includeRemote: true });
    t.close();
    t.open();
    expect(lastSubscribe(t).after).toEqual({ epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m2", epoch: "r2", cardSeq: 7 }, { nodeId: "m3", epoch: "r3", cardSeq: 3 }] });
    expect(lastSubscribe(t).includeRemote).toBe(true);
  });

  it("a machine-scoped cards_reset drops only that machine's cards and cursor entry; local cards, bots and caught-up stay", () => {
    vi.useFakeTimers();
    try {
      const { t, client, sub } = caughtUp();
      const before = client.getSnapshot().state;
      t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "r2b", machine: { nodeId: "m2", name: "Machine m2" } });
      const s = client.getSnapshot().state;
      expect(Object.keys(s.cards).sort()).toEqual(["local", remoteKey("on-m3", "m3")].sort());
      expect(s.bots).toEqual(before.bots);
      expect(s.cardsCaughtUp).toBe(true);
      expect(s.cardCursor).toEqual({ epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m3", epoch: "r3", cardSeq: 3 }] });
      // The notification coordinator re-checks cards without alerting after a reset it counts.
      expect(s.cardsResets).toBe((before.cardsResets ?? 0) + 1);
      // That machine's fresh cards come back (a new projection numbers them from 1 again).
      t.emit({ type: "card_changed", subId: sub.subId, card: card("on-m2", 1, "m2") });
      vi.advanceTimersByTime(150);
      expect(client.getSnapshot().state.cards[remoteKey("on-m2", "m2")]?.cardSeq).toBe(1);
      // A reconnect before its next caught_up resumes without the reset machine's entry.
      t.close();
      t.open();
      expect(lastSubscribe(t).after).toEqual({ epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m3", epoch: "r3", cardSeq: 3 }] });
    } finally {
      vi.useRealTimers();
    }
  });

  // P1-01.5: a refusal empties the cards; a remote thread watched through it subscribes again on its machine once the
  // accepting host's card feed brings its card back (review P1 on 6899cd256).
  it("a watched remote thread subscribes again on its machine after a refusal and re-acceptance", () => {
    const { t, client } = caughtUp();
    const key = remoteKey("on-m2", "m2");
    const stop = client.watchThread(key);
    t.refuse("authentication");
    t.sent = [];
    t.open();
    const sub = lastSubscribe(t);
    expect(sub.after).toBeNull();
    t.emit({ type: "card_changed", subId: sub.subId, card: card("on-m2", 7, "m2") });
    t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m2", epoch: "r2", cardSeq: 7 }] } });
    const threadSubs = t.sent.filter((f) => f.type === "subscribe_thread");
    expect(threadSubs.at(-1)).toMatchObject({ threadId: "on-m2", machine: { nodeId: "m2" } });
    expect(client.getSnapshot().state.threads[key]?.subscriptionError ?? null).toBeNull();
    stop();
  });

  it("a full cards_reset still clears every card, the bots and the cursor", () => {
    const { t, client, sub } = caughtUp();
    t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "e2" });
    const s = client.getSnapshot().state;
    expect(s.cards).toEqual({});
    expect(s.bots).toEqual({});
    expect(s.cardsCaughtUp).toBe(false);
    expect(s.cardCursor).toBeNull();
  });

  // The contract never sends a machine reset before the first cards_caught_up of a cursorless subscription; the client
  // still handles one without forgetting the local cards the host already sent (defensive).
  it("a cold start from the cache: a machine's reset forgets only that machine's cards; local ones the host sent stay", () => {
    const cache: CacheStorage = { load: () => ({ cards: { local: card("local", 1), "on-m2": card("on-m2", 7, "m2"), "old-m2": card("old-m2", 6, "m2") }, bots: {} }), save: () => {} };
    const t = new ScriptedTransport();
    const client = new HostClient(t, { outbox: memoryStorage(), cache, demo: null });
    t.open();
    const sub = lastSubscribe(t);
    expect(sub.after).toBeNull();
    t.emit({ type: "card_changed", subId: sub.subId, card: card("local", 2) });
    t.emit({ type: "card_changed", subId: sub.subId, card: card("on-m2", 8, "m2") });
    // m2's projection starts over mid-sync: what it sent so far is stale; its fresh cards follow.
    t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "r2b", machine: { nodeId: "m2", name: "Machine m2" } });
    expect(client.getSnapshot().fromCache).toBe(true);
    t.emit({ type: "card_changed", subId: sub.subId, card: card("new-m2", 1, "m2") });
    t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 2, remotes: [{ nodeId: "m2", epoch: "r2b", cardSeq: 1 }] } });
    const s = client.getSnapshot();
    expect(Object.keys(s.state.cards).sort()).toEqual(["local", remoteKey("new-m2", "m2")].sort());
    expect(s.state.cards.local?.cardSeq).toBe(2);
    expect(s.fromCache).toBe(false);
  });

  it("a machine reset marks that machine as replaying until the next cards_caught_up (cards are not settled meanwhile)", () => {
    const { t, client, sub } = caughtUp();
    expect(cardsSettled(client.getSnapshot().state)).toBe(true);
    t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "r2b", machine: { nodeId: "m2", name: "Machine m2" } });
    expect(client.getSnapshot().state.cardsCaughtUp).toBe(true);
    expect(cardsSettled(client.getSnapshot().state)).toBe(false);
    t.emit({ type: "card_changed", subId: sub.subId, card: card("on-m2", 1, "m2") });
    t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m2", epoch: "r2b", cardSeq: 1 }, { nodeId: "m3", epoch: "r3", cardSeq: 3 }] } });
    expect(cardsSettled(client.getSnapshot().state)).toBe(true);
  });

  it("a resumed subscription: the machine's reset, its fresh cards, then catch-up; a reconnect before the catch-up sends no entry for it", () => {
    vi.useFakeTimers();
    try {
      const { t, client } = caughtUp();
      t.close();
      t.open();
      const resumed = lastSubscribe(t);
      expect(resumed.after?.remotes?.map((r) => r.nodeId)).toEqual(["m2", "m3"]);
      // m2's entry cannot be served: its reset comes first (local catch-up may interleave).
      t.emit({ type: "card_changed", subId: resumed.subId, card: card("local", 2) });
      t.emit({ type: "cards_reset", subId: resumed.subId, reason: "epoch_changed", epoch: "r2b", machine: { nodeId: "m2", name: "Machine m2" } });
      t.emit({ type: "card_changed", subId: resumed.subId, card: card("fresh-m2", 1, "m2") });
      t.emit({ type: "card_changed", subId: resumed.subId, card: card("partial-m2", 2, "m2") });
      vi.advanceTimersByTime(150);
      expect(Object.keys(client.getSnapshot().state.cards).sort()).toEqual([remoteKey("fresh-m2", "m2"), "local", remoteKey("on-m3", "m3"), remoteKey("partial-m2", "m2")].sort());
      expect(cardsSettled(client.getSnapshot().state)).toBe(false);
      // The connection drops before the catch-up, and partial-m2 is deleted on m2 meanwhile. The next subscribe sends the
      // cursor without m2; the host then sends m2's reset first, all its current cards, then the catch-up (lane C).
      t.close();
      t.open();
      const again = lastSubscribe(t);
      // The local cursor moves only at a caught_up, so it is still the last one received.
      expect(again.after).toEqual({ epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m3", epoch: "r3", cardSeq: 3 }] });
      t.emit({ type: "cards_reset", subId: again.subId, reason: "epoch_changed", epoch: "r2c", machine: { nodeId: "m2", name: "Machine m2" } });
      t.emit({ type: "card_changed", subId: again.subId, card: card("fresh-m2", 1, "m2") });
      t.emit({ type: "cards_caught_up", subId: again.subId, cursor: { epoch: "e1", cardSeq: 2, remotes: [{ nodeId: "m2", epoch: "r2c", cardSeq: 1 }, { nodeId: "m3", epoch: "r3", cardSeq: 3 }] } });
      const s = client.getSnapshot().state;
      expect(cardsSettled(s)).toBe(true);
      // The card deleted during the disconnect does not linger; local and m3 cards are untouched.
      expect(Object.keys(s.cards).sort()).toEqual([remoteKey("fresh-m2", "m2"), "local", remoteKey("on-m3", "m3")].sort());
      expect(s.cardCursor?.remotes?.map((r) => r.nodeId)).toEqual(["m2", "m3"]);
    } finally {
      vi.useRealTimers();
    }
  });

  // Owner bug report 2026-12-05 (docs/lanes/goat2_fleet_scale_100.md F1): a machine the client never had cards from
  // starts work after the subscription caught up; its host link comes up and the host sends that machine's reset, its
  // running card, then a catch-up naming it (the order goat2-host's pen_links integration test records). The card is in
  // the store at once and the machine settles, with no resubscribe or reload.
  it("a machine that starts work after the catch-up shows its running card at once and settles without a resubscribe", () => {
    vi.useFakeTimers();
    try {
      const { t, client, sub } = caughtUp();
      const subscribes = t.sent.filter((f) => f.type === "subscribe_cards").length;
      t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "r4", machine: { nodeId: "m4", name: "Machine m4" } });
      t.emit({ type: "card_changed", subId: sub.subId, card: { ...card("busy-m4", 1, "m4"), status: "running" } as ThreadCard });
      vi.advanceTimersByTime(150);
      const live = client.getSnapshot().state.cards[remoteKey("busy-m4", "m4")];
      expect(live?.status).toBe("running");
      t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m2", epoch: "r2", cardSeq: 7 }, { nodeId: "m3", epoch: "r3", cardSeq: 3 }, { nodeId: "m4", epoch: "r4", cardSeq: 1 }] } });
      const s = client.getSnapshot().state;
      expect(cardsSettled(s)).toBe(true);
      expect(Object.keys(s.cards)).toContain(remoteKey("on-m2", "m2"));
      expect(t.sent.filter((f) => f.type === "subscribe_cards").length).toBe(subscribes);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("notification readers while a machine replays (R-D review round 2)", () => {
  it("card watchers wake when a catch-up ends a machine's replay, also without any card change", async () => {
    const { t, client, sub } = caughtUp();
    t.emit({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "r2b", machine: { nodeId: "m2", name: "Machine m2" } });
    const seen: boolean[] = [];
    const stop = client.watchCards(() => { seen.push(cardsSettled(client.getSnapshot().state)); }, { intervalMs: 0 });
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
    expect(seen.at(-1)).toBe(false);
    // The machine left the mesh: no cards after its reset, then the catch-up (lane C: always one).
    t.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1, remotes: [{ nodeId: "m3", epoch: "r3", cardSeq: 3 }] } });
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
    stop();
    expect(seen.at(-1)).toBe(true);
    expect(Object.keys(client.getSnapshot().state.cards).sort()).toEqual(["local", remoteKey("on-m3", "m3")].sort());
  });

  it("the needs-you badge does not publish during a machine's replay and publishes the whole count once settled", () => {
    const needs = (c: ThreadCard): ThreadCard => ({ ...c, status: "needs_you", needsYou: { kind: "approval", summary: "run?" }, openAsks: 1 } as ThreadCard);
    let state = { cards: { local: needs(card("local", 1)), "on-m2": needs(card("on-m2", 7, "m2")) } as Record<string, ThreadCard>, cardsCaughtUp: true, machinesReplaying: [] as string[] };
    let listener: ((c: { all: boolean; ids: Set<string> }) => void) | null = null;
    const published: number[] = [];
    const stop = watchNeedsYouCount({ getSnapshot: () => ({ connection: "open", state }), watchCards: (l) => { listener = l; return () => {}; } }, (n) => published.push(n));
    listener!({ all: true, ids: new Set() });
    const first = published.at(-1);
    expect(first).toBeGreaterThan(0);
    // m2 resets: its card is gone until its fresh one arrives.
    state = { cards: { local: state.cards.local! }, cardsCaughtUp: true, machinesReplaying: ["m2"] };
    listener!({ all: false, ids: new Set(["on-m2"]) });
    expect(published.at(-1)).toBe(first);
    state = { cards: { ...state.cards, "on-m2": needs(card("on-m2", 1, "m2")) }, cardsCaughtUp: true, machinesReplaying: [] };
    listener!({ all: false, ids: new Set(["on-m2"]) });
    expect(published.at(-1)).toBe(first);
    stop();
  });
});

it("subtracts remote asks from the badge when only their machine-qualified card changes", () => {
  const remote = remoteKey("same", "m2");
  const cards: Record<string, ThreadCard> = {
    same: { ...card("same", 1), openAsks: 1 },
    [remote]: { ...card("same", 7, "m2"), openAsks: 2, openResends: 1 },
  };
  const published: number[] = [];
  let change!: (c: { all: boolean; ids: Set<string> }) => void;
  watchNeedsYouCount({
    getSnapshot: () => ({ connection: "open", state: { cards, cardsCaughtUp: true } }),
    watchCards: (listener) => { change = listener; return () => {}; },
  }, (count) => published.push(count));
  change({ all: true, ids: new Set() });
  delete cards[remote];
  change({ all: false, ids: new Set([remote]) });
  expect(published).toEqual([4, 1]);
});
