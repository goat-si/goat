import type { NavigationContainerRefWithCurrent } from "@react-navigation/native";

import { rootNavigationRef } from "../lib/rootNavigation";
import { afterNextPaint, perfNow } from "./perfClock";
import { beginNavMark, isPerfTracingEnabled, markNavPainted, recordPerfLatency } from "./perfTrace";
import { navMarkForTransition, routeGroupOf } from "./routeInventory";

type RootNavigation = Pick<
  NavigationContainerRefWithCurrent<ReactNavigation.RootParamList>,
  "addListener" | "getRootState" | "isReady"
>;

export type NextFrame = (callback: () => void) => void;

/**
 * Actions that open a screen in front of the user. Back pops, setParams and preload are left out: an iOS back swipe
 * pops natively before JS hears about it, and the others paint nothing new. SELECT_WORKSPACE_DETAIL is the workspace
 * router's own open-thread/open-bot action (features/workspace/workspace-detail-selection.ts).
 */
export const FORWARD_NAVIGATION_ACTIONS: ReadonlySet<string> = new Set([
  "NAVIGATE",
  "NAVIGATE_DEPRECATED",
  "PUSH",
  "REPLACE",
  "JUMP_TO",
  "SELECT_WORKSPACE_DETAIL",
]);

/** A dispatched action with no commit within this long painted nothing; the next action starts a fresh measurement. */
const PENDING_ACTION_TTL_MS = 1_000;

/** How the paint end point is estimated, written into every report. */
export const NAVIGATION_PAINT_METHOD =
  "tap = forward action dispatch; end = 2 animation frames after the container state event (route commit). " +
  "Estimates the first frame showing the new screen; the native transition animation is not included.";

interface RouteStateLike {
  /** Absent on a partial state, where the last route is the focused one. */
  readonly index?: number;
  readonly routes: ReadonlyArray<{ readonly name: string }>;
}

function focusedRouteName(state: RouteStateLike | undefined): string | undefined {
  return state?.routes[state.index ?? state.routes.length - 1]?.name;
}

/**
 * Root-stack tap-to-first-frame. A forward action (the tap) starts the clock; the container's state event (a passive
 * effect after React commits the new route) plus two animation frames ends it. Every route change is recorded under
 * `route:<group>`, and the Part 12 transitions also under NAV-02/03/04.
 *
 * Attach once, before the navigation container mounts: the ref proxy keeps listeners added while it has no
 * container and re-adds them to every new root (Android replaces the root). While tracing is off each listener
 * returns after one boolean check. The returned function removes both listeners.
 */
export function attachNavigationPerfTrace(
  navigation: RootNavigation = rootNavigationRef,
  nextFrame: NextFrame = afterNextPaint,
): () => void {
  let pending: { readonly from: string | undefined; readonly atMs: number } | null = null;
  let current: string | undefined;

  const readCurrent = () => {
    if (current === undefined && navigation.isReady()) current = focusedRouteName(navigation.getRootState());
    return current;
  };

  const removeAction = navigation.addListener("__unsafe_action__", (event) => {
    if (!isPerfTracingEnabled() || event.data.noop || !FORWARD_NAVIGATION_ACTIONS.has(event.data.action.type)) return;
    const atMs = perfNow();
    // Keep the earliest action of one tap (navigate, then a follow-up action before the commit) unless it is stale.
    if (pending !== null && atMs - pending.atMs <= PENDING_ACTION_TTL_MS) return;
    pending = { from: readCurrent(), atMs };
  });
  const removeState = navigation.addListener("state", (event) => {
    if (!isPerfTracingEnabled()) {
      pending = null;
      current = undefined;
      return;
    }
    const to = focusedRouteName(event.data.state);
    const started = pending;
    pending = null;
    const from = started?.from ?? current;
    current = to;
    if (started === null || to === undefined || to === from) return;
    if (perfNow() - started.atMs > PENDING_ACTION_TTL_MS) return;
    const mark = navMarkForTransition(from, to);
    nextFrame(() => {
      const paintedAtMs = perfNow();
      recordPerfLatency(`route:${routeGroupOf(to)}`, paintedAtMs - started.atMs);
      if (mark !== null) {
        beginNavMark(mark, started.atMs);
        markNavPainted(mark, paintedAtMs);
      }
    });
  });

  return () => {
    removeAction();
    removeState();
  };
}
