// GOAT 2 P4-E: the poster of each hibernated browser tab (its last redacted frame, a small JPEG taken by the desktop
// inside the idle close, Manager.captureIdleTabPoster). The woken tab draws it over its reloading guest
// (HostedBrowserWebview) so switching back never shows a blank page. Kept only for tabs whose hibernation committed;
// forgotten when the tab wakes and paints, or closes.

export interface BrowserTabPoster {
  readonly dataUrl: string;
  readonly width: number;
  readonly height: number;
}

/** The desktop caps the JPEG at 256 KiB (Screencast.ts IDLE_POSTER_MAX_BYTES); base64 adds a third. */
export const BROWSER_TAB_POSTER_MAX_DATA_URL_LENGTH = 360 * 1024;
const POSTER_PREFIX = "data:image/jpeg;base64,";

const posters = new Map<string, BrowserTabPoster>();
const listeners = new Set<() => void>();

/** A poster as the desktop must send it: a bounded base64 JPEG data URL with positive integer dimensions. */
export function isBrowserTabPoster(value: unknown): value is BrowserTabPoster {
  if (typeof value !== "object" || value === null) return false;
  const { dataUrl, width, height } = value as Record<string, unknown>;
  return (
    typeof dataUrl === "string" &&
    dataUrl.startsWith(POSTER_PREFIX) &&
    dataUrl.length > POSTER_PREFIX.length &&
    dataUrl.length <= BROWSER_TAB_POSTER_MAX_DATA_URL_LENGTH &&
    /^[A-Za-z0-9+/]+={0,2}$/.test(dataUrl.slice(POSTER_PREFIX.length)) &&
    Number.isSafeInteger(width) && (width as number) > 0 &&
    Number.isSafeInteger(height) && (height as number) > 0
  );
}

const notify = () => {
  for (const listener of [...listeners]) listener();
};

export function rememberBrowserTabPoster(tabId: string, poster: BrowserTabPoster): void {
  posters.set(tabId, poster);
  notify();
}

export function readBrowserTabPoster(tabId: string): BrowserTabPoster | null {
  return posters.get(tabId) ?? null;
}

export function forgetBrowserTabPoster(tabId: string, poster?: BrowserTabPoster): void {
  if (!posters.has(tabId) || (poster !== undefined && posters.get(tabId) !== poster)) return;
  posters.delete(tabId);
  notify();
}

export function subscribeBrowserTabPosters(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
