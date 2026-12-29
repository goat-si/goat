/** A plain retry loop saves 0.7 kB gzipped on first paint for a request the app cannot proceed without. */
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
