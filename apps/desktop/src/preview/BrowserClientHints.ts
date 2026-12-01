// The browser partition's low-entropy client hints on page loads (lane P3-B; v1 parity). Electron adds Sec-CH-UA client
// hints to subresource requests only; sites that compare them across a session can reject or mis-serve navigations
// without them. Lifted from GOAT v1 apps/desktop/src/preview/BrowserSession.ts:85-125 and :845-870 @916b5ccc1b2
// (lowEntropyClientHints, isPotentiallyTrustworthy, the onBeforeSendHeaders hook with v1's Teams User-Agent rule).
// Electron allows one onBeforeSendHeaders listener per session: this is the browser partition's only one.

// Teams sends Electron User-Agents to an error page before sign-in. Electron allows one listener per session.
const isTeamsUrl = (url: string): boolean =>
  url.startsWith("https://teams.cloud.microsoft/") || url.startsWith("https://teams.microsoft.com/");

const GREASE_CHARS = [" ", "(", ":", "-", ".", "/", ")", ";", "=", "?", "_"];
const GREASE_VERSIONS = ["8", "99", "24"];

/**
 * The low-entropy User-Agent client hints the renderer sends on fetches. Mirrors Chromium's GenerateBrandVersionList
 * with no embedder brand, as Electron builds it.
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

/** The headers a page load sends (v1 BrowserSession.ts:845-870): client hints on frames, Teams without "Electron/". */
export function browserRequestHeaders(
  input: { readonly url: string; readonly resourceType: string; readonly requestHeaders: Record<string, string> },
  clientHints: Record<string, string>,
): Record<string, string> | null {
  let next = input.requestHeaders;
  if (
    (input.resourceType === "mainFrame" || input.resourceType === "subFrame") &&
    !Object.keys(input.requestHeaders).some((name) => name.toLowerCase() === "sec-ch-ua") &&
    isPotentiallyTrustworthy(input.url)
  ) {
    next = { ...next, ...clientHints };
  }
  if (isTeamsUrl(input.url)) {
    const userAgent = Object.entries(next).find(([name]) => name.toLowerCase() === "user-agent");
    if (userAgent !== undefined) {
      const [name, value] = userAgent;
      next = { ...next, [name]: value.replace(/ Electron\/\S+/, "") };
    }
  }
  return next === input.requestHeaders ? null : next;
}

/** Installs the hook on the browser partition's session. */
export function installBrowserClientHints(
  session: Pick<Electron.Session, "webRequest">,
  chromeVersion: string = process.versions.chrome,
  platform: NodeJS.Platform = process.platform,
): void {
  const clientHints = lowEntropyClientHints(chromeVersion, platform);
  session.webRequest.onBeforeSendHeaders({ urls: ["http://*/*", "https://*/*"] }, (details, callback) => {
    const next = browserRequestHeaders(
      { url: details.url, resourceType: details.resourceType, requestHeaders: details.requestHeaders },
      clientHints,
    );
    callback(next === null ? {} : { requestHeaders: next });
  });
}
