export interface WebviewDocumentScroll {
  readonly scrollLeft: number;
  readonly scrollTop: number;
  readonly url?: string;
}

export interface WebviewDocumentScript {
  executeJavaScript: (code: string) => Promise<unknown>;
}

const pending = new Map<string, WebviewDocumentScroll>();
const coordinate = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? Math.max(0, Math.round(value)) : 0;
const waitForContent = (attempt: number) => new Promise<void>((resolve) => setTimeout(resolve, attempt < 20 ? 50 : 1_000));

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
  pending.set(runtimeTabId, position);
}

/** Restore once the replacement guest has a document. A failed script remains pending for the next dom-ready. */
export async function restoreWebviewDocumentScroll(runtimeTabId: string, webview: WebviewDocumentScript): Promise<void> {
  const position = pending.get(runtimeTabId);
  if (!position) return;
  let attempt = 0;
  while (pending.get(runtimeTabId) === position) {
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
      const result = await webview.executeJavaScript(expression);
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
    await waitForContent(attempt);
    attempt += 1;
  }
}

export function forgetWebviewDocumentScroll(runtimeTabId: string, expected?: WebviewDocumentScroll): void {
  if (expected === undefined || pending.get(runtimeTabId) === expected) pending.delete(runtimeTabId);
}
