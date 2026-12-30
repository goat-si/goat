import { describe, expect, it } from "vitest";
import type { ClientFrame, StorageCleanupRun } from "@goat2/contracts-rs";
import {
  NO_STORAGE_CLEANUP_FEED,
  armInboxPartialStall,
  publishProviderFeed,
  releaseProviderFeed,
  scheduleInboxResync,
  startThreadOnce,
  subscribeInboxFeed,
  trackedMutationOnce,
  untilStorageCleanupRunEnds,
  watchInboxFeed,
  watchProviderFeed,
  watchProviderList,
  type FeedLink,
  type InboxFeedSlot,
  type ProviderFeedSlot,
  type StartThreadSlot,
  type StorageCleanupSlot,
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

describe("provider feed", () => {
  const slot = (): ProviderFeedSlot<string> => ({
    listWatchers: new Set(),
    stateWatchers: new Set(),
    lastList: null,
    state: { generation: 0, status: "idle", providers: null, refusal: null, providerHandoff: false },
    queue: null,
    subId: null,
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

describe("storage cleanup", () => {
  const run = (over: Partial<StorageCleanupRun> = {}): StorageCleanupRun => ({ runId: "run-1", number: 1, state: "running", ...over } as StorageCleanupRun);
  const slot = (): StorageCleanupSlot => ({ watchers: new Set(), subId: null, feed: NO_STORAGE_CLEANUP_FEED, empty: NO_STORAGE_CLEANUP_FEED, runEnds: new Map(), runHighest: 0 });
  const deliver = (s: StorageCleanupSlot, feed: StorageCleanupSlot["feed"]) => { s.feed = feed; for (const cb of s.watchers) cb(feed); };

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
