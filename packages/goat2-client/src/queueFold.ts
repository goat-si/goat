// Parity-Pair: crates/goat2-client-core/src/thread_control/resend_fold.rs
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

// goat2_contracts::serde_util::is_rfc3339: YYYY-MM-DDTHH:MM:SS, optional fraction, then Z or +HH:MM / -HH:MM, with
// field ranges checked (a leap second :60 passes, Feb 30 does not). fold.rs iso: a malformed line time leaves the run
// start unknown.
export function isRfc3339(s: string): boolean {
  const digitsAt = (from: number, to: number): boolean => {
    if (to > s.length) return false;
    for (let i = from; i < to; i++) {
      const c = s.charCodeAt(i);
      if (c < 48 || c > 57) return false;
    }
    return true;
  };
  const num = (from: number, to: number): number => Number(s.slice(from, to));
  if (
    s.length < 20 ||
    !digitsAt(0, 4) || s[4] !== "-" || !digitsAt(5, 7) || s[7] !== "-" || !digitsAt(8, 10) || s[10] !== "T" ||
    !digitsAt(11, 13) || s[13] !== ":" || !digitsAt(14, 16) || s[16] !== ":" || !digitsAt(17, 19)
  ) {
    return false;
  }
  const year = num(0, 4);
  const month = num(5, 7);
  const leap = (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
  const daysInMonth = [1, 3, 5, 7, 8, 10, 12].includes(month) ? 31 : [4, 6, 9, 11].includes(month) ? 30 : month === 2 ? (leap ? 29 : 28) : 0;
  const day = num(8, 10);
  if (day < 1 || day > daysInMonth || num(11, 13) > 23 || num(14, 16) > 59 || num(17, 19) > 60) return false;
  let i = 19;
  if (s[i] === ".") {
    i += 1;
    const start = i;
    while (i < s.length && digitsAt(i, i + 1)) i += 1;
    if (i === start) return false;
  }
  const rest = s.slice(i);
  if (rest === "Z") return true;
  if ((rest[0] === "+" || rest[0] === "-") && rest.length === 6) {
    return digitsAt(i + 1, i + 3) && s[i + 3] === ":" && digitsAt(i + 4, i + 6) && num(i + 1, i + 3) <= 23 && num(i + 4, i + 6) <= 59;
  }
  return false;
}

const iso = (at: string): string | undefined => (isRfc3339(at) ? at : undefined);

// goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS and text::clamp_chars (Unicode scalar values).
const NEEDS_YOU_SUMMARY_MAX_CHARS = 200;
const clampChars = (text: string, max: number): string => {
  const chars = Array.from(text);
  return chars.length > max ? chars.slice(0, max).join("") : text;
};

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
  lastSettledTurnId: Fold["lastSettledTurnId"];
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
      summary: clampChars(`Run ${runId} may not have reached the engine. Resend or drop it.`, NEEDS_YOU_SUMMARY_MAX_CHARS),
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
          // Stays when the text is edited, as the host keeps it.
          ...(line.quotedMessage !== undefined ? { quotedMessage: line.quotedMessage } : {}),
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
      w.lastSettledTurnId = line.runId;
      return;
    }
    default:
      return;
  }
}

function needsFoldNormalization(fold: Fold): boolean {
  if (fold.steeredInputs !== undefined && fold.steeredInputs.length === 0) return true;
  if (fold.pendingSteers !== undefined && fold.pendingSteers.length === 0) return true;
  if (fold.startingInputIds !== undefined) {
    if (fold.startingInputIds.length === 0) return true;
    for (const id of fold.startingInputIds) {
      if (!fold.queuedInputs.some((q) => q.inputId === id) || fold.activeRunInputIds.includes(id)) return true;
    }
  }
  return false;
}

/** Applies one log line to the queue fields of a `Fold` (fold.rs apply). Returns a new Fold; the input is not changed. */
export function applyQueueFoldLine(fold: Fold, line: LogLine): Fold {
  if (line.type === "checkpoint") return line.fold;
  // Fast paths for the high-frequency lines that never mutate queue arrays: avoids cloning 6+ arrays per line.
  if (!needsFoldNormalization(fold)) {
    switch (line.type) {
      case "item.completed": {
        const reached =
          fold.activeRunReachedEngine ||
          (line.runId !== null && line.runId !== undefined && fold.activeRunId === line.runId);
        return {
          ...fold,
          activeRunReachedEngine: reached,
          counters: { ...fold.counters, items: fold.counters.items + 1 },
        };
      }
      case "run.accepted": {
        if (fold.activeRunReachedEngine || line.runId === null || line.runId === undefined || fold.activeRunId !== line.runId) {
          return fold;
        }
        return { ...fold, activeRunReachedEngine: true };
      }
      case "input.steering":
      case "input.steer_read":
      case "input.accepted":
      case "input.changed":
      case "input.delivered":
      case "run.started":
      case "request.opened":
      case "request.resolved":
      case "run.finished":
        break;
      default:
        return fold;
    }
  }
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
    lastSettledTurnId: fold.lastSettledTurnId,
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
    lastSettledTurnId: _settled,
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
    ...(w.lastSettledTurnId !== undefined ? { lastSettledTurnId: w.lastSettledTurnId } : {}),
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
