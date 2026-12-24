// The launched threads the host holds back under each launcher row (launch_pages/3): how many, and which rows they keep
// in Priority because they are unread. The sidebar adds them to the threads it has.
import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import type { LaunchFold, LaunchFoldThread } from "@goat2/client/runtime/state/launchFold";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { useEffect } from "react";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { threadKey } from "../host/threadIdentity.ts";

/** The scoped key of a page's launcher row. */
export const heldRowKey = (page: Pick<ProjectPageState, "nodeId" | "parentThreadId">) =>
  scopedThreadKey(scopeThreadRef((page.nodeId ?? GOAT2_ENVIRONMENT_ID) as never, page.parentThreadId as never));

let lastUnread: ReadonlyMap<string, number> = new Map();

/** Held unread threads by launcher row; the same map while no count changed, so the partition keeps its fast paths. */
export function heldUnreadOf(pages: readonly ProjectPageState[]): ReadonlyMap<string, number> {
  const next = new Map(pages.flatMap((page) => (page.unreadCount ? [[heldRowKey(page), page.unreadCount] as const] : [])));
  if (next.size !== lastUnread.size || [...next].some(([key, count]) => lastUnread.get(key) !== count)) lastUnread = next;
  return lastUnread;
}

/** The row and every row folded under it that hold unread threads back. */
export function heldUnreadUnder<T extends Pick<LaunchFoldThread, "environmentId" | "id">>(
  fold: Pick<LaunchFold<T>, "childrenByParentKey">,
  held: ReadonlyMap<string, number>,
  key: string,
  keyOf: (thread: T) => string,
): readonly string[] {
  if (held.size === 0) return [];
  const found: string[] = [];
  const pending = [key];
  for (let at = pending.pop(); at !== undefined; at = pending.pop()) {
    if (held.has(at)) found.push(at);
    for (const child of fold.childrenByParentKey.get(at) ?? []) pending.push(keyOf(child));
  }
  return found;
}

/** Loads the held unread threads of these launchers and marks each read. False when one could not be. */
export async function readHeldUnread(
  launchers: readonly { readonly id: string; readonly machine?: { readonly nodeId: string } | null | undefined }[],
  pager: Pick<ProjectCardPager, "loadUnread"> | undefined,
  markRead: (threadKey: string) => Promise<boolean>,
): Promise<boolean> {
  let ok = true;
  for (const launcher of launchers) {
    const cards = await pager?.loadUnread(launcher.id, launcher.machine?.nodeId);
    if (!cards) { ok = false; continue; }
    for (const card of cards) if (card.unread && !(await markRead(threadKey(card.id, card.machine)))) ok = false;
  }
  return ok;
}

/** A launcher hidden from Projects leaves its launched threads there as rows of their own, so they must be loaded. */
export function useFillHiddenLaunches(pager: ProjectCardPager | undefined, pages: readonly ProjectPageState[]) {
  // ratchet-allow react-effect-hooks -- reads the next host page of a hidden launcher until none is held back
  useEffect(() => {
    for (const page of pages) {
      if (page.remaining > 0 && !page.loading && !page.failed && page.parentThreadId !== undefined) void pager?.nextChildren(page.parentThreadId, page.nodeId);
    }
  }, [pager, pages]);
}
