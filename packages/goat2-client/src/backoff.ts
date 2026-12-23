// Parity-Pair: crates/goat2-client-core/src/supervisor/backoff.rs
// Exponential retry ladders shared by the Web host transport (apps/web/src/host/transport.ts reconnect, client.ts inbox
// resync) and the phone runtime (packages/client-runtime connection/reconnectBackoff.ts, loopbackHost.ts and the
// goat2 thread subscription resync in rpc/client.ts). Each caller keeps its own policy; only the ladder is shared.

/** One ladder: attempt n waits up to min(maxMs, baseMs * 2^n). */
export interface BackoffPolicy {
  readonly baseMs: number;
  readonly maxMs: number;
}

/** "full": random(0, ceiling) (AWS Full Jitter); "none": the ceiling itself. */
export type BackoffJitter = "full" | "none";

// The phone's Pen 2 reconnect policy (mobile-socket-governor, connection supervisor).
export const RECONNECT_BASE_DELAY_MS = 300;
export const RECONNECT_MAX_DELAY_MS = 30_000;
export const RECONNECT_HEALTHY_RESET_MS = 30_000;
export const PHONE_RECONNECT_POLICY: BackoffPolicy = {
  baseMs: RECONNECT_BASE_DELAY_MS,
  maxMs: RECONNECT_MAX_DELAY_MS,
};

// 2^30 already passes any cap in use; clamping keeps base * 2^n finite (and never 0 * Infinity).
const MAX_EXPONENT = 30;

/** min(maxMs, baseMs * 2^attempt); a negative, fractional or non-finite attempt counts as its floor or 0. */
export function backoffCeilingMs(attempt: number, policy: BackoffPolicy): number {
  const n = Number.isFinite(attempt) ? Math.max(0, Math.floor(attempt)) : 0;
  return Math.min(policy.maxMs, policy.baseMs * 2 ** Math.min(n, MAX_EXPONENT));
}

/** Full Jitter: floor(random() * ceiling), with random() clamped to [0, 1]. */
export function fullJitterBackoffMs(
  attempt: number,
  random: () => number = Math.random,
  policy: BackoffPolicy = PHONE_RECONNECT_POLICY,
): number {
  const sample = Math.min(1, Math.max(0, random()));
  return Math.floor(sample * backoffCeilingMs(attempt, policy));
}

export interface ReconnectBackoffController {
  /** The socket is up; with healthyResetMs set, a later onDisconnected resets once it stayed up that long. */
  readonly onConnected: (atMs?: number) => void;
  readonly onDisconnected: (atMs?: number) => void;
  /** The wait before the next dial; each call moves one step up the ladder. */
  readonly nextDelayMs: () => number;
  /** Back to the first step at once (a healthy open on the Web, an OS network path change on the phone). */
  readonly reset: () => void;
  /** The phone's name for reset(). */
  readonly resetOnNetworkChange: () => void;
  readonly getAttempt: () => number;
}

export interface ReconnectBackoffOptions {
  readonly policy?: BackoffPolicy;
  readonly jitter?: BackoffJitter;
  /** Uptime that proves a connection healthy, so its drop starts the ladder over; null: only reset() does. */
  readonly healthyResetMs?: number | null;
  readonly random?: () => number;
  readonly now?: () => number;
}

/**
 * Stateful reconnect ladder. The defaults are the phone's: Full Jitter on 300 ms .. 30 s whose attempt counter resets
 * only after >= 30 s of healthy uptime (or reset()). The Web transport uses 500 ms .. 8 s, no jitter, and reset() on
 * every open.
 */
export function createReconnectBackoff(options?: ReconnectBackoffOptions): ReconnectBackoffController {
  const policy = options?.policy ?? PHONE_RECONNECT_POLICY;
  const jitter = options?.jitter ?? "full";
  const healthyResetMs =
    options?.healthyResetMs === undefined ? RECONNECT_HEALTHY_RESET_MS : options.healthyResetMs;
  const random = options?.random ?? Math.random;
  const now = options?.now ?? Date.now;
  let attempt = 0;
  let connectedAtMs: number | null = null;
  const reset = () => {
    attempt = 0;
  };
  return {
    onConnected: (atMs = now()) => {
      connectedAtMs = atMs;
    },
    onDisconnected: (atMs = now()) => {
      if (healthyResetMs !== null && connectedAtMs !== null && atMs - connectedAtMs >= healthyResetMs) {
        attempt = 0;
      }
      connectedAtMs = null;
    },
    nextDelayMs: () => {
      const delay =
        jitter === "full" ? fullJitterBackoffMs(attempt, random, policy) : backoffCeilingMs(attempt, policy);
      attempt += 1;
      return delay;
    },
    reset,
    resetOnNetworkChange: reset,
    getAttempt: () => attempt,
  };
}
