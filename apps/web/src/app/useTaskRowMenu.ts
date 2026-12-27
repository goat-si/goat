// The context menu of a task row (#5893): Open, Archive and Delete for a worker a bot or an agent started, a failed one
// included, with the confirmations, host commands and delete undo the sidebar uses (ThreadMode archiveThread,
// deleteThread). Archive and Delete wait while the task runs. Keys are store keys (threadKey: machine-scoped for a remote
// worker).
import { deletingHere } from "../threads/threadsDeletedHere.ts";
import type { ContextMenuItem } from "@goat2/contracts";
import { useRef } from "react";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import type { TaskRowMenu } from "../feature-sdk/slots.ts";
import type { HostClient } from "../host/client.ts";
import { webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { confirmDialog, getThreadConfirmations, isConfirmDialogActive } from "../surfaces.shell.ts";
import { runWithThreadConfirmation } from "../threads/threadConfirmations.ts";
import { notifyDeleteReceiptsChanged, showThreadDeletedUndoToast } from "../sidebar/threadDeleteUndoToast.ts";
import { stackedThreadToast, toastManager } from "../components/ui/toast";

export type TaskRowMenuId = "open" | "archive" | "delete";

export interface TaskRowMenuActions {
  readonly open: (key: string) => void;
  readonly archive: (key: string) => void;
  readonly remove: (key: string) => void;
}


export function taskRowMenuItems(running: boolean): ReadonlyArray<ContextMenuItem<TaskRowMenuId>> {
  return [
    { id: "open", label: webT("sidebar.childMenu.open") },
    { id: "archive", label: webT("sidebar.childMenu.archive"), disabled: running },
    { id: "delete", label: webT("sidebar.childMenu.delete"), destructive: true, disabled: running },
  ];
}

export async function openTaskRowMenu(
  key: string,
  running: boolean,
  position: { readonly x: number; readonly y: number },
  actions: TaskRowMenuActions,
): Promise<void> {
  const picked = await showContextMenuFallback(taskRowMenuItems(running), position);
  if (picked === "open") actions.open(key);
  else if (picked === "archive") actions.archive(key);
  else if (picked === "delete") actions.remove(key);
}

function failed(message: string): void {
  toastManager.add(stackedThreadToast({ type: "error", title: message }));
}

/** The shell's task row menu for a feature's task list (slot prop `onTaskMenu`). */
export function useTaskRowMenu(client: HostClient, open: (key: string) => void, onDeleted?: (key: string) => void): TaskRowMenu {
  const inFlight = useRef(new Set<string>());
  const cardOf = (key: string) => client.getSnapshot().state.cards[key];
  const archive = (key: string) => {
    const card = cardOf(key);
    if (!card) return;
    const scope = card.machine ? { machine: card.machine } : {};
    runWithThreadConfirmation({
      action: "archive",
      key,
      title: card.title,
      settings: getThreadConfirmations(),
      confirm: confirmDialog,
      isDialogActive: isConfirmDialogActive,
      inFlight: inFlight.current,
      deleteContext: { machine: card.machine ?? null },
      onConfirmed: () => {
        void client.command({ type: "archive_thread", threadId: key, archived: true, ...scope }).then((r) => {
          if (!r.ok) failed(webT("sidebar.childMenu.archiveFailed", { reason: r.error?.message ? localizeHostError(r.error.message) : "" }));
        });
      },
    });
  };
  const remove = (key: string) => {
    const card = cardOf(key);
    if (!card) return;
    runWithThreadConfirmation({
      action: "delete",
      key,
      title: card.title,
      settings: getThreadConfirmations(),
      confirm: confirmDialog,
      isDialogActive: isConfirmDialogActive,
      inFlight: inFlight.current,
      deleteContext: { softDeleteReceipts: client.softDeleteReceipts(), machine: card.machine ?? null },
      onConfirmed: () => {
        void deletingHere(key, () => client.deleteThread(key, card.machine ?? undefined)).then((r) => {
          if (!r.ok) {
            failed(webT("sidebar.childMenu.deleteFailed", { reason: r.error?.message ? localizeHostError(r.error.message) : "" }));
            return;
          }
          onDeleted?.(key);
          notifyDeleteReceiptsChanged();
          if (r.value?.deleteReceipt) showThreadDeletedUndoToast({ client, receipt: r.value.deleteReceipt, title: card.title });
        });
      },
    });
  };
  return (key, running, position) => void openTaskRowMenu(key, running, position, { open, archive, remove });
}
