// Keep click and hover delays in sync with direct_cdp/ops.rs.

export const ACTIONABILITY_RETRY_MS: ReadonlyArray<number> = [0, 20, 100, 100, 500];

export const actionabilityPauseMs = (attempt: number): number =>
  ACTIONABILITY_RETRY_MS[Math.min(attempt, ACTIONABILITY_RETRY_MS.length - 1)] ?? 0;

// Count pauses against the budget so even a stalled clock ends the wait.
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
