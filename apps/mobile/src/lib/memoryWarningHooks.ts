// Caches that live in feature modules register here, so the memory-warning path does not import them at startup.
const memoryWarningHooks = new Set<() => void>();

export function registerMemoryWarningEviction(hook: () => void): () => void {
  memoryWarningHooks.add(hook);
  return () => {
    memoryWarningHooks.delete(hook);
  };
}

export function runMemoryWarningEvictions(): void {
  for (const hook of memoryWarningHooks) {
    try {
      hook();
    } catch {
      // One cache failing to trim must not stop the others.
    }
  }
}
