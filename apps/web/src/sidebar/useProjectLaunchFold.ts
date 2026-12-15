import { useSyncExternalStore } from "react";
import type { LaunchFold } from "@goat2/client-runtime/state/launch-fold";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { threadKey } from "../host/threadIdentity.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { readTopSections, subscribeTopSections } from "./topSections.ts";

const inactive = () => null;
const noSubscription = () => () => {};

/** A hidden launcher must not take unassigned children out of Projects with it. Split just
 * the affected edges, keeping hidden rows as roots for the project pager's excluded counts. */
export function useProjectLaunchFold(
  fold: LaunchFold<EnvironmentThreadShell>,
  projects: boolean,
  cards: ReadonlyMap<string, Goat2SidebarCard>,
  keyOf: (thread: EnvironmentThreadShell) => string,
): LaunchFold<EnvironmentThreadShell> {
  const enabled = projects && fold.folded.length > 0;
  const top = useSyncExternalStore(enabled ? subscribeTopSections : noSubscription, enabled ? readTopSections : inactive, inactive);
  if (!top?.hideInProjects || !top.sections.length) return fold;
  const members = new Set(top.sections.flatMap(s => s.members));
  const hidden = (key: string) => {
    const card = cards.get(key);
    return card && members.has(threadKey(card.id, card.machine));
  };
  const childrenByParentKey = new Map(fold.childrenByParentKey);
  const parentKeyByKey = new Map(fold.parentKeyByKey);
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
    if (remaining.length) childrenByParentKey.set(parent, remaining);
    else childrenByParentKey.delete(parent);
  }
  return { ...fold, roots, childrenByParentKey, parentKeyByKey, folded: fold.folded.filter(child => parentKeyByKey.has(keyOf(child))) };
}
