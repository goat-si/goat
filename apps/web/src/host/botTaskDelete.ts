// Confirmed deletion of a bot task from Tasks. Normal delete keeps the host's recovery copy and Undo.
// Permanent delete is a second explicit choice and purges only the receipt that delete just returned.
import type { HostClient } from "./client.ts";
import type { ThreadCard } from "./wire.ts";
import { botTaskBucket } from "./cardSelectors.ts";
import { threadKey } from "./threadIdentity.ts";
import { deletingHere } from "../threads/threadsDeletedHere.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { webT } from "../i18n/index.ts";
import { notifyDeleteReceiptsChanged, showThreadDeletedUndoToast } from "../sidebar/threadDeleteUndoToast.ts";
import { threadConfirmationPrompt } from "../threads/threadConfirmations.ts";

type DeleteClient = Pick<HostClient, "deleteThread" | "command" | "softDeleteReceipts">;

export function botTaskCanDelete(
  card: Pick<ThreadCard, "status" | "workspace"> & Partial<Pick<ThreadCard, "needsYou" | "latestRunOutcome" | "activeRunId" | "openAsks" | "openResends">>,
): boolean {
  const bucket = botTaskBucket(card);
  return bucket === "failed" || bucket === "done";
}

export type BotTaskDeleteResult =
  | { readonly status: "cancelled" }
  | { readonly status: "deleted" }
  | { readonly status: "stop"; readonly message: string }
  | { readonly status: "error"; readonly message: string };

const inFlight = new Set<string>();

function hostReason(message: string | null | undefined): string {
  return (message ? localizeHostError(message) : null) ?? webT("botHome.tasks.errorGeneric");
}

/** Asks, then deletes one task on its own machine. Permanent mode purges only that call's receipt, and never a remote one. */
export async function deleteBotTask(input: {
  readonly client: DeleteClient;
  readonly card: ThreadCard;
  readonly mode: "recover" | "permanent";
}): Promise<BotTaskDeleteResult> {
  const { client, card, mode } = input;
  if (!botTaskCanDelete(card)) {
    return { status: "stop", message: webT("botHome.tasks.stopFirst", { title: card.title }) };
  }
  if (mode === "permanent" && card.machine) {
    return { status: "error", message: webT("botHome.tasks.deleteError", { title: card.title, reason: webT("botHome.tasks.errorGeneric") }) };
  }
  const lock = threadKey(card.id, card.machine);
  if (inFlight.has(lock)) return { status: "cancelled" };
  inFlight.add(lock);
  try {
    const message = mode === "permanent"
      ? webT("botHome.tasks.deletePermanentPrompt", { title: card.title })
      : threadConfirmationPrompt("delete", card.title, {
          softDeleteReceipts: client.softDeleteReceipts(),
          machine: card.machine ?? null,
        }).message;
    if (!(await confirmWithDialogFallback(message, { variant: "destructive", initialFocus: "cancel", labels: { confirm: webT("sidebar.childMenu.delete") } }))) return { status: "cancelled" };
    let deleted;
    try {
      deleted = await deletingHere(lock, () => card.machine ? client.deleteThread(card.id, card.machine) : client.deleteThread(card.id));
    } catch (error) {
      const reason = error instanceof Error && error.message.trim().length > 0 ? hostReason(error.message) : webT("botHome.tasks.errorGeneric");
      return { status: "error", message: webT("botHome.tasks.deleteError", { title: card.title, reason }) };
    }
    if (!deleted.ok) {
      return { status: "error", message: webT("botHome.tasks.deleteError", { title: card.title, reason: hostReason(deleted.error?.message) }) };
    }
    notifyDeleteReceiptsChanged();
    const receipt = deleted.value?.deleteReceipt;
    if (receipt && receipt.threadId !== card.id) {
      return { status: "error", message: webT("botHome.tasks.purgeError", { title: card.title, reason: webT("botHome.tasks.errorGeneric") }) };
    }
    if (mode === "permanent" && !receipt && client.softDeleteReceipts() === true) {
      return { status: "error", message: webT("botHome.tasks.purgeError", { title: card.title, reason: webT("botHome.tasks.errorGeneric") }) };
    }
    if (mode !== "permanent" || !receipt || card.machine) {
      if (receipt) showThreadDeletedUndoToast({ client, receipt, title: card.title });
      return { status: "deleted" };
    }
    let purged;
    try {
      purged = await client.command({ type: "purge_delete_receipt", receiptId: receipt.receiptId });
    } catch (error) {
      showThreadDeletedUndoToast({ client, receipt, title: card.title });
      const reason = error instanceof Error && error.message.trim().length > 0 ? hostReason(error.message) : webT("botHome.tasks.errorGeneric");
      return { status: "error", message: webT("botHome.tasks.purgeError", { title: card.title, reason }) };
    }
    if (!purged.ok) {
      showThreadDeletedUndoToast({ client, receipt, title: card.title });
      return { status: "error", message: webT("botHome.tasks.purgeError", { title: card.title, reason: hostReason(purged.error?.message) }) };
    }
    notifyDeleteReceiptsChanged();
    return { status: "deleted" };
  } finally {
    inFlight.delete(lock);
  }
}
