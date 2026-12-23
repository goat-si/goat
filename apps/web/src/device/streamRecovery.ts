// Retry limits of the simulator and emulator stream client (stream.ts), and the ticket refresh limit its sessions share.

/** Live video tries again after these waits while snapshots cover for it; the last one repeats. */
export const LIVE_RETRY_DELAYS_MS = [15_000, 30_000, 60_000] as const;
/** A refused or dropped input socket; the last wait repeats, so a hub the host restarts 30 s later is still found. */
export const INPUT_RETRY_DELAYS_MS = [1_000, 2_000, 4_000, 8_000, 15_000] as const;
/** An MJPEG stream that ended or failed; once these are used up, snapshots take over. */
export const MJPEG_RETRY_DELAYS_MS = [1_000, 2_000, 4_000] as const;
/** A connection that held this long starts its retries from the beginning when it breaks. */
export const STABLE_CONNECTION_MS = 30_000;

export const retryDelay = (delays: readonly number[], attempt: number): number =>
  delays[Math.min(attempt, delays.length - 1)] ?? 0;

const TICKET_REFRESH_INTERVAL_MS = 30_000;

// Kept outside the client: a refresh ends the session that asked for it, so the next session has to know about it.
const lastTicketRefresh = new Map<string, number>();

export function mayRefreshTicket(deviceKey: string): boolean {
  const last = lastTicketRefresh.get(deviceKey);
  return last === undefined || Date.now() - last >= TICKET_REFRESH_INTERVAL_MS;
}

export function noteTicketRefresh(deviceKey: string): void {
  const now = Date.now();
  for (const [key, at] of lastTicketRefresh) {
    if (now - at >= TICKET_REFRESH_INTERVAL_MS) lastTicketRefresh.delete(key);
  }
  lastTicketRefresh.set(deviceKey, now);
}
