import * as LegendListRN from "@legendapp/list/react-native";
import { createContext, use, useCallback, useState, useSyncExternalStore, type ReactNode } from "react";

import { ThreadListPaneVisibleContext } from "./thread-list-pane-clock";

/** LegendList computes `useViewability` only when the list receives a viewability config. */
export const THREAD_LIST_ROW_VIEWABILITY_CONFIG = { itemVisiblePercentThreshold: 0 } as const;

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

function createRowViewabilityStore() {
  let viewable = false;
  const listeners = new Set<() => void>();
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
    setViewable(next: boolean) {
      if (viewable === next) return;
      viewable = next;
      for (const listener of listeners) listener();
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

function useLegendRowViewable(): boolean {
  const [store] = useState(createRowViewabilityStore);
  LEGEND_USE_VIEWABILITY!(
    useCallback(
      (token: { readonly isViewable: boolean }) => {
        store.setViewable(token.isViewable);
      },
      [store],
    ),
  );
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}

function useAlwaysViewable(): boolean {
  return true;
}

// Tests that mock `@legendapp/list/react-native` without `useViewability` fall back to visible.
const useRowViewable =
  LEGEND_USE_VIEWABILITY !== null ? useLegendRowViewable : useAlwaysViewable;

/**
 * Gates relative-time clocks, 1 Hz duration timers, and native running spinners on expanded launch
 * child rows so rows mounted offscreen inside LegendList's drawDistance perform zero JS ticks.
 */
export function ThreadListRowVisibility(props: { readonly children: ReactNode }) {
  const paneVisible = use(ThreadListPaneVisibleContext);
  const viewable = useRowViewable();
  const rowVisible = (paneVisible ?? true) && viewable;
  return (
    <ThreadListRowVisibleContext value={rowVisible}>
      <ThreadListPaneVisibleContext value={rowVisible}>
        {props.children}
      </ThreadListPaneVisibleContext>
    </ThreadListRowVisibleContext>
  );
}
