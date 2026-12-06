// Browser User-Agent identity & low-entropy client hints on the browser partition (lane P3-B; BD-202).
// - Global Clean Chromium UA via app.userAgentFallback (ported from GOAT 1 / T3 Code BrowserSession.ts:89-111,662-670):
//   strips GOAT* app tokens and Electron/* globally (including Web Workers so Turnstile 600010 never disagrees),
//   while keeping honest Chromium brands (NO "Google Chrome" spoofing).
// - Google Sign-In exception (ported from Orca browser-site-user-agent.ts:12-43):
//   accounts.google.com and accounts.youtube.com (plus their subresources via referrer) retain Electron's own
//   identity (without app token) because Google rejects sign-in claiming another browser.
// - Electron allows one onBeforeSendHeaders listener per session: this is the browser partition's only one.

const CHROMIUM_ENGINE_COMMENT = "(KHTML, like Gecko)";
const GREASE_CHARS = [" ", "(", ":", "-", ".", "/", ")", ";", "=", "?", "_"];
const GREASE_VERSIONS = ["8", "99", "24"];

/** Restrict Electron's own identity strictly to Google sign-in hosts; post-auth apps keep Clean Chromium UA. */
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
): boolean => {
  if (isGoogleAuthUrl(url)) return true;
  // Auth-referrer subresources may fire alongside Google sign-in pages.
  return resourceType !== "mainFrame" && typeof referrer === "string" && isGoogleAuthUrl(referrer);
};

/** Removes app tokens (e.g. `GOAT/0.1.0` or `GOAT 2 (Nightly)/0.1.0`) between `(KHTML, like Gecko)` and `Chrome/`. */
export const stripAppToken = (userAgent: string): string => {
  if (!userAgent.includes(CHROMIUM_ENGINE_COMMENT)) return userAgent;
  return userAgent.replace(/(\(KHTML, like Gecko\)\s+).*?(Chrome\/)/, "$1$2");
};

/** Electron's own UA without the app token (retained strictly for Google Sign-In hosts). */
export const electronIdentityUserAgent = (nativeUserAgent: string): string =>
  stripAppToken(nativeUserAgent);

/**
 * Clean reduced Chromium User-Agent on this engine (GOAT 1 / T3 Code BrowserSession.ts:107-111):
 * strips both app (`GOAT*`) and `Electron/*` tokens, with NO `"Google Chrome"` brand spoofing.
 */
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

/** Strips any residual app or Electron/ token from a request User-Agent header. */
export const cleanUserAgentHeader = (userAgent: string): string =>
  stripAppToken(userAgent).replace(/\s+Electron\/\S+/g, "");

export interface GlobalBrowserUserAgentResult {
  readonly nativeUserAgent: string;
  readonly cleanUserAgent: string;
  readonly googleAuthUserAgent: string;
}

/**
 * Applies GOAT 1 / T3 Code global Clean UA via `app.userAgentFallback` (so Web Workers & all browser partitions
 * agree), pinning `defaultSession` first so the host app window retains its native UA, and captures the
 * Electron identity for Google Sign-In hosts. Idempotent across repeated calls.
 */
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

export const getGoogleAuthUserAgent = (): string | null => capturedGoogleAuthUserAgent;

/** Test-only helper to reset captured process UA state between isolated tests. */
export const resetGlobalBrowserUserAgentForTests = (): void => {
  capturedGoogleAuthUserAgent = null;
};

/**
 * The low-entropy User-Agent client hints the renderer sends on fetches. Mirrors Chromium's GenerateBrandVersionList
 * with no embedder brand (honest `"Chromium"`, never `"Google Chrome"`), as Electron builds it.
 */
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

/**
 * Rewrites browser partition request headers:
 * - Adds low-entropy Chromium client hints on secure mainFrame/subFrame loads when absent.
 * - Preserves Electron's own identity (without app token) ONLY on Google Sign-In hosts & their subresources.
 * - Strips residual app (`GOAT*`) and `Electron/*` tokens on all other URLs.
 */
export function browserRequestHeaders(
  input: {
    readonly url: string;
    readonly resourceType: string;
    readonly referrer?: string;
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

  if (shouldUseGoogleAuthIdentity(input.url, input.referrer, input.resourceType)) {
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

/** Installs the hook on the browser partition's session. */
export function installBrowserClientHints(
  session: Pick<Electron.Session, "webRequest">,
  chromeVersion: string = process.versions.chrome,
  platform: NodeJS.Platform = process.platform,
  options?: { readonly googleAuthUserAgent?: string | null },
): void {
  const clientHints = lowEntropyClientHints(chromeVersion, platform);
  session.webRequest.onBeforeSendHeaders({ urls: ["http://*/*", "https://*/*"] }, (details, callback) => {
    const next = browserRequestHeaders(
      {
        url: details.url,
        resourceType: details.resourceType,
        ...(typeof details.referrer === "string" ? { referrer: details.referrer } : {}),
        requestHeaders: details.requestHeaders,
      },
      clientHints,
      options,
    );
    callback(next === null ? {} : { requestHeaders: next });
  });
}
