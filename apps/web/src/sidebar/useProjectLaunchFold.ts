import { useSyncExternalStore } from "react";
import { summarizeLaunchGroup } from "@goat2/client/runtime/state/launchFold";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { SidebarLaunchSummary, SidebarPartitionResult } from "./sidebarPartitionCache.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import type { ProjectCardPager, ProjectPageState } from "@goat2/client";
import { heldRowKey, useFillHiddenLaunches } from "./heldLaunches.ts";
import { readTopSections, subscribeTopSections } from "./topSections.ts";

const NO_PAGES: readonly ProjectPageState[] = [];
const NO_CHILDREN: readonly EnvironmentThreadShell[] = [];
const NO_SUMMARY: SidebarLaunchSummary = { count: 0, running: 0, attention: 0, states: [], dotStates: [] };
const inactive = () => null;
const NONE: ReadonlyMap<string, ProjectPageState> = new Map();
const noSubscription = () => () => {};

type LaunchRows = Pick<SidebarPartitionResult, "fold" | "launchSummaryByParentKey">;

/** The launch groups the list draws: the partition's, the groups whose threads the host holds back entirely, and the
 * splits of the Projects view. `remaining` counts what the host holds back under a row and `loadMore` reads it. */
export function useLaunchRows(
  partition: SidebarPartitionResult,
  projects: boolean,
  cards: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: EnvironmentThreadShell) => string,
  pager: ProjectCardPager | undefined,
  launchPages: readonly ProjectPageState[],
) {
  const pages = new Map(launchPages.flatMap((page) => (page.remaining > 0 ? [[heldRowKey(page), page] as const] : [])));
  const { hiddenPages, ...split } = useProjectLaunchFold(partition, projects, cards, keyOf, pages);
  useFillHiddenLaunches(pager, hiddenPages);
  const remaining = (key: string) => pages.get(key)?.remaining ?? 0;
  const loadMore = (key: string) => {
    const page = pages.get(key);
    if (page?.parentThreadId !== undefined) void pager?.nextChildren(page.parentThreadId, page.nodeId);
  };
  return { ...withHeldGroups(split, pages, cards), remaining, loadMore };
}

function withHeldGroups(rows: LaunchRows, pages: ReadonlyMap<string, ProjectPageState>, cards: ReadonlyMap<string, Goat2SidebarCard>): LaunchRows {
  const empty = [...pages.keys()].filter((key) => cards.has(key) && !rows.fold.childrenByParentKey.has(key));
  if (empty.length === 0) return rows;
  return {
    fold: { ...rows.fold, childrenByParentKey: new Map([...rows.fold.childrenByParentKey, ...empty.map((key) => [key, NO_CHILDREN] as const)]) },
    launchSummaryByParentKey: new Map([...rows.launchSummaryByParentKey, ...empty.map((key) => [key, NO_SUMMARY] as const)]),
  };
}

/** A hidden launcher must not take unassigned children out of Projects with it. Split just
 * the affected edges, keeping hidden rows as roots for the project pager's excluded counts. */
export function useProjectLaunchFold(
  partition: SidebarPartitionResult,
  projects: boolean,
  cards: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: EnvironmentThreadShell) => string,
  pages: ReadonlyMap<string, ProjectPageState> = NONE,
): LaunchRows & { readonly hiddenPages: readonly ProjectPageState[] } {
  const { fold, dotStateByKey } = partition;
  const enabled = projects && (fold.folded.length > 0 || pages.size > 0);
  const top = useSyncExternalStore(enabled ? subscribeTopSections : noSubscription, enabled ? readTopSections : inactive, inactive);
  if (!top?.hideInProjects || !top.sections.length) return { fold, launchSummaryByParentKey: partition.launchSummaryByParentKey, hiddenPages: NO_PAGES };
  const members = new Set(top.sections.flatMap(s => s.members));
  const hidden = (key: string) => {
    const card = cards.get(key);
    return card && members.has(threadKey(card.id, card.machine));
  };
  const childrenByParentKey = new Map(fold.childrenByParentKey);
  const parentKeyByKey = new Map(fold.parentKeyByKey);
  const launchSummaryByParentKey = new Map(partition.launchSummaryByParentKey);
  const roots = [...fold.roots];
  for (const [parent, children] of fold.childrenByParentKey) {
    const split = hidden(parent);
    const remaining = children.filter(child => {
      const key = keyOf(child);
      if (!split && !hidden(key)) return true;
      parentKeyByKey.delete(key);
      roots.push(child);
      return false;
    });
    if (remaining.length === children.length) continue;
    if (!remaining.length) {
      childrenByParentKey.delete(parent);
      launchSummaryByParentKey.delete(parent);
      continue;
    }
    childrenByParentKey.set(parent, remaining);
    launchSummaryByParentKey.set(parent, {
      ...summarizeLaunchGroup(remaining.map(child => fold.stateByKey.get(keyOf(child)) ?? "finished")),
      dotStates: remaining.map(child => dotStateByKey.get(keyOf(child)) ?? "finished"),
    });
  }
  return {
    fold: { ...fold, roots, childrenByParentKey, parentKeyByKey, folded: fold.folded.filter(child => parentKeyByKey.has(keyOf(child))) },
    launchSummaryByParentKey,
    hiddenPages: [...pages].flatMap(([key, page]) => (hidden(key) ? [page] : [])),
  };
}
