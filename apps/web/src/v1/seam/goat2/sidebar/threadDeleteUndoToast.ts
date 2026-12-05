import { localizeHostError } from "../../../../i18n/hostErrors";
// 5s Undo toast for soft-deleted threads (Verdict #36, UX-P5-SAFETY-DOCK) + lightweight change
// notification so Settings › Archived threads refreshes its Recently deleted list immediately.
import type { HostClient } from "../../../../host/client.ts";
import type { ThreadDeleteReceipt } from "../../../../host/wire.ts";
import { webT } from "../../../../i18n/index.ts";
import { stackedThreadToast, toastManager } from "../../../components/ui/toast";

const DELETE_UNDO_TIMEOUT_MS = 5_000;

const listeners = new Set<() => void>();

export function subscribeDeleteReceiptsChanged(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function notifyDeleteReceiptsChanged(): void {
  for (const listener of listeners) listener();
}

export interface ShowThreadDeletedUndoToastInput {
  readonly client: Pick<HostClient, "command">;
  readonly receipt: ThreadDeleteReceipt;
  readonly title?: string | null | undefined;
  readonly onRestored?: ((threadId: string) => void) | undefined;
}

export function showThreadDeletedUndoToast({
  client,
  receipt,
  title,
  onRestored,
}: ShowThreadDeletedUndoToastInput): string {
  const displayTitle =
    (title?.trim() || receipt.title?.trim()) || webT("sidebar.deleted.untitled");
  let undone = false;
  const toastId = toastManager.add({
    type: "success",
    title: webT("threadDelete.toast.deletedTitle", { title: displayTitle }),
    description: webT("threadDelete.toast.deletedDescription"),
    timeout: DELETE_UNDO_TIMEOUT_MS,
    actionProps: {
      children: webT("threadDelete.toast.undo"),
      onClick: () => {
        if (undone) return;
        undone = true;
        toastManager.close(toastId);
        void client
          .command({ type: "restore_deleted_thread", receiptId: receipt.receiptId })
          .then(
            (result) => {
              if (result.ok) {
                notifyDeleteReceiptsChanged();
                onRestored?.(result.value?.threadId ?? receipt.threadId);
                return;
              }
              toastManager.add(
                stackedThreadToast({
                  type: "error",
                  title: webT("threadDelete.toast.restoreFailedTitle"),
                  description:
                    (result.error?.message ? localizeHostError(result.error.message) : null) ?? webT("threadDelete.toast.restoreFailedGeneric"),
                }),
              );
            },
            (error: unknown) => {
              toastManager.add(
                stackedThreadToast({
                  type: "error",
                  title: webT("threadDelete.toast.restoreFailedTitle"),
                  description:
                    error instanceof Error && error.message.trim().length > 0
                      ? error.message
                      : webT("threadDelete.toast.restoreFailedGeneric"),
                }),
              );
            },
          );
      },
    },
  });
  return toastId;
}
