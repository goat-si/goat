// Desktop bot alerts from the host's attention stream (subscribe_attention, docs/backlog/P2.md "Web inbox bridge and
// bot alerts"): a real HostClient on a scripted transport, the coordinator as ThreadNotifications.tsx wires it.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChannelAttentionEvent } from "@goat2/contracts-rs";
import { blankCard } from "./host/fakeHost.ts";
import { HostClient } from "./host/client.ts";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type { BotProfile, ClientFrame, HostFrame, ThreadCard } from "./host/wire.ts";
import { startThreadNotifications } from "./notifications/coordinator.ts";
import { v1Notifications } from "./notifications.ts";

const T0 = "2026-11-29T00:00:00.000Z";
const at = (m: number) => new Date(Date.parse(T0) + m * 60_000).toISOString();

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

let written = 0;
const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "user", "Thread " + id, T0, { botId: null, parent: null, model: "m", cwd: "~" }),
  status: "idle",
  appliedSeq: ++written,
  cardSeq: written,
  ...patch,
});
const worker = (id: string, patch: Partial<ThreadCard> = {}) =>
  card(id, { kind: "worker", title: "Work " + id, parent: { threadId: "bot" } as ThreadCard["parent"], ...patch });
const asking = { status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: "Push?" } as ThreadCard["needsYou"] } as const;
const builder = { botId: "builder", name: "Builder", sessionThreadId: "bot" } as BotProfile;

const event = (sequence: number, kind: string, threadId: string, occurredAt: string, eventId = "ev-" + sequence): ChannelAttentionEvent => ({
  botId: "builder",
  threadId,
  eventId,
  sequence,
  kind,
  generation: 1,
  occurredAt,
  botName: "Builder",
});

function desk(ownedOnly = false) {
  vi.useFakeTimers();
  const transport = new ScriptTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const shown: Array<{ title: string; body?: string | undefined; tag: string; closed: boolean }> = [];
  const sounds: string[] = [];
  const stop = startThreadNotifications({
    kit: { ...v1Notifications, mode: () => "notifications-and-sound", playSound: async (kind) => { sounds.push(kind); } },
    source: { getSnapshot: client.getSnapshot, subscribe: client.subscribe, watchAttention: (w) => client.watchAttention(w) },
    env: {
      now: () => Date.parse(at(60)),
      focused: () => false,
      windows: () => false,
      permission: () => "granted",
      show: (title, o) => {
        const entry = { title, body: o.body, tag: o.tag, closed: false };
        shown.push(entry);
        return { close: () => { entry.closed = true; } };
      },
      reveal() {},
      onFocus: () => () => {},
    },
    threadAlerts: () => "needs_you",
    botAlerts: () => "needs_you_and_results",
    ...(ownedOnly ? { hostNotifications: () => ({ turnCompleteMode: "unfocused" as const, phoneOnlyWhenAway: true, awayAfterSecs: 60, heldEscalationSecs: 30, muteExemptNeedsYou: true, agentScope: "owned_agents_only" as const }) } : {}),
    soundPresets: () => ({ completed: "chime", needsInput: "bell" }),
    openThreadIds: () => [],
    open() {},
    announce() {},
  });
  const last = <T extends ClientFrame["type"]>(type: T) =>
    [...transport.sent].reverse().find((f): f is Extract<ClientFrame, { type: T }> => f.type === type);
  const connect = (cards: ThreadCard[]) => {
    transport.setState("open");
    const sub = last("subscribe_cards")!;
    for (const c of cards) transport.emit({ type: "card_changed", subId: sub.subId, card: c });
    transport.emit({ type: "bot_changed", subId: sub.subId, bot: builder } as HostFrame);
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: written } });
  };
  // Live cards are published on the client's batching timer (host/client/snapshot.ts).
  const live = (c: ThreadCard) => {
    transport.emit({ type: "card_changed", subId: last("subscribe_cards")!.subId, card: c });
    vi.advanceTimersByTime(1000);
  };
  const attention = (events: ChannelAttentionEvent[]) =>
    transport.emit({ type: "attention", subId: last("subscribe_attention")!.subId, events });
  const gap = (from: number, to: number) =>
    transport.emit({ type: "attention", subId: last("subscribe_attention")!.subId, events: [], gap: { from, to } });
  const refuse = () =>
    transport.emit({ type: "error", subId: last("subscribe_attention")!.subId, code: "not_available", message: "no feed" });
  /** The socket drops and comes back; the cards caught up on the new subscription hold these changes. */
  const reconnect = (cards: ThreadCard[]) => {
    transport.setState("closed");
    transport.setState("open");
    const sub = last("subscribe_cards")!;
    for (const c of cards) transport.emit({ type: "card_changed", subId: sub.subId, card: c });
    transport.emit({ type: "bot_changed", subId: sub.subId, bot: builder } as HostFrame);
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e", cardSeq: written } });
    vi.advanceTimersByTime(1000);
  };
  return { transport, client, shown, sounds, stop, last, connect, live, attention, gap, refuse, reconnect };
}

describe("bot alerts from the host attention stream", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("blocks attention events whose bot cannot be resolved under owned scope", () => {
    const d = desk(true);
    d.connect([card("bot", { kind: "bot", botId: "builder" }), worker("w")]);
    d.attention([{ ...event(2, "question", "w", at(61)), botId: "missing" }]);
    expect(d.shown).toHaveLength(0);
    expect(d.sounds).toHaveLength(0);
    d.attention([event(3, "question", "w", at(61))]);
    expect(d.shown).toHaveLength(1);
    d.stop();
  });

  it("alerts each new event once: replayed history stays quiet, repeats and a resumed subscription never double up", () => {
    const d = desk();
    d.connect([card("bot", { kind: "bot", botId: "builder" }), worker("w")]);
    // The first subscription has no cursor: the host replays its kept history.
    expect(d.last("subscribe_attention")).toEqual({ type: "subscribe_attention", subId: expect.any(String) });
    d.attention([event(1, "approval", "w", at(10))]);
    expect(d.shown).toEqual([]);
    d.attention([event(2, "question", "w", at(61))]);
    expect(d.shown.map((n) => n.title)).toEqual(["Builder has a question"]);
    d.attention([event(2, "question", "w", at(61))]);
    expect(d.shown).toHaveLength(1);
    // The worker's card says it asks: the host's event already alerted, the card rules stay quiet.
    d.live(worker("w", asking));
    expect(d.shown).toHaveLength(1);
    // Answered: the attention banner closes with the card's last open ask.
    d.live(worker("w"));
    expect(d.shown[0]?.closed).toBe(true);

    // Reconnect: resumed after the newest sequence seen; an overlapping event is still dropped by its id.
    d.transport.setState("closed");
    d.transport.setState("open");
    expect(d.last("subscribe_attention")).toMatchObject({ afterSequence: 2 });
    d.attention([event(2, "question", "w", at(61)), event(3, "approval", "w", at(62))]);
    expect(d.shown.map((n) => n.title)).toEqual(["Builder has a question", "Builder needs approval"]);
    expect(d.sounds).toEqual(["input", "input"]);

    const subId = d.last("subscribe_attention")!.subId;
    d.stop();
    expect(d.transport.sent).toContainEqual({ type: "unsubscribe", subId });
    d.client.close();
  });

  it("several results arriving together after an outage show one summary banner", () => {
    const d = desk();
    d.connect([card("bot", { kind: "bot", botId: "builder" }), worker("a"), worker("b"), worker("c")]);
    d.attention([event(4, "finished", "a", at(61)), event(5, "finished", "b", at(62)), event(6, "failed", "c", at(63))]);
    expect(d.shown.map((n) => [n.title, n.body])).toEqual([["2 threads finished, 1 failed", "Work a, Work b, Work c"]]);
    expect(d.sounds).toEqual(["completion"]);
    d.stop();
    d.client.close();
  });

  it("keeps the card rules where the host feed does not reach: a host without it, a relayed bot", () => {
    const d = desk();
    const machine = { nodeId: "peer", name: "Peer" };
    const remoteWorker = (patch: Partial<ThreadCard> = {}) =>
      card("rw", { kind: "worker", machine, parent: { threadId: "rbot" } as ThreadCard["parent"], ...patch });
    d.connect([card("bot", { kind: "bot", botId: "builder" }), worker("w"), card("rbot", { kind: "bot", botId: "rb", title: "Remote bot", machine }), remoteWorker()]);
    // A relayed bot's work alerts from its card: this host's attention feed has only this host's bots.
    d.live(remoteWorker(asking));
    expect(d.shown.map((n) => n.title)).toEqual(["Remote bot needs approval"]);
    // The host refuses the feed: this host's bots alert from cards again.
    d.transport.emit({ type: "error", subId: d.last("subscribe_attention")!.subId, code: "not_available", message: "no feed" });
    d.live(worker("w", asking));
    expect(d.shown.map((n) => n.title)).toEqual(["Remote bot needs approval", "Builder needs approval"]);
    d.stop();
    d.client.close();
  });

  it("a resend hold on a local bot's work alerts from its card: the host writes no attention event for it", () => {
    const d = desk();
    d.connect([card("bot", { kind: "bot", botId: "builder" }), worker("w")]);
    d.live(worker("w", { status: "needs_you", openResends: 1, needsYou: { kind: "resend", summary: "Resend or drop it?" } as ThreadCard["needsYou"] }));
    expect(d.shown.map((n) => n.title)).toEqual(["Builder has a question"]);
    d.stop();
    d.client.close();
  });

  it("an ask the cards showed first alerts from them once the feed is refused after a reconnect", () => {
    const d = desk();
    d.connect([card("bot", { kind: "bot", botId: "builder" }), worker("w")]);
    // The ask opened while the socket was down: the caught-up cards show it before the host refuses the feed.
    d.reconnect([worker("w", asking)]);
    expect(d.shown).toEqual([]);
    d.refuse();
    expect(d.shown.map((n) => n.title)).toEqual(["Builder needs approval"]);
    d.stop();
    d.client.close();
  });

  it("an ask whose event the host lost (a gap) alerts from its card; one already heard never alerts twice", () => {
    const d = desk();
    d.connect([card("bot", { kind: "bot", botId: "builder" }), worker("w"), worker("v")]);
    // v's event arrives before its card: covered, so neither a gap nor a refusal shows it again.
    d.attention([event(1, "approval", "v", at(61))]);
    d.live(worker("v", asking));
    d.live(worker("w", asking));
    expect(d.shown.map((n) => n.title)).toEqual(["Builder needs approval"]);
    d.gap(2, 9);
    expect(d.shown.map((n) => n.title)).toEqual(["Builder needs approval", "Builder needs approval"]);
    d.refuse();
    expect(d.shown).toHaveLength(2);
    d.stop();
    d.client.close();
  });

  it("after a gap, an ask whose event comes on a later page of the catch-up alerts once", () => {
    const d = desk();
    const workers = Array.from({ length: 52 }, (_, i) => "w" + i);
    d.connect([card("bot", { kind: "bot", botId: "builder" }), ...workers.map((id) => worker(id))]);
    // The socket was down: the cards show every ask first, then the host sends the gap and two pages of events.
    d.reconnect([]);
    d.attention([event(1, "question", "w0", at(61))]);
    d.reconnect(workers.map((id) => worker(id, asking)));
    expect(d.shown).toHaveLength(1);
    const page = (from: number, ids: string[]) => ids.map((id, i) => event(from + i, "approval", id, at(62)));
    d.transport.emit({ type: "attention", subId: d.last("subscribe_attention")!.subId, events: page(10, workers.slice(1, 51)), gap: { from: 2, to: 9 } });
    expect(d.shown).toHaveLength(51);
    d.attention(page(60, workers.slice(51)));
    expect(d.shown).toHaveLength(52);
    expect(d.shown.filter((n) => n.title === "Builder needs approval")).toHaveLength(51);
    d.stop();
    d.client.close();
  });

  it("the replay ends at the backlog's last page; a snoozed thread's result stays quiet, its ask does not", () => {
    const d = desk();
    d.connect([card("bot", { kind: "bot", botId: "builder" }), worker("w"), worker("s", { snoozedUntil: at(900), snoozedAt: at(0) })]);
    d.attention([event(1, "approval", "w", at(10))]);
    expect(d.shown).toEqual([]);
    // A live event after the backlog alerts even when the host's clock is behind the client's.
    d.attention([event(2, "question", "w", at(59))]);
    expect(d.shown.map((n) => n.title)).toEqual(["Builder has a question"]);
    d.attention([event(3, "finished", "s", at(62))]);
    expect(d.shown).toHaveLength(1);
    d.attention([event(4, "approval", "s", at(63))]);
    expect(d.shown.map((n) => n.title)).toEqual(["Builder has a question", "Builder needs approval"]);
    d.stop();
    d.client.close();
  });
});
