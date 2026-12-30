import { NO_HOST_ENDPOINT, sameHostEndpoint, type HostEndpoint } from "../app/hostEndpoint.ts";

export interface LoaderWindow {
  isDestroyed(): boolean;
  loadURL(url: string): Promise<unknown>;
}

export interface AppWindowLoaderOptions<W extends LoaderWindow> {
  readonly windows: () => Iterable<W>;
  readonly applicationUrl: string;
  /** Whether the window's current top frame is the app's own page (only those get the token). */
  readonly isTrusted: (win: W) => boolean;
  readonly sendEndpoint: (win: W, endpoint: HostEndpoint) => void;
  readonly log?: (line: string) => void;
}

export interface AppWindowLoader<W extends LoaderWindow> {
  // A popout supplies its own URL and leaves the pending app link for the next window.
  load(win: W, url?: string): void;
  loadAll(): void;
  /** Whether `win` has started loading the app. */
  isLoaded(win: W): boolean;
  setPendingUrl(url: string): void;
  // Push endpoint changes without reloading. Pages still starting get the current endpoint from goat2:host-info.
  publish(endpoint: HostEndpoint): void;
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
