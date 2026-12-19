import * as LegendListRN from "@legendapp/list/react-native";
import { createContext, use, useCallback, useState, useSyncExternalStore, type ReactNode } from "react";

/**
 * Whether the list pane is shown, for the iPad sidebar: it stays on screen while its route loses
 * focus to an open thread, and stays mounted when hidden. Undefined elsewhere, where focus decides.
 */
export const ThreadListPaneVisibleContext = createContext<boolean | undefined>(undefined);

/**
 * LegendList 3.3.5 publishes viewability tokens to `containerId + viewabilityConfig.id` and
 * subscribes via `useViewability(cb, configId)` using `containerId + (configId ?? "")`.
 * Passing the exact same non-empty id to both ensures events match (`NaN` vs `""` mismatch avoided),
 * and `itemVisiblePercentThreshold: 1` ensures only rows with positive viewport overlap tick.
 */
export const THREAD_LIST_ROW_VIEWABILITY_ID = "thread-list-row-visibility" as const;

export const THREAD_LIST_ROW_VIEWABILITY_CONFIG = {
  id: THREAD_LIST_ROW_VIEWABILITY_ID,
  itemVisiblePercentThreshold: 1,
} as const;

/**
 * Viewport visibility of a single virtualized thread-list row. Undefined outside a visibility
 * wrapper, where callers fall back to `ThreadListPaneVisibleContext` (or `true`).
 */
export const ThreadListRowVisibleContext = createContext<boolean | undefined>(undefined);

/** Effective visibility for row-level timers and running spinners (pane visible AND row in viewport). */
export function useThreadListRowVisible(): boolean {
  const rowVisible = use(ThreadListRowVisibleContext);
  const paneVisible = use(ThreadListPaneVisibleContext);
  return rowVisible ?? paneVisible ?? true;
}

interface RowViewabilityToken {
  readonly key?: string;
  readonly isViewable: boolean;
}

function createRowViewabilityStore(initialRowKey: string | undefined) {
  let currentRowKey = initialRowKey;
  let lastToken: RowViewabilityToken | null = null;
  let viewable = false;
  const listeners = new Set<() => void>();

  const recompute = () => {
    const next =
      lastToken !== null &&
      (currentRowKey === undefined ||
        lastToken.key === undefined ||
        lastToken.key === currentRowKey)
        ? lastToken.isViewable
        : false;
    if (viewable === next) return;
    viewable = next;
    for (const listener of listeners) listener();
  };

  return {
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot() {
      return viewable;
    },
    syncRowKey(nextRowKey: string | undefined) {
      if (currentRowKey === nextRowKey) return;
      currentRowKey = nextRowKey;
      // Avoid notifying synchronously during render; `getSnapshot()` reads `viewable` directly.
      viewable =
        lastToken !== null &&
        (currentRowKey === undefined ||
          lastToken.key === undefined ||
          lastToken.key === currentRowKey)
          ? lastToken.isViewable
          : false;
    },
    onViewability(token: RowViewabilityToken) {
      // Ignore an out-of-order false token from a previously recycled key after the current key is active.
      if (
        !token.isViewable &&
        currentRowKey !== undefined &&
        token.key !== undefined &&
        token.key !== currentRowKey &&
        lastToken !== null &&
        lastToken.key === currentRowKey
      ) {
        return;
      }
      lastToken = { key: token.key, isViewable: token.isViewable };
      recompute();
    },
  };
}

function readUseViewability(): typeof LegendListRN.useViewability | null {
  try {
    return typeof LegendListRN.useViewability === "function" ? LegendListRN.useViewability : null;
  } catch {
    return null;
  }
}

const LEGEND_USE_VIEWABILITY = readUseViewability();

function makeLegendRowViewableHook(useViewabilityFn: typeof LegendListRN.useViewability) {
  return function useLegendRowViewable(rowKey: string | undefined): boolean {
    const [store] = useState(() => createRowViewabilityStore(rowKey));
    store.syncRowKey(rowKey);
    useViewabilityFn(
      useCallback(
        (token: RowViewabilityToken) => {
          store.onViewability(token);
        },
        [store],
      ),
      THREAD_LIST_ROW_VIEWABILITY_ID,
    );
    return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  };
}

function useAlwaysViewable(_rowKey: string | undefined): boolean {
  return true;
}

// Tests that mock `@legendapp/list/react-native` without `useViewability` fall back to visible.
const useRowViewable =
  LEGEND_USE_VIEWABILITY !== null
    ? makeLegendRowViewableHook(LEGEND_USE_VIEWABILITY)
    : useAlwaysViewable;

/**
 * Gates relative-time clocks, 1 Hz duration timers, and native running spinners on expanded launch
 * child rows so rows mounted offscreen inside LegendList's drawDistance perform zero JS ticks.
 */
export function ThreadListRowVisibility(props: {
  readonly rowKey?: string;
  readonly children: ReactNode;
}) {
  const paneVisible = use(ThreadListPaneVisibleContext);
  const viewable = useRowViewable(props.rowKey);
  const rowVisible = (paneVisible ?? true) && viewable;
  return (
    <ThreadListRowVisibleContext value={rowVisible}>
      <ThreadListPaneVisibleContext value={rowVisible}>
        {props.children}
      </ThreadListPaneVisibleContext>
    </ThreadListRowVisibleContext>
  );
}
