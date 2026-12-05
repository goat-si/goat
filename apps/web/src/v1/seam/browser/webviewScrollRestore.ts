export interface WebviewDocumentScroll {
  readonly scrollLeft: number;
  readonly scrollTop: number;
  readonly url?: string;
}

export interface WebviewDocumentScript {
  executeJavaScript: (code: string) => Promise<unknown>;
}

const pending = new Map<string, WebviewDocumentScroll>();
const active = new Map<string, AbortController>();
const coordinate = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? Math.max(0, Math.round(value)) : 0;
const waitForContent = (attempt: number, signal: AbortSignal) => new Promise<void>((resolve) => {
  if (signal.aborted) { resolve(); return; }
  const done = () => { clearTimeout(timer); signal.removeEventListener("abort", done); resolve(); };
  const timer = setTimeout(done, attempt < 20 ? 50 : 1_000);
  signal.addEventListener("abort", done, { once: true });
});
const executeUntilAborted = (webview: WebviewDocumentScript, expression: string, signal: AbortSignal): Promise<unknown> =>
  new Promise((resolve, reject) => {
    const abort = () => resolve(undefined);
    if (signal.aborted) { resolve(undefined); return; }
    signal.addEventListener("abort", abort, { once: true });
    Promise.resolve().then(() => webview.executeJavaScript(expression)).then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
  });

/** Capture the guest document, not the outer viewport wrapper, before its webContents closes. */
export async function captureWebviewDocumentScroll(webview: WebviewDocumentScript): Promise<WebviewDocumentScroll | null> {
  try {
    const result = await webview.executeJavaScript("({ scrollLeft: window.scrollX, scrollTop: window.scrollY, url: window.location.href })");
    if (result && typeof result === "object") {
      const value = result as Partial<WebviewDocumentScroll>;
      return { scrollLeft: coordinate(value.scrollLeft), scrollTop: coordinate(value.scrollTop), ...(typeof value.url === "string" ? { url: value.url } : {}) };
    }
  } catch {
    // A guest that is already gone cannot provide its position; URL restoration still applies.
  }
  return null;
}

export function preserveWebviewDocumentScroll(runtimeTabId: string, position: WebviewDocumentScroll): void {
  active.get(runtimeTabId)?.abort();
  pending.set(runtimeTabId, position);
}

/** Restore once the replacement guest has a document. A failed script remains pending for the next dom-ready. */
export async function restoreWebviewDocumentScroll(runtimeTabId: string, webview: WebviewDocumentScript, signal?: AbortSignal): Promise<void> {
  active.get(runtimeTabId)?.abort();
  const position = pending.get(runtimeTabId);
  if (!position || signal?.aborted) return;
  const controller = new AbortController();
  active.set(runtimeTabId, controller);
  const abort = () => controller.abort();
  signal?.addEventListener("abort", abort, { once: true });
  const deadline = setTimeout(abort, 20_000);
  let attempt = 0;
  try {
  while (!controller.signal.aborted && attempt < 40 && pending.get(runtimeTabId) === position) {
    try {
      const expectedUrl = position.url === undefined ? "undefined" : JSON.stringify(position.url);
      const expression = `(() => {
        const expectedUrl = ${expectedUrl};
        const state = globalThis.__goat2ScrollRestore ??= { cancelled: false, listening: false };
        if (!state.listening) {
          state.listening = true;
          for (const event of ["wheel", "touchstart", "mousedown", "keydown"]) window.addEventListener(event, () => { state.cancelled = true; }, { once: true });
        }
        const url = window.location.href;
        if (!state.cancelled && (expectedUrl === undefined || url === expectedUrl)) window.scrollTo(${position.scrollLeft}, ${position.scrollTop});
        return { cancelled: state.cancelled, url, scrollLeft: window.scrollX, scrollTop: window.scrollY };
      })()`;
      const result = await executeUntilAborted(webview, expression, controller.signal);
      if (controller.signal.aborted || pending.get(runtimeTabId) !== position) return;
      const actual = result && typeof result === "object" ? result as Partial<WebviewDocumentScroll> & { cancelled?: boolean } : null;
      if (actual?.cancelled === true) {
        if (pending.get(runtimeTabId) === position) pending.delete(runtimeTabId);
        return;
      }
      if (position.url !== undefined && actual?.url !== position.url) {
        if (pending.get(runtimeTabId) === position) pending.delete(runtimeTabId);
        return;
      }
      if (actual?.scrollLeft === position.scrollLeft && actual.scrollTop === position.scrollTop) {
        if (pending.get(runtimeTabId) === position) pending.delete(runtimeTabId);
        return;
      }
    } catch {
      // Retry while the replacement document becomes ready and tall enough.
    }
    await waitForContent(attempt, controller.signal);
    attempt += 1;
  }
  } finally {
    clearTimeout(deadline);
    signal?.removeEventListener("abort", abort);
    controller.abort();
    if (active.get(runtimeTabId) === controller) active.delete(runtimeTabId);
  }
}

export function forgetWebviewDocumentScroll(runtimeTabId: string, expected?: WebviewDocumentScroll): void {
  if (expected === undefined || pending.get(runtimeTabId) === expected) {
    active.get(runtimeTabId)?.abort();
    pending.delete(runtimeTabId);
  }
}
