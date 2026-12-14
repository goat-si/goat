import type { EnvironmentId, ThreadId } from "@goat2/contracts";

export interface TerminalGridSize {
  readonly cols: number;
  readonly rows: number;
}

export interface TerminalUiStateTarget {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly terminalId: string;
}

/** Terminals whose last grid is remembered for the next spawn or reopen; the least recently sized go first. */
export const MAX_CACHED_TERMINAL_GRID_SIZES = 64;

const terminalGridSizeCache = new Map<string, TerminalGridSize>();

function terminalUiStateKey(target: TerminalUiStateTarget): string {
  return `${target.environmentId}:${target.threadId}:${target.terminalId}`;
}

export function getCachedTerminalGridSize(target: TerminalUiStateTarget): TerminalGridSize | null {
  return terminalGridSizeCache.get(terminalUiStateKey(target)) ?? null;
}

export function cacheTerminalGridSize(
  target: TerminalUiStateTarget,
  size: TerminalGridSize,
): TerminalGridSize {
  const normalized = {
    cols: Math.max(1, Math.floor(size.cols)),
    rows: Math.max(1, Math.floor(size.rows)),
  };
  const key = terminalUiStateKey(target);
  // Map order is insertion order: re-inserting makes this terminal the most recently sized.
  terminalGridSizeCache.delete(key);
  terminalGridSizeCache.set(key, normalized);
  while (terminalGridSizeCache.size > MAX_CACHED_TERMINAL_GRID_SIZES) {
    const oldest = terminalGridSizeCache.keys().next();
    if (oldest.done === true) break;
    terminalGridSizeCache.delete(oldest.value);
  }
  return normalized;
}

export function resetTerminalUiStateCaches() {
  terminalGridSizeCache.clear();
}

/**
 * Returns true when the phone's fitted grid differs from the host's active shared PTY grid
 * (or the host explicitly reports another viewer leads size control), so the user can tap
 * to fit the PTY to phone width.
 */
export function shouldShowFitTerminalPill(input: {
  readonly sharedGrid: TerminalGridSize | null;
  readonly localGrid: TerminalGridSize | null;
  readonly leads?: boolean | undefined;
  readonly canOperate: boolean;
  readonly isRunning: boolean;
}): boolean {
  if (!input.canOperate || !input.isRunning || input.localGrid === null) {
    return false;
  }
  if (input.leads === false) {
    return true;
  }
  if (input.sharedGrid === null) {
    return false;
  }
  return (
    input.sharedGrid.cols !== input.localGrid.cols ||
    input.sharedGrid.rows !== input.localGrid.rows
  );
}
