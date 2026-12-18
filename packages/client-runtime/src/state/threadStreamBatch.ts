import type {
  OrchestrationV2ResolvedThreadStreamItem,
  OrchestrationV2ThreadProjection,
  OrchestrationV2TurnItem,
} from "@goat2/contracts";
import { boundedSnapshotProjection } from "@goat2/shared/orchestrationV2BoundedSnapshot";
import * as Option from "effect/Option";

import { applyOrchestrationV2ProjectionEvent } from "./orchestrationV2Projection.ts";
import { EMPTY_THREAD_HISTORY_META, type ThreadHistoryMeta } from "./threadHistoryMerge.ts";
import type { EnvironmentThreadState } from "./threadState.ts";

export type ThreadStreamEventItem = Extract<
  OrchestrationV2ResolvedThreadStreamItem,
  { readonly kind: "event" }
>;
type ThreadStreamSnapshotItem = Extract<
  OrchestrationV2ResolvedThreadStreamItem,
  { readonly kind: "snapshot" }
>;

export type PreparedThreadStreamItem =
  | {
      readonly kind: "snapshot";
      readonly item: ThreadStreamSnapshotItem;
      readonly projection: OrchestrationV2ThreadProjection;
      readonly history: ThreadHistoryMeta;
    }
  | { readonly kind: "synchronized" }
  | { readonly kind: "event"; readonly item: ThreadStreamEventItem; readonly sequence: number }
  | { readonly kind: "unknown-event"; readonly eventType: string; readonly sequence: number };

export interface PreparedThreadStreamBatch {
  readonly items: ReadonlyArray<PreparedThreadStreamItem>;
  readonly sequence: number;
  readonly sequenceChanged: boolean;
  readonly sawSynchronized: boolean;
  readonly sawSnapshot: boolean;
}

export type ThreadStreamBatchFoldResult =
  | { readonly _tag: "noop" }
  | { readonly _tag: "delete" }
  | {
      readonly _tag: "applied";
      readonly dataChanged: boolean;
      readonly projection: OrchestrationV2ThreadProjection | null;
      readonly history: ThreadHistoryMeta;
    };

/** Overlay frames/markers are ephemeral and do not advance the durable stream cursor. */
export function isDurableThreadStreamItem(item: OrchestrationV2ResolvedThreadStreamItem): boolean {
  return (
    item.kind === "synchronized" ||
    item.kind === "snapshot" ||
    item.kind === "event" ||
    item.kind === "unknown-event"
  );
}

export function completesThreadCatchUp(
  items: ReadonlyArray<OrchestrationV2ResolvedThreadStreamItem>,
): boolean {
  return items.some(
    (item) =>
      item.kind === "synchronized" ||
      (item.kind === "event" && item.event.type === "thread.deleted"),
  );
}

/**
 * On a cold open with a socket snapshot before `synchronized` arrives, splits the batch at
 * the latest snapshot so the thread renders and history pagination can proceed immediately,
 * while trailing replay events remain buffered until `synchronized`.
 */
export function splitColdSnapshotCatchUp(
  buffered: ReadonlyArray<OrchestrationV2ResolvedThreadStreamItem>,
  incoming: ReadonlyArray<OrchestrationV2ResolvedThreadStreamItem>,
):
  | {
      readonly immediate: ReadonlyArray<OrchestrationV2ResolvedThreadStreamItem>;
      readonly remaining: OrchestrationV2ResolvedThreadStreamItem[];
    }
  | undefined {
  for (let index = incoming.length - 1; index >= 0; index -= 1) {
    if (incoming[index]?.kind === "snapshot") {
      const prefix = incoming.slice(0, index + 1);
      return {
        immediate: buffered.length > 0 ? [...buffered, ...prefix] : prefix,
        remaining: incoming.slice(index + 1),
      };
    }
  }
  return undefined;
}

function isCoalescableTurnItemPayload(payload: OrchestrationV2TurnItem): boolean {
  return (
    payload.type === "assistant_message" ||
    payload.type === "reasoning" ||
    payload.type === "proposed_plan" ||
    payload.type === "command_execution" ||
    payload.type === "file_change"
  );
}

function isCoalescablePreparedDelta(
  entry: PreparedThreadStreamItem,
): entry is Extract<PreparedThreadStreamItem, { readonly kind: "event" }> {
  if (entry.kind !== "event") return false;
  const event = entry.item.event;
  if (event.type === "message.updated") return true;
  if (event.type === "turn-item.updated") {
    return isCoalescableTurnItemPayload(event.payload);
  }
  return false;
}

function canSupersedeTurnItem(
  earlier: OrchestrationV2TurnItem,
  later: OrchestrationV2TurnItem,
): boolean {
  if (
    earlier.type !== later.type ||
    earlier.ordinal !== later.ordinal ||
    earlier.runId !== later.runId
  ) {
    return false;
  }
  if (
    (earlier.nativeItemRef?.driver ?? null) !== (later.nativeItemRef?.driver ?? null) ||
    (earlier.nativeItemRef?.nativeId ?? null) !== (later.nativeItemRef?.nativeId ?? null)
  ) {
    return false;
  }
  // applyOrchestrationV2ProjectionEvent always preserves the first seen deferredWork metadata on
  // an item across subsequent updates, so never drop an earlier event that carries deferredWork.
  if (earlier.deferredWork !== undefined) {
    return false;
  }
  return true;
}

/**
 * Coalesces redundant streaming deltas within each contiguous single-message / single-turn-item
 * segment (broken by snapshots, `synchronized`, unknown events, non-delta lifecycle events, or a
 * second distinct message ID or turn-item ID).
 *
 * Bounding each segment to at most one message ID and at most one turn-item ID guarantees:
 * - first-insert ordering across distinct messages or turn items is never reordered;
 * - partial-timeline watermarks cannot be advanced by another item before a new item's first insert;
 * - the trailing event's `sequence` and `occurredAt` are preserved;
 * - any `message.updated` needed to restore a kept `textOmitted: true` `turn-item.updated` is kept.
 */
function coalescePreparedStreamItems(
  items: ReadonlyArray<PreparedThreadStreamItem>,
): ReadonlyArray<PreparedThreadStreamItem> {
  if (items.length <= 1) return items;

  let keep: Uint8Array | undefined;
  let droppedAny = false;
  let index = 0;

  while (index < items.length) {
    const first = items[index]!;
    if (!isCoalescablePreparedDelta(first)) {
      index += 1;
      continue;
    }

    const runStart = index;
    let activeMessageKey: string | null = null;
    let activeTurnItemKey: string | null = null;
    if (first.item.event.type === "message.updated") {
      activeMessageKey = `${first.item.event.threadId}\u0000${first.item.event.payload.id}`;
    } else if (first.item.event.type === "turn-item.updated") {
      activeTurnItemKey = `${first.item.event.threadId}\u0000${first.item.event.payload.id}`;
    }
    index += 1;

    while (index < items.length) {
      const candidate = items[index]!;
      if (!isCoalescablePreparedDelta(candidate)) break;
      const event = candidate.item.event;
      if (event.type === "message.updated") {
        const key = `${event.threadId}\u0000${event.payload.id}`;
        if (activeMessageKey === null) {
          activeMessageKey = key;
        } else if (activeMessageKey !== key) {
          break;
        }
      } else if (event.type === "turn-item.updated") {
        const key = `${event.threadId}\u0000${event.payload.id}`;
        if (activeTurnItemKey === null) {
          activeTurnItemKey = key;
        } else if (activeTurnItemKey !== key) {
          break;
        }
      }
      index += 1;
    }

    const runEnd = index;
    if (runEnd - runStart <= 1) continue;

    let keptTurnItem: OrchestrationV2TurnItem | undefined;
    let seenMessage = false;
    let pinnedMessageKey: string | null = null;

    for (let cursor = runEnd - 1; cursor >= runStart; cursor -= 1) {
      const entry = items[cursor] as Extract<PreparedThreadStreamItem, { readonly kind: "event" }>;
      const event = entry.item.event;
      if (event.type === "turn-item.updated") {
        const payload = event.payload;
        if (keptTurnItem !== undefined && canSupersedeTurnItem(payload, keptTurnItem)) {
          keep ??= new Uint8Array(items.length).fill(1);
          keep[cursor] = 0;
          droppedAny = true;
          continue;
        }
        keptTurnItem = payload;
        if (payload.type === "assistant_message" && payload.textOmitted === true) {
          pinnedMessageKey = `${event.threadId}\u0000${payload.messageId}`;
        }
      } else if (event.type === "message.updated") {
        const messageKey = `${event.threadId}\u0000${event.payload.id}`;
        if (seenMessage && pinnedMessageKey !== messageKey) {
          keep ??= new Uint8Array(items.length).fill(1);
          keep[cursor] = 0;
          droppedAny = true;
          continue;
        }
        seenMessage = true;
        if (pinnedMessageKey === messageKey) pinnedMessageKey = null;
      }
    }
  }

  if (!droppedAny || keep === undefined) return items;
  const coalesced: PreparedThreadStreamItem[] = [];
  for (let i = 0; i < items.length; i += 1) {
    if (keep[i] === 1) coalesced.push(items[i]!);
  }
  return coalesced;
}

export function prepareThreadStreamBatch(
  items: ReadonlyArray<OrchestrationV2ResolvedThreadStreamItem>,
  appliedSequence: number,
): PreparedThreadStreamBatch {
  let sequence = appliedSequence;
  let sequenceChanged = false;
  let sawSynchronized = false;
  let sawSnapshot = false;
  const prepared: PreparedThreadStreamItem[] = [];
  for (const item of items) {
    if (item.kind === "synchronized") {
      sawSynchronized = true;
      prepared.push({ kind: "synchronized" });
      continue;
    }
    if (item.kind === "snapshot") {
      sequence = item.snapshotSequence;
      sequenceChanged = true;
      sawSnapshot = true;
      const projection = boundedSnapshotProjection(item);
      const hasProgressiveHistory =
        item.historyCursor !== undefined ||
        item.hasMoreHistory !== undefined ||
        item.historyExpanded !== undefined ||
        item.latestLocalTurnOrdinal !== undefined;
      const history: ThreadHistoryMeta = hasProgressiveHistory
        ? {
            historyCursor: item.historyCursor ?? null,
            hasMoreHistory: item.hasMoreHistory ?? false,
            loading: false,
            error: null,
            expanded: item.historyExpanded === true,
            latestLocalTurnOrdinal: item.latestLocalTurnOrdinal ?? null,
          }
        : EMPTY_THREAD_HISTORY_META;
      prepared.push({ kind: "snapshot", item, projection, history });
      continue;
    }
    if (item.kind !== "event" && item.kind !== "unknown-event") {
      continue;
    }
    if (item.sequence <= sequence) continue;
    sequence = item.sequence;
    sequenceChanged = true;
    if (item.kind === "event") {
      prepared.push({ kind: "event", item, sequence });
    } else {
      prepared.push({ kind: "unknown-event", eventType: item.eventType, sequence });
    }
  }
  return {
    items: coalescePreparedStreamItems(prepared),
    sequence,
    sequenceChanged,
    sawSynchronized,
    sawSnapshot,
  };
}

/**
 * Folds a prepared batch into one next `EnvironmentThreadState` (or `Option.none()` when
 * nothing changed), so a full replay catch-up + `synchronized` emits once to subscribers.
 */
export function foldThreadStreamBatch(
  initial: EnvironmentThreadState,
  batch: PreparedThreadStreamBatch,
  initialWaiting: boolean,
): readonly [ThreadStreamBatchFoldResult, Option.Option<EnvironmentThreadState>] {
  let data = initial.data;
  let status = initial.status;
  let error = initial.error;
  let history = initial.history;
  let waiting = initialWaiting;
  let changed = false;
  let dataChanged = false;
  let deleted = false;

  for (const entry of batch.items) {
    if (entry.kind === "unknown-event") continue;
    if (entry.kind === "synchronized") {
      waiting = false;
      if (
        Option.isSome(data) &&
        status !== "deleted" &&
        Option.isNone(error) &&
        status !== "live"
      ) {
        status = "live";
        error = Option.none();
        changed = true;
      }
      continue;
    }
    if (entry.kind === "snapshot") {
      data = Option.some(entry.projection);
      status = Option.isSome(error) ? "cached" : waiting ? "synchronizing" : "live";
      history = entry.history;
      changed = true;
      dataChanged = true;
      continue;
    }
    if (status === "deleted") continue;
    if (Option.isNone(data)) {
      if (entry.item.event.type === "thread.deleted") {
        deleted = true;
        break;
      }
      continue;
    }
    if (entry.item.event.type === "thread.deleted") {
      deleted = true;
      break;
    }

    // Incomplete progressive windows only (hasMore or open cursor). Do not
    // use expanded: it remains true after the last page as a cache marker.
    const partial =
      history.hasMoreHistory || history.historyCursor !== null
        ? {
            partialTimeline: true as const,
            latestLocalTurnOrdinal: history.latestLocalTurnOrdinal,
          }
        : undefined;
    const next = applyOrchestrationV2ProjectionEvent(data.value, entry.item.event, partial);
    if (next === null || next === data.value) continue;

    if (partial !== undefined && entry.item.event.type === "turn-item.updated") {
      const ordinal = entry.item.event.payload.ordinal;
      const watermark = history.latestLocalTurnOrdinal;
      if (watermark === null || ordinal > watermark) {
        history = { ...history, latestLocalTurnOrdinal: ordinal };
      }
    }

    data = Option.some(next);
    status = waiting ? "synchronizing" : "live";
    error = Option.none();
    changed = true;
    dataChanged = true;
  }

  if (deleted) {
    return [{ _tag: "delete" }, Option.none()];
  }
  if (!changed) {
    return [{ _tag: "noop" }, Option.none()];
  }
  const finalState: EnvironmentThreadState = {
    data,
    status,
    error,
    history,
    sequence: dataChanged ? batch.sequence : initial.sequence,
  };
  return [
    {
      _tag: "applied",
      dataChanged,
      projection: Option.getOrNull(finalState.data),
      history: finalState.history,
    },
    Option.some(finalState),
  ];
}
