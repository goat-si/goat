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

/** Why the app is trimming: the OS warned about memory, or the app just went to the background. */
export type MemoryTrimReason = "memory-warning" | "background";

export type MemoryTrimHook = (reason: MemoryTrimReason) => void | Promise<unknown>;

// Native caches, SQLite and other owners register by name, so registering again replaces the
// earlier hook instead of running both, and two owners never remove each other's hook.
const namedTrimHooks = new Map<string, MemoryTrimHook>();

/**
 * Registers a trim hook under a unique name. A hook may be async; its rejection is contained.
 * Returns an unregister function that removes the hook only while it is still the registered one.
 */
export function registerMemoryTrimHook(name: string, hook: MemoryTrimHook): () => void {
  namedTrimHooks.set(name, hook);
  return () => {
    if (namedTrimHooks.get(name) === hook) namedTrimHooks.delete(name);
  };
}

/**
 * Runs every named trim hook at once and settles when all of them have finished. A hook that throws
 * or rejects is reported by name and does not stop the others.
 */
export async function runMemoryTrimHooks(
  reason: MemoryTrimReason,
): Promise<{ readonly ran: ReadonlyArray<string>; readonly failed: ReadonlyArray<string> }> {
  const ran: string[] = [];
  const failed: string[] = [];
  const pending: Array<Promise<void>> = [];
  for (const [name, hook] of namedTrimHooks) {
    ran.push(name);
    try {
      const result = hook(reason);
      if (result !== undefined && typeof (result as Promise<unknown>).then === "function") {
        pending.push(
          (result as Promise<unknown>).then(
            () => undefined,
            () => {
              failed.push(name);
            },
          ),
        );
      }
    } catch {
      failed.push(name);
    }
  }
  await Promise.all(pending);
  return { ran, failed };
}

/** Removes every named trim hook between unit tests. */
export function resetMemoryTrimHooksForTests(): void {
  namedTrimHooks.clear();
}
