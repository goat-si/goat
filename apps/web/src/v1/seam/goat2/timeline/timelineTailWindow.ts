// Bottom-tail hydration window for long desktop timelines (200-300+ turns / thousands of lines).
// Keeps initial mount bounded to a compact recent tail while small/medium threads pass through untouched.
import type { LogLine } from "../../../../host/wire.ts";

/** Threads with at most this many turns (and <= INITIAL_TAIL_MAX_LINES) render every line directly. */
export const INITIAL_TAIL_TURN_THRESHOLD = 20;
/** Default number of recent turns hydrated on initial mount when a thread exceeds the threshold. */
export const INITIAL_TAIL_TURNS = 16;
/** Maximum line count allowed before tail windowing engages on multi-turn threads. */
export const INITIAL_TAIL_MAX_LINES = 240;
/** Number of additional older turns revealed per local "Load earlier" expansion step. */
export const LOAD_EARLIER_TURN_STEP = 20;

export interface TurnBoundary {
  /** First line index belonging to this turn (includes its earliest referenced input.accepted). */
  readonly startIndex: number;
  /** Index of the turn's run.started line. */
  readonly runStartIndex: number;
  /** Sequence number at startIndex. */
  readonly startSeq: number;
}

/**
 * Finds clean turn-start boundaries across `lines`.
 * Each boundary includes the `input.accepted` lines referenced by that turn's `run.started`,
 * and snaps back to the last checkpoint at or before that input (or the enclosing run's start
 * when a queued follow-up arrived mid-run with no intermediate checkpoint), preserving G28's
 * "turns whole" invariant so an earlier run is never sliced mid-turn.
 */
export function findTurnBoundaries(lines: ReadonlyArray<LogLine>): TurnBoundary[] {
  const inputIndexById = new Map<string, number>();
  const checkpointIndices: number[] = [];
  const runSpans: Array<{ readonly startIndex: number; readonly runStartIndex: number; endIndex: number }> = [];
  const openRunById = new Map<string, number>();
  const boundaries: TurnBoundary[] = [];

  const lastCheckpointAtOrBefore = (idx: number): number | null => {
    let lo = 0;
    let hi = checkpointIndices.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      const cpIdx = checkpointIndices[mid]!;
      if (cpIdx <= idx) lo = mid + 1;
      else hi = mid;
    }
    return lo > 0 ? checkpointIndices[lo - 1]! : null;
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (!line) continue;
    if (line.type === "checkpoint") {
      checkpointIndices.push(i);
      continue;
    }
    if (line.type === "input.accepted") {
      if (!inputIndexById.has(line.inputId)) {
        inputIndexById.set(line.inputId, i);
      }
      continue;
    }
    if (line.type === "run.finished") {
      const spanIdx = openRunById.get(line.runId);
      if (spanIdx !== undefined) {
        runSpans[spanIdx]!.endIndex = i;
        openRunById.delete(line.runId);
      }
      continue;
    }
    if (line.type === "run.started") {
      let startIndex = i;
      for (const inputId of line.inputIds) {
        const acceptedIdx = inputIndexById.get(inputId);
        if (acceptedIdx !== undefined && acceptedIdx < startIndex) {
          startIndex = acceptedIdx;
        }
      }
      // Snap to the last checkpoint at or before the turn's earliest input (matching G28 /
      // collect_fresh_tail) when one exists, and never cut inside an enclosing earlier run whose
      // follow-up input was queued mid-run.
      const cpIdx = lastCheckpointAtOrBefore(startIndex);
      if (cpIdx !== null) {
        startIndex = cpIdx;
      }
      let expanded = true;
      while (expanded) {
        expanded = false;
        for (let s = runSpans.length - 1; s >= 0; s--) {
          const span = runSpans[s]!;
          if (span.endIndex < startIndex) break;
          if (span.runStartIndex < startIndex && startIndex <= span.endIndex) {
            const enclosingStart = Math.min(span.startIndex, startIndex);
            const enclosingCp = lastCheckpointAtOrBefore(enclosingStart);
            const nextStart = enclosingCp !== null ? Math.min(enclosingCp, enclosingStart) : enclosingStart;
            if (nextStart < startIndex) {
              startIndex = nextStart;
              expanded = true;
            }
          }
        }
      }
      const prev = boundaries.at(-1);
      if (prev && startIndex < prev.startIndex) {
        startIndex = prev.startIndex;
      }
      runSpans.push({ startIndex, runStartIndex: i, endIndex: lines.length - 1 });
      openRunById.set(line.runId, runSpans.length - 1);
      const startLine = lines[startIndex];
      if (startLine && (!prev || prev.startIndex !== startIndex)) {
        boundaries.push({ startIndex, runStartIndex: i, startSeq: startLine.seq });
      }
    }
  }

  return boundaries;
}

/**
 * Computes the initial bottom-tail start sequence number for a thread's lines.
 * Returns `null` when the thread is small/medium and should render all lines directly.
 */
export function computeInitialTailStartSeq(
  lines: ReadonlyArray<LogLine>,
  options?: {
    readonly turnThreshold?: number;
    readonly initialTurns?: number;
    readonly maxLines?: number;
  },
): number | null {
  if (lines.length === 0) return null;
  const turnThreshold = options?.turnThreshold ?? INITIAL_TAIL_TURN_THRESHOLD;
  const initialTurns = options?.initialTurns ?? INITIAL_TAIL_TURNS;
  const maxLines = options?.maxLines ?? INITIAL_TAIL_MAX_LINES;

  const boundaries = findTurnBoundaries(lines);
  const exceedsTurns = boundaries.length > turnThreshold;
  const exceedsLines = lines.length > maxLines && boundaries.length > 4;
  if (!exceedsTurns && !exceedsLines) {
    return null;
  }

  let targetBoundaryIndex = Math.max(0, boundaries.length - initialTurns);
  // If the selected turn tail still exceeds maxLines, tighten at turn boundaries while keeping at least 4 turns.
  const minKeptTurns = Math.min(4, boundaries.length);
  const maxBoundaryIndex = Math.max(0, boundaries.length - minKeptTurns);
  while (
    targetBoundaryIndex < maxBoundaryIndex &&
    lines.length - (boundaries[targetBoundaryIndex]?.startIndex ?? 0) > maxLines
  ) {
    targetBoundaryIndex += 1;
  }

  const chosen = boundaries[targetBoundaryIndex];
  if (!chosen || chosen.startIndex <= 0) {
    return null;
  }
  return chosen.startSeq;
}

/**
 * Slices `lines` starting from `minVisibleSeq` (inclusive).
 * Returns the original `lines` reference unchanged when no lines are hidden.
 */
export function sliceTailLines(
  lines: ReadonlyArray<LogLine>,
  minVisibleSeq: number | null,
): {
  readonly visibleLines: ReadonlyArray<LogLine>;
  readonly hiddenLineCount: number;
  readonly startIndex: number;
} {
  if (minVisibleSeq === null || lines.length === 0) {
    return { visibleLines: lines, hiddenLineCount: 0, startIndex: 0 };
  }
  const first = lines[0];
  if (first && first.seq >= minVisibleSeq) {
    return { visibleLines: lines, hiddenLineCount: 0, startIndex: 0 };
  }

  // Binary search for the first line with seq >= minVisibleSeq (lines are ascending by seq).
  let lo = 0;
  let hi = lines.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const midLine = lines[mid];
    if (midLine && midLine.seq < minVisibleSeq) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }

  if (lo <= 0) {
    return { visibleLines: lines, hiddenLineCount: 0, startIndex: 0 };
  }
  if (lo >= lines.length) {
    // Thread lines reset/shifted away from the old window; fall back cleanly to showing all lines.
    return { visibleLines: lines, hiddenLineCount: 0, startIndex: 0 };
  }
  return {
    visibleLines: lines.slice(lo),
    hiddenLineCount: lo,
    startIndex: lo,
  };
}

/**
 * Computes the next (earlier) `minVisibleSeq` when expanding the local tail window by `stepTurns`.
 * Returns `null` once the entire local line buffer is revealed.
 */
export function expandTailStartSeq(
  lines: ReadonlyArray<LogLine>,
  currentMinVisibleSeq: number | null,
  stepTurns = LOAD_EARLIER_TURN_STEP,
): number | null {
  if (currentMinVisibleSeq === null || lines.length === 0) {
    return null;
  }
  const boundaries = findTurnBoundaries(lines);
  if (boundaries.length === 0) {
    return null;
  }

  // Find the first boundary currently visible (>= currentMinVisibleSeq).
  let currentBoundaryIdx = boundaries.findIndex((b) => b.startSeq >= currentMinVisibleSeq);
  if (currentBoundaryIdx === -1) {
    currentBoundaryIdx = boundaries.length;
  }
  const nextBoundaryIdx = currentBoundaryIdx - Math.max(1, stepTurns);
  if (nextBoundaryIdx <= 0) {
    return null;
  }
  const target = boundaries[nextBoundaryIdx];
  return target && target.startIndex > 0 ? target.startSeq : null;
}
