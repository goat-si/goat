// The launched threads the host holds back under each launcher row (launch_pages/3): how many, and which rows they keep
// in Priority because they are unread. The sidebar adds them to the threads it has.
import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import type { LaunchFold, LaunchFoldThread } from "@goat2/client/runtime/state/launchFold";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { useSyncExternalStore } from "react";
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

export interface HeldRow {
  readonly key: string;
  readonly launchers: readonly { readonly id: string; readonly machine?: { readonly nodeId: string } | null | undefined }[];
}

/** Loads the unread threads held under these rows, then marks them all read in one update. Answers with the rows that
 * still have one, because a load or a read failed. */
export async function readHeldUnread(
  rows: readonly HeldRow[],
  pager: Pick<ProjectCardPager, "loadUnread"> | undefined,
  markThreadsRead: (threadKeys: readonly string[]) => Promise<ReadonlySet<string>>,
): Promise<readonly string[]> {
  const failed = new Set<string>();
  const rowOf = new Map<string, string>();
  for (const { key, launchers } of rows) {
    for (const launcher of launchers) {
      const cards = await pager?.loadUnread(launcher.id, launcher.machine?.nodeId);
      if (!cards) { failed.add(key); continue; }
      for (const card of cards) if (card.unread) rowOf.set(threadKey(card.id, card.machine), key);
    }
  }
  if (rowOf.size > 0) for (const thread of await markThreadsRead([...rowOf.keys()])) failed.add(rowOf.get(thread) ?? thread);
  return [...failed];
}

/** A launcher hidden from Projects leaves its launched threads there as rows of their own, so they must be loaded. */
export function useFillHiddenLaunches(pager: ProjectCardPager | undefined, pages: readonly ProjectPageState[]) {
  const keys = pages.map(heldRowKey).join("\n");
  const subscribe = () => {
    if (!pager || !keys) return () => {};
    const wanted = new Set(keys.split("\n"));
    const fill = () => {
      for (const page of pager.getLaunchSnapshot()) {
        if (page.remaining > 0 && !page.loading && !page.failed && page.parentThreadId !== undefined && wanted.has(heldRowKey(page))) void pager.nextChildren(page.parentThreadId, page.nodeId);
      }
    };
    fill();
    return pager.subscribe(fill);
  };
  useSyncExternalStore(subscribe, nothing, nothing);
}

const nothing = () => null;
const NO_PAGES: readonly ProjectPageState[] = [];
const noPages = () => NO_PAGES;
const noSubscribe = () => () => {};

/** The launch pages the host holds back; the same array while none changed. */
export const useLaunchPages = (pager: ProjectCardPager | undefined): readonly ProjectPageState[] =>
  useSyncExternalStore(pager?.subscribe ?? noSubscribe, pager?.getLaunchSnapshot ?? noPages, noPages);

/** How many quiet launched threads of this thread the host holds back, and the read of the next ones. */
export function useHeldLaunches(pager: ProjectCardPager | undefined, launcher: { readonly id: string; readonly machine?: { readonly nodeId: string } | null | undefined }) {
  const page = useLaunchPages(pager).find((p) => p.parentThreadId === launcher.id && p.nodeId === launcher.machine?.nodeId);
  return { count: page?.remaining ?? 0, load: () => void pager?.nextChildren(launcher.id, launcher.machine?.nodeId) };
}
