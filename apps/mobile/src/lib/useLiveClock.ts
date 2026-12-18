import { useCallback, useEffect, useState } from "react";

import { useAppActive } from "./appState";
import { usePaneVisible } from "./paneVisibility";

/** The current time as an ISO string, for clocks that compare with server timestamps. */
export function isoNow(): string {
  return new Date().toISOString();
}

/**
 * A clock kept in state (the compiler would cache a render-time read) that ticks only while live:
 * a hidden list, a hidden pane or an inactive app keeps no repeating timer. It reads once when it
 * goes live again, so a returning screen shows the current time at once; refresh reads it on demand.
 */
export function useLiveClock<T extends string | number>(
  live: boolean,
  read: () => T,
  intervalMs = 60_000,
): readonly [T, () => void] {
  const [now, setNow] = useState(read);
  const refresh = useCallback(() => setNow(read()), [read]);
  const appActive = useAppActive();
  const paneVisible = usePaneVisible();
  const ticking = live && appActive && paneVisible;
  // oxlint-disable-next-line goat/react-effect-budget -- repeating clock that runs only while the caller is on screen and the app is active
  useEffect(() => {
    if (!ticking) return;
    refresh();
    const id = setInterval(refresh, intervalMs);
    return () => clearInterval(id);
  }, [ticking, refresh, intervalMs]);
  return [now, refresh];
}
