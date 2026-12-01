export const RECONNECT_BASE_DELAY_MS = 300;
export const RECONNECT_MAX_DELAY_MS = 30_000;
export const RECONNECT_HEALTHY_RESET_MS = 30_000;

export interface ReconnectBackoffController {
  readonly onConnected: (atMs?: number) => void;
  readonly onDisconnected: (atMs?: number) => void;
  readonly nextDelayMs: () => number;
  readonly resetOnNetworkChange: () => void;
  readonly getAttempt: () => number;
}

/**
 * Full Jitter reconnect backoff: random(0, min(30_000, 300 * 2^n)).
 */
export function fullJitterBackoffMs(
  attempt: number,
  random: () => number = Math.random,
): number {
  const n = Number.isFinite(attempt) ? Math.max(0, Math.floor(attempt)) : 0;
  const ceiling = Math.min(RECONNECT_MAX_DELAY_MS, RECONNECT_BASE_DELAY_MS * 2 ** Math.min(n, 20));
  const sample = Math.min(1, Math.max(0, random()));
  return Math.floor(sample * ceiling);
}

/**
 * Stateful Full Jitter reconnect backoff whose attempt counter resets ONLY after
 * >= 30_000ms of healthy uptime (or on an explicit OS network path change).
 */
export function createReconnectBackoff(options?: {
  readonly random?: () => number;
  readonly now?: () => number;
}): ReconnectBackoffController {
  const random = options?.random ?? Math.random;
  const now = options?.now ?? Date.now;
  let attempt = 0;
  let connectedAtMs: number | null = null;
  return {
    onConnected: (atMs = now()) => {
      connectedAtMs = atMs;
    },
    onDisconnected: (atMs = now()) => {
      if (connectedAtMs !== null && atMs - connectedAtMs >= RECONNECT_HEALTHY_RESET_MS) {
        attempt = 0;
      }
      connectedAtMs = null;
    },
    nextDelayMs: () => {
      const delay = fullJitterBackoffMs(attempt, random);
      attempt += 1;
      return delay;
    },
    resetOnNetworkChange: () => {
      attempt = 0;
    },
    getAttempt: () => attempt,
  };
}
