// Plane ① live heads on the client: every machine's `running` and `needs_you` threads from compact digests, so
// Web, Desktop and Mobile list them across 100+ machines with no card link open. Mirrors
// crates/goat2-mesh/src/live_heads.rs (LiveHead, LiveHeadDigest, LiveHeadDelta, LiveHeadPoke); the owning host
// computes and the hub verifies `contentHash` (SHA-256), so the client treats it as an opaque 64-hex string.

/** A head's state; `needs_you` ranks ahead of `running`. */
export type LiveHeadStatus = "needs_you" | "running";

/** One live thread as other machines see it without a card link. */
export interface LiveHead {
  readonly threadId: string;
  /** At most 48 characters. */
  readonly titleShort: string;
  readonly status: LiveHeadStatus;
  readonly providerInstanceId: string;
  readonly parentThreadId?: string | undefined;
  readonly launchedByNodeId?: string | undefined;
  readonly needsYouKind?: string | undefined;
  /** Changes when a new request opens; the request text never crosses the fleet plane. */
  readonly requestHash?: string | undefined;
  /** floor(updatedAt seconds / 30): token streaming inside a bucket never changes a head. */
  readonly activityBucket30s: number;
  readonly unreadAttention?: boolean | undefined;
}

/** A machine's whole published set (heads sorted by threadId). */
export interface LiveHeadDigest {
  readonly nodeId: string;
  readonly storeEpoch: number;
  readonly digestSeq: number;
  readonly heads: ReadonlyArray<LiveHead>;
  /** Live threads the machine's cap left out. */
  readonly overflow: number;
  readonly contentHash: string;
}

/** The change from `digestSeq - 1` to `digestSeq` within one store epoch. */
export interface LiveHeadDelta {
  readonly nodeId: string;
  readonly storeEpoch: number;
  readonly digestSeq: number;
  readonly addedOrUpdated?: ReadonlyArray<LiveHead> | undefined;
  readonly removedIds?: ReadonlyArray<string> | undefined;
  readonly overflow: number;
  readonly contentHash: string;
}

/** What a machine announces; a client pulls only when it does not hold `contentHash`. */
export interface LiveHeadPoke {
  readonly nodeId: string;
  readonly storeEpoch: number;
  readonly digestSeq: number;
  readonly contentHash: string;
}

/** Frames consumed by `applyLiveHeadsFrame`. */
export type LiveHeadsFrame =
  | { readonly type: "live_heads_digest"; readonly digest: LiveHeadDigest }
  | { readonly type: "live_heads_delta"; readonly delta: LiveHeadDelta }
  | { readonly type: "live_heads_removed"; readonly nodeId: string };

/** One machine's heads as the client holds them. */
export interface MachineLiveHeads {
  readonly storeEpoch: number;
  readonly digestSeq: number;
  readonly heads: ReadonlyMap<string, LiveHead>;
  readonly overflow: number;
  readonly contentHash: string;
  /** When the client last heard from this machine's plane (a frame or a matching poke). */
  readonly receivedAtMs: number;
}

/** Mutable reducer state across machines. */
export interface LiveHeadsState {
  readonly byNode: Map<string, MachineLiveHeads>;
}

/**
 * `applied`: state changed. `stale`: not newer than what is held (ignored). `gap`: does not follow what is held;
 * pull a full digest. `removed`: the machine was forgotten.
 */
export type LiveHeadsOutcome = "applied" | "stale" | "gap" | "removed";

/** A machine not heard from for this long is shown as stale (three 30 s pokes missed). */
export const LIVE_HEADS_STALE_AFTER_MS = 90_000;

export function createLiveHeadsState(): LiveHeadsState {
  return { byNode: new Map() };
}

function compareVersion(aEpoch: number, aSeq: number, bEpoch: number, bSeq: number): number {
  return aEpoch !== bEpoch ? aEpoch - bEpoch : aSeq - bSeq;
}

/** Applies one frame strictly in (storeEpoch, digestSeq) order. */
export function applyLiveHeadsFrame(state: LiveHeadsState, frame: LiveHeadsFrame, nowMs: number): LiveHeadsOutcome {
  if (frame.type === "live_heads_removed") {
    return state.byNode.delete(frame.nodeId) ? "removed" : "stale";
  }
  if (frame.type === "live_heads_digest") {
    const d = frame.digest;
    const cur = state.byNode.get(d.nodeId);
    if (cur !== undefined && compareVersion(d.storeEpoch, d.digestSeq, cur.storeEpoch, cur.digestSeq) <= 0) {
      return "stale";
    }
    state.byNode.set(d.nodeId, {
      storeEpoch: d.storeEpoch,
      digestSeq: d.digestSeq,
      heads: new Map(d.heads.map((h) => [h.threadId, h])),
      overflow: d.overflow,
      contentHash: d.contentHash,
      receivedAtMs: nowMs,
    });
    return "applied";
  }
  const d = frame.delta;
  const cur = state.byNode.get(d.nodeId);
  if (cur === undefined) return "gap";
  if (compareVersion(d.storeEpoch, d.digestSeq, cur.storeEpoch, cur.digestSeq) <= 0) return "stale";
  if (d.storeEpoch !== cur.storeEpoch || d.digestSeq !== cur.digestSeq + 1) return "gap";
  const heads = new Map(cur.heads);
  for (const id of d.removedIds ?? []) heads.delete(id);
  for (const h of d.addedOrUpdated ?? []) heads.set(h.threadId, h);
  state.byNode.set(d.nodeId, {
    storeEpoch: d.storeEpoch,
    digestSeq: d.digestSeq,
    heads,
    overflow: d.overflow,
    contentHash: d.contentHash,
    receivedAtMs: nowMs,
  });
  return "applied";
}

/**
 * True when the client should pull the machine's digest: unknown machine, or a poke at least as new as what is
 * held with another hash. A poke with the held hash refreshes freshness and moves the held version up to the
 * poke's (a restart with the same heads, or A -> B -> A missed), so the next delta follows on.
 */
export function liveHeadsNeedPull(state: LiveHeadsState, poke: LiveHeadPoke, nowMs: number): boolean {
  const cur = state.byNode.get(poke.nodeId);
  if (cur === undefined) return true;
  if (compareVersion(poke.storeEpoch, poke.digestSeq, cur.storeEpoch, cur.digestSeq) < 0) return false;
  if (poke.contentHash !== cur.contentHash) return true;
  state.byNode.set(poke.nodeId, {
    ...cur,
    storeEpoch: poke.storeEpoch,
    digestSeq: poke.digestSeq,
    receivedAtMs: nowMs,
  });
  return false;
}

/** `fresh` when heard from within `staleAfterMs`, `stale` when older, `unknown` when never. */
export function liveHeadsFreshness(
  state: LiveHeadsState,
  nodeId: string,
  nowMs: number,
  staleAfterMs: number = LIVE_HEADS_STALE_AFTER_MS,
): "fresh" | "stale" | "unknown" {
  const cur = state.byNode.get(nodeId);
  if (cur === undefined) return "unknown";
  return nowMs - cur.receivedAtMs <= staleAfterMs ? "fresh" : "stale";
}

/** One row of the live list. */
export interface LiveHeadRow {
  readonly nodeId: string;
  readonly head: LiveHead;
  /** The machine's plane is stale (see `liveHeadsFreshness`); show the row dimmed, never drop it. */
  readonly stale: boolean;
}

/** Options of `selectLiveHeadRows`. */
export interface LiveHeadRowsOptions {
  readonly nowMs: number;
  /** nodeId -> threadIds whose full ThreadCard a linked card stream already holds; those rows are left out. */
  readonly hydrated?: ReadonlyMap<string, ReadonlySet<string>> | undefined;
  readonly staleAfterMs?: number | undefined;
}

const STATUS_RANK: Readonly<Record<LiveHeadStatus, number>> = { needs_you: 0, running: 1 };

function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/**
 * Every held live head not already shown as a full card, ordered `needs_you` first, newest bucket first, then
 * nodeId and threadId (code-unit order): the same input always yields the same list.
 */
export function selectLiveHeadRows(state: LiveHeadsState, options: LiveHeadRowsOptions): ReadonlyArray<LiveHeadRow> {
  const staleAfterMs = options.staleAfterMs ?? LIVE_HEADS_STALE_AFTER_MS;
  const rows: LiveHeadRow[] = [];
  for (const [nodeId, machine] of state.byNode) {
    const hydrated = options.hydrated?.get(nodeId);
    const stale = options.nowMs - machine.receivedAtMs > staleAfterMs;
    for (const head of machine.heads.values()) {
      if (hydrated?.has(head.threadId) === true) continue;
      rows.push({ nodeId, head, stale });
    }
  }
  return rows.sort(
    (a, b) =>
      STATUS_RANK[a.head.status] - STATUS_RANK[b.head.status] ||
      b.head.activityBucket30s - a.head.activityBucket30s ||
      compareText(a.nodeId, b.nodeId) ||
      compareText(a.head.threadId, b.head.threadId),
  );
}

/** Per-status counts across machines, overflow included in `hidden` (live threads no machine published). */
export function liveHeadsCounts(state: LiveHeadsState): {
  readonly needsYou: number;
  readonly running: number;
  readonly hidden: number;
  readonly busyMachines: number;
} {
  let needsYou = 0;
  let running = 0;
  let hidden = 0;
  let busyMachines = 0;
  for (const machine of state.byNode.values()) {
    hidden += machine.overflow;
    if (machine.heads.size > 0 || machine.overflow > 0) busyMachines += 1;
    for (const head of machine.heads.values()) {
      if (head.status === "needs_you") needsYou += 1;
      else running += 1;
    }
  }
  return { needsYou, running, hidden, busyMachines };
}

