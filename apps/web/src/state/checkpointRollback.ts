// GOAT 2 seam: Checkpoint rollback state, diff-panel revision epoch, thread turn-checkpoint
// discovery, durable Undo hydration, fresh restoreSafety checks, and revert_checkpoint / undo RPC orchestration.
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { create } from "zustand";
import { visibleTimeout } from "../lib/visibleInterval.ts";
import type { HostClient } from "../host/client.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import { effectiveWritableThreadCwd } from "../host/threadCwd.ts";
import type {
  CheckpointRestoreSafety,
  CheckpointRevertResult,
  DiffList,
  TurnCheckpoint,
} from "../host/wire.ts";
import { webT, type WebTranslationKey } from "../i18n/index.ts";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";
import { holdShownThread, onlyShownThreads, resetDroppedEpochs, withNewestThread, withNextEpoch } from "./checkpointThreadLimit.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { backgroundDiff, isBusyDiffError } from "../timeline/backgroundDiff.ts";
import {
  applyRevertedCheckpoint,
  computeCheckpointRevertTransition,
  isTurnSummaryReverted,
  loadPersistedRevertedState,
  persistRevertedState,
  type CheckpointBaseEpochsRange,
  type RevertedTurnEpoch,
  type ThreadCheckpointHistory,
  type ThreadRevertedState,
} from "./checkpointRevertedState.ts";

export { applyRevertedCheckpoint, computeCheckpointRevertTransition, isTurnSummaryReverted };
export type {
  CheckpointBaseEpochsRange,
  CheckpointRestoreSafety,
  RevertedTurnEpoch,
  ThreadCheckpointHistory,
  ThreadRevertedState,
};

/** Extracts optional external-edit restore safety metadata from a host `DiffList` response. */
export function readDiffListRestoreSafety(
  list: DiffList | null | undefined,
): CheckpointRestoreSafety | null {
  if (!list?.restoreSafety || typeof list.restoreSafety.externalEditCount !== "number") {
    return null;
  }
  return list.restoreSafety;
}

/** Extracts optional durable undo availability from a host `DiffList` response. */
export function readDiffListHasUndo(list: DiffList | null | undefined): boolean | undefined {
  if (!list) return undefined;
  return typeof list.hasUndo === "boolean" ? list.hasUndo : undefined;
}

export interface ThreadUndoState {
  readonly targetTurn?: number;
  readonly label: string;
  /** True when hydrated from host durable `DiffList.hasUndo` across reload. */
  readonly durable?: boolean;
  /** Snapshot of the thread card's run marker at rollback time; any newer turn expires this undo. */
  readonly runMarker: string;
  /** Completed run count at rollback time when known by the caller. */
  readonly completedRunCount?: number;
  /** checkpoint_restore record (part 2-02 §3.2): the strip's Undo and Redo send it as checkpoint_redo's redoId. */
  readonly redoId?: string;
  /** "restored": the strip offers Undo; "undone": the files from before the restore are back and it offers Redo. */
  readonly redoPhase?: "restored" | "undone";
}

/**
 * Computes a stable run-progress marker from a thread card so rollback Undo expires the moment a
 * new turn starts or finishes.
 */
export function currentThreadUndoMarker(
  card: {
    readonly activeRunId?: string | null;
    readonly lastRun?: { readonly runId?: string | null; readonly finishedAt?: string | null } | null;
  } | null,
): string {
  const active = card?.activeRunId ?? "";
  const lastRunId = card?.lastRun?.runId ?? "";
  const lastFinished = card?.lastRun?.finishedAt ?? "";
  return `${active}|${lastRunId}|${lastFinished}`;
}

export function isUndoStateValidForThread(
  undoState: ThreadUndoState | null,
  cardMarker: string,
  completedRunCount?: number,
): undoState is ThreadUndoState {
  if (undoState === null) return false;
  if (undoState.runMarker !== cardMarker) return false;
  if (
    undoState.completedRunCount !== undefined &&
    completedRunCount !== undefined &&
    undoState.completedRunCount !== completedRunCount
  ) {
    return false;
  }
  return true;
}

function readClientThreadRunMarker(client: HostClient, threadId: string): string {
  const card = client.getSnapshot().state.cards[threadId] ?? null;
  return currentThreadUndoMarker(card);
}

export interface ThreadCheckpointsCache {
  readonly turns: ReadonlyArray<TurnCheckpoint>;
  readonly isGitRepo: boolean;
  readonly loaded?: boolean;
  readonly error?: string | null;
  readonly hasUndo?: boolean;
  readonly restoreSafety?: CheckpointRestoreSafety | null;
}

interface CheckpointRollbackStoreState {
  /** Monotonic per-thread counter bumped on rollback or undo so DiffPanel refreshes immediately. */
  readonly diffEpochByThread: Readonly<Record<string, number>>;
  /** True while a revert_checkpoint (or undo) command is in flight for a thread. */
  readonly revertingByThread: Readonly<Record<string, boolean>>;
  /** Available pre-revert safety snapshot per thread for the inline Undo strip above the composer. */
  readonly undoByThread: Readonly<Record<string, ThreadUndoState>>;
  /** Threads whose durable Undo strip was explicitly dismissed during this session. */
  readonly dismissedUndoByThread: Readonly<Record<string, boolean>>;
  /** Latest host vcs_diff turn checkpoints per thread (for accurate turn-number mapping). */
  readonly checkpointsByThread: Readonly<Record<string, ThreadCheckpointsCache>>;
  /** Checkpoint-reverted turn epochs per thread (independent of Undo banner dismissal). */
  readonly revertedByThread: Readonly<Record<string, ThreadRevertedState>>;
  /** Alternate reverted state matching host `undo_ref` so Undo and Undo-of-Undo swap cleanly across reloads. */
  readonly undoneRevertedByThread: Readonly<Record<string, ThreadRevertedState>>;
  /** Immutable per-thread history of which reverted epochs were already absent when later checkpoints were captured. */
  readonly revertedHistoryByThread: Readonly<Record<string, ThreadCheckpointHistory>>;
  bumpDiffEpoch: (threadId: string) => void;
  setReverting: (threadId: string, reverting: boolean) => void;
  setUndoAvailable: (threadId: string, undo: ThreadUndoState) => void;
  clearUndoAvailable: (threadId: string, options?: { readonly dismissed?: boolean }) => void;
  setThreadCheckpoints: (threadId: string, cache: ThreadCheckpointsCache) => void;
  setRevertedState: (
    threadId: string,
    reverted: ThreadRevertedState | null,
    history?: ThreadCheckpointHistory | null,
  ) => void;
  undoRevertedState: (threadId: string) => void;
  resetForTests: () => void;
}

const initialPersistedReverted = loadPersistedRevertedState();

export const useCheckpointRollbackStore = create<CheckpointRollbackStoreState>((set) => ({
  diffEpochByThread: {},
  revertingByThread: {},
  undoByThread: {},
  dismissedUndoByThread: {},
  checkpointsByThread: {},
  revertedByThread: initialPersistedReverted.activeByThread,
  undoneRevertedByThread: initialPersistedReverted.undoSlotByThread,
  revertedHistoryByThread: initialPersistedReverted.historyByThread,
  bumpDiffEpoch: (threadId) =>
    set((state) => ({ diffEpochByThread: withNextEpoch(state.diffEpochByThread, threadId) })),
  setReverting: (threadId, reverting) =>
    set((state) => {
      if (state.revertingByThread[threadId] === reverting) return state;
      return {
        revertingByThread: withNewestThread(state.revertingByThread, threadId, reverting),
      };
    }),
  setUndoAvailable: (threadId, undo) =>
    set((state) => {
      const { [threadId]: _undismissed, ...restDismissed } = state.dismissedUndoByThread;
      return {
        undoByThread: withNewestThread(state.undoByThread, threadId, undo),
        dismissedUndoByThread: restDismissed,
      };
    }),
  clearUndoAvailable: (threadId, options) =>
    set((state) => {
      const hasUndoEntry = threadId in state.undoByThread;
      const nextDismissed = options?.dismissed
        ? withNewestThread(state.dismissedUndoByThread, threadId, true)
        : (() => {
            if (!(threadId in state.dismissedUndoByThread)) return state.dismissedUndoByThread;
            const { [threadId]: _gone, ...rest } = state.dismissedUndoByThread;
            return rest;
          })();
      if (!hasUndoEntry && nextDismissed === state.dismissedUndoByThread) return state;
      const { [threadId]: _gone, ...restUndo } = state.undoByThread;
      return {
        undoByThread: restUndo,
        dismissedUndoByThread: nextDismissed,
      };
    }),
  setThreadCheckpoints: (threadId, cache) =>
    set((state) => ({ checkpointsByThread: withNewestThread(state.checkpointsByThread, threadId, cache) })),
  setRevertedState: (threadId, reverted, history) =>
    set((state) => {
      const prevActive = state.revertedByThread[threadId];
      let nextActive: Record<string, ThreadRevertedState>;
      if (reverted && reverted.epochs.length > 0) {
        nextActive = {
          ...state.revertedByThread,
          [threadId]: reverted,
        };
      } else {
        const { [threadId]: _gone, ...rest } = state.revertedByThread;
        nextActive = rest;
      }
      let nextUndoSlot: Record<string, ThreadRevertedState>;
      if (prevActive) {
        nextUndoSlot = {
          ...state.undoneRevertedByThread,
          [threadId]: prevActive,
        };
      } else {
        const { [threadId]: _goneSlot, ...restSlot } = state.undoneRevertedByThread;
        nextUndoSlot = restSlot;
      }
      const nextHistory: Record<string, ThreadCheckpointHistory> = { ...state.revertedHistoryByThread };
      if (history && (history.watermarkTurn > 0 || history.baseEpochsByRange.length > 0)) {
        nextHistory[threadId] = history;
      } else if (reverted && (reverted.watermarkTurn !== undefined || (reverted.checkpointBaseEpochs?.length ?? 0) > 0)) {
        nextHistory[threadId] = {
          watermarkTurn: reverted.watermarkTurn ?? 0,
          baseEpochsByRange: reverted.checkpointBaseEpochs ?? [],
        };
      } else if (history === null) {
        delete nextHistory[threadId];
      }
      persistRevertedState(nextActive, nextUndoSlot, nextHistory);
      return {
        revertedByThread: nextActive,
        undoneRevertedByThread: nextUndoSlot,
        revertedHistoryByThread: nextHistory,
      };
    }),
  undoRevertedState: (threadId) =>
    set((state) => {
      const currentActive = state.revertedByThread[threadId];
      const currentUndoSlot = state.undoneRevertedByThread[threadId];
      if (!currentActive && !currentUndoSlot) return state;
      let nextActive: Record<string, ThreadRevertedState>;
      if (currentUndoSlot) {
        nextActive = {
          ...state.revertedByThread,
          [threadId]: currentUndoSlot,
        };
      } else {
        const { [threadId]: _gone, ...rest } = state.revertedByThread;
        nextActive = rest;
      }
      let nextUndoSlot: Record<string, ThreadRevertedState>;
      if (currentActive) {
        nextUndoSlot = {
          ...state.undoneRevertedByThread,
          [threadId]: currentActive,
        };
      } else {
        const { [threadId]: _goneSlot, ...restSlot } = state.undoneRevertedByThread;
        nextUndoSlot = restSlot;
      }
      persistRevertedState(nextActive, nextUndoSlot, state.revertedHistoryByThread);
      return {
        revertedByThread: nextActive,
        undoneRevertedByThread: nextUndoSlot,
      };
    }),
  resetForTests: () => {
    persistRevertedState({}, {}, {});
    resetDroppedEpochs();
    set({
      diffEpochByThread: {},
      revertingByThread: {},
      undoByThread: {},
      dismissedUndoByThread: {},
      checkpointsByThread: {},
      revertedByThread: {},
      undoneRevertedByThread: {},
      revertedHistoryByThread: {},
    });
  },
}));

// Checkpoint lists of threads off screen go; opening such a thread reads its list again. The counters and the dismissals stay:
// they are a few bytes, a dismissed Undo strip would come back, and a counter back at 0 would match a file list cached before
// a rollback.
registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  useCheckpointRollbackStore.setState(({ checkpointsByThread }) => ({ checkpointsByThread: onlyShownThreads(checkpointsByThread) }));
});

export function formatCheckpointTargetLabel(turn: number): string {
  return turn === 0 ? webT("appError.checkpointStart") : webT("rollback.dialog.targetTurn", { turn });
}

export interface CheckpointItemFilesSummary {
  readonly count: number;
  readonly additions: number;
  readonly deletions: number;
}

export interface ResolveCheckpointItemRollbackTargetInput {
  readonly checkpointId: string;
  readonly visibleTurnItems: ReadonlyArray<{
    readonly item: {
      readonly type: string;
      readonly checkpointId?: string;
      readonly runId?: string | null;
      readonly filesTotal?: CheckpointItemFilesSummary | null;
      readonly files?: ReadonlyArray<{ readonly additions: number; readonly deletions: number }>;
    };
  }>;
  readonly hostCheckpoints: ReadonlyArray<{
    readonly runId: string | null;
    readonly turn: number;
    readonly status?: string | undefined;
  }>;
  readonly turnDiffSummaries: ReadonlyArray<{
    readonly runId: string | null;
    readonly checkpointTurnCount?: number | null | undefined;
    readonly status?: string | undefined;
  }>;
}

export interface ResolvedCheckpointItemRollbackTarget {
  readonly turn: number | null;
  readonly runId: string | null;
  readonly filesSummary: CheckpointItemFilesSummary | null;
}

/**
 * Resolves a checkpoint timeline item to its host turn number using only authoritative
 * host checkpoint records or turn diff summaries. Never guesses from `item.ordinal`.
 */
export function resolveCheckpointItemRollbackTarget(
  input: ResolveCheckpointItemRollbackTargetInput,
): ResolvedCheckpointItemRollbackTarget {
  let matchedTurn: number | null = null;
  let matchedRunId: string | null = null;
  let filesSummary: CheckpointItemFilesSummary | null = null;

  for (const projectedItem of input.visibleTurnItems) {
    const item = projectedItem.item;
    if (item.type === "checkpoint" && item.checkpointId === input.checkpointId) {
      matchedRunId = item.runId ?? null;
      if (item.filesTotal) {
        filesSummary = item.filesTotal;
      } else if (item.files && item.files.length > 0) {
        filesSummary = {
          count: item.files.length,
          additions: item.files.reduce((sum, f) => sum + f.additions, 0),
          deletions: item.files.reduce((sum, f) => sum + f.deletions, 0),
        };
      }
      if (matchedRunId === null) {
        const startTurn = input.hostCheckpoints.find(
          (t) => t.turn === 0 && (t.status === undefined || t.status === "ready"),
        );
        matchedTurn = startTurn ? 0 : null;
      } else {
        const hostTurn = input.hostCheckpoints.find(
          (t) => t.runId === matchedRunId && t.turn > 0 && (t.status === undefined || t.status === "ready"),
        );
        const summary = input.turnDiffSummaries.find(
          (s) =>
            s.runId === matchedRunId &&
            typeof s.checkpointTurnCount === "number" &&
            s.checkpointTurnCount > 0 &&
            (s.status === undefined || s.status === "ready"),
        );
        matchedTurn = hostTurn?.turn ?? summary?.checkpointTurnCount ?? null;
      }
      break;
    }
  }

  return {
    turn: matchedTurn,
    runId: matchedRunId,
    filesSummary,
  };
}

export interface ExecuteCheckpointRollbackInput {
  readonly client: HostClient;
  readonly threadId: string;
  /** Target turn number (0 = thread start, 1..N = turn N). Must be omitted when undo === true. */
  readonly turn?: number;
  readonly restoreFiles: boolean;
  readonly undo?: boolean;
  /** True while a run is actively executing; blocks rollback cleanly with user-facing feedback. */
  readonly isWorking?: boolean;
  /** Optional completed run count at rollback time for extra Undo expiry precision. */
  readonly completedRunCount?: number;
}

export interface ExecuteCheckpointRollbackOutcome {
  readonly ok: boolean;
  readonly result?: CheckpointRevertResult;
  readonly errorMessage?: string;
}

/**
 * Sends `revert_checkpoint` cleanly (never emitting null/undefined optional keys under deny_unknown_fields),
 * bumps the thread's DiffPanel revision epoch on success, and updates the inline Undo strip state.
 */
export async function executeCheckpointRollback(
  input: ExecuteCheckpointRollbackInput,
): Promise<ExecuteCheckpointRollbackOutcome> {
  const { client, threadId, turn, restoreFiles, undo = false, isWorking = false, completedRunCount } = input;
  const store = useCheckpointRollbackStore.getState();

  if (isWorking) {
    const message = webT("rollback.warning.activeTurnDescription");
    toastManager.add({
      type: "warning",
      title: undo
        ? webT("rollback.warning.activeTurnUndoTitle")
        : webT("rollback.warning.activeTurnTitle"),
      description: message,
    });
    return { ok: false, errorMessage: message };
  }

  if (store.revertingByThread[threadId]) {
    return { ok: false, errorMessage: webT("toast.rollbackInProgress") };
  }

  if (!undo && (turn === undefined || !Number.isInteger(turn) || turn < 0)) {
    const message = webT("toast.rollbackTurnUnknown");
    toastManager.add({
      type: "error",
      title: webT("rollback.error.revertTitle"),
      description: message,
    });
    return { ok: false, errorMessage: message };
  }

  const cards = client.getSnapshot?.()?.state?.cards;
  const threadCard = cards ? findThreadCard(cards, threadId) : undefined;
  const writeDisabledReason = restoreFiles ? effectiveWritableThreadCwd(threadCard).disabledReason : null;
  if (writeDisabledReason !== null) {
    toastManager.add({
      type: "error",
      title: undo ? webT("rollback.error.undoTitle") : webT("rollback.error.revertTitle"),
      description: writeDisabledReason,
    });
    return { ok: false, errorMessage: writeDisabledReason };
  }

  store.setReverting(threadId, true);
  // The person may leave the thread meanwhile; the revert record is built from its list.
  const release = holdShownThread(threadId);
  try {
    const response =
      undo || turn === undefined
        ? await client.revertCheckpoint({
            threadId,
            restoreFiles,
            undo: true,
          })
        : await client.revertCheckpoint({
            threadId,
            turn,
            restoreFiles,
          });
    if (!response.ok) {
      const errorMessage = response.error?.message || webT("toast.rollbackFailed");
      toastManager.add({
        type: "error",
        title: undo ? webT("rollback.error.undoTitle") : webT("rollback.error.revertTitle"),
        description: errorMessage,
      });
      return { ok: false, errorMessage };
    }

    const revert = response.value?.checkpointRevert;
    const effectiveTurn = revert?.revertedToTurn ?? turn;
    const restoredFiles = revert?.restoredFiles ?? restoreFiles;
    const undoAvailable = revert?.undoAvailable ?? (!undo && restoredFiles);

    store.bumpDiffEpoch(threadId);
    // backlog P1.md:318: a host with checkpointRevertMarkers keeps which turns are reverted (and takes
    // them back on Undo) itself; this browser then records nothing, and an older record is not read.
    const hostMarks = client.checkpointRevertMarkers?.() === true;

    if (undo) {
      store.clearUndoAvailable(threadId);
      if (restoredFiles && !hostMarks) {
        store.undoRevertedState(threadId);
      }
      toastManager.add({
        type: "success",
        title: webT("rollback.undoSuccess.title"),
        description: webT("rollback.undoSuccess.description"),
      });
    } else if (restoredFiles) {
      if (effectiveTurn !== undefined && !hostMarks) {
        const latestState = useCheckpointRollbackStore.getState();
        const hostTurns = latestState.checkpointsByThread[threadId]?.turns ?? [];
        const threadLines = client.getSnapshot?.()?.state?.threads?.[threadId]?.lines ?? [];
        const finishedRunIds: string[] = [];
        for (const line of threadLines) {
          if (line.type === "run.finished" && typeof line.runId === "string" && line.runId.length > 0) {
            finishedRunIds.push(line.runId);
          }
        }
        const hostRevertedRunIds = hostTurns
          .filter((entry) => entry.turn > effectiveTurn && entry.runId)
          .map((entry) => String(entry.runId));
        const fallbackRevertedRunIds =
          hostTurns.length === 0 && finishedRunIds.length > effectiveTurn
            ? finishedRunIds.slice(effectiveTurn)
            : [];
        const maxHostTurn = hostTurns.reduce((max, entry) => Math.max(max, entry.turn), 0);
        const upToTurn =
          maxHostTurn > 0
            ? maxHostTurn
            : completedRunCount !== undefined && completedRunCount > 0
              ? completedRunCount
              : finishedRunIds.length > 0
                ? finishedRunIds.length
                : null;
        const prev = latestState.revertedByThread[threadId] ?? null;
        const prevHistory = latestState.revertedHistoryByThread[threadId] ?? null;
        const { nextState, nextHistory } = computeCheckpointRevertTransition({
          previous: prev,
          history: prevHistory,
          effectiveTurn,
          upToTurn,
          revertedRunIds: [...hostRevertedRunIds, ...fallbackRevertedRunIds],
        });
        latestState.setRevertedState(threadId, nextState, nextHistory);
      }
      const targetLabel =
        effectiveTurn !== undefined ? formatCheckpointTargetLabel(effectiveTurn) : "checkpoint";
      const capturedMarker = readClientThreadRunMarker(client, threadId);
      if (undoAvailable) {
        store.setUndoAvailable(threadId, {
          ...(effectiveTurn !== undefined ? { targetTurn: effectiveTurn } : {}),
          label: targetLabel,
          runMarker: capturedMarker,
          ...(completedRunCount !== undefined ? { completedRunCount } : {}),
        });
      }
    }

    return {
      ok: true,
      ...(revert ? { result: revert } : {}),
    };
  } finally {
    release();
    useCheckpointRollbackStore.getState().setReverting(threadId, false);
  }
}

const EMPTY_TURNS: ReadonlyArray<TurnCheckpoint> = [];

/**
 * The host read this thread's checkpoint index: an `unavailable` turn list that still carries it (its turns, or
 * durable Undo, which the host reports on every read past the repository check) says only that the asked turn has
 * no checkpoint; the earlier turns stay usable. Without them (the thread's folder could not be resolved) the list
 * did not load.
 */
function diffListAnswered(list: DiffList): boolean {
  return Array.isArray(list.turns) && (list.turns.length > 0 || readDiffListHasUndo(list) !== undefined);
}

function applyDiffListCheckpoints(
  client: HostClient,
  threadId: string,
  list: DiffList,
  completedRunCount?: number,
): CheckpointRestoreSafety | null {
  const store = useCheckpointRollbackStore.getState();
  if (list.state === "unavailable" && !diffListAnswered(list)) {
    store.setThreadCheckpoints(threadId, {
      turns: EMPTY_TURNS,
      isGitRepo: false,
      loaded: true,
      error: list.message?.trim() || webT("toast.checkpointHistoryFailed"),
    });
    return null;
  }
  const hasUndo = readDiffListHasUndo(list);
  const restoreSafety = readDiffListRestoreSafety(list);
  const redoId = typeof list.redoId === "string" && list.redoId.length > 0 ? list.redoId : null;
  const redoPhase = list.redoPhase === "undone" ? "undone" : "restored";
  store.setThreadCheckpoints(threadId, {
    turns: list.state === "not_repository" ? EMPTY_TURNS : (list.turns ?? EMPTY_TURNS),
    isGitRepo: list.state !== "not_repository",
    loaded: true,
    error: null,
    hasUndo: hasUndo === true,
    restoreSafety,
  });
  if (redoId !== null) {
    // A checkpoint_restore record outlives a reload; keep the browser's label when the id matches,
    // and hydrate the host's phase so Undo and Redo never swap after a reload or in another window.
    const existing = store.undoByThread[threadId] ?? null;
    if (existing?.redoId !== redoId && !store.dismissedUndoByThread[threadId]) {
      store.setUndoAvailable(threadId, {
        label: "",
        durable: true,
        runMarker: readClientThreadRunMarker(client, threadId),
        redoId,
        redoPhase,
        ...(completedRunCount !== undefined ? { completedRunCount } : {}),
      });
    } else if (existing && existing.redoId === redoId && list.redoPhase && existing.redoPhase !== redoPhase) {
      store.setUndoAvailable(threadId, { ...existing, redoPhase });
    }
  } else if (hasUndo === true) {
    const existing = store.undoByThread[threadId] ?? null;
    const marker = readClientThreadRunMarker(client, threadId);
    const alreadyValid = isUndoStateValidForThread(existing, marker, completedRunCount);
    if (!alreadyValid && !store.dismissedUndoByThread[threadId]) {
      store.setUndoAvailable(threadId, {
        label: "",
        durable: true,
        runMarker: marker,
        ...(completedRunCount !== undefined ? { completedRunCount } : {}),
      });
    }
  } else if (hasUndo === false) {
    store.clearUndoAvailable(threadId);
  }
  return restoreSafety;
}

/**
 * Fetches a fresh host `vcs_diff` turn checkpoint list (including up-to-date `restoreSafety` and `hasUndo`)
 * and updates `checkpointsByThread[threadId]`. Used when opening `CheckpointRollbackDialog` so external
 * edits made after the last turn ended are never missed.
 */
export async function refreshThreadCheckpoints(input: {
  readonly client: HostClient;
  readonly threadId: string;
  readonly completedRunCount?: number;
  readonly isCurrent?: () => boolean;
}): Promise<CheckpointRestoreSafety | null> {
  const { client, threadId, completedRunCount } = input;
  if (client.getSnapshot().connection !== "open") {
    throw new Error(webT("toast.checkpointConnectionUnavailable"));
  }
  const list = await client.vcsDiff({
    threadId,
    scope: "turn",
    ignoreWhitespace: true,
  });
  if (input.isCurrent && !input.isCurrent()) throw new Error(webT("toast.checkpointCancelled"));
  // An answered list whose latest turn has no checkpoint still restores its earlier turns.
  if ((list.state === "unavailable" && !diffListAnswered(list)) || list.state === "not_repository" || !readDiffListRestoreSafety(list)) {
    throw new Error(webT("toast.checkpointSafetyUnavailable"));
  }
  return applyDiffListCheckpoints(client, threadId, list, completedRunCount);
}

/** Structured reason category for a failed checkpoint read (#5532). */
export type CheckpointLoadErrorReason =
  | "remote_unreachable"
  | "run_in_progress"
  | "disk_pressure"
  | "missing_file"
  | "permission_denied"
  | "timeout"
  | "busy"
  | "unknown";

/** Classify a host/RPC checkpoint load failure message into a specific user-facing reason (#5532). */
export function classifyCheckpointLoadError(
  error: string | null,
  context?: { readonly running?: boolean; readonly diskCritical?: boolean },
): CheckpointLoadErrorReason {
  if (!error) return "unknown";
  const lower = error.toLowerCase();
  if (
    lower.includes("disk_pressure") ||
    lower.includes("no space left") ||
    lower.includes("enospc") ||
    lower.includes("disk full") ||
    lower.includes("low disk space")
  ) {
    return "disk_pressure";
  }
  if (
    lower.includes("permission_denied") ||
    lower.includes("permission denied") ||
    lower.includes("operation not permitted") ||
    lower.includes("removable volumes") ||
    lower.includes("full disk access") ||
    lower.includes("not responding")
  ) {
    return "permission_denied";
  }
  if (
    lower.includes("missing_file") ||
    lower.includes("no such file") ||
    lower.includes("enoent") ||
    lower.includes("does not exist") ||
    lower.includes("no workspace folder") ||
    lower.includes("before this turn is missing")
  ) {
    return "missing_file";
  }
  if (
    lower.includes("peer_unreachable") ||
    lower.includes("unreachable") ||
    lower.includes("not connected") ||
    lower.includes("disconnected") ||
    lower.includes("remote machine is unavailable") ||
    lower.includes("offline")
  ) {
    return "remote_unreachable";
  }
  if (lower.includes("too many diff reads") || lower.includes("busy")) {
    return "busy";
  }
  if (lower.includes("timed out") || lower.includes("timeout") || lower.includes("did not answer")) {
    return context?.running ? "run_in_progress" : "timeout";
  }
  if (context?.diskCritical) {
    return "disk_pressure";
  }
  if (context?.running) {
    return "run_in_progress";
  }
  return "unknown";
}

/** Translation key for a classified checkpoint load failure reason, or null for unknown. */
export function checkpointLoadErrorReasonKey(reason: CheckpointLoadErrorReason): WebTranslationKey | null {
  switch (reason) {
    case "remote_unreachable": return "rollback.checkpoints.reason.remoteUnreachable";
    case "run_in_progress": return "rollback.checkpoints.reason.runInProgress";
    case "disk_pressure": return "rollback.checkpoints.reason.diskPressure";
    case "missing_file": return "rollback.checkpoints.reason.missingFile";
    case "permission_denied": return "rollback.checkpoints.reason.permissionDenied";
    case "timeout": return "rollback.checkpoints.reason.timeout";
    case "busy": return "rollback.checkpoints.reason.busy";
    case "unknown": return null;
  }
}

/** Transient checkpoint load failures while a turn is actively running stay quiet until the turn ends. */
function isSuppressedRunningCheckpointError(error: string): boolean {
  const reason = classifyCheckpointLoadError(error, { running: true });
  return reason === "run_in_progress" || reason === "busy";
}

/** Localized banner copy and reason tag for a failed checkpoint read (#5532). */
export function checkpointLoadErrorBanner(
  error: string | null,
  running: boolean,
  tr: (key: WebTranslationKey) => string,
): { readonly reason: CheckpointLoadErrorReason; readonly label: string } | null {
  if (!error || (running && isSuppressedRunningCheckpointError(error))) return null;
  const reason = classifyCheckpointLoadError(error, { running });
  const key = checkpointLoadErrorReasonKey(reason);
  const base = tr("rollback.checkpoints.failed");
  return { reason, label: key ? `${base} (${tr(key)})` : base };
}

/** Timeline checkpoint state while authoritative turns load: hidden for the first 300 ms (no flicker), then checking; error after a failed read. */
export type CheckpointPending = "hidden" | "checking" | "error" | null;
export function useCheckpointPending(threadId: string, eligible: boolean, loaded: boolean, error: string | null): { readonly pending: CheckpointPending; readonly retry: () => void } {
  const [loadingThreadId, setLoadingThreadId] = useState<string | null>(null);
  const loading = eligible && !loaded;
  // ratchet-allow react-effect-hooks -- delay transient checkpoint loading controls to avoid flicker
  useEffect(() => {
    if (!loading) { setLoadingThreadId(null); return; }
    const timer = window.setTimeout(() => setLoadingThreadId(threadId), 300);
    return () => window.clearTimeout(timer);
  }, [loading, threadId]);
  const retry = useCheckpointRetry(threadId, loaded, error);
  return { pending: error ? "error" : loading ? (loadingThreadId === threadId ? "checking" : "hidden") : null, retry };
}

/** Coalesce manual retries and cap their delay, cancelling them when the thread changes. */
export function useCheckpointRetry(threadId: string, loaded: boolean, error: string | null): () => void {
  const retry = useRef<{ attempts: number; timer: number | null }>({ attempts: 0, timer: null });
  // ratchet-allow react-effect-hooks -- cancel a queued retry when its thread changes or unmounts
  useEffect(() => {
    const state = retry.current;
    state.attempts = 0;
    return () => {
      if (state.timer !== null) window.clearTimeout(state.timer);
      state.timer = null;
    };
  }, [threadId]);
  // ratchet-allow react-effect-hooks -- reset the delay after an authoritative successful read
  useEffect(() => {
    if (loaded && !error) retry.current.attempts = 0;
  }, [loaded, error]);
  return () => {
    const state = retry.current;
    if (state.timer !== null || error === null) return;
    const delay = Math.min(200 * 2 ** Math.min(state.attempts, 4), 2000);
    state.attempts += 1;
    state.timer = window.setTimeout(() => {
      state.timer = null;
      useCheckpointRollbackStore.getState().bumpDiffEpoch(threadId);
    }, delay);
  };
}

/**
 * Fetches and caches the thread's host `vcs_diff` turn checkpoints whenever a run finishes or a rollback completes,
 * hydrating durable Undo availability (`hasUndo`) and external-edit safety (`restoreSafety`) across reloads.
 */
// backlog P1.md:318: the window coming back (focus, or the tab becoming visible) is when a person looks at a
// thread another client may have reverted or undone meanwhile; the turn list is read again then.
let windowReturns = 0;
const windowReturnListeners = new Set<() => void>();
function onWindowReturn(): void {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  windowReturns += 1;
  for (const listener of windowReturnListeners) listener();
}
function subscribeWindowReturns(listener: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  if (windowReturnListeners.size === 0) {
    window.addEventListener("focus", onWindowReturn);
    document.addEventListener("visibilitychange", onWindowReturn);
  }
  windowReturnListeners.add(listener);
  return () => {
    windowReturnListeners.delete(listener);
    if (windowReturnListeners.size === 0) {
      window.removeEventListener("focus", onWindowReturn);
      document.removeEventListener("visibilitychange", onWindowReturn);
    }
  };
}
const noConnection = () => () => {};
/**
 * A checkpoint list read the host refused as busy (its own 4 reads, or the owning machine's 4 peer reads for a remote
 * thread, are taken) is asked again after these waits, past the host client's own quick retries (about 2 s per read,
 * packages/goat2-client/src/vcsReadGate.ts), before the timeline says "Checkpoints didn't load". About 26 s in all; the
 * controls read as checking meanwhile.
 */
export const CHECKPOINT_BUSY_RETRY_DELAYS_MS: readonly number[] = [500, 1000, 2000, 4000, 8000];
export function useThreadCheckpoints(input: {
  readonly client: HostClient | null;
  readonly threadId: string;
  readonly cwd: string | undefined;
  readonly enabled: boolean;
  readonly completedRunCount: number;
  readonly rollbackEpoch: number;
  readonly isGitRepoHint?: boolean | undefined;
  /** A turn runs now: a waiting answer is that run's, read again when it ends (its run count changes). */
  readonly running?: boolean | undefined;
}): {
  readonly turns: ReadonlyArray<TurnCheckpoint>;
  readonly isGitRepo: boolean;
  readonly loaded: boolean;
  readonly error: string | null;
  readonly hasUndo: boolean;
  readonly restoreSafety: CheckpointRestoreSafety | null;
} {
  const { client, threadId, cwd, enabled, completedRunCount, rollbackEpoch, isGitRepoHint } = input;
  const running = input.running === true;
  const lastRunning = useRef(running);
  const cached = useCheckpointRollbackStore((state) => state.checkpointsByThread[threadId]);
  // Read again on reconnect and when the window comes back, without showing the list as loading then.
  const connectionOpen = useSyncExternalStore(
    client ? (typeof client.subscribeConnection === "function" ? client.subscribeConnection : client.subscribe) : noConnection,
    () => client?.getSnapshot().connection === "open",
  );
  const windowReturn = useSyncExternalStore(subscribeWindowReturns, () => windowReturns, () => 0);
  const loadKey = useRef<string | null>(null);

  // ratchet-allow react-effect-hooks -- fetches host checkpoint turn list, durable undo state, and restore safety over WebSocket
  useEffect(() => {
    // On screen: its list outlives the limit and the reclaim passes.
    const release = holdShownThread(threadId);
    if (isGitRepoHint === false) {
      useCheckpointRollbackStore.getState().setThreadCheckpoints(threadId, {
        turns: EMPTY_TURNS,
        isGitRepo: false,
        loaded: true,
        error: null,
      });
      return release;
    }
    if (!enabled || !client || !cwd) return release;
    if (client.getSnapshot().connection !== "open") return release;
    const key = [threadId, cwd, completedRunCount, rollbackEpoch].join("\0");
    const freshLoad = loadKey.current !== key;
    loadKey.current = key;
    const wasRunning = lastRunning.current;
    lastRunning.current = running;
    // A turn that only started reads nothing; its end (a new run count, or idle again) reads the list.
    if (!freshLoad && running && !wasRunning) return release;
    if (freshLoad && useCheckpointRollbackStore.getState().checkpointsByThread[threadId]) {
      useCheckpointRollbackStore.getState().setThreadCheckpoints(threadId, {
        turns: EMPTY_TURNS,
        isGitRepo: false,
        loaded: false,
        error: null,
      });
    }
    let cancelled = false;
    let cancelRetry: (() => void) | undefined;
    let refresh = !freshLoad;
    let waiting = false;
    let busyRetries = 0;
    const controller = new AbortController();
    const read = () => {
      cancelRetry = undefined;
      void backgroundDiff(client, {
        threadId,
        scope: "turn",
        ignoreWhitespace: true,
      }, controller.signal)
      .then(
        (list) => {
          if (cancelled) return;
          if (list.state === "unavailable" && !diffListAnswered(list)) {
            const message = list.message?.trim() || webT("toast.checkpointHistoryFailed");
            if (running && isSuppressedRunningCheckpointError(message)) return;
          }
          applyDiffListCheckpoints(client, threadId, list, completedRunCount);
          refresh = true;
          busyRetries = 0;
          waiting = list.state === "waiting_for_checkpoint";
          // The ended turn's checkpoint is still being sealed: read again until it lands (turnDiffFromHost.ts).
          if (waiting && !running) cancelRetry = visibleTimeout(read, 2000);
        },
        (err: unknown) => {
          if (cancelled) return;
          // A busy or timed-out read while the seal runs keeps polling; the list shown stays.
          if (waiting && !running) { cancelRetry = visibleTimeout(read, 2000); return; }
          // A busy host answers once its other diff reads end: ask again (bounded) before calling the list unloaded.
          const busyDelay = isBusyDiffError(err) ? CHECKPOINT_BUSY_RETRY_DELAYS_MS[busyRetries] : undefined;
          if (busyDelay !== undefined) { busyRetries += 1; cancelRetry = visibleTimeout(read, busyDelay); return; }
          // A refresh (reconnect, window back) that fails keeps the list already shown.
          const shown = useCheckpointRollbackStore.getState().checkpointsByThread[threadId];
          if (refresh && shown?.loaded === true && !shown.error) return;
          const rawCode =
            typeof err === "object" && err !== null
              ? (typeof (err as { code?: unknown }).code === "string"
                  ? (err as { code: string }).code
                  : typeof (err as { reason?: unknown }).reason === "string"
                    ? (err as { reason: string }).reason
                    : null)
              : null;
          const baseMessage =
            err instanceof Error && err.message.trim().length > 0
              ? err.message.trim()
              : webT("toast.checkpointHistoryFailed");
          const message =
            rawCode &&
            classifyCheckpointLoadError(baseMessage) === "unknown" &&
            classifyCheckpointLoadError(rawCode) !== "unknown"
              ? `${baseMessage} (${rawCode})`
              : baseMessage;
          if (running && isSuppressedRunningCheckpointError(message)) return;
          useCheckpointRollbackStore.getState().setThreadCheckpoints(threadId, {
            turns: EMPTY_TURNS,
            isGitRepo: false,
            loaded: true,
            error: message,
          });
        },
      );
    };
    read();
    return () => {
      release();
      cancelled = true;
      cancelRetry?.();
      controller.abort();
    };
  }, [client, threadId, cwd, enabled, completedRunCount, rollbackEpoch, isGitRepoHint, connectionOpen, windowReturn, running]);

  if (isGitRepoHint === false) {
    return {
      turns: EMPTY_TURNS,
      isGitRepo: false,
      loaded: true,
      error: null,
      hasUndo: false,
      restoreSafety: null,
    };
  }

  return {
    turns: cached?.turns ?? EMPTY_TURNS,
    isGitRepo: cached?.isGitRepo ?? false,
    loaded: cached?.loaded ?? cached !== undefined,
    error: cached?.error ?? null,
    hasUndo: cached?.hasUndo ?? false,
    restoreSafety: cached?.restoreSafety ?? null,
  };
}
