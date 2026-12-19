export interface CaptureBackoffOptions {
  readonly maxAttempts: number;
  readonly baseDelayMs: number;
  readonly maxDelayMs?: number;
  readonly shouldRetry: (error: unknown, attempt: number) => boolean;
  readonly sleep?: (ms: number) => Promise<void>;
  readonly onRetry?: (error: unknown, attempt: number, delayMs: number) => void;
}

const defaultSleep = (ms: number): Promise<void> =>
  new Promise((resolve) => {
    setTimeout(resolve, ms);
  });

/** Computes exponential backoff delay: `min(maxDelayMs, baseDelayMs * 2^(attempt - 1))`. */
export function exponentialBackoffDelayMs(attempt: number, baseDelayMs: number, maxDelayMs = 2_000): number {
  const safeAttempt = Math.max(1, Math.floor(attempt));
  const raw = baseDelayMs * 2 ** (safeAttempt - 1);
  return Math.min(maxDelayMs, Math.max(0, Math.round(raw)));
}

/**
 * Runs a Viz / Electron `capturePage` operation with bounded exponential backoff retry on transient
 * capture failures (e.g. `UnknownVizError`, empty compositor frame, surface resize race).
 */
export async function captureWithExponentialBackoff<T>(
  operation: (attempt: number) => Promise<T>,
  options: CaptureBackoffOptions,
): Promise<T> {
  const maxAttempts = Math.max(1, Math.floor(options.maxAttempts));
  const sleep = options.sleep ?? defaultSleep;
  const maxDelayMs = options.maxDelayMs ?? Math.max(options.baseDelayMs * 8, 1_500);
  let lastError: unknown;
  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    try {
      return await operation(attempt);
    } catch (error) {
      lastError = error;
      if (attempt >= maxAttempts || !options.shouldRetry(error, attempt)) {
        throw error;
      }
      const delayMs = exponentialBackoffDelayMs(attempt, options.baseDelayMs, maxDelayMs);
      options.onRetry?.(error, attempt, delayMs);
      await sleep(delayMs);
    }
  }
  throw lastError;
}
