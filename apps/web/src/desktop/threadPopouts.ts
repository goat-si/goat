// P15: the desktop app's thread popout windows (window.goat2Desktop.threadPopouts; apps/desktop/src/window/
// threadPopoutWindow.ts keeps them). Every "Pop out thread" entry (thread menu, command palette, thread header) goes
// through popOutThread, which says why when no window opened.
import type { DesktopThreadPopoutRef, DesktopThreadPopoutsBridge } from "../env.d.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { webT } from "../i18n/index.ts";

/** The bridge when this page runs in the desktop app (and main trusts it), else null: web and mobile show no popouts. */
export function threadPopoutsBridge(): DesktopThreadPopoutsBridge | null {
  return (typeof window === "undefined" ? undefined : window.goat2Desktop?.threadPopouts) ?? null;
}

/** The popout reference of a host card. */
export function threadPopoutRefOf(card: { readonly id: string; readonly machine?: { readonly nodeId: string } | null | undefined }): DesktopThreadPopoutRef {
  return { threadId: card.id, machineId: card.machine?.nodeId ?? null };
}

/** The popout reference of a cards key (a remote thread's key names its machine), or a raw id on the given machine. */
export function threadPopoutRefOfKey(key: string, machineId: string | null): DesktopThreadPopoutRef {
  const parts = threadKeyParts(key);
  return parts ? { threadId: parts.threadId, machineId: parts.nodeId } : { threadId: key, machineId };
}

/** Opens the thread in its own window (or focuses it); a full set of popouts or a refused window says so in a toast. */
export async function popOutThread(ref: DesktopThreadPopoutRef): Promise<void> {
  const bridge = threadPopoutsBridge();
  if (bridge === null) return;
  try {
    const result = await bridge.open(ref);
    if (result.ok) return;
    toastManager.add(
      result.reason === "limit"
        ? { type: "info", title: webT("popout.limit.title"), description: webT("popout.limit.description", { limit: result.limit }) }
        : { type: "error", title: webT("popout.failed.title"), description: webT("popout.failed.description") },
    );
  } catch {
    toastManager.add({ type: "error", title: webT("popout.failed.title"), description: webT("popout.failed.description") });
  }
}
