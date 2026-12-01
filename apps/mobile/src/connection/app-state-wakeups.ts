import { QUIET_RESUME_MS, type Wakeups } from "@goat/client-runtime/connection";
import { MAX_ACTIVE_MOBILE_SOCKETS } from "./mobile-socket-governor";

export { QUIET_RESUME_MS };
export const MOBILE_LONG_BACKGROUND_AFTER_MS = 10_000;

export type MobileApplicationActiveWakeup = Extract<
  Wakeups.ConnectionWakeup,
  "application-active-probe" | "application-active-long"
>;

/**
 * Foreground resume wakeup for mobile.
 *
 * Resumes after `>= 10s` (outside a foreground handoff) emit `"application-active-long"`
 * so active sockets (<= 2: Socket #1 Home/Hub + focused Direct) use fast 3s dead-socket
 * detection, while short resumes emit `"application-active-probe"`. Inactive/undesired
 * environments (3..30) never probe or dial on either wakeup.
 */
export function mobileApplicationActiveWakeup(
  backgroundedAtMs: number | null,
  activeAtMs: number,
  foregroundHandoffActive = false,
): MobileApplicationActiveWakeup | null {
  // iOS goes inactive without suspending for Control Center, alerts, and the app switcher.
  if (backgroundedAtMs === null) return null;
  return !foregroundHandoffActive &&
    activeAtMs - backgroundedAtMs >= MOBILE_LONG_BACKGROUND_AFTER_MS
    ? "application-active-long"
    : "application-active-probe";
}

/**
 * Caps foreground-resume probes strictly to currently active sockets (<= 2: Home/Hub + focused Direct).
 */
export function selectActiveSocketsToProbe(
  activeSocketIds: ReadonlyArray<string>,
  maxActiveSockets: number = MAX_ACTIVE_MOBILE_SOCKETS,
): ReadonlyArray<string> {
  const cap = Math.max(0, Math.min(MAX_ACTIVE_MOBILE_SOCKETS, Math.floor(maxActiveSockets)));
  const unique: Array<string> = [];
  const seen = new Set<string>();
  for (const id of activeSocketIds) {
    if (seen.has(id)) continue;
    seen.add(id);
    unique.push(id);
    if (unique.length >= cap) break;
  }
  return unique;
}
