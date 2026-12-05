// GOAT 2 seam: a launch group's "+N more" over v1 useLaunchGroups (lifted byte for byte, so it cannot change).
// Owner rule 2026-12-05: "+N more" lasts for the session while the group stays open, also as launched threads arrive,
// and collapsing the group resets it, so opening it again lists the short list. GOAT 1 keeps it across a collapse:
// useLaunchGroups.ts:116-125 (toggle) never touches the session showAll set that 118-119 fills (916b5ccc1b2).
// This module owns that set instead, and v1's own showAll is never called, so v1's capped list (with the open thread's
// child kept) is what a group without "+N more" lists.
import { useSyncExternalStore } from "react";
import type { LaunchFold, LaunchFoldThread } from "@goat/client-runtime/state/launch-fold";
import { useLaunchGroups, type LaunchGroups } from "../../../components/sidebar/useLaunchGroups.ts";

let shownInFull: ReadonlySet<string> = new Set();
const listeners = new Set<() => void>();

function setShownInFull(next: ReadonlySet<string>) {
  shownInFull = next;
  for (const listener of listeners) listener();
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const read = () => shownInFull;

/** Tests start each case with every group back on its short list. */
export function resetLaunchGroupShowMore() {
  setShownInFull(new Set());
}

export type LaunchGroupsWithShowMore<T> = Pick<LaunchGroups<T>, "isExpanded" | "toggle" | "showAll" | "shownChildren">;

/**
 * v1 useLaunchGroups with "+N more" held here: a group shown in full lists every launched thread while it stays open
 * (threads that arrive meanwhile included), and the collapse that closes it puts it back on the short list.
 */
export function useLaunchGroupShowMore<T extends LaunchFoldThread>(
  fold: Pick<LaunchFold<T>, "childrenByParentKey" | "parentKeyByKey">,
  routeThreadKey: string | null,
): LaunchGroupsWithShowMore<T> {
  const groups = useLaunchGroups(fold, routeThreadKey);
  const full = useSyncExternalStore(subscribe, read, read);
  return {
    isExpanded: groups.isExpanded,
    toggle: (parentKey) => {
      if (groups.isExpanded(parentKey) && shownInFull.has(parentKey)) {
        const next = new Set(shownInFull);
        next.delete(parentKey);
        setShownInFull(next);
      }
      groups.toggle(parentKey);
    },
    showAll: (parentKey) => {
      if (!shownInFull.has(parentKey)) setShownInFull(new Set([...shownInFull, parentKey]));
    },
    shownChildren: (parentKey) =>
      groups.isExpanded(parentKey) && full.has(parentKey)
        ? (fold.childrenByParentKey.get(parentKey) ?? [])
        : groups.shownChildren(parentKey),
  };
}
