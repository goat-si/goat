import { isAllowedGuestNavigationUrl } from "./guestUrlPolicy.ts";

export const ERROR_PAGE_SCRIPT_MARKER_KEY = "__goat2ErrorPageScriptMarker";

const CLEAR_ERROR_PAGE_MARKER_SCRIPT = `(() => {
  try {
    delete globalThis[${JSON.stringify(ERROR_PAGE_SCRIPT_MARKER_KEY)}];
    if (typeof document !== "undefined" && document.documentElement) {
      document.documentElement.removeAttribute("data-goat2-error-page-script");
    }
  } catch {}
})();`;

export interface MarkerClearWebContentsLike {
  isDestroyed(): boolean;
  executeJavaScript?(code: string, userGesture?: boolean): Promise<unknown>;
  executeJavaScriptInIsolatedWorld?(worldId: number, scripts: ReadonlyArray<{ readonly code: string }>): Promise<unknown>;
}

/**
 * Clears the error-page script marker when a guest tab hits `did-fail-load`, preventing stale
 * error-page scripts or injected witness markers from sticking across failed loads.
 */
export function clearErrorPageScriptMarker(wc: MarkerClearWebContentsLike): void {
  if (wc.isDestroyed()) return;
  if (typeof wc.executeJavaScriptInIsolatedWorld === "function") {
    void wc
      .executeJavaScriptInIsolatedWorld(0, [{ code: CLEAR_ERROR_PAGE_MARKER_SCRIPT }])
      .catch(() => undefined);
    return;
  }
  if (typeof wc.executeJavaScript === "function") {
    void wc.executeJavaScript(CLEAR_ERROR_PAGE_MARKER_SCRIPT, false).catch(() => undefined);
  }
}

export interface GuestSchemeGuardWebContentsLike {
  on(event: string, listener: (...args: never[]) => void): unknown;
  off(event: string, listener: (...args: never[]) => void): unknown;
}

/**
 * Installs a universal `will-navigate` and `will-redirect` scheme guard on every guest `<webview>`
 * tab (person-owned and agent-owned alike), restricting navigations to `http:`, `https:`,
 * `about:blank`, and verified `goat2-local-preview:` URLs.
 */
export function installGuestNavigationSchemeGuard(
  wc: GuestSchemeGuardWebContentsLike,
  options: {
    readonly allowLocalPreview?: boolean;
    readonly onBlocked?: (kind: "will-navigate" | "will-redirect", url: string) => void;
  } = {},
): () => void {
  const allowLocalPreview = options.allowLocalPreview ?? true;
  const makeGuard =
    (kind: "will-navigate" | "will-redirect") =>
    (event: { preventDefault?(): void; readonly url?: string }, url?: string): void => {
      const targetUrl = typeof url === "string" ? url : typeof event?.url === "string" ? event.url : "";
      if (isAllowedGuestNavigationUrl(targetUrl, { allowLocalPreview })) return;
      event?.preventDefault?.();
      options.onBlocked?.(kind, targetUrl);
    };
  const onNavigate = makeGuard("will-navigate");
  const onFrameNavigate = makeGuard("will-navigate");
  const onRedirect = makeGuard("will-redirect");
  wc.on("will-navigate", onNavigate as (...args: never[]) => void);
  wc.on("will-frame-navigate", onFrameNavigate as (...args: never[]) => void);
  wc.on("will-redirect", onRedirect as (...args: never[]) => void);
  return () => {
    wc.off("will-navigate", onNavigate as (...args: never[]) => void);
    wc.off("will-frame-navigate", onFrameNavigate as (...args: never[]) => void);
    wc.off("will-redirect", onRedirect as (...args: never[]) => void);
  };
}
