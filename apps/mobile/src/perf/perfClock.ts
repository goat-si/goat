/**
 * Monotonic milliseconds for perf marks. Hermes and Node both provide performance.now(); Date.now() is only the
 * last resort for a runtime without it, because wall-clock time can jump.
 */
export function perfNow(): number {
  const performance = (globalThis as { readonly performance?: { readonly now?: () => number } }).performance;
  return typeof performance?.now === "function" ? performance.now() : Date.now();
}

/**
 * Runs callback two animation frames from now. After a React commit, the first frame callback can run before Fabric
 * has mounted the change on the main thread; the second runs about one vsync after that mount, so a mark taken there
 * errs late by up to one frame rather than early.
 */
export function afterNextPaint(callback: () => void): void {
  requestAnimationFrame(() => requestAnimationFrame(() => callback()));
}
