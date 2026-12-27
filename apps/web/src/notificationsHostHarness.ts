// P5-N test helper: the notification coordinator on a real HostClient, fed by a model of goat2-host's cards feed
// (crates/goat2-host/src/ws/mod.rs cards(), crates/goat2-thread-store/src/store.rs cards_after): the host reads the
// client's subscribe_cards.after; no cursor answers every card; a cursor of another index epoch (epoch_changed), past
// the newest card (invalid_cursor) or from before a deletion (thread_missing: no tombstones in Part 1) answers
// cards_reset plus every card; otherwise only cards with a newer cardSeq. Then every bot, then
// cards_caught_up with {epoch, cardSeq} = the newest cardSeq covered. Used by the reconnect test (unit suite) and the
// 10,000-card perf gate (perf project, PRD perf.md #14).
import { blankCard } from "./host/fakeHost.ts";
import { HostClient } from "./host/client.ts";
import type { CardChanges } from "@goat2/client";
import { watchNeedsYouCount } from "./notifications/needsYouBadge.ts";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type { BotProfile, CardCursor, ClientFrame, HostFrame, ThreadCard } from "./host/wire.ts";
import { startThreadNotifications } from "./notifications/coordinator.ts";
import { v1Notifications } from "./notifications.ts";

const T0 = "2026-11-29T00:00:00.000Z";
export const at = (m: number) => new Date(Date.parse(T0) + m * 60_000).toISOString();

class ScriptTransport implements Transport {
  state: ConnectionState = "closed";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frames.add(cb); return () => this.frames.delete(cb); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => this.states.delete(cb); }
  close() {}
  setState(s: ConnectionState) { this.state = s; for (const cb of this.states) cb(s); }
  emit(f: HostFrame) { for (const cb of this.frames) cb(f); }
}

/** The host's card index: an epoch, cards with their cardSeq, the bots. */
class FakeIndex {
  epoch = "idx-1";
  private seq = 0;
  private generation = 1;
  private lastDeletionSeq = 0;
  readonly cards = new Map<string, ThreadCard>();
  bots: BotProfile[] = [];
  put(card: ThreadCard) {
    const next = { ...card, cardSeq: ++this.seq };
    this.cards.set(card.id, next);
    return next;
  }
  get max() { return this.seq; }
  /** A thread deleted (store.rs: the deletion takes a seq; a cursor from before it resets). */
  remove(id: string) {
    this.cards.delete(id);
    this.lastDeletionSeq = ++this.seq;
  }
  /** An index rebuild: a new epoch and every card renumbered, card contents unchanged. */
  rebuild() {
    this.epoch = "idx-" + ++this.generation;
    this.seq = 0;
    this.lastDeletionSeq = 0;
    for (const card of [...this.cards.values()].sort((a, b) => a.cardSeq - b.cardSeq)) this.cards.set(card.id, { ...card, cardSeq: ++this.seq });
  }
  /** cards_after (store.rs): the cards to send and whether it is a reset. */
  after(cursor: CardCursor | undefined): { reset: string | null; cards: ThreadCard[]; from: number } {
    const sorted = [...this.cards.values()].sort((a, b) => a.cardSeq - b.cardSeq);
    if (!cursor) return { reset: null, cards: sorted, from: 0 };
    const reset =
      cursor.epoch !== this.epoch ? "epoch_changed"
      : cursor.cardSeq > this.max ? "invalid_cursor"
      : cursor.cardSeq < this.lastDeletionSeq ? "thread_missing"
      : null;
    if (reset) return { reset, cards: sorted, from: 0 };
    return { reset: null, cards: sorted.filter((c) => c.cardSeq > cursor.cardSeq), from: cursor.cardSeq };
  }
}

/** n cards like a busy desk: 30 bots, a third of the threads bot work, open approvals, finished runs, snoozes. */
function fill(index: FakeIndex, n: number) {
  for (let b = 0; b < 30; b++) {
    const id = "bot" + b;
    index.bots.push({ botId: "b" + b, name: "Bot " + b, sessionThreadId: id } as BotProfile);
    index.put({ ...blankCard(id, "bot", "Bot " + b, T0, { botId: "b" + b, parent: null, model: "m", cwd: "~" }), botId: "b" + b, epoch: "e1", appliedSeq: 3 });
  }
  for (let i = 30; i < n; i++) {
    const id = "t" + i;
    const parent = i % 3 === 0 ? ({ threadId: "bot" + (i % 30) } as ThreadCard["parent"]) : null;
    const base = { ...blankCard(id, parent ? "worker" : "user", "Thread " + i, T0, { botId: null, parent, model: "m", cwd: "~" }), epoch: "e1", appliedSeq: 3 };
    index.put(
      i % 7 === 0 ? { ...base, status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: "Run " + i } as ThreadCard["needsYou"], needsYouAt: at(1) }
      : i % 5 === 0 ? { ...base, status: "idle", latestRunCompletedAt: at(2), latestRunOutcome: "completed" }
      : i % 11 === 0 ? { ...base, snoozedUntil: at(900), snoozedAt: at(0) }
      : base,
    );
  }
}

export function connectedDesk(n: number, opts: { wake?: "frame" | "watch"; intervalMs?: number; badge?: (count: number) => void; countPasses?: boolean } = {}) {
  const index = new FakeIndex();
  fill(index, n);
  const transport = new ScriptTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const shown: Array<{ title: string; body?: string | undefined }> = [];
  /** Card-watcher wakes (coordinator and badge), the ms spent in them, and the passes over every card by either
   * (Object.values on the cards map, seen through a proxy when countPasses is set). */
  const watch = { wakes: 0, ms: 0, fullPasses: 0 };
  const timed = (cb: (c: CardChanges) => void) => (c: CardChanges) => {
    const t0 = performance.now();
    watch.wakes++;
    cb(c);
    watch.ms += performance.now() - t0;
  };
  const proxies = new WeakMap<object, Record<string, ThreadCard>>();
  const counted = (cards: Record<string, ThreadCard>) => {
    let p = proxies.get(cards);
    if (!p) {
      p = new Proxy(cards, { ownKeys: (t) => { watch.fullPasses++; return Reflect.ownKeys(t); } });
      proxies.set(cards, p);
    }
    return p;
  };
  const getSnapshot = opts.countPasses
    ? () => { const s = client.getSnapshot(); return { ...s, state: { ...s.state, cards: counted(s.state.cards) } }; }
    : client.getSnapshot;
  startThreadNotifications({
    kit: { ...v1Notifications, mode: () => "notifications", playSound: async () => {} },
    // "watch" is how the app wires it (ThreadNotifications.tsx: the client's watchCards); "frame" (the default) is the
    // animation-frame wake, run at once here (no requestAnimationFrame in node), every card looked at per wake.
    source:
      opts.wake === "watch"
        ? { getSnapshot, subscribe: client.subscribe, watchCards: (cb: (c: CardChanges) => void) => client.watchCards(timed(cb), { intervalMs: opts.intervalMs as number }) }
        : { getSnapshot: client.getSnapshot, subscribe: client.subscribe },
    env: { now: () => Date.parse(at(60)), focused: () => false, windows: () => false, permission: () => "granted", show: (title, o) => { shown.push({ title, body: o.body }); return { close() {} }; }, reveal() {}, onFocus: () => () => {} },
    threadAlerts: () => "needs_you_and_results",
    botAlerts: () => "needs_you_and_results",
    openThreadIds: () => [],
    open() {},
    announce() {},
  });
  // The badge reads through the same pass counter, so a badge that recounts every card shows up too (review P3 on e7053fc).
  if (opts.badge) watchNeedsYouCount({ getSnapshot, watchCards: (cb) => client.watchCards(timed(cb), { intervalMs: opts.intervalMs as number }) }, opts.badge);
  let lastCursor: CardCursor | undefined;
  /** Connects and answers the client's subscribe_cards as goat2-host does. Returns what the client asked for, whether
   * the host reset, and the milliseconds the cards_caught_up frame took (store fold + the coordinator's re-check). */
  const connect = () => {
    transport.setState("open");
    const sub = [...transport.sent].reverse().find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    const after = sub.after ?? undefined;
    const read = index.after(after);
    if (read.reset && after) transport.emit({ type: "cards_reset", subId: sub.subId, reason: read.reset, epoch: index.epoch } as HostFrame);
    let covered = read.from;
    for (const card of read.cards) {
      covered = Math.max(covered, card.cardSeq);
      transport.emit({ type: "card_changed", subId: sub.subId, card: { ...card } } as HostFrame);
    }
    for (const bot of index.bots) transport.emit({ type: "bot_changed", subId: sub.subId, bot: { ...bot } } as HostFrame);
    const cursor: CardCursor = { epoch: index.epoch, cardSeq: covered };
    lastCursor = cursor;
    // Under the perf project (node --expose-gc): settle the setup's garbage first, so the timed step is the re-check.
    (globalThis as { gc?: () => void }).gc?.();
    const t0 = performance.now();
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor } as HostFrame);
    return { after, reset: read.reset, sent: read.cards.length, ms: performance.now() - t0 };
  };
  /** The host's lag recovery on the same subscription (ws/mod.rs cards_reset: too_far_behind, every card, every bot,
   * cards_caught_up), without a reconnect. */
  const lagReset = () => {
    const sub = [...transport.sent].reverse().find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    transport.emit({ type: "cards_reset", subId: sub.subId, reason: "too_far_behind", epoch: index.epoch } as HostFrame);
    const sorted = [...index.cards.values()].sort((a, b) => a.cardSeq - b.cardSeq);
    for (const card of sorted) transport.emit({ type: "card_changed", subId: sub.subId, card: { ...card } } as HostFrame);
    for (const bot of index.bots) transport.emit({ type: "bot_changed", subId: sub.subId, bot: { ...bot } } as HostFrame);
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: index.epoch, cardSeq: index.max } } as HostFrame);
  };
  /** A live card change the host pushes on the open subscription (card_changed), as a run finishing. */
  const live = (id: string, patch: Partial<ThreadCard>) => {
    const sub = [...transport.sent].reverse().find((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    const card = change(id, patch);
    transport.emit({ type: "card_changed", subId: sub.subId, card: { ...card } } as HostFrame);
  };
  const drop = () => transport.setState("closed");
  /** A card change as the host writes it (a goat.jsonl line): new fields, appliedSeq + 1, a new updatedAt, a new cardSeq.
   * sameStamp keeps appliedSeq and updatedAt, as the frozen-clock demo host can (fakeHost.ts touch). */
  const change = (id: string, patch: Partial<ThreadCard>, opts: { sameStamp?: boolean } = {}) => {
    const card = index.cards.get(id);
    if (card === undefined) throw new Error(`missing card ${id}`);
    return index.put(opts.sameStamp ? { ...card, ...patch } : { ...card, ...patch, appliedSeq: card.appliedSeq + 1, updatedAt: at(30 + card.appliedSeq) });
  };
  return { index, shown, connect, lagReset, live, drop, change, client, watch, cursor: () => lastCursor };
}
