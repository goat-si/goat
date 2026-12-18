import { useIsFocused } from "@react-navigation/native";
import { secondTick } from "@goat2/client/clock";
import { useSyncExternalStore } from "react";

import { useAppActive } from "../../lib/appState";
import { usePaneGate } from "../../lib/paneVisibility";

const subscribeNever = () => () => undefined;

/**
 * Retained routes stay mounted when hidden, so an ungated tick would keep
 * re-rendering them. Every visible label shares one module-level tick, and a label in a hidden
 * workspace pane stops listening until the pane shows again.
 */
export function useVisibleSecondClock(
  enabled: boolean,
  /**
   * A pane whose layout knows whether it is shown, such as the iPad sidebar, which stays mounted
   * when hidden and keeps or loses navigation focus independently of being on screen.
   */
  options?: { readonly paneVisible?: boolean | undefined },
): number {
  const focused = useIsFocused();
  const appActive = useAppActive();
  const pane = usePaneGate();
  const ticking = enabled && (options?.paneVisible ?? focused) && appActive;
  // While paused the snapshot still reads the shared tick, so resuming shows
  // the current second rather than the one the clock stopped on.
  return useSyncExternalStore(
    ticking ? pane.gate(secondTick.subscribe) : subscribeNever,
    secondTick.getSnapshot,
    secondTick.getSnapshot,
  );
}
