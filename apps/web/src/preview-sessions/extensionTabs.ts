import { extractBrowserTabIdFromCursorTargetId, isBrowserTabCursorTargetId } from "@goat2/client";
import type { ScreenTargetLabel } from "@goat2/contracts-rs";
import type { Cursor } from "./activeProjectionController.ts";
import { browserTabCardId } from "./previewCardIdentity.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import { UNNAMED_BROWSER_TARGET } from "./shownCardTarget.ts";

/** A tab of the person's own browser, driven through the GOAT extension. No window hosts a session for it, so the host's
 * cursor is the only live sign of it: a running call names no tab, and a finished one may not either. */
export function extensionTabId(targetId: string): string | null {
  const tabId = extractBrowserTabIdFromCursorTargetId(targetId) ?? targetId.trim();
  return tabId.startsWith("chrome:") ? tabId : null;
}

export const isTabCursor = (targetId: string): boolean => isBrowserTabCursorTargetId(targetId) || extensionTabId(targetId) !== null;

/** GOAT can bring its own browser tab or an app to the person, not a tab of another browser. */
export const canTakeOver = (card: PreviewCard): boolean =>
  card.status !== "stopped" && (card.kind === "desktop" || (card.kind === "browser" && !card.tabId?.startsWith("chrome:")));

/** The tab a finished call drove. Every tab of the extension, Aside's too, reports the engine "chrome", and a call may leave
 * the tab out: it drove the only tab the run knew by then. Null when that tab is closed or could be one of several, whose own
 * cards stand for the call. */
export function withExtensionTab(target: ScreenTargetLabel, tabs: readonly Cursor[], seq: number, engine: string | undefined): ScreenTargetLabel | null {
  if (target.kind !== "tab" || target.tabId || (engine !== undefined && engine !== "chrome")) return target;
  const known = tabs.filter((tab) => (tab.since ?? 0) < seq);
  const [only] = known;
  if (!only) return target;
  const tabId = known.length === 1 && only.phase !== "hidden" ? extensionTabId(only.targetId) : null;
  return tabId === null ? null : { ...target, tabId };
}

/** Puts one working card per open extension tab of the run. */
export function placeExtensionTabCards(
  cards: Map<string, PreviewCard>,
  tabs: readonly Cursor[],
  card: Pick<PreviewCard, "thread" | "handoffReason"> & { readonly threadId: string; readonly runId: string },
  isWaiting: boolean,
  lastSeen: (tabId: string) => Pick<PreviewCard, "imageRef"> & { readonly target?: string | undefined },
): void {
  for (const tab of tabs) {
    const tabId = extensionTabId(tab.targetId);
    if (tabId === null || tab.phase === "hidden") continue;
    const id = browserTabCardId(card.threadId, tabId);
    const { target = UNNAMED_BROWSER_TARGET, imageRef } = lastSeen(tabId);
    cards.set(id, {
      ...(imageRef ? { imageRef } : {}),
      target,
      ...cards.get(id),
      ...card,
      id,
      kind: "browser",
      tabId,
      status: isWaiting || tab.needsYou ? "waiting" : tab.phase === "yielded" ? "paused" : "working",
      keepLive: true,
    });
  }
}
