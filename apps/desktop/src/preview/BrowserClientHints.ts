// Strips app and Electron UA tokens globally (including Web Workers for Turnstile), retaining Electron's own UA
// without app tokens solely for Google Sign-In hosts (which reject sign-in claiming another browser).

const CHROMIUM_ENGINE_COMMENT = "(KHTML, like Gecko)";
const GREASE_CHARS = [" ", "(", ":", "-", ".", "/", ")", ";", "=", "?", "_"];
const GREASE_VERSIONS = ["8", "99", "24"];

export const GOOGLE_AUTH_HOSTS: ReadonlySet<string> = new Set([
  "accounts.google.com",
  "accounts.youtube.com",
]);

let capturedGoogleAuthUserAgent: string | null = null;

function hostnameOf(rawUrl: string): string | null {
  try {
    return new URL(rawUrl).hostname.toLowerCase();
  } catch {
    return null;
  }
}

export const isGoogleAuthUrl = (rawUrl: string): boolean => {
  const host = hostnameOf(rawUrl);
  return host !== null && GOOGLE_AUTH_HOSTS.has(host);
};

export const shouldUseGoogleAuthIdentity = (
  url: string,
  referrer: string | undefined,
  resourceType: string,
  pageUrl?: string,
): boolean => {
  if (resourceType !== "mainFrame" && pageUrl) return isGoogleAuthUrl(pageUrl);
  if (isGoogleAuthUrl(url)) return true;
  return resourceType !== "mainFrame" && typeof referrer === "string" && isGoogleAuthUrl(referrer);
};

export const stripAppToken = (userAgent: string): string => {
  if (!userAgent.includes(CHROMIUM_ENGINE_COMMENT)) return userAgent;
  return userAgent.replace(/(\(KHTML, like Gecko\)\s+).*?(Chrome\/)/, "$1$2");
};

export const electronIdentityUserAgent = (nativeUserAgent: string): string =>
  stripAppToken(nativeUserAgent);

export const chromeUserAgent = (nativeUserAgent: string, chromeVersion: string): string => {
  const major = Number.parseInt(chromeVersion, 10);
  if (Number.isFinite(major) && /\(KHTML, like Gecko\) .* Safari\/537\.36$/.test(nativeUserAgent)) {
    return nativeUserAgent.replace(
      /\(KHTML, like Gecko\) .* Safari\/537\.36$/,
      `(KHTML, like Gecko) Chrome/${major}.0.0.0 Safari/537.36`,
    );
  }
  return stripAppToken(nativeUserAgent).replace(/\s+Electron\/\S+/g, "");
};

export const cleanUserAgentHeader = (userAgent: string): string =>
  stripAppToken(userAgent).replace(/\s+Electron\/\S+/g, "");

export interface GlobalBrowserUserAgentResult {
  readonly nativeUserAgent: string;
  readonly cleanUserAgent: string;
  readonly googleAuthUserAgent: string;
}

// Pins defaultSession first so the host app window retains its native UA while app.userAgentFallback applies to guests & workers.
export function applyGlobalBrowserUserAgent(deps: {
  readonly app: { userAgentFallback: string };
  readonly defaultSession?: Pick<Electron.Session, "setUserAgent">;
  readonly chromeVersion?: string;
}): GlobalBrowserUserAgentResult {
  const nativeUserAgent = deps.app.userAgentFallback;
  const version = deps.chromeVersion ?? process.versions.chrome ?? "";
  const cleanUserAgent = chromeUserAgent(nativeUserAgent, version);
  const candidateGoogleAuth = electronIdentityUserAgent(nativeUserAgent);
  if (/\bElectron\/\S+/.test(candidateGoogleAuth) || capturedGoogleAuthUserAgent === null) {
    capturedGoogleAuthUserAgent = candidateGoogleAuth;
  }
  if (cleanUserAgent !== nativeUserAgent) {
    deps.defaultSession?.setUserAgent(nativeUserAgent);
    deps.app.userAgentFallback = cleanUserAgent;
  }
  return {
    nativeUserAgent,
    cleanUserAgent,
    googleAuthUserAgent: capturedGoogleAuthUserAgent ?? candidateGoogleAuth,
  };
}

export const resetGlobalBrowserUserAgentForTests = (): void => {
  capturedGoogleAuthUserAgent = null;
};

export const lowEntropyClientHints = (chromeVersion: string, platform: NodeJS.Platform): Record<string, string> => {
  const major = Number.parseInt(chromeVersion, 10);
  const grease = `"Not${GREASE_CHARS[major % 11]}A${GREASE_CHARS[(major + 1) % 11]}Brand";v="${GREASE_VERSIONS[major % 3]}"`;
  const chromium = `"Chromium";v="${major}"`;
  return {
    "sec-ch-ua": major % 2 === 0 ? `${grease}, ${chromium}` : `${chromium}, ${grease}`,
    "sec-ch-ua-mobile": "?0",
    "sec-ch-ua-platform": `"${platform === "darwin" ? "macOS" : platform === "win32" ? "Windows" : "Linux"}"`,
  };
};

export const isPotentiallyTrustworthy = (rawUrl: string): boolean => {
  try {
    const { protocol, hostname } = new URL(rawUrl);
    if (protocol === "https:") return true;
    return (
      protocol === "http:" &&
      (hostname === "localhost" || hostname.endsWith(".localhost") || hostname === "[::1]" || /^127\.\d+\.\d+\.\d+$/.test(hostname))
    );
  } catch {
    return false;
  }
};

export function browserRequestHeaders(
  input: {
    readonly url: string;
    readonly resourceType: string;
    readonly referrer?: string;
    readonly pageUrl?: string;
    readonly requestHeaders: Record<string, string>;
  },
  clientHints: Record<string, string>,
  options?: { readonly googleAuthUserAgent?: string | null },
): Record<string, string> | null {
  let next = input.requestHeaders;
  if (
    (input.resourceType === "mainFrame" || input.resourceType === "subFrame") &&
    !Object.keys(input.requestHeaders).some((name) => name.toLowerCase() === "sec-ch-ua") &&
    isPotentiallyTrustworthy(input.url)
  ) {
    next = { ...next, ...clientHints };
  }
  const userAgentEntry = Object.entries(next).find(([name]) => name.toLowerCase() === "user-agent");
  const uaHeaderName = userAgentEntry?.[0] ?? "User-Agent";
  const currentUa = userAgentEntry?.[1];

  if (shouldUseGoogleAuthIdentity(input.url, input.referrer, input.resourceType, input.pageUrl)) {
    const googleAuthUa = options?.googleAuthUserAgent !== undefined ? options.googleAuthUserAgent : capturedGoogleAuthUserAgent;
    if (googleAuthUa && googleAuthUa !== currentUa) {
      next = { ...next, [uaHeaderName]: googleAuthUa };
    }
  } else if (currentUa !== undefined) {
    const cleaned = cleanUserAgentHeader(currentUa);
    if (cleaned !== currentUa) {
      next = { ...next, [uaHeaderName]: cleaned };
    }
  }
  return next === input.requestHeaders ? null : next;
}

type NavigationStart = Pick<Electron.WebContentsDidStartNavigationEventParams, "url" | "isMainFrame" | "isSameDocument">;
interface UserAgentContents extends Pick<Electron.WebContents, "getUserAgent" | "setUserAgent" | "getURL" | "isDestroyed"> {
  on(event: "did-start-navigation", listener: (event: NavigationStart) => void): unknown;
  on(event: "did-stop-loading", listener: () => void): unknown;
}

const alignedContents = new WeakSet<UserAgentContents>();

// Aligns navigator.userAgent on did-start-navigation and did-stop-loading; changing UA in will-navigate/will-redirect
// reloads the page and did-redirect-navigation aborts the process on Electron 45.7.
export function alignUserAgentWithRequests(
  contents: UserAgentContents,
  googleAuthUserAgent: () => string | null = () => capturedGoogleAuthUserAgent,
): void {
  if (alignedContents.has(contents) || typeof contents.getUserAgent !== "function" || typeof contents.setUserAgent !== "function") return;
  alignedContents.add(contents);
  const own = cleanUserAgentHeader(contents.getUserAgent());
  const align = (url: string): void => {
    const wanted = (isGoogleAuthUrl(url) ? googleAuthUserAgent() : null) ?? own;
    if (contents.getUserAgent() !== wanted) contents.setUserAgent(wanted);
  };
  contents.on("did-start-navigation", (event) => {
    if (event.isMainFrame && !event.isSameDocument) align(event.url);
  });
  contents.on("did-stop-loading", () => {
    if (!contents.isDestroyed()) align(contents.getURL());
  });
}

function pageUrlOf(details: Pick<Electron.OnBeforeSendHeadersListenerDetails, "frame" | "webContents">): string | undefined {
  try {
    return details.frame?.top?.url || details.webContents?.getURL() || undefined;
  } catch {
    return undefined;
  }
}

export function installBrowserClientHints(
  session: Pick<Electron.Session, "webRequest">,
  chromeVersion: string = process.versions.chrome,
  platform: NodeJS.Platform = process.platform,
  options?: { readonly googleAuthUserAgent?: string | null },
): void {
  const clientHints = lowEntropyClientHints(chromeVersion, platform);
  session.webRequest.onBeforeSendHeaders({ urls: ["http://*/*", "https://*/*"] }, (details, callback) => {
    const pageUrl = pageUrlOf(details);
    const next = browserRequestHeaders(
      {
        url: details.url,
        resourceType: details.resourceType,
        ...(typeof details.referrer === "string" ? { referrer: details.referrer } : {}),
        ...(pageUrl !== undefined ? { pageUrl } : {}),
        requestHeaders: details.requestHeaders,
      },
      clientHints,
      options,
    );
    callback(next === null ? {} : { requestHeaders: next });
  });
}
