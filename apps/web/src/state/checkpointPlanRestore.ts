// Checkpoint restore with a dry-run preview, an exact-plan apply and redo (part 2-02 §3.1-3.2). The rollback dialog
// previews with checkpoint_restore dryRun on a host that serves it (host_status checkpointRestorePlan, or
// remoteConversationBranching for a thread on another machine); confirm applies exactly the previewed plan
// (expectedPlanHash); the inline strip's Undo and Redo both call checkpoint_redo with the latest redoId. Other threads
// keep the revert_checkpoint flow.
import type { CheckpointRestoreAnswer, CheckpointRestorePlan, CheckpointRestoreRefusal } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { useHostStatusFlag } from "../host/hostStatusFlag.ts";
import { webT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast.tsx";
import {
  currentThreadUndoMarker,
  formatCheckpointTargetLabel,
  refreshThreadCheckpoints,
  useCheckpointRollbackStore,
  type ThreadUndoState,
} from "./checkpointRollback.ts";

/** The checkpoint id a turn's restore names. */
export function checkpointIdForTurn(turn: number): string {
  return `turn:${turn}`;
}

/** Whether the host serves checkpoint_restore for this thread: its own flag for a thread on this machine, the forwarding
 * flag for one on another machine; null while its status or the thread's card is missing. */
export function checkpointPlanServed(client: HostClient, threadId: string): boolean | null {
  const here = client.checkpointRestorePlan?.() ?? null;
  const elsewhere = client.remoteConversationBranching?.() ?? null;
  if (here !== true && elsewhere !== true) return here;
  const card = client.getSnapshot().state.cards[threadId];
  return card === undefined ? null : card.machine ? elsewhere : here;
}

/** Whether this thread's rollback previews and applies through checkpoint_restore. */
export function checkpointPlanSupported(client: HostClient | null | undefined, threadId: string): boolean {
  return client ? checkpointPlanServed(client, threadId) === true : false;
}

const NO_SUBSCRIBE = () => () => {};

/** checkpointPlanServed while rendering: follows both the host's status and the thread's card. */
export function useCheckpointPlanServed(client: HostClient | null | undefined, threadId: string | null): boolean | null {
  const read = () => (client && threadId !== null ? checkpointPlanServed(client, threadId) : null);
  useSyncExternalStore(client?.subscribe ?? NO_SUBSCRIBE, read, () => null);
  return useHostStatusFlag(client, read);
}

export function useCheckpointPlanSupported(client: HostClient | null | undefined, threadId: string | null): boolean {
  return useCheckpointPlanServed(client, threadId) === true;
}

export type CheckpointPreview =
  | { readonly status: "ready"; readonly plan: CheckpointRestorePlan }
  | { readonly status: "refused"; readonly refusal: CheckpointRestoreRefusal }
  | { readonly status: "error"; readonly message: string };

/** The dry-run plan of restoring `turn` (nothing is written). */
export async function previewCheckpointRestore(client: HostClient, threadId: string, turn: number): Promise<CheckpointPreview> {
  try {
    const answer = await client.checkpointRestore({ threadId, checkpointId: checkpointIdForTurn(turn), dryRun: true });
    if (answer.status === "planned") return { status: "ready", plan: answer.plan };
    if (answer.status === "refused") return { status: "refused", refusal: answer.refusal };
    return { status: "error", message: webT("rollback.preview.failed") };
  } catch (error) {
    return { status: "error", message: error instanceof Error && error.message ? error.message : webT("rollback.preview.failed") };
  }
}

export type ApplyCheckpointPlanOutcome =
  | { readonly ok: true }
  | { readonly ok: false; readonly stale: boolean; readonly message: string };

function restoredUndoState(client: HostClient, threadId: string, turn: number, redoId: string, completedRunCount?: number): ThreadUndoState {
  return {
    targetTurn: turn,
    label: formatCheckpointTargetLabel(turn),
    runMarker: currentThreadUndoMarker(client.getSnapshot().state.cards[threadId] ?? null),
    redoId,
    redoPhase: "restored",
    ...(completedRunCount !== undefined ? { completedRunCount } : {}),
  };
}

/** Applies the previewed plan of restoring `turn`; a plan the working tree no longer matches answers `stale`. */
export async function applyCheckpointPlan(input: {
  readonly client: HostClient;
  readonly threadId: string;
  readonly turn: number;
  readonly planHash: string;
  readonly completedRunCount?: number;
}): Promise<ApplyCheckpointPlanOutcome> {
  const { client, threadId, turn, planHash, completedRunCount } = input;
  const store = useCheckpointRollbackStore.getState();
  if (store.revertingByThread[threadId]) return { ok: false, stale: false, message: webT("toast.rollbackInProgress") };
  store.setReverting(threadId, true);
  try {
    let answer: CheckpointRestoreAnswer;
    try {
      answer = await client.checkpointRestore({ threadId, checkpointId: checkpointIdForTurn(turn), dryRun: false, expectedPlanHash: planHash });
    } catch (error) {
      const message = error instanceof Error && error.message ? error.message : webT("toast.rollbackFailed");
      toastManager.add({ type: "error", title: webT("rollback.error.revertTitle"), description: message });
      return { ok: false, stale: false, message };
    }
    if (answer.status === "refused") {
      const stale = answer.refusal.reason === "stalePlan";
      if (!stale) toastManager.add({ type: "error", title: webT("rollback.error.revertTitle"), description: answer.refusal.message });
      return { ok: false, stale, message: stale ? webT("rollback.preview.stale") : answer.refusal.message };
    }
    if (answer.status !== "restored") return { ok: false, stale: false, message: webT("toast.rollbackFailed") };
    const latest = useCheckpointRollbackStore.getState();
    latest.bumpDiffEpoch(threadId);
    latest.setUndoAvailable(threadId, restoredUndoState(client, threadId, turn, answer.redoId, completedRunCount));
    void refreshThreadCheckpoints({ client, threadId }).catch(() => undefined);
    return { ok: true };
  } finally {
    useCheckpointRollbackStore.getState().setReverting(threadId, false);
  }
}

/** The strip's Undo (after a restore) or Redo (after an undo): checkpoint_redo with the latest redoId. */
export async function redoCheckpointRestore(input: {
  readonly client: HostClient;
  readonly threadId: string;
  readonly undo: ThreadUndoState;
}): Promise<boolean> {
  const { client, threadId, undo } = input;
  const store = useCheckpointRollbackStore.getState();
  if (!undo.redoId || store.revertingByThread[threadId]) return false;
  const undoing = undo.redoPhase !== "undone";
  const title = undoing ? webT("rollback.error.undoTitle") : webT("rollback.redo.errorTitle");
  store.setReverting(threadId, true);
  try {
    let answer: CheckpointRestoreAnswer;
    try {
      answer = await client.checkpointRedo({ threadId, redoId: undo.redoId });
    } catch (error) {
      toastManager.add({ type: "error", title, description: error instanceof Error && error.message ? error.message : webT("toast.rollbackFailed") });
      return false;
    }
    if (answer.status !== "restored") {
      const refusal = answer.status === "refused" ? answer.refusal : null;
      toastManager.add({ type: "error", title, description: refusal?.message ?? webT("toast.rollbackFailed") });
      if (refusal?.reason === "redoUnavailable") useCheckpointRollbackStore.getState().clearUndoAvailable(threadId);
      return false;
    }
    const latest = useCheckpointRollbackStore.getState();
    latest.bumpDiffEpoch(threadId);
    latest.setUndoAvailable(threadId, { ...undo, redoId: answer.redoId, redoPhase: undoing ? "undone" : "restored" });
    if (undoing) {
      toastManager.add({ type: "success", title: webT("rollback.undoSuccess.title"), description: webT("rollback.undoSuccess.description") });
    }
    void refreshThreadCheckpoints({ client, threadId }).catch(() => undefined);
    return true;
  } finally {
    useCheckpointRollbackStore.getState().setReverting(threadId, false);
  }
}
