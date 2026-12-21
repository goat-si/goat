import { useFocusEffect } from "@react-navigation/native";
import { useCallback, useEffect } from "react";

import { useAppForeground } from "./appState";
import { usePaneVisible } from "./paneVisibility";

export interface ForegroundIntervalOptions {
  /** Also call back at once each time the interval starts: on enable, focus and return to the app. */
  readonly runOnStart?: boolean;
}

function startInterval(callback: () => void, intervalMs: number, runOnStart: boolean) {
  if (runOnStart) callback();
  const timer = setInterval(callback, intervalMs);
  return () => clearInterval(timer);
}

/**
 * Calls back every `intervalMs` while enabled and the app is in the foreground. Backgrounding
 * clears the timer and returning starts a fresh one; the transient inactive state keeps it. A new
 * callback restarts the interval, so pass a stable one.
 */
export function useForegroundInterval(
  callback: () => void,
  intervalMs: number,
  enabled: boolean,
  options?: ForegroundIntervalOptions,
) {
  const foreground = useAppForeground();
  const active = enabled && foreground;
  const runOnStart = options?.runOnStart === true;
  // oxlint-disable-next-line goat/react-effect-budget -- a timer that follows the app's foreground state
  useEffect(() => {
    if (!active) return;
    return startInterval(callback, intervalMs, runOnStart);
  }, [active, callback, intervalMs, runOnStart]);
}

/** useForegroundInterval that also stops while its navigation screen is not focused or its pane is hidden. */
export function useFocusedForegroundInterval(
  callback: () => void,
  intervalMs: number,
  enabled: boolean,
  options?: ForegroundIntervalOptions,
) {
  const foreground = useAppForeground();
  const paneVisible = usePaneVisible();
  const active = enabled && foreground && paneVisible;
  const runOnStart = options?.runOnStart === true;
  useFocusEffect(
    useCallback(() => {
      if (!active) return;
      return startInterval(callback, intervalMs, runOnStart);
    }, [active, callback, intervalMs, runOnStart]),
  );
}
