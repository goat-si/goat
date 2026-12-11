// Connection lifecycle shared by every client of the GOAT 2 host (web HostClient onState/onRefusal, the phone): what a
// connection state change means for the published snapshot, which subscriptions start again after a reconnect, how a
// cold start's full card sync settles, and how in-flight requests and live watches end when the connection drops.
// Pure: the platform owns the socket, the timers and the snapshot; these helpers only compute and reset what it hands in.
import type { HostFrame, ThreadCard } from "@goat2/contracts-rs";
import type { CommandResult } from "./wire.ts";

export type HostConnectionState = "connecting" | "open" | "closed";
/** The host refused this device (P1-01.5): its token is wrong or the device lost its permission. */
export type HostAccessRefusal = "authentication" | "permission";

/** A refusal read back from storage or the wire, or null for anything else. */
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
  /** True once the connection has opened in this session (a cold offline start reads differently from a drop). */
  readonly everConnected: boolean;
  /** Unexpected drops of an open connection; an intended close() does not count. */
  readonly disconnectCount: number;
  /** The client's close() flag after this change: connecting or open again clears it. */
  readonly intentionallyClosed: boolean;
  /** The state differs from the previous one (connection listeners hear it). */
  readonly changed: boolean;
  /** An open connection ended (or started over): per-connection state such as browser owners is stale. */
  readonly leftOpen: boolean;
  /** A refused device was accepted: the remembered refusal is cleared. */
  readonly acceptsDevice: boolean;
}

/** What the snapshot says after the transport reports `next`. `intentionallyClosed` is the client's close() flag. */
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

/**
 * The cursorless subscribe_cards of a cold start (see foldFullSyncFrame): the ids of the cards and bots the host sent,
 * so the cached ones it did not send can be dropped when it catches up.
 */
export interface FullSyncTracker {
  readonly subId: string;
  readonly cards: Set<string>;
  readonly bots: Set<string>;
}

/**
 * The cards subscription after a (re)connect: from the kept cursor, or, when the shown cards come from the last
 * session's cache or no cursor is kept, from the start with a full sync tracker.
 */
export function startCardsSubscription<Cursor>(subId: string, fromCache: boolean, cardCursor: Cursor | null): { after: Cursor | null; fullSync: FullSyncTracker | null } {
  const after = fromCache ? null : cardCursor;
  return { after, fullSync: after === null ? { subId, cards: new Set(), bots: new Set() } : null };
}

/** The thread view fields a (re)subscription resets. */
export interface ResubscribableThreadView {
  readonly threadId: string;
  readonly subId: string | null;
  readonly caughtUp: boolean;
  readonly pageReqId: string | null;
  readonly subscriptionError?: string | null;
  readonly subscriptionErrorCode?: string | null;
  /** Folded-turn pages in flight (Perf-R6a): a dropped connection loses their answers. */
  readonly foldPages?: unknown;
}

/**
 * Every watched thread gets a fresh subId (frames of the old subscription become stale), is no longer caught up and
 * loses its page requests (folded-turn pages too) and subscription error; a watched thread without a view gets
 * `emptyView`. Other views keep their object.
 */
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

/** A new map holding `revise`'s answer for each view, or null when it returned every view unchanged. */
export function reviseThreadViews<V>(threads: Readonly<Record<string, V>>, revise: (view: V, threadId: string) => V): Record<string, V> | null {
  let next: Record<string, V> | null = null;
  for (const [threadId, view] of Object.entries(threads)) {
    const revised = revise(view, threadId);
    if (revised !== view) (next ??= { ...threads })[threadId] = revised;
  }
  return next;
}

/**
 * A remote thread's subscribe waits (with `waitingMarker` as its subscriptionError) until its card names the machine.
 * Subscribes each watched view that waited and whose card now names one; null when none did.
 */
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

/**
 * Folds one frame of the cursorless cards subscription into `full` (the caller records each card_changed id). A
 * machine-scoped cards_reset forgets that machine's cards, a full one forgets everything. At cards_caught_up the host's
 * answer is complete: returns the cards and bots it sent (the same maps when it sent all of them), dropping the cached
 * ones it did not. Null for every other frame.
 */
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

/**
 * The answer to a command the host never answered because the connection dropped. A read can simply be tried again; a
 * write may have completed, so its outcome is unknown.
 */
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

/** Answers every pending command with disconnectedCommandResult and empties both maps. */
export function failPendingCommands(pending: Map<string, (result: CommandResult) => void>, readOnly: Set<string>): void {
  for (const [reqId, resolve] of pending) resolve(disconnectedCommandResult(reqId, readOnly.delete(reqId)));
  pending.clear();
  readOnly.clear();
}

/** Clears each waiter's timer, settles it (resolve with nothing, or reject with LOST_BEFORE_ANSWER) and empties the map. */
export function settlePendingWaiters<T, W extends { readonly timer?: T }>(waiters: Map<string, W>, clearTimer: (timer: T) => void, settle: (waiter: W) => void): void {
  for (const waiter of waiters.values()) {
    if (waiter.timer !== undefined) clearTimer(waiter.timer);
    settle(waiter);
  }
  waiters.clear();
}

/** A dropped connection ends every live watch's subscription; the watch itself stays and subscribes again on open. */
export function detachWatches<W extends { subId: string | null }>(subs: { clear(): void }, watches: Iterable<W>, onDetach?: (watch: W) => void): void {
  subs.clear();
  for (const watch of watches) {
    watch.subId = null;
    onDetach?.(watch);
  }
}

export interface RemotePanelSupport {
  /** The connected host serves panels (terminal, workspace, git) of threads on other machines. */
  readonly remotePanels: boolean;
  /** What the host said about it: false refuses deferred remote watches, null/undefined keeps them waiting. */
  readonly remotePanelsSupported: boolean | null | undefined;
}

/**
 * Remote panel watches opened before the host said whether it serves remote panels wait unsubscribed. Once it does,
 * each one subscribes; once it says it cannot, each one is refused for its machine. Local and subscribed watches are left
 * alone.
 */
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
