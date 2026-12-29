// Mirrors crates/goat2-mesh/src/live_heads.rs; contentHash is host-computed/hub-verified and opaque on the client.

export type LiveHeadStatus = "needs_you" | "running";

export interface LiveHead {
  readonly threadId: string;
  readonly titleShort: string;
  readonly status: LiveHeadStatus;
  readonly providerInstanceId: string;
  readonly parentThreadId?: string | undefined;
  readonly launchedByNodeId?: string | undefined;
  readonly needsYouKind?: string | undefined;
  readonly requestHash?: string | undefined;
  readonly activityBucket30s: number;
  readonly unreadAttention?: boolean | undefined;
}

export interface LiveHeadDigest {
  readonly nodeId: string;
  readonly storeEpoch: number;
  readonly digestSeq: number;
  readonly heads: ReadonlyArray<LiveHead>;
  readonly overflow: number;
  readonly contentHash: string;
}

export interface LiveHeadDelta {
  readonly nodeId: string;
  readonly storeEpoch: number;
  readonly digestSeq: number;
  readonly addedOrUpdated?: ReadonlyArray<LiveHead> | undefined;
  readonly removedIds?: ReadonlyArray<string> | undefined;
  readonly overflow: number;
  readonly contentHash: string;
}

export interface LiveHeadPoke {
  readonly nodeId: string;
  readonly storeEpoch: number;
  readonly digestSeq: number;
  readonly contentHash: string;
}

export type LiveHeadsFrame =
  | { readonly type: "live_heads_digest"; readonly digest: LiveHeadDigest }
  | { readonly type: "live_heads_delta"; readonly delta: LiveHeadDelta }
  | { readonly type: "live_heads_removed"; readonly nodeId: string };

export interface MachineLiveHeads {
  readonly storeEpoch: number;
  readonly digestSeq: number;
  readonly heads: ReadonlyMap<string, LiveHead>;
  readonly overflow: number;
  readonly contentHash: string;
  readonly receivedAtMs: number;
}

export interface LiveHeadsState {
  readonly byNode: Map<string, MachineLiveHeads>;
}

export type LiveHeadsOutcome = "applied" | "stale" | "gap" | "removed";

export const LIVE_HEADS_STALE_AFTER_MS = 90_000;

export function createLiveHeadsState(): LiveHeadsState {
  return { byNode: new Map() };
}

function compareVersion(aEpoch: number, aSeq: number, bEpoch: number, bSeq: number): number {
  return aEpoch !== bEpoch ? aEpoch - bEpoch : aSeq - bSeq;
}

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

// Matching hash refreshes freshness and advances version so subsequent deltas follow on without a pull.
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

export interface LiveHeadRow {
  readonly nodeId: string;
  readonly head: LiveHead;
  readonly stale: boolean;
}

export interface LiveHeadRowsOptions {
  readonly nowMs: number;
  readonly hydrated?: ReadonlyMap<string, ReadonlySet<string>> | undefined;
  readonly staleAfterMs?: number | undefined;
}

const STATUS_RANK: Readonly<Record<LiveHeadStatus, number>> = { needs_you: 0, running: 1 };

function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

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

