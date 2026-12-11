import { describe, expect, it } from "vitest";
import type { ClientFrame, MachineRef, StorageCleanupRun } from "@goat2/contracts-rs";
import {
  IDLE_MACHINE_OPEN,
  NO_STORAGE_CLEANUP_FEED,
  armInboxPartialStall,
  clearMachineOpen,
  openMachineTracked,
  publishInboxFeed,
  publishProviderFeed,
  publishReplayedFeed,
  queryScopedUsageLedgerOnce,
  refreshUsageLedgerOnce,
  releaseProviderFeed,
  resetMachineOpens,
  respondWorktreeCleanupPreviewRequest,
  revertCheckpointCommand,
  scheduleInboxResync,
  startThreadOnce,
  subscribeInboxFeed,
  trackedMutationOnce,
  untilStorageCleanupRunEnds,
  watchInboxFeed,
  watchMachineOpen,
  watchProviderFeed,
  watchProviderList,
  watchReplayedFeed,
  watchStorageCleanupFeed,
  watchUsageLedgerFeed,
  type FeedLink,
  type InboxFeedSlot,
  type MachineOpenSlot,
  type ProviderFeedSlot,
  type ProviderFeedSnapshot,
  type ReplayedFeedSlot,
  type StartThreadSlot,
  type StorageCleanupSlot,
  type UsageFeedSlot,
} from "./feedCommands.ts";
import { isUnknownOutcome } from "./commandAnswer.ts";
import type { TimerPort } from "./ports.ts";
import type { CommandResult } from "./wire.ts";

function harness(open = true) {
  const sent: ClientFrame[] = [];
  const errors: string[] = [];
  let counter = 0;
  const state = { open };
  const link: FeedLink = {
    isOpen: () => state.open,
    send: (frame) => { sent.push(frame); },
    nextSubId: (prefix) => prefix + "-" + ++counter,
    onWatcherError: (label) => { errors.push(label); },
  };
  return { sent, errors, link, state };
}

function fakeTimers() {
  let now = 0;
  let nextId = 0;
  const pending = new Map<number, { at: number; cb: () => void }>();
  const timers: TimerPort<number> = {
    setTimeout: (cb, ms) => { const id = ++nextId; pending.set(id, { at: now + ms, cb }); return id; },
    clearTimeout: (id) => { pending.delete(id); },
  };
  const advance = (ms: number) => {
    now += ms;
    for (const [id, t] of [...pending].sort((a, b) => a[1].at - b[1].at)) {
      if (t.at <= now && pending.delete(id)) t.cb();
    }
  };
  return { timers, advance, pending };
}

const ok = (value: Record<string, unknown> = {}): CommandResult => ({ type: "command_result", reqId: "r", ok: true, value } as CommandResult);
const failed = (code: string, reason = code): CommandResult =>
  ({ type: "command_result", reqId: "r", ok: false, error: { code, reason, message: "m", retryable: false } } as CommandResult);
const machine: MachineRef = { nodeId: "n1", name: "studio" };

describe("replayed feeds (projects, project clones, fleet)", () => {
  const slot = <F>(): ReplayedFeedSlot<F> => ({ watchers: new Set(), last: null, subId: null });

  it("subscribes once for the first watcher and unsubscribes when the last leaves", () => {
    const h = harness();
    const s = slot<string>();
    const stopA = watchReplayedFeed(s, h.link, "projects", () => {});
    const stopB = watchReplayedFeed(s, h.link, "projects", () => {});
    expect(h.sent).toEqual([{ type: "subscribe_projects", subId: "projects-1" }]);
    stopA();
    expect(h.sent).toHaveLength(1);
    stopB();
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "projects-1" });
    expect(s.subId).toBeNull();
  });

  it("replays the last feed to a later watcher; the fleet replays it even to the first one", () => {
    const h = harness();
    const projects = slot<string>();
    projects.last = "old";
    const first: string[] = [];
    watchReplayedFeed(projects, h.link, "project_clones", (f) => first.push(f));
    expect(first).toEqual([]);
    const later: string[] = [];
    watchReplayedFeed(projects, h.link, "project_clones", (f) => later.push(f));
    expect(later).toEqual(["old"]);
    expect(h.sent).toEqual([{ type: "subscribe_project_clones", subId: "project-clones-1" }]);

    const fleet = slot<string>();
    fleet.last = "stale";
    const seen: string[] = [];
    watchReplayedFeed(fleet, h.link, "fleet", (f) => seen.push(f));
    expect(seen).toEqual(["stale"]);
    publishReplayedFeed(fleet, "fresh");
    expect(seen).toEqual(["stale", "fresh"]);
  });

  it("only replays while disconnected and sends nothing", () => {
    const h = harness(false);
    const s = slot<string>();
    s.last = "kept";
    const seen: string[] = [];
    const stop = watchReplayedFeed(s, h.link, "projects", (f) => seen.push(f));
    stop();
    expect(seen).toEqual(["kept"]);
    expect(h.sent).toEqual([]);
  });
});

describe("provider feed", () => {
  const slot = (): ProviderFeedSlot<string> => ({
    listWatchers: new Set(),
    stateWatchers: new Set(),
    lastList: null,
    state: { generation: 0, status: "idle", providers: null, refusal: null, providerHandoff: false },
    queue: null,
    subId: null,
  });

  it("starts one subscription for list and state watchers together and goes idle when both leave", () => {
    const h = harness();
    const s = slot();
    const states: ProviderFeedSnapshot<string>[] = [];
    const stopState = watchProviderFeed(s, h.link, (st) => states.push(st));
    const stopList = watchProviderList(s, h.link, () => {});
    expect(h.sent).toEqual([{ type: "subscribe_providers", subId: "providers-1" }]);
    expect(states.map((st) => [st.generation, st.status])).toEqual([[1, "connecting"]]);
    stopState();
    expect(s.subId).toBe("providers-1");
    stopList();
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "providers-1" });
    expect(s.state).toMatchObject({ generation: 2, status: "idle" });
  });

  it("publishes disconnected when the first watcher comes while closed", () => {
    const h = harness(false);
    const s = slot();
    const states: string[] = [];
    watchProviderFeed(s, h.link, (st) => states.push(st.status));
    expect(states).toEqual(["disconnected"]);
    expect(h.sent).toEqual([]);
  });

  it("delivers a snapshot published from inside a watcher after the current one, in order", () => {
    const h = harness();
    const s = slot();
    const order: string[] = [];
    watchProviderFeed(s, h.link, (st) => {
      order.push("a:" + st.status);
      if (st.status === "connecting") publishProviderFeed(s, h.link, { status: "live", providers: ["codex"] });
    });
    watchProviderFeed(s, h.link, (st) => order.push("b:" + st.status));
    expect(order).toEqual(["a:connecting", "a:live", "b:live"]);
    order.length = 0;
    publishProviderFeed(s, h.link, { status: "refused", refusal: "off" });
    expect(order).toEqual(["a:refused", "b:refused"]);
    expect(Object.isFrozen(s.state)).toBe(true);
  });

  it("keeps calling watchers after one throws and reports it", () => {
    const h = harness();
    const s = slot();
    s.lastList = ["codex"];
    watchProviderList(s, h.link, () => {});
    const lists: string[][] = [];
    watchProviderList(s, h.link, () => { throw new Error("boom"); });
    watchProviderList(s, h.link, (l) => lists.push(l));
    expect(lists).toEqual([["codex"]]);
    expect(h.errors).toEqual(["[goat2] providers watcher failed"]);
    releaseProviderFeed(s, h.link);
    expect(s.subId).toBe("providers-1");
  });
});

describe("inbox feed", () => {
  const policy = { maxAttempts: 2, backoff: { baseMs: 25, maxMs: 250 }, partialStallMs: 1000 };
  const slot = (): InboxFeedSlot<number> => ({ watchers: new Set(), last: null, subId: null, partial: null, stallTimer: null, resyncTimer: null, resyncAttempts: 0 });

  it("subscribes with acceptParts, replays the last list and clears everything when the last watcher leaves", () => {
    const h = harness();
    const t = fakeTimers();
    const deps = { link: h.link, timers: t.timers, policy };
    const s = slot();
    const stopA = watchInboxFeed(s, deps, () => {});
    expect(h.sent).toEqual([{ type: "subscribe_inbox", subId: "inbox-1", acceptParts: true }]);
    publishInboxFeed(s, { loaded: true, items: [], unavailable: null });
    const seen: boolean[] = [];
    const stopB = watchInboxFeed(s, deps, (f) => seen.push(f.loaded));
    expect(seen).toEqual([true]);
    stopA();
    stopB();
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "inbox-1" });
    expect(s).toMatchObject({ last: null, subId: null, resyncAttempts: 0 });
  });

  it("resubscribes with backoff and gives up after the last attempt", () => {
    const h = harness();
    const t = fakeTimers();
    const deps = { link: h.link, timers: t.timers, policy };
    const s = slot();
    const feeds: (string | null)[] = [];
    watchInboxFeed(s, deps, (f) => feeds.push(f.unavailable));
    scheduleInboxResync(s, deps, "bad part");
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "inbox-1" });
    t.advance(24);
    expect(s.subId).toBeNull();
    t.advance(1);
    expect(h.sent.at(-1)).toEqual({ type: "subscribe_inbox", subId: "inbox-2", acceptParts: true });
    scheduleInboxResync(s, deps, "bad again");
    t.advance(50);
    expect(s.subId).toBe("inbox-3");
    scheduleInboxResync(s, deps, "still bad");
    expect(feeds).toEqual(["still bad"]);
    expect(t.pending.size).toBe(0);
  });

  it("resyncs when the open split snapshot stalls, and ignores a stale stall", () => {
    const h = harness();
    const t = fakeTimers();
    const deps = { link: h.link, timers: t.timers, policy };
    const s = slot();
    watchInboxFeed(s, deps, () => {});
    s.partial = { snapshotId: "snap", nextIndex: 1, items: [] };
    armInboxPartialStall(s, deps, "snap", "inbox-1");
    t.advance(999);
    expect(s.partial).not.toBeNull();
    t.advance(1);
    expect(s.partial).toBeNull();
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "inbox-1" });

    subscribeInboxFeed(s, h.link, t.timers);
    s.partial = { snapshotId: "other", nextIndex: 1, items: [] };
    armInboxPartialStall(s, deps, "snap", s.subId!);
    const before = h.sent.length;
    t.advance(1000);
    expect(h.sent.length).toBe(before);
  });
});

describe("usage ledger", () => {
  const slot = (): UsageFeedSlot<{ n: number }, number> => ({ watchers: 0, subId: null, pending: new Map() });

  it("ref-counts the subscription and a release runs once", () => {
    const h = harness();
    const s = slot();
    const a = watchUsageLedgerFeed(s, h.link);
    const b = watchUsageLedgerFeed(s, h.link);
    a();
    a();
    expect(h.sent).toEqual([{ type: "subscribe_usage", subId: "usage-1" }]);
    b();
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "usage-1" });
    expect(s).toMatchObject({ watchers: 0, subId: null });
  });

  it("asks for a refresh and answers null on timeout or while closed", async () => {
    const h = harness();
    const t = fakeTimers();
    const s = slot();
    const answer = refreshUsageLedgerOnce(s, { link: h.link, timers: t.timers, newId: () => "q1", timeoutMs: 100 });
    expect(h.sent).toEqual([{ type: "query_usage", reqId: "q1", refresh: true }]);
    expect(s.pending.has("q1")).toBe(true);
    t.advance(100);
    await expect(answer).resolves.toBeNull();
    expect(s.pending.size).toBe(0);
    h.state.open = false;
    await expect(refreshUsageLedgerOnce(s, { link: h.link, timers: t.timers, newId: () => "q2", timeoutMs: 100 })).resolves.toBeNull();
  });

  it("sends a scoped read with machine or fleet and hands the raw answer to its own parser", async () => {
    const h = harness();
    const t = fakeTimers();
    const s = slot();
    const machine = { nodeId: "studio", name: "studio" };
    const answer = queryScopedUsageLedgerOnce(s, { link: h.link, timers: t.timers, newId: () => "s1", timeoutMs: 100 }, { machine }, { parse: (value) => ({ value }) });
    expect(h.sent).toEqual([{ type: "query_usage", reqId: "s1", machine }]);
    const pending = s.pending.get("s1");
    expect(pending?.scoped).toBeTypeOf("function");
    s.pending.delete("s1");
    pending?.scoped?.({ usageLedger: 1 });
    await expect(answer).resolves.toEqual({ value: { usageLedger: 1 } });

    const fleet = queryScopedUsageLedgerOnce(s, { link: h.link, timers: t.timers, newId: () => "s2", timeoutMs: 100 }, { fleet: true }, { refresh: true, parse: () => "never" });
    expect(h.sent.at(-1)).toEqual({ type: "query_usage", reqId: "s2", refresh: true, fleet: true });
    // A refusal answers null through the shared waiter path.
    s.pending.get("s2")?.resolve(null);
    await expect(fleet).resolves.toBeNull();

    const late = queryScopedUsageLedgerOnce(s, { link: h.link, timers: t.timers, newId: () => "s3", timeoutMs: 100 }, { fleet: true }, { parse: () => "never" });
    t.advance(100);
    await expect(late).resolves.toBeNull();
    h.state.open = false;
    await expect(queryScopedUsageLedgerOnce(s, { link: h.link, timers: t.timers, newId: () => "s4", timeoutMs: 100 }, { fleet: true }, { parse: () => "never" })).resolves.toBeNull();
  });
});

describe("storage cleanup", () => {
  const run = (over: Partial<StorageCleanupRun> = {}): StorageCleanupRun => ({ runId: "run-1", number: 1, state: "running", ...over } as StorageCleanupRun);
  const slot = (): StorageCleanupSlot => ({ watchers: new Set(), subId: null, feed: NO_STORAGE_CLEANUP_FEED, empty: NO_STORAGE_CLEANUP_FEED, runEnds: new Map(), runHighest: 0 });
  const deliver = (s: StorageCleanupSlot, feed: StorageCleanupSlot["feed"]) => { s.feed = feed; for (const cb of s.watchers) cb(feed); };

  it("replays the feed at once and resets runs when the last watcher leaves", () => {
    const h = harness();
    const s = slot();
    const seen: unknown[] = [];
    const stop = watchStorageCleanupFeed(s, h.link, (f) => seen.push(f));
    expect(seen).toEqual([NO_STORAGE_CLEANUP_FEED]);
    expect(h.sent).toEqual([{ type: "subscribe_storage_cleanup", subId: "storage-cleanup-1" }]);
    s.runEnds.set("run-0", run({ runId: "run-0", state: "finished" } as Partial<StorageCleanupRun>));
    s.runHighest = 3;
    stop();
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: "storage-cleanup-1" });
    expect(s).toMatchObject({ subId: null, runHighest: 0 });
    expect(s.runEnds.size).toBe(0);
  });

  it("answers a background run with its end and the report that run made", async () => {
    const h = harness();
    const s = slot();
    const answer = untilStorageCleanupRunEnds(s, h.link, ok({ storageCleanupRun: run(), storageCleanupReport: { runId: "older" } }));
    await Promise.resolve();
    const ended = run({ state: "finished" } as Partial<StorageCleanupRun>);
    deliver(s, { ready: true, report: { runId: "run-1" } as never, run: ended });
    const result = await answer;
    expect(result.ok).toBe(true);
    expect(result.ok && result.value).toEqual({ storageCleanupRun: ended, storageCleanupReport: { runId: "run-1" } });
    await Promise.resolve();
    expect(s.watchers.size).toBe(0);
  });

  it("answers the run's error, or unknown_outcome when a later run shows up without its end", async () => {
    const h = harness();
    const s = slot();
    const failedRun = untilStorageCleanupRunEnds(s, h.link, ok({ storageCleanupRun: run({ state: "failed", error: "disk" } as Partial<StorageCleanupRun>) }));
    await expect(failedRun).resolves.toMatchObject({ ok: false, error: { code: "internal", reason: "cleanup_failed", message: "disk", retryable: true } });

    const lost = untilStorageCleanupRunEnds(s, h.link, ok({ storageCleanupRun: run() }));
    s.runHighest = 2;
    deliver(s, { ready: true, report: null, run: run({ runId: "run-2", number: 2 }) });
    await expect(lost).resolves.toMatchObject({ ok: false, error: { code: "unknown_outcome", reason: "no_answer" } });

    h.state.open = false;
    await expect(untilStorageCleanupRunEnds(s, h.link, ok({ storageCleanupRun: run() }))).resolves.toMatchObject({ ok: false, error: { reason: "no_answer" } });
    expect(await untilStorageCleanupRunEnds(s, h.link, failed("internal"))).toMatchObject({ ok: false, error: { code: "internal" } });
  });

  it("builds the preview answer for old and new hosts", () => {
    expect(respondWorktreeCleanupPreviewRequest({ previewId: "p", response: "confirm" }, false)).toEqual({
      body: { type: "respond_worktree_cleanup_preview", previewId: "p", response: "confirm" },
      retainWhileConnected: true,
    });
    expect(respondWorktreeCleanupPreviewRequest({ previewId: "p", response: "seen" }, true)).toEqual({
      body: { type: "respond_worktree_cleanup_preview", previewId: "p", response: "seen", background: true },
      retainWhileConnected: false,
    });
  });
});

describe("start thread and tracked mutations", () => {
  const slot = (): StartThreadSlot => ({ attempt: null, uncertain: new Map(), listeners: new Set() });

  it("shares one pending start, refuses a different draft meanwhile, and notifies listeners", async () => {
    const s = slot();
    let notified = 0;
    s.listeners.add(() => { notified += 1; });
    let finish!: (r: CommandResult) => void;
    const ids: string[] = [];
    const deps = { command: (_b: unknown, id: string) => { ids.push(id); return new Promise<CommandResult>((r) => { finish = r; }); }, newId: () => "id-" + ids.length, refusal: () => null };
    const first = startThreadOnce(s, { title: "a" }, deps);
    expect(startThreadOnce(s, { title: "a" }, deps)).toBe(first);
    await expect(startThreadOnce(s, { title: "b" }, deps)).resolves.toMatchObject({ ok: false, error: { code: "unknown_outcome", message: expect.stringContaining("still pending") } });
    expect(notified).toBe(1);
    finish(ok());
    await expect(first).resolves.toMatchObject({ ok: true });
    expect(s.attempt).toBeNull();
    expect(notified).toBe(2);
    expect(ids).toEqual(["id-0"]);
  });

  it("refuses the same draft again after an unknown outcome, and returns the refusal before sending", async () => {
    const s = slot();
    let sends = 0;
    const deps = { command: () => { sends += 1; return Promise.resolve(failed("unknown_outcome")); }, newId: () => "k1", refusal: () => null };
    await expect(startThreadOnce(s, { title: "a" }, deps)).resolves.toMatchObject({ error: { message: expect.stringContaining("Request key: k1"), retryable: false } });
    await expect(startThreadOnce(s, { title: "a" }, deps)).resolves.toMatchObject({ error: { code: "unknown_outcome" } });
    expect(sends).toBe(1);
    await expect(startThreadOnce(slot(), { title: "c" }, { ...deps, refusal: () => "this machine cannot take context" })).resolves.toMatchObject({
      ok: false,
      error: { code: "failed_precondition", reason: "remote_thread_context_unsupported", message: "this machine cannot take context" },
    });
    expect(sends).toBe(1);
  });

  it("joins identical mutations and refuses one after an unknown outcome", async () => {
    const attempts = new Map();
    let sends = 0;
    let answer = ok();
    const deps = { command: (_b: unknown, id: string) => { sends += 1; expect(id).toBe("req"); return Promise.resolve(answer); }, newId: () => "fresh" };
    const a = trackedMutationOnce(attempts, { type: "delete_thread" }, "req", deps);
    expect(trackedMutationOnce(attempts, { type: "delete_thread" }, "req", deps)).toBe(a);
    await a;
    expect(attempts.size).toBe(0);
    answer = failed("internal", "unknown_outcome");
    expect(isUnknownOutcome(await trackedMutationOnce(attempts, { type: "delete_thread" }, "req", deps))).toBe(true);
    await expect(trackedMutationOnce(attempts, { type: "delete_thread" }, "req", deps)).resolves.toMatchObject({ error: { message: expect.stringContaining("Request key: req") } });
    expect(sends).toBe(2);
  });
});

describe("machine open state", () => {
  const slot = (): MachineOpenSlot => ({ states: new Map(), gens: new Map(), watchers: new Map() });

  it("tracks opening, open and error, and drops a stale answer", async () => {
    const s = slot();
    let notified = 0;
    const stop = watchMachineOpen(s, "n1", () => { notified += 1; });
    let finish!: (r: CommandResult) => void;
    const first = openMachineTracked(s, machine, () => new Promise((r) => { finish = r; }));
    expect(s.states.get("n1")).toEqual({ status: "opening", machine });
    clearMachineOpen(s, "n1");
    finish(ok());
    await first;
    expect(s.states.get("n1")).toBeUndefined();
    await openMachineTracked(s, machine, () => Promise.resolve({ type: "command_result", reqId: "r", ok: false } as CommandResult));
    expect(s.states.get("n1")).toMatchObject({ status: "error", error: { code: "unknown_outcome", reason: "open_machine_failed" } });
    expect(notified).toBe(4);
    resetMachineOpens(s);
    expect(s.states.size).toBe(0);
    expect(notified).toBe(5);
    stop();
    expect(s.watchers.size).toBe(0);
    expect(IDLE_MACHINE_OPEN).toEqual({ status: "idle" });
  });
});

describe("command builders", () => {
  it("builds a checkpoint revert and its undo", () => {
    expect(revertCheckpointCommand({ threadId: "t", turn: 3, restoreFiles: true })).toEqual({ type: "revert_checkpoint", threadId: "t", turn: 3, restoreFiles: true });
    expect(revertCheckpointCommand({ threadId: "t", restoreFiles: false, undo: true })).toEqual({ type: "revert_checkpoint", threadId: "t", restoreFiles: false, undo: true });
  });
});

