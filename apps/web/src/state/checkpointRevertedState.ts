// Pure checkpoint reverted-epoch transition, lookup, and localStorage persistence model.
// Each completed turn captures an immutable snapshot on disk whose edits reflect whatever
// reverted epochs were active when that turn executed.

export interface RevertedTurnEpoch {
  /** Target turn files were reverted to (0 = thread start, k = turn k). Turns strictly after this up to `upToTurn` were reverted. */
  readonly targetTurn: number;
  /** Upper bound of turns in this epoch so later new turns are never marked reverted. */
  readonly upToTurn: number | null;
  /** Exact run IDs known to be reverted in this epoch. */
  readonly revertedRunIds: ReadonlyArray<string>;
}

export interface CheckpointBaseEpochsRange {
  /** First turn captured with these inherited reverted epochs (inclusive). */
  readonly fromTurn: number;
  /** Last turn captured with these inherited reverted epochs (inclusive). */
  readonly toTurn: number;
  /** Reverted epochs already absent on disk when turns [fromTurn..toTurn] were captured. */
  readonly epochs: ReadonlyArray<RevertedTurnEpoch>;
}

export interface ThreadCheckpointHistory {
  /** Highest turn count observed when active reverted state last changed. */
  readonly watermarkTurn: number;
  /** Immutable map from captured turn ranges to the reverted epochs absent in those snapshots. */
  readonly baseEpochsByRange: ReadonlyArray<CheckpointBaseEpochsRange>;
}

export interface ThreadRevertedState {
  /** Active reverted turn epochs currently reflected on disk (ordered oldest to newest). */
  readonly epochs: ReadonlyArray<RevertedTurnEpoch>;
  /** Highest turn count observed when `epochs` was recorded; newer turns inherit `epochs` as their captured base. */
  readonly watermarkTurn?: number | undefined;
  /** Immutable history of reverted epochs already absent when later turns [fromTurn..toTurn] were captured. */
  readonly checkpointBaseEpochs?: ReadonlyArray<CheckpointBaseEpochsRange> | undefined;
}

interface PersistedThreadRevertedRecord {
  readonly active: ThreadRevertedState | null;
  readonly undoSlot: ThreadRevertedState | null;
  readonly history?: ThreadCheckpointHistory | null | undefined;
}

const REVERTED_STORAGE_KEY = "goat2:reverted-checkpoints:v1";
const MAX_PERSISTED_REVERT_ENTRIES = 1024;

function areRevertedEpochListsEqual(
  a: ReadonlyArray<RevertedTurnEpoch>,
  b: ReadonlyArray<RevertedTurnEpoch>,
): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const left = a[i];
    const right = b[i];
    if (!left || !right) return false;
    if (
      left.targetTurn !== right.targetTurn ||
      left.upToTurn !== right.upToTurn ||
      left.revertedRunIds.length !== right.revertedRunIds.length
    ) {
      return false;
    }
    for (let j = 0; j < left.revertedRunIds.length; j += 1) {
      if (left.revertedRunIds[j] !== right.revertedRunIds[j]) return false;
    }
  }
  return true;
}

function sanitizeRevertedEpoch(raw: unknown): RevertedTurnEpoch | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const candidate = raw as Record<string, unknown>;
  if (
    typeof candidate.targetTurn !== "number" ||
    !Number.isInteger(candidate.targetTurn) ||
    candidate.targetTurn < 0
  ) {
    return null;
  }
  let upToTurn: number | null;
  if (candidate.upToTurn === null || candidate.upToTurn === undefined) {
    upToTurn = null;
  } else if (
    typeof candidate.upToTurn === "number" &&
    Number.isInteger(candidate.upToTurn) &&
    candidate.upToTurn > 0
  ) {
    upToTurn = candidate.upToTurn;
  } else {
    return null;
  }
  const revertedRunIds = Array.isArray(candidate.revertedRunIds)
    ? candidate.revertedRunIds.filter((id): id is string => typeof id === "string" && id.length > 0)
    : [];
  if (upToTurn === null && revertedRunIds.length === 0) return null;
  return {
    targetTurn: candidate.targetTurn,
    upToTurn,
    revertedRunIds,
  };
}

function sanitizeCheckpointBaseRange(raw: unknown): CheckpointBaseEpochsRange | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const candidate = raw as Record<string, unknown>;
  if (
    typeof candidate.fromTurn !== "number" ||
    !Number.isInteger(candidate.fromTurn) ||
    candidate.fromTurn < 1 ||
    typeof candidate.toTurn !== "number" ||
    !Number.isInteger(candidate.toTurn) ||
    candidate.toTurn < candidate.fromTurn ||
    !Array.isArray(candidate.epochs)
  ) {
    return null;
  }
  const epochs: RevertedTurnEpoch[] = [];
  for (const entry of candidate.epochs.slice(0, MAX_PERSISTED_REVERT_ENTRIES)) {
    const sanitized = sanitizeRevertedEpoch(entry);
    if (sanitized) epochs.push(sanitized);
  }
  if (epochs.length === 0) return null;
  return {
    fromTurn: candidate.fromTurn,
    toTurn: candidate.toTurn,
    epochs,
  };
}

function sanitizeCheckpointHistory(raw: unknown): ThreadCheckpointHistory | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const candidate = raw as Record<string, unknown>;
  if (
    typeof candidate.watermarkTurn !== "number" ||
    !Number.isInteger(candidate.watermarkTurn) ||
    candidate.watermarkTurn < 0
  ) {
    return null;
  }
  const baseEpochsByRange: CheckpointBaseEpochsRange[] = [];
  if (Array.isArray(candidate.baseEpochsByRange)) {
    for (const entry of candidate.baseEpochsByRange.slice(-MAX_PERSISTED_REVERT_ENTRIES)) {
      const sanitized = sanitizeCheckpointBaseRange(entry);
      if (sanitized) baseEpochsByRange.push(sanitized);
    }
  }
  if (candidate.watermarkTurn === 0 && baseEpochsByRange.length === 0) return null;
  return {
    watermarkTurn: candidate.watermarkTurn,
    baseEpochsByRange,
  };
}

function sanitizeStoredRevertedState(raw: unknown): ThreadRevertedState | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const candidate = raw as Record<string, unknown>;
  if (Array.isArray(candidate.epochs)) {
    const epochs: RevertedTurnEpoch[] = [];
    for (const entry of candidate.epochs.slice(0, MAX_PERSISTED_REVERT_ENTRIES)) {
      const sanitized = sanitizeRevertedEpoch(entry);
      if (sanitized) epochs.push(sanitized);
    }
    if (epochs.length === 0) return null;
    const watermarkTurn =
      typeof candidate.watermarkTurn === "number" &&
      Number.isInteger(candidate.watermarkTurn) &&
      candidate.watermarkTurn >= 0
        ? candidate.watermarkTurn
        : undefined;
    const checkpointBaseEpochs: CheckpointBaseEpochsRange[] = [];
    if (Array.isArray(candidate.checkpointBaseEpochs)) {
      for (const entry of candidate.checkpointBaseEpochs.slice(-MAX_PERSISTED_REVERT_ENTRIES)) {
        const sanitized = sanitizeCheckpointBaseRange(entry);
        if (sanitized) checkpointBaseEpochs.push(sanitized);
      }
    }
    return {
      epochs,
      ...(watermarkTurn !== undefined ? { watermarkTurn } : {}),
      ...(checkpointBaseEpochs.length > 0 ? { checkpointBaseEpochs } : {}),
    };
  }
  // Backward-compatible read of single-epoch stored records.
  const single = sanitizeRevertedEpoch(candidate);
  return single ? { epochs: [single] } : null;
}

function sanitizePersistedRecord(raw: unknown): PersistedThreadRevertedRecord | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const candidate = raw as Record<string, unknown>;
  if ("active" in candidate || "undoSlot" in candidate || "history" in candidate) {
    const active =
      candidate.active === null || candidate.active === undefined
        ? null
        : sanitizeStoredRevertedState(candidate.active);
    const undoSlot =
      candidate.undoSlot === null || candidate.undoSlot === undefined
        ? null
        : sanitizeStoredRevertedState(candidate.undoSlot);
    const history =
      candidate.history === null || candidate.history === undefined
        ? null
        : sanitizeCheckpointHistory(candidate.history);
    if (active === null && undoSlot === null && history === null) return null;
    return { active, undoSlot, ...(history ? { history } : {}) };
  }
  const legacyActive = sanitizeStoredRevertedState(candidate);
  return legacyActive ? { active: legacyActive, undoSlot: null } : null;
}

export function loadPersistedRevertedState(): {
  readonly activeByThread: Readonly<Record<string, ThreadRevertedState>>;
  readonly undoSlotByThread: Readonly<Record<string, ThreadRevertedState>>;
  readonly historyByThread: Readonly<Record<string, ThreadCheckpointHistory>>;
} {
  if (typeof window === "undefined") {
    return { activeByThread: {}, undoSlotByThread: {}, historyByThread: {} };
  }
  try {
    const raw = window.localStorage.getItem(REVERTED_STORAGE_KEY);
    if (!raw) return { activeByThread: {}, undoSlotByThread: {}, historyByThread: {} };
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { activeByThread: {}, undoSlotByThread: {}, historyByThread: {} };
    }
    const activeByThread: Record<string, ThreadRevertedState> = {};
    const undoSlotByThread: Record<string, ThreadRevertedState> = {};
    const historyByThread: Record<string, ThreadCheckpointHistory> = {};
    for (const [threadId, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (threadId === "__proto__" || threadId === "constructor" || threadId === "prototype") {
        continue;
      }
      const record = sanitizePersistedRecord(value);
      if (!record) continue;
      if (record.active) activeByThread[threadId] = record.active;
      if (record.undoSlot) undoSlotByThread[threadId] = record.undoSlot;
      if (record.history) historyByThread[threadId] = record.history;
    }
    return { activeByThread, undoSlotByThread, historyByThread };
  } catch {
    return { activeByThread: {}, undoSlotByThread: {}, historyByThread: {} };
  }
}

export function persistRevertedState(
  activeByThread: Readonly<Record<string, ThreadRevertedState>>,
  undoSlotByThread: Readonly<Record<string, ThreadRevertedState>>,
  historyByThread: Readonly<Record<string, ThreadCheckpointHistory>>,
): void {
  if (typeof window === "undefined") return;
  try {
    const threadIds = new Set([
      ...Object.keys(activeByThread),
      ...Object.keys(undoSlotByThread),
      ...Object.keys(historyByThread),
    ]);
    if (threadIds.size === 0) {
      window.localStorage.removeItem(REVERTED_STORAGE_KEY);
      return;
    }
    const payload: Record<string, PersistedThreadRevertedRecord> = {};
    for (const threadId of threadIds) {
      const active = activeByThread[threadId] ?? null;
      const undoSlot = undoSlotByThread[threadId] ?? null;
      const history = historyByThread[threadId] ?? null;
      if (active !== null || undoSlot !== null || history !== null) {
        payload[threadId] = { active, undoSlot, ...(history ? { history } : {}) };
      }
    }
    window.localStorage.setItem(REVERTED_STORAGE_KEY, JSON.stringify(payload));
  } catch {
    // Best-effort persistence only.
  }
}

/**
 * Computes the next active reverted state and updated immutable checkpoint capture history
 * after restoring checkpoint `effectiveTurn`.
 *
 * Every newly completed turn `(prevWatermark, observedTurn]` ran while `previous.epochs` was
 * active on disk, so those turns' immutable snapshots permanently lack `previous.epochs`.
 * Restoring any checkpoint `effectiveTurn` therefore reflects:
 * 1. The reverted epochs already absent when `effectiveTurn` itself was captured, plus
 * 2. Any turns strictly after `effectiveTurn` up through `upToTurn`.
 */
export function computeCheckpointRevertTransition(input: {
  readonly previous: ThreadRevertedState | null;
  readonly history?: ThreadCheckpointHistory | null | undefined;
  readonly effectiveTurn: number;
  readonly upToTurn: number | null;
  readonly revertedRunIds: ReadonlyArray<string>;
}): {
  readonly nextState: ThreadRevertedState | null;
  readonly nextHistory: ThreadCheckpointHistory;
} {
  const { previous, history, effectiveTurn, upToTurn, revertedRunIds } = input;
  const hasExplicitHistory =
    history !== undefined && history !== null
      ? true
      : previous?.watermarkTurn !== undefined || previous?.checkpointBaseEpochs !== undefined;
  const prevRanges = history?.baseEpochsByRange ?? previous?.checkpointBaseEpochs ?? [];
  const inferredWatermark = previous
    ? previous.epochs.reduce((max, epoch) => Math.max(max, epoch.upToTurn ?? 0, epoch.targetTurn), 0)
    : 0;
  const prevWatermark = Math.max(
    history?.watermarkTurn ?? 0,
    previous?.watermarkTurn ?? 0,
    inferredWatermark,
  );
  const observedTurn = Math.max(prevWatermark, effectiveTurn, upToTurn ?? 0);

  const nextRanges: CheckpointBaseEpochsRange[] = [...prevRanges];
  if (observedTurn > prevWatermark && previous && previous.epochs.length > 0) {
    const fromTurn = prevWatermark + 1;
    const lastRange = nextRanges.at(-1);
    if (
      lastRange &&
      lastRange.toTurn + 1 === fromTurn &&
      areRevertedEpochListsEqual(lastRange.epochs, previous.epochs)
    ) {
      nextRanges[nextRanges.length - 1] = {
        fromTurn: lastRange.fromTurn,
        toTurn: observedTurn,
        epochs: lastRange.epochs,
      };
    } else {
      nextRanges.push({
        fromTurn,
        toTurn: observedTurn,
        epochs: previous.epochs,
      });
    }
  }
  const nextHistory: ThreadCheckpointHistory = {
    watermarkTurn: observedTurn,
    baseEpochsByRange: nextRanges,
  };

  let preserved: ReadonlyArray<RevertedTurnEpoch> = [];
  let matchedRange: CheckpointBaseEpochsRange | undefined;
  for (let i = nextRanges.length - 1; i >= 0; i -= 1) {
    const range = nextRanges[i];
    if (range && effectiveTurn >= range.fromTurn && effectiveTurn <= range.toTurn) {
      matchedRange = range;
      break;
    }
  }
  if (matchedRange) {
    preserved = matchedRange.epochs;
  } else if (!hasExplicitHistory && previous) {
    preserved = previous.epochs.filter((epoch) => epoch.upToTurn !== null && epoch.upToTurn < effectiveTurn);
  }

  const hasNewReverts =
    revertedRunIds.length > 0 || (upToTurn !== null && upToTurn > effectiveTurn);
  const nextEpochs = hasNewReverts
    ? [
        ...preserved,
        {
          targetTurn: effectiveTurn,
          upToTurn,
          revertedRunIds: Array.from(new Set(revertedRunIds)),
        },
      ]
    : [...preserved];

  const nextState: ThreadRevertedState | null =
    nextEpochs.length > 0
      ? {
          epochs: nextEpochs,
          watermarkTurn: observedTurn,
          ...(nextRanges.length > 0 ? { checkpointBaseEpochs: nextRanges } : {}),
        }
      : null;

  return { nextState, nextHistory };
}

/**
 * Computes the next reverted epoch list after restoring checkpoint `effectiveTurn`.
 */
export function applyRevertedCheckpoint(input: {
  readonly previous: ThreadRevertedState | null;
  readonly history?: ThreadCheckpointHistory | null | undefined;
  readonly effectiveTurn: number;
  readonly upToTurn: number | null;
  readonly revertedRunIds: ReadonlyArray<string>;
}): ThreadRevertedState | null {
  return computeCheckpointRevertTransition(input).nextState;
}

/** Returns true when a turn diff summary's files were reverted by a checkpoint rollback. */
export function isTurnSummaryReverted(
  turnSummary: {
    readonly runId: string;
    readonly checkpointTurnCount: number;
    readonly checkpointRef?: string | undefined;
    readonly reverted?: boolean | undefined;
  },
  revertedState: ThreadRevertedState | null | undefined,
): boolean {
  if (turnSummary.reverted === true) return true;
  if (!revertedState || revertedState.epochs.length === 0) return false;
  const rawRefRunId =
    typeof turnSummary.checkpointRef === "string" && turnSummary.checkpointRef.startsWith("turn:")
      ? turnSummary.checkpointRef.slice(5)
      : null;
  for (const epoch of revertedState.epochs) {
    if (epoch.revertedRunIds.includes(turnSummary.runId)) return true;
    if (rawRefRunId !== null && epoch.revertedRunIds.includes(rawRefRunId)) return true;
    if (
      epoch.upToTurn !== null &&
      turnSummary.checkpointTurnCount > 0 &&
      turnSummary.checkpointTurnCount > epoch.targetTurn &&
      turnSummary.checkpointTurnCount <= epoch.upToTurn
    ) {
      return true;
    }
  }
  return false;
}
