import type { BrowserWindow } from "electron";

/**
 * The main window's will-navigate / will-redirect / window.open guards and trusted main-frame identity check:
 * only the app's own pages may load there, because the preload hands them the host token (v1 DesktopWindow
 * will-navigate guard; will-redirect added in GOAT 2, review r1-4). Kept out of the boot chunk via
 * mainSubsystems.ts because no BrowserWindow exists before installSubsystems() runs.
 */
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

/**
 * True when `frame` is the live top-level main frame of `contents` and currently loaded at an app URL.
 * Accepts either the exact same WebFrameMain object or a distinct wrapper with matching top-level frame identity.
 */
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

export function isTrustedMainFrameWindowOpen(
  c: { readonly mainFrame?: WindowOpenFrameLike | null; getURL?: () => string },
  d: { readonly disposition?: string; readonly frame?: WindowOpenFrameLike | null; readonly userGesture?: boolean },
  isAppUrl: (url: string | undefined) => boolean,
): boolean {
  const top = c.getURL?.();
  if (!top || !isAppUrl(top)) return false;
  if (d.frame !== undefined && !isTrustedMainFrame(c, d.frame, isAppUrl)) return false;
  return (
    d.userGesture !== false &&
    (d.disposition === "foreground-tab" ||
      d.disposition === "background-tab" ||
      d.disposition === "new-window" ||
      d.disposition === "default")
  );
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

// Subframe-only navigation allowlist for desktop BrowserWindows (main + thread popout), kept out of the boot chunk
// via mainSubsystems.ts because no window exists before installSubsystems() runs.
//
// Top-level navigation (`isSameOriginRendererNavigation`) continues to block `/live-visual-shell.html`,
// `/doc-viewer-shell.html`, `/artifact-shell.html`, and host HTTP routes so a privileged window with preload IPC
// never loads untrusted HTML. Subframes (`will-frame-navigate` with `isMainFrame === false`) may load:
// 1. Exact same-origin canonical sandbox shells (`/live-visual-shell.html`, `/doc-viewer-shell.html`,
//    `/artifact-shell.html`), rejecting case, percent-encoded, double-slash, trailing-slash, dot-segment, backslash,
//    and credential variants so dev-server middleware and desktop protocol CSP rules always apply.
// 2. Capability-URL sandbox render routes (`/api/assets/...` for `html.render`, `/api/artifacts/render/...` for saved
//    HTML artifacts) on the active loopback host HTTP origin only.
// 3. Exact `about:srcdoc` for parent-owned inline `srcdoc` sandboxes (`FontViewer`, `McpAppFrame`, fallback frames).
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

/**
 * True when a subframe (`will-frame-navigate` with `isMainFrame === false`) targets a trusted sandbox iframe route
 * excluded from `isSameOriginRendererNavigation`.
 */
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

/** Convenience entry point for main.ts / threadPopouts.ts so boot-chunk callers stay compact. */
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
  win.webContents.setWindowOpenHandler((details) => {
    if (isTrustedMainFrameWindowOpen(win.webContents, details as never, isAppUrl)) void openExternalIfSafe(details.url);
    else log("stopped untrusted window.open");
    return { action: "deny" };
  });
  const guard = createMainWindowNavigationGuard({ isAppUrl, openExternal: openExternalIfSafe, log });
  win.webContents.on("will-navigate", guard("navigate"));
  win.webContents.on("will-frame-navigate", createSubframeNavigationGuard({ isAppUrl, isAllowedSubframeUrl, log }));
  win.webContents.on("will-redirect", guard("redirect"));
}
