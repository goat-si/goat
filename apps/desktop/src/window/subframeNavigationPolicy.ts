import type { BrowserWindow } from "electron";

// Only app pages may load in the main frame because the preload supplies the host token.
export interface WindowOpenFrameLike {
  readonly url: string;
  readonly parent?: unknown;
  readonly frameTreeNodeId?: number;
  readonly processId?: number;
  readonly routingId?: number;
  readonly detached?: boolean;
  readonly isDestroyed?: () => boolean;
}

function isLiveFrame(frame: WindowOpenFrameLike | null | undefined): frame is WindowOpenFrameLike {
  if (!frame || frame.detached === true) return false;
  try {
    if (typeof frame.isDestroyed === "function" && frame.isDestroyed()) return false;
  } catch {
    return false;
  }
  return true;
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

// Electron can wrap the same live top frame in distinct WebFrameMain objects.
export function isTrustedMainFrame(
  contents: { readonly mainFrame?: WindowOpenFrameLike | null; getURL?: () => string },
  frame: WindowOpenFrameLike | null | undefined,
  isAppUrl: (url: string | undefined) => boolean,
): boolean {
  try {
    const top = contents.getURL?.();
    if (!top || !isAppUrl(top)) return false;
    const mainFrame = contents.mainFrame;
    if (!isLiveFrame(frame) || !isLiveFrame(mainFrame)) return false;
    if (!isAppUrl(frame.url)) return false;
    if (frame === mainFrame) return true;
    if (frame.parent !== null) return false;
    if (isFiniteNumber(frame.frameTreeNodeId) && isFiniteNumber(mainFrame.frameTreeNodeId)) {
      return frame.frameTreeNodeId === mainFrame.frameTreeNodeId;
    }
    if (
      isFiniteNumber(frame.processId) &&
      isFiniteNumber(frame.routingId) &&
      isFiniteNumber(mainFrame.processId) &&
      isFiniteNumber(mainFrame.routingId)
    ) {
      return frame.processId === mainFrame.processId && frame.routingId === mainFrame.routingId;
    }
    return false;
  } catch {
    return false;
  }
}

export function createMainWindowNavigationGuard(deps: {
  readonly isAppUrl: (url: string) => boolean;
  readonly openExternal: (url: string) => unknown;
  readonly log: (message: string) => void;
}): (kind: "navigate" | "redirect") => (event: { preventDefault(): void; readonly isMainFrame?: boolean; readonly url?: string }, url?: string) => void {
  return (kind) => (ev, url) => {
    const u = typeof url === "string" ? url : (ev.url ?? "");
    if (deps.isAppUrl(u)) return;
    ev.preventDefault();
    if (ev.isMainFrame === false) deps.log("stopped subframe navigation");
    else if (kind === "navigate") void deps.openExternal(u);
    else deps.log("stopped a redirect away from the app; nothing was opened");
  };
}

export const createSubframeNavigationGuard =
  (deps: {
    readonly isAppUrl: (url: string) => boolean;
    readonly isAllowedSubframeUrl?: ((url: string) => boolean) | undefined;
    readonly log: (message: string) => void;
  }) =>
  (d: { preventDefault(): void; readonly isMainFrame: boolean; readonly url: string }): void => {
    if (d.isMainFrame !== false || deps.isAppUrl(d.url) || deps.isAllowedSubframeUrl?.(d.url) === true) return;
    d.preventDefault();
    deps.log("stopped subframe navigation");
  };

// Subframes only. Match raw shell paths exactly so dev middleware and the desktop protocol
// apply the sandbox CSP. Render capabilities are valid only on the active loopback origin.
const EXACT_SANDBOX_SHELL_PATHS = new Set([
  "/live-visual-shell.html",
  "/doc-viewer-shell.html",
  "/artifact-shell.html",
]);
const LOOPBACK_HOSTNAMES = new Set(["127.0.0.1", "localhost", "[::1]", "::1"]);
const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const RAW_URL_PATH_RE = /^[A-Za-z][A-Za-z0-9+.-]*:\/\/[^/?#@\\]+(\/[^?#\\]*)(?=[?#]|$)/;

/** Converts a loopback host WebSocket/HTTP URL into its canonical HTTP(S) origin, or null if invalid/non-loopback. */
export function loopbackHttpOriginFromWsUrl(wsUrl: string | null | undefined): string | null {
  if (!wsUrl || wsUrl.trim() !== wsUrl || CONTROL_CHAR_RE.test(wsUrl)) return null;
  try {
    const parsed = new URL(wsUrl);
    if (
      parsed.username !== "" ||
      parsed.password !== "" ||
      parsed.host === "" ||
      !LOOPBACK_HOSTNAMES.has(parsed.hostname.toLowerCase())
    ) {
      return null;
    }
    if (parsed.protocol === "ws:" || parsed.protocol === "http:") {
      parsed.protocol = "http:";
      return parsed.origin;
    }
    if (parsed.protocol === "wss:" || parsed.protocol === "https:") {
      parsed.protocol = "https:";
      return parsed.origin;
    }
  } catch {
    return null;
  }
  return null;
}

// These sandbox exceptions must never authorize a main-frame navigation.
export function isAllowedSubframeNavigation(input: {
  readonly applicationUrl: string;
  readonly navigationUrl: string;
  readonly hostHttpOrigin?: string | null | undefined;
}): boolean {
  if (input.navigationUrl === "about:srcdoc") return true;
  if (input.navigationUrl.trim() !== input.navigationUrl) return false;
  const rawPath = CONTROL_CHAR_RE.test(input.navigationUrl)
    ? null
    : (RAW_URL_PATH_RE.exec(input.navigationUrl)?.[1] ?? null);
  if (rawPath === null) return false;
  try {
    const nav = new URL(input.navigationUrl);
    if (nav.username !== "" || nav.password !== "" || nav.pathname !== rawPath) return false;

    const app = new URL(input.applicationUrl);
    if (
      app.host !== "" &&
      nav.protocol === app.protocol &&
      nav.host === app.host &&
      EXACT_SANDBOX_SHELL_PATHS.has(rawPath)
    ) {
      return true;
    }

    if (!input.hostHttpOrigin) return false;
    const host = new URL(input.hostHttpOrigin);
    if (
      (host.protocol !== "http:" && host.protocol !== "https:") ||
      host.username !== "" ||
      host.password !== "" ||
      host.host === "" ||
      !LOOPBACK_HOSTNAMES.has(host.hostname.toLowerCase()) ||
      nav.protocol !== host.protocol ||
      nav.host !== host.host
    ) {
      return false;
    }

    const prefixLen = rawPath.startsWith("/api/assets/")
      ? "/api/assets/".length
      : rawPath.startsWith("/api/artifacts/render/")
        ? "/api/artifacts/render/".length
        : 0;
    if (prefixLen === 0 || rawPath.length === prefixLen || rawPath.endsWith("/") || rawPath.includes("//")) {
      return false;
    }
    for (const segment of rawPath.slice(prefixLen).split("/")) {
      if (segment.length === 0 || segment === "." || segment === "..") return false;
      const decoded = decodeURIComponent(segment);
      if (
        decoded.length === 0 ||
        decoded === "." ||
        decoded === ".." ||
        decoded.includes("/") ||
        decoded.includes("\\") ||
        CONTROL_CHAR_RE.test(decoded)
      ) {
        return false;
      }
    }
    return true;
  } catch {
    return false;
  }
}

export function isAllowedDesktopSubframeUrl(
  applicationUrl: string,
  navigationUrl: string | undefined,
  hostWsUrl: string | null | undefined,
): boolean {
  return (
    navigationUrl !== undefined &&
    isAllowedSubframeNavigation({
      applicationUrl,
      navigationUrl,
      hostHttpOrigin: loopbackHttpOriginFromWsUrl(hostWsUrl),
    })
  );
}

const windowExternalOpeners = new WeakMap<BrowserWindow, (url: unknown) => Promise<boolean>>();

/** Returns the allowlisted external URL opener registered for `win` by attachMainWindowNavigation, if any. */
export function getWindowExternalOpener(win: BrowserWindow): ((url: unknown) => Promise<boolean>) | undefined {
  return windowExternalOpeners.get(win);
}

export function attachMainWindowNavigation(
  win: BrowserWindow,
  deps: {
    readonly isAppUrl: (url: string | undefined) => boolean;
    readonly isAllowedSubframeUrl?: (url: string | undefined) => boolean;
    readonly openExternalIfSafe: (url: unknown) => Promise<boolean>;
    readonly log: (line: string) => void;
  },
): void {
  const { isAppUrl, isAllowedSubframeUrl, openExternalIfSafe, log } = deps;
  windowExternalOpeners.set(win, openExternalIfSafe);
  win.on("page-title-updated", (event) => event.preventDefault());
  win.webContents.setWindowOpenHandler(() => {
    log("stopped window.open");
    return { action: "deny" };
  });
  const guard = createMainWindowNavigationGuard({ isAppUrl, openExternal: openExternalIfSafe, log });
  win.webContents.on("will-navigate", guard("navigate"));
  win.webContents.on("will-frame-navigate", createSubframeNavigationGuard({ isAppUrl, isAllowedSubframeUrl, log }));
  win.webContents.on("will-redirect", guard("redirect"));
}
