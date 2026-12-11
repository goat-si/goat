// Direct-versus-relay re-race after a network path change (Part 8 TS-4). The phone's native path monitor (iOS
// NWPathMonitor, Android ConnectivityManager network callbacks) reports a signature of the path: interface types, VPN,
// status. A changed signature arms a debounce; once it settles one run happens at a time, a change during a run folds
// into exactly one more, and runs keep to a budget per window, so a flapping interface or VPN never loops or keeps the
// radio busy. Pure TypeScript with injected timers.

export const DIRECT_RE_RACE_DEBOUNCE_MS = 1_500;
/** At most this many runs in any window; a change past it waits for the window to free and then runs once. */
export const DIRECT_RE_RACE_BUDGET = { max: 3, windowMs: 60_000 } as const;

export interface DirectReRaceTimers {
  readonly setTimeout: (callback: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

/** Set once dispose ends the run it was given (no DOM AbortSignal in this package). */
export interface DirectReRaceSignal {
  readonly aborted: boolean;
}

export interface DirectReRaceOptions {
  readonly timers: DirectReRaceTimers;
  readonly now: () => number;
  /**
   * One re-race; the signature that triggered it and a signal aborted by dispose (check it before each side effect).
   * Its failure is swallowed: it still counts against the budget.
   */
  readonly run: (signature: string, signal: DirectReRaceSignal) => Promise<void>;
  readonly debounceMs?: number;
  readonly budget?: { readonly max: number; readonly windowMs: number };
}

export interface DirectReRace {
  /**
   * The current path; offline paths are recorded but never run. The first call only seeds, unless it is urgent.
   * urgent: the platform saw the connection type change or come back from offline. The run starts at once (one at a
   * time still), whether or not the signature changed, folds a debounced run armed for the same change and does not
   * wait for the budget window: a type change is rare and must wake at once.
   */
  observe(signature: string, options?: { readonly offline?: boolean; readonly urgent?: boolean }): void;
  dispose(): void;
}

export function createDirectReRace(options: DirectReRaceOptions): DirectReRace {
  const debounceMs = options.debounceMs ?? DIRECT_RE_RACE_DEBOUNCE_MS;
  const budget = options.budget ?? DIRECT_RE_RACE_BUDGET;
  const { timers, now } = options;
  let seen: string | null = null;
  let offline = false;
  let timer: unknown = null;
  let running = false;
  /** A settled change waits for the run in flight or for the budget. */
  let due = false;
  /** The due run is urgent: it skips the budget. */
  let urgentDue = false;
  let disposed = false;
  const startedAt: number[] = [];
  let inFlight: { aborted: boolean } | null = null;

  const clear = () => {
    if (timer !== null) timers.clearTimeout(timer);
    timer = null;
  };
  const arm = (ms: number) => {
    clear();
    timer = timers.setTimeout(() => {
      timer = null;
      due = true;
      pump();
    }, ms);
  };
  const pump = () => {
    if (disposed || running || !due || offline || timer !== null) return;
    const at = now();
    while (startedAt.length > 0 && at - (startedAt[0] ?? 0) >= budget.windowMs) startedAt.shift();
    if (!urgentDue && startedAt.length >= budget.max) {
      // Wake when the oldest run leaves the window.
      arm((startedAt[0] ?? at) + budget.windowMs - at);
      return;
    }
    due = false;
    urgentDue = false;
    running = true;
    startedAt.push(at);
    const signature = seen ?? "";
    const controller = { aborted: false };
    inFlight = controller;
    void Promise.resolve()
      .then(() => options.run(signature, controller))
      .catch(() => undefined)
      .then(() => {
        if (inFlight === controller) inFlight = null;
        running = false;
        pump();
      });
  };

  return {
    observe(signature, observed) {
      if (disposed) return;
      const wasOffline = offline;
      offline = observed?.offline === true;
      const urgent = observed?.urgent === true;
      const changed = seen !== null && signature !== seen;
      const seeding = seen === null;
      seen = signature;
      if (offline) {
        clear();
        due = false;
        urgentDue = false;
        return;
      }
      if (urgent) {
        clear();
        due = true;
        urgentDue = true;
        pump();
        return;
      }
      if (seeding) return;
      if (!changed && !wasOffline) return;
      // A change during a run settles for the debounce too; the run's end then picks it up (pump).
      arm(debounceMs);
    },
    dispose() {
      disposed = true;
      clear();
      if (inFlight !== null) inFlight.aborted = true;
      inFlight = null;
    },
  };
}
