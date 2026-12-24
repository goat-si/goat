/**
 * Runs `ask` until it succeeds, waiting 1, 2, 4 s and so on, at most 30 s, after each failure. For a request the app
 * cannot go on without. A plain loop: effect/Schedule would put 0.7 kB gzip into the first frame for this alone.
 */
export async function retryUntilAnswered<A>(ask: () => Promise<A>, signal: AbortSignal): Promise<A> {
  for (let waitMs = 1_000; ; waitMs = Math.min(waitMs * 2, 30_000)) {
    try {
      return await ask();
    } catch (error) {
      if (signal.aborted) throw error;
    }
    await new Promise<void>((resolve) => {
      const done = () => {
        clearTimeout(timer);
        signal.removeEventListener("abort", done);
        resolve();
      };
      const timer = setTimeout(done, waitMs);
      signal.addEventListener("abort", done);
    });
    signal.throwIfAborted();
  }
}
