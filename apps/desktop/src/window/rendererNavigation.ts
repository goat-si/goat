const UNTRUSTED_SANDBOX_SHELL_PATHS = new Set(["/live-visual-shell.html"]);

function normalizePathname(pathname: string): string {
  const collapsed = pathname.replace(/\/+/g, "/");
  return collapsed.length > 1 && collapsed.endsWith("/") ? collapsed.slice(0, -1) : collapsed;
}

/**
 * True when `pathname` targets an untrusted sandboxed widget shell (such as `/live-visual-shell.html`).
 * These routes must never load as a privileged top-level app window with preload IPC bridges,
 * and must always receive the isolated zero-egress sandbox CSP.
 */
export function isUntrustedSandboxShellPathname(pathname: string): boolean {
  const rawNormalized = normalizePathname(pathname).toLowerCase();
  if (UNTRUSTED_SANDBOX_SHELL_PATHS.has(rawNormalized)) return true;
  try {
    const decodedNormalized = normalizePathname(decodeURIComponent(pathname)).toLowerCase();
    return UNTRUSTED_SANDBOX_SHELL_PATHS.has(decodedNormalized);
  } catch {
    return false;
  }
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
export function createMainWindowNavigationGuard(deps: {
  readonly isAppUrl: (url: string) => boolean;
  readonly openExternal: (url: string) => unknown;
  readonly log: (message: string) => void;
}): (kind: "navigate" | "redirect") => (event: { preventDefault(): void }, url: string) => void {
  return (kind) => (event, url) => {
    if (deps.isAppUrl(url)) return;
    event.preventDefault();
    if (kind === "navigate") {
      void deps.openExternal(url);
      return;
    }
    deps.log("stopped a redirect away from the app; nothing was opened");
  };
}
