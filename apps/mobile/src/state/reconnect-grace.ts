import { useEffect, useState } from "react";

import { QUIET_RESUME_MS } from "../connection/app-state-wakeups";
import { useDeadlinePassed } from "../lib/clock";

/**
 * True for the quiet window after a computer stops connecting. A network handover or a foreground
 * resume reconnects within it, so screens keep a subtle reconnecting state instead of an offline one.
 */
export function useReconnectGrace(down: boolean, quietMs = QUIET_RESUME_MS): boolean {
  const [since, setSince] = useState<number | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Stamp when the computer went quiet; cleared when it connects or retries.
  useEffect(() => {
    setSince(down ? Date.now() : null);
  }, [down]);
  const passed = useDeadlinePassed(since === null ? null : since + quietMs);
  return down && !passed;
}

