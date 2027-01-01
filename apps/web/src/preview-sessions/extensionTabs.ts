import { extractBrowserTabIdFromCursorTargetId, isBrowserTabCursorTargetId, isPhoneCursorTargetId } from "@goat2/client";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { ThreadView } from "../host/store.ts";
import type { Cursor } from "./activeProjectionController.ts";

/** A tab of the person's own browser, driven through the GOAT extension. No window hosts a session for it, so the host's
 * cursor is the only live sign of it: a running call names no tab, and a finished one may not either. */
export function extensionTabId(targetId: string): string | null {
  const tabId = extractBrowserTabIdFromCursorTargetId(targetId) ?? targetId.trim();
  return tabId.startsWith("chrome:") ? tabId : null;
}

export const isTabCursor = (targetId: string): boolean => isBrowserTabCursorTargetId(targetId) || extensionTabId(targetId) !== null;

interface ShownCursor {
  readonly cursor: Cursor;
  readonly extensionTab: string | null;
  /** Whether a card that names no tab can only be this cursor's: not with two extension tabs in one run. */
  readonly mayAdopt: boolean;
}

/** The run's cursors a card may show. A resting one counts only for an extension tab. */
export function shownCursors(cursors: readonly Cursor[], threadId: string, runId: string, isRemote: boolean): readonly ShownCursor[] {
  const shown = cursors
    .filter((cursor) => cursor.threadId === threadId && cursor.runId === runId && cursor.phase !== "hidden" && !isPhoneCursorTargetId(cursor.targetId))
    .map((cursor) => ({ cursor, extensionTab: isRemote ? null : extensionTabId(cursor.targetId) }))
    .filter(({ cursor, extensionTab }) => cursor.phase !== "resting" || extensionTab !== null);
  const isSingle = shown.filter(({ extensionTab }) => extensionTab !== null).length === 1;
  return shown.map((entry) => ({ ...entry, mayAdopt: entry.extensionTab === null || isSingle }));
}

/** The site the run's finished calls last named for this tab. A call that names no tab counts only for the run's single extension tab. */
export function extensionTabSite(view: ThreadView, runId: string, tabId: string, isOnly: boolean): string | undefined {
  for (const line of view.lines.toReversed()) {
    if (line.type !== "item.completed" || line.runId !== runId || !isKnownTurnItem(line.item) || line.item.type !== "dynamic_tool") continue;
    const target = line.item.outputMeta?.screenRun?.targets?.findLast((each) => each.kind === "tab" && (each.tabId ? each.tabId === tabId : isOnly));
    if (target?.label) return target.label;
  }
  return undefined;
}
