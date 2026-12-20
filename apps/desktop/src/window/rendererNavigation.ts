const UNTRUSTED_SANDBOX_SHELL_PATHS = new Set(["/live-visual-shell.html", "/doc-viewer-shell.html", "/artifact-shell.html"]);

function normalizePathname(pathname: string): string {
  const out: string[] = [];
  for (const seg of pathname.replace(/\\/g, "/").split("/")) {
    if (!seg || seg === ".") continue;
    if (seg === "..") out.pop();
    else out.push(seg);
  }
  return `/${out.join("/")}`;
}

/** The untrusted sandboxed shell a pathname names (normalized, decoded), or null for any other app path. */
export function untrustedSandboxShellPath(pathname: string): string | null {
  for (let i = 0; i < 2; i++) {
    let s = pathname;
    if (i === 1) {
      try { s = decodeURIComponent(pathname); } catch { return null; }
    }
    const p = normalizePathname(s).toLowerCase();
    if (UNTRUSTED_SANDBOX_SHELL_PATHS.has(p)) return p;
    for (const sh of UNTRUSTED_SANDBOX_SHELL_PATHS) if (p.startsWith(`${sh}/`)) return sh;
  }
  return null;
}

/**
 * True when `pathname` targets an untrusted sandboxed shell (`/live-visual-shell.html`, `/doc-viewer-shell.html`,
 * `/artifact-shell.html`). These routes must never load as a privileged top-level app window with preload IPC bridges,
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
  c: { readonly mainFrame?: { readonly url: string }; getURL?: () => string },
  d: { readonly disposition?: string; readonly frame?: { readonly url: string } | null; readonly userGesture?: boolean },
  isAppUrl: (url: string | undefined) => boolean,
): boolean {
  const top = c.getURL?.();
  if (!top || !isAppUrl(top)) return false;
  if (d.frame !== undefined && (d.frame === null || d.frame !== c.mainFrame || !isAppUrl(d.frame.url))) return false;
  return d.userGesture !== false && (d.disposition === "foreground-tab" || d.disposition === "new-window" || d.disposition === "default");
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
