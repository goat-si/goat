// #5671: a thread created while the window is hidden whose first run ends before any running card reaches the
// notification coordinator (card watcher wakes are coalesced, hidden-window timers throttled) still posts its one
// completion banner. Only a card this host made after the coordinator's first live look, named by an incremental
// watcher wake, counts as new: remote machines' cards, older threads, copied completions, snapshot-wide looks and
// outages keep the old first-sighting silence (notifications.test.ts covers the rest of the coordinator).
import { describe, expect, it } from "vitest";
import { DEFAULT_HOST_NOTIFICATION_SETTINGS } from "@goat2/client";
import { blankCard } from "../host/fakeHost.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { v1Notifications } from "../notifications.ts";
import { startThreadNotifications } from "./coordinator.ts";

const NOW = Date.parse("2026-12-13T00:00:00.000Z");
const iso = (offsetMs: number) => new Date(NOW + offsetMs).toISOString();
let written = 0;
const card = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
  ...blankCard(id, "user", "Thread " + id, iso(-3_600_000), { botId: null, parent: null, model: "m", cwd: "~" }),
  status: "idle",
  appliedSeq: ++written,
  ...patch,
});
// Created after the first live look, its first run done 1.2 s later (the reported RESTARTOK turn).
const fast = (id: string, patch: Partial<ThreadCard> = {}) =>
  card(id, { createdAt: iso(1_000), latestRunCompletedAt: iso(2_200), latestRunOutcome: "completed", ...patch } as Partial<ThreadCard>);

function coordinator(opts: { readonly watchCards: boolean }) {
  return coordinatorWith(opts, "unfocused");
}

function coordinatorWith(opts: { readonly watchCards: boolean }, turnCompleteMode: "unfocused" | "long_only") {
  type Changes = { readonly all: boolean; readonly ids: ReadonlySet<string> };
  let snapshot = { connection: "open", fromCache: false, state: { cards: {} as Record<string, ThreadCard>, bots: {}, cardsCaughtUp: true } };
  const listeners = new Set<() => void>();
  const watchers = new Set<(changes: Changes) => void>();
  let looked = false;
  const shown: Array<{ readonly title: string; readonly body?: string }> = [];
  // A wake names the cards it changed, or none (a reset, a replay, a connection or catch-up change: look at everything).
  const wake = (ids: string[] | null) => {
    for (const l of listeners) l();
    const changes = !looked || ids === null ? { all: true, ids: new Set<string>() } : { all: false, ids: new Set(ids) };
    looked = true;
    for (const w of watchers) w(changes);
  };
  const put = (cards: ThreadCard[], named: boolean) => {
    const next = { ...snapshot.state.cards };
    for (const c of cards) next[threadKey(c.id, c.machine)] = c;
    snapshot = { ...snapshot, state: { ...snapshot.state, cards: next } };
    wake(named ? cards.map((c) => threadKey(c.id, c.machine)) : null);
  };
  const stop = startThreadNotifications({
    kit: { ...v1Notifications, mode: () => "notifications-and-sound", playSound: async () => {} },
    source: {
      getSnapshot: () => snapshot,
      subscribe: (l) => { listeners.add(l); return () => listeners.delete(l); },
      ...(opts.watchCards ? { watchCards: (cb: (changes: Changes) => void) => { watchers.add(cb); return () => { watchers.delete(cb); }; } } : {}),
    },
    env: {
      now: () => NOW,
      focused: () => false,
      windows: () => false,
      permission: () => "granted",
      show: (title, options) => { shown.push({ title, ...(options.body ? { body: options.body } : {}) }); return { close: () => {} }; },
      reveal: () => {},
      onFocus: () => () => {},
    },
    threadAlerts: () => "needs_you_and_results",
    botAlerts: () => "needs_you",
    hostNotifications: () => ({ ...DEFAULT_HOST_NOTIFICATION_SETTINGS, turnCompleteMode }),
    soundPresets: () => ({ completed: "none", needsInput: "none" }),
    openThreadIds: () => [],
    open: () => {},
    announce: () => {},
  });
  return {
    shown,
    stop,
    push: (...cards: ThreadCard[]) => put(cards, true),
    pushAll: (...cards: ThreadCard[]) => put(cards, false),
    connection(state: "open" | "closed") {
      snapshot = { ...snapshot, connection: state, state: { ...snapshot.state, cardsCaughtUp: state === "open" } };
      wake(null);
    },
  };
}

describe("a thread created and finished between two looks (#5671)", () => {
  it("posts the fast first completion once", () => {
    const h = coordinator({ watchCards: true });
    h.push(card("old"));
    h.push(fast("new", { title: "Delayed Response Timing Test" }));
    expect(h.shown).toEqual([{ title: "Thread completed", body: "Delayed Response Timing Test" }]);
    h.push(fast("new", { title: "Delayed Response Timing Test", updatedAt: iso(3_000) }));
    expect(h.shown).toHaveLength(1);
    h.stop();
  });

  it("posts a new thread's first ask, and a run first seen running only once", () => {
    const h = coordinator({ watchCards: true });
    h.push(card("old"));
    h.push(card("ask", { createdAt: iso(1_000), status: "needs_you", openAsks: 1, needsYou: { kind: "approval", summary: "Run tests" } } as Partial<ThreadCard>));
    h.push(card("slow", { createdAt: iso(1_000), status: "running" } as Partial<ThreadCard>));
    h.push(fast("slow"));
    expect(h.shown.map((n) => n.title)).toEqual(["Approval needed", "Thread completed"]);
    h.stop();
  });

  it("stays quiet for a remote machine's card, an older thread, a copied completion, a snapshot-wide look and an outage", () => {
    const h = coordinator({ watchCards: true });
    h.push(card("old"));
    h.push(fast("remote", { machine: { nodeId: "node-b", name: "B" } } as Partial<ThreadCard>));
    h.push(fast("before", { createdAt: iso(-1) }));
    h.push(fast("fork", { latestRunCompletedAt: iso(500) }));
    h.push(card("unknown-age", { latestRunCompletedAt: iso(2_200), latestRunOutcome: "completed" }));
    h.pushAll(fast("snapshot"));
    h.connection("closed");
    h.push(fast("outage"));
    h.connection("open");
    expect(h.shown).toEqual([]);
    h.stop();
  });

  it("keeps the first-sighting silence without card watcher wakes", () => {
    const h = coordinator({ watchCards: false });
    h.push(card("old"));
    h.push(fast("new"));
    expect(h.shown).toEqual([]);
    h.stop();
  });

  it("with long turns only, times the run from the card: a long one notifies, a short one stays quiet", () => {
    const h = coordinatorWith({ watchCards: true }, "long_only");
    h.push(card("old"));
    h.push(fast("short"));
    h.push(fast("long", { latestRunCompletedAt: iso(1_000 + 61_000) }));
    expect(h.shown.map((n) => n.body)).toEqual(["Thread long"]);
    h.stop();
  });
});
