import type { ClientFrame, CommandError, DecisionItem, InboxUnreadable, MachineRef, StorageCleanupReport, StorageCleanupRun, ThreadId } from "@goat2/contracts-rs";
import { backoffCeilingMs, type BackoffPolicy } from "./backoff.ts";
import type { InboxPartial } from "./inboxSnapshot.ts";
import type { TimerPort } from "./ports.ts";
import { cleanupLostResult, cleanupRunFailedResult, failedCommandResult, isUnknownOutcome, pendingStartResult, uncertainMutationResult, uncertainStartMessage, uncertainStartResult } from "./commandAnswer.ts";
import type { CommandResult, FrameOf } from "./wire.ts";

export type FeedFrame = Extract<
  ClientFrame,
  { type: "unsubscribe" | "subscribe_providers" | "subscribe_projects" | "subscribe_project_clones" | "subscribe_fleet" | "subscribe_inbox" | "subscribe_usage" | "subscribe_storage_cleanup" | "query_usage" }
>;

export interface FeedLink {
  readonly isOpen: () => boolean;
  readonly send: (frame: FeedFrame) => void;
  readonly nextSubId: (prefix: string) => string;
  readonly onWatcherError: (label: string, error: unknown) => void;
}

export type FeedCommandBody<T extends ClientFrame["type"]> = Omit<FrameOf<ClientFrame, T>, "reqId" | "clientRequestId">;

function callWatcher<T>(link: FeedLink, label: string, cb: (value: T) => void, value: T): void {
  try {
    cb(value);
  } catch (error) {
    link.onWatcherError(label, error);
  }
}

export function unsubscribeFeed(link: FeedLink, subId: string | null): null {
  if (subId && link.isOpen()) link.send({ type: "unsubscribe", subId });
  return null;
}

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
  /** Queues re-entrant transitions triggered while delivering to watchers. */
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

export function releaseProviderFeed<P>(slot: ProviderFeedSlot<P>, link: FeedLink): void {
  if (providerSubscriberCount(slot) > 0) return;
  slot.subId = unsubscribeFeed(link, slot.subId);
  slot.state = { generation: slot.state.generation + 1, status: "idle", providers: slot.state.providers, refusal: null, providerHandoff: slot.state.providerHandoff ?? false };
}

export function watchProviderList<P>(slot: ProviderFeedSlot<P>, link: FeedLink, cb: (providers: P[]) => void): () => void {
  slot.listWatchers.add(cb);
  if (providerSubscriberCount(slot) === 1) startProviderFeed(slot, link);
  else if (slot.lastList) callWatcher(link, "[goat2] providers watcher failed", cb, slot.lastList);
  return () => {
    if (slot.listWatchers.delete(cb)) releaseProviderFeed(slot, link);
  };
}

export function watchProviderFeed<P>(slot: ProviderFeedSlot<P>, link: FeedLink, cb: (state: ProviderFeedSnapshot<P>) => void): () => void {
  slot.stateWatchers.add(cb);
  if (providerSubscriberCount(slot) === 1) startProviderFeed(slot, link);
  else callWatcher(link, "[goat2] provider feed watcher failed", cb, slot.state);
  return () => {
    if (slot.stateWatchers.delete(cb)) releaseProviderFeed(slot, link);
  };
}

export interface InboxFeedState {
  readonly loaded: boolean;
  readonly items: ReadonlyArray<DecisionItem>;
  readonly unreadable?: InboxUnreadable;
  readonly unavailable: string | null;
}

export interface InboxResyncPolicy {
  readonly maxAttempts: number;
  readonly backoff: BackoffPolicy;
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

export interface UsageFeedSlot<S, H> {
  watchers: number;
  subId: string | null;
  readonly pending: Map<string, UsagePendingEntry<S, H>>;
}

export interface UsagePendingEntry<S, H> {
  readonly resolve: (snapshot: S | null) => void;
  readonly timer: H;
  /** Routes scoped (remote/fleet) query results to the caller instead of the local ledger. */
  readonly scoped?: (value: unknown) => void;
}

export function subscribeUsageLedgerFeed<S, H>(slot: UsageFeedSlot<S, H>, link: FeedLink): void {
  const subId = (slot.subId = link.nextSubId("usage"));
  link.send({ type: "subscribe_usage", subId });
}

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

export type UsageLedgerTarget = { readonly machine: MachineRef } | { readonly fleet: true };

/** Exceeds the host's 20 s fleet fan-out ceiling so slow fleet reads are not dropped early. */
export const SCOPED_USAGE_LEDGER_COMMAND_TIMEOUT_MS = 25_000;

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
  readonly empty: StorageCleanupFeedState;
  readonly runEnds: Map<string, StorageCleanupRun>;
  /** Highest run number seen; runs never overlap, so a higher number implies lower runs ended. */
  runHighest: number;
}

export function subscribeStorageCleanupFeed(slot: StorageCleanupSlot, link: FeedLink): void {
  const subId = (slot.subId = link.nextSubId("storage-cleanup"));
  link.send({ type: "subscribe_storage_cleanup", subId });
}

export function resetStorageCleanupRuns(slot: StorageCleanupSlot): void {
  slot.runEnds.clear();
  slot.runHighest = 0;
}

export function setStorageCleanupFeed(slot: StorageCleanupSlot, feed: StorageCleanupFeedState): void {
  slot.feed = feed;
  for (const cb of slot.watchers) cb(feed);
}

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
      if (slot.runHighest > run.number) return settle(null);
      if (!feed.ready && slot.subId === null) settle(null);
    };
    stop = watchStorageCleanupFeed(slot, link, (feed) => {
      // Ignore the synchronous replay during registration; evaluate once subscribed.
      if (!registering) check(feed);
    });
    registering = false;
    check(slot.feed);
    if (settled) void Promise.resolve().then(stop);
  });
}

export async function untilStorageCleanupRunEnds(slot: StorageCleanupSlot, link: FeedLink, result: CommandResult): Promise<CommandResult> {
  const run = result.ok ? result.value?.storageCleanupRun : undefined;
  if (!result.ok || !run) return result;
  const ended = run.state !== "running" ? run : await waitForStorageCleanupRun(slot, link, run);
  if (ended === null) return cleanupLostResult(result.reqId);
  if (ended.error) return cleanupRunFailedResult(result.reqId, ended.error);
  const { storageCleanupReport: _accepted, ...value } = result.value ?? {};
  const report = slot.feed.report?.runId === ended.runId ? slot.feed.report : null;
  return { ...result, value: { ...value, storageCleanupRun: ended, ...(report ? { storageCleanupReport: report } : {}) } };
}

export function respondWorktreeCleanupPreviewRequest(
  input: { readonly previewId: string; readonly response: "seen" | "confirm" },
  background: boolean,
): { readonly body: FeedCommandBody<"respond_worktree_cleanup_preview">; readonly retainWhileConnected: boolean } {
  return {
    body: { type: "respond_worktree_cleanup_preview", previewId: input.previewId, response: input.response, ...(background ? { background: true } : {}) },
    retainWhileConnected: !background && input.response === "confirm",
  };
}

export interface StartAttempt {
  readonly fingerprint: string;
  readonly id: string;
  pending: Promise<CommandResult> | null;
}

export interface StartThreadSlot {
  attempt: StartAttempt | null;
  readonly uncertain: Map<string, string>;
  readonly listeners: Set<() => void>;
}

export const MAX_UNCERTAIN_STARTS = 64;
export const MAX_UNCERTAIN_MUTATIONS = 128;

/**
 * Single-flight start_thread per draft; uncertain drafts are permanently refused because
 * reconnects cannot prove the host still holds the in-memory reservation.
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

export type MachineOpenStatus =
  | { readonly status: "idle" }
  | { readonly status: "opening"; readonly machine: MachineRef }
  | { readonly status: "open"; readonly machine: MachineRef }
  | { readonly status: "error"; readonly machine: MachineRef; readonly error: CommandError };

export const IDLE_MACHINE_OPEN: MachineOpenStatus = Object.freeze({ status: "idle" });

export interface MachineOpenSlot {
  readonly states: Map<string, MachineOpenStatus>;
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

export function clearMachineOpen(slot: MachineOpenSlot, nodeId: string): void {
  bumpMachineOpen(slot, nodeId);
  if (slot.states.delete(nodeId)) notifyMachineOpen(slot, nodeId);
}

export function resetMachineOpens(slot: MachineOpenSlot): void {
  for (const nodeId of new Set([...slot.states.keys(), ...slot.gens.keys()])) bumpMachineOpen(slot, nodeId);
  const notified = [...slot.states.keys()];
  slot.states.clear();
  for (const nodeId of notified) notifyMachineOpen(slot, nodeId);
}

export type RevertCheckpointInput =
  | { readonly threadId: ThreadId; readonly turn: number; readonly restoreFiles: boolean; readonly undo?: false }
  | { readonly threadId: ThreadId; readonly restoreFiles: boolean; readonly undo: true };

export function revertCheckpointCommand(input: RevertCheckpointInput): FeedCommandBody<"revert_checkpoint"> {
  return input.undo === true
    ? { type: "revert_checkpoint", threadId: input.threadId, restoreFiles: input.restoreFiles, undo: true }
    : { type: "revert_checkpoint", threadId: input.threadId, turn: input.turn, restoreFiles: input.restoreFiles };
}
