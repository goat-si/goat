/**
 * Awaits `work`, then runs `cleanup` whether it resolved or threw, and returns or rethrows its outcome.
 * React Compiler cannot compile a component or hook that holds a `try/finally` statement, so a handler writes
 * `await runThenCleanup(async () => { ...body... }, () => setPending(null))` instead. A `return` in the body
 * returns from `work`, as it left the `try` block before. `cleanup` runs one microtask after the body's last
 * statement: use it for state resets and guards nothing checks between those microtasks. A guard that another
 * queued task can read in that gap keeps its `try/finally` in a module function instead.
 */
export async function runThenCleanup<T>(work: () => Promise<T>, cleanup: () => void): Promise<T> {
  try {
    return await work();
  } finally {
    cleanup();
  }
}
