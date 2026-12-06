import type { ChatAttachment } from "@goat/contracts";
import {
  isKnownTurnItem,
  type Fold,
  type HeldInputs,
  type LogLine,
  type QueuedInput,
} from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";

export interface Goat2InputDraft {
  readonly seq: number;
  readonly inputId: string;
  readonly clientRequestId: string;
  text: string;
  readonly at: DateTime.Utc;
  readonly fromKind: string;
  readonly childThreadId?: string;
  readonly isChildWake: boolean;
  readonly childWakeStatus?: string;
  readonly createdBy: string;
  readonly creationSource: string;
  readonly senderThreadId?: string;
  readonly attachments: Array<ChatAttachment>;
  cancelled: boolean;
  held: boolean;
  runId: string | null;
  readAt: DateTime.Utc | null;
  deliveredAs?: "turn" | "steer";
}

export interface Goat2QueueInputFactory {
  readonly fromQueuedInput: (q: QueuedInput, at: DateTime.Utc, seq: number) => Goat2InputDraft;
  readonly fromAcceptedLine: (
    line: Extract<LogLine, { readonly type: "input.accepted" }>,
    at: DateTime.Utc,
  ) => Goat2InputDraft;
}

export interface Goat2QueueTracker {
  readonly queuedOrder: Array<string>;
  /** The run the host has started and not finished: an admitted start waits behind it. */
  activeRunId: string | null;
  readonly activeRunInputIds: Set<string>;
  activeRunReachedEngine: boolean;
  readonly startingInputIds: Set<string>;
  /**
   * Admitted starts that are still waiting for their run: admitted while another run was active,
   * or restored from a fold. They stay queued through that run's end until their own run.started.
   */
  readonly waitingStartIds: Set<string>;
  readonly steeredInputIds: Set<string>;
  readonly pendingSteerIds: Set<string>;
  readonly heldByRequest: Map<string, Array<string>>;
}

export function createGoat2QueueTracker(): Goat2QueueTracker {
  return {
    queuedOrder: [],
    activeRunId: null,
    activeRunInputIds: new Set(),
    activeRunReachedEngine: false,
    startingInputIds: new Set(),
    waitingStartIds: new Set(),
    steeredInputIds: new Set(),
    pendingSteerIds: new Set(),
    heldByRequest: new Map(),
  };
}

function removeFromList(list: Array<string>, id: string): boolean {
  const index = list.indexOf(id);
  if (index < 0) return false;
  list.splice(index, 1);
  return true;
}

function prependMissing(list: Array<string>, ids: ReadonlyArray<string>): void {
  const toAdd = ids.filter((id) => !list.includes(id));
  if (toAdd.length > 0) list.unshift(...toAdd);
}

function pushMissing(list: Array<string>, id: string): void {
  if (!list.includes(id)) list.push(id);
}

function holdInput(tracker: Goat2QueueTracker, runId: string, inputId: string): void {
  const key = `resend:${runId}`;
  const existing = tracker.heldByRequest.get(key);
  if (existing !== undefined) {
    pushMissing(existing, inputId);
  } else {
    tracker.heldByRequest.set(key, [inputId]);
  }
}

function upsertFromQueued(
  inputs: Map<string, Goat2InputDraft>,
  q: QueuedInput,
  at: DateTime.Utc,
  seq: number,
  factory: Goat2QueueInputFactory,
): Goat2InputDraft {
  const existing = inputs.get(q.inputId);
  if (existing !== undefined) {
    existing.text = q.text;
    existing.cancelled = false;
    return existing;
  }
  const draft = factory.fromQueuedInput(q, at, seq);
  inputs.set(q.inputId, draft);
  return draft;
}

export function seedQueueTrackerFromFold(
  tracker: Goat2QueueTracker,
  fold: Fold,
  inputs: Map<string, Goat2InputDraft>,
  at: DateTime.Utc,
  seq: number,
  factory: Goat2QueueInputFactory,
): void {
  tracker.queuedOrder.length = 0;
  tracker.activeRunId = fold.activeRunId;
  tracker.activeRunInputIds.clear();
  for (const id of fold.activeRunInputIds) tracker.activeRunInputIds.add(id);
  tracker.activeRunReachedEngine = fold.activeRunReachedEngine;
  tracker.startingInputIds.clear();
  for (const id of fold.startingInputIds ?? []) tracker.startingInputIds.add(id);
  tracker.waitingStartIds.clear();
  for (const id of fold.startingInputIds ?? []) tracker.waitingStartIds.add(id);
  tracker.steeredInputIds.clear();
  tracker.pendingSteerIds.clear();
  tracker.heldByRequest.clear();

  const parseFoldDate = (value: string | null | undefined): DateTime.Utc | null => {
    if (value == null) return null;
    try {
      return DateTime.makeUnsafe(value);
    } catch {
      return null;
    }
  };
  const foldRunAt = parseFoldDate(fold.activeRunStartedAt) ?? at;

  for (const q of fold.queuedInputs) {
    const draft = upsertFromQueued(inputs, q, at, seq, factory);
    draft.held = false;
    if (tracker.activeRunInputIds.has(q.inputId) && fold.activeRunId !== null) {
      draft.runId = fold.activeRunId;
      draft.readAt = draft.readAt ?? foldRunAt;
      draft.deliveredAs = "turn";
    } else {
      draft.runId = null;
      draft.readAt = null;
      delete draft.deliveredAs;
    }
    pushMissing(tracker.queuedOrder, q.inputId);
  }

  if (fold.activeRunId !== null) {
    for (const id of fold.activeRunInputIds) {
      const existing = inputs.get(id);
      if (existing !== undefined) {
        existing.runId = fold.activeRunId;
        existing.readAt = existing.readAt ?? foldRunAt;
        existing.deliveredAs = "turn";
        existing.held = false;
      }
    }
  }

  for (const q of fold.steeredInputs ?? []) {
    const draft = upsertFromQueued(inputs, q, at, seq, factory);
    draft.held = false;
    if (fold.activeRunId !== null) {
      draft.runId = fold.activeRunId;
      draft.readAt = draft.readAt ?? foldRunAt;
    }
    draft.deliveredAs = "steer";
    tracker.steeredInputIds.add(q.inputId);
  }

  for (const q of fold.pendingSteers ?? []) {
    const draft = upsertFromQueued(inputs, q, at, seq, factory);
    draft.held = false;
    if (fold.activeRunId !== null) draft.runId = fold.activeRunId;
    draft.deliveredAs = "steer";
    tracker.pendingSteerIds.add(q.inputId);
  }

  for (const held of fold.heldInputs) {
    const ids: Array<string> = [];
    for (const q of held.inputs) {
      const draft = upsertFromQueued(inputs, q, at, seq, factory);
      draft.held = true;
      draft.runId = null;
      draft.readAt = null;
      delete draft.deliveredAs;
      pushMissing(ids, q.inputId);
    }
    tracker.heldByRequest.set(held.requestId, ids);
  }
}

export function applyQueueTrackerLine(
  tracker: Goat2QueueTracker,
  line: LogLine,
  inputs: Map<string, Goat2InputDraft>,
  currentRunId: string | null,
  hasPendingRequest: (requestId: string) => boolean,
  at: DateTime.Utc,
  factory: Goat2QueueInputFactory,
): void {
  switch (line.type) {
    case "checkpoint":
      seedQueueTrackerFromFold(tracker, line.fold, inputs, at, line.seq, factory);
      return;
    case "input.accepted": {
      const draft = factory.fromAcceptedLine(line, at);
      inputs.set(line.inputId, draft);
      pushMissing(tracker.queuedOrder, line.inputId);
      if (line.startsRun === true) {
        tracker.startingInputIds.add(line.inputId);
        if (tracker.activeRunId !== null) tracker.waitingStartIds.add(line.inputId);
      }
      return;
    }
    case "input.changed": {
      if (line.startsRun === false || line.cancelled === true) {
        tracker.startingInputIds.delete(line.inputId);
        tracker.waitingStartIds.delete(line.inputId);
      }
      const inp = inputs.get(line.inputId);
      if (line.cancelled === true) {
        removeFromList(tracker.queuedOrder, line.inputId);
        tracker.activeRunInputIds.delete(line.inputId);
        tracker.pendingSteerIds.delete(line.inputId);
        tracker.steeredInputIds.delete(line.inputId);
        if (inp !== undefined) inp.cancelled = true;
        return;
      }
      if (inp !== undefined && line.text !== undefined) {
        inp.text = line.text;
      }
      if (line.position !== undefined) {
        const currentIndex = tracker.queuedOrder.indexOf(line.inputId);
        if (currentIndex >= 0) {
          tracker.queuedOrder.splice(currentIndex, 1);
          const pos = Math.max(0, Math.min(line.position, tracker.queuedOrder.length));
          tracker.queuedOrder.splice(pos, 0, line.inputId);
        }
      }
      return;
    }
    case "input.steering": {
      tracker.startingInputIds.delete(line.inputId);
      tracker.waitingStartIds.delete(line.inputId);
      removeFromList(tracker.queuedOrder, line.inputId);
      tracker.pendingSteerIds.add(line.inputId);
      const inp = inputs.get(line.inputId);
      if (inp !== undefined) {
        inp.runId = line.runId;
        inp.deliveredAs = "steer";
        inp.held = false;
      }
      return;
    }
    case "input.steer_read": {
      tracker.steeredInputIds.delete(line.inputId);
      return;
    }
    case "input.delivered": {
      tracker.startingInputIds.delete(line.inputId);
      tracker.waitingStartIds.delete(line.inputId);
      const inp = inputs.get(line.inputId);
      if (line.outcome === "accepted") {
        removeFromList(tracker.queuedOrder, line.inputId);
        tracker.pendingSteerIds.delete(line.inputId);
        if (line.as === "steer") tracker.steeredInputIds.add(line.inputId);
        if (line.as !== "steer" && line.runId === currentRunId) {
          tracker.activeRunReachedEngine = true;
        }
        if (inp !== undefined) {
          inp.runId = line.runId;
          inp.readAt = inp.readAt ?? at;
          inp.deliveredAs = line.as === "steer" ? "steer" : "turn";
          inp.held = false;
        }
      } else if (line.outcome === "refused") {
        removeFromList(tracker.queuedOrder, line.inputId);
        tracker.activeRunInputIds.delete(line.inputId);
        tracker.pendingSteerIds.delete(line.inputId);
        tracker.steeredInputIds.delete(line.inputId);
        if (inp !== undefined) inp.cancelled = true;
      } else if (line.outcome === "declined") {
        const wasActive = tracker.activeRunInputIds.delete(line.inputId);
        if (line.as === "steer") {
          if (tracker.pendingSteerIds.delete(line.inputId)) {
            prependMissing(tracker.queuedOrder, [line.inputId]);
            if (inp !== undefined) {
              inp.runId = null;
              inp.readAt = null;
              delete inp.deliveredAs;
            }
          } else if (tracker.steeredInputIds.delete(line.inputId)) {
            pushMissing(tracker.queuedOrder, line.inputId);
            if (inp !== undefined) {
              inp.runId = null;
              inp.readAt = null;
              delete inp.deliveredAs;
            }
          }
        } else if (wasActive) {
          prependMissing(tracker.queuedOrder, [line.inputId]);
          if (inp !== undefined) {
            inp.runId = null;
            inp.readAt = null;
            delete inp.deliveredAs;
          }
        }
      } else {
        removeFromList(tracker.queuedOrder, line.inputId);
        tracker.activeRunInputIds.delete(line.inputId);
        tracker.pendingSteerIds.delete(line.inputId);
        holdInput(tracker, line.runId, line.inputId);
        if (inp !== undefined) {
          inp.held = true;
          inp.runId = null;
          inp.readAt = null;
          delete inp.deliveredAs;
        }
      }
      return;
    }
    case "run.accepted":
      if (line.runId === currentRunId) tracker.activeRunReachedEngine = true;
      return;
    case "run.started": {
      tracker.activeRunId = line.runId;
      tracker.steeredInputIds.clear();
      tracker.activeRunReachedEngine = false;
      tracker.activeRunInputIds.clear();
      for (const id of line.inputIds) {
        tracker.startingInputIds.delete(id);
        tracker.waitingStartIds.delete(id);
        tracker.activeRunInputIds.add(id);
        const inp = inputs.get(id);
        if (inp !== undefined) {
          inp.runId = line.runId;
          inp.readAt = inp.readAt ?? at;
          inp.deliveredAs = "turn";
          inp.held = false;
        }
      }
      return;
    }
    case "run.finished": {
      if (currentRunId !== line.runId) return;
      if (tracker.activeRunId === line.runId) tracker.activeRunId = null;
      const resendOpen = hasPendingRequest(`resend:${line.runId}`);
      const isUnknownOutcome =
        line.outcome !== "completed" &&
        line.outcome !== "failed" &&
        line.outcome !== "interrupted";
      if (tracker.activeRunReachedEngine || line.outcome === "completed") {
        for (const id of tracker.activeRunInputIds) {
          removeFromList(tracker.queuedOrder, id);
        }
      } else if (isUnknownOutcome || resendOpen) {
        for (const id of tracker.activeRunInputIds) {
          removeFromList(tracker.queuedOrder, id);
          holdInput(tracker, line.runId, id);
          const inp = inputs.get(id);
          if (inp !== undefined) {
            inp.held = true;
            inp.runId = null;
            inp.readAt = null;
            delete inp.deliveredAs;
          }
        }
      } else if (tracker.activeRunInputIds.size > 0) {
        const restored = [...tracker.activeRunInputIds];
        prependMissing(tracker.queuedOrder, restored);
        for (const id of restored) {
          const inp = inputs.get(id);
          if (inp !== undefined) {
            inp.runId = null;
            inp.readAt = null;
            delete inp.deliveredAs;
          }
        }
      }
      for (const id of tracker.pendingSteerIds) {
        holdInput(tracker, line.runId, id);
        const inp = inputs.get(id);
        if (inp !== undefined) {
          inp.held = true;
          inp.runId = null;
          inp.readAt = null;
          delete inp.deliveredAs;
        }
      }
      tracker.pendingSteerIds.clear();
      tracker.activeRunInputIds.clear();
      tracker.activeRunReachedEngine = false;
      return;
    }
    case "item.completed":
      if (line.runId === currentRunId) tracker.activeRunReachedEngine = true;
      return;
    case "request.opened":
      if (line.kind !== "resend" && line.runId && line.runId === currentRunId) {
        tracker.activeRunReachedEngine = true;
      }
      return;
    case "request.resolved": {
      const heldIds = tracker.heldByRequest.get(line.requestId);
      if (heldIds === undefined) return;
      tracker.heldByRequest.delete(line.requestId);
      if (line.outcome === "resend") {
        prependMissing(tracker.queuedOrder, heldIds);
        for (const id of heldIds) {
          const inp = inputs.get(id);
          if (inp !== undefined) {
            inp.held = false;
            inp.runId = null;
            inp.readAt = null;
            delete inp.deliveredAs;
          }
        }
      } else {
        for (const id of heldIds) {
          const inp = inputs.get(id);
          if (inp !== undefined) {
            inp.held = false;
            inp.cancelled = true;
          }
        }
      }
      return;
    }
    default:
      return;
  }
}

export function collectPendingQueuedInputIds(
  tracker: Goat2QueueTracker,
  inputs: ReadonlyMap<string, Goat2InputDraft>,
  coveredUserInputIds: ReadonlySet<string>,
): Array<string> {
  const out: Array<string> = [];
  for (const id of tracker.queuedOrder) {
    if (tracker.activeRunInputIds.has(id)) continue;
    // An admitted start (input.accepted startsRun) heads the next run. Sent on an idle thread it
    // shows as sent at once. Admitted behind a run that is still going (an interrupt or a send
    // while it stops, actor.rs admits_start) or restored from a fold, it waits like any queued
    // input until its own run.started, also after the old run ends (the host starts the next run
    // only after its permit and process start): v1 queued_turn stays pending until dequeued.
    if (
      tracker.startingInputIds.has(id) &&
      tracker.activeRunId === null &&
      !tracker.waitingStartIds.has(id)
    ) {
      continue;
    }
    if (coveredUserInputIds.has(id)) continue;
    const inp = inputs.get(id);
    if (inp === undefined || inp.cancelled || inp.held || inp.isChildWake || inp.runId !== null) {
      continue;
    }
    out.push(id);
  }
  return out;
}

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

/**
 * Computes the current waiting queued input IDs in host `pending` order for a GOAT 2 thread state
 * (used by `threadMethod.ts` to keep `recordGoat2ThreadQueue` in sync for `reorder_queued`).
 *
 * Intentionally keeps `isChildWake: false` here: the host's `queue_policy.rs` requires
 * `reorder_queued` payloads to keep child-completion wake IDs at their exact indices in `pending`,
 * so `computeReorderedQueue` needs them present in their host slots.
 */
export function deriveGoat2PendingQueueIds(state: {
  readonly checkpointFold: Fold | null;
  readonly checkpointFoldSeq?: number | null | undefined;
  readonly cursor?: { readonly seq: number } | null | undefined;
  readonly lines: ReadonlyArray<LogLine>;
}): Array<string> {
  const caughtUpFoldSeq = resolveCaughtUpFoldSeq(state);
  const tracker = createGoat2QueueTracker();
  const inputs = new Map<string, Goat2InputDraft>();
  const pendingRequests = new Set<string>();
  const coveredUserInputIds = new Set<string>();
  const epoch = DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
  const factory: Goat2QueueInputFactory = {
    fromQueuedInput: (q, at, seq) => ({
      seq,
      inputId: q.inputId,
      clientRequestId: "",
      text: q.text,
      at,
      fromKind: q.source.kind,
      isChildWake: false,
      createdBy: q.createdBy ?? "user",
      creationSource: q.creationSource ?? "web",
      attachments: [],
      cancelled: false,
      held: false,
      runId: null,
      readAt: null,
    }),
    fromAcceptedLine: (line, at) => ({
      seq: line.seq,
      inputId: line.inputId,
      clientRequestId: line.clientRequestId,
      text: line.text,
      at,
      fromKind: line.from.kind,
      isChildWake: false,
      createdBy: line.createdBy ?? "user",
      creationSource: line.creationSource ?? "web",
      attachments: [],
      cancelled: false,
      held: false,
      runId: null,
      readAt: null,
    }),
  };

  let currentRunId: string | null = null;
  let caughtUpFoldApplied = false;
  const applyCaughtUpFold = () => {
    if (caughtUpFoldApplied || state.checkpointFold === null) return;
    caughtUpFoldApplied = true;
    currentRunId = state.checkpointFold.activeRunId;
    pendingRequests.clear();
    for (const req of state.checkpointFold.openRequests) pendingRequests.add(req.requestId);
    seedQueueTrackerFromFold(
      tracker,
      state.checkpointFold,
      inputs,
      epoch,
      caughtUpFoldSeq ?? 0,
      factory,
    );
  };

  for (const line of state.lines) {
    if (caughtUpFoldSeq !== null && !caughtUpFoldApplied && line.seq > caughtUpFoldSeq) {
      applyCaughtUpFold();
    }
    if (line.type === "checkpoint") {
      currentRunId = line.fold.activeRunId;
      pendingRequests.clear();
      for (const req of line.fold.openRequests) pendingRequests.add(req.requestId);
    } else if (line.type === "request.opened") {
      pendingRequests.add(line.requestId);
    } else if (line.type === "request.resolved") {
      pendingRequests.delete(line.requestId);
    } else if (
      line.type === "item.completed" &&
      isKnownTurnItem(line.item) &&
      line.item.type === "user_message"
    ) {
      coveredUserInputIds.add(line.item.messageId);
      coveredUserInputIds.add(line.item.id);
    }

    const prevRunId = currentRunId;
    if (line.type === "run.started") currentRunId = line.runId;
    applyQueueTrackerLine(
      tracker,
      line,
      inputs,
      line.type === "run.finished" ? prevRunId : currentRunId,
      (requestId) => pendingRequests.has(requestId),
      epoch,
      factory,
    );
    if (line.type === "run.finished" && currentRunId === line.runId) currentRunId = null;
  }

  if (caughtUpFoldSeq !== null && !caughtUpFoldApplied) {
    applyCaughtUpFold();
  }

  return collectPendingQueuedInputIds(tracker, inputs, coveredUserInputIds);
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

/** Updates a retained `Fold` when an older line is evicted by the in-memory line cap. */
export function applyEvictedQueueFoldLine(fold: Fold, line: LogLine): Fold {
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
