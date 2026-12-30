/** Keep try/finally outside components and hooks so React Compiler can compile them.
 * Cleanup runs one microtask after work finishes. If another queued task could observe a stale guard,
 * keep try/finally in a module function instead. */
export async function runThenCleanup<T>(work: () => Promise<T>, cleanup: () => void): Promise<T> {
  try {
    return await work();
  } finally {
    cleanup();
  }
}
