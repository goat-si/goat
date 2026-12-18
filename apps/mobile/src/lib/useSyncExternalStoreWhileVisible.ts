import { useSyncExternalStore } from "react";

import { usePaneGate, type PaneGateMode } from "./paneVisibility";

/**
 * useSyncExternalStore that follows its pane: while the pane is hidden the store's changes render
 * nothing there, and when it shows again the component renders once if the store changed. Hiding
 * and showing re-render nothing by themselves. Outside a pane it is plain useSyncExternalStore.
 *
 * Pass `subscribe` as a stable function, as useSyncExternalStore expects. `mode` is "drop" (stop
 * listening while hidden, the default) or "hold" (keep listening, report once on show).
 */
export function useSyncExternalStoreWhileVisible<T>(
  subscribe: (onChange: () => void) => () => void,
  getSnapshot: () => T,
  getServerSnapshot: () => T = getSnapshot,
  mode: PaneGateMode = "drop",
): T {
  const pane = usePaneGate();
  return useSyncExternalStore(pane.gate(subscribe, mode), getSnapshot, getServerSnapshot);
}
