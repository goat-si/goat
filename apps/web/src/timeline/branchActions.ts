// GOAT 2 seam: In-thread conversation rewind & branch switching actions + timeline controller. The controller also
// owns the inline user-message editor (Edit on the hover bar): resend through rewind_branch, or restore files only.
import { useRef, useState, useSyncExternalStore } from "react";
import type { ThreadBranchProjection } from "@goat2/client";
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
import { applyCheckpointPlan, checkpointPlanSupported } from "../state/checkpointPlanRestore.ts";
import type { Goat2RunSummary } from "./projectThread.ts";
import { useRemoteBranching } from "./remoteCheckpointControls.ts";
import type { RewindEditOutcome, RewindEditParams, TimelineBranchContextValue } from "./threadContext.ts";

export interface RewindBranchDialogRequest {
  readonly threadId: string;
  readonly targetRunId: string;
  /** The edited user message: one run can carry several queued messages, so the run alone does not name the row. */
  readonly messageId: string;
  readonly messageText: string;
  /** Ready checkpoint turn matching the rewind parent (0 for before Turn 1, or parent run's turn); null if unavailable. */
  readonly checkpointTurn: number | null;
}

/** The message being edited; its checkpoint pairing is derived on each render. */
type EditTarget = Omit<RewindBranchDialogRequest, "checkpointTurn">;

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

/** Request keys of rewinds whose answer was lost. The same edit sent again names the same request, so a rewind that did
 * run answers again instead of making a second version. Never evicted: a forgotten key could rewind twice. */
const unsettledRewindKeys = new Map<string, string>();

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
  const body = {
    threadId,
    targetRunId,
    ...(newText !== undefined ? { newText } : {}),
    ...(restoreCheckpointTurn !== undefined ? { restoreCheckpointTurn } : {}),
    ...(expectedPlanHash !== undefined ? { expectedPlanHash } : {}),
  };
  const edit = JSON.stringify(body);
  const requestKey = unsettledRewindKeys.get(edit) ?? crypto.randomUUID();
  unsettledRewindKeys.set(edit, requestKey);
  try {
    const result = await client.rewindBranch(body, requestKey);
    if (result.ok || result.error?.reason !== "unknown_outcome") unsettledRewindKeys.delete(edit);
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
  /** The remote thread's card has arrived, names its machine and is not a bot chat. */
  readonly remoteMachineKnown: boolean;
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
  /** Asks before restoring files to `turn` (CheckpointRollbackDialog) when no previewed plan was confirmed inline. */
  readonly onConfirmRestoreFiles: (turn: number) => void;
}) {
  const {
    client,
    threadId,
    isRemoteThread,
    remoteMachineKnown,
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
    onConfirmRestoreFiles,
  } = input;
  const [dialog, setDialog] = useState<EditTarget | null>(null);
  const [busy, setBusy] = useState(false);
  const inFlightRef = useRef(false);
  // An edit belongs to its thread: leaving the thread closes it, so coming back never reopens a stale editor.
  if (dialog !== null && dialog.threadId !== threadId) setDialog(null);
  const target = dialog?.threadId === threadId ? dialog : null;
  const branchingSupported = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    () => client?.conversationBranching?.() === true,
    () => false,
  );
  const remoteBranchingSupported = useRemoteBranching(client, isRemoteThread, remoteMachineKnown);
  const enabled = !stopped && (isRemoteThread ? remoteBranchingSupported : branchingSupported);
  const resolveLocalRunId = (projectedRunId: string) => resolveLocalBranchRunId(threadId, projectedRunId, composedRuns);

  const canPairFiles = supportsConversationRollback && checkpointPlanSupported(client, threadId);
  // Paired on every render, so checkpoints that become ready (or go away) while the editor is open show up in it.
  const activeDialog: RewindBranchDialogRequest | null = target === null ? null : {
    ...target,
    checkpointTurn: resolveRewindCheckpointTurn({
      targetRunId: target.targetRunId,
      runs,
      readyHostTurns,
      supportsCheckpointRestore: canPairFiles,
      threadStartCheckpointAvailable,
    }),
  };

  const openRewind = (next: { readonly runId: string; readonly messageId: string; readonly messageText: string }) => {
    if (!enabled || isWorking || isRevertingCheckpoint || inFlightRef.current) return;
    setDialog({ threadId, targetRunId: next.runId, messageId: next.messageId, messageText: next.messageText });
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

  // Closes only the edit that asked: a later edit (another message, another thread) stays open.
  const settle = (request: EditTarget, outcome: { readonly ok: boolean; readonly stale?: boolean }): RewindEditOutcome => {
    inFlightRef.current = false;
    setBusy(false);
    if (outcome.ok) {
      setDialog((current) => (current === request ? null : current));
      return;
    }
    return outcome.stale ? { stale: true } : undefined;
  };
  const release = () => {
    inFlightRef.current = false;
    setBusy(false);
  };

  const confirmRewind = (params: RewindEditParams): Promise<RewindEditOutcome> => {
    if (!target || !activeDialog || !client || isWorking || isRevertingCheckpoint || inFlightRef.current) return Promise.resolve();
    const request = target;
    inFlightRef.current = true;
    setBusy(true);
    return executeRewindBranch({
      client,
      threadId: request.threadId,
      targetRunId: activeDialog.targetRunId,
      newText: params.newText,
      restoreCheckpointTurn: params.restoreCheckpointTurn,
      expectedPlanHash: params.expectedPlanHash,
      completedRunCount,
    }).then((outcome) => settle(request, outcome), release);
  };

  // Files only: the plan the editor previewed is applied as is; with no preview the rollback dialog checks and asks.
  const restoreFilesOnly = (planHash?: string): Promise<RewindEditOutcome> => {
    if (!target || !activeDialog || activeDialog.checkpointTurn === null || !client || isWorking || isRevertingCheckpoint || inFlightRef.current) {
      return Promise.resolve();
    }
    const turn = activeDialog.checkpointTurn;
    if (planHash === undefined) {
      setDialog(null);
      onConfirmRestoreFiles(turn);
      return Promise.resolve();
    }
    const request = target;
    inFlightRef.current = true;
    setBusy(true);
    return applyCheckpointPlan({ client, threadId: request.threadId, turn, planHash, completedRunCount }).then(
      (outcome) => settle(request, outcome),
      release,
    );
  };

  const cancelEdit = () => { if (!busy) setDialog(null); };

  const contextValue: TimelineBranchContextValue | null = enabled
    ? {
        branches,
        switching: busy || isRevertingCheckpoint,
        resolveLocalRunId,
        onSwitchBranch: switchBranch,
        onOpenRewind: openRewind,
        editing: activeDialog,
        editBusy: busy || isRevertingCheckpoint,
        onCancelEdit: cancelEdit,
        onConfirmEdit: confirmRewind,
        onRestoreFilesOnly: restoreFilesOnly,
      }
    : null;

  return {
    enabled,
    busy,
    dialog: activeDialog,
    closeDialog: cancelEdit,
    openRewind,
    switchBranch,
    confirmRewind,
    restoreFilesOnly,
    contextValue,
  };
}
