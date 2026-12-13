// Bounded backoff auto-retry controller for built-in browser load failures.
// Backoff state lives outside React so LoadFailed -> Loading -> LoadFailed remounts
// advance cleanly through 1s -> 1s -> 2s -> 3s -> 5s up to MAX_ATTEMPTS instead of
// restarting at 1s forever.

export type PreviewAutoRetryKind = "online" | "server" | "host";

const RETRY_DELAYS_MS: readonly number[] = [1000, 1000, 2000, 3000, 5000];
const MAX_ATTEMPTS = 120;
const MAX_TRACKED_SCOPES = 64;

const SERVER_RETRY_CODES: ReadonlySet<string> = new Set([
  "ERR_CONNECTION_REFUSED",
  "ERR_CONNECTION_RESET",
  "ERR_CONNECTION_CLOSED",
  "ERR_CONNECTION_TIMED_OUT",
  "ERR_TIMED_OUT",
]);

const HOST_RETRY_CODES: ReadonlySet<string> = new Set([
  "ERR_NAME_NOT_RESOLVED",
  "ERR_NAME_RESOLUTION_FAILED",
]);

interface ScopeRetryState {
  readonly failureKey: string;
  attempts: number;
}

const scopeStates = new Map<string, ScopeRetryState>();

/**
 * Classifies a Chromium load-failure code into a transient auto-retry mode,
 * or null for permanent failures (certificate errors, redirect loops, unknown codes).
 */
export function classifyPreviewAutoRetry(description: string): PreviewAutoRetryKind | null {
  if (description === "ERR_INTERNET_DISCONNECTED") return "online";
  if (SERVER_RETRY_CODES.has(description)) return "server";
  if (HOST_RETRY_CODES.has(description)) return "host";
  return null;
}

/** Clears persisted retry backoff for a tab (e.g. on Success, Idle, navigation, or manual reload). */
export function resetPreviewAutoRetry(scopeKey: string): void {
  scopeStates.delete(scopeKey);
}

function getOrCreateScopeState(scopeKey: string, failureKey: string): ScopeRetryState {
  const existing = scopeStates.get(scopeKey);
  if (existing && existing.failureKey === failureKey) {
    return existing;
  }
  if (existing) {
    scopeStates.delete(scopeKey);
  } else if (scopeStates.size >= MAX_TRACKED_SCOPES) {
    const oldestKey = scopeStates.keys().next().value;
    if (oldestKey !== undefined) scopeStates.delete(oldestKey);
  }
  const fresh: ScopeRetryState = { failureKey, attempts: 0 };
  scopeStates.set(scopeKey, fresh);
  return fresh;
}

export interface StartPreviewAutoRetryOptions {
  readonly scopeKey: string;
  readonly failureKey: string;
  readonly recovery: PreviewAutoRetryKind;
  readonly isLoading: () => boolean;
  readonly onReload: () => void;
  readonly onExhausted: () => void;
}

function isDocumentVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState === "visible";
}

function isBrowserOnline(): boolean {
  return typeof navigator === "undefined" || navigator.onLine !== false;
}

/**
 * Starts a bounded backoff retry loop for a single mounted PreviewUnreachable surface.
 * Pauses while the tab is hidden or offline (for "online" recovery) and resumes promptly
 * on visibilitychange / online events. Returns a cleanup function suitable for React 19 ref callbacks.
 */
export function startPreviewAutoRetry(options: StartPreviewAutoRetryOptions): () => void {
  const state = getOrCreateScopeState(options.scopeKey, options.failureKey);
  if (state.attempts >= MAX_ATTEMPTS) {
    options.onExhausted();
    return () => undefined;
  }

  let stopped = false;
  let waitingForResume = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const clearPendingTimer = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  };

  const canPollNow = (): boolean =>
    isDocumentVisible() && (options.recovery !== "online" || isBrowserOnline());

  const scheduleNext = () => {
    if (stopped) return;
    clearPendingTimer();
    if (state.attempts >= MAX_ATTEMPTS) {
      options.onExhausted();
      return;
    }
    if (!canPollNow()) {
      waitingForResume = true;
      return;
    }
    waitingForResume = false;
    const delayMs =
      RETRY_DELAYS_MS[Math.min(state.attempts, RETRY_DELAYS_MS.length - 1)] ?? 5000;
    timer = setTimeout(() => {
      timer = undefined;
      if (stopped) return;
      if (!canPollNow()) {
        waitingForResume = true;
        return;
      }
      if (options.isLoading()) {
        scheduleNext();
        return;
      }
      state.attempts += 1;
      options.onReload();
      if (!stopped) {
        scheduleNext();
      }
    }, delayMs);
  };

  const handleVisibilityChange = () => {
    if (stopped) return;
    if (!isDocumentVisible()) {
      clearPendingTimer();
      waitingForResume = true;
      return;
    }
    if (waitingForResume && canPollNow()) {
      scheduleNext();
    }
  };

  const handleOnline = () => {
    if (stopped) return;
    if (waitingForResume && canPollNow()) {
      scheduleNext();
    }
  };

  const handleOffline = () => {
    if (stopped || options.recovery !== "online") return;
    clearPendingTimer();
    waitingForResume = true;
  };

  if (typeof document !== "undefined") {
    document.addEventListener("visibilitychange", handleVisibilityChange);
  }
  if (typeof window !== "undefined") {
    window.addEventListener("online", handleOnline);
    window.addEventListener("offline", handleOffline);
  }

  scheduleNext();

  return () => {
    stopped = true;
    clearPendingTimer();
    if (typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    }
    if (typeof window !== "undefined") {
      window.removeEventListener("online", handleOnline);
      window.removeEventListener("offline", handleOffline);
    }
  };
}
