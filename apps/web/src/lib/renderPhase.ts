// React Compiler can cache untracked reads and reject render-time ref writes. A hook runs every render,
// so isolate only intentional reads and writes here. Return a new identity when contents change
// to invalidate derived caches.

export function useRenderPhase<T>(run: () => T): T {
  return run();
}
