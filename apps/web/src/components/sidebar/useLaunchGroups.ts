import { subscribeToSet } from "../../lib/subscribeToSet.ts";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import * as Schema from "effect/Schema";
import { useEffect, useSyncExternalStore } from "react";

import { getLocalStorageItem, useLocalStorage } from "../../hooks/useLocalStorage";
import {
  launchAncestorKeys,
  shownLaunchChildren,
  type LaunchFold,
  type LaunchFoldThread,
} from "@goat2/client/runtime/state/launchFold";

const EXPANDED_KEY = "goat:sidebar:launch-groups-expanded";
const ExpandedRecord = Schema.Record(Schema.String, Schema.Boolean);
const NO_EXPANDED: Readonly<Record<string, boolean>> = {};
const NO_KEYS: ReadonlySet<string> = new Set();

// Every list that draws or orders launch groups reads one session state, so "+N more" and a
// collapse made while a folded thread is open agree between the rows and keyboard order.
interface LaunchGroupSession {
  readonly showAll: ReadonlySet<string>;
  readonly route: string | null;
  readonly routeCollapsed: ReadonlySet<string>;
}
let session: LaunchGroupSession = { showAll: new Set(), route: null, routeCollapsed: new Set() };
const sessionListeners = new Set<() => void>();
function setSession(next: LaunchGroupSession) {
  session = next;
  for (const listener of sessionListeners) listener();
}
const subscribeSession = subscribeToSet(sessionListeners);
const readSession = () => session;

function groupExpansion(stored: Readonly<Record<string, boolean>>, ancestors: readonly string[], collapsed: ReadonlySet<string>) {
  return (key: string) => ancestors.includes(key) ? !collapsed.has(key) : stored[key] === true;
}

export function readLaunchGroupExpansion(route: string | null, ancestors: readonly string[]) {
  let stored = NO_EXPANDED;
  try {
    stored = getLocalStorageItem(EXPANDED_KEY, ExpandedRecord) ?? NO_EXPANDED;
  } catch {
    // Match useLocalStorage's initial value when the stored preference is unreadable.
  }
  return groupExpansion(stored, ancestors, session.route === route ? session.routeCollapsed : NO_KEYS);
}

/** Tests start each case from a fresh session. */
export function resetLaunchGroupSession() {
  setSession({ showAll: new Set(), route: null, routeCollapsed: new Set() });
}

const keyOf = (thread: Pick<LaunchFoldThread, "environmentId" | "id">) =>
  scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));

export interface LaunchGroups<T> {
  /** Launcher keys above a folded thread, nearest first. */
  readonly ancestorKeys: (key: string) => readonly string[];
  readonly isExpanded: (parentKey: string) => boolean;
  readonly toggle: (parentKey: string) => void;
  readonly showAll: (parentKey: string) => void;
  /** The children a group renders now: none when collapsed, else up to the limit. */
  readonly shownChildren: (parentKey: string) => readonly T[];
  /** Top-level keys followed by each shown child, depth first: the order rows appear in. */
  readonly renderedOrder: (rootKeys: readonly string[]) => readonly string[];
}

/** Opening a thread expands its path, but a manual collapse holds until the route changes. */
export function useLaunchGroups<T extends LaunchFoldThread>(
  fold: Pick<LaunchFold<T>, "childrenByParentKey" | "parentKeyByKey">,
  routeThreadKey: string | null,
): LaunchGroups<T> {
  const [stored, setStored] = useLocalStorage(EXPANDED_KEY, NO_EXPANDED, ExpandedRecord);
  const current = useSyncExternalStore(subscribeSession, readSession, readSession);
  const showAllKeys = current.showAll;
  // A collapse made while a folded thread is open lasts until the route changes.
  const routeCollapsed = current.route === routeThreadKey ? current.routeCollapsed : NO_KEYS;
  // oxlint-disable-next-line goat/react-effect-budget -- The shared session forgets a collapse made for the previous route once the route changes.
  useEffect(() => {
    if (session.route !== routeThreadKey)
      setSession({ ...session, route: routeThreadKey, routeCollapsed: NO_KEYS });
  }, [routeThreadKey]);
  const routeAncestors = routeThreadKey === null ? [] : launchAncestorKeys(fold, routeThreadKey);
  const routePath = new Set(routeThreadKey === null ? [] : [routeThreadKey, ...routeAncestors]);
  const pendingReveal = routeAncestors.filter(
    (key) => stored[key] !== true && !routeCollapsed.has(key),
  );
  // oxlint-disable-next-line goat/react-effect-budget -- Opening a folded thread writes its groups' expansion to storage, so they stay open after navigating away.
  useEffect(() => {
    if (pendingReveal.length === 0) return;
    setStored((current) => ({
      ...current,
      ...Object.fromEntries(pendingReveal.map((key) => [key, true])),
    }));
  }, [pendingReveal, setStored]);
  const isExpanded = groupExpansion(stored, routeAncestors, routeCollapsed);
  const shownChildren = (parentKey: string): readonly T[] =>
    shownLaunchChildren(fold.childrenByParentKey.get(parentKey) ?? [], {
      expanded: isExpanded(parentKey),
      showAll: showAllKeys.has(parentKey),
      routeKeys: routePath,
    });
  return {
    ancestorKeys: (key) => launchAncestorKeys(fold, key),
    isExpanded,
    toggle: (parentKey) => {
      const next = !isExpanded(parentKey);
      if (routeAncestors.includes(parentKey)) {
        const keys = new Set(routeCollapsed);
        if (next) keys.delete(parentKey);
        else keys.add(parentKey);
        setSession({ ...session, route: routeThreadKey, routeCollapsed: keys });
      }
      setStored((current) =>
        Object.fromEntries([
          ...Object.entries(current).filter(([key]) => key !== parentKey),
          ...(next ? [[parentKey, true] as const] : []),
        ]),
      );
    },
    showAll: (parentKey) =>
      setSession({ ...session, showAll: new Set([...session.showAll, parentKey]) }),
    shownChildren,
    renderedOrder: (rootKeys) => {
      const order: string[] = [];
      const visit = (key: string) => {
        order.push(key);
        for (const child of shownChildren(key)) visit(keyOf(child));
      };
      for (const key of rootKeys) visit(key);
      return order;
    },
  };
}
