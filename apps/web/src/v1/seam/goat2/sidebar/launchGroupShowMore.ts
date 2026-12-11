// GOAT 2 seam: a launch group's "+N more" over v1 useLaunchGroups (lifted byte for byte, so it cannot change).
// Owner rule 2026-12-05: "+N more" lasts for the session while the group stays open, also as launched threads arrive,
// and collapsing the group resets it, so opening it again lists the short list. GOAT 1 keeps it across a collapse:
// useLaunchGroups.ts:116-125 (toggle) never touches the session showAll set that 118-119 fills (916b5ccc1b2).
// This module owns that set instead, and v1's own showAll is never called, so v1's capped list (with the open thread's
// child kept) is what a group without "+N more" lists.
// PERF-P1-05: each "+N more" reveals the next LAUNCH_GROUP_PAGE_COUNT launched threads instead of all of them, so a
// launch with hundreds of finished threads never mounts them in one click. Children arrive sorted needs-you, running,
// then finished (sortLaunchGroupChildren), and a child that needs attention is listed even when the page misses it
// (shownLaunchChildrenWithAttention keeps the sort order), so paging holds back finished threads. GOAT 1 shows every
// child at once (useLaunchGroups.ts:118-119 @ 916b5ccc1b2).
import { useSyncExternalStore } from "react";
import { LAUNCH_GROUP_CHILD_LIMIT, type LaunchFold, type LaunchFoldThread } from "@goat2/client-runtime/state/launch-fold";
import { useLaunchGroups, type LaunchGroups } from "../../../components/sidebar/useLaunchGroups.ts";

/** Launched threads one "+N more" adds to an open group (the sidebar sections page by the same step). */
export const LAUNCH_GROUP_PAGE_COUNT = 50;

/** Extra pages each open group shows, by launcher key; absent means the short list. */
let pagesShown: ReadonlyMap<string, number> = new Map();
const listeners = new Set<() => void>();

function setPagesShown(next: ReadonlyMap<string, number>) {
  pagesShown = next;
  for (const listener of listeners) listener();
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const read = () => pagesShown;

/** Tests start each case with every group back on its short list. */
export function resetLaunchGroupShowMore() {
  setPagesShown(new Map());
}

export type LaunchGroupsWithShowMore<T> = Pick<LaunchGroups<T>, "isExpanded" | "toggle" | "showAll" | "shownChildren">;

/**
 * v1 useLaunchGroups with "+N more" held here: each press adds a page that lasts while the group stays open (threads
 * that arrive meanwhile fill it), and the collapse that closes it puts it back on the short list.
 */
export function useLaunchGroupShowMore<T extends LaunchFoldThread>(
  fold: Pick<LaunchFold<T>, "childrenByParentKey" | "parentKeyByKey">,
  routeThreadKey: string | null,
): LaunchGroupsWithShowMore<T> {
  const groups = useLaunchGroups(fold, routeThreadKey);
  const pages = useSyncExternalStore(subscribe, read, read);
  return {
    isExpanded: groups.isExpanded,
    toggle: (parentKey) => {
      if (groups.isExpanded(parentKey) && pagesShown.has(parentKey)) {
        const next = new Map(pagesShown);
        next.delete(parentKey);
        setPagesShown(next);
      }
      groups.toggle(parentKey);
    },
    showAll: (parentKey) => {
      const children = fold.childrenByParentKey.get(parentKey) ?? [];
      const shown = launchGroupPageLimit(groups.shownChildren(parentKey).length, pagesShown.get(parentKey) ?? 0);
      if (shown >= children.length) return;
      setPagesShown(new Map([...pagesShown, [parentKey, (pagesShown.get(parentKey) ?? 0) + 1]]));
    },
    shownChildren: (parentKey) => {
      const base = groups.shownChildren(parentKey);
      const extra = pages.get(parentKey) ?? 0;
      if (!groups.isExpanded(parentKey) || extra === 0) return base;
      const children = fold.childrenByParentKey.get(parentKey) ?? [];
      const limit = launchGroupPageLimit(base.length, extra);
      return limit >= children.length ? children : children.slice(0, limit);
    },
  };
}

/** How many launched threads an open group lists: its short list (the open thread's child kept) plus the pages added. */
export function launchGroupPageLimit(shortListLength: number, extraPages: number): number {
  return Math.max(shortListLength, LAUNCH_GROUP_CHILD_LIMIT) + extraPages * LAUNCH_GROUP_PAGE_COUNT;
}
