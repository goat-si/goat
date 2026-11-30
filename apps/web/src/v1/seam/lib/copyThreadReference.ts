// Seam (G20) for v1 apps/web/src/lib/copyThreadReference.ts @916b5ccc1b2:
// Copies thread ID or thread reference to the clipboard with v1 toast feedback.
import type { ThreadReferenceCopyTarget } from "@goat/client-runtime/thread-reference";
import type { ThreadId } from "@goat/contracts";
import type { ReactNode } from "react";
import { toastManager } from "../../components/ui/toast";

async function copyText(text: string): Promise<boolean> {
  if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
    return false;
  }
  await navigator.clipboard.writeText(text);
  return true;
}

export function threadIdCopyAction(threadId: ThreadId, icon: ReactNode) {
  return {
    kind: "action" as const,
    value: "action:copy-thread-id",
    searchTerms: ["copy", "thread", "id"],
    title: "Copy thread ID",
    description: threadId,
    icon,
    run: async () => {
      try {
        if (await copyText(threadId)) {
          toastManager.add({ type: "success", title: "Copied thread ID" });
        }
      } catch (error) {
        toastManager.add({
          type: "error",
          title: "Could not copy thread ID",
          description: error instanceof Error ? error.message : "Clipboard unavailable",
        });
      }
    },
  };
}

export async function copyThreadReference(target: ThreadReferenceCopyTarget): Promise<void> {
  try {
    if (await copyText(target.value)) {
      toastManager.add({ type: "success", title: target.successTitle });
    }
  } catch (error) {
    toastManager.add({
      type: "error",
      title: target.failureTitle,
      description: error instanceof Error ? error.message : "Clipboard unavailable",
    });
  }
}
