// GOAT 2 seam: In-thread conversation rewind & branch switching actions + timeline controller.
import { useRef, useState, useSyncExternalStore } from "react";
import type { ThreadBranchProjection } from "@goat2/client";
import { useLatestRef } from "../lib/useLatest.ts";

const NO_SUBSCRIBE = () => () => {};
import type { TurnCheckpoint } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { webT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast.tsx";
import {
  currentThreadUndoMarker,
  formatCheckpointTargetLabel,
  refreshThreadCheckpoints,
  useCheckpointRollbackStore,
} from "../state/checkpointRollback.ts";
import { checkpointPlanSupported } from "../state/checkpointPlanRestore.ts";
import type { Goat2RunSummary } from "./projectThread.ts";
import type { TimelineBranchContextValue } from "./threadContext.ts";

export interface RewindBranchDialogRequest {
  readonly threadId: string;
  readonly targetRunId: string;
  readonly messageText: string;
  /** Ready checkpoint turn matching the rewind parent (0 for before Turn 1, or parent run's turn); null if unavailable. */
  readonly checkpointTurn: number | null;
}

export type RewindBranchOutcome =
  | { readonly ok: true }
  | { readonly ok: false; readonly stale: boolean };

/**
 * Resolves the exact ready host checkpoint turn that pairs with rewinding `targetRunId`:
 * - When `targetRunId` is the first visible run on the active branch (parent = root), pairs with `turn: 0` if ready.
 * - Otherwise pairs with the immediately preceding run's ready host checkpoint turn.
 */
export function resolveRewindCheckpointTurn(input: {
  readonly targetRunId: string;
  readonly runs: ReadonlyArray<Goat2RunSummary>;
  readonly readyHostTurns: ReadonlyArray<TurnCheckpoint>;
  readonly supportsCheckpointRestore: boolean;
  readonly threadStartCheckpointAvailable: boolean;
}): number | null {
  if (!input.supportsCheckpointRestore) return null;
  const idx = input.runs.findIndex((r) => r.runId === input.targetRunId);
  if (idx < 0) return null;
  if (idx === 0) {
    return input.threadStartCheckpointAvailable ? 0 : null;
  }
  const parentRun = input.runs[idx - 1];
  if (!parentRun) return null;
  const match = input.readyHostTurns.find((t) => t.runId === parentRun.runId && t.turn > 0);
  return match ? match.turn : null;
}

export async function executeSwitchBranch(input: {
  readonly client: HostClient;
  readonly threadId: string;
  readonly targetRunId: string;
}): Promise<boolean> {
  try {
    const result = await input.client.switchBranch({ threadId: input.threadId, targetRunId: input.targetRunId });
    if (!result.ok) {
      toastManager.add({
        type: "error",
        title: webT("rollback.branch.errorSwitchTitle"),
        description: result.error?.message || webT("rollback.branch.errorSwitchTitle"),
      });
      return false;
    }
    return true;
  } catch (error) {
    const message = error instanceof Error && error.message ? error.message : webT("rollback.branch.errorSwitchTitle");
    toastManager.add({ type: "error", title: webT("rollback.branch.errorSwitchTitle"), description: message });
    return false;
  }
}

export async function executeRewindBranch(input: {
  readonly client: HostClient;
  readonly threadId: string;
  readonly targetRunId: string;
  readonly newText?: string | undefined;
  readonly restoreCheckpointTurn?: number | undefined;
  readonly expectedPlanHash?: string | undefined;
  readonly completedRunCount?: number | undefined;
}): Promise<RewindBranchOutcome> {
  const { client, threadId, targetRunId, newText, restoreCheckpointTurn, expectedPlanHash, completedRunCount } = input;
  try {
    const result = await client.rewindBranch({
      threadId,
      targetRunId,
      ...(newText !== undefined ? { newText } : {}),
      ...(restoreCheckpointTurn !== undefined ? { restoreCheckpointTurn } : {}),
      ...(expectedPlanHash !== undefined ? { expectedPlanHash } : {}),
    });
    if (!result.ok) {
      toastManager.add({
        type: "error",
        title: webT("rollback.branch.errorRewindTitle"),
        description: result.error?.message || webT("rollback.branch.errorRewindTitle"),
      });
      return { ok: false, stale: false };
    }
    const restore = result.value?.checkpointRestore;
    if (restore?.status === "refused") {
      const stale = restore.refusal.reason === "stalePlan";
      if (!stale) {
        toastManager.add({ type: "error", title: webT("rollback.error.revertTitle"), description: restore.refusal.message });
      }
      return { ok: false, stale };
    }
    if (restore?.status === "restored" && restoreCheckpointTurn !== undefined) {
      const store = useCheckpointRollbackStore.getState();
      store.bumpDiffEpoch(threadId);
      store.setUndoAvailable(threadId, {
        targetTurn: restoreCheckpointTurn,
        label: formatCheckpointTargetLabel(restoreCheckpointTurn),
        runMarker: currentThreadUndoMarker(client.getSnapshot().state.cards[threadId] ?? null),
        redoId: restore.redoId,
        redoPhase: "restored",
        ...(completedRunCount !== undefined ? { completedRunCount } : {}),
      });
      void refreshThreadCheckpoints({ client, threadId }).catch(() => undefined);
    }
    return { ok: true };
  } catch (error) {
    const message = error instanceof Error && error.message ? error.message : webT("rollback.branch.errorRewindTitle");
    toastManager.add({ type: "error", title: webT("rollback.branch.errorRewindTitle"), description: message });
    return { ok: false, stale: false };
  }
}

export type ComposedHistoryRuns = ReadonlyMap<string, { readonly sourceThreadId: string; readonly originalRunId: string }>;

/**
 * Unwraps a projected row `runId` back to its raw host `runId` when it belongs to `threadId`.
 * Returns `null` for inherited parent-thread rows inside a forked thread so rewind and `< 1 / 2 >`
 * controls never target parent runs or send fork-qualified JSON keys to the host.
 */
export function resolveLocalBranchRunId(
  threadId: string,
  projectedRunId: string | null | undefined,
  composedRuns: ComposedHistoryRuns | null | undefined,
): string | null {
  if (!projectedRunId) return null;
  if (!composedRuns) return projectedRunId;
  const entry = composedRuns.get(projectedRunId);
  return entry && entry.sourceThreadId === threadId ? entry.originalRunId : null;
}

export function useTimelineBranchController(input: {
  readonly client: HostClient | null;
  readonly threadId: string;
  readonly isRemoteThread: boolean;
  readonly stopped: boolean;
  readonly isWorking: boolean;
  readonly isRevertingCheckpoint?: boolean | undefined;
  readonly composedRuns?: ComposedHistoryRuns | null | undefined;
  readonly branches: ThreadBranchProjection;
  readonly runs: ReadonlyArray<Goat2RunSummary>;
  readonly readyHostTurns: ReadonlyArray<TurnCheckpoint>;
  readonly supportsConversationRollback: boolean;
  readonly threadStartCheckpointAvailable: boolean;
  readonly completedRunCount: number;
  readonly applyMessageToComposer: (text: string) => void;
}) {
  const {
    client,
    threadId,
    isRemoteThread,
    stopped,
    isWorking,
    isRevertingCheckpoint = false,
    composedRuns = null,
    branches,
    runs,
    readyHostTurns,
    supportsConversationRollback,
    threadStartCheckpointAvailable,
    completedRunCount,
    applyMessageToComposer,
  } = input;
  const [dialog, setDialog] = useState<RewindBranchDialogRequest | null>(null);
  const [busy, setBusy] = useState(false);
  const inFlightRef = useRef(false);
  const currentThreadIdRef = useLatestRef(threadId);

  const activeDialog = dialog?.threadId === threadId ? dialog : null;
  const branchingSupported = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    () => client?.conversationBranching?.() === true,
    () => false,
  );
  const enabled = !stopped && !isRemoteThread && branchingSupported;
  const resolveLocalRunId = (projectedRunId: string) => resolveLocalBranchRunId(threadId, projectedRunId, composedRuns);

  const canPairFiles = supportsConversationRollback && checkpointPlanSupported(client, threadId);

  const openRewind = (target: { readonly runId: string; readonly messageText: string }) => {
    if (!enabled || isWorking || isRevertingCheckpoint || inFlightRef.current) return;
    const checkpointTurn = resolveRewindCheckpointTurn({
      targetRunId: target.runId,
      runs,
      readyHostTurns,
      supportsCheckpointRestore: canPairFiles,
      threadStartCheckpointAvailable,
    });
    setDialog({
      threadId,
      targetRunId: target.runId,
      messageText: target.messageText,
      checkpointTurn,
    });
  };

  const switchBranch = (targetRunId: string) => {
    if (!enabled || !client || isWorking || isRevertingCheckpoint || inFlightRef.current) return;
    inFlightRef.current = true;
    setBusy(true);
    void executeSwitchBranch({ client, threadId, targetRunId }).finally(() => {
      inFlightRef.current = false;
      setBusy(false);
    });
  };

  const confirmRewind = (params: {
    readonly newText?: string | undefined;
    readonly draftText?: string | undefined;
    readonly restoreCheckpointTurn?: number | undefined;
    readonly expectedPlanHash?: string | undefined;
  }): Promise<{ readonly stale?: boolean } | void> => {
    if (!activeDialog || !client || isWorking || isRevertingCheckpoint || inFlightRef.current) return Promise.resolve();
    const requestThreadId = activeDialog.threadId;
    inFlightRef.current = true;
    setBusy(true);
    return executeRewindBranch({
      client,
      threadId: requestThreadId,
      targetRunId: activeDialog.targetRunId,
      newText: params.newText,
      restoreCheckpointTurn: params.restoreCheckpointTurn,
      expectedPlanHash: params.expectedPlanHash,
      completedRunCount,
    }).then(
      (outcome) => {
        inFlightRef.current = false;
        setBusy(false);
        if (outcome.ok) {
          setDialog(null);
          if (
            params.newText === undefined &&
            params.draftText !== undefined &&
            currentThreadIdRef.current === requestThreadId
          ) {
            applyMessageToComposer(params.draftText);
          }
          return;
        }
        return outcome.stale ? { stale: true } : undefined;
      },
      () => {
        inFlightRef.current = false;
        setBusy(false);
      },
    );
  };

  const contextValue: TimelineBranchContextValue | null = enabled
    ? { branches, switching: busy || isRevertingCheckpoint, resolveLocalRunId, onSwitchBranch: switchBranch, onOpenRewind: openRewind }
    : null;

  return {
    enabled,
    busy,
    dialog: activeDialog,
    closeDialog: () => { if (!busy) setDialog(null); },
    openRewind,
    switchBranch,
    confirmRewind,
    contextValue,
  };
}
