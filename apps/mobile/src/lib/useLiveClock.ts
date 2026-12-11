import { useCallback, useEffect, useState } from "react";

/** The current time as an ISO string, for clocks that compare with server timestamps. */
export function isoNow(): string {
  return new Date().toISOString();
}

/**
 * A clock kept in state (the compiler would cache a render-time read) that ticks only while live:
 * a hidden list or a backgrounded app keeps no repeating timer. It reads once when it goes live, so
 * a returning screen shows the current time at once; refresh reads it on demand.
 */
export function useLiveClock<T extends string | number>(
  live: boolean,
  read: () => T,
  intervalMs = 60_000,
): readonly [T, () => void] {
  const [now, setNow] = useState(read);
  const refresh = useCallback(() => setNow(read()), [read]);
  // oxlint-disable-next-line goat/react-effect-budget -- repeating clock that runs only while the caller is on screen and the app is active
  useEffect(() => {
    if (!live) return;
    refresh();
    const id = setInterval(refresh, intervalMs);
    return () => clearInterval(id);
  }, [live, refresh, intervalMs]);
  return [now, refresh];
}
