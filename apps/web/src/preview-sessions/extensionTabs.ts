import { extractBrowserTabIdFromCursorTargetId, isBrowserTabCursorTargetId } from "@goat2/client";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ThreadView } from "../host/store.ts";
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

interface ExtensionTab {
  readonly tabId: string;
  readonly cursor: Cursor;
  readonly since: number;
}

/** The site a finished call last named for this tab. A call that names no tab counts while the run knew only this one. */
function siteOf(tab: ExtensionTab, tabs: readonly ExtensionTab[], view: ThreadView, runId: string): string | undefined {
  for (const line of view.lines.toReversed()) {
    if (line.type !== "item.completed" || line.runId !== runId || !isKnownTurnItem(line.item) || line.item.type !== "dynamic_tool") continue;
    const at = Date.parse(line.item.completedAt ?? line.at);
    const known = tabs.filter(({ since }) => since <= at);
    const isOnly = known.length === 1 && known[0] === tab;
    const target = line.item.outputMeta?.screenRun?.targets?.findLast((each) => each.kind === "tab" && (each.tabId ? each.tabId === tab.tabId : isOnly));
    if (target?.label) return target.label;
  }
  return undefined;
}

/** Puts one card per extension tab of the run. They stand for the cards of calls that name no tab and for the placeholder. */
export function placeExtensionTabCards(
  cards: Map<string, PreviewCard>,
  cursors: readonly Cursor[],
  view: ThreadView,
  card: Pick<PreviewCard, "thread"> & { readonly threadId: string; readonly runId: string },
  isWaiting: boolean,
  handoffReason: string | undefined,
): void {
  const tabs = cursors.flatMap((cursor): ExtensionTab[] => {
    const tabId = cursor.threadId === card.threadId && cursor.runId === card.runId ? extensionTabId(cursor.targetId) : null;
    return tabId === null ? [] : [{ tabId, cursor, since: cursor.since ?? 0 }];
  });
  if (tabs.length === 0) return;
  const isLive = tabs.some(({ cursor }) => cursor.phase !== "hidden");
  for (const [id, each] of cards) {
    const isUnnamedTab = each.kind === "browser" && !each.tabId && each.engine !== "builtin";
    if (each.threadId === card.threadId && (isUnnamedTab || (isLive && each.kind === "unresolved"))) cards.delete(id);
  }
  for (const tab of tabs) {
    if (tab.cursor.phase === "hidden") continue;
    const id = browserTabCardId(card.threadId, tab.tabId);
    const known = cards.get(id);
    cards.set(id, {
      ...known,
      ...card,
      ...(handoffReason ? { handoffReason } : {}),
      id,
      kind: "browser",
      tabId: tab.tabId,
      target: known?.target ?? siteOf(tab, tabs, view, card.runId) ?? UNNAMED_BROWSER_TARGET,
      status: isWaiting || tab.cursor.needsYou ? "waiting" : tab.cursor.phase === "yielded" ? "paused" : "working",
      keepLive: true,
    });
  }
}
