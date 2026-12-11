import type { HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  connectionTransition,
  detachWatches,
  disconnectedCommandResult,
  failPendingCommands,
  foldFullSyncFrame,
  freshThreadSubscriptions,
  parseAccessRefusal,
  resumeViewsAwaitingMachine,
  reviseThreadViews,
  settlePendingWaiters,
  startCardsSubscription,
  syncDeferredPanelWatches,
  type FullSyncTracker,
} from "./connectionLifecycle.ts";
import type { CommandResult } from "./wire.ts";

type View = {
  threadId: string;
  subId: string | null;
  caughtUp: boolean;
  pageReqId: string | null;
  subscriptionError?: string | null;
  subscriptionErrorCode?: string | null;
  lines: number[];
};
const view = (threadId: string, patch: Partial<View> = {}): View => ({ threadId, subId: `old-${threadId}`, caughtUp: true, pageReqId: null, lines: [1], ...patch });
const card = (id: string, nodeId?: string) => ({ id, machine: nodeId ? { nodeId } : undefined }) as unknown as ThreadCard;
const frame = (f: unknown) => f as HostFrame;

describe("connectionTransition", () => {
  it("counts an unexpected drop of an open connection, not an intended close or a failed connect", () => {
    const open = { connection: "open" as const, everConnected: true, disconnectCount: 2 };
    expect(connectionTransition(open, "closed", false)).toMatchObject({ disconnectCount: 3, leftOpen: true, changed: true });
    expect(connectionTransition(open, "closed", true)).toMatchObject({ disconnectCount: 2, intentionallyClosed: true });
    expect(connectionTransition({ connection: "connecting" }, "closed", false)).toMatchObject({ disconnectCount: 0, leftOpen: false, everConnected: false });
  });

  it("marks the first open and clears an intended close once the client connects again", () => {
    expect(connectionTransition({ connection: "closed" }, "open", true)).toMatchObject({ everConnected: true, intentionallyClosed: false, changed: true });
    expect(connectionTransition({ connection: "closed" }, "connecting", true).intentionallyClosed).toBe(false);
    expect(connectionTransition({ connection: "open", everConnected: true }, "open", false).changed).toBe(false);
  });

  it("accepts this device again only when a refused connection opens", () => {
    expect(connectionTransition({ connection: "closed", accessRefused: "permission" }, "open", false).acceptsDevice).toBe(true);
    expect(connectionTransition({ connection: "closed", accessRefused: "permission" }, "connecting", false).acceptsDevice).toBe(false);
    expect(connectionTransition({ connection: "closed", accessRefused: null }, "open", false).acceptsDevice).toBe(false);
  });

  it("reads a stored refusal and rejects anything else", () => {
    expect(parseAccessRefusal("authentication")).toBe("authentication");
    expect(parseAccessRefusal("permission")).toBe("permission");
    expect(parseAccessRefusal("other")).toBeNull();
    expect(parseAccessRefusal(null)).toBeNull();
  });
});

describe("reconnect subscriptions", () => {
  it("asks a cold start from the cache for every card and resumes a live view from its cursor", () => {
    const cold = startCardsSubscription("cards-1", true, { seq: 4 });
    expect(cold.after).toBeNull();
    expect(cold.fullSync).toEqual({ subId: "cards-1", cards: new Set(), bots: new Set() });
    expect(startCardsSubscription("cards-2", false, { seq: 4 })).toEqual({ after: { seq: 4 }, fullSync: null });
    expect(startCardsSubscription("cards-3", false, null).fullSync?.subId).toBe("cards-3");
  });

  it("gives every watched thread a fresh subscription and leaves the others alone", () => {
    let n = 0;
    const threads = { a: view("a", { subscriptionError: "boom", subscriptionErrorCode: "x", pageReqId: "p" }), b: view("b") };
    const next = freshThreadSubscriptions(threads, ["a", "c"], (id) => view(id, { subId: null, lines: [] }), () => `thread-${++n}`);
    expect(next.a).toMatchObject({ subId: "thread-1", caughtUp: false, pageReqId: null, subscriptionError: null, subscriptionErrorCode: null, lines: [1] });
    expect(next.c).toMatchObject({ subId: "thread-2", caughtUp: false, lines: [] });
    expect(next.b).toBe(threads.b);
    expect(threads.a.subId).toBe("old-a");
  });

  it("forgets folded-turn pages a dropped connection lost, keeping the digests (Perf-R6a)", () => {
    type Folded = View & { foldedTurns?: readonly { runId: string }[]; foldPages?: Record<string, { reqId: string | null; before: number }> };
    const digests = [{ runId: "r1" }];
    const threads: Record<string, Folded> = { a: { ...view("a"), foldedTurns: digests, foldPages: { r1: { reqId: "fold:r1:9", before: 9 } } } };
    const next = freshThreadSubscriptions(threads, ["a"], (id): Folded => view(id), () => "thread-1");
    expect(next.a?.foldPages).toBeUndefined();
    expect(next.a?.foldedTurns).toBe(digests);
  });

  it("returns null when no view was revised and a new map otherwise", () => {
    const threads = { a: view("a"), b: view("b") };
    expect(reviseThreadViews(threads, (v) => v)).toBeNull();
    const next = reviseThreadViews(threads, (v) => (v.threadId === "b" ? { ...v, caughtUp: false } : v));
    expect(next?.a).toBe(threads.a);
    expect(next?.b?.caughtUp).toBe(false);
  });

  it("resubscribes only the watched views that waited for a card naming their machine", () => {
    const marker = "Remote machine is unavailable.";
    const threads = {
      a: view("a", { subscriptionError: marker }),
      b: view("b", { subscriptionError: marker }),
      c: view("c", { subscriptionError: marker }),
      d: view("d", { subscriptionError: "other" }),
    };
    const cards = { a: card("a", "n1"), b: card("b"), c: card("c", "n2"), d: card("d", "n3") };
    const subscribed: string[] = [];
    const next = resumeViewsAwaitingMachine(threads, cards, (id) => id !== "c", marker, (v) => { subscribed.push(v.threadId); return { ...v, subId: "fresh" }; });
    expect(subscribed).toEqual(["a"]);
    expect(next?.a).toMatchObject({ subId: "fresh", subscriptionError: null, subscriptionErrorCode: null });
    expect(resumeViewsAwaitingMachine({ d: threads.d }, cards, () => true, marker, (v) => v)).toBeNull();
  });
});

describe("foldFullSyncFrame", () => {
  const tracker = (): FullSyncTracker => ({ subId: "cards-1", cards: new Set(), bots: new Set() });

  it("ignores frames of another subscription", () => {
    const full = tracker();
    expect(foldFullSyncFrame(full, frame({ type: "bot_changed", subId: "cards-0", bot: { botId: "b" } }), {}, {})).toBeNull();
    expect(foldFullSyncFrame(full, frame({ type: "ping", at: "x" }), {}, {})).toBeNull();
    expect(full.bots.size).toBe(0);
  });

  it("drops the cached cards and bots the host did not send once it caught up", () => {
    const full = tracker();
    full.cards.add("kept");
    foldFullSyncFrame(full, frame({ type: "bot_changed", subId: "cards-1", bot: { botId: "bot-kept" } }), {}, {});
    const cards = { kept: card("kept"), stale: card("stale") };
    const bots = { "bot-kept": 1, "bot-stale": 2 };
    const done = foldFullSyncFrame(full, frame({ type: "cards_caught_up", subId: "cards-1" }), cards, bots);
    expect(Object.keys(done?.cards ?? {})).toEqual(["kept"]);
    expect(done?.bots).toEqual({ "bot-kept": 1 });
  });

  it("keeps the same maps when the host sent everything the cache held", () => {
    const full = tracker();
    full.cards.add("a");
    full.bots.add("b");
    const cards = { a: card("a") };
    const bots = { b: 1 };
    const done = foldFullSyncFrame(full, frame({ type: "cards_caught_up", subId: "cards-1" }), cards, bots);
    expect(done?.cards).toBe(cards);
    expect(done?.bots).toBe(bots);
  });

  it("forgets one machine's cards on its reset and everything on a full reset", () => {
    const full = tracker();
    for (const id of ["l", "r1", "r2"]) full.cards.add(id);
    full.bots.add("b");
    const cards = { l: card("l"), r1: card("r1", "n1"), r2: card("r2", "n2") };
    expect(foldFullSyncFrame(full, frame({ type: "cards_reset", subId: "cards-1", machine: { nodeId: "n1" } }), cards, {})).toBeNull();
    expect([...full.cards]).toEqual(["l", "r2"]);
    expect(full.bots.has("b")).toBe(true);
    foldFullSyncFrame(full, frame({ type: "cards_reset", subId: "cards-1" }), cards, {});
    expect(full.cards.size + full.bots.size).toBe(0);
  });
});

describe("disconnect reset", () => {
  it("answers a read as retryable and a write as an unknown outcome, then forgets both", () => {
    const results: CommandResult[] = [];
    const pending = new Map<string, (r: CommandResult) => void>([["r1", (r) => results.push(r)], ["w1", (r) => results.push(r)]]);
    const readOnly = new Set(["r1", "gone"]);
    failPendingCommands(pending, readOnly);
    expect(results.map((r) => [r.reqId, r.ok, r.error?.code, r.error?.retryable])).toEqual([["r1", false, "unavailable", true], ["w1", false, "unknown_outcome", false]]);
    expect(pending.size + readOnly.size).toBe(0);
    expect(disconnectedCommandResult("x", true).error?.reason).toBe("disconnected");
  });

  it("clears each waiter's timer, settles it once and empties the map", () => {
    const cleared: number[] = [];
    const settled: string[] = [];
    const waiters = new Map<string, { timer?: number; name: string }>([["a", { timer: 1, name: "a" }], ["b", { name: "b" }]]);
    settlePendingWaiters(waiters, (t: number) => cleared.push(t), (w) => settled.push(w.name));
    expect(cleared).toEqual([1]);
    expect(settled).toEqual(["a", "b"]);
    expect(waiters.size).toBe(0);
  });

  it("detaches every watch from its subscription", () => {
    const subs = new Map([["s", 1]]);
    const watches = [{ subId: "s" as string | null }, { subId: null as string | null }];
    const detached: unknown[] = [];
    detachWatches(subs, watches, (w) => detached.push(w));
    expect(subs.size).toBe(0);
    expect(watches.every((w) => w.subId === null)).toBe(true);
    expect(detached).toHaveLength(2);
  });
});

describe("syncDeferredPanelWatches", () => {
  const watches = () => [
    { id: "subscribed", subId: "x" as string | null, machine: "m" },
    { id: "local", subId: null as string | null, machine: null },
    { id: "remote", subId: null as string | null, machine: "m" },
  ];
  const run = (remotePanels: boolean, remotePanelsSupported: boolean | null) => {
    const log: string[] = [];
    syncDeferredPanelWatches(watches(), { remotePanels, remotePanelsSupported }, (w) => w.machine, (w) => log.push(`sub:${w.id}`), (w, m) => log.push(`refuse:${w.id}:${m}`));
    return log;
  };

  it("subscribes a deferred remote watch once the host serves remote panels", () => {
    expect(run(true, true)).toEqual(["sub:remote"]);
  });

  it("refuses it when the host cannot, and keeps waiting while that is unknown", () => {
    expect(run(false, false)).toEqual(["refuse:remote:m"]);
    expect(run(false, null)).toEqual([]);
  });
});
