// Parity-Pair: crates/goat2-client-core/src/thread_control/resend_fold.rs
// Id-level client queue tracker for platforms that render each input as a draft (the phone): the queue itself is the
// shared fold (queueFold.ts, a port of crates/goat2-thread-store/src/fold.rs), and each line's effect on an input's
// place in that fold (queued, carried by the active run, steering, steered, held, gone) is written into the input's
// draft, so a draft never disagrees with the fold. Generic over the platform's draft and timestamp type: the core
// mutates only the queue fields of a draft, the platform builds drafts (factory) and parses timestamps.
import type { Fold, LogLine, QueuedInput } from "@goat2/contracts-rs";
import { applyQueueFoldLine, emptyFold, queueRows } from "./queueFold.ts";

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
  /** The queue fields of the thread's fold so far (fold.rs semantics). */
  fold: Fold;
  /** The fold's startingInputIds: inputs the host admitted to start the next run that no run carries yet. */
  readonly startingInputIds: ReadonlySet<string>;
}

export function createQueueTracker(): QueueTracker {
  return {
    fold: emptyFold(),
    get startingInputIds(): ReadonlySet<string> {
      return new Set(this.fold.startingInputIds ?? []);
    },
  };
}

/** Where an input is in a fold. An input carried by the active run counts as carried whether or not it is still queued. */
type Place = "held" | "pending" | "steered" | "carried" | "queued" | "none";

function placeOf(fold: Fold, inputId: string): Place {
  if (fold.heldInputs.some((h) => h.inputs.some((q) => q.inputId === inputId))) return "held";
  if ((fold.pendingSteers ?? []).some((q) => q.inputId === inputId)) return "pending";
  if ((fold.steeredInputs ?? []).some((q) => q.inputId === inputId)) return "steered";
  if (fold.activeRunInputIds.includes(inputId)) return "carried";
  if (fold.queuedInputs.some((q) => q.inputId === inputId)) return "queued";
  return "none";
}

function foldInputIds(fold: Fold, into: Set<string>): void {
  for (const q of fold.queuedInputs) into.add(q.inputId);
  for (const id of fold.activeRunInputIds) into.add(id);
  for (const q of fold.pendingSteers ?? []) into.add(q.inputId);
  for (const q of fold.steeredInputs ?? []) into.add(q.inputId);
  for (const h of fold.heldInputs) for (const q of h.inputs) into.add(q.inputId);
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
  tracker.fold = fold;
  const active = new Set(fold.activeRunInputIds);
  const foldRunAt = (fold.activeRunStartedAt == null ? null : parseTime(fold.activeRunStartedAt)) ?? at;

  for (const q of fold.queuedInputs) {
    const draft = upsertFromQueued(inputs, q, at, seq, factory);
    draft.held = false;
    if (active.has(q.inputId) && fold.activeRunId !== null) {
      draft.runId = fold.activeRunId;
      draft.readAt = draft.readAt ?? foldRunAt;
      draft.deliveredAs = "turn";
    } else {
      draft.runId = null;
      draft.readAt = null;
      delete draft.deliveredAs;
    }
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
  }

  for (const q of fold.pendingSteers ?? []) {
    const draft = upsertFromQueued(inputs, q, at, seq, factory);
    draft.held = false;
    if (fold.activeRunId !== null) draft.runId = fold.activeRunId;
    draft.deliveredAs = "steer";
  }

  for (const held of fold.heldInputs) {
    for (const q of held.inputs) {
      const draft = upsertFromQueued(inputs, q, at, seq, factory);
      draft.held = true;
      draft.runId = null;
      draft.readAt = null;
      delete draft.deliveredAs;
    }
  }
}

function clearDelivery<At>(draft: QueueInputDraft<At>): void {
  draft.runId = null;
  draft.readAt = null;
  delete draft.deliveredAs;
}

/** Writes an input's move between two folds (one line) into its draft. An input the fold holds anywhere is live
 * again (not cancelled): a run, a steer, a hold or the queue carries it. */
function moveDraft<At>(draft: QueueInputDraft<At>, to: Place, line: LogLine, after: Fold, at: At): void {
  switch (to) {
    case "queued":
      // Back in (or still in) the queue, waiting: a declined or resent input, a run that never reached the engine.
      draft.held = false;
      draft.cancelled = false;
      clearDelivery(draft);
      return;
    case "carried":
      draft.held = false;
      draft.cancelled = false;
      draft.runId = after.activeRunId;
      draft.readAt = draft.readAt ?? at;
      draft.deliveredAs = "turn";
      return;
    case "pending":
      draft.held = false;
      draft.cancelled = false;
      draft.runId = line.type === "input.steering" ? line.runId : (after.activeRunId ?? draft.runId);
      draft.deliveredAs = "steer";
      return;
    case "steered":
      draft.held = false;
      draft.cancelled = false;
      if (line.type === "input.delivered") draft.runId = line.runId;
      draft.readAt = draft.readAt ?? at;
      draft.deliveredAs = "steer";
      return;
    case "held":
      draft.held = true;
      draft.cancelled = false;
      clearDelivery(draft);
      return;
    case "none":
      if (line.type === "input.delivered" && line.outcome === "accepted") {
        // Delivered as a turn: it left the queue into the engine.
        draft.held = false;
        draft.runId = line.runId;
        draft.readAt = draft.readAt ?? at;
        draft.deliveredAs = "turn";
      } else if (line.type === "run.finished" || line.type === "run.started" || line.type === "input.steer_read") {
        // A run that reached the engine ends, an earlier run's steers expire, a steer was read: history, kept as is.
      } else {
        // Refused, cancelled, or dropped from its hold: gone for good.
        draft.held = false;
        draft.cancelled = true;
      }
      return;
  }
}

export function applyQueueTrackerLine<At, D extends QueueInputDraft<At>>(
  tracker: QueueTracker,
  line: LogLine,
  inputs: Map<string, D>,
  at: At,
  factory: QueueInputFactory<At, D>,
  parseTime: ParseQueueTime<At>,
): void {
  if (line.type === "checkpoint") {
    seedQueueTrackerFromFold(tracker, line.fold, inputs, at, line.seq, factory, parseTime);
    return;
  }
  const before = tracker.fold;
  const after = applyQueueFoldLine(before, line);
  tracker.fold = after;
  if (line.type === "input.accepted" && placeOf(before, line.inputId) === "none") {
    // fold.rs queues an input.accepted only when the id is in none of its lists; a repeat leaves its draft alone.
    if (after.queuedInputs.some((q) => q.inputId === line.inputId)) inputs.set(line.inputId, factory.fromAcceptedLine(line, at));
  }
  if (line.type === "input.changed" && line.text !== undefined && line.cancelled !== true) {
    const draft = inputs.get(line.inputId);
    if (draft !== undefined && before.queuedInputs.some((q) => q.inputId === line.inputId)) draft.text = line.text;
  }
  const ids = new Set<string>();
  foldInputIds(before, ids);
  foldInputIds(after, ids);
  for (const id of ids) {
    const from = placeOf(before, id);
    const to = placeOf(after, id);
    // A new run.started can carry an input the previous run carried: same place, new run.
    if (from === to && !(to === "carried" && line.type === "run.started")) continue;
    const draft = inputs.get(id);
    if (draft !== undefined) moveDraft(draft, to, line, after, at);
  }
}

/**
 * The queue rows a platform draws, in host order: the fold's waiting queue (queueRows) without inputs the platform
 * draws another way (a child-completion wake is a notification; an input with its own user_message item is drawn by
 * that item).
 */
export function collectPendingQueuedInputIds<At>(
  tracker: QueueTracker,
  inputs: ReadonlyMap<string, QueueInputDraft<At>>,
  coveredUserInputIds: ReadonlySet<string>,
): Array<string> {
  const out: Array<string> = [];
  for (const q of queueRows(tracker.fold).queued) {
    if (coveredUserInputIds.has(q.inputId)) continue;
    const draft = inputs.get(q.inputId);
    if (draft === undefined || draft.isChildWake) continue;
    out.push(q.inputId);
  }
  return out;
}
