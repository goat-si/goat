/**
 * Pull-to-refresh state for one scroll surface: a manual "check now" that a person starts.
 * Background sync never goes through here, so it never shows the pull spinner.
 */

export type PullRefreshOutcome =
  | "synchronized"
  | "live"
  | "reconnected"
  | "unconfirmed"
  | "skipped"
  | "failed"
  | "timeout"
  | "unavailable";

export interface PullRefreshState {
  readonly refreshing: boolean;
  readonly lastOutcome: PullRefreshOutcome | null;
}

export interface PullRefreshController {
  /** Starts a check, or joins the one already showing. */
  pull(): void;
  getState(): PullRefreshState;
  subscribe(listener: () => void): () => void;
  /** Aborts a running check and hides the spinner. A later pull starts a fresh check. */
  dispose(): void;
}

type TimerId = unknown;

export interface PullRefreshControllerOptions {
  readonly run: (signal: AbortSignal) => Promise<PullRefreshOutcome>;
  /** Shortest time the spinner shows; Android needs a true-to-false cycle even for an instant result. */
  readonly minVisibleMs?: number;
  /** Longest time a check may run; past it the check is aborted and ends with "timeout". */
  readonly maxVisibleMs?: number;
  /** Called once per started check (not for joined pulls): the light start haptic. */
  readonly onStart?: () => void;
  readonly setTimeout?: (callback: () => void, ms: number) => TimerId;
  readonly clearTimeout?: (id: TimerId) => void;
  readonly now?: () => number;
}

export const PULL_REFRESH_MIN_VISIBLE_MS = 600;
export const PULL_REFRESH_MAX_VISIBLE_MS = 10_000;

const IDLE: PullRefreshState = { refreshing: false, lastOutcome: null };

interface Attempt {
  readonly abort: AbortController;
  readonly startedAt: number;
  settled: boolean;
  maxTimer: TimerId | null;
  holdTimer: TimerId | null;
}

export function createPullRefreshController(
  options: PullRefreshControllerOptions,
): PullRefreshController {
  const minVisibleMs = options.minVisibleMs ?? PULL_REFRESH_MIN_VISIBLE_MS;
  const maxVisibleMs = options.maxVisibleMs ?? PULL_REFRESH_MAX_VISIBLE_MS;
  const schedule = options.setTimeout ?? ((callback, ms) => globalThis.setTimeout(callback, ms));
  const cancel =
    options.clearTimeout ??
    ((id) => globalThis.clearTimeout(id as ReturnType<typeof globalThis.setTimeout>));
  const now = options.now ?? (() => Date.now());
  const listeners = new Set<() => void>();
  let state: PullRefreshState = IDLE;
  let attempt: Attempt | null = null;

  const publish = (next: PullRefreshState) => {
    if (next.refreshing === state.refreshing && next.lastOutcome === state.lastOutcome) return;
    state = next;
    for (const listener of [...listeners]) listener();
  };

  const clearTimers = (current: Attempt) => {
    if (current.maxTimer !== null) cancel(current.maxTimer);
    if (current.holdTimer !== null) cancel(current.holdTimer);
    current.maxTimer = null;
    current.holdTimer = null;
  };

  const end = (current: Attempt, outcome: PullRefreshOutcome) => {
    if (attempt !== current) return;
    clearTimers(current);
    attempt = null;
    publish({ refreshing: false, lastOutcome: outcome });
  };

  const settle = (current: Attempt, outcome: PullRefreshOutcome) => {
    if (attempt !== current || current.settled) return;
    current.settled = true;
    if (current.maxTimer !== null) cancel(current.maxTimer);
    current.maxTimer = null;
    const remaining = minVisibleMs - (now() - current.startedAt);
    if (remaining > 0) {
      current.holdTimer = schedule(() => end(current, outcome), remaining);
    } else {
      end(current, outcome);
    }
  };

  return {
    pull() {
      if (attempt !== null) return;
      const current: Attempt = {
        abort: new AbortController(),
        startedAt: now(),
        settled: false,
        maxTimer: null,
        holdTimer: null,
      };
      attempt = current;
      publish({ refreshing: true, lastOutcome: state.lastOutcome });
      options.onStart?.();
      current.maxTimer = schedule(() => {
        current.abort.abort();
        settle(current, "timeout");
      }, maxVisibleMs);
      let running: Promise<PullRefreshOutcome>;
      try {
        running = options.run(current.abort.signal);
      } catch {
        running = Promise.resolve("failed");
      }
      running.then(
        (outcome) => settle(current, outcome),
        () => settle(current, current.abort.signal.aborted ? "timeout" : "failed"),
      );
    },
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    dispose() {
      const current = attempt;
      if (current === null) return;
      attempt = null;
      clearTimers(current);
      current.abort.abort();
      publish({ refreshing: false, lastOutcome: state.lastOutcome });
    },
  };
}

