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

// Sandbox shells require their isolated CSP and must never get top-level preload IPC.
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
