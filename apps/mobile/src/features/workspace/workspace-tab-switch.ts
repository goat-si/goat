import type { WorkspaceSelections } from "../../persistence/mobile-preferences";
import {
  dispatchRootStackReset,
  rootStackState,
  type RootStackNavigation,
} from "../../lib/root-stack-reset";
import { workspaceRoutesOf } from "../layout/workspace-overlay-routes";
import {
  workspaceTabNavigationState,
  type WorkspaceSelectionCheck,
} from "./workspace-tab-navigation";
import type { WorkspaceTab } from "./workspace-tabs-state";

type PullRequestSelection = NonNullable<WorkspaceSelections["pullRequests"]>;
type RouteLike = {
  readonly key?: string;
  readonly name: string;
  readonly params?: object | undefined;
};

let tabSelectionGeneration = 0;

/** Counts the person's tab selections; call it before opening the tab. */
export function beginWorkspaceTabSelection() {
  tabSelectionGeneration += 1;
  return tabSelectionGeneration;
}

/**
 * Wraps a page change that may be held (see `deferred-navigation`) so it is dropped when the
 * person picks a tab before it runs: the later choice wins.
 */
export function unlessTabSelectedSince(action: () => void) {
  const generation = tabSelectionGeneration;
  return () => {
    if (generation === tabSelectionGeneration) action();
  };
}

function sameFields(left: object, right: object, nested?: string): boolean {
  const leftKeys = Object.keys(left);
  if (leftKeys.length !== Object.keys(right).length) return false;
  return leftKeys.every((field): boolean => {
    if (!Object.hasOwn(right, field)) return false;
    const a = (left as Record<string, unknown>)[field];
    const b = (right as Record<string, unknown>)[field];
    if (Object.is(a, b)) return true;
    return (
      field === nested &&
      typeof a === "object" &&
      typeof b === "object" &&
      a !== null &&
      b !== null &&
      sameFields(a, b)
    );
  });
}

/**
 * Whether a reset to `next` would leave the root stack as it is: the same focused index and the
 * same routes, compared by key, name, parameters (one level deep) and nested state (by identity).
 */
export function sameRootStackRoutes(
  current: { readonly index: number; readonly routes: readonly RouteLike[] },
  next: { readonly index: number; readonly routes: readonly RouteLike[] },
) {
  return (
    current.index === next.index &&
    current.routes.length === next.routes.length &&
    current.routes.every((route, index) => {
      const other = next.routes[index]!;
      return route === other || (route.key !== undefined && sameFields(route, other, "params"));
    })
  );
}

/**
 * Opens a workspace tab on the root stack: the tab's list and, with columns, the page it last
 * showed, with open sheets kept on top. Returns the key of the page it opened under the sheets
 * and whether the stack changed. A switch between tabs that show the same routes (every phone
 * and Android tab is a pane of Home) skips the reset, which would rebuild the same stack and
 * re-render every navigator under the root.
 */
export function openWorkspaceTabOnRootStack(
  navigation: RootStackNavigation,
  tab: WorkspaceTab | "settings",
  selections: WorkspaceSelections,
  options: {
    readonly columns: boolean;
    readonly check: WorkspaceSelectionCheck;
    readonly seedPullRequest?: (identity: Omit<PullRequestSelection, "key">) => object;
  },
) {
  const state = rootStackState(navigation);
  if (!state) return null;
  const { workspace, overlays } = workspaceRoutesOf(state.routes.slice(0, state.index + 1));
  const next = workspaceTabNavigationState({ ...state, routes: workspace }, tab, selections, {
    ...options,
    overlays,
  });
  const reset = !sameRootStackRoutes(state, next);
  if (reset) dispatchRootStackReset(navigation, state, next);
  return { opened: next.routes.at(-1 - overlays.length)?.key ?? null, reset };
}
