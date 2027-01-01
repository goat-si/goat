import { extractRuntimeTabId } from "@goat2/client";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import { UNNAMED_BROWSER_TARGET } from "./shownCardTarget.ts";
import { resolveBrowserRuntimeTabIds } from "./surfaceStopControls.ts";

/**
 * Cards for popups the person holds and no other card shows any more. The bar above a page knows only the tabs of the
 * panel, so without such a card nothing could hand a popup back.
 */
export function heldPopupCards(
  takeovers: Readonly<Record<string, string>>,
  shownCards: readonly PreviewCard[],
  threadTitle: (threadId: string) => string,
): PreviewCard[] {
  const covered = new Set(shownCards.flatMap(resolveBrowserRuntimeTabIds));
  return Object.entries(takeovers)
    .filter(([runtimeTabId]) => runtimeTabId.includes(":popup:") && !covered.has(runtimeTabId))
    .map(([runtimeTabId, threadId]) => {
      const tabId = extractRuntimeTabId(runtimeTabId);
      return {
        id: JSON.stringify([threadId, "held-popup", runtimeTabId]),
        threadId,
        target: UNNAMED_BROWSER_TARGET,
        thread: threadTitle(threadId),
        status: "stopped",
        kind: "browser",
        runtimeTabId,
        ...(tabId ? { tabId } : {}),
      };
    });
}
