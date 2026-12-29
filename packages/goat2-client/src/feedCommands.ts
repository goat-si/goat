// The host client's feed layer without its platform: ref-counted feed subscriptions (providers, projects, project
// clones, fleet, inbox, usage ledger, storage cleanup), the start/mutation single-flight, machine open state, and the
// command bodies and answers around them. Shared by Web (apps/web/src/host/client/feeds.ts) and Mobile. Each feed keeps
// its state in a slot the caller owns: a plain object on the phone, accessors over HostClient fields on Web. The caller
// gives the socket (FeedLink), timers (TimerPort) and anything platform-bound, such as a locale-dependent refusal.
import type { ClientFrame, CommandError, DecisionItem, InboxUnreadable, MachineRef, StorageCleanupReport, StorageCleanupRun, ThreadId } from "@goat2/contracts-rs";
import { backoffCeilingMs, type BackoffPolicy } from "./backoff.ts";
import type { InboxPartial } from "./inboxSnapshot.ts";
import type { TimerPort } from "./ports.ts";
import { cleanupLostResult, cleanupRunFailedResult, failedCommandResult, isUnknownOutcome, pendingStartResult, uncertainMutationResult, uncertainStartMessage, uncertainStartResult } from "./commandAnswer.ts";
import type { CommandResult, FrameOf } from "./wire.ts";

/** The frames the feed layer sends itself (commands go through the caller's command port). */
export type FeedFrame = Extract<
  ClientFrame,
  { type: "unsubscribe" | "subscribe_providers" | "subscribe_projects" | "subscribe_project_clones" | "subscribe_fleet" | "subscribe_inbox" | "subscribe_usage" | "subscribe_storage_cleanup" | "query_usage" }
>;

/** The socket as the feed layer sees it. */
export interface FeedLink {
  readonly isOpen: () => boolean;
  readonly send: (frame: FeedFrame) => void;
  /** A subscription id unique on this connection, e.g. `${prefix}-${++counter}`. */
  readonly nextSubId: (prefix: string) => string;
  /** A watcher threw; the feed went on with the next one. */
  readonly onWatcherError: (label: string, error: unknown) => void;
}

/** A command body: the frame without the ids the client adds. */
export type FeedCommandBody<T extends ClientFrame["type"]> = Omit<FrameOf<ClientFrame, T>, "reqId" | "clientRequestId">;

function callWatcher<T>(link: FeedLink, label: string, cb: (value: T) => void, value: T): void {
  try {
    cb(value);
  } catch (error) {
    link.onWatcherError(label, error);
  }
}

/** Sends unsubscribe for subId while connected; returns the cleared id (null) to store back. */
export function unsubscribeFeed(link: FeedLink, subId: string | null): null {
  if (subId && link.isOpen()) link.send({ type: "unsubscribe", subId });
  return null;
}

// Projects, project clones and fleet: one subscription however many watchers, the latest feed kept and replayed.

export type ReplayedFeedKind = "projects" | "project_clones" | "fleet";
const REPLAYED_FEEDS = {
  projects: { type: "subscribe_projects", prefix: "projects" },
  project_clones: { type: "subscribe_project_clones", prefix: "project-clones" },
  fleet: { type: "subscribe_fleet", prefix: "fleet" },
} as const satisfies Record<ReplayedFeedKind, { type: FeedFrame["type"]; prefix: string }>;

export interface ReplayedFeedSlot<F> {
  readonly watchers: Set<(feed: F) => void>;
  last: F | null;
  subId: string | null;
}

export function subscribeReplayedFeed<F>(slot: ReplayedFeedSlot<F>, link: FeedLink, kind: ReplayedFeedKind): void {
  const { type, prefix } = REPLAYED_FEEDS[kind];
  const subId = (slot.subId = link.nextSubId(prefix));
  link.send({ type, subId });
}

/**
 * Adds a watcher: the first one subscribes while connected. The last feed is replayed to every later watcher, and to
 * the first one too while disconnected; the fleet replays it always (its stale snapshot stays shown until the next).
 */
export function watchReplayedFeed<F>(slot: ReplayedFeedSlot<F>, link: FeedLink, kind: ReplayedFeedKind, cb: (feed: F) => void): () => void {
  slot.watchers.add(cb);
  const first = slot.watchers.size === 1 && slot.subId === null && link.isOpen();
  if (first) subscribeReplayedFeed(slot, link, kind);
  if (slot.last !== null && (kind === "fleet" || !first)) cb(slot.last);
  return () => {
    slot.watchers.delete(cb);
    if (slot.watchers.size > 0) return;
    slot.subId = unsubscribeFeed(link, slot.subId);
  };
}

export function publishReplayedFeed<F>(slot: ReplayedFeedSlot<F>, feed: F): void {
  slot.last = feed;
  for (const cb of slot.watchers) cb(feed);
}

// Providers: list watchers and snapshot watchers share one subscription.

/**
 * The providers subscription as one snapshot per transition. generation changes with each new wire subscription, a
 * disconnect and the last watcher leaving; providers is the last list (kept across a disconnect); refusal is the
 * current subscription's refusal.
 */
export interface ProviderFeedSnapshot<P> {
  readonly generation: number;
  readonly status: "idle" | "connecting" | "live" | "disconnected" | "refused";
  readonly providers: P[] | null;
  readonly refusal: string | null;
  readonly providerHandoff: boolean;
}

export interface ProviderFeedSlot<P> {
  readonly listWatchers: Set<(providers: P[]) => void>;
  readonly stateWatchers: Set<(state: ProviderFeedSnapshot<P>) => void>;
  lastList: P[] | null;
  state: ProviderFeedSnapshot<P>;
  /** Snapshots published while watchers run (a watcher caused a transition): delivered in order after. */
  queue: ProviderFeedSnapshot<P>[] | null;
  subId: string | null;
}

export function providerSubscriberCount<P>(slot: ProviderFeedSlot<P>): number {
  return slot.listWatchers.size + slot.stateWatchers.size;
}

export function publishProviderFeed<P>(slot: ProviderFeedSlot<P>, link: FeedLink, patch: Partial<ProviderFeedSnapshot<P>>): void {
  slot.state = Object.freeze({ ...slot.state, ...patch });
  if (slot.queue) {
    slot.queue.push(slot.state);
    return;
  }
  const queue = (slot.queue = [slot.state]);
  try {
    for (let state = queue.shift(); state; state = queue.shift()) {
      for (const cb of [...slot.stateWatchers]) {
        if (slot.stateWatchers.has(cb)) callWatcher(link, "[goat2] provider feed watcher failed", cb, state);
      }
    }
  } finally {
    slot.queue = null;
  }
}

export function subscribeProviderFeed<P>(slot: ProviderFeedSlot<P>, link: FeedLink): void {
  const subId = (slot.subId = link.nextSubId("providers"));
  publishProviderFeed(slot, link, { generation: slot.state.generation + 1, status: "connecting", refusal: null });
  link.send({ type: "subscribe_providers", subId });
}

function startProviderFeed<P>(slot: ProviderFeedSlot<P>, link: FeedLink): void {
  if (link.isOpen()) subscribeProviderFeed(slot, link);
  else publishProviderFeed(slot, link, { status: "disconnected", refusal: null });
}

/** Ends the subscription once no watcher is left; the feed goes idle in a new generation, keeping its last list. */
export function releaseProviderFeed<P>(slot: ProviderFeedSlot<P>, link: FeedLink): void {
  if (providerSubscriberCount(slot) > 0) return;
  slot.subId = unsubscribeFeed(link, slot.subId);
  slot.state = { generation: slot.state.generation + 1, status: "idle", providers: slot.state.providers, refusal: null, providerHandoff: slot.state.providerHandoff ?? false };
}

/** The latest list now (to a later watcher), then every change. */
export function watchProviderList<P>(slot: ProviderFeedSlot<P>, link: FeedLink, cb: (providers: P[]) => void): () => void {
  slot.listWatchers.add(cb);
  if (providerSubscriberCount(slot) === 1) startProviderFeed(slot, link);
  else if (slot.lastList) callWatcher(link, "[goat2] providers watcher failed", cb, slot.lastList);
  return () => {
    if (slot.listWatchers.delete(cb)) releaseProviderFeed(slot, link);
  };
}

/** One immutable snapshot per transition, the current one given at once to a later watcher. */
export function watchProviderFeed<P>(slot: ProviderFeedSlot<P>, link: FeedLink, cb: (state: ProviderFeedSnapshot<P>) => void): () => void {
  slot.stateWatchers.add(cb);
  // The first subscriber's start publishes its first state; any later watcher is given the current one.
  if (providerSubscriberCount(slot) === 1) startProviderFeed(slot, link);
  else callWatcher(link, "[goat2] provider feed watcher failed", cb, slot.state);
  return () => {
    if (slot.stateWatchers.delete(cb)) releaseProviderFeed(slot, link);
  };
}

// Inbox: subscribe_inbox with acceptParts; split snapshots are folded by inboxSnapshot.ts, resyncs back off here.

export interface InboxFeedState {
  readonly loaded: boolean;
  readonly items: ReadonlyArray<DecisionItem>;
  readonly unreadable?: InboxUnreadable;
  readonly unavailable: string | null;
}

export interface InboxResyncPolicy {
  /** Resyncs in a row before the feed reports itself unavailable. */
  readonly maxAttempts: number;
  readonly backoff: BackoffPolicy;
  /** How long an open split snapshot may wait for its next part. */
  readonly partialStallMs: number;
}

export interface InboxFeedSlot<H> {
  readonly watchers: Set<(feed: InboxFeedState) => void>;
  last: InboxFeedState | null;
  subId: string | null;
  partial: InboxPartial | null;
  stallTimer: H | null;
  resyncTimer: H | null;
  resyncAttempts: number;
}

export interface InboxFeedDeps<H> {
  readonly link: FeedLink;
  readonly timers: TimerPort<H>;
  readonly policy: InboxResyncPolicy;
}

export function clearInboxResync<H>(slot: InboxFeedSlot<H>, timers: TimerPort<H>): void {
  if (slot.resyncTimer === null) return;
  timers.clearTimeout(slot.resyncTimer);
  slot.resyncTimer = null;
}

/** Drops the open split snapshot and its stall timer. */
export function clearInboxPartial<H>(slot: InboxFeedSlot<H>, timers: TimerPort<H>): void {
  if (slot.stallTimer !== null) {
    timers.clearTimeout(slot.stallTimer);
    slot.stallTimer = null;
  }
  slot.partial = null;
}

export function subscribeInboxFeed<H>(slot: InboxFeedSlot<H>, link: FeedLink, timers: TimerPort<H>): void {
  clearInboxResync(slot, timers);
  clearInboxPartial(slot, timers);
  const subId = (slot.subId = link.nextSubId("inbox"));
  link.send({ type: "subscribe_inbox", subId, acceptParts: true });
}

export function publishInboxFeed<H>(slot: InboxFeedSlot<H>, feed: InboxFeedState): void {
  slot.last = feed;
  for (const cb of [...slot.watchers]) {
    if (slot.watchers.has(cb)) cb(feed);
  }
}

/** Drops the subscription and subscribes again after a backoff; past the last attempt the feed is unavailable. */
export function scheduleInboxResync<H>(slot: InboxFeedSlot<H>, deps: InboxFeedDeps<H>, reason: string): void {
  const { link, timers, policy } = deps;
  clearInboxResync(slot, timers);
  clearInboxPartial(slot, timers);
  slot.subId = unsubscribeFeed(link, slot.subId);
  if (slot.watchers.size === 0 || !link.isOpen()) return;
  slot.resyncAttempts += 1;
  if (slot.resyncAttempts > policy.maxAttempts) {
    publishInboxFeed(slot, { loaded: false, items: [], unavailable: reason });
    return;
  }
  slot.resyncTimer = timers.setTimeout(() => {
    slot.resyncTimer = null;
    if (slot.watchers.size > 0 && link.isOpen() && slot.subId === null) subscribeInboxFeed(slot, link, timers);
  }, backoffCeilingMs(slot.resyncAttempts - 1, policy.backoff));
}

/** (Re)arms the wait for the next part of snapshotId on subId; a stall resyncs. */
export function armInboxPartialStall<H>(slot: InboxFeedSlot<H>, deps: InboxFeedDeps<H>, snapshotId: string, subId: string): void {
  const { timers, policy } = deps;
  if (slot.stallTimer !== null) timers.clearTimeout(slot.stallTimer);
  slot.stallTimer = timers.setTimeout(() => {
    slot.stallTimer = null;
    if (slot.partial !== null && slot.partial.snapshotId === snapshotId && slot.subId === subId) {
      scheduleInboxResync(slot, deps, `Timed out waiting for next inbox snapshot part for ${snapshotId}.`);
    }
  }, policy.partialStallMs);
}

/** Shared across watchers, replaying the last list; the last watcher leaving unsubscribes and forgets it. */
export function watchInboxFeed<H>(slot: InboxFeedSlot<H>, deps: InboxFeedDeps<H>, cb: (feed: InboxFeedState) => void): () => void {
  const { link, timers } = deps;
  slot.watchers.add(cb);
  if (slot.watchers.size === 1 && slot.subId === null && link.isOpen()) {
    slot.resyncAttempts = 0;
    subscribeInboxFeed(slot, link, timers);
  }
  if (slot.last !== null) cb(slot.last);
  return () => {
    slot.watchers.delete(cb);
    if (slot.watchers.size > 0) return;
    clearInboxResync(slot, timers);
    clearInboxPartial(slot, timers);
    slot.resyncAttempts = 0;
    slot.last = null;
    slot.subId = unsubscribeFeed(link, slot.subId);
  };
}

// Usage ledger: a counted subscription and query_usage refreshes answered by reqId (the caller resolves them).

export interface UsageFeedSlot<S, H> {
  watchers: number;
  subId: string | null;
  readonly pending: Map<string, UsagePendingEntry<S, H>>;
}

/** A waiting query_usage. `scoped` marks a read of another machine or the fleet: its answer goes to the
 * caller only (raw command value, or null on a refusal), never into the connected host's own ledger. */
export interface UsagePendingEntry<S, H> {
  readonly resolve: (snapshot: S | null) => void;
  readonly timer: H;
  readonly scoped?: (value: unknown) => void;
}

export function subscribeUsageLedgerFeed<S, H>(slot: UsageFeedSlot<S, H>, link: FeedLink): void {
  const subId = (slot.subId = link.nextSubId("usage"));
  link.send({ type: "subscribe_usage", subId });
}

/** Counts a watcher; the returned release runs once. */
export function watchUsageLedgerFeed<S, H>(slot: UsageFeedSlot<S, H>, link: FeedLink): () => void {
  slot.watchers += 1;
  if (slot.watchers === 1 && slot.subId === null && link.isOpen()) subscribeUsageLedgerFeed(slot, link);
  let active = true;
  return () => {
    if (!active) return;
    active = false;
    slot.watchers = Math.max(0, slot.watchers - 1);
    if (slot.watchers > 0) return;
    slot.subId = unsubscribeFeed(link, slot.subId);
  };
}

/** query_usage { refresh: true }: resolves with the answer the caller hands to its pending entry, or null on timeout or while closed. */
export function refreshUsageLedgerOnce<S, H>(
  slot: UsageFeedSlot<S, H>,
  deps: { readonly link: FeedLink; readonly timers: TimerPort<H>; readonly newId: () => string; readonly timeoutMs: number },
): Promise<S | null> {
  const { link, timers } = deps;
  if (!link.isOpen()) return Promise.resolve(null);
  const reqId = deps.newId();
  return new Promise((resolve) => {
    const timer = timers.setTimeout(() => {
      if (slot.pending.delete(reqId)) resolve(null);
    }, deps.timeoutMs);
    slot.pending.set(reqId, { resolve, timer });
    link.send({ type: "query_usage", reqId, refresh: true });
  });
}

/** Which ledger a scoped query_usage reads: one machine (over Pen 2) or the fleet merged. */
export type UsageLedgerTarget = { readonly machine: MachineRef } | { readonly fleet: true };

/** How long a scoped query_usage may take on the host: its fleet fan-out ends after 20 s (one machine after 15 s),
 * longer than the default command timeout, so a slow fleet read is not dropped as a refusal. */
export const SCOPED_USAGE_LEDGER_COMMAND_TIMEOUT_MS = 25_000;

/** query_usage with `machine` or `fleet` (send only while host_status.remoteUsageLedger is true): resolves with
 * the answer `parse` reads from the command value, or null on a refusal, a timeout or while closed. */
export function queryScopedUsageLedgerOnce<S, H, T>(
  slot: UsageFeedSlot<S, H>,
  deps: { readonly link: FeedLink; readonly timers: TimerPort<H>; readonly newId: () => string; readonly timeoutMs: number },
  target: UsageLedgerTarget,
  options: { readonly refresh?: boolean; readonly parse: (value: unknown) => T | null },
): Promise<T | null> {
  const { link, timers } = deps;
  if (!link.isOpen()) return Promise.resolve(null);
  const reqId = deps.newId();
  return new Promise((resolve) => {
    const timer = timers.setTimeout(() => {
      if (slot.pending.delete(reqId)) resolve(null);
    }, deps.timeoutMs);
    slot.pending.set(reqId, {
      resolve: () => resolve(null),
      timer,
      scoped: (value) => resolve(options.parse(value)),
    });
    link.send({
      type: "query_usage",
      reqId,
      ...(options.refresh === true ? { refresh: true } : {}),
      ...("machine" in target ? { machine: { nodeId: target.machine.nodeId, name: target.machine.name } } : { fleet: true }),
    });
  });
}

// Storage cleanup (C5-37): the feed, and a background run followed to its end.

export interface StorageCleanupFeedState {
  readonly ready: boolean;
  readonly report: StorageCleanupReport | null;
  readonly run?: StorageCleanupRun | null;
}

export const NO_STORAGE_CLEANUP_FEED: StorageCleanupFeedState = Object.freeze({ ready: false, report: null, run: null });

export interface StorageCleanupSlot {
  readonly watchers: Set<(feed: StorageCleanupFeedState) => void>;
  subId: string | null;
  feed: StorageCleanupFeedState;
  /** The feed a closed subscription falls back to. */
  readonly empty: StorageCleanupFeedState;
  /** Runs that ended, by id: a waiter finds its run's end even after the next run started. */
  readonly runEnds: Map<string, StorageCleanupRun>;
  /** The highest run number seen: runs never overlap, so a higher one means every lower run ended. */
  runHighest: number;
}

export function subscribeStorageCleanupFeed(slot: StorageCleanupSlot, link: FeedLink): void {
  const subId = (slot.subId = link.nextSubId("storage-cleanup"));
  link.send({ type: "subscribe_storage_cleanup", subId });
}

/** A closed or refused feed (or a restarted host) numbers its runs afresh: forget what this one saw. */
export function resetStorageCleanupRuns(slot: StorageCleanupSlot): void {
  slot.runEnds.clear();
  slot.runHighest = 0;
}

export function setStorageCleanupFeed(slot: StorageCleanupSlot, feed: StorageCleanupFeedState): void {
  slot.feed = feed;
  for (const cb of slot.watchers) cb(feed);
}

/** The current feed at once, then every change; the last watcher leaving closes the feed and forgets its runs. */
export function watchStorageCleanupFeed(slot: StorageCleanupSlot, link: FeedLink, cb: (feed: StorageCleanupFeedState) => void): () => void {
  slot.watchers.add(cb);
  cb(slot.feed);
  if (slot.watchers.size === 1 && link.isOpen()) subscribeStorageCleanupFeed(slot, link);
  return () => {
    slot.watchers.delete(cb);
    if (slot.watchers.size === 0 && slot.subId) {
      slot.subId = unsubscribeFeed(link, slot.subId);
      slot.feed = slot.empty;
      resetStorageCleanupRuns(slot);
    }
  };
}

/**
 * Resolves with run once the feed shows it ended (also after the next run started: the host resends the ends a
 * subscriber missed, as far back as it keeps them), or null when its end can no longer arrive: a later run shows up
 * without it, or the feed is refused or closes first.
 */
export function waitForStorageCleanupRun(slot: StorageCleanupSlot, link: FeedLink, run: StorageCleanupRun): Promise<StorageCleanupRun | null> {
  const runId = run.runId;
  if (!link.isOpen()) return Promise.resolve(null);
  const known = slot.runEnds.get(runId);
  if (known) return Promise.resolve(known);
  return new Promise((resolve) => {
    let settled = false;
    let registering = true;
    let stop: (() => void) | null = null;
    const settle = (value: StorageCleanupRun | null) => {
      if (settled) return;
      settled = true;
      resolve(value);
      if (stop) void Promise.resolve().then(stop);
    };
    const check = (feed: StorageCleanupFeedState) => {
      const ended = slot.runEnds.get(runId);
      if (ended) return settle(ended);
      if (feed.run?.runId === runId && feed.run.state !== "running") return settle(feed.run);
      // A later run without this one's end: the host no longer keeps it (or it was never sent).
      if (slot.runHighest > run.number) return settle(null);
      // Not ready with no subscription: refused, or the connection closed (both reset the feed).
      if (!feed.ready && slot.subId === null) settle(null);
    };
    stop = watchStorageCleanupFeed(slot, link, (feed) => {
      // The replay during registration comes before this watch subscribed; judge the state after it.
      if (!registering) check(feed);
    });
    registering = false;
    check(slot.feed);
    if (settled) void Promise.resolve().then(stop);
  });
}

/**
 * A background cleanup answer completed with the run's end from the feed: ok with the run and the report that run
 * made, or the run's error. A feed that closes first answers unknown_outcome, as a lost request would.
 */
export async function untilStorageCleanupRunEnds(slot: StorageCleanupSlot, link: FeedLink, result: CommandResult): Promise<CommandResult> {
  const run = result.ok ? result.value?.storageCleanupRun : undefined;
  if (!result.ok || !run) return result;
  // A joined run may already have ended (its end is in the answer): that end is the outcome.
  const ended = run.state !== "running" ? run : await waitForStorageCleanupRun(slot, link, run);
  if (ended === null) return cleanupLostResult(result.reqId);
  if (ended.error) return cleanupRunFailedResult(result.reqId, ended.error);
  // Only the report that run made (it names the run) is its report; an older or newer one is not.
  const { storageCleanupReport: _accepted, ...value } = result.value ?? {};
  const report = slot.feed.report?.runId === ended.runId ? slot.feed.report : null;
  return { ...result, value: { ...value, storageCleanupRun: ended, ...(report ? { storageCleanupReport: report } : {}) } };
}

/**
 * respond_worktree_cleanup_preview. A host with background answers (lane WC) answers once the run is accepted; an older
 * host answers a confirm after the whole run, so that request stays pending while connected.
 */
export function respondWorktreeCleanupPreviewRequest(
  input: { readonly previewId: string; readonly response: "seen" | "confirm" },
  background: boolean,
): { readonly body: FeedCommandBody<"respond_worktree_cleanup_preview">; readonly retainWhileConnected: boolean } {
  return {
    body: { type: "respond_worktree_cleanup_preview", previewId: input.previewId, response: input.response, ...(background ? { background: true } : {}) },
    retainWhileConnected: !background && input.response === "confirm",
  };
}

// Thread starts and tracked mutations: one request per identical action, refused again after an unknown outcome.

export interface StartAttempt {
  readonly fingerprint: string;
  readonly id: string;
  pending: Promise<CommandResult> | null;
}

export interface StartThreadSlot {
  attempt: StartAttempt | null;
  /** Drafts whose start may have happened, by fingerprint, with their request key. */
  readonly uncertain: Map<string, string>;
  /** Told when a start begins and ends. */
  readonly listeners: Set<() => void>;
}

/** Max uncertain start_thread fingerprints retained per client session (LRU evicted). */
export const MAX_UNCERTAIN_STARTS = 64;
/** Max uncertain mutation fingerprints retained per client session (LRU evicted; active pending entries are never evicted). */
export const MAX_UNCERTAIN_MUTATIONS = 128;

/**
 * start_thread once per draft: the same draft joins the pending start, another draft is refused while one is pending,
 * and a draft whose start had an unknown outcome is refused for good (the wire does not identify a host process, so
 * even a reconnected host with the same card epoch cannot prove it still has the in-memory reservation). refusal is
 * the caller's own precondition (e.g. context a remote machine cannot take), checked first.
 */
export function startThreadOnce<B>(
  slot: StartThreadSlot,
  body: B,
  deps: { readonly command: (body: B, clientRequestId: string) => Promise<CommandResult>; readonly newId: () => string; readonly refusal: () => string | null },
): Promise<CommandResult> {
  const refused = deps.refusal();
  if (refused) {
    return Promise.resolve(failedCommandResult(deps.newId(), { code: "failed_precondition", reason: "remote_thread_context_unsupported", message: refused, retryable: false }));
  }
  const fingerprint = JSON.stringify(body);
  const attempt = slot.attempt;
  const uncertainId = slot.uncertain.get(fingerprint);
  if (uncertainId) return Promise.resolve(uncertainStartResult(deps.newId(), uncertainId));
  if (attempt && attempt.fingerprint !== fingerprint) return Promise.resolve(pendingStartResult(deps.newId()));
  if (attempt?.pending) return attempt.pending;
  const current: StartAttempt = { fingerprint, id: deps.newId(), pending: null };
  slot.attempt = current;
  const pending = deps.command(body, current.id).then((result) => {
    current.pending = null;
    const error = result.error;
    if (error && isUnknownOutcome(result)) {
      slot.uncertain.delete(fingerprint);
      slot.uncertain.set(fingerprint, current.id);
      while (slot.uncertain.size > MAX_UNCERTAIN_STARTS) {
        const oldest = slot.uncertain.keys().next().value;
        if (oldest === undefined) break;
        slot.uncertain.delete(oldest);
      }
      result = { ...result, error: { ...error, code: "unknown_outcome", message: uncertainStartMessage(current.id), retryable: false } };
    }
    slot.attempt = null;
    for (const listener of slot.listeners) listener();
    return result;
  });
  current.pending = pending;
  for (const listener of slot.listeners) listener();
  return pending;
}

export interface MutationAttempt {
  readonly id: string;
  pending: Promise<CommandResult> | null;
  uncertain: boolean;
}

/** Identical pending mutations share one request; after an unknown outcome the same action is refused. */
export function trackedMutationOnce<B>(
  attempts: Map<string, MutationAttempt>,
  body: B,
  requestedId: string | undefined,
  deps: { readonly command: (body: B, clientRequestId: string) => Promise<CommandResult>; readonly newId: () => string },
): Promise<CommandResult> {
  const fingerprint = JSON.stringify(body);
  const attempt = attempts.get(fingerprint) ?? { id: requestedId ?? deps.newId(), pending: null, uncertain: false };
  if (attempt.pending) return attempt.pending;
  if (attempt.uncertain) {
    return Promise.resolve(uncertainMutationResult(deps.newId(), attempt.id));
  }
  attempts.set(fingerprint, attempt);
  const pending = deps.command(body, attempt.id).then((result) => {
    attempt.pending = null;
    if (isUnknownOutcome(result)) {
      attempt.uncertain = true;
      attempts.delete(fingerprint);
      attempts.set(fingerprint, attempt);
      let uncertainCount = 0;
      for (const entry of attempts.values()) {
        if (entry.uncertain && entry.pending === null) uncertainCount += 1;
      }
      if (uncertainCount > MAX_UNCERTAIN_MUTATIONS) {
        let toDrop = uncertainCount - MAX_UNCERTAIN_MUTATIONS;
        for (const [key, entry] of attempts) {
          if (toDrop <= 0) break;
          if (entry.uncertain && entry.pending === null) {
            attempts.delete(key);
            toDrop -= 1;
          }
        }
      }
    } else {
      attempts.delete(fingerprint);
    }
    return result;
  });
  attempt.pending = pending;
  return pending;
}

// open_machine status per remote machine on the current connection.

export type MachineOpenStatus =
  | { readonly status: "idle" }
  | { readonly status: "opening"; readonly machine: MachineRef }
  | { readonly status: "open"; readonly machine: MachineRef }
  | { readonly status: "error"; readonly machine: MachineRef; readonly error: CommandError };

export const IDLE_MACHINE_OPEN: MachineOpenStatus = Object.freeze({ status: "idle" });

export interface MachineOpenSlot {
  readonly states: Map<string, MachineOpenStatus>;
  /** Bumped by each open and clear: an answer to an older open is dropped. */
  readonly gens: Map<string, number>;
  readonly watchers: Map<string, Set<() => void>>;
}

function notifyMachineOpen(slot: MachineOpenSlot, nodeId: string): void {
  const watchers = slot.watchers.get(nodeId);
  if (watchers) for (const cb of [...watchers]) cb();
}

function setMachineOpen(slot: MachineOpenSlot, nodeId: string, next: MachineOpenStatus): void {
  slot.states.set(nodeId, next);
  notifyMachineOpen(slot, nodeId);
}

function bumpMachineOpen(slot: MachineOpenSlot, nodeId: string): number {
  const gen = (slot.gens.get(nodeId) ?? 0) + 1;
  slot.gens.set(nodeId, gen);
  return gen;
}

/** Runs open_machine (command) and tracks opening, then open or error, unless a later open or clear came first. */
export function openMachineTracked(slot: MachineOpenSlot, machine: MachineRef, command: () => Promise<CommandResult>): Promise<CommandResult> {
  const nodeId = machine.nodeId;
  const gen = bumpMachineOpen(slot, nodeId);
  setMachineOpen(slot, nodeId, { status: "opening", machine });
  return command().then((result) => {
    if (slot.gens.get(nodeId) !== gen) return result;
    if (result.ok) setMachineOpen(slot, nodeId, { status: "open", machine });
    else {
      const error = result.error ?? { code: "unknown_outcome", reason: "open_machine_failed", message: "Could not connect to this machine.", retryable: true };
      setMachineOpen(slot, nodeId, { status: "error", machine, error });
    }
    return result;
  });
}

export function watchMachineOpen(slot: MachineOpenSlot, nodeId: string, cb: () => void): () => void {
  let watchers = slot.watchers.get(nodeId);
  if (!watchers) {
    watchers = new Set();
    slot.watchers.set(nodeId, watchers);
  }
  watchers.add(cb);
  return () => {
    watchers.delete(cb);
    if (watchers.size === 0) slot.watchers.delete(nodeId);
  };
}

/** Forgets nodeId's state (it went back to summary interest); an open still in flight is dropped. */
export function clearMachineOpen(slot: MachineOpenSlot, nodeId: string): void {
  bumpMachineOpen(slot, nodeId);
  if (slot.states.delete(nodeId)) notifyMachineOpen(slot, nodeId);
}

/** Forgets every machine's state (the connection closed); opens in flight are dropped. */
export function resetMachineOpens(slot: MachineOpenSlot): void {
  for (const nodeId of new Set([...slot.states.keys(), ...slot.gens.keys()])) bumpMachineOpen(slot, nodeId);
  const notified = [...slot.states.keys()];
  slot.states.clear();
  for (const nodeId of notified) notifyMachineOpen(slot, nodeId);
}

// Command bodies.

export type RevertCheckpointInput =
  | { readonly threadId: ThreadId; readonly turn: number; readonly restoreFiles: boolean; readonly undo?: false }
  | { readonly threadId: ThreadId; readonly restoreFiles: boolean; readonly undo: true };

/** revert_checkpoint to a turn, or its undo. */
export function revertCheckpointCommand(input: RevertCheckpointInput): FeedCommandBody<"revert_checkpoint"> {
  return input.undo === true
    ? { type: "revert_checkpoint", threadId: input.threadId, restoreFiles: input.restoreFiles, undo: true }
    : { type: "revert_checkpoint", threadId: input.threadId, turn: input.turn, restoreFiles: input.restoreFiles };
}
