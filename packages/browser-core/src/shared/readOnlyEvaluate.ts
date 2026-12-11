// The read-only proof for tab.evaluate (live retro 2026-12-11): V8's side-effect check (throwOnSideEffect, the mode
// DevTools uses for eager evaluation) aborts an expression before its first write, timer, promise job or other effect.
// An expression that completes under it changed nothing, so its outcome can read confirmed instead of unverifiable.

/** Longest the side-effect-checked pass may take before the ordinary evaluation runs instead. */
export const READ_ONLY_PASS_MAX_MS = 250;

/**
 * The expression's value when it ran to completion under the side-effect check, else null: it threw (side effect or
 * not), timed out, or produced a promise (its later jobs are not covered). Null means "not proven read-only", and the
 * caller evaluates it the ordinary way.
 */
export async function evaluateProvenReadOnly(
  send: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  expression: string,
  timeoutMs: number,
): Promise<{ readonly value: unknown } | null> {
  const budget = Math.max(1, Math.min(READ_ONLY_PASS_MAX_MS, Math.floor(timeoutMs / 4)));
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const settled = await Promise.race([
      send("Runtime.evaluate", { expression, throwOnSideEffect: true, returnByValue: true, awaitPromise: false, silent: true, userGesture: false, timeout: budget }) as Promise<{
        result?: { value?: unknown; type?: string; subtype?: string };
        exceptionDetails?: unknown;
      } | null>,
      new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), budget + 100); }),
    ]);
    if (!settled || settled.exceptionDetails !== undefined || settled.result?.subtype === "promise") return null;
    return { value: settled.result?.value ?? null };
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}
