// GOAT 2 seam: In-thread conversation rewind & branch switching actions + timeline controller. The controller also
// owns the inline user-message editor (Edit on the hover bar): resend through rewind_branch, or restore files only.
import { useRef, useState } from "react";
import type { ThreadBranchProjection } from "@goat2/client";
import { fallbackText } from "@goat2/client/quoted-reply";
import type { QuotedMessageView } from "@goat2/contracts";
import type { TurnCheckpoint } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useHostStatusFlag } from "../host/hostStatusFlag.ts";
import { webT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast.tsx";
import {
  currentThreadUndoMarker,
  formatCheckpointTargetLabel,
  refreshThreadCheckpoints,
  useCheckpointRollbackStore,
} from "../state/checkpointRollback.ts";
import { applyCheckpointPlan, useCheckpointPlanSupported } from "../state/checkpointPlanRestore.ts";
import type { Goat2RunSummary } from "./projectThread.ts";
import type { RewindEditOutcome, RewindEditParams, TimelineBranchContextValue } from "./threadContext.ts";

export interface RewindBranchDialogRequest {
  readonly threadId: string;
  readonly targetRunId: string;
  /** The edited user message: one run can carry several queued messages, so the run alone does not name the row. */
  readonly messageId: string;
  readonly messageText: string;
  /** The quote saved in the message's own text: the edit writes it back above the new text. */
  readonly legacyQuote?: QuotedMessageView | undefined;
  /** The host's id of the message. */
  readonly inputId?: string | undefined;
  /** Ready checkpoint turn matching the rewind parent (0 for before Turn 1, or parent run's turn); null if unavailable. */
  readonly checkpointTurn: number | null;
}

/** The message being edited; its checkpoint pairing is derived on each render. */
interface EditTarget extends Omit<RewindBranchDialogRequest, "checkpointTurn"> {
  /** Whether the host served the plan restore when the edit opened: held while a reconnect waits for its status. */
  readonly planServed: boolean;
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
  /** The host's id of the edited message, whose quote the new one keeps. */
  readonly editedInputId?: string | undefined;
  readonly restoreCheckpointTurn?: number | undefined;
  readonly expectedPlanHash?: string | undefined;
  readonly completedRunCount?: number | undefined;
}): Promise<RewindBranchOutcome> {
  const { client, threadId, targetRunId, newText, editedInputId, restoreCheckpointTurn, expectedPlanHash, completedRunCount } = input;
  const body = {
    threadId,
    targetRunId,
    ...(newText !== undefined ? { newText } : {}),
    ...(editedInputId !== undefined ? { editedInputId } : {}),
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
  /** Whether the log line of this input is loaded, so the host is sure to know it in its run. */
  readonly isLoadedInput: (inputId: string) => boolean;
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
    isLoadedInput,
    onConfirmRestoreFiles,
  } = input;
  const [dialog, setDialog] = useState<EditTarget | null>(null);
  const [busy, setBusy] = useState(false);
  const inFlightRef = useRef(false);
  // An edit belongs to its thread: leaving the thread closes it, so coming back never reopens a stale editor.
  if (dialog !== null && dialog.threadId !== threadId) setDialog(null);
  const target = dialog?.threadId === threadId ? dialog : null;
  // The flag of the machine the thread runs on: this host itself, or this host forwarding to the machine that is known.
  const branching = useHostStatusFlag(client, (c) =>
    !isRemoteThread ? c.conversationBranching?.() : remoteMachineKnown ? c.remoteConversationBranching?.() : null);
  if (dialog !== null && branching === false) setDialog(null);
  const enabled = !stopped && branching === true;
  // A reconnect clears the flags until the host's next status: an open edit stays, with its typed text, until it says no.
  const editWaits = !stopped && branching === null && target !== null;
  const resolveLocalRunId = (projectedRunId: string) => resolveLocalBranchRunId(threadId, projectedRunId, composedRuns);

  const planSupported = useCheckpointPlanSupported(client, threadId);
  const canPairFiles = supportsConversationRollback && (planSupported || (editWaits && target.planServed));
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

  const openRewind = (next: { readonly runId: string; readonly messageId: string; readonly messageText: string; readonly legacyQuote?: QuotedMessageView | undefined; readonly inputId?: string | undefined }) => {
    if (!enabled || isWorking || isRevertingCheckpoint || inFlightRef.current) return;
    setDialog({ threadId, targetRunId: next.runId, messageId: next.messageId, messageText: next.messageText, legacyQuote: next.legacyQuote, inputId: next.inputId, planServed: planSupported });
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
      return { sent: true };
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
      newText: request.legacyQuote ? fallbackText(request.legacyQuote, params.newText) : params.newText,
      editedInputId: request.inputId !== undefined && isLoadedInput(request.inputId) ? request.inputId : undefined,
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
      if (editWaits) return Promise.resolve(); // the rollback dialog can preview only once the host's status is back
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

  const contextValue: TimelineBranchContextValue | null = enabled || editWaits
    ? {
        branches,
        switching: busy || isRevertingCheckpoint || editWaits,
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
