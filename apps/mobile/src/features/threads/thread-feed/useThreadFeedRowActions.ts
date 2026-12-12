import type { RunId } from "@goat2/contracts";
import { startTransition, type Dispatch, type RefObject, type SetStateAction } from "react";
import { copyTextWithHaptic } from "../../../lib/copyTextWithHaptic";
import type { ThreadFeedInteractionState } from "./types";

/** What a row's copy and disclosure controls do to the feed's interaction state. */
export function useThreadFeedRowActions(input: {
  readonly copyFeedbackTimeoutRef: RefObject<ReturnType<typeof setTimeout> | null>;
  readonly setInteractionState: Dispatch<SetStateAction<ThreadFeedInteractionState>>;
  readonly suspendEndScrollMaintenanceForDisclosure: (anchorKey: string | null) => void;
}) {
  const { copyFeedbackTimeoutRef, setInteractionState, suspendEndScrollMaintenanceForDisclosure } =
    input;
  const onCopyWorkRow = (rowId: string, value: string) => {
    copyTextWithHaptic(value, {
      target: "thread-work-row",
      feedback: "selection",
    });
    setInteractionState((current) => ({ ...current, copiedRowId: rowId }));
    if (copyFeedbackTimeoutRef.current) {
      clearTimeout(copyFeedbackTimeoutRef.current);
    }
    copyFeedbackTimeoutRef.current = setTimeout(() => {
      setInteractionState((current) =>
        current.copiedRowId === rowId ? { ...current, copiedRowId: null } : current,
      );
      copyFeedbackTimeoutRef.current = null;
    }, 1200);
  };

  const onToggleWorkGroup = (groupId: string, anchorKey?: string) => {
    suspendEndScrollMaintenanceForDisclosure(anchorKey ?? `work-toggle:${groupId}`);
    startTransition(() => {
      setInteractionState((current) => ({
        ...current,
        expandedWorkGroups: {
          ...current.expandedWorkGroups,
          [groupId]: !(current.expandedWorkGroups[groupId] ?? false),
        },
      }));
    });
  };

  // Lone rows share their group's disclosure state so opened details survive a second call joining.
  const onToggleWorkRow = (rowId: string, anchorKey?: string, groupId?: string) => {
    suspendEndScrollMaintenanceForDisclosure(anchorKey ?? null);
    startTransition(() => {
      setInteractionState((current) => {
        const expanded = !(current.expandedWorkRows[rowId] ?? false);
        return {
          ...current,
          expandedWorkRows: { ...current.expandedWorkRows, [rowId]: expanded },
          ...(groupId === undefined
            ? {}
            : { expandedWorkGroups: { ...current.expandedWorkGroups, [groupId]: expanded } }),
        };
      });
    });
  };

  const onToggleTurnFold = (runId: RunId) => {
    suspendEndScrollMaintenanceForDisclosure(`run-fold:${runId}`);
    startTransition(() => {
      setInteractionState((current) => {
        const next = new Set(current.expandedTurnIds);
        if (next.has(runId)) {
          next.delete(runId);
        } else {
          next.add(runId);
        }
        return { ...current, expandedTurnIds: next };
      });
    });
  };
  return { onCopyWorkRow, onToggleWorkGroup, onToggleWorkRow, onToggleTurnFold };
}
