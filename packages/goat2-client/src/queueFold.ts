// Fold-level queue reducer: a TypeScript port of the queue arms of crates/goat2-thread-store/src/fold.rs
// (apply_event + the startingInputIds retain in apply), over the generated contracts-rs Fold. Moved from
// packages/v1/client-runtime/src/goat2/threadProjectionQueue.ts (applyEvictedQueueFoldLine), where the phone uses it
// to keep a retained Fold current when its in-memory line cap evicts older lines.
import type { Fold, HeldInputs, LogLine, QueuedInput } from "@goat2/contracts-rs";

/**
 * Resolves the seq at which `checkpointFold` should be applied when replaying `lines`, or `null`
 * if a `checkpoint` line at or after `checkpointFoldSeq` already supersedes it.
 */
export function resolveCaughtUpFoldSeq(state: {
  readonly checkpointFold: Fold | null;
  readonly checkpointFoldSeq?: number | null | undefined;
  readonly cursor?: { readonly seq: number } | null | undefined;
  readonly lines: ReadonlyArray<LogLine>;
}): number | null {
  if (state.checkpointFold === null) return null;
  const foldSeq = state.checkpointFoldSeq ?? state.cursor?.seq ?? 0;
  if (state.lines.some((line) => line.type === "checkpoint" && line.seq >= foldSeq)) return null;
  return foldSeq;
}

function addToHeldInputs(
  heldInputs: ReadonlyArray<HeldInputs>,
  runId: string,
  entries: ReadonlyArray<QueuedInput>,
): Array<HeldInputs> {
  if (entries.length === 0) return [...heldInputs];
  const requestId = `resend:${runId}`;
  const out = heldInputs.map((h) => ({ ...h, inputs: [...h.inputs] }));
  let bucket = out.find((h) => h.requestId === requestId);
  if (bucket === undefined) {
    bucket = { requestId, runId, inputs: [] };
    out.push(bucket);
  }
  for (const entry of entries) {
    if (!bucket.inputs.some((existing) => existing.inputId === entry.inputId)) {
      bucket.inputs.push(entry);
    }
  }
  return out;
}

function prependQueuedInputs(
  queuedInputs: ReadonlyArray<QueuedInput>,
  entries: ReadonlyArray<QueuedInput>,
): Array<QueuedInput> {
  const existingIds = new Set(queuedInputs.map((q) => q.inputId));
  const toPrepend = entries.filter((entry) => !existingIds.has(entry.inputId));
  return toPrepend.length > 0 ? [...toPrepend, ...queuedInputs] : [...queuedInputs];
}

export function emptyFold(): Fold {
  return {
    activeRunId: null,
    activeRunInputIds: [],
    activeRunReachedEngine: false,
    queuedInputs: [],
    heldInputs: [],
    openRequests: [],
    runningChildIds: [],
    lastRunOutcome: null,
    counters: { runs: 0, items: 0, inputs: 0 },
  };
}

/** Applies one log line to the queue fields of a `Fold` (fold.rs queue arms). The phone keeps its retained `Fold`
 * current with it when its in-memory line cap evicts older lines. */
export function applyQueueFoldLine(fold: Fold, line: LogLine): Fold {
  const takeFromQueued = (
    list: ReadonlyArray<QueuedInput>,
    inputId: string,
  ): { readonly entry: QueuedInput | undefined; readonly rest: Array<QueuedInput> } => {
    const idx = list.findIndex((q) => q.inputId === inputId);
    if (idx < 0) return { entry: undefined, rest: [...list] };
    const rest = [...list];
    const removed = rest.splice(idx, 1);
    return { entry: removed[0], rest };
  };
  const dropStarting = (ids: ReadonlyArray<string> | undefined, inputId: string) =>
    ids === undefined ? undefined : ids.filter((id) => id !== inputId);
  const withStarting = (next: Fold, starting: Array<string> | undefined): Fold => {
    if (starting !== undefined && starting.length > 0) {
      return { ...next, startingInputIds: starting };
    }
    const { startingInputIds: _removed, ...rest } = next;
    return rest;
  };

  switch (line.type) {
    case "checkpoint":
      return line.fold;
    case "input.accepted": {
      if (fold.queuedInputs.some((q) => q.inputId === line.inputId)) return fold;
      const queued: QueuedInput = {
        inputId: line.inputId,
        text: line.text,
        mode: line.mode,
        source: line.from,
        ...(line.attachments !== undefined ? { attachments: line.attachments } : {}),
        ...(line.contextRecords !== undefined ? { contextRecords: line.contextRecords } : {}),
        ...(line.createdBy !== undefined ? { createdBy: line.createdBy } : {}),
        ...(line.senderThreadId !== undefined ? { senderThreadId: line.senderThreadId } : {}),
        ...(line.creationSource !== undefined ? { creationSource: line.creationSource } : {}),
      };
      const next: Fold = { ...fold, queuedInputs: [...fold.queuedInputs, queued] };
      if (line.startsRun === true) {
        const starting = [...(fold.startingInputIds ?? []), line.inputId];
        return withStarting(next, starting);
      }
      return next;
    }
    case "input.changed": {
      const starting =
        line.startsRun === false || line.cancelled === true
          ? dropStarting(fold.startingInputIds, line.inputId)
          : fold.startingInputIds !== undefined
            ? [...fold.startingInputIds]
            : undefined;
      if (line.cancelled === true) {
        const { rest } = takeFromQueued(fold.queuedInputs, line.inputId);
        return withStarting(
          {
            ...fold,
            queuedInputs: rest,
            activeRunInputIds: fold.activeRunInputIds.filter((id) => id !== line.inputId),
            ...(fold.pendingSteers !== undefined
              ? { pendingSteers: fold.pendingSteers.filter((q) => q.inputId !== line.inputId) }
              : {}),
            ...(fold.steeredInputs !== undefined
              ? { steeredInputs: fold.steeredInputs.filter((q) => q.inputId !== line.inputId) }
              : {}),
          },
          starting,
        );
      }
      const idx = fold.queuedInputs.findIndex((q) => q.inputId === line.inputId);
      if (idx < 0) return withStarting(fold, starting);
      const existing = fold.queuedInputs[idx];
      if (existing === undefined) return withStarting(fold, starting);
      const updated: QueuedInput = {
        ...existing,
        ...(line.text !== undefined ? { text: line.text } : {}),
        ...(line.mode !== undefined ? { mode: line.mode } : {}),
      };
      const queuedInputs = [...fold.queuedInputs];
      queuedInputs.splice(idx, 1);
      const pos =
        line.position !== undefined ? Math.max(0, Math.min(line.position, queuedInputs.length)) : idx;
      queuedInputs.splice(pos, 0, updated);
      return withStarting({ ...fold, queuedInputs }, starting);
    }
    case "input.steering": {
      const { entry, rest } = takeFromQueued(fold.queuedInputs, line.inputId);
      const pendingSteers =
        entry !== undefined ? [...(fold.pendingSteers ?? []), entry] : fold.pendingSteers;
      return withStarting(
        {
          ...fold,
          queuedInputs: rest,
          ...(pendingSteers !== undefined ? { pendingSteers } : {}),
        },
        dropStarting(fold.startingInputIds, line.inputId),
      );
    }
    case "input.steer_read": {
      if (fold.steeredInputs === undefined) return fold;
      const next = fold.steeredInputs.filter((q) => q.inputId !== line.inputId);
      return {
        ...fold,
        steeredInputs: next,
      };
    }
    case "input.delivered": {
      const starting = dropStarting(fold.startingInputIds, line.inputId);
      if (line.outcome === "accepted") {
        const fromPending = takeFromQueued(fold.pendingSteers ?? [], line.inputId);
        const fromQueued = takeFromQueued(fold.queuedInputs, line.inputId);
        const entry = line.as === "steer" ? (fromPending.entry ?? fromQueued.entry) : fromQueued.entry;
        const steeredInputs =
          line.as === "steer" && entry !== undefined
            ? [...(fold.steeredInputs ?? []), entry]
            : fold.steeredInputs;
        const reached =
          fold.activeRunReachedEngine || (line.as !== "steer" && line.runId === fold.activeRunId);
        return withStarting(
          {
            ...fold,
            activeRunReachedEngine: reached,
            queuedInputs: fromQueued.rest,
            ...(fold.pendingSteers !== undefined ? { pendingSteers: fromPending.rest } : {}),
            ...(steeredInputs !== undefined ? { steeredInputs } : {}),
          },
          starting,
        );
      }
      if (line.outcome === "refused") {
        return withStarting(
          {
            ...fold,
            queuedInputs: fold.queuedInputs.filter((q) => q.inputId !== line.inputId),
            activeRunInputIds: fold.activeRunInputIds.filter((id) => id !== line.inputId),
            ...(fold.pendingSteers !== undefined
              ? { pendingSteers: fold.pendingSteers.filter((q) => q.inputId !== line.inputId) }
              : {}),
            ...(fold.steeredInputs !== undefined
              ? { steeredInputs: fold.steeredInputs.filter((q) => q.inputId !== line.inputId) }
              : {}),
          },
          starting,
        );
      }
      if (line.outcome === "declined") {
        const activeRunInputIds = fold.activeRunInputIds.filter((id) => id !== line.inputId);
        if (line.as === "steer") {
          const fromPending = takeFromQueued(fold.pendingSteers ?? [], line.inputId);
          if (fromPending.entry !== undefined) {
            return withStarting(
              {
                ...fold,
                activeRunInputIds,
                queuedInputs: prependQueuedInputs(fold.queuedInputs, [fromPending.entry]),
                ...(fold.pendingSteers !== undefined ? { pendingSteers: fromPending.rest } : {}),
              },
              starting,
            );
          }
          const fromSteered = takeFromQueued(fold.steeredInputs ?? [], line.inputId);
          if (fromSteered.entry !== undefined) {
            const requeued: QueuedInput = { ...fromSteered.entry, mode: "followup" };
            const queuedInputs = fold.queuedInputs.some((q) => q.inputId === requeued.inputId)
              ? [...fold.queuedInputs]
              : [...fold.queuedInputs, requeued];
            return withStarting(
              {
                ...fold,
                activeRunInputIds,
                queuedInputs,
                ...(fold.steeredInputs !== undefined ? { steeredInputs: fromSteered.rest } : {}),
              },
              starting,
            );
          }
        }
        return withStarting({ ...fold, activeRunInputIds }, starting);
      }
      // DeliveryOutcome unknown / other: hold behind resend:<runId>.
      const fromPending = takeFromQueued(fold.pendingSteers ?? [], line.inputId);
      const fromQueued = takeFromQueued(fold.queuedInputs, line.inputId);
      const heldEntry =
        line.as === "steer"
          ? (fromPending.entry ?? fromQueued.entry)
          : fromQueued.entry;
      return withStarting(
        {
          ...fold,
          queuedInputs: fromQueued.rest,
          activeRunInputIds: fold.activeRunInputIds.filter((id) => id !== line.inputId),
          ...(fold.pendingSteers !== undefined ? { pendingSteers: fromPending.rest } : {}),
          heldInputs:
            heldEntry !== undefined
              ? addToHeldInputs(fold.heldInputs, line.runId, [heldEntry])
              : fold.heldInputs,
        },
        starting,
      );
    }
    case "run.accepted":
      return line.runId === fold.activeRunId ? { ...fold, activeRunReachedEngine: true } : fold;
    case "run.started": {
      const idSet = new Set(line.inputIds);
      const starting = fold.startingInputIds?.filter((id) => !idSet.has(id));
      const { steeredInputs: _clearedSteers, ...restFold } = fold;
      return withStarting(
        {
          ...restFold,
          activeRunId: line.runId,
          activeRunStartedAt: line.at,
          activeRunInputIds: [...line.inputIds],
          activeRunReachedEngine: false,
        },
        starting,
      );
    }
    case "run.finished": {
      if (fold.activeRunId !== line.runId) return fold;
      const {
        activeRunStartedAt: _startedAt,
        pendingSteers: existingPendingSteers,
        ...rest
      } = fold;
      const activeSet = new Set(fold.activeRunInputIds);
      const resendOpen = fold.openRequests.some((r) => r.requestId === `resend:${line.runId}`);
      const isUnknownOutcome =
        line.outcome !== "completed" &&
        line.outcome !== "failed" &&
        line.outcome !== "interrupted";
      let queuedInputs = [...fold.queuedInputs];
      let heldInputs = [...fold.heldInputs];
      if (fold.activeRunReachedEngine || line.outcome === "completed") {
        queuedInputs = queuedInputs.filter((q) => !activeSet.has(q.inputId));
      } else if (isUnknownOutcome || resendOpen) {
        const toHold = queuedInputs.filter((q) => activeSet.has(q.inputId));
        queuedInputs = queuedInputs.filter((q) => !activeSet.has(q.inputId));
        heldInputs = addToHeldInputs(heldInputs, line.runId, toHold);
      }
      if (existingPendingSteers !== undefined && existingPendingSteers.length > 0) {
        heldInputs = addToHeldInputs(heldInputs, line.runId, existingPendingSteers);
      }
      return {
        ...rest,
        activeRunId: null,
        activeRunInputIds: [],
        activeRunReachedEngine: false,
        queuedInputs,
        heldInputs,
      };
    }
    case "item.completed":
      return line.runId === fold.activeRunId ? { ...fold, activeRunReachedEngine: true } : fold;
    case "request.opened":
      return {
        ...fold,
        activeRunReachedEngine:
          fold.activeRunReachedEngine || (line.kind !== "resend" && line.runId === fold.activeRunId),
        openRequests: [
          ...fold.openRequests.filter((r) => r.requestId !== line.requestId),
          line,
        ],
      };
    case "request.resolved": {
      const openRequests = fold.openRequests.some((r) => r.requestId === line.requestId)
        ? fold.openRequests.filter((r) => r.requestId !== line.requestId)
        : fold.openRequests;
      const heldBucket = fold.heldInputs.find((h) => h.requestId === line.requestId);
      if (heldBucket === undefined) {
        return openRequests === fold.openRequests ? fold : { ...fold, openRequests };
      }
      const heldInputs = fold.heldInputs.filter((h) => h.requestId !== line.requestId);
      const queuedInputs =
        line.outcome === "resend"
          ? prependQueuedInputs(fold.queuedInputs, heldBucket.inputs)
          : fold.queuedInputs;
      return {
        ...fold,
        openRequests,
        heldInputs,
        queuedInputs,
      };
    }
    default:
      return fold;
  }
}
