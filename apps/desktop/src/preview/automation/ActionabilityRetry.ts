// How click and hover wait for a target that is not there or is covered (with timeoutMs only): the pauses before each
// try, the last one repeating. The direct browser engine uses the same ladder (direct_cdp/ops.rs).

export const ACTIONABILITY_RETRY_MS: ReadonlyArray<number> = [0, 20, 100, 100, 500];

/** The pause before a try, counted from 0. */
export const actionabilityPauseMs = (attempt: number): number =>
  ACTIONABILITY_RETRY_MS[Math.min(attempt, ACTIONABILITY_RETRY_MS.length - 1)] ?? 0;

/**
 * Tries at once, then on the ladder until `retry` says no or `until` passes; the last try is at `until`. The pauses
 * are counted as well, so a clock that stands still ends the wait too.
 */
export async function retryOnLadder<T>(input: {
  readonly attempt: () => Promise<T>;
  readonly retry: (result: T) => boolean;
  /** undefined: one try. */
  readonly until: number | undefined;
  readonly now: () => number;
}): Promise<T> {
  let budget = input.until === undefined ? 0 : input.until - input.now();
  for (let attempt = 1; ; attempt += 1) {
    const result = await input.attempt();
    if (!input.retry(result) || input.until === undefined) return result;
    const pause = Math.min(actionabilityPauseMs(attempt), budget, input.until - input.now());
    if (pause <= 0) return result;
    budget -= pause;
    await new Promise((resolve) => setTimeout(resolve, pause));
  }
}
