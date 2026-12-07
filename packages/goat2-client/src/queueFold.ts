// Fold-level queue reducer: a line-for-line TypeScript port of the queue arms of crates/goat2-thread-store/src/fold.rs
// (apply + apply_event) over the generated contracts-rs Fold. It is the one client queue state machine: the phone's
// tracker (queueTracker.ts) and the web's deriveThread fold through it, so both show what the host's fold holds
// (owner decision 2026-12-07, docs/design/devlog/2026-12-08-goat2-client-s4-queue-unify.md).
//
// One client policy differs from the store: a checkpoint line restores its fold (a client that subscribed mid-log
// replays from it), while the store never restores its own state from a checkpoint.
import type { Fold, HeldInputs, LogLine, QueuedInput, RequestOpened } from "@goat2/contracts-rs";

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

// fold.rs resend_request_id.
const resendRequestId = (runId: string): string => `resend:${runId}`;

// RFC 3339 date-time as goat2_contracts::serde_util::is_rfc3339 accepts it (fold.rs iso: a malformed line time leaves
// the run start unknown).
const RFC3339 = /^\d{4}-\d{2}-\d{2}[Tt]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$/;
const iso = (at: string): string | undefined => (RFC3339.test(at) && !Number.isNaN(Date.parse(at)) ? at : undefined);

/** The mutable working copy of the queue fields one line may change (fold.rs mutates the Fold in place). */
interface Work {
  activeRunId: string | null;
  activeRunStartedAt: string | undefined;
  activeRunInputIds: string[];
  activeRunReachedEngine: boolean;
  queuedInputs: QueuedInput[];
  heldInputs: HeldInputs[];
  steeredInputs: QueuedInput[];
  pendingSteers: QueuedInput[];
  startingInputIds: string[];
  openRequests: RequestOpened[];
  lastRunOutcome: Fold["lastRunOutcome"];
  counters: Fold["counters"];
}

function takeAt<T extends { readonly inputId: string }>(list: T[], inputId: string): T | undefined {
  const pos = list.findIndex((q) => q.inputId === inputId);
  return pos < 0 ? undefined : list.splice(pos, 1)[0];
}

// fold.rs ensure_resend: index of the hold for 'runId', creating it and its resend request if needed.
function ensureResend(w: Work, runId: string, at: string): number {
  const requestId = resendRequestId(runId);
  if (!w.openRequests.some((r) => r.requestId === requestId)) {
    w.openRequests.push({
      openedAt: at,
      requestId,
      runId,
      itemId: null,
      kind: "resend",
      summary: `Run ${runId} may not have reached the engine. Resend or drop it.`,
    });
  }
  const existing = w.heldInputs.findIndex((h) => h.runId === runId);
  if (existing >= 0) return existing;
  w.heldInputs.push({ requestId, runId, inputs: [] });
  return w.heldInputs.length - 1;
}

function holdAt(w: Work, index: number): HeldInputs {
  const hold = w.heldInputs[index];
  if (hold === undefined) throw new Error("ensureResend returned an index outside heldInputs");
  return hold;
}

const isActive = (w: Work, runId: string | null | undefined): boolean =>
  runId !== null && runId !== undefined && w.activeRunId === runId;

function applyEvent(w: Work, line: LogLine): void {
  switch (line.type) {
    case "input.steering": {
      const input = takeAt(w.queuedInputs, line.inputId);
      if (input !== undefined) w.pendingSteers.push(input);
      return;
    }
    case "input.steer_read":
      w.steeredInputs = w.steeredInputs.filter((q) => q.inputId !== line.inputId);
      return;
    case "input.accepted": {
      w.counters = { ...w.counters, inputs: w.counters.inputs + 1 };
      const id = line.inputId;
      const known =
        w.queuedInputs.some((q) => q.inputId === id) ||
        w.steeredInputs.some((q) => q.inputId === id) ||
        w.pendingSteers.some((q) => q.inputId === id) ||
        w.heldInputs.some((h) => h.inputs.some((q) => q.inputId === id));
      if (!known) {
        w.queuedInputs.push({
          ...(line.createdBy !== undefined ? { createdBy: line.createdBy } : {}),
          ...(line.senderThreadId !== undefined ? { senderThreadId: line.senderThreadId } : {}),
          ...(line.creationSource !== undefined ? { creationSource: line.creationSource } : {}),
          inputId: id,
          text: line.text,
          mode: line.mode,
          source: line.from,
          ...(line.attachments !== undefined && line.attachments.length > 0 ? { attachments: line.attachments } : {}),
          ...(line.contextRecords !== undefined && line.contextRecords.length > 0
            ? { contextRecords: line.contextRecords }
            : {}),
          ...(line.modelOverride !== undefined ? { modelOverride: line.modelOverride } : {}),
        });
        if (line.startsRun === true) w.startingInputIds.push(id);
      }
      return;
    }
    case "input.changed": {
      if (line.startsRun === false) {
        w.startingInputIds = w.startingInputIds.filter((id) => id !== line.inputId);
      }
      if (line.cancelled === true) {
        takeAt(w.queuedInputs, line.inputId);
        return;
      }
      const pos = w.queuedInputs.findIndex((q) => q.inputId === line.inputId);
      const existing = w.queuedInputs[pos];
      if (pos < 0 || existing === undefined) return;
      let updated: QueuedInput = existing;
      if (line.text !== undefined) {
        // Replacing a queued input's text drops its previous structured context records.
        const { contextRecords: _dropped, ...rest } = updated;
        updated = { ...rest, text: line.text };
      }
      if (line.mode !== undefined) updated = { ...updated, mode: line.mode };
      w.queuedInputs[pos] = updated;
      if (line.position !== undefined) {
        w.queuedInputs.splice(pos, 1);
        const to = Math.min(line.position, w.queuedInputs.length);
        w.queuedInputs.splice(to, 0, updated);
      }
      return;
    }
    case "input.delivered": {
      const steer = line.as === "steer";
      switch (line.outcome) {
        case "accepted": {
          const taken = steer
            ? (takeAt(w.pendingSteers, line.inputId) ?? takeAt(w.queuedInputs, line.inputId))
            : takeAt(w.queuedInputs, line.inputId);
          // An accepted steer is kept until the next run.started: the engine can still cancel it.
          if (steer && taken !== undefined) w.steeredInputs.push(taken);
          if (!steer && isActive(w, line.runId)) w.activeRunReachedEngine = true;
          return;
        }
        case "declined": {
          w.activeRunInputIds = w.activeRunInputIds.filter((id) => id !== line.inputId);
          // Declined in its send window: back to the FRONT of the queue.
          const pending = steer ? takeAt(w.pendingSteers, line.inputId) : undefined;
          if (pending !== undefined) w.queuedInputs.unshift(pending);
          // Declined after the engine had accepted it (a cancelled steer): back to the END as a followup.
          if (steer && !w.queuedInputs.some((q) => q.inputId === line.inputId)) {
            const steered = takeAt(w.steeredInputs, line.inputId);
            if (steered !== undefined) w.queuedInputs.push({ ...steered, mode: "followup" });
          }
          return;
        }
        case "refused": {
          // Fails closed: the input leaves the queue and is never retried.
          w.activeRunInputIds = w.activeRunInputIds.filter((id) => id !== line.inputId);
          takeAt(w.queuedInputs, line.inputId);
          if (steer) takeAt(w.pendingSteers, line.inputId);
          return;
        }
        default: {
          // DeliveryOutcome::KnownUnknown | Unknown(_): only a steer outcome settles a pending steer; a turn (or an
          // unknown 'as', folded as a turn) leaves it in its send window.
          w.activeRunInputIds = w.activeRunInputIds.filter((id) => id !== line.inputId);
          const taken = steer
            ? (takeAt(w.pendingSteers, line.inputId) ??
              takeAt(w.queuedInputs, line.inputId) ??
              takeAt(w.steeredInputs, line.inputId))
            : takeAt(w.queuedInputs, line.inputId);
          if (taken !== undefined) {
            const i = ensureResend(w, line.runId, line.at);
            holdAt(w, i).inputs.push(taken);
          }
          return;
        }
      }
    }
    case "run.started":
      w.activeRunId = line.runId;
      w.activeRunStartedAt = iso(line.at);
      w.activeRunInputIds = [...line.inputIds];
      w.activeRunReachedEngine = false;
      // Steers of earlier runs can no longer come back.
      w.steeredInputs = [];
      w.counters = { ...w.counters, runs: w.counters.runs + 1 };
      return;
    case "run.accepted":
      if (isActive(w, line.runId)) w.activeRunReachedEngine = true;
      return;
    case "item.completed":
      w.counters = { ...w.counters, items: w.counters.items + 1 };
      if (isActive(w, line.runId)) w.activeRunReachedEngine = true;
      return;
    case "request.opened": {
      // An engine request is evidence the run reached the engine; the host's own resend request is not.
      if (line.kind !== "resend" && isActive(w, line.runId)) w.activeRunReachedEngine = true;
      const { v: _v, seq: _seq, at: _at, type: _type, ...opened } = line;
      const index = w.openRequests.findIndex((r) => r.requestId === line.requestId);
      const existing = w.openRequests[index];
      if (index >= 0 && existing !== undefined) {
        if (line.responseMode === "message" && line.resumedAfterRestart === true) {
          const openedAt = existing.openedAt;
          const { openedAt: _replaced, ...rest } = opened;
          w.openRequests[index] = { ...rest, ...(openedAt !== undefined ? { openedAt } : {}) };
        }
      } else {
        w.openRequests.push({ ...opened, openedAt: line.at });
      }
      return;
    }
    case "request.resolved": {
      w.openRequests = w.openRequests.filter((r) => r.requestId !== line.requestId);
      const i = w.heldInputs.findIndex((h) => h.requestId === line.requestId);
      const hold = w.heldInputs[i];
      if (i >= 0 && hold !== undefined) {
        w.heldInputs.splice(i, 1);
        if (line.outcome === "resend") w.queuedInputs = [...hold.inputs, ...w.queuedInputs];
      }
      return;
    }
    case "run.finished": {
      if (!isActive(w, line.runId)) return;
      const runInputs = w.activeRunInputIds;
      w.activeRunInputIds = [];
      const unknownOutcome =
        line.outcome !== "completed" && line.outcome !== "failed" && line.outcome !== "interrupted";
      // The host opens resend:<runId> just before run.finished when the engine could not start the run.
      const resendOpen = w.openRequests.some((r) => r.requestId === resendRequestId(line.runId));
      if (w.activeRunReachedEngine) {
        for (const id of runInputs) takeAt(w.queuedInputs, id);
      } else if (unknownOutcome || resendOpen) {
        const held: QueuedInput[] = [];
        for (const id of runInputs) {
          const taken = takeAt(w.queuedInputs, id);
          if (taken !== undefined) held.push(taken);
        }
        const i = ensureResend(w, line.runId, line.at);
        holdAt(w, i).inputs.push(...held);
      }
      if (unknownOutcome) ensureResend(w, line.runId, line.at);
      // Steers still in their send window may have reached the engine: held for the person to resend or drop.
      if (w.pendingSteers.length > 0) {
        const pending = w.pendingSteers;
        w.pendingSteers = [];
        const i = ensureResend(w, line.runId, line.at);
        holdAt(w, i).inputs.push(...pending);
      }
      w.activeRunId = null;
      w.activeRunStartedAt = undefined;
      w.activeRunReachedEngine = false;
      w.lastRunOutcome = line.outcome;
      return;
    }
    default:
      return;
  }
}

/** Applies one log line to the queue fields of a `Fold` (fold.rs apply). Returns a new Fold; the input is not changed. */
export function applyQueueFoldLine(fold: Fold, line: LogLine): Fold {
  if (line.type === "checkpoint") return line.fold;
  const w: Work = {
    activeRunId: fold.activeRunId,
    activeRunStartedAt: fold.activeRunStartedAt,
    activeRunInputIds: [...fold.activeRunInputIds],
    activeRunReachedEngine: fold.activeRunReachedEngine,
    queuedInputs: [...fold.queuedInputs],
    heldInputs: fold.heldInputs.map((h) => ({ ...h, inputs: [...h.inputs] })),
    steeredInputs: [...(fold.steeredInputs ?? [])],
    pendingSteers: [...(fold.pendingSteers ?? [])],
    startingInputIds: [...(fold.startingInputIds ?? [])],
    openRequests: [...fold.openRequests],
    lastRunOutcome: fold.lastRunOutcome,
    counters: fold.counters,
  };
  applyEvent(w, line);
  // Every input.delivered ends a start admission, whatever the outcome.
  if (line.type === "input.delivered") {
    w.startingInputIds = w.startingInputIds.filter((id) => id !== line.inputId);
  }
  // An input admitted to start stays starting only while it is queued and not yet carried by a run.
  if (w.startingInputIds.length > 0) {
    w.startingInputIds = w.startingInputIds.filter(
      (id) => w.queuedInputs.some((q) => q.inputId === id) && !w.activeRunInputIds.includes(id),
    );
  }
  const {
    activeRunStartedAt: _startedAt,
    steeredInputs: _steered,
    pendingSteers: _pending,
    startingInputIds: _starting,
    ...rest
  } = fold;
  return {
    ...rest,
    activeRunId: w.activeRunId,
    ...(w.activeRunStartedAt !== undefined ? { activeRunStartedAt: w.activeRunStartedAt } : {}),
    activeRunInputIds: w.activeRunInputIds,
    activeRunReachedEngine: w.activeRunReachedEngine,
    queuedInputs: w.queuedInputs,
    heldInputs: w.heldInputs,
    // Empty lists are absent, as the store serializes them (skip_serializing_if = "Vec::is_empty").
    ...(w.steeredInputs.length > 0 ? { steeredInputs: w.steeredInputs } : {}),
    ...(w.pendingSteers.length > 0 ? { pendingSteers: w.pendingSteers } : {}),
    ...(w.startingInputIds.length > 0 ? { startingInputIds: w.startingInputIds } : {}),
    openRequests: w.openRequests,
    lastRunOutcome: w.lastRunOutcome,
    counters: w.counters,
  };
}

/** The host's pending queue (actor.rs pending_in): queued inputs not carried by the active run, in order. */
export function pendingQueuedInputs(fold: Fold): QueuedInput[] {
  return fold.queuedInputs.filter((q) => !fold.activeRunInputIds.includes(q.inputId));
}

/**
 * What a client shows of the pending queue: inputs the host admitted to start the next run (startingInputIds) are the
 * start of that run, drawn as sent; every other pending input is a queue row. The same on every client.
 */
export function queueRows(fold: Fold): { readonly queued: QueuedInput[]; readonly starting: QueuedInput[] } {
  const starting = new Set(fold.startingInputIds ?? []);
  const queued: QueuedInput[] = [];
  const startingRows: QueuedInput[] = [];
  for (const q of pendingQueuedInputs(fold)) (starting.has(q.inputId) ? startingRows : queued).push(q);
  return { queued, starting: startingRows };
}

/** What a client holds of a thread's log: the lines in seq order and the fold it caught up from, if any. */
export interface QueueReplayState {
  readonly checkpointFold: Fold | null;
  readonly checkpointFoldSeq?: number | null | undefined;
  readonly cursor?: { readonly seq: number } | null | undefined;
  readonly lines: ReadonlyArray<LogLine>;
}

export interface QueueReplay {
  /** The fold so far. */
  readonly fold: () => Fold;
  /** Folds one line of `state.lines` (in order); seeds the caught-up fold first when the line is past its seq. */
  readonly apply: (line: LogLine) => { readonly before: Fold; readonly after: Fold; readonly seeded: Fold | null };
  /** Seeds the caught-up fold if no line was past its seq; returns the final fold. */
  readonly finish: () => { readonly fold: Fold; readonly seeded: Fold | null };
}

/**
 * Replays a client's lines through the queue fold: a caught-up fold (a subscription snapshot or a checkpoint whose
 * line is no longer held) is seeded at its seq (`resolveCaughtUpFoldSeq`), then every later line is folded.
 */
export function createQueueReplay(state: QueueReplayState): QueueReplay {
  const caughtUpSeq = resolveCaughtUpFoldSeq(state);
  let fold = emptyFold();
  let seeded = false;
  const seed = (): Fold | null => {
    if (seeded || caughtUpSeq === null || state.checkpointFold === null) return null;
    seeded = true;
    fold = state.checkpointFold;
    return fold;
  };
  return {
    fold: () => fold,
    apply: (line) => {
      const seededFold = caughtUpSeq !== null && line.seq > caughtUpSeq ? seed() : null;
      const before = fold;
      fold = applyQueueFoldLine(fold, line);
      return { before, after: fold, seeded: seededFold };
    },
    finish: () => {
      const seededFold = seed();
      return { fold, seeded: seededFold };
    },
  };
}
