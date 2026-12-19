export interface OffMainThreadWaitClient {
  send(method: string, params?: Record<string, unknown>): Promise<unknown>;
}

/**
 * Builds an in-page async expression that waits for `document.readyState !== "loading"` using
 * `DOMContentLoaded` (no main-thread polling loop).
 */
function buildDomReadyInPageExpression(timeoutMs: number): string {
  const safeTimeout = Math.max(10, Math.min(30_000, Math.floor(timeoutMs)));
  return `new Promise((resolve) => {
    if (typeof document !== "undefined" && document.readyState !== "loading") {
      resolve({ ready: true, state: document.readyState });
      return;
    }
    let settled = false;
    const finish = (ready) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (typeof document !== "undefined") {
        document.removeEventListener("DOMContentLoaded", onReady);
      }
      resolve({ ready, state: typeof document !== "undefined" ? document.readyState : "unknown" });
    };
    const onReady = () => finish(true);
    const timer = setTimeout(() => finish(false), ${safeTimeout});
    if (typeof document !== "undefined") {
      document.addEventListener("DOMContentLoaded", onReady, { once: true });
    }
  })`;
}

/**
 * Builds an in-page MutationObserver + rAF wait expression for URL / load-state / selector checks
 * so WebView wait commands execute off the Electron main thread.
 */
function buildOffMainThreadWaitExpression(input: {
  readonly kind: "dom_ready" | "url_includes" | "selector";
  readonly target?: string;
  readonly timeoutMs: number;
}): string {
  const safeTimeout = Math.max(10, Math.min(60_000, Math.floor(input.timeoutMs)));
  if (input.kind === "dom_ready") {
    return buildDomReadyInPageExpression(safeTimeout);
  }
  const payload = JSON.stringify({ kind: input.kind, target: input.target ?? "", timeoutMs: safeTimeout });
  return `new Promise((resolve) => {
    const cfg = ${payload};
    const check = () => {
      if (cfg.kind === "url_includes") {
        return typeof location !== "undefined" && location.href.includes(cfg.target);
      }
      if (cfg.kind === "selector") {
        return typeof document !== "undefined" && document.querySelector(cfg.target) !== null;
      }
      return false;
    };
    if (check()) {
      resolve({ met: true });
      return;
    }
    let settled = false;
    let observer = null;
    const finish = (met) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      clearInterval(interval);
      try { observer?.disconnect(); } catch {}
      resolve({ met });
    };
    const onTick = () => { if (check()) finish(true); };
    try {
      if (typeof MutationObserver !== "undefined" && document.documentElement) {
        observer = new MutationObserver(onTick);
        observer.observe(document.documentElement, { childList: true, subtree: true, attributes: true });
      }
    } catch {}
    const interval = setInterval(onTick, 100);
    const timer = setTimeout(() => finish(check()), cfg.timeoutMs);
  })`;
}

/**
 * Attempts to wait for DOM document readiness off the Electron main thread via CDP
 * `Runtime.evaluate(..., { awaitPromise: true })`. Returns `"ready"`, `"not_ready"`, or
 * `"unsupported"` if the CDP session does not handle `Runtime.evaluate` (caller falls back).
 */
export async function waitForDomReadyOffMainThread(
  client: OffMainThreadWaitClient,
  timeoutMs: number,
): Promise<"ready" | "not_ready" | "unsupported"> {
  try {
    const tree = (await client.send("Page.getFrameTree", {})) as {
      readonly frameTree?: { readonly frame?: { readonly id?: string } };
    } | null | undefined;
    const frameId = tree?.frameTree?.frame?.id;
    if (typeof frameId !== "string" || frameId.length === 0) return "unsupported";
    const world = (await client.send("Page.createIsolatedWorld", {
      frameId,
      worldName: "goat2-dom-ready-wait",
      grantUniveralAccess: false,
    })) as { readonly executionContextId?: number } | null | undefined;
    const contextId = world?.executionContextId;
    if (typeof contextId !== "number") return "unsupported";
    const reply = (await client.send("Runtime.evaluate", {
      expression: buildOffMainThreadWaitExpression({ kind: "dom_ready", timeoutMs }),
      contextId,
      awaitPromise: true,
      returnByValue: true,
    })) as { readonly result?: { readonly value?: { readonly ready?: boolean } } } | null | undefined;
    if (typeof reply?.result?.value?.ready === "boolean") {
      return reply.result.value.ready ? "ready" : "not_ready";
    }
    return "unsupported";
  } catch {
    return "unsupported";
  }
}
