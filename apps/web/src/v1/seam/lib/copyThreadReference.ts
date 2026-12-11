import { webT } from "../../../i18n/index.ts";
// Seam (G20) for v1 apps/web/src/lib/copyThreadReference.ts @916b5ccc1b2:
// Copies thread ID or thread reference to the clipboard with v1 toast feedback.
import type { ThreadReferenceCopyTarget } from "@goat2/client-runtime/thread-reference";
import type { ThreadId } from "@goat2/contracts";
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
    title: webT("toast.copyThreadId"),
    description: threadId,
    icon,
    run: async () => {
      try {
        if (await copyText(threadId)) {
          toastManager.add({ type: "success", title: webT("toast.copiedThreadId") });
        }
      } catch (error) {
        toastManager.add({
          type: "error",
          title: webT("toast.copyThreadIdFailed"),
          description: error instanceof Error ? error.message : webT("app.errorBoundary.copyFailed"),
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
      description: error instanceof Error ? error.message : webT("app.errorBoundary.copyFailed"),
    });
  }
}
