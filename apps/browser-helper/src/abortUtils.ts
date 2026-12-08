import type { PageLike } from "./pageAdapter.ts";

/** Races a page navigation operation against an AbortSignal, issuing best-effort CDP Page.stopLoading on abort. */
export async function runPageNavWithAbort<T>(
  page: PageLike,
  work: () => Promise<T>,
  signal?: AbortSignal,
): Promise<T> {
  if (signal?.aborted) {
    throw new Error("navigation_aborted");
  }
  const pending = work();
  if (!signal) {
    return pending;
  }
  let onAbort: (() => void) | undefined;
  try {
    return await Promise.race([
      pending,
      new Promise<never>((_, reject) => {
        onAbort = () => {
          void page.sendCdp?.("Page.stopLoading", {}).catch(() => undefined);
          reject(new Error("navigation_aborted"));
        };
        if (signal.aborted) {
          onAbort();
        } else {
          signal.addEventListener("abort", onAbort, { once: true });
        }
      }),
    ]);
  } finally {
    if (onAbort) {
      signal.removeEventListener("abort", onAbort);
    }
    void pending.catch(() => undefined);
  }
}
