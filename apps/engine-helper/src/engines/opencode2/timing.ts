// Bounded waits for the OpenCode 2 session (moved out of session.ts unchanged).

export type OpenCode2Delay = (milliseconds: number, signal: AbortSignal) => Promise<void>;
export const delay: OpenCode2Delay = (milliseconds, signal) => new Promise((resolve, reject) => {
  const timer = setTimeout(() => { signal.removeEventListener("abort", abort); resolve(); }, milliseconds);
  const abort = () => { clearTimeout(timer); signal.removeEventListener("abort", abort); reject(new Error("cancelled")); };
  signal.addEventListener("abort", abort, { once: true }); if (signal.aborted) abort();
});
export async function bounded<T>(milliseconds: number, parent: AbortSignal | undefined, run: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const controller = new AbortController();
  const cancel = () => controller.abort();
  parent?.addEventListener("abort", cancel, { once: true }); if (parent?.aborted) cancel();
  const timer = setTimeout(cancel, milliseconds); timer.unref();
  const aborted = new Promise<never>((_, reject) => {
    const fail = () => reject(new Error("OpenCode 2 operation cancelled or timed out"));
    controller.signal.addEventListener("abort", fail, { once: true }); if (controller.signal.aborted) fail();
  });
  try { if (controller.signal.aborted) return await aborted; return await Promise.race([run(controller.signal), aborted]); }
  finally { clearTimeout(timer); parent?.removeEventListener("abort", cancel); controller.abort(); }
}
