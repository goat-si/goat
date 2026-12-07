// Id-level client queue tracker: which inputs of a GOAT 2 thread are queued, starting, steering, held behind a resend
// request or carried by the active run, folded line by line. Moved from the phone
// (packages/v1/client-runtime/src/goat2/threadProjectionQueue.ts), which projects its rows from it. Generic over the
// platform's input draft and timestamp type: the core mutates only the queue fields of a draft, the platform builds
// drafts (factory) and parses timestamps.
//
// This is the phone's queue policy, not a byte-for-byte port of crates/goat2-thread-store/src/fold.rs: the web's
// deriveThread (apps/web/src/host/deriveThread.ts) and fold.rs differ in some arms (devlog
// docs/design/devlog/2026-12-07-goat2-client-s2.md, "Queue divergences"); queueTracker.test.ts pins them.
import type { Fold, LogLine, QueuedInput } from "@goat2/contracts-rs";

/** The queue fields of a platform input draft the tracker reads and writes. 'At' is the platform's timestamp type. */
export interface QueueInputDraft<At> {
  text: string;
  /** A child-completion wake: never a queue row (it is a notification). */
  readonly isChildWake: boolean;
  cancelled: boolean;
  held: boolean;
  runId: string | null;
  readAt: At | null;
  deliveredAs?: "turn" | "steer";
}

/** Builds the platform's drafts from fold entries and input.accepted lines. */
export interface QueueInputFactory<At, D extends QueueInputDraft<At>> {
  readonly fromQueuedInput: (q: QueuedInput, at: At, seq: number) => D;
  readonly fromAcceptedLine: (line: Extract<LogLine, { readonly type: "input.accepted" }>, at: At) => D;
}

/** Parses a fold timestamp (activeRunStartedAt); null when it is not a valid time. */
export type ParseQueueTime<At> = (value: string) => At | null;

export interface QueueTracker {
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

export function createQueueTracker(): QueueTracker {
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

function holdInput(tracker: QueueTracker, runId: string, inputId: string): void {
  const key = `resend:${runId}`;
  const existing = tracker.heldByRequest.get(key);
  if (existing !== undefined) {
    pushMissing(existing, inputId);
  } else {
    tracker.heldByRequest.set(key, [inputId]);
  }
}

function upsertFromQueued<At, D extends QueueInputDraft<At>>(
  inputs: Map<string, D>,
  q: QueuedInput,
  at: At,
  seq: number,
  factory: QueueInputFactory<At, D>,
): D {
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

export function seedQueueTrackerFromFold<At, D extends QueueInputDraft<At>>(
  tracker: QueueTracker,
  fold: Fold,
  inputs: Map<string, D>,
  at: At,
  seq: number,
  factory: QueueInputFactory<At, D>,
  parseTime: ParseQueueTime<At>,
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

  const foldRunAt = (fold.activeRunStartedAt == null ? null : parseTime(fold.activeRunStartedAt)) ?? at;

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

export function applyQueueTrackerLine<At, D extends QueueInputDraft<At>>(
  tracker: QueueTracker,
  line: LogLine,
  inputs: Map<string, D>,
  currentRunId: string | null,
  hasPendingRequest: (requestId: string) => boolean,
  at: At,
  factory: QueueInputFactory<At, D>,
  parseTime: ParseQueueTime<At>,
): void {
  switch (line.type) {
    case "checkpoint":
      seedQueueTrackerFromFold(tracker, line.fold, inputs, at, line.seq, factory, parseTime);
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

export function collectPendingQueuedInputIds<At>(
  tracker: QueueTracker,
  inputs: ReadonlyMap<string, QueueInputDraft<At>>,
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
