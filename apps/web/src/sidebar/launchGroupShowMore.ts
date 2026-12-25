// GOAT 2 seam: a launch group's "+N more" over v1 useLaunchGroups (lifted byte for byte, so it cannot change).
// Owner rule 2026-12-05: "+N more" lasts for the session while the group stays open, also as launched threads arrive,
// and collapsing the group resets it, so opening it again lists the short list. GOAT 1 keeps it across a collapse:
// useLaunchGroups.ts:116-125 (toggle) never touches the session showAll set that 118-119 fills (916b5ccc1b2).
// This module owns that set instead, and v1's own showAll is never called, so v1's capped list (with the open thread's
// child kept) is what a group without "+N more" lists.
// PERF-P1-05: each "+N more" reveals the next LAUNCH_GROUP_PAGE_COUNT launched threads instead of all of them, so a
// launch with hundreds of finished threads never mounts them in one click. Children arrive sorted needs-you, running,
// then finished (launchFold.ts). The attention prefix always stays visible. GOAT 1 shows every
// child at once (useLaunchGroups.ts:118-119 @ 916b5ccc1b2).
import { shownLaunchChildrenWithAttention } from "./launchFoldFamilies.ts";
import { useSyncExternalStore } from "react";
import { LAUNCH_GROUP_CHILD_LIMIT, type LaunchFold, type LaunchFoldThread } from "@goat2/client/runtime/state/launchFold";
import { useLaunchGroups, type LaunchGroups } from "../components/sidebar/useLaunchGroups.ts";

/** Launched threads one "+N more" adds to an open group (the sidebar sections page by the same step). */
export const LAUNCH_GROUP_PAGE_COUNT = 50;
/** Groups that may hold "+N more" pages at once; a collapse already drops its group, this bounds the rest. */
const MAX_PAGED_GROUPS = 1024;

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

/** page: a group with its own page size also lists that many first (an external job). */
type GroupSummary = { readonly attention: number; readonly page?: number };

function launchPages<T extends LaunchFoldThread>(
  fold: Pick<LaunchFold<T>, "childrenByParentKey">,
  groups: LaunchGroups<T>,
  pages: ReadonlyMap<string, number>,
  summaries: ReadonlyMap<string, GroupSummary>,
  routeThreadKey: string | null,
) {
  // Subscription hints, the virtual model and the plain renderer share one
  // page per expanded family. Never scan a collapsed group's children.
  const ancestors = new Set(routeThreadKey === null ? [] : groups.ancestorKeys(routeThreadKey));
  const shown = new Map<string, readonly T[]>();
  return (parentKey: string): readonly T[] => {
    if (!groups.isExpanded(parentKey)) return [];
    const cached = shown.get(parentKey);
    if (cached) return cached;
    const children = fold.childrenByParentKey.get(parentKey) ?? [];
    // Only route ancestors need v1's search for the child to reveal. The
    // cached attention count covers the whole exempt prefix in display order.
    const routeCount = ancestors.has(parentKey) ? groups.shownChildren(parentKey).length : 0;
    const shortList = Math.max(routeCount, summaries.get(parentKey)?.attention ?? 0);
    const limit = launchGroupPageLimit(shortList, pages.get(parentKey) ?? 0, summaries.get(parentKey)?.page);
    const page = shownLaunchChildrenWithAttention(children, {
      expanded: true, limit, attentionPrefix: summaries.get(parentKey)?.attention ?? 0,
    });
    shown.set(parentKey, page);
    return page;
  };
}

/**
 * v1 useLaunchGroups with "+N more" held here: each press adds a page that lasts while the group stays open (threads
 * that arrive meanwhile fill it), and the collapse that closes it puts it back on the short list.
 */
export function useLaunchGroupShowMore<T extends LaunchFoldThread>(
  fold: Pick<LaunchFold<T>, "childrenByParentKey" | "parentKeyByKey">,
  routeThreadKey: string | null,
  summaries: ReadonlyMap<string, GroupSummary>,
  /** Asks the host for more of a group's launched threads (launch_pages/1) when the loaded ones run short. */
  loadMore?: (parentKey: string) => void,
): LaunchGroupsWithShowMore<T> {
  const groups = useLaunchGroups(fold, routeThreadKey);
  const pages = useSyncExternalStore(subscribe, read, read);
  const shownChildren = launchPages(fold, groups, pages, summaries, routeThreadKey);
  return {
    isExpanded: groups.isExpanded,
    toggle: (parentKey) => {
      if (groups.isExpanded(parentKey) && pagesShown.has(parentKey)) {
        const next = new Map(pagesShown);
        next.delete(parentKey);
        setPagesShown(next);
      }
      // A group whose launched threads are all held back has none to list until the host sends the first page.
      if (!groups.isExpanded(parentKey) && !fold.childrenByParentKey.get(parentKey)?.length) loadMore?.(parentKey);
      groups.toggle(parentKey);
    },
    showAll: (parentKey) => {
      const children = fold.childrenByParentKey.get(parentKey) ?? [];
      if (children.length - shownChildren(parentKey).length < (summaries.get(parentKey)?.page ?? LAUNCH_GROUP_PAGE_COUNT)) loadMore?.(parentKey);
      const next = new Map(pagesShown);
      const count = (next.get(parentKey) ?? 0) + 1;
      next.delete(parentKey);
      next.set(parentKey, count);
      // Oldest first: drop groups left open longest ago and families that are gone.
      for (const key of next.keys()) {
        if (next.size <= MAX_PAGED_GROUPS) break;
        if (key !== parentKey) next.delete(key);
      }
      for (const key of next.keys()) if (key !== parentKey && !fold.childrenByParentKey.has(key)) next.delete(key);
      setPagesShown(next);
    },
    shownChildren,
  };
}

/** How many launched threads an open group lists: its short list (the open thread's child kept) plus the pages added. */
export function launchGroupPageLimit(shortListLength: number, extraPages: number, page?: number): number {
  return Math.max(shortListLength, page ?? LAUNCH_GROUP_CHILD_LIMIT) + extraPages * (page ?? LAUNCH_GROUP_PAGE_COUNT);
}
