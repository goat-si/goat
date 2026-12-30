import type { HostFrame, ThreadCard } from "@goat2/contracts-rs";
import type { CommandResult } from "./wire.ts";

export type HostConnectionState = "connecting" | "open" | "closed";
export type HostAccessRefusal = "authentication" | "permission";

export function parseAccessRefusal(value: unknown): HostAccessRefusal | null {
  return value === "authentication" || value === "permission" ? value : null;
}

export interface ConnectionSnapshotFields {
  readonly connection: HostConnectionState;
  readonly everConnected?: boolean;
  readonly disconnectCount?: number;
  readonly accessRefused?: HostAccessRefusal | null;
}

export interface ConnectionTransition {
  readonly connection: HostConnectionState;
  readonly everConnected: boolean;
  readonly disconnectCount: number;
  readonly intentionallyClosed: boolean;
  readonly changed: boolean;
  readonly leftOpen: boolean;
  readonly acceptsDevice: boolean;
}

export function connectionTransition(prev: ConnectionSnapshotFields, next: HostConnectionState, intentionallyClosed: boolean): ConnectionTransition {
  const closedOnPurpose = next === "closed" ? intentionallyClosed : false;
  const dropped = next === "closed" && prev.connection === "open" && !closedOnPurpose;
  return {
    connection: next,
    everConnected: prev.everConnected === true || next === "open",
    disconnectCount: (prev.disconnectCount ?? 0) + (dropped ? 1 : 0),
    intentionallyClosed: closedOnPurpose,
    changed: next !== prev.connection,
    leftOpen: prev.connection === "open" && next !== "open",
    acceptsDevice: next === "open" && Boolean(prev.accessRefused),
  };
}

/** Tracks ids sent during a cursorless card sync so unmentioned cached entries can be pruned at catch-up. */
export interface FullSyncTracker {
  readonly subId: string;
  readonly cards: Set<string>;
  readonly bots: Set<string>;
}

export function startCardsSubscription<Cursor>(subId: string, fromCache: boolean, cardCursor: Cursor | null): { after: Cursor | null; fullSync: FullSyncTracker | null } {
  const after = fromCache ? null : cardCursor;
  return { after, fullSync: after === null ? { subId, cards: new Set(), bots: new Set() } : null };
}

export interface ResubscribableThreadView {
  readonly threadId: string;
  readonly subId: string | null;
  readonly caughtUp: boolean;
  readonly pageReqId: string | null;
  readonly subscriptionError?: string | null;
  readonly subscriptionErrorCode?: string | null;
  readonly foldPages?: unknown;
}

export function freshThreadSubscriptions<V extends ResubscribableThreadView>(
  threads: Readonly<Record<string, V>>,
  watched: Iterable<string>,
  emptyView: (threadId: string) => V,
  nextSubId: () => string,
): Record<string, V> {
  const next: Record<string, V> = { ...threads };
  for (const threadId of watched) {
    const prev = next[threadId] ?? emptyView(threadId);
    const fresh: V = { ...prev, subId: nextSubId(), caughtUp: false, pageReqId: null, subscriptionError: null, subscriptionErrorCode: null };
    if (fresh.foldPages !== undefined) delete (fresh as { foldPages?: unknown }).foldPages;
    next[threadId] = fresh;
  }
  return next;
}

export function reviseThreadViews<V>(threads: Readonly<Record<string, V>>, revise: (view: V, threadId: string) => V): Record<string, V> | null {
  let next: Record<string, V> | null = null;
  for (const [threadId, view] of Object.entries(threads)) {
    const revised = revise(view, threadId);
    if (revised !== view) (next ??= { ...threads })[threadId] = revised;
  }
  return next;
}

export function resumeViewsAwaitingMachine<V extends ResubscribableThreadView>(
  threads: Readonly<Record<string, V>>,
  cards: Readonly<Record<string, Pick<ThreadCard, "machine"> | undefined>>,
  isWatched: (threadId: string) => boolean,
  waitingMarker: string,
  subscribe: (view: V) => V,
): Record<string, V> | null {
  return reviseThreadViews(threads, (view, threadId) =>
    view.subscriptionError === waitingMarker && view.subId && isWatched(threadId) && cards[threadId]?.machine
      ? subscribe({ ...view, subscriptionError: null, subscriptionErrorCode: null })
      : view,
  );
}

/** Folds cursorless full-sync frames; returns pruned maps at cards_caught_up, or null otherwise. */
export function foldFullSyncFrame<C extends Pick<ThreadCard, "machine">, B>(
  full: FullSyncTracker,
  frame: HostFrame,
  cards: Record<string, C>,
  bots: Record<string, B>,
): { cards: Record<string, C>; bots: Record<string, B> } | null {
  if (!("subId" in frame) || frame.subId !== full.subId) return null;
  switch (frame.type) {
    case "bot_changed":
      full.bots.add(frame.bot.botId);
      return null;
    case "cards_reset":
      if (frame.machine) {
        const nodeId = frame.machine.nodeId;
        for (const id of full.cards) if (cards[id]?.machine?.nodeId === nodeId) full.cards.delete(id);
        return null;
      }
      full.cards.clear();
      full.bots.clear();
      return null;
    case "cards_caught_up":
      return { cards: keepSeen(cards, full.cards), bots: keepSeen(bots, full.bots) };
    default:
      return null;
  }
}

function keepSeen<T>(map: Record<string, T>, seen: ReadonlySet<string>): Record<string, T> {
  let dropped = false;
  for (const id in map) if (!seen.has(id)) { dropped = true; break; }
  if (!dropped) return map;
  const kept: Record<string, T> = {};
  for (const id in map) if (seen.has(id)) kept[id] = map[id] as T;
  return kept;
}

export const LOST_BEFORE_ANSWER = "Lost the connection to the host before it answered.";

/** Reads become retryable `unavailable`; writes become non-retryable `unknown_outcome`. */
export function disconnectedCommandResult(reqId: string, readOnly: boolean): CommandResult {
  return {
    type: "command_result",
    reqId,
    ok: false,
    error: readOnly
      ? { code: "unavailable", reason: "disconnected", message: LOST_BEFORE_ANSWER, retryable: true }
      : { code: "unknown_outcome", reason: "disconnected", message: "Lost the connection before the host answered. The action may have completed; check its state before trying again.", retryable: false },
  };
}

export function failPendingCommands(pending: Map<string, (result: CommandResult) => void>, readOnly: Set<string>): void {
  for (const [reqId, resolve] of pending) resolve(disconnectedCommandResult(reqId, readOnly.delete(reqId)));
  pending.clear();
  readOnly.clear();
}

export function settlePendingWaiters<T, W extends { readonly timer?: T }>(waiters: Map<string, W>, clearTimer: (timer: T) => void, settle: (waiter: W) => void): void {
  for (const waiter of waiters.values()) {
    if (waiter.timer !== undefined) clearTimer(waiter.timer);
    settle(waiter);
  }
  waiters.clear();
}

export function detachWatches<W extends { subId: string | null }>(subs: { clear(): void }, watches: Iterable<W>, onDetach?: (watch: W) => void): void {
  subs.clear();
  for (const watch of watches) {
    watch.subId = null;
    onDetach?.(watch);
  }
}

export interface RemotePanelSupport {
  readonly remotePanels: boolean;
  readonly remotePanelsSupported: boolean | null | undefined;
}

export function syncDeferredPanelWatches<W extends { readonly subId: string | null }, M>(
  watches: Iterable<W>,
  support: RemotePanelSupport,
  machineOf: (watch: W) => M | null | undefined,
  subscribe: (watch: W) => void,
  refuse: (watch: W, machine: M) => void,
): void {
  for (const watch of watches) {
    if (watch.subId !== null) continue;
    const machine = machineOf(watch);
    if (!machine) continue;
    if (support.remotePanels) subscribe(watch);
    else if (support.remotePanelsSupported === false) refuse(watch, machine);
  }
}
