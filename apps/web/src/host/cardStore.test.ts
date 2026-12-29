import { describe, expect, it, vi } from "vitest";
// Owner 2026-11-30 (perf.md #14, P5-N's find): cards apply into a private draft and publish once, so a 10,000-card
// reset is linear, a card that did not change keeps its object, and the resume cursor moves only at cards_caught_up (the
// host can send live cards out of cardSeq order, so a per-card cursor could skip one across a reconnect).
import { HostClient } from "./client.ts";
import { CARD_PUBLISH_HIDDEN_MS, CARD_PUBLISH_MS } from "@goat2/client";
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

describe("cards apply into a draft and publish once (owner 2026-11-30)", () => {
  it("one card_changed among 10,000 keeps every other card's object, wakes card watchers with that id, and leaves the caught-up cursor", async () => {
    const { transport, client, subId } = connected();
    reset(transport, subId, Array.from({ length: N }, (_, i) => card(i, i + 1)));
    const before = client.getSnapshot().state;
    const woken: string[][] = [];
    const stop = client.watchCards((c) => { if (!c.all) woken.push([...c.ids]); }, { intervalMs: 0 });
    await new Promise((r) => setTimeout(r, 0));
    transport.emit({ type: "card_changed", subId, card: card(42, N + 1, "Renamed") });
    // discipline-allow: test-fixed-sleep waits for in-process CARD_PUBLISH_MS (150ms) timer, no child process
    await new Promise((r) => setTimeout(r, CARD_PUBLISH_MS + 15));
    const after = client.getSnapshot().state;
    expect(after.cards).not.toBe(before.cards);
    expect(after.cards["t42"]!.title).toBe("Renamed");
    let same = 0;
    for (const [id, c] of Object.entries(after.cards)) if (c === before.cards[id]) same++;
    expect(same).toBe(N - 1);
    expect(after.cardCursor).toEqual({ epoch: "e2", cardSeq: N });
    expect(woken).toEqual([["t42"]]);
    stop();
  });

  it("frames that are not cards see every card before them; an older cardSeq loses; live cards out of seq order never move the cursor", () => {
    const { transport, client, subId } = connected();
    reset(transport, subId, [card(1, 1), card(2, 2)]);
    transport.emit({ type: "card_changed", subId, card: card(1, 5, "newer") });
    transport.emit({ type: "card_changed", subId, card: card(1, 4, "older") });
    transport.emit({ type: "card_removed", subId, threadId: "t2", cardSeq: 6 });
    // A non-card frame (bot_changed) publishes the draft first, so its state already holds the cards.
    transport.emit({ type: "bot_changed", subId, bot: { botId: "b1" } } as unknown as HostFrame);
    const s = client.getSnapshot().state;
    expect(s.cards["t1"]!.title).toBe("newer");
    expect(s.cards["t2"]).toBeUndefined();
    expect(s.cardCursor).toEqual({ epoch: "e2", cardSeq: 2 });
    // Live B(11) before A(10) (the host's per-thread publish), then a drop: the resume asks from the caught-up cursor.
    transport.emit({ type: "card_changed", subId, card: card(3, 11) });
    transport.close();
    transport.open();
    const resume = transport.sent.findLast((f) => f.type === "subscribe_cards");
    expect(resume).toMatchObject({ after: { epoch: "e2", cardSeq: 2 } });
  });
});


describe("copy on write and the hidden publish (owner 2026-11-30, P5-N hidden-window find)", () => {
  it("a card map someone read never changes afterwards; cards written while nobody looks all reach the next read", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const { transport, client, subId } = connected();
      reset(transport, subId, [card(1, 1), card(2, 2)]);
      const seen = client.getSnapshot().state.cards;
      transport.emit({ type: "card_changed", subId, card: card(1, 3, "one") });
      transport.emit({ type: "bot_changed", subId, bot: { botId: "b1" } } as unknown as HostFrame); // publishes, nobody reads
      transport.emit({ type: "card_changed", subId, card: card(2, 4, "two") });
      transport.emit({ type: "card_removed", subId, threadId: "t1", cardSeq: 5 });
      transport.emit({ type: "bot_changed", subId, bot: { botId: "b2" } } as unknown as HostFrame);
      expect(seen["t1"]!.title).toBe("Thread 1");
      expect(seen["t2"]!.title).toBe("Thread 2");
      const now = client.getSnapshot().state.cards;
      expect(now).not.toBe(seen);
      expect(now["t1"]).toBeUndefined();
      expect(now["t2"]!.title).toBe("two");
      transport.emit({ type: "card_changed", subId, card: card(2, 6, "three") });
      expect(now["t2"]!.title).toBe("two");
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_MS);
      expect(client.getSnapshot().state.cards["t2"]!.title).toBe("three");
    } finally {
      vi.useRealTimers();
    }
  });

  it("a card at the same cardSeq replaces the held one (lane C C5-3 fenced republish) and leaves the cursor", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const { transport, client, subId } = connected();
      reset(transport, subId, [card(1, 1)]);
      const fenced = { ...card(1, 1), fenced: { at: AT, reason: "log_write_failed" } } as ThreadCard;
      transport.emit({ type: "card_changed", subId, card: fenced });
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_MS);
      const s = client.getSnapshot().state;
      // Stored as stopped (presentFenced): the fence and the seq are kept.
      expect(s.cards["t1"]).toMatchObject({ fenced: { reason: "log_write_failed" }, status: "failed", cardSeq: 1 });
      expect(s.cardCursor).toEqual({ epoch: "e2", cardSeq: 1 });
    } finally {
      vi.useRealTimers();
    }
  });

  it("while hidden, a thread's stream frames between card frames do not publish the cards early (review P1 on c35b7fb)", async () => {
    const g = globalThis as { document?: unknown };
    const had = "document" in g;
    const before = g.document;
    g.document = { visibilityState: "hidden" };
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const { transport, client, subId } = connected();
      reset(transport, subId, [card(1, 1)]);
      client.getSnapshot();
      client.watchThread("t1");
      const threadSub = transport.sent.findLast((f) => f.type === "subscribe_thread") as { subId: string };
      let offset = 0;
      const published = () => (client as unknown as { snapshot: { state: { cards: Record<string, ThreadCard> } } }).snapshot.state.cards["t1"]!.title;
      for (let i = 0; i < 5; i++) {
        transport.emit({ type: "card_changed", subId, card: card(1, 2 + i, "hidden " + i) });
        transport.emit({ type: "text_append", subId: threadSub.subId, threadId: "t1", itemId: "x", offset, text: "…" } as HostFrame);
        offset += 1;
        transport.emit({ type: "thread_usage", subId: "nobody", threadId: "t1", usage: {}, updatedAt: AT } as unknown as HostFrame);
        await vi.advanceTimersByTimeAsync(20);
      }
      expect(published()).toBe("Thread 1");
      // The thread's text did fold meanwhile.
      expect((client as unknown as { snapshot: { state: { threads: Record<string, { streaming: Record<string, string> }> } } }).snapshot.state.threads["t1"]!.streaming["x"]).toBe("…".repeat(5));
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_HIDDEN_MS);
      expect(client.getSnapshot().state.cards["t1"]!.title).toBe("hidden 4");
      // Next hidden batch publishes after CARD_PUBLISH_HIDDEN_MS while getSnapshot() stays pure.
      transport.emit({ type: "card_changed", subId, card: card(1, 9, "read now") });
      expect(client.getSnapshot().state.cards["t1"]!.title).toBe("hidden 4");
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_HIDDEN_MS);
      expect(client.getSnapshot().state.cards["t1"]!.title).toBe("read now");
    } finally {
      vi.useRealTimers();
      if (had) g.document = before; else delete g.document;
    }
  });

  it("while the document is hidden, cards publish after 250 ms instead of 16 ms", async () => {
    const g = globalThis as { document?: unknown };
    const had = "document" in g;
    const before = g.document;
    g.document = { visibilityState: "hidden" };
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const { transport, client, subId } = connected();
      reset(transport, subId, [card(1, 1)]);
      client.getSnapshot();
      let heard = 0;
      client.subscribe(() => { heard++; });
      transport.emit({ type: "card_changed", subId, card: card(1, 2, "hidden") });
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_MS + 4);
      expect(heard).toBe(0);
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_HIDDEN_MS);
      expect(heard).toBe(1);
      expect(client.getSnapshot().state.cards["t1"]!.title).toBe("hidden");
    } finally {
      vi.useRealTimers();
      if (had) g.document = before; else delete g.document;
    }
  });
});

describe("card watchers share one wake clock (review P2 on c647dd7)", () => {
  it("a new watcher's first look, or a watcher stopped before it ran, never wakes the others early (review P2 on 3b043c9)", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      const { transport, client, subId } = connected();
      reset(transport, subId, [card(1, 1)]);
      const wakes: number[] = [];
      const stopA = client.watchCards(() => { wakes.push(Date.now()); }, { intervalMs: 250 });
      await vi.advanceTimersByTimeAsync(0);
      await vi.advanceTimersByTimeAsync(300);
      transport.emit({ type: "card_changed", subId, card: card(1, 2, "x") });
      await vi.advanceTimersByTimeAsync(0);
      transport.emit({ type: "card_changed", subId, card: card(1, 3, "y") });
      const before = wakes.length;
      const stopB = client.watchCards(() => {}, { intervalMs: 250 });
      stopB();
      const stopC = client.watchCards(() => {}, { intervalMs: 250 });
      await vi.advanceTimersByTimeAsync(10);
      expect(wakes.length).toBe(before);
      await vi.advanceTimersByTimeAsync(260);
      expect(wakes.length).toBe(before + 1);
      stopA(); stopC();
    } finally {
      vi.useRealTimers();
    }
  });
  it("two watchers on the same interval, registered at different times, wake in the same tick after their first look", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    try {
      const { transport, client, subId } = connected();
      reset(transport, subId, [card(1, 1)]);
      const wakes: Record<string, number[]> = { a: [], b: [] };
      const stopA = client.watchCards(() => { wakes.a!.push(Date.now()); client.getSnapshot(); }, { intervalMs: 250 });
      await vi.advanceTimersByTimeAsync(130);
      const stopB = client.watchCards(() => { wakes.b!.push(Date.now()); client.getSnapshot(); }, { intervalMs: 250 });
      for (let i = 0; i < 100; i++) {
        transport.emit({ type: "card_changed", subId, card: card(1, 2 + i, "t" + i) });
        await vi.advanceTimersByTimeAsync(20);
      }
      stopA(); stopB();
      // After each one's first look, every wake of B is a wake of A.
      const later = wakes.b!.slice(1);
      expect(later.length).toBeGreaterThan(3);
      for (const t of later) expect(wakes.a).toContain(t);
      // Still at most one wake per interval each.
      for (const list of [wakes.a!, wakes.b!.slice(1)]) for (let i = 1; i < list.length; i++) expect(list[i]! - list[i - 1]!).toBeGreaterThanOrEqual(120);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("card revision metadata", () => {
  it("reports direct replacements, but not missed publishes, structural changes or in-place drafts", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const { changedCardKeys } = await import("@goat2/client/card-sync");
      const { transport, client, subId } = connected();
      reset(transport, subId, [card(1, 1), card(2, 2)]);
      const a = client.getSnapshot().state.cards;
      transport.emit({ type: "card_changed", subId, card: card(1, 3, "a") });
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_MS);
      const b = client.getSnapshot().state.cards;
      expect(changedCardKeys(a, b)).toEqual(["t1"]);
      transport.emit({ type: "card_changed", subId, card: card(2, 4, "b") });
      transport.emit({ type: "bot_changed", subId, bot: { botId: "b1" } } as unknown as HostFrame);
      transport.emit({ type: "card_changed", subId, card: card(1, 5, "c") });
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_MS);
      const c = client.getSnapshot().state.cards;
      expect(changedCardKeys(b, c)).toBeNull();
      transport.emit({ type: "card_removed", subId, threadId: "t1", cardSeq: 6 });
      transport.emit({ type: "card_changed", subId, card: card(1, 7, "d") });
      await vi.advanceTimersByTimeAsync(CARD_PUBLISH_MS);
      const d = client.getSnapshot().state.cards;
      expect(changedCardKeys(c, d)).toBeNull();
      expect(Object.keys(d)).toEqual(["t2", "t1"]);
      reset(transport, subId, [card(1, 8)]);
      expect(changedCardKeys(d, client.getSnapshot().state.cards)).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
