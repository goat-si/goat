export interface StartupMetricsSnapshot {
  readonly jsReadyAt: number;
  readonly interactiveAt: number | null;
  readonly durationMs: number | null;
  readonly source: string | null;
}

export interface MarkInteractiveOptions {
  readonly source?: string;
  readonly now?: () => number;
  readonly onMark?: (snapshot: StartupMetricsSnapshot) => void;
}

interface PerformanceLike {
  readonly now?: () => number;
  readonly mark?: (markName: string) => void;
}

function readPerformance(): PerformanceLike | null {
  const perf = (globalThis as { readonly performance?: PerformanceLike }).performance;
  return perf ?? null;
}

function defaultNow(): number {
  const perf = readPerformance();
  if (perf !== null && typeof perf.now === "function") {
    return perf.now();
  }
  return Date.now();
}

function recordPerformanceMark(markName: string): void {
  const perf = readPerformance();
  if (perf === null || typeof perf.mark !== "function") return;
  try {
    perf.mark(markName);
  } catch {
    // Non-fatal: some runtimes expose a partial performance object.
  }
}

type StartupMetricsListener = (snapshot: StartupMetricsSnapshot) => void;

let snapshot: StartupMetricsSnapshot = Object.freeze({
  jsReadyAt: defaultNow(),
  interactiveAt: null,
  durationMs: null,
  source: null,
});

const listeners = new Set<StartupMetricsListener>();

/**
 * Records the first-paint interactive timestamp once (idempotent).
 * Subsequent calls return the originally recorded first-paint snapshot.
 */
export function markInteractive(options?: MarkInteractiveOptions): StartupMetricsSnapshot {
  if (snapshot.interactiveAt !== null) {
    return snapshot;
  }

  const interactiveAt = (options?.now ?? defaultNow)();
  const durationMs = Math.max(0, Math.round((interactiveAt - snapshot.jsReadyAt) * 100) / 100);
  const next: StartupMetricsSnapshot = Object.freeze({
    jsReadyAt: snapshot.jsReadyAt,
    interactiveAt,
    durationMs,
    source: options?.source ?? "interactive",
  });
  snapshot = next;

  recordPerformanceMark("goat.mobile.interactive");
  options?.onMark?.(next);
  for (const listener of listeners) {
    try {
      listener(next);
    } catch {
      // Never let a telemetry observer interrupt startup.
    }
  }
  return next;
}

export function getStartupMetrics(): StartupMetricsSnapshot {
  return snapshot;
}

export function subscribeStartupMetrics(listener: StartupMetricsListener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function resetStartupMetricsForTests(jsReadyAt = defaultNow()): void {
  snapshot = Object.freeze({
    jsReadyAt,
    interactiveAt: null,
    durationMs: null,
    source: null,
  });
  listeners.clear();
}
