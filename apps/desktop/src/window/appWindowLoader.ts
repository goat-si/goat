// Loads the app's windows at once and keeps their host endpoint current (P4-A, desktop boot without reload).
// Before: a window waited for the host (up to 3 s) before loadURL, and a window that loaded without the current
// server start's {wsUrl, token} was reloaded when the host became ready. Now every window loads the moment it is
// created; host changes reach loaded pages as goat2:host-endpoint-changed (app/hostEndpoint.ts), and nothing here
// ever reloads a page.
import { NO_HOST_ENDPOINT, sameHostEndpoint, type HostEndpoint } from "../app/hostEndpoint.ts";

export interface LoaderWindow {
  isDestroyed(): boolean;
  loadURL(url: string): Promise<unknown>;
}

export interface AppWindowLoaderOptions<W extends LoaderWindow> {
  /** The app's windows that are still open. */
  readonly windows: () => Iterable<W>;
  /** The page a window loads when no app link is waiting. */
  readonly applicationUrl: string;
  /** Whether the window's current top frame is the app's own page (only those get the token). */
  readonly isTrusted: (win: W) => boolean;
  /** Pushes an endpoint to the window's page (goat2:host-endpoint-changed). */
  readonly sendEndpoint: (win: W, endpoint: HostEndpoint) => void;
  readonly log?: (line: string) => void;
}

export interface AppWindowLoader<W extends LoaderWindow> {
  /**
   * Loads `win` now (with the waiting app link, if any), whatever the host is doing. Loads each window once. A window
   * with its own page (a thread popout's url) loads that page and leaves the waiting app link to the next window.
   */
  load(win: W, url?: string): void;
  /** Loads every open window that has not loaded yet. */
  loadAll(): void;
  /** Whether `win` has started loading the app. */
  isLoaded(win: W): boolean;
  /** An app link to open in place of the application URL when the next window loads. */
  setPendingUrl(url: string): void;
  /**
   * The host's endpoint changed: tell every loaded window whose page main trusts. A page main does not trust gets
   * nothing (its preload was refused at goat2:host-info and ignores pushes); a page still loading reads the current
   * endpoint from goat2:host-info when its preload runs.
   */
  publish(endpoint: HostEndpoint): void;
  /** The endpoint last published. */
  readonly endpoint: HostEndpoint;
}

export function createAppWindowLoader<W extends LoaderWindow>(options: AppWindowLoaderOptions<W>): AppWindowLoader<W> {
  const loaded = new WeakSet<W>();
  let pendingUrl: string | null = null;
  let current: HostEndpoint = NO_HOST_ENDPOINT;

  const load = (win: W, url?: string): void => {
    if (win.isDestroyed() || loaded.has(win)) return;
    loaded.add(win);
    const target = url ?? pendingUrl ?? options.applicationUrl;
    if (url === undefined) pendingUrl = null;
    // v1: load failures surface through did-fail-load; the promise rejection carries nothing more.
    void win.loadURL(target).catch(() => undefined);
  };

  return {
    load,
    loadAll() {
      for (const win of options.windows()) load(win);
    },
    isLoaded: (win) => loaded.has(win),
    setPendingUrl(url) {
      pendingUrl = url;
    },
    publish(endpoint) {
      if (sameHostEndpoint(endpoint, current)) return;
      const from = current.wsUrl;
      current = endpoint;
      options.log?.(`host endpoint: ${from ?? "none"} -> ${endpoint.wsUrl ?? "none"} (pushed to loaded windows, no reload)`);
      for (const win of options.windows()) {
        if (win.isDestroyed() || !loaded.has(win) || !options.isTrusted(win)) continue;
        options.sendEndpoint(win, endpoint);
      }
    },
    get endpoint() {
      return current;
    },
  };
}
