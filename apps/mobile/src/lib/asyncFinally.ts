/**
 * Runs an async task and always invokes `onFinally` when it returns or throws.
 * Keeps `try/finally` outside React components and hooks so React Compiler can optimize them.
 */
export async function runWithFinally<T>(
  work: () => Promise<T>,
  onFinally: () => void,
): Promise<T> {
  try {
    return await work();
  } finally {
    onFinally();
  }
}
