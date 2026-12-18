const UNTRUSTED_SANDBOX_SHELL_PATHS = new Set(["/live-visual-shell.html", "/doc-viewer-shell.html"]);

function normalizePathname(pathname: string): string {
  const collapsed = pathname.replace(/\/+/g, "/");
  return collapsed.length > 1 && collapsed.endsWith("/") ? collapsed.slice(0, -1) : collapsed;
}

/** The untrusted sandboxed shell a pathname names (normalized, decoded), or null for any other app path. */
export function untrustedSandboxShellPath(pathname: string): string | null {
  const rawNormalized = normalizePathname(pathname).toLowerCase();
  if (UNTRUSTED_SANDBOX_SHELL_PATHS.has(rawNormalized)) return rawNormalized;
  try {
    const decodedNormalized = normalizePathname(decodeURIComponent(pathname)).toLowerCase();
    return UNTRUSTED_SANDBOX_SHELL_PATHS.has(decodedNormalized) ? decodedNormalized : null;
  } catch {
    return null;
  }
}

/**
 * True when `pathname` targets an untrusted sandboxed shell (`/live-visual-shell.html`, `/doc-viewer-shell.html`).
 * These routes must never load as a privileged top-level app window with preload IPC bridges,
 * and must always receive their isolated zero-egress sandbox CSP.
 */
export function isUntrustedSandboxShellPathname(pathname: string): boolean {
  return untrustedSandboxShellPath(pathname) !== null;
}

export function isSameOriginRendererNavigation(input: {
  readonly applicationUrl: string;
  readonly navigationUrl: string;
}): boolean {
  try {
    const applicationUrl = new URL(input.applicationUrl);
    const navigationUrl = new URL(input.navigationUrl);
    // Node serializes custom-scheme origins as "null", even for different hosts and schemes.
    if (
      applicationUrl.host === "" ||
      navigationUrl.protocol !== applicationUrl.protocol ||
      navigationUrl.host !== applicationUrl.host
    ) {
      return false;
    }
    if (isUntrustedSandboxShellPathname(navigationUrl.pathname)) {
      return false;
    }
    return true;
  } catch {
    return false;
  }
}
/**
 * The main window's will-navigate / will-redirect guard: only the app's own pages may load there, because the
 * preload hands them the host token (v1 DesktopWindow will-navigate guard; will-redirect added in GOAT 2,
 * review r1-4). A navigation away from the app opens in the default browser, as in v1; Electron does not say
 * whether a person's gesture caused it, so that part of OS-LAUNCH is still open (docs/backlog/P2.md). A redirect
 * is never the person's gesture, so it is stopped and nothing opens (OS-LAUNCH, docs/design/os-side-effects.md).
 */
export function isTrustedMainFrameWindowOpen(
  contents: { readonly mainFrame?: { readonly url: string }; getURL?: () => string },
  details: { readonly disposition?: string; readonly frame?: { readonly url: string } | null; readonly userGesture?: boolean },
  isAppUrl: (url: string | undefined) => boolean,
): boolean {
  const topUrl = typeof contents.getURL === "function" ? contents.getURL() : undefined;
  if (typeof topUrl !== "string" || topUrl.length === 0 || !isAppUrl(topUrl)) return false;
  if (details.frame !== undefined && (details.frame === null || details.frame !== contents.mainFrame || !isAppUrl(details.frame.url))) return false;
  if (details.userGesture === false) return false;
  return details.disposition === "foreground-tab" || details.disposition === "new-window" || details.disposition === "default";
}

export function createMainWindowNavigationGuard(deps: {
  readonly isAppUrl: (url: string) => boolean;
  readonly openExternal: (url: string) => unknown;
  readonly log: (message: string) => void;
}): (kind: "navigate" | "redirect") => (event: { preventDefault(): void; readonly isMainFrame?: boolean }, url: string) => void {
  return (kind) => (event, url) => {
    if (deps.isAppUrl(url)) return;
    event.preventDefault();
    if (event.isMainFrame === false) { deps.log("stopped subframe navigation"); return; }
    if (kind === "navigate") { void deps.openExternal(url); return; }
    deps.log("stopped a redirect away from the app; nothing was opened");
  };
}
